//! Android host service wrapper over `removent-host`.

pub mod config;

use anyhow::{Context, Result, ensure};
use removent_core::authentication::{AuthenticationSettings, PairingPolicy};
use removent_core::{
    AdmissionMode, AuthenticationMode, DataPaths, Settings, TextClipboard, identity,
};
use removent_host::input_sink::InputSink;
use removent_host::runner::{HostCallbacks, HostEvent, HostRunnerConfig, serve_forever};
use removent_input::DisplayGeometry;
use removent_proto::{
    KeyKind, KeyModifiers, MouseKind, ScrollPhase, SystemAction, TouchPhase, TouchPoint,
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use tokio_util::sync::CancellationToken;

pub trait HostBridge: Send + Sync {
    fn on_event(&self, event_json: &str);
    fn on_pairing_pin(&self, pin: &str);
    fn request_admission(&self, peer_name: &str, fp16: &str) -> bool;
    fn inject_touch(&self, phase: &str, points_json: &str) -> Result<(), String>;
    fn inject_system_action(&self, action: &str) -> Result<(), String>;
    fn inject_key(&self, payload_json: &str) -> Result<(), String>;
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HostStartConfig {
    pub data_dir: String,
    pub device_name: String,
    pub auth_mode: Option<AuthenticationMode>,
    #[serde(default)]
    pub pairing_policy: Option<PairingPolicy>,
    pub password: Option<String>,
    #[serde(default)]
    pub otp_secret: Option<String>,
    pub audio_enabled: Option<bool>,
    pub clipboard_enabled: Option<bool>,
    pub paired_only: Option<bool>,
    pub admission: Option<AdmissionMode>,
}

#[derive(Clone, Default, Serialize)]
pub struct HostStatus {
    pub running: bool,
    pub listening: bool,
    pub relay_connected: bool,
    pub relay_error: Option<String>,
    pub pairing_pin: Option<String>,
    pub active_session_id: Option<u64>,
    pub active_peer_name: Option<String>,
    pub active_peer_fp16: Option<String>,
    pub codec: Option<String>,
    pub device_id: String,
    pub device_fingerprint: String,
}

struct AdmissionGuard(Option<Arc<dyn HostBridge>>);

impl Drop for AdmissionGuard {
    fn drop(&mut self) {
        if let Some(bridge) = self.0.take() {
            bridge.on_event(r#"{"type":"admission_resolved"}"#);
        }
    }
}

struct AndroidInputSink {
    bridge: Arc<dyn HostBridge>,
    capture_dims: Mutex<Option<(u32, u32)>>,
    capture_display: AtomicU64,
    last_mouse_id: Mutex<Option<TouchPoint>>,
    last_pointer_px: Mutex<Option<(f32, f32)>>,
}

impl AndroidInputSink {
    fn target_dims(&self) -> (u32, u32) {
        if let Some(d) = DisplayGeometry::main()
            && d.width_px > 0
            && d.height_px > 0
        {
            return (d.width_px as u32, d.height_px as u32);
        }
        (*self.capture_dims.lock().unwrap()).unwrap_or((1080, 2400))
    }

    fn normalize_capture_px(&self, x_px: f32, y_px: f32, pressure: u8) -> TouchPoint {
        let (cw, ch) = (*self.capture_dims.lock().unwrap()).unwrap_or_else(|| self.target_dims());
        let max_x = f32::from((cw.saturating_sub(1)).max(1) as u16);
        let max_y = f32::from((ch.saturating_sub(1)).max(1) as u16);
        TouchPoint {
            id: 0,
            x_norm: ((x_px / max_x) * 65535.0).round().clamp(0.0, 65535.0) as u16,
            y_norm: ((y_px / max_y) * 65535.0).round().clamp(0.0, 65535.0) as u16,
            pressure,
        }
    }

    fn record_pointer(&self, pt: &TouchPoint) {
        let (w, h) = self.target_dims();
        let x = (f32::from(pt.x_norm) / 65535.0) * (w.saturating_sub(1) as f32);
        let y = (f32::from(pt.y_norm) / 65535.0) * (h.saturating_sub(1) as f32);
        *self.last_pointer_px.lock().unwrap() = Some((x, y));
    }

    fn resolved_points(&self, points: &[TouchPoint]) -> Vec<serde_json::Value> {
        let (w, h) = self.target_dims();
        let max_x = f64::from(w.saturating_sub(1));
        let max_y = f64::from(h.saturating_sub(1));
        points
            .iter()
            .map(|p| {
                let x = (f64::from(p.x_norm) / 65535.0) * max_x;
                let y = (f64::from(p.y_norm) / 65535.0) * max_y;
                json!({"id": p.id, "x": x, "y": y, "pressure": p.pressure})
            })
            .collect()
    }
}

impl InputSink for AndroidInputSink {
    fn mouse(
        &self,
        _display_id: u64,
        x_px: f32,
        y_px: f32,
        _buttons: u8,
        kind: MouseKind,
    ) -> Result<(), String> {
        let pt = self.normalize_capture_px(x_px, y_px, 255);
        self.record_pointer(&pt);
        match kind {
            MouseKind::Moved => Ok(()),
            MouseKind::LeftDown => {
                *self.last_mouse_id.lock().unwrap() = Some(pt);
                self.touch(TouchPhase::Down, &[pt])
            }
            MouseKind::LeftDragged => {
                *self.last_mouse_id.lock().unwrap() = Some(pt);
                self.touch(TouchPhase::Move, &[pt])
            }
            MouseKind::LeftUp => {
                let pt = self.normalize_capture_px(x_px, y_px, 0);
                *self.last_mouse_id.lock().unwrap() = None;
                self.touch(TouchPhase::Up, &[pt])
            }
            MouseKind::RightDown => self.system_action(SystemAction::Back),
            _ => Ok(()),
        }
    }

    fn key(
        &self,
        vk_code: u16,
        modifiers: KeyModifiers,
        kind: KeyKind,
        unicode: Option<char>,
    ) -> Result<(), String> {
        let payload = json!({
            "vk_code": vk_code,
            "modifiers": modifiers.bits(),
            "kind": match kind {
                KeyKind::Down => "down",
                KeyKind::Up => "up",
                KeyKind::FlagsChanged => "flags_changed",
            },
            "unicode": unicode.map(|c| c.to_string()),
        });
        self.bridge.inject_key(&payload.to_string())
    }

    fn scroll(
        &self,
        _display_id: u64,
        dx_mm: f32,
        dy_mm: f32,
        phase: ScrollPhase,
    ) -> Result<(), String> {
        if phase == ScrollPhase::Ended || (dx_mm.abs() < 0.1 && dy_mm.abs() < 0.1) {
            return Ok(());
        }
        let (w, h) = self.target_dims();
        let (px, py) =
            (*self.last_pointer_px.lock().unwrap()).unwrap_or((w as f32 / 2.0, h as f32 / 2.0));
        let payload = json!({
            "kind": "scroll",
            "x": px,
            "y": py,
            "dx": dx_mm,
            "dy": dy_mm,
        });
        self.bridge.inject_key(&payload.to_string())
    }

    fn touch(&self, phase: TouchPhase, points: &[TouchPoint]) -> Result<(), String> {
        if let Some(first) = points.first() {
            self.record_pointer(first);
        }
        let phase_str = serde_json::to_value(phase)
            .ok()
            .and_then(|v| v.as_str().map(str::to_string))
            .unwrap_or_else(|| "cancel".to_string());
        let resolved = serde_json::Value::Array(self.resolved_points(points));
        self.bridge.inject_touch(&phase_str, &resolved.to_string())
    }

    fn system_action(&self, action: SystemAction) -> Result<(), String> {
        let action_str = serde_json::to_value(action)
            .ok()
            .and_then(|v| v.as_str().map(str::to_string))
            .ok_or_else(|| "unknown system action".to_string())?;
        self.bridge.inject_system_action(&action_str)
    }

    fn set_capture_dims(&self, width_px: u32, height_px: u32) {
        *self.capture_dims.lock().unwrap() = Some((width_px, height_px));
    }

    fn set_capture_display(&self, display_id: u64) {
        self.capture_display.store(display_id, Ordering::Relaxed);
    }
}

struct CoreClipboardAdapter;

impl TextClipboard for CoreClipboardAdapter {
    fn change_count(&self) -> Result<u64, String> {
        removent_input::clipboard::change_count().map_err(|e| e.to_string())
    }

    fn read(&self) -> Result<String, String> {
        removent_input::clipboard::read_text().map_err(|e| e.to_string())
    }

    fn write(&self, text: &str) -> Result<(), String> {
        removent_input::clipboard::write_text(text).map_err(|e| e.to_string())
    }
}

struct RunningHost {
    running: Arc<AtomicBool>,
    shutdown: CancellationToken,
    thread: Option<std::thread::JoinHandle<()>>,
    last_cfg: HostStartConfigJson,
}

#[derive(Clone)]
struct HostStartConfigJson(String);

pub struct AndroidHostManager {
    active: Mutex<Option<RunningHost>>,
    status: Arc<Mutex<HostStatus>>,
}

impl AndroidHostManager {
    pub fn new() -> Self {
        Self {
            active: Mutex::new(None),
            status: Arc::new(Mutex::new(HostStatus::default())),
        }
    }

    pub fn status(&self) -> HostStatus {
        self.status.lock().unwrap().clone()
    }

    pub fn stop(&self) {
        let taken = self.active.lock().unwrap().take();
        if let Some(mut host) = taken {
            host.running.store(false, Ordering::SeqCst);
            host.shutdown.cancel();
            if let Some(handle) = host.thread.take() {
                let _ = handle.join();
            }
        }
        let mut st = self.status.lock().unwrap();
        st.running = false;
        st.listening = false;
        st.relay_connected = false;
        st.relay_error = None;
        st.pairing_pin = None;
        st.active_session_id = None;
        st.active_peer_name = None;
        st.active_peer_fp16 = None;
        st.codec = None;
    }

    pub fn kick_controller(&self, bridge: Arc<dyn HostBridge>) -> Result<()> {
        self.restart_if_running(bridge)
    }

    pub fn restart_if_running(&self, bridge: Arc<dyn HostBridge>) -> Result<()> {
        let cfg = self
            .active
            .lock()
            .unwrap()
            .as_ref()
            .map(|h| h.last_cfg.clone());
        let Some(HostStartConfigJson(json_str)) = cfg else {
            return Ok(());
        };
        let parsed: HostStartConfig = serde_json::from_str(&json_str)?;
        self.stop();
        self.start(parsed, &json_str, bridge)
    }

    pub fn start(
        &self,
        cfg: HostStartConfig,
        raw_json: &str,
        bridge: Arc<dyn HostBridge>,
    ) -> Result<()> {
        ensure!(!cfg.data_dir.is_empty(), "data_dir is required");
        self.stop();
        let paths = DataPaths {
            root: cfg.data_dir.clone().into(),
        };
        std::fs::create_dir_all(&paths.root)?;
        let mut settings = Settings::load(&paths).unwrap_or_default();
        if !cfg.device_name.trim().is_empty() {
            settings.device_name = cfg.device_name.trim().to_string();
        }
        if let Some(mode) = cfg.auth_mode {
            settings.authentication.mode = mode;
        }
        if let Some(policy) = cfg.pairing_policy {
            settings.authentication.pairing_policy = policy;
        }
        if let Some(password) = &cfg.password {
            settings.authentication.password = password.clone();
        }
        if let Some(secret) = &cfg.otp_secret
            && !secret.trim().is_empty()
        {
            settings.authentication.otp_secret = secret.trim().to_string();
        }
        if settings.authentication.mode == AuthenticationMode::Otp
            && settings.authentication.otp_secret.trim().is_empty()
        {
            settings.authentication.otp_secret = AuthenticationSettings::generate_otp_secret();
        }
        if let Some(paired_only) = cfg.paired_only {
            settings.paired_only = paired_only;
        }
        if let Some(admission) = cfg.admission {
            settings.admission = admission;
        }
        if let Some(audio) = cfg.audio_enabled {
            settings.audio_enabled_default = audio;
        }
        settings.host_enabled = true;
        settings.save(&paths)?;
        let clipboard_enabled = cfg.clipboard_enabled.unwrap_or(true);
        let id = identity::load_or_create(&paths, &settings.device_name)
            .context("load host identity")?;
        let device_fp = id.fingerprint_hex();
        let device_id: String = device_fp.chars().take(12).collect();
        {
            let mut st = self.status.lock().unwrap();
            *st = HostStatus {
                running: true,
                device_id,
                device_fingerprint: device_fp,
                ..HostStatus::default()
            };
        }

        let running = Arc::new(AtomicBool::new(true));
        let shutdown = CancellationToken::new();
        let runner_running = running.clone();
        let runner_shutdown = shutdown.clone();
        let status_ref = self.status.clone();
        let input_sink: Arc<dyn InputSink> = Arc::new(AndroidInputSink {
            bridge: bridge.clone(),
            capture_dims: Mutex::new(None),
            capture_display: AtomicU64::new(0),
            last_mouse_id: Mutex::new(None),
            last_pointer_px: Mutex::new(None),
        });
        let local_clip: Option<Arc<dyn TextClipboard>> =
            clipboard_enabled.then(|| Arc::new(CoreClipboardAdapter) as Arc<dyn TextClipboard>);

        let thread = std::thread::Builder::new()
            .name("removent-android-host".into())
            .spawn(move || {
                let Ok(rt) = tokio::runtime::Builder::new_multi_thread()
                    .worker_threads(2)
                    .enable_all()
                    .build()
                else {
                    tracing::error!("failed to build Android host tokio runtime");
                    return;
                };
                let pin_bridge = bridge.clone();
                let pin_status = status_ref.clone();
                let adm_bridge = bridge.clone();
                let evt_bridge = bridge.clone();
                let cbs = HostCallbacks {
                    show_pairing_pin: Box::new(move |pin| {
                        pin_status.lock().unwrap().pairing_pin = Some(pin.clone());
                        pin_bridge.on_pairing_pin(&pin);
                    }),
                    admission_prompt: Box::new(move |peer_name, fp16| {
                        let b = adm_bridge.clone();
                        Box::pin(async move {
                            let _guard = AdmissionGuard(Some(b.clone()));
                            let handle = tokio::task::spawn_blocking(move || {
                                b.request_admission(&peer_name, &fp16)
                            });
                            tokio::time::timeout(std::time::Duration::from_secs(60), handle)
                                .await
                                .ok()
                                .and_then(Result::ok)
                                .unwrap_or(false)
                        })
                    }),
                    on_event: Box::new(move |event| {
                        if let Ok(json_str) = Self::record_and_format(&status_ref, &event) {
                            evt_bridge.on_event(&json_str);
                        }
                    }),
                };
                let runner_cfg = HostRunnerConfig {
                    paths,
                    settings,
                    input_sink: Some(input_sink),
                    local_clip,
                };
                if let Err(err) = rt.block_on(serve_forever(
                    runner_cfg,
                    cbs,
                    runner_running,
                    runner_shutdown,
                )) {
                    tracing::error!(%err, "Android host serve_forever exited");
                }
            })?;

        *self.active.lock().unwrap() = Some(RunningHost {
            running,
            shutdown,
            thread: Some(thread),
            last_cfg: HostStartConfigJson(raw_json.to_string()),
        });
        Ok(())
    }

    fn record_and_format(status: &Mutex<HostStatus>, event: &HostEvent) -> Result<String> {
        let mut st = status.lock().unwrap();
        let val = match event {
            HostEvent::Listening => {
                st.listening = true;
                json!({"type": "listening"})
            }
            HostEvent::RelayState { connected, error } => {
                st.relay_connected = *connected;
                st.relay_error = error.clone();
                json!({"type": "relay_state", "connected": connected, "error": error})
            }
            HostEvent::SessionStarted {
                session_id,
                peer_name,
                peer_fp16,
                codec,
            } => {
                st.active_session_id = Some(*session_id);
                st.active_peer_name = Some(peer_name.clone());
                st.active_peer_fp16 = Some(peer_fp16.clone());
                st.codec = Some(codec.clone());
                st.pairing_pin = None;
                json!({
                    "type": "session_started",
                    "session_id": session_id,
                    "peer_name": peer_name,
                    "peer_fp16": peer_fp16,
                    "codec": codec,
                })
            }
            HostEvent::SessionEnded { session_id, reason } => {
                if st.active_session_id == Some(*session_id) {
                    st.active_session_id = None;
                    st.active_peer_name = None;
                    st.active_peer_fp16 = None;
                    st.codec = None;
                }
                json!({"type": "session_ended", "session_id": session_id, "reason": reason})
            }
            HostEvent::PairingCleared => {
                st.pairing_pin = None;
                json!({"type": "pairing_cleared"})
            }
            HostEvent::PairingDone { peer_name } => {
                st.pairing_pin = None;
                json!({"type": "pairing_done", "peer_name": peer_name})
            }
        };
        Ok(val.to_string())
    }
}
