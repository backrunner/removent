//! removent-media-codec: VideoToolbox/AV1 video codecs and Opus audio codec.

pub mod audio;
mod av1;
#[cfg(target_vendor = "apple")]
pub mod cm_ffi;
#[cfg(target_vendor = "apple")]
mod compat_decompression;
pub mod scale;
#[cfg(target_vendor = "apple")]
pub mod video;
#[cfg(target_os = "android")]
#[path = "android/mod.rs"]
pub mod video;
#[cfg(not(any(target_vendor = "apple", target_os = "android")))]
#[path = "portable.rs"]
pub mod video;

/// Limit quantization damage to screen text. A codec guardrail, not a
/// perceptual guarantee for every font, display scale or chroma pattern.
pub const SCREEN_MAX_FRAME_QP: i32 = 28;
/// Tighter quantizer ceiling used for post-motion refinement frames once
/// screen activity settles.
pub const SCREEN_REFINEMENT_FRAME_QP: i32 = 20;
/// Temporarily relaxed quantizer ceiling during high-motion WAN bursts so
/// resolution and motion stay smooth until a settle refinement frame sharpens
/// text back to full crispness.
pub const SCREEN_MOTION_FRAME_QP: i32 = 34;

pub use audio::{Application, AudioDecoder, AudioEncoder, AudioError, FRAME_SAMPLES_PER_CHANNEL};
pub use video::{
    AV1_CODEC_TYPE, Av1HardwareSupport, DecodedBgra, EncodedVideoFrame, VideoDecoder, VideoEncoder,
    VideoError, annexb_has_idr, av1_hardware_support, avcc_to_annexb, extract_param_sets,
    hevc_hardware_support, split_annexb_nals,
};

#[cfg(target_vendor = "apple")]
pub use apple_cf::cv::CVPixelBuffer as NativePixelBuffer;
#[cfg(not(target_vendor = "apple"))]
#[derive(Debug, Clone)]
pub enum NativePixelBuffer {}
