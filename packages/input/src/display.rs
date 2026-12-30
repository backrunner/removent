//! Display information and coordinate conversion.

#[cfg(target_vendor = "apple")]
use core_graphics::display::{CGDisplay, CGMainDisplayID};

/// Zero refresh rate denotes a variable/unknown mode. Leave room for ProMotion
/// instead of imposing a 60 Hz ceiling; capture still emits only real updates.
#[cfg(target_vendor = "apple")]
pub fn capture_frame_rate(display_id: u32) -> u8 {
    let rate = CGDisplay::new(display_id)
        .display_mode()
        .map_or(0., |m| m.refresh_rate());
    if rate.is_finite() && rate > 0. {
        rate.ceil()
            .clamp(1., f64::from(removent_proto::MAX_VIDEO_FPS)) as u8
    } else {
        120
    }
}

#[derive(Debug, Clone, Copy)]
pub struct DisplayGeometry {
    pub id: u32,
    /// Logical point width (CG bounds).
    pub width_pt: f64,
    pub height_pt: f64,
    /// Physical pixel width.
    pub width_px: u64,
    pub height_px: u64,
    pub scale: f64,
    /// Origin in the global coordinate system (multi-display arrangement).
    pub origin_x: f64,
    pub origin_y: f64,
    pub is_main: bool,
}

impl DisplayGeometry {
    #[cfg(target_vendor = "apple")]
    pub fn from_cg(id: u32) -> Self {
        let d = CGDisplay::new(id);
        let b = d.bounds();
        // CGDisplayPixelsWide/High can describe the UI resolution of a HiDPI
        // mode. Capture and protocol geometry need its backing pixel size.
        let mode_pixels = d
            .display_mode()
            .map(|m| (m.pixel_width(), m.pixel_height()));
        let (width_px, height_px, scale) = pixel_geometry(
            mode_pixels,
            (d.pixels_wide(), d.pixels_high()),
            b.size.width,
        );
        Self {
            id,
            width_pt: b.size.width,
            height_pt: b.size.height,
            width_px,
            height_px,
            scale,
            origin_x: b.origin.x,
            origin_y: b.origin.y,
            is_main: unsafe { CGMainDisplayID() } == id,
        }
    }

    #[cfg(target_vendor = "apple")]
    pub fn all() -> Vec<Self> {
        CGDisplay::active_displays()
            .unwrap_or_default()
            .into_iter()
            .map(Self::from_cg)
            .collect()
    }

    #[cfg(target_vendor = "apple")]
    pub fn main() -> Option<Self> {
        let id = unsafe { CGMainDisplayID() };
        (id != 0).then(|| Self::from_cg(id))
    }

    /// Looks up an active display by id (the id advertised in DisplayInfo).
    pub fn by_id(id: u64) -> Option<Self> {
        Self::all().into_iter().find(|g| u64::from(g.id) == id)
    }

    /// Effective DPI, matching the value advertised in DisplayInfo (96 × scale).
    pub fn dpi(&self) -> f64 {
        96.0 * self.scale
    }

    /// Converts capture-space pixels (origin at this display's top-left) into
    /// global display points — the coordinate space CGEvent injection expects.
    pub fn px_to_global_pt(&self, x_px: f64, y_px: f64) -> (f64, f64) {
        let scale = if self.scale > 0.0 { self.scale } else { 1.0 };
        (self.origin_x + x_px / scale, self.origin_y + y_px / scale)
    }

    /// Converts capture-frame pixels into global display points, where the
    /// capture was scaled to `capture_w_px`×`capture_h_px` within the connection's
    /// quality ceiling, so capture pixels may differ from backing pixels.
    /// Falls back to [`Self::px_to_global_pt`] when
    /// the capture dims are unknown or match the display's physical pixels.
    pub fn capture_px_to_global_pt(
        &self,
        x_px: f64,
        y_px: f64,
        capture_w_px: f64,
        capture_h_px: f64,
    ) -> (f64, f64) {
        let (w, h) = (self.width_px as f64, self.height_px as f64);
        let matches_display =
            (capture_w_px - w).abs() < f64::EPSILON && (capture_h_px - h).abs() < f64::EPSILON;
        if capture_w_px <= 0.0 || capture_h_px <= 0.0 || matches_display {
            return self.px_to_global_pt(x_px, y_px);
        }
        self.px_to_global_pt(x_px * w / capture_w_px, y_px * h / capture_h_px)
    }
}

#[cfg(any(target_vendor = "apple", test))]
fn pixel_geometry(
    mode_pixels: Option<(u64, u64)>,
    fallback: (u64, u64),
    width_pt: f64,
) -> (u64, u64, f64) {
    let (w, h) = mode_pixels
        .filter(|&(w, h)| w > 0 && h > 0)
        .unwrap_or(fallback);
    let scale = if width_pt > 0.0 {
        w as f64 / width_pt
    } else {
        1.0
    };
    (w, h, scale)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn geo(scale: f64, origin_x: f64, origin_y: f64) -> DisplayGeometry {
        DisplayGeometry {
            id: 1,
            width_pt: 1440.0,
            height_pt: 900.0,
            width_px: 2880,
            height_px: 1800,
            scale,
            origin_x,
            origin_y,
            is_main: true,
        }
    }

    #[test]
    fn retina_px_maps_to_half_points() {
        let g = geo(2.0, 0.0, 0.0);
        assert_eq!(g.px_to_global_pt(200.0, 100.0), (100.0, 50.0));
    }

    #[test]
    fn hidpi_4k_mode_keeps_backing_pixels_and_scaled_input_coordinates() {
        let (width_px, height_px, scale) = pixel_geometry(Some((3840, 2160)), (1920, 1080), 1920.0);
        assert_eq!((width_px, height_px, scale), (3840, 2160, 2.0));
        let g = DisplayGeometry {
            width_pt: 1920.0,
            height_pt: 1080.0,
            width_px,
            height_px,
            ..geo(scale, 100.0, -50.0)
        };
        for (w, h) in [(3840.0, 2160.0), (1920.0, 1080.0), (960.0, 540.0)] {
            assert_eq!(
                g.capture_px_to_global_pt(w / 2.0, h / 2.0, w, h),
                (1060.0, 490.0)
            );
        }
    }

    #[test]
    fn absent_or_empty_display_mode_falls_back_to_display_pixels() {
        for mode in [None, Some((0, 2160)), Some((3840, 0))] {
            assert_eq!(
                pixel_geometry(mode, (1920, 1080), 1920.0),
                (1920, 1080, 1.0)
            );
        }
    }

    #[test]
    fn origin_is_added_after_scaling() {
        // Secondary display arranged to the right of a 1440pt main display.
        let g = geo(2.0, 1440.0, -50.0);
        assert_eq!(g.px_to_global_pt(200.0, 100.0), (1540.0, 0.0));
    }

    #[test]
    fn non_retina_is_identity_plus_origin() {
        let g = geo(1.0, 100.0, 200.0);
        assert_eq!(g.px_to_global_pt(10.0, 20.0), (110.0, 220.0));
    }

    #[test]
    fn zero_scale_falls_back_to_one() {
        let g = geo(0.0, 0.0, 0.0);
        assert_eq!(g.px_to_global_pt(10.0, 20.0), (10.0, 20.0));
    }

    #[test]
    fn dpi_scales_with_display() {
        assert_eq!(geo(2.0, 0.0, 0.0).dpi(), 192.0);
        assert_eq!(geo(1.0, 0.0, 0.0).dpi(), 96.0);
    }

    #[test]
    fn downscaled_capture_remaps_to_display_pixels() {
        // 2880×1800 @2x display captured at 1920×1200 (aspect-fit into the
        // 1920×1080 bounding box would be 1728×1080; use 1920×1200 here to
        // exercise a plain 1.5× downscale).
        let g = geo(2.0, 0.0, 0.0);
        // Capture center (960, 600) → display px (1440, 900) → pt (720, 450).
        assert_eq!(
            g.capture_px_to_global_pt(960.0, 600.0, 1920.0, 1200.0),
            (720.0, 450.0)
        );
        // Corner: capture (1920, 1200) → display px (2880, 1800) → pt (1440, 900).
        assert_eq!(
            g.capture_px_to_global_pt(1920.0, 1200.0, 1920.0, 1200.0),
            (1440.0, 900.0)
        );
    }

    #[test]
    fn capture_dims_matching_display_are_identity() {
        let g = geo(2.0, 1440.0, -50.0);
        assert_eq!(
            g.capture_px_to_global_pt(200.0, 100.0, 2880.0, 1800.0),
            (1540.0, 0.0)
        );
    }
}

#[cfg(target_os = "android")]
pub fn capture_frame_rate(_id: u32) -> u8 {
    crate::android::refresh_rate()
}
#[cfg(target_os = "android")]
impl DisplayGeometry {
    pub fn all() -> Vec<Self> {
        crate::android::displays()
    }
    pub fn main() -> Option<Self> {
        Self::all().into_iter().next()
    }
}

#[cfg(not(any(target_vendor = "apple", target_os = "android")))]
pub fn capture_frame_rate(id: u32) -> u8 {
    #[cfg(target_os = "linux")]
    if std::env::var_os("DISPLAY").is_none() || std::env::var_os("WAYLAND_DISPLAY").is_some() {
        return 60;
    }
    let monitors = xcap::Monitor::all().unwrap_or_default();
    let freq = monitors
        .iter()
        .find(|m| m.id().ok() == Some(id))
        .or_else(|| monitors.iter().find(|m| m.is_primary().unwrap_or(false)))
        .or_else(|| monitors.first())
        .and_then(|m| m.frequency().ok())
        .unwrap_or(0.0);
    if freq.is_finite() && freq > 0.0 {
        freq.ceil()
            .clamp(1.0, f32::from(removent_proto::MAX_VIDEO_FPS)) as u8
    } else {
        60
    }
}
#[cfg(not(any(target_vendor = "apple", target_os = "android")))]
impl DisplayGeometry {
    pub fn all() -> Vec<Self> {
        #[cfg(target_os = "linux")]
        if std::env::var_os("DISPLAY").is_none() || std::env::var_os("WAYLAND_DISPLAY").is_some() {
            return vec![];
        }

        xcap::Monitor::all()
            .unwrap_or_default()
            .into_iter()
            .filter_map(|m| {
                let width = m.width().ok()?;
                let height = m.height().ok()?;
                Some(Self {
                    id: m.id().ok()?,
                    width_pt: width as f64,
                    height_pt: height as f64,
                    width_px: width as u64,
                    height_px: height as u64,
                    scale: 1.,
                    origin_x: m.x().ok()? as f64,
                    origin_y: m.y().ok()? as f64,
                    is_main: m.is_primary().ok()?,
                })
            })
            .collect()
    }
    pub fn main() -> Option<Self> {
        let all = Self::all();
        all.iter()
            .find(|g| g.is_main)
            .copied()
            .or_else(|| all.first().copied())
    }
}
