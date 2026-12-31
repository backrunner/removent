//! Controller-side session engine: connect, pairing, negotiation, media receive, and
//! stats pump.
//!
//! Sequencing mirrors the host engine (protocol.md §4–5); decoded media output is
//! delivered over channels to the render layer or a test collector. Fast reconnect
//! recovery: [`quick_resume`].

use crate::jitter::{AudioPacketIn, JitterBuffer, PopOutcome};
use crate::video_feedback::VideoFeedback;
use futures::{SinkExt, StreamExt};
use removent_core::{ClipSyncState, DeviceIdentity};
use removent_media_codec::{AudioDecoder, VideoDecoder, extract_param_sets};
use removent_net::{
    ControlItem, ControlSink, ControlSource, PairingMsg, RvpConnection, client_begin,
    client_confirm_check, client_verify,
};
use removent_proto::{
    Caps, ControlMsg, EndReason, HandshakeClient, Hello, NegotiateAck, parse_audio_header,
    parse_video_header,
};

use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use thiserror::Error;
use tokio::sync::{mpsc, oneshot};

#[derive(Debug, Error)]
pub enum ConnectError {
    #[error("net: {0}")]
    Net(#[from] removent_net::NetError),
    #[error("timeout waiting for {0}")]
    Timeout(&'static str),
    #[error("rejected: {0}")]
    Rejected(String),
    #[error("pairing failed: {0}")]
    Pairing(String),
}

/// Connection configuration.
pub struct ClientConfig {
    /// Frontend can present a retained native pixel buffer.
    pub native_video: bool,
    pub video_quality: removent_proto::VideoQuality,
    /// Caller pins the host certificate or supplies first-use certificate confirmation.
    /// System passwords must never be sent over a permissive, unconfirmed TLS session.
    pub host_identity_verified: bool,
    pub pairing_code: Option<removent_core::pairing_invitation::PairingCode>,
    pub device_name: String,
    pub caps: Caps,
    /// Local clipboard bridge (NSPasteboard on real machines; an in-memory impl in tests).
    pub local_clip: Option<std::sync::Arc<dyn removent_core::TextClipboard>>,
}

/// Called after the host challenge identifies its authentication method.
/// Supplies the sender used to return a password, pairing code or TOTP code.
pub type PinRequest =
    Box<dyn FnOnce(removent_proto::AuthenticationMode, oneshot::Sender<String>) + Send>;

/// Minimum interval between KeyframeRequests (protocol.md §7.1).
const KEYFRAME_MIN_INTERVAL: Duration = Duration::from_millis(500);

/// A decoded BGRA frame (consumed by the renderer; carries frame dimensions to support
/// resolution hot-switching).
#[derive(Debug, Clone)]
pub struct DecodedFrame {
    pub surface: Option<removent_media_codec::NativePixelBuffer>,
    pub data: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub pts_us: i64,
}

/// Host snapshots delivered between UI ticks. Keep short button presses and
/// releases distinct, coalesce analog motion and bound stale data after stalls.
#[derive(Default, Clone)]
pub struct GamepadInbox(
    Arc<Mutex<std::collections::VecDeque<Option<removent_proto::GamepadState>>>>,
);

impl GamepadInbox {
    fn push(&self, report: Option<removent_proto::GamepadState>) {
        let mut queue = self.0.lock().unwrap();
        if let (Some(Some(prev)), Some(next)) = (queue.back_mut(), report)
            && prev.same_motion(next)
        {
            *prev = next;
            return;
        }
        if queue.len() == 32 {
            queue.pop_front();
        }
        queue.push_back(report);
    }
    pub fn clear(&self) {
        self.0.lock().unwrap().clear();
    }
    pub fn pop(&self) -> Option<Option<removent_proto::GamepadState>> {
        self.0.lock().unwrap().pop_front()
    }
}

/// An established client session.
pub struct ClientSession {
    pub conn: RvpConnection,
    /// App layer → peer control-message egress (mouse/keyboard/clipboard/keyframe/end).
    pub cmd_tx: mpsc::Sender<ControlMsg>,
    /// Ordered UI input: coalesces adjacent motion while preserving transitions
    /// and the final pointer position during network backpressure.
    pub input_tx: crate::InputSender,
    /// Dedicated input lane, independent of clipboard paste acknowledgements.
    pub gamepad_tx: Option<crate::InputSender>,
    pub local_gamepad: GamepadInbox,
    pub gamepad_failure: removent_core::latest::Receiver<()>,
    pub negotiated: NegotiateAck,
    /// Host protocol features, distinct from the per-peer automation grant.
    pub host_features: u64,
    /// Most recently received quick-resume token (the host rotates it every session, §7.4).
    pub resume_token: Arc<Mutex<Option<[u8; 16]>>>,
    /// Decoded BGRA frames (consumed by the renderer).
    pub decoded_bgra_rx: removent_core::latest::Receiver<DecodedFrame>,
    /// Latest remote cursor shape update (optional; hosts may omit cursor shapes).
    pub cursor_rx: removent_core::latest::Receiver<crate::CursorUpdate>,
    /// Only available with input permission and an explicitly supporting host.
    pub text_focus_watch: Option<tokio::sync::watch::Sender<bool>>,
    pub text_focus_rx: removent_core::latest::Receiver<removent_proto::TextInputFocus>,
    /// Decoded PCM (consumed by playback).
    pub decoded_pcm_rx: mpsc::Receiver<crate::audio::DecodedAudio>,
    /// Most recent host quality directive (bitrate_kbps, fps, scale).
    pub last_quality: Arc<Mutex<Option<(u32, u8, f32)>>>,
    /// Most recent Pong timestamp echoed by the host (used for foreground liveness probes).
    pub(super) last_pong_us: Arc<std::sync::atomic::AtomicU64>,
    /// Shared client network/pause state used by `video_feedback::report_loop`.
    pub(super) network_state: Arc<Mutex<crate::video_feedback::ClientNetworkState>>,
    /// Session-level clipboard sync state (when clipboard capability is enabled).
    pub(super) clip_state: Option<Arc<ClipSyncState>>,
    /// Time of the last outbound KeyframeRequest (rate limiting).
    last_kf: Arc<Mutex<Option<Instant>>>,
    /// Background task handles (aborted on close/drop of the session).
    tasks: Vec<tokio::task::JoinHandle<()>>,
    /// Completed after the control pump flushes SessionEnd and tears down media.
    closed: oneshot::Receiver<()>,
    clean_end: Arc<std::sync::atomic::AtomicBool>,
    quic_qos_degraded: Arc<std::sync::atomic::AtomicBool>,
    quic_blackholed: Arc<std::sync::atomic::AtomicBool>,
}

impl ClientSession {
    pub fn video_diagnostics(&self) -> crate::VideoDiagnostics {
        crate::VideoDiagnostics(self.network_state.clone())
    }

    pub fn is_tcp(&self) -> bool {
        self.conn.is_tcp()
    }

    /// True if this QUIC session was terminated specifically due to sustained severe
    /// ISP UDP QoS packet loss / policing so recovery should hot-switch to TCP.
    pub fn quic_qos_degraded(&self) -> bool {
        self.quic_qos_degraded
            .load(std::sync::atomic::Ordering::Acquire)
    }

    /// True if this QUIC session was interrupted by the silent UDP blackhole watchdog.
    pub fn quic_blackholed(&self) -> bool {
        self.quic_blackholed
            .load(std::sync::atomic::Ordering::Acquire)
    }

    /// Stream EOF/errors also interrupt a session, even if pump cleanup then
    /// locally closes QUIC. Preserve explicit SessionEnd separately.
    pub fn was_interrupted(&self) -> bool {
        !self.clean_end.load(std::sync::atomic::Ordering::SeqCst)
            && !matches!(
                self.conn.inner().close_reason(),
                Some(removent_net::quinn::ConnectionError::ApplicationClosed(_))
            )
    }

    /// Request a keyframe (quality convergence / stall recovery); rate-limited to a
    /// 500ms minimum interval (protocol.md §7.1).
    pub async fn request_keyframe(&self) -> Result<(), ConnectError> {
        {
            let mut last = self.last_kf.lock().unwrap();
            let now = Instant::now();
            if last.is_some_and(|t| now.duration_since(t) < KEYFRAME_MIN_INTERVAL) {
                return Ok(());
            }
            *last = Some(now);
        }
        self.send(ControlMsg::KeyframeRequest).await
    }

    /// Current quick-resume token (if any). Consume it with [`quick_resume`] when reconnecting.
    pub fn current_resume_token(&self) -> Option<[u8; 16]> {
        *self.resume_token.lock().unwrap()
    }

    /// Proactive close: send SessionEnd, then terminate all background tasks and close
    /// the connection.
    pub async fn close(mut self) -> Result<(), ConnectError> {
        // Enqueuing SessionEnd is not a flush: wait for the pump to send it
        // before aborting tasks. A stalled peer must not block close forever.
        let _ = tokio::time::timeout(Duration::from_secs(2), async {
            let _ = self
                .cmd_tx
                .send(ControlMsg::SessionEnd {
                    reason: EndReason::ClientClosed,
                })
                .await;
            let _ = (&mut self.closed).await;
        })
        .await;
        self.teardown();
        Ok(())
    }

    fn teardown(&mut self) {
        for t in self.tasks.drain(..) {
            t.abort();
        }
        self.conn
            .inner()
            .close(removent_net::quinn::VarInt::from_u32(0), b"session closed");
    }

    pub async fn send_input_mouse(
        &self,
        display_id: u64,
        x_px: f32,
        y_px: f32,
        buttons: u8,
        kind: removent_proto::MouseKind,
    ) -> Result<(), ConnectError> {
        self.send_input(ControlMsg::MouseEvent {
            display_id,
            x_px,
            y_px,
            buttons,
            kind,
        })
        .await
    }

    pub async fn send_input_key(
        &self,
        vk_code: u16,
        modifiers: removent_proto::KeyModifiers,
        kind: removent_proto::KeyKind,
        unicode: Option<char>,
    ) -> Result<(), ConnectError> {
        self.send_input(ControlMsg::KeyEvent {
            vk_code,
            modifiers,
            kind,
            unicode,
        })
        .await
    }

    pub async fn send_input_scroll(
        &self,
        display_id: u64,
        dx_mm: f32,
        dy_mm: f32,
        phase: removent_proto::ScrollPhase,
    ) -> Result<(), ConnectError> {
        self.send_input(ControlMsg::ScrollEvent {
            display_id,
            dx_mm,
            dy_mm,
            phase,
        })
        .await
    }

    pub fn is_mobile_host(&self) -> bool {
        self.host_features & removent_proto::feature_bits::MOBILE_HOST != 0
    }

    pub fn host_os(&self) -> &'static str {
        if self.is_mobile_host() {
            "android"
        } else if self.host_features & removent_proto::feature_bits::HOST_OS_WINDOWS != 0 {
            "windows"
        } else if self.host_features & removent_proto::feature_bits::HOST_OS_LINUX != 0 {
            "linux"
        } else {
            "macos"
        }
    }

    pub fn last_pong_us(&self) -> u64 {
        self.last_pong_us.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Highest local clipboard change count acknowledged by the host in this session.
    pub fn acked_clipboard_change_count(&self) -> u64 {
        self.clip_state
            .as_ref()
            .map_or(0, |state| state.acked_change_count())
    }

    /// Force-close a stale transport without marking a clean end so the
    /// recovery supervisor immediately performs quick-resume.
    pub fn interrupt_for_recovery(&self) {
        self.conn.inner().close(
            removent_net::quinn::VarInt::from_u32(0),
            b"liveness timeout",
        );
    }

    pub fn supports_trackpad_gestures(&self) -> bool {
        self.host_features & removent_proto::feature_bits::TRACKPAD_GESTURES != 0
    }

    pub fn supports_media_pause(&self) -> bool {
        self.host_features & removent_proto::feature_bits::MEDIA_PAUSE != 0
    }

    pub fn supports_network_hint(&self) -> bool {
        self.host_features & removent_proto::feature_bits::NETWORK_HINT != 0
    }

    /// Ask the host to pause/resume video & audio encoding during background keepalive.
    pub fn set_media_paused(&self, paused: bool) {
        self.network_state.lock().unwrap().paused = paused;
        if self.supports_media_pause() {
            let _ = self.cmd_tx.try_send(ControlMsg::MediaPause { paused });
        }
    }

    /// Report the client's network profile (Wi-Fi / Cellular / Constrained) and optional
    /// bitrate ceiling so the host negotiates an appropriate resolution & bitrate.
    pub fn set_network_profile(
        &self,
        profile: removent_proto::NetworkProfile,
        max_bitrate_kbps: u32,
    ) {
        {
            let mut state = self.network_state.lock().unwrap();
            state.profile = profile;
            state.max_bitrate_kbps = max_bitrate_kbps;
        }
        if self.supports_network_hint() {
            let _ = self.cmd_tx.try_send(ControlMsg::NetworkHint {
                profile,
                max_bitrate_kbps,
                congested: false,
            });
        }
    }

    pub async fn send_input_gesture(
        &self,
        display_id: u64,
        kind: removent_proto::GestureKind,
        phase: removent_proto::GesturePhase,
        delta: f32,
        velocity: f32,
    ) -> Result<(), ConnectError> {
        self.send_input(ControlMsg::TrackpadGesture {
            display_id,
            kind,
            phase,
            delta,
            velocity,
        })
        .await
    }

    pub async fn send_input_touch(
        &self,
        phase: removent_proto::TouchPhase,
        points: Vec<removent_proto::TouchPoint>,
    ) -> Result<(), ConnectError> {
        self.send_input(ControlMsg::TouchEvent { phase, points })
            .await
    }

    pub async fn send_input_system_action(
        &self,
        action: removent_proto::SystemAction,
    ) -> Result<(), ConnectError> {
        self.send_input(ControlMsg::SystemAction { action }).await
    }

    pub async fn send_clipboard_text(&self, seq: u32, text: &str) -> Result<(), ConnectError> {
        self.send(ControlMsg::ClipboardSync {
            seq,
            format: removent_proto::ClipFormat::TextUtf8,
            data: text.as_bytes().to_vec(),
        })
        .await
    }

    /// Send a stats report (input for adaptive quality adjustment).
    pub async fn send_stats(
        &self,
        rtt_ms: f32,
        loss_pct: f32,
        recv_kbps: u32,
        jitter_ms: f32,
    ) -> Result<(), ConnectError> {
        self.send(ControlMsg::StatsReport {
            rtt_ms,
            loss_pct,
            recv_kbps,
            jitter_ms,
            decode_ms: 0.0,
            render_fps: 0.0,
        })
        .await
    }

    pub async fn end_session(&self) -> Result<(), ConnectError> {
        self.send(ControlMsg::SessionEnd {
            reason: EndReason::ClientClosed,
        })
        .await
    }

    async fn send(&self, msg: ControlMsg) -> Result<(), ConnectError> {
        self.cmd_tx
            .send(msg)
            .await
            .map_err(|_| ConnectError::Rejected("session closed".into()))
    }

    async fn send_input(&self, msg: ControlMsg) -> Result<(), ConnectError> {
        self.input_tx
            .send(msg)
            .await
            .map_err(|_| ConnectError::Rejected("session closed".into()))
    }
}

impl Drop for ClientSession {
    fn drop(&mut self) {
        self.teardown();
    }
}

mod control;
mod handshake;
mod media;
mod pairing;
#[cfg(test)]
mod tests;

use control::build_session;
#[cfg(test)]
use handshake::expect_msg;
pub use handshake::{
    connect_session, connect_session_dual_path, connect_session_happy_eyeballs,
    connect_session_with_confirmation,
};
use media::{AbortOnDrop, spawn_media_loops};
pub use pairing::quick_resume;
use pairing::{hex_encode, platform_version, spawn_pairing_initiator};
