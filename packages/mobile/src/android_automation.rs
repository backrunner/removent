//! Android `AUT1` Computer Use provider backed by RemoventAccessibilityService.

use removent_automation::{
    Outcome, Provider,
    android::{AndroidControl, notify_manual_input, set_android_provider},
    displays_json,
};
use removent_input::DisplayGeometry;
use removent_proto::automation::{Command, Failure, Point};
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};
use tokio_util::sync::CancellationToken;

pub trait AccessibilityBridge: Send + Sync {
    fn screenshot(&self, display_id: u64, max_width: u32) -> Result<Value, String>;
    fn state(&self) -> Result<Value, String>;
    fn execute_action(&self, action_json: &str) -> Result<Value, String>;
}

static BRIDGE: OnceLock<Arc<dyn AccessibilityBridge>> = OnceLock::new();

pub fn register_accessibility_bridge(bridge: Arc<dyn AccessibilityBridge>) {
    let _ = BRIDGE.set(bridge.clone());
    set_android_provider(Arc::new(move |control| {
        Box::new(AndroidAutomationProvider::new(control, bridge.clone()))
    }));
}

pub fn notify_android_manual_input(held: bool) {
    notify_manual_input(held);
}

#[derive(Clone, Copy)]
struct Observation {
    id: u64,
    display_w: u64,
    display_h: u64,
    image_w: u32,
    image_h: u32,
    at: Instant,
}

struct AndroidAutomationProvider {
    control: AndroidControl,
    bridge: Arc<dyn AccessibilityBridge>,
    next_obs: u64,
    observations: VecDeque<Observation>,
}

impl AndroidAutomationProvider {
    fn new(control: AndroidControl, bridge: Arc<dyn AccessibilityBridge>) -> Self {
        Self {
            control,
            bridge,
            next_obs: 1,
            observations: VecDeque::new(),
        }
    }

    fn resolve_point(&self, point: Point) -> Result<(f64, f64), Failure> {
        let obs = self
            .observations
            .iter()
            .find(|o| o.id == point.observation)
            .filter(|o| o.at.elapsed() < Duration::from_secs(60))
            .ok_or_else(|| {
                Failure::new(
                    "stale_observation",
                    "Take a fresh screenshot before clicking or dragging",
                )
            })?;
        let img_w = f64::from(obs.image_w.max(1));
        let img_h = f64::from(obs.image_h.max(1));
        let x = (point.x / img_w) * (obs.display_w as f64);
        let y = (point.y / img_h) * (obs.display_h as f64);
        Ok((
            x.clamp(0.0, (obs.display_w.saturating_sub(1)) as f64),
            y.clamp(0.0, (obs.display_h.saturating_sub(1)) as f64),
        ))
    }

    fn call_bridge(&self, payload: Value) -> Outcome {
        let serialized = serde_json::to_string(&payload)
            .map_err(|e| Failure::new("native_error", e.to_string()))?;
        self.bridge
            .execute_action(&serialized)
            .map_err(|msg| Failure::new("native_error", msg))
    }
}

impl Provider for AndroidAutomationProvider {
    fn invalidate_observations(&mut self) {
        self.observations.clear();
    }

    fn execute(&mut self, command: &Command, cancel: &CancellationToken) -> Outcome {
        if cancel.is_cancelled() {
            return Err(Failure::new("cancelled", "Operation cancelled"));
        }
        if command.requires_driver_bridge() {
            return Err(Failure::new(
                "unsupported",
                "Browser Use is not supported on Android hosts",
            ));
        }
        let trusted = removent_input::accessibility_trusted();
        let screen_ok = removent_media_capture::sck::request_screen_capture_access().is_ok();
        match command {
            Command::Capabilities {} => Ok(json!({
                "version": 1,
                "screen": screen_ok,
                "input": trusted,
                "native_ui": trusted,
                "can_mutate": trusted && screen_ok && self.control.can_mutate(),
                "local_input_monitor": self.control.monitor_status(),
                "cua_driver": {"available": false},
                "browser": {"available": false},
                "control_handover": true,
                "coordinate_space": "screenshot_pixels",
                "operation_ack": "native_api_returned",
            })),
            Command::State {} => {
                let mut state = self.bridge.state().unwrap_or_else(|_| json!({"apps": []}));
                state["displays"] = Value::Array(displays_json());
                state["accessibility"] = json!(trusted);
                state["screen_recording"] = json!(screen_ok);
                state["local_input_monitor"] = self.control.monitor_status();
                Ok(state)
            }
            Command::Screenshot {
                display_id,
                max_width,
            } => {
                if !screen_ok {
                    return Err(Failure::new(
                        "permission_denied",
                        "Enable screen capture permission on the Android host",
                    ));
                }
                let display = if *display_id == 0 {
                    DisplayGeometry::main()
                } else {
                    DisplayGeometry::by_id(*display_id)
                }
                .ok_or_else(|| Failure::new("display_missing", "Display is unavailable"))?;
                let mut result = self
                    .bridge
                    .screenshot(u64::from(display.id), *max_width)
                    .map_err(|msg| Failure::new("native_error", msg))?;
                let img_w = result["width"].as_u64().unwrap_or(display.width_px) as u32;
                let img_h = result["height"].as_u64().unwrap_or(display.height_px) as u32;
                self.next_obs += 1;
                let id = self.next_obs;
                self.observations.push_back(Observation {
                    id,
                    display_w: display.width_px,
                    display_h: display.height_px,
                    image_w: img_w,
                    image_h: img_h,
                    at: Instant::now(),
                });
                while self.observations.len() > 8 {
                    self.observations.pop_front();
                }
                result["observation"] = json!(id);
                result["display_id"] = json!(display.id);
                result["coordinate_space"] = json!("screenshot_pixels");
                Ok(result)
            }
            Command::Click {
                point,
                button,
                count,
                modifiers,
                hold_ms,
            } => {
                let (x, y) = self.resolve_point(*point)?;
                self.call_bridge(json!({
                    "action": "click",
                    "x": x,
                    "y": y,
                    "button": button,
                    "count": count,
                    "modifiers": modifiers,
                    "hold_ms": hold_ms,
                }))
            }
            Command::Move { point } => {
                let (x, y) = self.resolve_point(*point)?;
                self.call_bridge(json!({"action": "move", "x": x, "y": y}))
            }
            Command::Drag {
                from,
                to,
                duration_ms,
            } => {
                let (fx, fy) = self.resolve_point(*from)?;
                let (tx, ty) = self.resolve_point(*to)?;
                self.call_bridge(json!({
                    "action": "drag",
                    "from_x": fx,
                    "from_y": fy,
                    "to_x": tx,
                    "to_y": ty,
                    "duration_ms": duration_ms,
                }))
            }
            Command::Scroll { point, dx, dy } => {
                let (x, y) = self.resolve_point(*point)?;
                self.call_bridge(json!({"action": "scroll", "x": x, "y": y, "dx": dx, "dy": dy}))
            }
            other => {
                let payload = serde_json::to_value(other)
                    .map_err(|e| Failure::new("native_error", e.to_string()))?;
                self.call_bridge(payload)
            }
        }
    }
}
