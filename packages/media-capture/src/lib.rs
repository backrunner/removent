//! removent-media-capture: ScreenCaptureKit screen frame and system audio capture.

pub mod health;
mod pixels;
#[cfg(target_vendor = "apple")]
pub mod quartz;
#[cfg(target_vendor = "apple")]
pub mod sck;
#[cfg(target_vendor = "apple")]
pub mod sck_ffi;

pub use pixels::CapturedPixels;

#[cfg(target_os = "android")]
#[path = "android.rs"]
pub mod sck;
#[cfg(not(any(target_vendor = "apple", target_os = "android")))]
#[path = "portable.rs"]
pub mod sck;
#[cfg(not(target_vendor = "apple"))]
pub mod quartz {
    pub type QuartzCapture = super::sck::SckCapture;
    pub fn start(
        id: u32,
        w: u32,
        h: u32,
        video: removent_core::latest::Sender<super::CapturedVideoFrame>,
    ) -> Result<QuartzCapture, String> {
        super::sck::start_remote_capture(id, w, h, video, None, 30).map_err(|e| e.to_string())
    }
}
pub use sck::{AudioFrame, CaptureError, SckCapture, start_display_capture};

/// Dimensions travel with pixels, including the first frame after display changes.
#[derive(Debug)]
pub struct CapturedVideoFrame {
    pub pixels: CapturedPixels,
    pub pts_us: i64,
    pub width: usize,
    pub height: usize,
    /// Present on every frame so a restart survives latest-frame coalescing.
    pub generation: u64,
    /// Fraction of the frame surface (`0.0..=1.0`) reported as changed since the
    /// previous capture, when provided by the capture backend (e.g. SCK dirty rects).
    pub dirty_ratio: Option<f32>,
}

impl CapturedVideoFrame {
    pub fn new(bgra: Vec<u8>, width: usize, height: usize, pts_us: i64) -> Self {
        Self {
            pixels: CapturedPixels::Bgra(std::sync::Arc::new(bgra)),
            width,
            height,
            pts_us,
            generation: 0,
            dirty_ratio: None,
        }
    }

    pub fn with_dirty_ratio(mut self, ratio: f32) -> Self {
        self.dirty_ratio = Some(ratio.clamp(0.0, 1.0));
        self
    }
}

/// Merge dirty-area ratios when an unread capture frame is coalesced by a newer
/// one. Unknown (`None`) dominates because an unmeasured frame may have changed
/// the entire screen.
pub fn merge_dirty_ratio(older: Option<f32>, newer: Option<f32>) -> Option<f32> {
    match (older, newer) {
        (Some(a), Some(b)) => Some((a + b).clamp(0.0, 1.0)),
        _ => None,
    }
}

pub(crate) fn next_capture_generation() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static GENERATION: AtomicU64 = AtomicU64::new(1);
    GENERATION.fetch_add(1, Ordering::Relaxed)
}
