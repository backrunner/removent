use super::*;
mod vrr;
mod worker;
use removent_media_capture::{CapturedPixels, CapturedVideoFrame};
use vrr::VrrScheduler;
use worker::EncoderWorker;

pub(super) fn mark_submitted_frame_sent(
    dedup: &mut FrameDeduplicator,
    submitted_frames: &mut HashMap<i64, Arc<Vec<u8>>>,
    pts_us: i64,
) {
    if let Some(sent_bgra) = submitted_frames.remove(&pts_us) {
        dedup.mark_sent_shared(sent_bgra);
    }
}

/// Video send loop: latest raw capture → exact deduplication → encode →
/// write to the media uni-stream.
/// Returns the JoinHandle; the loop exits immediately when `cancel` fires
/// (control-pump exit / session end). `fatal_tx` receives a SessionEnd when the
/// encoder fails fatally (init at session start or rebuild after a resolution
/// change), so the client gets an explicit end instead of a silent video hang.
/// `capture_display_id` identifies the captured display for resolution-change
/// rebuilds; `delivery` records write progress and stalls for the
/// control pump (which routes them through the adaptation controller).
/// Input geometry is acknowledged by the viewer on the control stream, so
/// encoding a new size cannot change the interpretation of queued old input.
#[allow(clippy::too_many_arguments)]
pub fn spawn_video_loop(
    stream: removent_net::quinn::SendStream,
    video_rx: removent_core::latest::Receiver<removent_media_capture::CapturedVideoFrame>,
    keyframe_req_rx: mpsc::Receiver<()>,
    quality_rx: tokio::sync::watch::Receiver<QualityState>,
    codec: CodecId,
    width: usize,
    height: usize,
    bitrate_kbps: u32,
    fps: u8,
    cancel: CancellationToken,
    fatal_tx: Option<mpsc::Sender<ControlMsg>>,
    capture_display_id: u64,
    delivery: Option<Arc<crate::delivery::DeliveryHealth>>,
    input: Option<Arc<dyn InputSink>>,
) -> tokio::task::JoinHandle<()> {
    let (_tx, paused_rx) = tokio::sync::watch::channel(false);
    spawn_video_loop_with_pause(
        stream,
        video_rx,
        keyframe_req_rx,
        quality_rx,
        codec,
        width,
        height,
        bitrate_kbps,
        fps,
        cancel,
        fatal_tx,
        capture_display_id,
        delivery,
        input,
        paused_rx,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn spawn_video_loop_with_pause(
    mut stream: removent_net::quinn::SendStream,
    mut video_rx: removent_core::latest::Receiver<removent_media_capture::CapturedVideoFrame>,
    mut keyframe_req_rx: mpsc::Receiver<()>,
    mut quality_rx: tokio::sync::watch::Receiver<QualityState>,
    codec: CodecId,
    width: usize,
    height: usize,
    bitrate_kbps: u32,
    fps: u8,
    cancel: CancellationToken,
    fatal_tx: Option<mpsc::Sender<ControlMsg>>,
    _capture_display_id: u64,
    delivery: Option<Arc<crate::delivery::DeliveryHealth>>,
    _input: Option<Arc<dyn InputSink>>,
    mut paused_rx: tokio::sync::watch::Receiver<bool>,
) -> tokio::task::JoinHandle<()> {
    let cancel_on_exit = cancel.clone().drop_guard();
    tokio::spawn(async move {
        let _cancel_on_exit = cancel_on_exit;
        let work = async {
            // The controller owns the pixel/frame budget. Reapplying a full-size
            // readability floor here would cap FPS even after it reduced pixels.
            let mut codec = codec;
            let ceiling = QualityState {
                bitrate_kbps,
                fps,
                scale: 1.,
            };
            let mut quality = stream_quality(
                *quality_rx.borrow_and_update(),
                ceiling,
                codec,
                (width, height),
            );
            let mut source_dims = (width, height);
            if let Some(health) = &delivery {
                health.set_capture_dims(width as u32, height as u32);
            }
            let mut dims = scaled_dims(source_dims, quality.scale);
            let allow_fallback = delivery.as_ref().is_some_and(|h| h.allow_fallback);
            let mut encoder = start_encoder(
                &mut codec,
                &mut quality,
                ceiling,
                source_dims,
                allow_fallback,
            )
            .await?;
            let mut quality_open = true;
            let mut pause_open = true;
            let mut media_paused = *paused_rx.borrow_and_update();
            let mut capture_open = true;
            let mut next_frame = tokio::time::Instant::now();
            let mut last_raw: Option<Arc<CapturedVideoFrame>> = None;
            let mut native_available = codec != CodecId::Av1;
            let mut last_native_sent = None;
            let mut pending = false;
            let mut last_sent = tokio::time::Instant::now();
            let mut force = false;
            let mut refresh_unchanged = false;
            let mut refining = false;
            let mut config_changed = false;
            let mut vrr = VrrScheduler::new(quality.fps);
            let mut frame_id = 0;
            let mut failed_encodes = 0;
            let mut last_pts: Option<i64> = None;
            let mut dedup = FrameDeduplicator::new();
            let mut submitted = HashMap::new();
            let mut capture_generation = None;
            let mut diagnostics = tokio::time::interval(Duration::from_secs(5));
            diagnostics.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            let mut stats_started = std::time::Instant::now();
            let mut captured_frames = 0u64;
            let mut sent_frames = 0u64;
            let mut encode_us = 0u64;
            let mut write_us = 0u64;
            loop {
                if !capture_open && !pending {
                    break;
                }
                tokio::select! {
                    _ = diagnostics.tick() => {
                        let seconds = stats_started.elapsed().as_secs_f64();
                        if seconds >= 1. {
                            tracing::debug!(seconds, captured_frames, sent_frames, encode_us, write_us,
                                target_fps = quality.fps, "video pipeline delivery");
                        }
                        stats_started = std::time::Instant::now();
                        captured_frames = 0;
                        sent_frames = 0;
                        encode_us = 0;
                        write_us = 0;
                    }
                    changed = paused_rx.changed(), if pause_open => {
                        if changed.is_err() { pause_open = false; continue; }
                        let paused = *paused_rx.borrow_and_update();
                        if paused != media_paused {
                            media_paused = paused;
                            if !media_paused {
                                // Resuming from background keepalive: push a fresh IDR
                                // frame immediately without waiting for screen changes.
                                dedup.reset();
                                submitted.clear();
                                force = true;
                                refining = false;
                                vrr.reset_for_config(quality.fps);
                                pending = last_raw.is_some();
                                last_sent = tokio::time::Instant::now();
                                next_frame = tokio::time::Instant::now();
                            }
                        }
                    }
                    _ = async {
                        if let Some(deadline) = vrr.refinement_deadline() {
                            tokio::time::sleep_until(tokio::time::Instant::from_std(deadline)).await;
                        } else {
                            std::future::pending::<()>().await;
                        }
                    }, if !media_paused && last_raw.is_some() && !pending && vrr.refinement_deadline().is_some() => {
                        // Motion settled: emit one sharp low-QP refinement P-frame
                        // without forcing an IDR or rebuilding the decoder.
                        pending = true;
                        refresh_unchanged = true;
                        refining = true;
                        next_frame = tokio::time::Instant::now();
                    }
                    _ = tokio::time::sleep_until(last_sent + Duration::from_secs(1)), if !media_paused && quality != stream_quality(ceiling, ceiling, codec, source_dims) && last_raw.is_some() && !pending => {
                        // Probe only while degraded. Reuse temporal references:
                        // forcing a large I-frame every second can itself congest
                        // a WAN link. Quality changes and explicit requests still
                        // force keyframes to restore detail / reset the decoder.
                        pending = true;
                        refresh_unchanged = true;
                    }
                    changed = quality_rx.changed(), if quality_open => {
                        if changed.is_err() { quality_open = false; continue; }
                        let mut new = stream_quality(*quality_rx.borrow_and_update(), ceiling, codec, source_dims);
                        if new == quality { continue; }
                        let new_dims = scaled_dims(source_dims, new.scale);
                        let bitrate_increased = new.bitrate_kbps > quality.bitrate_kbps;
                        if new_dims != dims {
                            // Replace only when resolution actually changes; the first
                            // packet of the new geometry must be independently decodable.
                            let replacement = start_encoder(&mut codec, &mut new, ceiling, source_dims, allow_fallback).await?;
                            encoder = replacement;
                            dims = new_dims;
                            config_changed = true;
                            dedup.reset();
                            submitted.clear();
                            force = true;
                            refining = false;
                            vrr.reset_for_config(new.fps);
                            pending = last_raw.is_some();
                            next_frame = tokio::time::Instant::now();
                        } else {
                            // Bitrate and/or VRR FPS ceiling changed without altering
                            // resolution: hot-update encoder parameters in place,
                            // preserving P-frame references with zero IDR spikes and
                            // zero client decoder rebuilds.
                            let new_bitrate = new.bitrate_kbps;
                            let new_fps = f64::from(new.fps);
                            encoder.run(move |encoder| {
                                encoder.set_bitrate_kbps(new_bitrate)?;
                                encoder.set_expected_frame_rate(new_fps)
                            }).await?.map_err(|e| e.to_string())?;
                            if new.fps > quality.fps {
                                next_frame = next_frame.min(last_sent + frame_interval(new.fps));
                            }
                            if bitrate_increased && last_raw.is_some() {
                                // Refresh a static screen with a sharper P-frame when
                                // bandwidth recovers, without forcing an IDR.
                                refresh_unchanged = true;
                                refining = true;
                                pending = true;
                                next_frame = tokio::time::Instant::now();
                            }
                        }
                        quality = new;
                    }
                    Some(()) = keyframe_req_rx.recv() => {
                        force = true;
                        pending = last_raw.is_some();
                    }
                    item = video_rx.recv(), if capture_open => {
                        let Some(frame) = item else { capture_open = false; continue };
                        captured_frames += 1;
                        let new_dims = (frame.width, frame.height);
                        if frame.width == 0 || frame.height == 0 || frame.width.max(frame.height) > MAX_CAPTURE_W as usize || frame.width.min(frame.height) > MAX_CAPTURE_H as usize
                            || !frame.pixels.valid_for(frame.width, frame.height) {
                            tracing::warn!("invalid capture dimensions; skipping frame");
                            continue;
                        }
                        if capture_generation.replace(frame.generation) != Some(frame.generation) {
                            force = true;
                            config_changed = true;
                            dedup.reset();
                            submitted.clear();
                        }
                        if new_dims != source_dims {
                            source_dims = new_dims;
                            quality = stream_quality(*quality_rx.borrow(), ceiling, codec, source_dims);
                            if let Some(health) = &delivery { health.set_capture_dims(new_dims.0 as u32, new_dims.1 as u32); }
                            dims = scaled_dims(source_dims, quality.scale);
                            encoder = start_encoder(&mut codec, &mut quality, ceiling, source_dims, allow_fallback).await?;
                            config_changed = true;
                            force = true;
                            vrr.reset_for_config(quality.fps);
                            dedup.reset();
                            submitted.clear();
                        }
                        if let Some(prev) = last_raw.as_ref()
                            && pending
                            && prev.generation == frame.generation
                            && prev.width == frame.width
                            && prev.height == frame.height
                        {
                            let merged = removent_media_capture::merge_dirty_ratio(
                                prev.dirty_ratio,
                                frame.dirty_ratio,
                            );
                            let mut frame = frame;
                            frame.dirty_ratio = merged;
                            last_raw = Some(Arc::new(frame));
                        } else {
                            last_raw = Some(Arc::new(frame));
                        }
                        refining = false;
                        pending = true;
                        // Fast VRR attack: if we were sitting in a long low-Hz VRR
                        // cooldown and high motion or user input arrives, pull the
                        // next frame deadline forward to full budget cadence immediately.
                        let high_dirty = last_raw
                            .as_ref()
                            .and_then(|f| f.dirty_ratio)
                            .is_some_and(|r| r >= 0.25);
                        let recent_input = delivery.as_ref().is_some_and(|h| {
                            let activity = h.input_activity();
                            activity
                                .continuous_age
                                .is_some_and(|age| age <= Duration::from_millis(400))
                                || activity
                                    .discrete_age
                                    .is_some_and(|age| age <= Duration::from_millis(300))
                        });
                        if high_dirty || recent_input {
                            next_frame = next_frame.min(last_sent + frame_interval(quality.fps));
                        }
                    }
                    _ = tokio::time::sleep_until(next_frame), if pending && !media_paused => {
                        pending = false;
                        if codec == CodecId::Hevc && delivery.as_ref().is_some_and(|d| d.h264_requested()) {
                            codec = CodecId::H264;
                            quality = stream_quality(quality, ceiling, codec, source_dims);
                            encoder = EncoderWorker::new(codec, dims.0, dims.1, quality.bitrate_kbps, quality.fps).await?;
                            dedup.reset();
                            submitted.clear();
                            vrr.reset_for_config(quality.fps);
                            config_changed = true;
                            force = true;
                            refining = false;
                            failed_encodes = 0;
                            tracing::info!("switched HEVC stream to H.264");
                        }
                        let encode_started = std::time::Instant::now();
                        let raw = last_raw.as_ref().expect("pending capture");
                        let is_refining = refining;
                        let wan_constrained = quality.bitrate_kbps < stream_quality(ceiling, ceiling, codec, source_dims).bitrate_kbps
                            || delivery.as_ref().is_some_and(|h| h.is_wan());
                        let input_activity = delivery
                            .as_ref()
                            .map_or_else(Default::default, |h| h.input_activity());
                        let vrr_decision = vrr.decide(
                            encode_started,
                            quality.fps,
                            raw.dirty_ratio,
                            input_activity,
                            wan_constrained,
                            is_refining,
                        );
                        let effective_fps = vrr_decision.fps;
                        let target_qp = vrr_decision.max_qp;
                        let prefer_speed = effective_fps > 60
                            || delivery
                                .as_ref()
                                .is_some_and(|h| h.frame_work_load() > 0.6);
                        let native = matches!(raw.pixels, CapturedPixels::Native(_)) && native_available;
                        let mut cpu = None;
                        let should_encode = if native {
                            force || refresh_unchanged || last_native_sent != Some((raw.generation, raw.pts_us))
                        } else {
                            let raw = raw.clone();
                            let previous = std::mem::take(&mut dedup);
                            let (previous, pixels, changed) = encoder.run(move |_| {
                                let pixels = cpu_pixels(&raw, dims)?;
                                let changed = previous.should_encode(&pixels, force || refresh_unchanged);
                                Ok::<_, String>((previous, pixels, changed))
                            }).await??;
                            dedup = previous;
                            cpu = Some(pixels);
                            changed
                        };
                        if !should_encode {
                            refining = false;
                            next_frame = tokio::time::Instant::now() + frame_interval(effective_fps);
                            continue;
                        }
                        let pts = last_pts.map_or(raw.pts_us, |last| raw.pts_us.max(last.saturating_add(1)));
                        last_pts = Some(pts);
                        let input = raw.clone();
                        let (result, pixels, native_ok) = encoder.run(move |encoder| {
                            let _ = encoder.set_expected_frame_rate(f64::from(effective_fps));
                            let _ = encoder.set_max_frame_qp(target_qp);
                            encoder.set_speed_priority(prefer_speed);
                            if force { encoder.request_keyframe(); }
                            if native {
                                let CapturedPixels::Native(buffer) = &input.pixels else { unreachable!() };
                                match encoder.encode_native(buffer, pts) {
                                    Err(removent_media_codec::VideoError::Gpu(error)) => {
                                        tracing::warn!(%error, "GPU frame processing unavailable; using CPU fallback");
                                        let pixels = cpu_pixels(&input, dims)?;
                                        Ok::<_, String>((encoder.encode_bgra(&pixels, pts), Some(pixels), false))
                                    }
                                    result => Ok((result, None, true)),
                                }
                            } else {
                                let pixels = cpu.expect("CPU pixels prepared");
                                Ok((encoder.encode_bgra(&pixels, pts), Some(pixels), native_available))
                            }
                        }).await??;
                        native_available = native_ok;
                        if let Some(pixels) = pixels { submitted.insert(pts, pixels); }
                        if submitted.len() > 8 && let Some(oldest) = submitted.keys().copied().min() {
                            submitted.remove(&oldest);
                        }
                        let frames = match result {
                            Ok(frames) => frames,
                            Err(e) => {
                                tracing::warn!(err=%e, "video encode failed; forcing refresh");
                                dedup.reset();
                                submitted.clear();
                                force = true;
                                refining = false;
                                pending = true;
                                failed_encodes += 1;
                                if failed_encodes >= 3 && codec == CodecId::Hevc && let Some(h) = &delivery {
                                    h.request_h264();
                                }
                                if failed_encodes >= 8 { return Err(format!("encoder repeatedly failed: {e}")); }
                                next_frame = tokio::time::Instant::now() + frame_interval(effective_fps);
                                continue;
                            }
                        };
                        if let Some(health) = &delivery {
                            health.encoded(encode_started.elapsed(), frame_interval(effective_fps));
                        }
                        encode_us += encode_started.elapsed().as_micros() as u64;
                        let mut sent = false;
                        for ef in frames {
                            frame_id += 1;
                            let mut flags = if ef.keyframe { removent_proto::video_flags::KEYFRAME } else { 0 };
                            if ef.keyframe && config_changed {
                                flags |= removent_proto::video_flags::CONFIG_CHANGED;
                                config_changed = false;
                            }
                            let hdr = removent_proto::VideoFrameHeader {
                                frame_id, pts_us: ef.pts_us, flags, codec,
                                width: dims.0 as u16, height: dims.1 as u16,
                                payload_len: annexb_len_of(&ef),
                            };
                            let wire = build_video_frame(&hdr, &ef.data);
                            if let Some(health) = &delivery { health.begin_write(); }
                            let write_started = std::time::Instant::now();
                            let result = tokio::time::timeout(Duration::from_secs(10), removent_net::session::write_media(&mut stream, &wire)).await;
                            write_us += write_started.elapsed().as_micros() as u64;
                            if let Some(health) = &delivery { health.end_write(); }
                            if !matches!(result, Ok(Ok(()))) { return Ok::<(), String>(()); }
                            sent = true;
                            sent_frames += 1;
                            mark_submitted_frame_sent(&mut dedup, &mut submitted, ef.pts_us);
                        }
                        if sent {
                            if native { last_native_sent = Some((raw.generation, raw.pts_us)); }
                            failed_encodes = 0;
                            force = false;
                            refresh_unchanged = false;
                            refining = false;
                            let now_tokio = tokio::time::Instant::now();
                            last_sent = now_tokio;
                            vrr.on_frame_sent(now_tokio.into_std(), is_refining);
                        } else {
                            // A quality-limited VT encoder may intentionally
                            // drop frames. Let adaptation reduce the frame rate;
                            // retain the cached refresh, with a real time bound.
                            pending = true;
                            if let Some(health) = &delivery { health.encoder_limited(); }
                            if last_sent.elapsed() >= Duration::from_secs(10) {
                                return Err("encoder produced no frames for ten seconds".into());
                            }
                        }
                        if codec != CodecId::Av1 { submitted.remove(&pts); }
                        // Encode/write time consumes this frame's budget. Do not
                        // add another full interval or accumulate missed deadlines.
                        let now_tokio = tokio::time::Instant::now();
                        let base = if vrr_decision.immediate { now_tokio } else { next_frame };
                        next_frame = next_frame_deadline(base, now_tokio, effective_fps);
                    }
                }
            }
            Ok::<(), String>(())
        };
        tokio::select! {
            biased;
            _ = cancel.cancelled() => {},
            result = work => {
                if let Err(e) = result {
                    tracing::error!(err=%e, "video pipeline failed");
                    if let Some(tx) = fatal_tx {
                        let _ = tokio::time::timeout(Duration::from_secs(1), tx.send(ControlMsg::SessionEnd {
                            reason: removent_proto::EndReason::InternalError,
                        })).await;
                        let _ = tokio::time::timeout(Duration::from_secs(1), cancel.cancelled()).await;
                    }
                }
            },
        }
    })
}

async fn start_encoder(
    codec: &mut CodecId,
    quality: &mut QualityState,
    ceiling: QualityState,
    source: (usize, usize),
    allow_fallback: bool,
) -> Result<EncoderWorker, String> {
    let (w, h) = scaled_dims(source, quality.scale);
    match EncoderWorker::new(*codec, w, h, quality.bitrate_kbps, quality.fps).await {
        Err(error) if *codec == CodecId::Hevc && allow_fallback => {
            tracing::warn!(%error,"HEVC encoder unavailable, switching to H.264");
            *codec = CodecId::H264;
            *quality = stream_quality(*quality, ceiling, *codec, source);
            EncoderWorker::new(*codec, w, h, quality.bitrate_kbps, quality.fps).await
        }
        result => result,
    }
}

// Also enforce the limit after a display mode change or mid-session codec fallback.
fn stream_quality(
    value: QualityState,
    ceiling: QualityState,
    codec: CodecId,
    (w, h): (usize, usize),
) -> QualityState {
    let mut quality = bounded_quality(value, ceiling);
    let mut limits = removent_proto::VideoParams {
        codec,
        max_fps: ceiling.fps,
        max_bitrate_kbps: ceiling.bitrate_kbps,
        initial_scale: 1.,
    };
    limits.limit_h264(w as u32, h as u32);
    quality.fps = quality.fps.min(limits.max_fps);
    quality.bitrate_kbps = quality.bitrate_kbps.min(limits.max_bitrate_kbps);
    quality
}

pub(super) fn bounded_quality(value: QualityState, ceiling: QualityState) -> QualityState {
    QualityState {
        bitrate_kbps: value.bitrate_kbps.clamp(1, ceiling.bitrate_kbps.max(1)),
        fps: value.fps.clamp(1, ceiling.fps.max(1)),
        scale: if value.scale.is_finite() {
            value.scale.clamp(0.125, 1.0)
        } else {
            1.0
        },
    }
}

pub(super) fn scaled_dims((w, h): (usize, usize), scale: f32) -> (usize, usize) {
    (
        ((w as f32 * scale).round() as usize & !1).max(2),
        ((h as f32 * scale).round() as usize & !1).max(2),
    )
}

pub(super) fn frame_interval(fps: u8) -> Duration {
    Duration::from_secs_f64(1.0 / f64::from(fps.max(1)))
}

pub(super) fn next_frame_deadline(
    scheduled: tokio::time::Instant,
    completed: tokio::time::Instant,
    fps: u8,
) -> tokio::time::Instant {
    (scheduled + frame_interval(fps)).max(completed)
}

/// Absolute long/short-edge bounds; each connection selects its own ceiling.
pub const MAX_CAPTURE_W: u32 = 3840;
pub const MAX_CAPTURE_H: u32 = 2160;

/// Fits display pixel dims into the capture bounding box, preserving the
/// display's aspect ratio (an independent per-axis clamp would stretch e.g.
/// 16:10 panels). Never upscales; results are forced even for the encoder.
pub fn fit_capture_dims(w_px: u32, h_px: u32) -> (u32, u32) {
    removent_proto::VideoQuality::Ultra.fit_dimensions(w_px, h_px)
}

pub(super) fn annexb_len_of(ef: &removent_media_codec::EncodedVideoFrame) -> u32 {
    ef.data.len() as u32
}

fn cpu_pixels(frame: &CapturedVideoFrame, dims: (usize, usize)) -> Result<Arc<Vec<u8>>, String> {
    if dims == (frame.width, frame.height)
        && let CapturedPixels::Bgra(pixels) = &frame.pixels
    {
        return Ok(pixels.clone());
    }
    let source = frame.pixels.bgra(frame.width, frame.height)?;
    let pixels = if dims == (frame.width, frame.height) {
        source.into_owned()
    } else {
        removent_media_codec::scale::scale_bgra(&source, (frame.width, frame.height), dims)?
    };
    Ok(Arc::new(pixels))
}

#[cfg(test)]
mod pacing_tests {
    use super::*;
    #[test]
    fn processing_consumes_the_frame_budget_and_stalls_do_not_accumulate_debt() {
        let start = tokio::time::Instant::now();
        let frame = frame_interval(60);
        assert_eq!(
            next_frame_deadline(start, start + Duration::from_millis(8), 60),
            start + frame
        );
        let stalled = start + Duration::from_millis(100);
        assert_eq!(next_frame_deadline(start, stalled, 60), stalled);
        assert_eq!(
            next_frame_deadline(stalled, stalled + Duration::from_millis(8), 60),
            stalled + frame
        );
    }
}
