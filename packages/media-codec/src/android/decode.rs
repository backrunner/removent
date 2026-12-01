use super::yuv::{COLOR_FORMAT_YUV420_SEMIPLANAR, yuv420_to_bgra};
use super::{DecodedBgra, OwnedCodec, OwnedFormat, VideoError, check_status};
use crate::av1::Av1Decoder;
use removent_proto::CodecId;
use std::ffi::CStr;
use std::ptr;
use std::sync::{Arc, Mutex, mpsc};

struct HardwareDecoder {
    codec: OwnedCodec,
    width: usize,
    height: usize,
    stride: usize,
    slice_height: usize,
    color_format: i32,
}

impl HardwareDecoder {
    fn new(
        codec_id: CodecId,
        width: usize,
        height: usize,
        params: &[Vec<u8>],
    ) -> Result<Self, VideoError> {
        let mime: &CStr = match codec_id {
            CodecId::H264 => c"video/avc",
            CodecId::Hevc => c"video/hevc",
            _ => return Err(VideoError::Unsupported),
        };
        let raw = unsafe { ndk_sys::AMediaCodec_createDecoderByType(mime.as_ptr()) };
        if raw.is_null() {
            return Err(VideoError::Unsupported);
        }
        let codec = OwnedCodec(raw);
        let fmt = OwnedFormat::new()?;
        fmt.set_str(c"mime", mime);
        fmt.set_i32(c"width", width as i32);
        fmt.set_i32(c"height", height as i32);
        if !params.is_empty() {
            let mut csd = Vec::new();
            for p in params {
                csd.extend_from_slice(&[0, 0, 0, 1]);
                csd.extend_from_slice(p);
            }
            fmt.set_buffer(c"csd-0", &csd);
        }
        check_status(unsafe {
            ndk_sys::AMediaCodec_configure(codec.0, fmt.0, ptr::null_mut(), ptr::null_mut(), 0)
        })?;
        check_status(unsafe { ndk_sys::AMediaCodec_start(codec.0) })?;
        Ok(Self {
            codec,
            width,
            height,
            stride: width,
            slice_height: height,
            color_format: COLOR_FORMAT_YUV420_SEMIPLANAR,
        })
    }

    fn refresh_output_format(&mut self) {
        let fmt = unsafe { ndk_sys::AMediaCodec_getOutputFormat(self.codec.0) };
        if fmt.is_null() {
            return;
        }
        let fmt = OwnedFormat(fmt);
        let mut val = 0i32;
        if unsafe { ndk_sys::AMediaFormat_getInt32(fmt.0, c"stride".as_ptr(), &mut val) } && val > 0
        {
            self.stride = val as usize;
        }
        if unsafe { ndk_sys::AMediaFormat_getInt32(fmt.0, c"slice-height".as_ptr(), &mut val) }
            && val > 0
        {
            self.slice_height = val as usize;
        }
        if unsafe { ndk_sys::AMediaFormat_getInt32(fmt.0, c"color-format".as_ptr(), &mut val) } {
            self.color_format = val;
        }
    }

    fn decode(
        &mut self,
        bytes: &[u8],
        pts_us: i64,
        emit: &dyn Fn(DecodedBgra),
    ) -> Result<(), VideoError> {
        let idx = unsafe { ndk_sys::AMediaCodec_dequeueInputBuffer(self.codec.0, 10_000) };
        if idx >= 0 {
            let mut cap = 0usize;
            let buf = unsafe {
                ndk_sys::AMediaCodec_getInputBuffer(self.codec.0, idx as usize, &mut cap)
            };
            if buf.is_null() || cap < bytes.len() {
                return Err(VideoError::Surface(
                    "AMediaCodec decoder input buffer too small".into(),
                ));
            }
            unsafe {
                ptr::copy_nonoverlapping(bytes.as_ptr(), buf, bytes.len());
            }
            check_status(unsafe {
                ndk_sys::AMediaCodec_queueInputBuffer(
                    self.codec.0,
                    idx as usize,
                    0,
                    bytes.len(),
                    pts_us.max(0) as u64,
                    0,
                )
            })?;
        }
        self.drain(emit)
    }

    fn drain(&mut self, emit: &dyn Fn(DecodedBgra)) -> Result<(), VideoError> {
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
            if idx == ndk_sys::AMEDIACODEC_INFO_OUTPUT_FORMAT_CHANGED as isize {
                self.refresh_output_format();
                continue;
            }
            if idx == ndk_sys::AMEDIACODEC_INFO_OUTPUT_BUFFERS_CHANGED as isize {
                continue;
            }
            if idx < 0 {
                return Err(VideoError::MediaCodec(idx as i32));
            }
            let mut cap = 0usize;
            let buf = unsafe {
                ndk_sys::AMediaCodec_getOutputBuffer(self.codec.0, idx as usize, &mut cap)
            };
            let end = (info.offset.max(0) as usize).saturating_add(info.size.max(0) as usize);
            if !buf.is_null() && end <= cap && info.size > 0 {
                let raw = unsafe {
                    std::slice::from_raw_parts(
                        buf.add(info.offset.max(0) as usize),
                        info.size as usize,
                    )
                };
                let bgra = yuv420_to_bgra(
                    raw,
                    self.width,
                    self.height,
                    self.stride,
                    self.slice_height,
                    self.color_format,
                );
                emit(DecodedBgra {
                    surface: None,
                    data: bgra,
                    pts_us: info.presentationTimeUs,
                });
            }
            unsafe {
                let _ = ndk_sys::AMediaCodec_releaseOutputBuffer(self.codec.0, idx as usize, false);
            }
        }
        Ok(())
    }
}

enum DecoderBackend {
    Hardware(HardwareDecoder),
    H264Sw(openh264::decoder::Decoder),
    Av1(Av1Decoder),
}

pub struct VideoDecoder {
    decoder: Mutex<DecoderBackend>,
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
        let backend = match codec {
            CodecId::H264 => match HardwareDecoder::new(codec, width, height, params) {
                Ok(hw) => DecoderBackend::Hardware(hw),
                Err(error) => {
                    tracing::warn!(%error, "AMediaCodec H264 decoder unavailable; falling back to OpenH264");
                    let mut d = openh264::decoder::Decoder::new()?;
                    for p in params {
                        let mut bytes = vec![0, 0, 0, 1];
                        bytes.extend(p);
                        d.decode(&bytes)?;
                    }
                    DecoderBackend::H264Sw(d)
                }
            },
            CodecId::Hevc => {
                DecoderBackend::Hardware(HardwareDecoder::new(codec, width, height, params)?)
            }
            CodecId::Av1 => DecoderBackend::Av1(Av1Decoder::new(width, height)?),
        };
        Ok(Self {
            decoder: Mutex::new(backend),
            width,
            height,
            output: Arc::new(output),
            rx: Mutex::new(mpsc::channel().1),
        })
    }

    pub fn dimensions(&self) -> (usize, usize) {
        (self.width, self.height)
    }

    pub fn try_recv_decoded(&self) -> Option<DecodedBgra> {
        self.rx.lock().unwrap().try_recv().ok()
    }

    pub fn decode_annexb(&self, bytes: &[u8], pts_us: i64) -> Result<(), VideoError> {
        use openh264::formats::YUVSource;
        match &mut *self.decoder.lock().unwrap() {
            DecoderBackend::Hardware(hw) => hw.decode(bytes, pts_us, &*self.output),
            DecoderBackend::Av1(d) => {
                for frame in d.decode(bytes, pts_us)? {
                    (self.output)(frame);
                }
                Ok(())
            }
            DecoderBackend::H264Sw(d) => {
                if let Some(yuv) = d.decode(bytes)? {
                    if yuv.dimensions() != (self.width, self.height) {
                        return Err(VideoError::Surface(
                            "decoded dimensions differ from negotiated frame".into(),
                        ));
                    }
                    let mut rgba = vec![0; self.width * self.height * 4];
                    yuv.write_rgba8(&mut rgba);
                    for p in rgba.chunks_exact_mut(4) {
                        p.swap(0, 2);
                    }
                    (self.output)(DecodedBgra {
                        surface: None,
                        data: rgba,
                        pts_us,
                    });
                }
                Ok(())
            }
        }
    }

    pub fn flush(&self) -> Result<(), VideoError> {
        match &mut *self.decoder.lock().unwrap() {
            DecoderBackend::Hardware(hw) => hw.drain(&*self.output),
            DecoderBackend::Av1(d) => {
                for frame in d.flush()? {
                    (self.output)(frame);
                }
                Ok(())
            }
            DecoderBackend::H264Sw(_) => Ok(()),
        }
    }
}
