use super::*;
mod native;
mod preferences;

// ---------------- Encoding ----------------

/// One encoded sample straight from the VT output callback: the AVCC payload
/// plus the retained sample buffer (needed for keyframe and parameter-set
/// inspection). The sample buffer reference is released on drop.
pub(super) struct RawEncodedSample {
    pub(super) data: Vec<u8>,
    pub(super) sample_buffer: cm::CMSampleBufferRef,
}

impl Drop for RawEncodedSample {
    fn drop(&mut self) {
        // SAFETY: the output callback retained this reference for us.
        unsafe { videotoolbox::ffi::CFRelease(self.sample_buffer.cast()) };
    }
}

// SAFETY: the retained CMSampleBuffer is a CoreFoundation object, which is
// thread-safe (CFType docs); it is only read and finally released.
unsafe impl Send for RawEncodedSample {}

pub(super) struct EncoderCallbackState {
    pub(super) out_tx: mpsc::Sender<Result<Option<RawEncodedSample>, i32>>,
}

/// VTCompressionSession output callback: copies out the AVCC payload and
/// forwards the retained sample buffer to the blocking `encode` caller.
unsafe extern "C" fn encode_output_callback(
    output_callback_ref_con: *mut c_void,
    _source_frame_ref_con: *mut c_void,
    status: i32,
    info_flags: u32,
    sample_buffer: videotoolbox::ffi::CMSampleBufferRef,
) {
    if output_callback_ref_con.is_null() {
        return;
    }
    // SAFETY: the ref-con is the Arc<EncoderCallbackState> leaked in
    // EncoderSession::new; it stays alive until the session is invalidated.
    let state = unsafe { &*output_callback_ref_con.cast::<EncoderCallbackState>() };
    let msg = if status != 0 {
        Err(status)
    } else if sample_buffer.is_null()
        || info_flags & videotoolbox::ffi::kVTEncodeInfo_FrameDropped != 0
    {
        Ok(None) // the encoder dropped the frame
    } else {
        // SAFETY: sample_buffer is valid for the duration of the callback; the
        // block buffer reference is owned by it.
        let block = unsafe { videotoolbox::ffi::CMSampleBufferGetDataBuffer(sample_buffer) };
        if block.is_null() {
            Err(-1)
        } else {
            let len = unsafe { videotoolbox::ffi::CMBlockBufferGetDataLength(block) };
            let mut data = vec![0u8; len];
            let copy = unsafe {
                videotoolbox::ffi::CMBlockBufferCopyDataBytes(
                    block,
                    0,
                    len,
                    data.as_mut_ptr().cast(),
                )
            };
            if copy != 0 {
                Err(copy)
            } else {
                // SAFETY: retain so the buffer outlives the callback; released
                // by RawEncodedSample::drop.
                unsafe { videotoolbox::ffi::CFRetain(sample_buffer.cast()) };
                Ok(Some(RawEncodedSample {
                    data,
                    sample_buffer: sample_buffer.cast(),
                }))
            }
        }
    };
    let _ = state.out_tx.send(msg);
}

/// VideoToolbox compression session driven through FFI directly.
///
/// The videotoolbox crate's `CompressionSession::encode` accepts no per-frame
/// properties and does not expose the raw session handle, but ForceKeyFrame is
/// a frame-level option (`kVTEncodeFrameOptionKey_ForceKeyFrame`) that must be
/// passed to `VTCompressionSessionEncodeFrame` — setting it via
/// `VTSessionSetProperty` fails with kVTPropertyNotSupportedErr.
pub(super) struct EncoderSession {
    pub(super) session: videotoolbox::ffi::VTCompressionSessionRef,
    /// Leaked `Arc<EncoderCallbackState>` handed to the callback; reclaimed on drop.
    pub(super) callback_state: *mut c_void,
    pub(super) out_rx: mpsc::Receiver<Result<Option<RawEncodedSample>, i32>>,
    pub(super) quality_ceiling_supported: bool,
    pub(super) hardware_accelerated: bool,
}

// SAFETY: VideoToolbox sessions are documented as thread-safe; the output
// callback only touches the channel sender.
unsafe impl Send for EncoderSession {}

impl EncoderSession {
    pub(super) fn new(
        codec: Codec,
        width: i32,
        height: i32,
        bitrate_kbps: u32,
        fps: u8,
    ) -> Result<Self, VideoError> {
        let (tx, rx) = mpsc::channel();
        let callback_state = Arc::into_raw(Arc::new(EncoderCallbackState { out_tx: tx }))
            .cast_mut()
            .cast::<c_void>();
        let (session, status) = preferences::create(codec, width, height, callback_state);
        if status != 0 || session.is_null() {
            // SAFETY: created above via Arc::into_raw; the session never took it.
            unsafe { drop(Arc::from_raw(callback_state.cast::<EncoderCallbackState>())) };
            return Err(VideoError::CoreMedia(status));
        }
        let mut s = Self {
            session,
            callback_state,
            out_rx: rx,
            quality_ceiling_supported: false,
            hardware_accelerated: false,
        };
        s.set_bool_property(
            unsafe { videotoolbox::ffi::kVTCompressionPropertyKey_RealTime },
            true,
        )?;
        s.set_bool_property(
            unsafe { videotoolbox::ffi::kVTCompressionPropertyKey_AllowFrameReordering },
            false,
        )?;
        // A dynamic stream can cross SD/HD boundaries. Keep the matrix
        // explicit so its interpretation cannot change with resolution.
        let matrix_status = unsafe {
            videotoolbox::ffi::VTSessionSetProperty(
                session,
                videotoolbox::ffi::kVTCompressionPropertyKey_YCbCrMatrix,
                apple_cf::raw::kCVImageBufferYCbCrMatrix_ITU_R_709_2.cast(),
            )
        };
        if matrix_status != 0 {
            tracing::warn!(matrix_status, "encoder cannot set explicit BT.709 matrix");
        }
        // H.264 High Profile + CABAC and HEVC Main Profile materially improve
        // screen-text compression efficiency at the same bitrate. Best-effort
        // so older hardware or constrained decoders never fail session creation.
        match codec {
            Codec::H264 => {
                let _ = s.set_raw_property(
                    unsafe { videotoolbox::ffi::kVTCompressionPropertyKey_ProfileLevel },
                    unsafe { videotoolbox::ffi::kVTProfileLevel_H264_High_AutoLevel },
                );
                let _ = s.set_raw_property(
                    unsafe { videotoolbox::ffi::kVTCompressionPropertyKey_H264EntropyMode },
                    unsafe { videotoolbox::ffi::kVTH264EntropyMode_CABAC },
                );
            }
            Codec::HEVC => {
                let _ = s.set_raw_property(
                    unsafe { videotoolbox::ffi::kVTCompressionPropertyKey_ProfileLevel },
                    unsafe { videotoolbox::ffi::kVTProfileLevel_HEVC_Main_AutoLevel },
                );
            }
            _ => {}
        }
        // On macOS 15+, spatial adaptive QP lets the rate controller protect
        // high-contrast text and fine UI edges within the same bitrate budget.
        #[cfg(target_os = "macos")]
        s.enable_spatial_adaptive_qp();
        // Favor compression efficiency at ordinary/WAN refresh rates (<= 60 Hz)
        // and switch to speed priority at high refresh (> 60 Hz) or when encode
        // load approaches the frame deadline.
        let speed_priority = fps > 60;
        if let Err(error) = s.set_bool_property(
            unsafe {
                videotoolbox::ffi::kVTCompressionPropertyKey_PrioritizeEncodingSpeedOverQuality
            },
            speed_priority,
        ) {
            tracing::debug!(%error, "encoder has no speed-priority option");
        }
        s.set_i32_property(
            unsafe { videotoolbox::ffi::kVTCompressionPropertyKey_AverageBitRate },
            (bitrate_kbps.saturating_mul(1000)).min(i32::MAX as u32) as i32,
        )?;
        s.set_data_rate_limits(bitrate_kbps);
        s.set_f64_property(
            unsafe { videotoolbox::ffi::kVTCompressionPropertyKey_ExpectedFrameRate },
            f64::from(fps.max(1)),
        )?;
        // Over a reliable QUIC stream (with explicit KeyframeRequest on demand),
        // a 60-second GOP eliminates periodic IDR spikes on WAN links while
        // keeping decoder recovery instant via KeyframeRequest.
        s.set_i32_property(
            unsafe { videotoolbox::ffi::kVTCompressionPropertyKey_MaxKeyFrameInterval },
            i32::from(fps.max(1)).saturating_mul(60),
        )?;
        let _ = s.set_f64_property(
            unsafe { videotoolbox::ffi::kVTCompressionPropertyKey_MaxKeyFrameIntervalDuration },
            60.0,
        );
        // Apple allows the encoder to drop frames to satisfy this quality
        // bound. Older hardware/modes may not implement the optional property.
        match s.set_i32_property(
            unsafe { cm::kVTCompressionPropertyKey_MaxAllowedFrameQP.cast() },
            SCREEN_MAX_FRAME_QP,
        ) {
            Ok(()) => s.quality_ceiling_supported = true,
            Err(error) => {
                tracing::warn!(%error, "encoder has no frame QP ceiling; using frame-budget protection")
            }
        }
        // SAFETY: session is valid.
        let status =
            unsafe { videotoolbox::ffi::VTCompressionSessionPrepareToEncodeFrames(session) };
        if status != 0 {
            return Err(VideoError::CoreMedia(status));
        }
        s.hardware_accelerated = preferences::is_hardware(session);
        tracing::info!(
            hardware = s.hardware_accelerated,
            width,
            height,
            "VideoToolbox encoder ready"
        );
        Ok(s)
    }

    pub(super) fn set_raw_property(
        &self,
        key: videotoolbox::ffi::CFStringRef,
        value: videotoolbox::ffi::CFStringRef,
    ) -> Result<(), VideoError> {
        let status =
            unsafe { videotoolbox::ffi::VTSessionSetProperty(self.session, key, value.cast()) };
        if status != 0 {
            return Err(VideoError::CoreMedia(status));
        }
        Ok(())
    }

    #[cfg(target_os = "macos")]
    fn enable_spatial_adaptive_qp(&self) {
        // Resolve dynamically so binaries targeting macOS 13/14 load cleanly
        // while macOS 15+ benefits from per-macroblock spatial QP modulation.
        // kVTQPModulationLevel_Default = -1 per VTCompressionProperties.h.
        const RTLD_DEFAULT: *mut c_void = -2_isize as *mut c_void;
        unsafe extern "C" {
            fn dlsym(handle: *mut c_void, symbol: *const std::ffi::c_char) -> *mut c_void;
        }
        let ptr = unsafe {
            dlsym(
                RTLD_DEFAULT,
                c"kVTCompressionPropertyKey_SpatialAdaptiveQPLevel".as_ptr(),
            )
        };
        if ptr.is_null() {
            return;
        }
        let key = unsafe { *ptr.cast::<videotoolbox::ffi::CFStringRef>() };
        if !key.is_null()
            && let Err(error) = self.set_i32_property(key, -1)
        {
            tracing::debug!(%error, "encoder rejected spatial adaptive QP");
        }
    }

    /// Cap short-window bursts at 1.5x target bitrate (floored at 128 KiB/s so
    /// low-bitrate keyframes are never starved). Prevents scene cuts from
    /// overflowing narrow WAN/relay queues without causing VBR undershoot.
    pub(super) fn set_data_rate_limits(&self, bitrate_kbps: u32) {
        let bytes_per_sec = (i64::from(bitrate_kbps) * 125 * 3 / 2).max(128 * 1024);
        let bytes = apple_cf::cf::CFNumber::from_i64(bytes_per_sec);
        let window = apple_cf::cf::CFNumber::from_f64(1.0);
        let limits = apple_cf::cf::CFArray::from_values(&[&bytes, &window]);
        let status = unsafe {
            videotoolbox::ffi::VTSessionSetProperty(
                self.session,
                videotoolbox::ffi::kVTCompressionPropertyKey_DataRateLimits,
                limits.as_ptr().cast_const().cast(),
            )
        };
        if status != 0 {
            tracing::debug!(status, bitrate_kbps, "encoder rejected DataRateLimits");
        }
    }

    pub(super) fn set_bool_property(
        &self,
        key: videotoolbox::ffi::CFStringRef,
        value: bool,
    ) -> Result<(), VideoError> {
        // SAFETY: extern constant booleans are process-lifetime objects.
        let v = unsafe {
            if value {
                videotoolbox::ffi::kCFBooleanTrue
            } else {
                videotoolbox::ffi::kCFBooleanFalse
            }
        };
        // SAFETY: session and key are valid; value is a CFBoolean.
        let status =
            unsafe { videotoolbox::ffi::VTSessionSetProperty(self.session, key, v.cast()) };
        if status != 0 {
            return Err(VideoError::CoreMedia(status));
        }
        Ok(())
    }

    pub(super) fn set_i32_property(
        &self,
        key: videotoolbox::ffi::CFStringRef,
        value: i32,
    ) -> Result<(), VideoError> {
        // SAFETY: value outlives the SetProperty call; the number is released
        // right after.
        unsafe {
            let num = videotoolbox::ffi::CFNumberCreate(
                videotoolbox::ffi::kCFAllocatorDefault,
                videotoolbox::ffi::kCFNumberSInt32Type,
                std::ptr::from_ref(&value).cast(),
            );
            let status = videotoolbox::ffi::VTSessionSetProperty(self.session, key, num.cast());
            videotoolbox::ffi::CFRelease(num.cast());
            if status != 0 {
                return Err(VideoError::CoreMedia(status));
            }
        }
        Ok(())
    }

    pub(super) fn set_f64_property(
        &self,
        key: videotoolbox::ffi::CFStringRef,
        value: f64,
    ) -> Result<(), VideoError> {
        // SAFETY: value outlives the SetProperty call; the number is released
        // right after.
        unsafe {
            let num = videotoolbox::ffi::CFNumberCreate(
                videotoolbox::ffi::kCFAllocatorDefault,
                videotoolbox::ffi::kCFNumberFloat64Type,
                std::ptr::from_ref(&value).cast(),
            );
            let status = videotoolbox::ffi::VTSessionSetProperty(self.session, key, num.cast());
            videotoolbox::ffi::CFRelease(num.cast());
            if status != 0 {
                return Err(VideoError::CoreMedia(status));
            }
        }
        Ok(())
    }

    /// Submits one surface and blocks until the encoder emits the output.
    /// When `force_keyframe` is set, the frame-level ForceKeyFrame option is
    /// attached. `Ok(None)` means the encoder dropped the frame.
    pub(super) fn encode(
        &self,
        surface: &IOSurface,
        pts_us: i64,
        force_keyframe: bool,
    ) -> Result<Option<RawEncodedSample>, VideoError> {
        let buffer = super::gpu::from_surface(surface)?;
        self.encode_buffer(&buffer, pts_us, force_keyframe)
    }

    fn encode_buffer(
        &self,
        buffer: &apple_cf::cv::CVPixelBuffer,
        pts_us: i64,
        force_keyframe: bool,
    ) -> Result<Option<RawEncodedSample>, VideoError> {
        let pts = apple_cf::cm::CMTime {
            value: pts_us,
            timescale: TIMESCALE_US,
            flags: 1,
            epoch: 0,
        };
        let props = force_keyframe.then(force_keyframe_properties);
        let props_ref = props
            .as_ref()
            .map_or(std::ptr::null(), |d| d.as_ptr().cast_const().cast());
        // SAFETY: session and pb are valid; props_ref borrows props, which
        // outlives the call.
        let status = unsafe {
            videotoolbox::ffi::VTCompressionSessionEncodeFrame(
                self.session,
                buffer.as_ptr().cast(),
                pts,
                apple_cf::cm::CMTime::INVALID,
                props_ref,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        if status != 0 {
            return Err(VideoError::CoreMedia(status));
        }
        // SAFETY: session is valid; INVALID waits for all pending frames.
        let status = unsafe {
            videotoolbox::ffi::VTCompressionSessionCompleteFrames(
                self.session,
                apple_cf::cm::CMTime::INVALID,
            )
        };
        if status != 0 {
            return Err(VideoError::CoreMedia(status));
        }
        match self.out_rx.recv() {
            Ok(msg) => msg.map_err(VideoError::CoreMedia),
            // The sender lives in the callback state, which outlives the
            // session; a closed channel means the session is being torn down.
            Err(_) => Err(VideoError::CoreMedia(-1)),
        }
    }
}

impl Drop for EncoderSession {
    fn drop(&mut self) {
        // SAFETY: after invalidate no callback can fire anymore, so reclaiming
        // the leaked Arc is safe.
        unsafe {
            videotoolbox::ffi::VTCompressionSessionInvalidate(self.session);
            videotoolbox::ffi::CFRelease(self.session.cast());
            drop(Arc::from_raw(
                self.callback_state.cast::<EncoderCallbackState>(),
            ));
        }
    }
}

/// Builds `{ ForceKeyFrame: true }` as the frame-properties dictionary for
/// `VTCompressionSessionEncodeFrame`.
pub(super) fn force_keyframe_properties() -> apple_cf::cf::CFDictionary {
    // SAFETY: both symbols are process-lifetime constant objects; retain/release is safe.
    let key_ptr = unsafe { cm::kVTEncodeFrameOptionKey_ForceKeyFrame } as *mut std::ffi::c_void;
    let val_ptr = unsafe { apple_cf::raw::kCFBooleanTrue as *mut std::ffi::c_void };
    let key =
        unsafe { apple_cf::cf::CFType::from_raw_borrowed(key_ptr) }.expect("force keyframe key");
    let value =
        unsafe { apple_cf::cf::CFType::from_raw_borrowed(val_ptr) }.expect("cf boolean true");
    apple_cf::cf::CFDictionary::from_pairs(&[(&key, &value)])
}

/// Encodes one frame, applying the frame-level ForceKeyFrame option when
/// requested. A failed force-keyframe attempt is logged and retried as a
/// regular frame, so the frame itself is never dropped because of the hint.
pub(super) fn encode_maybe_forced<T, E: std::fmt::Display>(
    force_keyframe: bool,
    mut encode: impl FnMut(bool) -> Result<T, E>,
) -> Result<T, E> {
    if force_keyframe {
        match encode(true) {
            Ok(v) => return Ok(v),
            Err(e) => {
                tracing::warn!(err = %e, "force keyframe failed; retrying as regular frame");
            }
        }
    }
    encode(false)
}

pub struct VideoEncoder {
    pub(super) session: Option<EncoderSession>,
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
