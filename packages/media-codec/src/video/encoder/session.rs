use super::*;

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
pub(super) unsafe extern "C" fn encode_output_callback(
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
        tracing::debug!(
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

    /// Cap short-window bursts at 1.5x target bitrate over a 0.5s window (floored
    /// at 96 KiB per 0.5s so low-bitrate keyframes are never starved). Prevents
    /// scene cuts from overflowing narrow WAN/relay queues without VBR undershoot.
    pub(super) fn set_data_rate_limits(&self, bitrate_kbps: u32) {
        let bytes_per_window = (i64::from(bitrate_kbps) * 125 * 3 / 4).max(96 * 1024);
        let bytes = apple_cf::cf::CFNumber::from_i64(bytes_per_window);
        let window = apple_cf::cf::CFNumber::from_f64(0.5);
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
        let buffer = super::super::gpu::from_surface(surface)?;
        self.encode_buffer(&buffer, pts_us, force_keyframe)
    }

    pub(super) fn encode_buffer(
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
pub(in crate::video) fn encode_maybe_forced<T, E: std::fmt::Display>(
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
