use super::*;
mod native;
mod preferences;
mod session;

pub(super) use session::encode_maybe_forced;
use session::{EncoderSession, RawEncodedSample, encode_output_callback};

pub struct VideoEncoder {
    session: Option<EncoderSession>,
    pub(super) av1: Option<Av1Encoder>,
    pub(super) codec: removent_proto::CodecId,
    pub(super) width: usize,
    pub(super) height: usize,
    pub(super) bitrate_kbps: u32,
    pub(super) expected_fps: f64,
    pub(super) max_frame_qp: i32,
    pub(super) speed_priority: bool,
    pub(super) param_sets: Option<Vec<Vec<u8>>>,
    pub(super) force_keyframe_pending: bool,
    pub(super) surface: Option<IOSurface>,
    scaler: Option<super::gpu::MetalScaler>,
}

impl VideoEncoder {
    pub fn new(
        codec: removent_proto::CodecId,
        width: usize,
        height: usize,
        bitrate_kbps: u32,
        fps: u8,
    ) -> Result<Self, VideoError> {
        let (session, av1) = if codec == removent_proto::CodecId::Av1 {
            (
                None,
                Some(Av1Encoder::new(width, height, bitrate_kbps, fps)?),
            )
        } else {
            (
                Some(EncoderSession::new(
                    vt_codec(codec),
                    width as i32,
                    height as i32,
                    bitrate_kbps,
                    fps,
                )?),
                None,
            )
        };
        Ok(Self {
            session,
            av1,
            codec,
            width,
            height,
            bitrate_kbps,
            expected_fps: f64::from(fps.max(1)),
            max_frame_qp: SCREEN_MAX_FRAME_QP,
            speed_priority: fps > 60,
            param_sets: None,
            force_keyframe_pending: false,
            surface: None,
            scaler: None,
        })
    }

    pub fn hardware_accelerated(&self) -> bool {
        self.session
            .as_ref()
            .is_some_and(|s| s.hardware_accelerated)
    }

    pub fn width(&self) -> usize {
        self.width
    }

    pub fn height(&self) -> usize {
        self.height
    }

    /// Whether this codec accepted its quantization quality limit.
    pub fn quality_ceiling_supported(&self) -> bool {
        self.av1.is_some()
            || self
                .session
                .as_ref()
                .is_some_and(|s| s.quality_ceiling_supported)
    }

    /// Cached parameter sets (re-extracted from the format description on every
    /// keyframe; available after the first keyframe).
    pub fn parameter_sets(&self) -> Option<&[Vec<u8>]> {
        self.param_sets.as_deref()
    }

    pub fn request_keyframe(&mut self) {
        if let Some(av1) = self.av1.as_mut() {
            av1.request_keyframe();
        } else {
            self.force_keyframe_pending = true;
        }
    }

    /// Adjusts the target bitrate at runtime (used by adaptive rate control).
    pub fn set_bitrate_kbps(&mut self, kbps: u32) -> Result<(), VideoError> {
        let kbps = kbps.max(1);
        if kbps == self.bitrate_kbps {
            return Ok(());
        }
        if let Some(av1) = self.av1.as_mut() {
            av1.set_bitrate_kbps(kbps)?;
            self.bitrate_kbps = kbps;
            return Ok(());
        }
        let session = self.session.as_ref().expect("VT session");
        session.set_i32_property(
            unsafe { videotoolbox::ffi::kVTCompressionPropertyKey_AverageBitRate },
            (kbps.saturating_mul(1000)).min(i32::MAX as u32) as i32,
        )?;
        session.set_data_rate_limits(kbps);
        self.bitrate_kbps = kbps;
        Ok(())
    }

    /// Updates the expected frame rate without rebuilding the encoder session
    /// or breaking inter-frame references (used by VRR and adaptive pacing).
    pub fn set_expected_frame_rate(&mut self, fps: f64) -> Result<(), VideoError> {
        let fps = fps.clamp(1.0, f64::from(removent_proto::MAX_VIDEO_FPS));
        if (fps - self.expected_fps).abs() < 0.25 {
            return Ok(());
        }
        self.expected_fps = fps;
        let Some(session) = self.session.as_ref() else {
            return Ok(());
        };
        let _ = session.set_f64_property(
            unsafe { videotoolbox::ffi::kVTCompressionPropertyKey_ExpectedFrameRate },
            fps,
        );
        let _ = session.set_i32_property(
            unsafe { videotoolbox::ffi::kVTCompressionPropertyKey_MaxKeyFrameInterval },
            ((fps.round() as i32).max(1)).saturating_mul(60),
        );
        Ok(())
    }

    /// Dynamically updates the maximum allowed frame QP (e.g. tighter QP for
    /// post-motion settle refinement, looser QP during fast WAN scrolling).
    pub fn set_max_frame_qp(&mut self, max_qp: i32) -> Result<(), VideoError> {
        let max_qp = max_qp.clamp(16, 40);
        if max_qp == self.max_frame_qp {
            return Ok(());
        }
        let Some(session) = self.session.as_ref() else {
            return Ok(());
        };
        if !session.quality_ceiling_supported {
            return Ok(());
        }
        if session
            .set_i32_property(
                unsafe { cm::kVTCompressionPropertyKey_MaxAllowedFrameQP.cast() },
                max_qp,
            )
            .is_ok()
        {
            self.max_frame_qp = max_qp;
        }
        Ok(())
    }

    /// Switches between quality-priority (WAN / <=60 Hz) and speed-priority
    /// (high refresh or heavy encode load) without rebuilding the session.
    pub fn set_speed_priority(&mut self, prefer_speed: bool) {
        if prefer_speed == self.speed_priority {
            return;
        }
        let Some(session) = self.session.as_ref() else {
            return;
        };
        if session
            .set_bool_property(
                unsafe {
                    videotoolbox::ffi::kVTCompressionPropertyKey_PrioritizeEncodingSpeedOverQuality
                },
                prefer_speed,
            )
            .is_ok()
        {
            self.speed_priority = prefer_speed;
        }
    }

    /// Flushes delayed software AV1 packets at end of stream. VideoToolbox
    /// encoders are driven continuously and have no equivalent operation here.
    pub fn flush(&mut self) -> Result<Vec<EncodedVideoFrame>, VideoError> {
        if let Some(av1) = self.av1.as_mut() {
            return av1.flush();
        }
        Ok(Vec::new())
    }

    /// Encodes one BGRA frame. May return empty (no output when the encoder
    /// drops the frame).
    pub fn encode_bgra(
        &mut self,
        bgra: &[u8],
        pts_us: i64,
    ) -> Result<Vec<EncodedVideoFrame>, VideoError> {
        let bpr_expected = self.width * 4;
        if bgra.len() != bpr_expected * self.height {
            return Err(VideoError::PixelSizeMismatch {
                need: bpr_expected * self.height,
                got: bgra.len(),
            });
        }
        if let Some(av1) = self.av1.as_mut() {
            return av1.encode_bgra(bgra, pts_us);
        }
        let force_keyframe = std::mem::take(&mut self.force_keyframe_pending);

        // encode waits for CompleteFrames, so the surface can be reused once
        // each call returns instead of allocating a new IOSurface every frame.
        if self.surface.is_none() {
            // VideoToolbox can import the surface as a Metal texture. An even
            // width alone does not guarantee its required 16-byte row alignment
            // (318 BGRA pixels occupy 1272 bytes). The default IOSurface allocator
            // does not add padding on every driver, so request it explicitly.
            let stride = bpr_expected
                .checked_next_multiple_of(64)
                .ok_or_else(|| VideoError::Surface("row stride overflow".into()))?;
            let alloc_size = stride
                .checked_mul(self.height)
                .ok_or_else(|| VideoError::Surface("allocation size overflow".into()))?;
            self.surface = Some(
                IOSurface::create_with_properties(
                    self.width,
                    self.height,
                    BGRA_FOURCC,
                    4,
                    stride,
                    alloc_size,
                    None,
                )
                .ok_or_else(|| VideoError::Surface("create failed".into()))?,
            );
        }
        let surface = self.surface.as_ref().expect("encoder surface");
        {
            let mut guard = surface
                .lock_read_write()
                .map_err(|e| VideoError::Surface(format!("lock failed: {e}")))?;
            let stride = guard.bytes_per_row();
            if stride < bpr_expected {
                return Err(VideoError::Surface("row stride smaller than input".into()));
            }
            // SAFETY: base_address is valid while locked; sizes already checked.
            let dst = guard
                .base_address_mut()
                .ok_or_else(|| VideoError::Surface("no base address".into()))?;
            // SAFETY: both memory regions are owned by this function and lengths match.
            unsafe {
                if stride == bpr_expected {
                    std::ptr::copy_nonoverlapping(bgra.as_ptr(), dst, bgra.len());
                } else {
                    for row in 0..self.height {
                        std::ptr::copy_nonoverlapping(
                            bgra.as_ptr().add(row * bpr_expected),
                            dst.add(row * stride),
                            bpr_expected,
                        );
                    }
                }
            }
        }

        let encoded = encode_maybe_forced(force_keyframe, |force| {
            self.session
                .as_ref()
                .expect("VT session")
                .encode(surface, pts_us, force)
        });
        if encoded.is_err() {
            // An errored completion may still retain this surface in VT.
            self.surface = None;
        }
        self.finish_encoded(encoded?, pts_us)
    }

    fn finish_encoded(
        &mut self,
        raw: Option<RawEncodedSample>,
        pts_us: i64,
    ) -> Result<Vec<EncodedVideoFrame>, VideoError> {
        let Some(raw) = raw else {
            return Ok(Vec::new());
        };

        if raw.data.is_empty() {
            return Ok(Vec::new());
        }

        let sb_ptr = raw.sample_buffer;
        let keyframe = is_sync_sample(sb_ptr);

        // Re-extract and cache parameter sets on every keyframe: when they
        // change, the keyframe must inline the current values
        // (protocol.md §6.1 config_changed semantics).
        if keyframe
            && !sb_ptr.is_null()
            && let Some(desc) = format_description_of_sample(sb_ptr)
        {
            let ps = extract_param_sets_from_desc(desc, is_hevc(self.codec));
            if !ps.is_empty() {
                tracing::debug!(count = ps.len(), "video parameter sets extracted");
                self.param_sets = Some(ps);
            }
        }

        let mut annexb = avcc_to_annexb(&raw.data)?;

        // Inline parameter sets into keyframes (protocol.md §6.1 config_changed semantics).
        if keyframe && let Some(ps) = &self.param_sets {
            let mut with_ps = Vec::with_capacity(annexb.len() + 64);
            for p in ps {
                with_ps.extend_from_slice(START_CODE);
                with_ps.extend_from_slice(p);
            }
            with_ps.extend_from_slice(&annexb);
            annexb = with_ps;
        }

        Ok(vec![EncodedVideoFrame {
            data: annexb,
            pts_us,
            keyframe,
        }])
    }
}
