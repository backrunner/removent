//! H.264 and AV1 software codecs, with optional Windows DXVA decoding.
#[cfg(windows)]
#[path = "windows/mod.rs"]
mod dxva;
use crate::av1::{Av1Decoder, Av1Encoder};
use removent_proto::CodecId;
use std::sync::{Arc, Mutex, mpsc};
#[path = "video/annexb.rs"]
mod annexb;
pub use annexb::{annexb_has_idr, avcc_to_annexb, extract_param_sets, split_annexb_nals};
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
pub fn hevc_hardware_support() -> (bool, bool) {
    #[cfg(windows)]
    return (dxva::hevc_probe(), false);
    #[cfg(not(windows))]
    (false, false)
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
pub struct VideoEncoder {
    h264: Option<H264Encoder>,
    av1: Option<Av1Encoder>,
    width: usize,
    height: usize,
    fps: u8,
    bitrate: u32,
    params: Option<Vec<Vec<u8>>>,
}

struct H264Encoder {
    encoder: openh264::encoder::Encoder,
    yuv: Option<openh264::formats::YUVBuffer>,
    initialized: bool,
}

impl VideoEncoder {
    pub fn new(
        codec: CodecId,
        width: usize,
        height: usize,
        bitrate: u32,
        fps: u8,
    ) -> Result<Self, VideoError> {
        if width == 0
            || height == 0
            || fps == 0
            || !width.is_multiple_of(2)
            || !height.is_multiple_of(2)
        {
            return Err(VideoError::Surface("invalid video geometry".into()));
        }
        let (h264, av1) = match codec {
            CodecId::H264 => (
                Some(H264Encoder {
                    encoder: Self::new_h264(bitrate, fps)?,
                    yuv: None,
                    initialized: false,
                }),
                None,
            ),
            CodecId::Av1 => (None, Some(Av1Encoder::new(width, height, bitrate, fps)?)),
            _ => return Err(VideoError::Unsupported),
        };
        Ok(Self {
            h264,
            av1,
            width,
            height,
            fps,
            bitrate,
            params: None,
        })
    }
    fn new_h264(bitrate: u32, fps: u8) -> Result<openh264::encoder::Encoder, VideoError> {
        use openh264::encoder::*;
        let config = EncoderConfig::new()
            .usage_type(UsageType::ScreenContentRealTime)
            .bitrate(BitRate::from_bps(bitrate.saturating_mul(1000)))
            .max_frame_rate(FrameRate::from_hz(f32::from(fps.max(1))))
            .profile(Profile::High)
            .qp(QpRange::new(10, 34))
            .long_term_reference(true)
            .intra_frame_period(IntraFramePeriod::from_num_frames(
                u32::from(fps.max(1)).saturating_mul(60),
            ))
            .vui(VuiConfig::bt709());
        Ok(Encoder::with_api_config(
            openh264::OpenH264API::from_source(),
            config,
        )?)
    }
    pub fn hardware_accelerated(&self) -> bool {
        false
    }
    pub fn quality_ceiling_supported(&self) -> bool {
        self.av1.is_some()
    }
    pub fn width(&self) -> usize {
        self.width
    }
    pub fn height(&self) -> usize {
        self.height
    }
    pub fn parameter_sets(&self) -> Option<&[Vec<u8>]> {
        self.params.as_deref()
    }
    pub fn request_keyframe(&mut self) {
        if let Some(e) = &mut self.h264 {
            e.encoder.force_intra_frame();
        }
        if let Some(e) = &mut self.av1 {
            e.request_keyframe();
        }
    }
    pub fn set_bitrate_kbps(&mut self, bitrate: u32) -> Result<(), VideoError> {
        let bitrate = bitrate.max(1);
        if let Some(e) = &mut self.av1 {
            e.set_bitrate_kbps(bitrate)?;
            self.bitrate = bitrate;
            return Ok(());
        }
        if bitrate == self.bitrate {
            return Ok(());
        }
        let h264 = self.h264.as_mut().unwrap();
        if !h264.initialized {
            h264.encoder = Self::new_h264(bitrate, self.fps)?;
            self.bitrate = bitrate;
            return Ok(());
        }
        #[repr(C)]
        #[allow(dead_code)]
        struct BitrateInfo {
            layer: std::ffi::c_int,
            bitrate: std::ffi::c_int,
        }
        const ENCODER_OPTION_BITRATE: std::ffi::c_int = 5;
        const ENCODER_OPTION_MAX_BITRATE: std::ffi::c_int = 6;
        const SPATIAL_LAYER_0: std::ffi::c_int = 0;
        const SPATIAL_LAYER_ALL: std::ffi::c_int = 4;
        let bps = bitrate.saturating_mul(1000).min(i32::MAX as u32) as std::ffi::c_int;
        let mut max_layer0 = BitrateInfo {
            layer: SPATIAL_LAYER_0,
            bitrate: bps,
        };
        let mut max_all = BitrateInfo {
            layer: SPATIAL_LAYER_ALL,
            bitrate: bps,
        };
        let mut target_all = BitrateInfo {
            layer: SPATIAL_LAYER_ALL,
            bitrate: bps,
        };
        // SAFETY: `h264.initialized` guarantees OpenH264's encoder context has been
        // initialized, and `BitrateInfo` matches OpenH264's C `SBitrateInfo` layout.
        unsafe {
            let raw = h264.encoder.raw_api();
            if bitrate > self.bitrate {
                let _ = raw.set_option(ENCODER_OPTION_MAX_BITRATE, (&raw mut max_layer0).cast());
                let _ = raw.set_option(ENCODER_OPTION_MAX_BITRATE, (&raw mut max_all).cast());
                let _ = raw.set_option(ENCODER_OPTION_BITRATE, (&raw mut target_all).cast());
            } else {
                let _ = raw.set_option(ENCODER_OPTION_BITRATE, (&raw mut target_all).cast());
                let _ = raw.set_option(ENCODER_OPTION_MAX_BITRATE, (&raw mut max_layer0).cast());
                let _ = raw.set_option(ENCODER_OPTION_MAX_BITRATE, (&raw mut max_all).cast());
            }
        }
        self.bitrate = bitrate;
        Ok(())
    }

    pub fn set_expected_frame_rate(&mut self, fps: f64) -> Result<(), VideoError> {
        let clamped = (fps.round() as u8).clamp(1, removent_proto::MAX_VIDEO_FPS);
        if clamped == self.fps {
            return Ok(());
        }
        self.fps = clamped;
        if let Some(h264) = &mut self.h264 {
            if !h264.initialized {
                h264.encoder = Self::new_h264(self.bitrate, clamped)?;
            } else {
                const ENCODER_OPTION_FRAME_RATE: std::ffi::c_int = 4;
                let mut hz = f32::from(clamped);
                // SAFETY: `h264.initialized` guarantees the encoder is initialized and
                // `ENCODER_OPTION_FRAME_RATE` expects a pointer to `float` (`f32`).
                unsafe {
                    let _ = h264
                        .encoder
                        .raw_api()
                        .set_option(ENCODER_OPTION_FRAME_RATE, (&raw mut hz).cast());
                }
            }
        }
        Ok(())
    }

    pub fn set_max_frame_qp(&mut self, _max_qp: i32) -> Result<(), VideoError> {
        Ok(())
    }

    pub fn set_speed_priority(&mut self, _prefer_speed: bool) {}
    pub fn flush(&mut self) -> Result<Vec<EncodedVideoFrame>, VideoError> {
        self.av1.as_mut().map_or(Ok(vec![]), |e| e.flush())
    }
    pub fn encode_bgra(
        &mut self,
        bgra: &[u8],
        pts_us: i64,
    ) -> Result<Vec<EncodedVideoFrame>, VideoError> {
        let need = self.width * self.height * 4;
        if bgra.len() != need {
            return Err(VideoError::PixelSizeMismatch {
                need,
                got: bgra.len(),
            });
        }
        if let Some(e) = &mut self.av1 {
            return e.encode_bgra(bgra, pts_us);
        }
        let h264 = self.h264.as_mut().unwrap();
        let pixels = openh264::formats::BgraSliceU8::new(bgra, (self.width, self.height));
        let yuv = h264
            .yuv
            .get_or_insert_with(|| openh264::formats::YUVBuffer::new(self.width, self.height));
        yuv.read_bgra8(pixels);
        let data = h264.encoder.encode(yuv)?.to_vec();
        h264.initialized = true;
        if data.is_empty() {
            return Ok(vec![]);
        }
        let keyframe = annexb_has_idr(&data, false);
        if keyframe {
            self.params = Some(extract_param_sets(&data, false));
        }
        Ok(vec![EncodedVideoFrame {
            data,
            pts_us,
            keyframe,
        }])
    }
    pub fn encode_native(
        &mut self,
        buffer: &crate::NativePixelBuffer,
        _pts: i64,
    ) -> Result<Vec<EncodedVideoFrame>, VideoError> {
        match *buffer {}
    }
}
fn software_h264(params: &[Vec<u8>]) -> Result<Decoder, VideoError> {
    let mut d = openh264::decoder::Decoder::new()?;
    for p in params {
        let mut bytes = vec![0, 0, 0, 1];
        bytes.extend(p);
        d.decode(&bytes)?;
    }
    Ok(Decoder::H264(d))
}
enum Decoder {
    #[cfg(windows)]
    Direct3D(dxva::Worker, CodecId),
    H264(openh264::decoder::Decoder),
    Av1(Av1Decoder),
}
pub struct VideoDecoder {
    decoder: Mutex<Decoder>,
    width: usize,
    height: usize,
    output: Arc<dyn Fn(DecodedBgra) + Send + Sync>,
    rx: Mutex<mpsc::Receiver<DecodedBgra>>,
}
impl VideoDecoder {
    pub fn new(
        codec: CodecId,
        width: usize,
        height: usize,
        params: &[Vec<u8>],
    ) -> Result<Self, VideoError> {
        let (tx, rx) = mpsc::channel();
        let mut d = Self::with_output(codec, width, height, params, move |f| {
            let _ = tx.send(f);
        })?;
        d.rx = Mutex::new(rx);
        Ok(d)
    }
    pub fn with_output(
        codec: CodecId,
        width: usize,
        height: usize,
        params: &[Vec<u8>],
        output: impl Fn(DecodedBgra) + Send + Sync + 'static,
    ) -> Result<Self, VideoError> {
        Self::with_surface_output(codec, width, height, params, false, output)
    }
    pub fn with_surface_output(
        codec: CodecId,
        width: usize,
        height: usize,
        params: &[Vec<u8>],
        _native: bool,
        output: impl Fn(DecodedBgra) + Send + Sync + 'static,
    ) -> Result<Self, VideoError> {
        Self::with_backend(codec, width, height, params, true, output)
    }
    /// Keep a failed Windows H.264 backend disabled across IDR rebuilds.
    pub fn with_backend(
        codec: CodecId,
        width: usize,
        height: usize,
        params: &[Vec<u8>],
        _hardware: bool,
        output: impl Fn(DecodedBgra) + Send + Sync + 'static,
    ) -> Result<Self, VideoError> {
        let decoder = match codec {
            #[cfg(windows)]
            CodecId::H264 if !_hardware => software_h264(params)?,
            #[cfg(windows)]
            CodecId::H264 | CodecId::Hevc => match dxva::Worker::start(codec, width, height) {
                Ok(worker) => Decoder::Direct3D(worker, codec),
                Err(e) if codec == CodecId::H264 => {
                    tracing::debug!(%e,"DXVA unavailable, using OpenH264");
                    software_h264(params)?
                }
                Err(e) => return Err(e),
            },
            #[cfg(not(windows))]
            CodecId::H264 => software_h264(params)?,
            CodecId::Av1 => Decoder::Av1(Av1Decoder::new(width, height)?),
            #[cfg(not(windows))]
            _ => return Err(VideoError::Unsupported),
        };
        Ok(Self {
            decoder: Mutex::new(decoder),
            width,
            height,
            output: Arc::new(output),
            rx: Mutex::new(mpsc::channel().1),
        })
    }
    #[cfg(windows)]
    pub fn using_dxva(&self) -> bool {
        matches!(*self.decoder.lock().unwrap(), Decoder::Direct3D(..))
    }
    pub fn dimensions(&self) -> (usize, usize) {
        (self.width, self.height)
    }
    pub fn try_recv_decoded(&self) -> Option<DecodedBgra> {
        self.rx.lock().unwrap().try_recv().ok()
    }
    pub fn decode_annexb(&self, bytes: &[u8], pts_us: i64) -> Result<(), VideoError> {
        use openh264::formats::YUVSource;
        let mut decoder = self.decoder.lock().unwrap();
        #[cfg(windows)]
        if let Decoder::Direct3D(worker, codec) = &*decoder {
            match worker.decode(bytes, pts_us) {
                Ok(frame) => {
                    (self.output)(frame);
                    return Ok(());
                }
                Err(e) if *codec == CodecId::H264 && annexb_has_idr(bytes, false) => {
                    tracing::warn!(%e,"DXVA rejected keyframe, using OpenH264");
                    *decoder = software_h264(&extract_param_sets(bytes, false))?;
                }
                Err(e) => return Err(e),
            }
        }
        match &mut *decoder {
            #[cfg(windows)]
            Decoder::Direct3D(..) => unreachable!(),
            Decoder::Av1(d) => {
                for frame in d.decode(bytes, pts_us)? {
                    (self.output)(frame);
                }
            }
            Decoder::H264(d) => {
                if let Some(yuv) = d.decode(bytes)? {
                    if yuv.dimensions() != (self.width, self.height) {
                        return Err(VideoError::Surface(
                            "decoded dimensions differ from negotiated frame".into(),
                        ));
                    }
                    // Both desktop encoders signal BT.709. Convert straight
                    // into the viewer format, avoiding a second 32 MiB pass
                    // to swap red and blue for every 4K software frame.
                    let (ys, us, vs) = yuv.strides();
                    let mut data = vec![0; self.width * self.height * 4];
                    yuv::yuv420_to_bgra(
                        &yuv::YuvPlanarImage {
                            y_plane: yuv.y(),
                            y_stride: ys as u32,
                            u_plane: yuv.u(),
                            u_stride: us as u32,
                            v_plane: yuv.v(),
                            v_stride: vs as u32,
                            width: self.width as u32,
                            height: self.height as u32,
                        },
                        &mut data,
                        self.width as u32 * 4,
                        yuv::YuvRange::Limited,
                        yuv::YuvStandardMatrix::Bt709,
                    )
                    .map_err(|e| VideoError::Surface(e.to_string()))?;
                    (self.output)(DecodedBgra {
                        surface: None,
                        data,
                        pts_us,
                    });
                }
            }
        }
        Ok(())
    }
    pub fn flush(&self) -> Result<(), VideoError> {
        if let Decoder::Av1(d) = &mut *self.decoder.lock().unwrap() {
            for frame in d.flush()? {
                (self.output)(frame);
            }
        }
        Ok(())
    }
}
