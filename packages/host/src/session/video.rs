use super::*;
mod vrr;
mod worker;
mod writer;
use removent_media_capture::{CapturedPixels, CapturedVideoFrame};
use std::sync::{
    Mutex as StdMutex,
    atomic::{AtomicBool, AtomicU64, Ordering},
};
use vrr::VrrScheduler;
use worker::EncoderWorker;
use writer::{
    AbortTaskOnDrop, OutboundBatch, OutboundFrame, SharedDedup, VideoWriterShared, cpu_pixels,
    spawn_video_writer, start_encoder, stream_quality,
};

#[cfg(test)]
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
/// pipelined media writer (hybrid resettable keyframe stream + FEC QUIC datagrams
/// when negotiated, or ordered QUIC uni-stream for legacy peers).
#[allow(clippy::too_many_arguments)]
pub fn spawn_video_loop(
    stream: removent_net::RvpSendStream,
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
    stream: removent_net::RvpSendStream,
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
        let shared_dedup = Arc::new(StdMutex::new(SharedDedup::default()));
        let need_recovery_kf = Arc::new(AtomicBool::new(false));
        let newer_kf_waiting = Arc::new(AtomicBool::new(false));
        let writer_wake = Arc::new(tokio::sync::Notify::new());
        let write_us_acc = Arc::new(AtomicU64::new(0));
        let sent_frames_acc = Arc::new(AtomicU64::new(0));
        // Capacity 1 overlaps Encode(N+1) concurrently with Transmit(N) while
        // keeping at most one encoded frame in flight before raw capture coalescing.
        let (writer_tx, writer_rx) = mpsc::channel::<OutboundBatch>(1);
        let writer_task = spawn_video_writer(
            stream,
            writer_rx,
            VideoWriterShared {
                delivery: delivery.clone(),
                shared_dedup: shared_dedup.clone(),
                need_recovery_kf: need_recovery_kf.clone(),
                newer_kf_waiting: newer_kf_waiting.clone(),
                writer_wake: writer_wake.clone(),
                write_us_acc: write_us_acc.clone(),
                sent_frames_acc: sent_frames_acc.clone(),
            },
        );
        let abort_guard = writer_task.abort_handle();
        let mut writer_handle = Some(AbortTaskOnDrop(writer_task));

        let work = async {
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
            let mut last_native_epoch = 0u64;
            let mut pending = false;
            let mut last_sent = tokio::time::Instant::now();
            let mut force = false;
            let mut refresh_unchanged = false;
            let mut refining = false;
            let mut config_changed = false;
            let mut vrr = VrrScheduler::new(quality.fps);
            let mut frame_id = 0u64;
            let mut failed_encodes = 0;
            let mut last_pts: Option<i64> = None;
            let mut capture_generation = None;
            let mut diagnostics = tokio::time::interval(Duration::from_secs(5));
            diagnostics.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            let mut stats_started = std::time::Instant::now();
            let mut captured_frames = 0u64;
            let mut encode_us = 0u64;

            loop {
                if !capture_open && !pending {
                    break;
                }
                tokio::select! {
                    _ = diagnostics.tick() => {
                        let seconds = stats_started.elapsed().as_secs_f64();
                        let sent_frames = sent_frames_acc.swap(0, Ordering::Relaxed);
                        let write_us = write_us_acc.swap(0, Ordering::Relaxed);
                        if seconds >= 1. {
                            tracing::debug!(seconds, captured_frames, sent_frames, encode_us, write_us,
                                target_fps = quality.fps, "video pipeline delivery");
                        }
                        stats_started = std::time::Instant::now();
                        captured_frames = 0;
                        encode_us = 0;
                    }
                    _ = writer_wake.notified() => {
                        if need_recovery_kf.swap(false, Ordering::AcqRel) {
                            last_native_sent = None;
                            force = true;
                            refining = false;
                            pending = last_raw.is_some();
                            next_frame = tokio::time::Instant::now();
                        }
                    }
                    changed = paused_rx.changed(), if pause_open => {
                        if changed.is_err() { pause_open = false; continue; }
                        let paused = *paused_rx.borrow_and_update();
                        if paused != media_paused {
                            media_paused = paused;
                            if !media_paused {
                                shared_dedup.lock().unwrap().reset();
                                last_native_sent = None;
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
                        pending = true;
                        refresh_unchanged = true;
                        refining = true;
                        next_frame = tokio::time::Instant::now();
                    }
                    _ = tokio::time::sleep_until(last_sent + Duration::from_secs(1)), if !media_paused && quality != stream_quality(ceiling, ceiling, codec, source_dims) && last_raw.is_some() && !pending => {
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
                            let replacement = start_encoder(&mut codec, &mut new, ceiling, source_dims, allow_fallback).await?;
                            encoder = replacement;
                            dims = new_dims;
                            config_changed = true;
                            shared_dedup.lock().unwrap().reset();
                            last_native_sent = None;
                            force = true;
                            refining = false;
                            vrr.reset_for_config(new.fps);
                            pending = last_raw.is_some();
                            next_frame = tokio::time::Instant::now();
                        } else {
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
                        if pending && !media_paused {
                            next_frame = tokio::time::Instant::now();
                        }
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
                            shared_dedup.lock().unwrap().reset();
                            last_native_sent = None;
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
                            shared_dedup.lock().unwrap().reset();
                            last_native_sent = None;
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
                        if need_recovery_kf.swap(false, Ordering::AcqRel) {
                            last_native_sent = None;
                            force = true;
                            refining = false;
                        }
                        if codec == CodecId::Hevc && delivery.as_ref().is_some_and(|d| d.h264_requested()) {
                            codec = CodecId::H264;
                            quality = stream_quality(quality, ceiling, codec, source_dims);
                            encoder = EncoderWorker::new(codec, dims.0, dims.1, quality.bitrate_kbps, quality.fps).await?;
                            shared_dedup.lock().unwrap().reset();
                            last_native_sent = None;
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
                        let current_dedup_epoch = shared_dedup.lock().unwrap().epoch;
                        if current_dedup_epoch != last_native_epoch {
                            last_native_sent = None;
                            last_native_epoch = current_dedup_epoch;
                        }
                        let native = matches!(raw.pixels, CapturedPixels::Native(_)) && native_available;
                        let mut cpu = None;
                        let should_encode = if native {
                            force || refresh_unchanged || last_native_sent != Some((raw.generation, raw.pts_us))
                        } else {
                            let raw = raw.clone();
                            let dedup_ref = shared_dedup.clone();
                            let must = force || refresh_unchanged;
                            let (pixels, changed) = encoder.run(move |_| {
                                let pixels = cpu_pixels(&raw, dims)?;
                                let changed = dedup_ref.lock().unwrap().inner.should_encode(&pixels, must);
                                Ok::<_, String>((pixels, changed))
                            }).await??;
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
                        let frames = match result {
                            Ok(frames) => frames,
                            Err(e) => {
                                tracing::warn!(err=%e, "video encode failed; forcing refresh");
                                shared_dedup.lock().unwrap().reset();
                                last_native_sent = None;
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

                        if !frames.is_empty() {
                            let mut outbound = Vec::with_capacity(frames.len());
                            let mut has_kf = false;
                            for ef in frames {
                                frame_id += 1;
                                let mut flags = if ef.keyframe { removent_proto::video_flags::KEYFRAME } else { 0 };
                                if ef.keyframe && config_changed {
                                    flags |= removent_proto::video_flags::CONFIG_CHANGED;
                                    config_changed = false;
                                }
                                has_kf |= ef.keyframe;
                                let hdr = removent_proto::VideoFrameHeader {
                                    frame_id,
                                    pts_us: ef.pts_us,
                                    flags,
                                    codec,
                                    width: dims.0 as u16,
                                    height: dims.1 as u16,
                                    payload_len: annexb_len_of(&ef),
                                };
                                let wire = build_video_frame(&hdr, &ef.data);
                                outbound.push(OutboundFrame {
                                    hdr,
                                    wire,
                                    is_keyframe: ef.keyframe,
                                });
                            }
                            if has_kf {
                                newer_kf_waiting.store(true, Ordering::Release);
                            }
                            let dedup_commit = pixels.map(|px| {
                                let mut guard = shared_dedup.lock().unwrap();
                                if guard.epoch == current_dedup_epoch {
                                    guard.inner.mark_sent_shared(px.clone());
                                }
                                (current_dedup_epoch, px)
                            });
                            if writer_tx
                                .send(OutboundBatch {
                                    frames: outbound,
                                    dedup_commit,
                                })
                                .await
                                .is_err()
                            {
                                return Ok::<(), String>(());
                            }
                            if native {
                                last_native_sent = Some((raw.generation, raw.pts_us));
                                last_native_epoch = current_dedup_epoch;
                            }
                            failed_encodes = 0;
                            force = false;
                            refresh_unchanged = false;
                            refining = false;
                            let now_tokio = tokio::time::Instant::now();
                            last_sent = now_tokio;
                            vrr.on_frame_sent(now_tokio.into_std(), is_refining);
                        } else {
                            pending = true;
                            if let Some(health) = &delivery { health.encoder_limited(); }
                            if last_sent.elapsed() >= Duration::from_secs(10) {
                                return Err("encoder produced no frames for ten seconds".into());
                            }
                        }
                        let now_tokio = tokio::time::Instant::now();
                        let base = if vrr_decision.immediate { now_tokio } else { next_frame };
                        next_frame = next_frame_deadline(base, now_tokio, effective_fps);
                    }
                }
            }
            drop(writer_tx);
            if let Some(mut writer) = writer_handle.take() {
                let _ = (&mut writer.0).await;
            }
            Ok::<(), String>(())
        };
        tokio::select! {
            biased;
            _ = cancel.cancelled() => {
                abort_guard.abort();
            },
            result = work => {
                abort_guard.abort();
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
