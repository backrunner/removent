//! Per-connection dynamic resolution ceilings. Portrait sources use the same
//! long/short-edge bounds; source pixels are never upscaled.
use serde::{Deserialize, Serialize};

pub const MAX_VIDEO_FPS: u8 = 240;
pub const MAX_VIDEO_BITRATE_KBPS: u32 = 256_000;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VideoQuality {
    Low,
    Standard,
    High,
    #[default]
    Ultra,
}

impl VideoQuality {
    pub const ALL: [Self; 4] = [Self::Low, Self::Standard, Self::High, Self::Ultra];

    /// Encode `FAST_START` plus this `VideoQuality` tier into `HandshakeClient::feature_bits`.
    pub const fn to_fast_feature_bits(self) -> u64 {
        let code: u64 = match self {
            Self::Low => 0,
            Self::Standard => 1,
            Self::High => 2,
            Self::Ultra => 3,
        };
        crate::constants::feature_bits::FAST_START
            | (code << crate::constants::feature_bits::FAST_QUALITY_SHIFT)
    }

    /// Decode `VideoQuality` from `HandshakeClient::feature_bits` when `FAST_START` is set.
    pub const fn from_fast_feature_bits(bits: u64) -> Option<Self> {
        if bits & crate::constants::feature_bits::FAST_START == 0 {
            return None;
        }
        match (bits >> crate::constants::feature_bits::FAST_QUALITY_SHIFT) & 0b11 {
            0 => Some(Self::Low),
            1 => Some(Self::Standard),
            2 => Some(Self::High),
            _ => Some(Self::Ultra),
        }
    }

    pub fn min_height(self) -> u32 {
        if self == Self::Low { 480 } else { 540 }
    }

    pub fn max_dimensions(self) -> (u32, u32) {
        match self {
            Self::Low => (1280, 720),
            Self::Standard => (1920, 1080),
            Self::High => (2560, 1440),
            Self::Ultra => (3840, 2160),
        }
    }

    pub fn fit_dimensions(self, width: u32, height: u32) -> (u32, u32) {
        let (long, short) = self.max_dimensions();
        let (max_w, max_h) = if width >= height {
            (long, short)
        } else {
            (short, long)
        };
        let scale = (f64::from(max_w) / f64::from(width.max(1)))
            .min(f64::from(max_h) / f64::from(height.max(1)))
            .min(1.);
        (
            ((f64::from(width) * scale) as u32 & !1).max(2),
            ((f64::from(height) * scale) as u32 & !1).max(2),
        )
    }

    pub fn minimum_scale(self, width: u32, height: u32) -> f32 {
        (self.min_height() as f32 / width.min(height).max(1) as f32).min(1.)
    }

    /// Initial LAN budget grows with actual source pixels and refresh rate.
    /// The adaptive controller lowers it when delivery cannot sustain the rate.
    pub fn bitrate_kbps(self, width: u32, height: u32, fps: u8) -> u32 {
        let (w, h) = self.fit_dimensions(width, height);
        (u64::from(w) * u64::from(h) * u64::from(fps.max(1)) / 5000)
            .clamp(1000, u64::from(MAX_VIDEO_BITRATE_KBPS)) as u32
    }
}

/// Limit H.264 to the Level 5.2 macroblock rate understood by OpenH264.
/// Use common refresh rates near the limit, including for portrait capture.
pub fn h264_fps_limit(width: u32, height: u32) -> u8 {
    let blocks = u64::from(width.div_ceil(16)) * u64::from(height.div_ceil(16));
    let limit = 2_073_600 / blocks.max(1);
    [240, 165, 144, 120, 90, 75, 60, 30]
        .into_iter()
        .find(|&fps| u64::from(fps) <= limit)
        .unwrap_or(1)
}

impl crate::VideoParams {
    pub fn limit_h264(&mut self, width: u32, height: u32) {
        if self.codec == crate::CodecId::H264 {
            let limit = h264_fps_limit(width, height);
            if self.max_fps > limit {
                self.max_fps = limit;
                self.max_bitrate_kbps = self
                    .max_bitrate_kbps
                    .min(VideoQuality::Ultra.bitrate_kbps(width, height, limit));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn level_52_respects_macroblock_padding_and_orientation() {
        for (w, h, expected) in [
            (3840, 2160, 60),
            (2560, 1440, 144),
            (1920, 1080, 240),
            (3024, 1964, 75),
        ] {
            assert_eq!(h264_fps_limit(w, h), expected);
            assert_eq!(h264_fps_limit(h, w), expected);
        }
        let mut video = crate::VideoParams {
            codec: crate::CodecId::H264,
            max_fps: 120,
            max_bitrate_kbps: 199_065,
            initial_scale: 1.0,
        };
        video.limit_h264(3840, 2160);
        assert_eq!((video.max_fps, video.max_bitrate_kbps), (60, 99_532));
        video.limit_h264(1920, 1080);
        assert_eq!(video.max_fps, 60);
    }

    #[test]
    fn fast_feature_bits_round_trip_all_tiers() {
        assert_eq!(VideoQuality::from_fast_feature_bits(0), None);
        for q in VideoQuality::ALL {
            let bits = q.to_fast_feature_bits() | crate::constants::feature_bits::DYNAMIC_VIDEO;
            assert_eq!(VideoQuality::from_fast_feature_bits(bits), Some(q));
        }
    }

    #[test]
    fn ceilings_preserve_aspect_orientation_and_source_detail() {
        for q in VideoQuality::ALL {
            let (w, h) = q.max_dimensions();
            assert_eq!(q.fit_dimensions(7680, 4320), (w, h));
            assert_eq!(q.fit_dimensions(4320, 7680), (h, w));
            assert_eq!(q.fit_dimensions(640, 360), (640, 360));
            assert_eq!(
                (h as f32 * q.minimum_scale(w, h)).round() as u32,
                q.min_height()
            );
        }
        assert_eq!(VideoQuality::Ultra.fit_dimensions(5120, 1440), (3840, 1080));
        assert!(VideoQuality::Ultra.bitrate_kbps(3840, 2160, 120) > 150_000);
    }
}
