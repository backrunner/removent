use super::*;

/// Resident processing pump for the control stream: Pong replies, KeyframeRequest
/// forwarding (rate-limited), StatsReport → adaptation controller → QualityControl delivery.
pub struct ControlPumpDeps {
    pub automation: Option<removent_automation::Executor>,
    pub conn: RvpConnection,
    /// Keyframe injection endpoint for the video loop (None when there is no video loop).
    pub kf_tx: Option<mpsc::Sender<()>>,
    pub controller: Option<std::sync::Arc<std::sync::Mutex<AdaptationController>>>,
    pub window_ms: u64,
    pub input: Option<Arc<dyn InputSink>>,
    pub local_clip: Option<Arc<dyn TextClipboard>>,
    pub quality_tx: Option<tokio::sync::watch::Sender<QualityState>>,
    /// Peer's negotiated capability set: without input/clipboard, the corresponding
    /// messages are ignored.
    pub caps: Caps,
    /// Session-level clipboard state (shares the suppress singleton with the poller to
    /// prevent echo loops).
    pub clip_state: Option<Arc<ClipSyncState>>,
    /// Session-level stop token: cancelled when the pump exits, bringing down the media loops.
    pub cancel: CancellationToken,
    /// Peer fingerprint hex: on pump exit (= session end) the resume token's
    /// validity window is re-anchored to this moment (protocol.md §7.3).
    pub peer_fp: Option<String>,
    /// Actual write progress, stalls and QUIC loss sampled by the controller.
    pub delivery: Option<Arc<crate::delivery::DeliveryHealth>>,
}

impl ControlPumpDeps {
    pub(super) fn gamepad_features(&self) -> u64 {
        self.input
            .as_ref()
            .filter(|_| self.caps.input)
            .map_or(0, |sink| {
                self.delivery
                    .as_ref()
                    .map_or_else(|| sink.gamepad_features(), |health| health.gamepad_features)
            })
    }
}

/// Minimum interval between KeyframeRequests (protocol.md §7.1).
pub(crate) const KEYFRAME_MIN_INTERVAL: Duration = Duration::from_millis(500);

/// Per-session input injection rate limit (events/second, burst = 1s worth).
pub(crate) const INPUT_RATE_LIMIT_PER_SEC: f64 = 600.0;

/// Simple token bucket for rate limiting high-frequency input events.
pub struct TokenBucket {
    pub(crate) tokens: f64,
    pub(crate) capacity: f64,
    pub(crate) refill_per_sec: f64,
    pub(crate) last: std::time::Instant,
}

impl TokenBucket {
    pub fn new(rate_per_sec: f64) -> Self {
        Self {
            tokens: rate_per_sec,
            capacity: rate_per_sec,
            refill_per_sec: rate_per_sec,
            last: std::time::Instant::now(),
        }
    }

    pub fn try_take(&mut self) -> bool {
        self.try_take_at(std::time::Instant::now())
    }

    pub(crate) fn try_take_at(&mut self, now: std::time::Instant) -> bool {
        let elapsed = now.duration_since(self.last).as_secs_f64();
        self.tokens = (self.tokens + elapsed * self.refill_per_sec).min(self.capacity);
        self.last = now;
        if self.tokens >= 1.0 {
            self.tokens -= 1.0;
            true
        } else {
            false
        }
    }
}

pub(crate) fn sample_elapsed_ms(last: &mut std::time::Instant) -> u64 {
    let now = std::time::Instant::now();
    let elapsed = now.duration_since(*last).as_millis().min(u64::MAX as u128) as u64;
    *last = now;
    elapsed
}

/// Input cleanup must also run when the owning service aborts this task.
pub(crate) struct ControlCleanup {
    pub(crate) tracker: crate::input_sink::InputReleaseTracker,
    pub(crate) input: Option<Arc<dyn InputSink>>,
    pub(crate) cancel: CancellationToken,
    pub(crate) peer_fp: Option<String>,
}

impl Drop for ControlCleanup {
    fn drop(&mut self) {
        self.cancel.cancel();
        if let Some(input) = &self.input {
            self.tracker.release_all(input.as_ref());
        }
        if let Some(fp) = &self.peer_fp {
            refresh_resume(fp);
        }
    }
}

pub(super) struct AbortTask(pub(super) tokio::task::JoinHandle<()>);
impl Drop for AbortTask {
    fn drop(&mut self) {
        self.0.abort();
    }
}

pub(super) async fn begin_manual(
    automation: &Option<removent_automation::Executor>,
    held: bool,
) -> Result<Option<removent_automation::ManualInput>, ()> {
    match automation {
        Some(executor) => executor.manual_input(held).await.map(Some).map_err(|_| {
            tracing::warn!("native action did not stop for manual takeover; closing session");
        }),
        None => Ok(None),
    }
}

pub(super) fn valid_capture_geometry(width: u32, height: u32) -> bool {
    width >= 2
        && height >= 2
        && width.max(height) <= MAX_CAPTURE_W
        && width.min(height) <= MAX_CAPTURE_H
}

#[cfg(test)]
mod geometry_tests {
    use super::valid_capture_geometry;

    #[test]
    fn frame_geometry_accepts_portrait_and_landscape_and_rejects_oversized() {
        assert!(valid_capture_geometry(1440, 3200));
        assert!(valid_capture_geometry(2160, 3840));
        assert!(valid_capture_geometry(3840, 2160));
        assert!(!valid_capture_geometry(1, 1000));
        assert!(!valid_capture_geometry(3000, 3000));
        assert!(!valid_capture_geometry(1080, 4096));
    }
}
