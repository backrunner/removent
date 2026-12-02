//! Android hardware NDK AMediaCodec H.264/HEVC + OpenH264/AV1 fallback codecs.

#[path = "../video/annexb.rs"]
mod annexb;
mod decode;
mod encode;
mod yuv;

pub use annexb::{annexb_has_idr, avcc_to_annexb, extract_param_sets, split_annexb_nals};
pub use decode::VideoDecoder;
pub use encode::VideoEncoder;

pub const AV1_CODEC_TYPE: u32 = u32::from_be_bytes(*b"av01");

#[derive(Debug, Clone, Copy)]
pub struct Av1HardwareSupport {
    pub decoder: bool,
    pub encoder: bool,
}

pub fn av1_hardware_support() -> Av1HardwareSupport {
    Av1HardwareSupport {
        decoder: false,
        encoder: false,
    }
}

/// Probes Android NDK `AMediaCodec` for hardware HEVC decoder/encoder availability.
pub fn hevc_hardware_support() -> (bool, bool) {
    static SUPPORT: std::sync::OnceLock<(bool, bool)> = std::sync::OnceLock::new();
    *SUPPORT.get_or_init(|| {
        let dec = unsafe {
            let ptr = ndk_sys::AMediaCodec_createDecoderByType(c"video/hevc".as_ptr());
            if ptr.is_null() {
                false
            } else {
                let _ = ndk_sys::AMediaCodec_delete(ptr);
                true
            }
        };
        let enc = unsafe {
            let ptr = ndk_sys::AMediaCodec_createEncoderByType(c"video/hevc".as_ptr());
            if ptr.is_null() {
                false
            } else {
                let _ = ndk_sys::AMediaCodec_delete(ptr);
                true
            }
        };
        (dec, enc)
    })
}

#[derive(Debug, thiserror::Error)]
pub enum VideoError {
    #[error("H264: {0}")]
    H264(#[from] openh264::Error),
    #[error("unsupported codec")]
    Unsupported,
    #[error("GPU processing: {0}")]
    Gpu(String),
    #[error("surface: {0}")]
    Surface(String),
    #[error("pixel data size mismatch: need {need}, got {got}")]
    PixelSizeMismatch { need: usize, got: usize },
    #[error("video geometry mismatch: expected {expected:?}, got {actual:?}")]
    GeometryMismatch {
        expected: (usize, usize),
        actual: (i32, i32),
    },
    #[error("parameter sets unavailable before first encode")]
    NoParameterSets,
    #[error("core media status {0}")]
    CoreMedia(i32),
    #[error("decode failed with status {0}")]
    DecodeStatus(i32),
    #[error("core media returned null sample buffer")]
    NullSampleBuffer,
    #[error("avcc length prefix invalid")]
    InvalidAvcc,
    #[error("software AV1: {0}")]
    Av1(String),
    #[error("AMediaCodec error {0}")]
    MediaCodec(i32),
}

/// One encoded frame (Annex-B for H264/HEVC, temporal-unit OBUs for AV1).
#[derive(Debug, Clone)]
pub struct EncodedVideoFrame {
    pub data: Vec<u8>,
    pub pts_us: i64,
    pub keyframe: bool,
}

pub struct DecodedBgra {
    pub surface: Option<crate::NativePixelBuffer>,
    pub data: Vec<u8>,
    pub pts_us: i64,
}

pub(crate) struct OwnedFormat(pub(crate) *mut ndk_sys::AMediaFormat);

impl OwnedFormat {
    pub(crate) fn new() -> Result<Self, VideoError> {
        let ptr = unsafe { ndk_sys::AMediaFormat_new() };
        if ptr.is_null() {
            return Err(VideoError::Surface("AMediaFormat_new returned null".into()));
        }
        Ok(Self(ptr))
    }

    pub(crate) fn set_str(&self, key: &std::ffi::CStr, val: &std::ffi::CStr) {
        unsafe { ndk_sys::AMediaFormat_setString(self.0, key.as_ptr(), val.as_ptr()) };
    }

    pub(crate) fn set_i32(&self, key: &std::ffi::CStr, val: i32) {
        unsafe { ndk_sys::AMediaFormat_setInt32(self.0, key.as_ptr(), val) };
    }

    pub(crate) fn set_buffer(&self, key: &std::ffi::CStr, data: &[u8]) {
        unsafe {
            ndk_sys::AMediaFormat_setBuffer(self.0, key.as_ptr(), data.as_ptr().cast(), data.len());
        }
    }
}

impl Drop for OwnedFormat {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                ndk_sys::AMediaFormat_delete(self.0);
            }
        }
    }
}

pub(crate) struct OwnedCodec(pub(crate) *mut ndk_sys::AMediaCodec);
// SAFETY: VideoEncoder and VideoDecoder synchronize all AMediaCodec calls behind
// exclusive &mut or Mutex access; the underlying NDK codec is not accessed concurrently.
unsafe impl Send for OwnedCodec {}

impl Drop for OwnedCodec {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                let _ = ndk_sys::AMediaCodec_stop(self.0);
                let _ = ndk_sys::AMediaCodec_delete(self.0);
            }
        }
    }
}

pub(crate) fn check_status(status: ndk_sys::media_status_t) -> Result<(), VideoError> {
    if status == ndk_sys::media_status_t::AMEDIA_OK {
        Ok(())
    } else {
        Err(VideoError::MediaCodec(status.0))
    }
}
