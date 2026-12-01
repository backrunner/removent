//! Runtime Android display geometry, refresh rate, and accessibility trust state.

use crate::display::DisplayGeometry;
use std::sync::{
    Mutex,
    atomic::{AtomicBool, AtomicU8, Ordering},
};

static DISPLAY: Mutex<Option<DisplayGeometry>> = Mutex::new(None);
static ACCESSIBILITY_TRUSTED: AtomicBool = AtomicBool::new(false);
static REFRESH_RATE: AtomicU8 = AtomicU8::new(60);

pub fn set_android_display(id: u32, w_px: u32, h_px: u32, dpi: u32) {
    let scale = (f64::from(dpi.max(96)) / 160.0).max(1.0);
    let geometry = DisplayGeometry {
        id,
        width_pt: f64::from(w_px) / scale,
        height_pt: f64::from(h_px) / scale,
        width_px: u64::from(w_px),
        height_px: u64::from(h_px),
        scale,
        origin_x: 0.0,
        origin_y: 0.0,
        is_main: true,
    };
    *DISPLAY.lock().unwrap() = Some(geometry);
}

pub fn set_android_refresh_rate(fps: u8) {
    REFRESH_RATE.store(
        fps.clamp(1, removent_proto::MAX_VIDEO_FPS),
        Ordering::Release,
    );
}

pub fn set_android_accessibility_trusted(trusted: bool) {
    ACCESSIBILITY_TRUSTED.store(trusted, Ordering::Release);
}

pub fn accessibility_trusted() -> bool {
    ACCESSIBILITY_TRUSTED.load(Ordering::Acquire)
}

pub fn refresh_rate() -> u8 {
    REFRESH_RATE.load(Ordering::Acquire)
}

pub fn displays() -> Vec<DisplayGeometry> {
    DISPLAY.lock().unwrap().into_iter().collect()
}
