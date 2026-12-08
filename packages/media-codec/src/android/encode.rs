use super::yuv::{COLOR_FORMAT_YUV420_PLANAR, COLOR_FORMAT_YUV420_SEMIPLANAR, bgra_to_yuv420};
use super::{
    EncodedVideoFrame, OwnedCodec, OwnedFormat, VideoError, annexb_has_idr, check_status,
    extract_param_sets,
};
use crate::av1::Av1Encoder;
use removent_proto::CodecId;
use std::ffi::CStr;
use std::ptr;

struct HardwareEncoder {
    codec: OwnedCodec,
    hevc: bool,
    color_format: i32,
    width: usize,
    height: usize,
    codec_config: Option<Vec<u8>>,
}

impl HardwareEncoder {
    fn new(
        codec_id: CodecId,
        width: usize,
        height: usize,
        bitrate_kbps: u32,
        fps: u8,
    ) -> Result<Self, VideoError> {
        let (mime, hevc): (&CStr, bool) = match codec_id {
            CodecId::H264 => (c"video/avc", false),
            CodecId::Hevc => (c"video/hevc", true),
            _ => return Err(VideoError::Unsupported),
        };
        for color_format in [COLOR_FORMAT_YUV420_SEMIPLANAR, COLOR_FORMAT_YUV420_PLANAR] {
            let raw = unsafe { ndk_sys::AMediaCodec_createEncoderByType(mime.as_ptr()) };
            if raw.is_null() {
                return Err(VideoError::Unsupported);
            }
            let codec = OwnedCodec(raw);
            let fmt = OwnedFormat::new()?;
            fmt.set_str(c"mime", mime);
            fmt.set_i32(c"width", width as i32);
            fmt.set_i32(c"height", height as i32);
            fmt.set_i32(c"color-format", color_format);
            fmt.set_i32(
                c"bitrate",
                bitrate_kbps.saturating_mul(1000).min(i32::MAX as u32) as i32,
            );
            fmt.set_i32(c"frame-rate", i32::from(fps.max(1)));
            // Reliable QUIC + KeyframeRequest on demand: avoid periodic 2s IDR spikes on WAN.
            fmt.set_i32(c"i-frame-interval", 60);
            let cfg_status = unsafe {
                ndk_sys::AMediaCodec_configure(
                    codec.0,
                    fmt.0,
                    ptr::null_mut(),
                    ptr::null_mut(),
                    ndk_sys::AMEDIACODEC_CONFIGURE_FLAG_ENCODE as u32,
                )
            };
            if cfg_status == ndk_sys::media_status_t::AMEDIA_OK
                && check_status(unsafe { ndk_sys::AMediaCodec_start(codec.0) }).is_ok()
            {
                return Ok(Self {
                    codec,
                    hevc,
                    color_format,
                    width,
                    height,
                    codec_config: None,
                });
            }
        }
        Err(VideoError::Surface(
            "AMediaCodec encoder configure failed".into(),
        ))
    }

    fn request_keyframe(&self) {
        if let Ok(fmt) = OwnedFormat::new() {
            fmt.set_i32(c"request-sync", 0);
            unsafe {
                let _ = ndk_sys::AMediaCodec_setParameters(self.codec.0, fmt.0);
            }
        }
    }

    fn set_bitrate_kbps(&self, bitrate: u32) -> Result<(), VideoError> {
        let fmt = OwnedFormat::new()?;
        fmt.set_i32(
            c"video-bitrate",
            bitrate.saturating_mul(1000).min(i32::MAX as u32) as i32,
        );
        check_status(unsafe { ndk_sys::AMediaCodec_setParameters(self.codec.0, fmt.0) })
    }

    fn encode_bgra(
        &mut self,
        bgra: &[u8],
        pts_us: i64,
        params_out: &mut Option<Vec<Vec<u8>>>,
    ) -> Result<Vec<EncodedVideoFrame>, VideoError> {
        let idx = unsafe { ndk_sys::AMediaCodec_dequeueInputBuffer(self.codec.0, 10_000) };
        if idx >= 0 {
            let mut out_size = 0usize;
            let buf = unsafe {
                ndk_sys::AMediaCodec_getInputBuffer(self.codec.0, idx as usize, &mut out_size)
            };
            let need_yuv = self.width * self.height * 3 / 2;
            if buf.is_null() || out_size < need_yuv {
                return Err(VideoError::Surface(
                    "AMediaCodec input buffer too small".into(),
                ));
            }
            let slice = unsafe { std::slice::from_raw_parts_mut(buf, out_size) };
            let written = bgra_to_yuv420(bgra, self.width, self.height, self.color_format, slice);
            check_status(unsafe {
                ndk_sys::AMediaCodec_queueInputBuffer(
                    self.codec.0,
                    idx as usize,
                    0,
                    written,
                    pts_us.max(0) as u64,
                    0,
                )
            })?;
        }
        self.drain_outputs(params_out)
    }

    fn drain_outputs(
        &mut self,
        params_out: &mut Option<Vec<Vec<u8>>>,
    ) -> Result<Vec<EncodedVideoFrame>, VideoError> {
        let mut frames = Vec::new();
        loop {
            let mut info = ndk_sys::AMediaCodecBufferInfo {
                offset: 0,
                size: 0,
                presentationTimeUs: 0,
                flags: 0,
            };
            let idx =
                unsafe { ndk_sys::AMediaCodec_dequeueOutputBuffer(self.codec.0, &mut info, 2_000) };
            if idx == ndk_sys::AMEDIACODEC_INFO_TRY_AGAIN_LATER as isize {
                break;
            }
            if idx == ndk_sys::AMEDIACODEC_INFO_OUTPUT_FORMAT_CHANGED as isize
                || idx == ndk_sys::AMEDIACODEC_INFO_OUTPUT_BUFFERS_CHANGED as isize
            {
                continue;
            }
            if idx < 0 {
                return Err(VideoError::MediaCodec(idx as i32));
            }
            let mut out_size = 0usize;
            let buf = unsafe {
                ndk_sys::AMediaCodec_getOutputBuffer(self.codec.0, idx as usize, &mut out_size)
            };
            let end = (info.offset.max(0) as usize).saturating_add(info.size.max(0) as usize);
            if !buf.is_null() && end <= out_size && info.size > 0 {
                let raw = unsafe {
                    std::slice::from_raw_parts(
                        buf.add(info.offset.max(0) as usize),
                        info.size as usize,
                    )
                };
                if info.flags & (ndk_sys::AMEDIACODEC_BUFFER_FLAG_CODEC_CONFIG as u32) != 0 {
                    let sets = extract_param_sets(raw, self.hevc);
                    if !sets.is_empty() {
                        *params_out = Some(sets);
                    }
                    self.codec_config = Some(raw.to_vec());
                } else {
                    let keyframe = info.flags & (ndk_sys::AMEDIACODEC_BUFFER_FLAG_KEY_FRAME as u32)
                        != 0
                        || annexb_has_idr(raw, self.hevc);
                    let mut data = Vec::with_capacity(
                        raw.len() + self.codec_config.as_ref().map_or(0, Vec::len),
                    );
                    if keyframe
                        && extract_param_sets(raw, self.hevc).is_empty()
                        && let Some(csd) = &self.codec_config
                    {
                        data.extend_from_slice(csd);
                    }
                    data.extend_from_slice(raw);
                    if keyframe {
                        let sets = extract_param_sets(&data, self.hevc);
                        if !sets.is_empty() {
                            *params_out = Some(sets);
                        }
                    }
                    frames.push(EncodedVideoFrame {
                        data,
                        pts_us: info.presentationTimeUs,
                        keyframe,
                    });
                }
            }
            unsafe {
                let _ = ndk_sys::AMediaCodec_releaseOutputBuffer(self.codec.0, idx as usize, false);
            }
        }
        Ok(frames)
    }
}

struct OpenH264Fallback {
    encoder: openh264::encoder::Encoder,
    yuv: Option<openh264::formats::YUVBuffer>,
}

enum Backend {
    Hardware(HardwareEncoder),
    H264Sw(OpenH264Fallback),
    Av1(Av1Encoder),
}

pub struct VideoEncoder {
    backend: Backend,
    width: usize,
    height: usize,
    fps: u8,
    bitrate: u32,
    params: Option<Vec<Vec<u8>>>,
}

impl VideoEncoder {
    pub fn new(
        codec: CodecId,
        width: usize,
        height: usize,
        bitrate: u32,
        fps: u8,
    ) -> Result<Self, VideoError> {
        if width == 0 || height == 0 || fps == 0 || width % 2 != 0 || height % 2 != 0 {
            return Err(VideoError::Surface("invalid video geometry".into()));
        }
        let backend = match codec {
            CodecId::H264 => match HardwareEncoder::new(codec, width, height, bitrate, fps) {
                Ok(hw) => Backend::Hardware(hw),
                Err(error) => {
                    tracing::warn!(%error, "AMediaCodec H264 encoder unavailable; falling back to OpenH264");
                    Backend::H264Sw(OpenH264Fallback {
                        encoder: Self::new_h264(bitrate, fps)?,
                        yuv: None,
                    })
                }
            },
            CodecId::Hevc => {
                Backend::Hardware(HardwareEncoder::new(codec, width, height, bitrate, fps)?)
            }
            CodecId::Av1 => Backend::Av1(Av1Encoder::new(width, height, bitrate, fps)?),
        };
        Ok(Self {
            backend,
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
        matches!(self.backend, Backend::Hardware(_))
    }

    pub fn quality_ceiling_supported(&self) -> bool {
        matches!(self.backend, Backend::Hardware(_) | Backend::Av1(_))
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
        match &mut self.backend {
            Backend::Hardware(hw) => hw.request_keyframe(),
            Backend::H264Sw(sw) => sw.encoder.force_intra_frame(),
            Backend::Av1(av1) => av1.request_keyframe(),
        }
    }

    pub fn set_bitrate_kbps(&mut self, bitrate: u32) -> Result<(), VideoError> {
        if bitrate == self.bitrate {
            return Ok(());
        }
        match &mut self.backend {
            Backend::Hardware(hw) => {
                hw.set_bitrate_kbps(bitrate)?;
                self.bitrate = bitrate;
                Ok(())
            }
            Backend::H264Sw(sw) => {
                sw.encoder = Self::new_h264(bitrate, self.fps)?;
                self.bitrate = bitrate;
                Ok(())
            }
            Backend::Av1(av1) => {
                av1.set_bitrate_kbps(bitrate)?;
                self.bitrate = bitrate;
                Ok(())
            }
        }
    }

    pub fn set_expected_frame_rate(&mut self, fps: f64) -> Result<(), VideoError> {
        self.fps = (fps.round() as u8).clamp(1, removent_proto::MAX_VIDEO_FPS);
        Ok(())
    }

    pub fn set_max_frame_qp(&mut self, _max_qp: i32) -> Result<(), VideoError> {
        Ok(())
    }

    pub fn set_speed_priority(&mut self, _prefer_speed: bool) {}

    pub fn flush(&mut self) -> Result<Vec<EncodedVideoFrame>, VideoError> {
        match &mut self.backend {
            Backend::Hardware(hw) => hw.drain_outputs(&mut self.params),
            Backend::Av1(av1) => av1.flush(),
            Backend::H264Sw(_) => Ok(vec![]),
        }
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
        match &mut self.backend {
            Backend::Hardware(hw) => hw.encode_bgra(bgra, pts_us, &mut self.params),
            Backend::Av1(av1) => av1.encode_bgra(bgra, pts_us),
            Backend::H264Sw(sw) => {
                let pixels = openh264::formats::BgraSliceU8::new(bgra, (self.width, self.height));
                let yuv = sw.yuv.get_or_insert_with(|| {
                    openh264::formats::YUVBuffer::new(self.width, self.height)
                });
                yuv.read_bgra8(pixels);
                let data = sw.encoder.encode(yuv)?.to_vec();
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
        }
    }

    pub fn encode_native(
        &mut self,
        buffer: &crate::NativePixelBuffer,
        _pts: i64,
    ) -> Result<Vec<EncodedVideoFrame>, VideoError> {
        match *buffer {}
    }
}
