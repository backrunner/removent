use super::*;
use removent_media_capture::{CapturedPixels, CapturedVideoFrame};
use std::sync::{
    Mutex as StdMutex,
    atomic::{AtomicBool, AtomicU64, Ordering},
};
use worker::EncoderWorker;

#[derive(Default)]
pub(super) struct SharedDedup {
    pub(super) epoch: u64,
    pub(super) inner: FrameDeduplicator,
}

impl SharedDedup {
    pub(super) fn reset(&mut self) {
        self.epoch = self.epoch.wrapping_add(1);
        self.inner.reset();
    }
}

pub(super) struct OutboundFrame {
    pub(super) hdr: removent_proto::VideoFrameHeader,
    pub(super) wire: Vec<u8>,
    pub(super) is_keyframe: bool,
}

pub(super) struct OutboundBatch {
    pub(super) frames: Vec<OutboundFrame>,
    pub(super) dedup_commit: Option<(u64, Arc<Vec<u8>>)>,
}

pub(super) struct AbortTaskOnDrop(pub(super) tokio::task::JoinHandle<()>);
impl Drop for AbortTaskOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Real-time deadline for queuing all QUIC datagram shards of one delta frame.
const DATAGRAM_FRAME_SEND_DEADLINE: Duration = Duration::from_millis(45);
/// Minimum stall time before an in-progress reliable keyframe write yields to
/// a newer waiting keyframe via QUIC `RESET_STREAM` + fresh GOP stream.
const GOP_RESET_STALL_THRESHOLD: Duration = Duration::from_millis(2500);

pub(super) struct VideoWriterShared {
    pub(super) delivery: Option<Arc<crate::delivery::DeliveryHealth>>,
    pub(super) shared_dedup: Arc<StdMutex<SharedDedup>>,
    pub(super) need_recovery_kf: Arc<AtomicBool>,
    pub(super) newer_kf_waiting: Arc<AtomicBool>,
    pub(super) writer_wake: Arc<tokio::sync::Notify>,
    pub(super) write_us_acc: Arc<AtomicU64>,
    pub(super) sent_frames_acc: Arc<AtomicU64>,
}

pub(super) fn spawn_video_writer(
    mut stream: removent_net::RvpSendStream,
    mut rx: mpsc::Receiver<OutboundBatch>,
    shared: VideoWriterShared,
) -> tokio::task::JoinHandle<()> {
    let VideoWriterShared {
        delivery,
        shared_dedup,
        need_recovery_kf,
        newer_kf_waiting,
        writer_wake,
        write_us_acc,
        sent_frames_acc,
    } = shared;
    tokio::spawn(async move {
        let video_datagram = delivery.as_ref().is_some_and(|d| d.video_datagram);
        let mut stream_dirty = false;

        while let Some(batch) = rx.recv().await {
            let mut batch_all_sent = true;
            for frame in batch.frames {
                if frame.is_keyframe {
                    newer_kf_waiting.store(false, Ordering::Release);
                }

                // Real-time delta path: send non-keyframes over FEC-protected QUIC DATAGRAMs
                // when negotiated and frame size fits within the datagram shard budget.
                if video_datagram
                    && !frame.is_keyframe
                    && let Some(health) = &delivery
                    && let Some(conn) = health.conn()
                {
                    let max_dgram = conn.inner().max_datagram_size().unwrap_or(0);
                    // Native TLS-1.3 TCP already provides reliable ordered byte delivery,
                    // so disable redundant XOR FEC parity shards on TCP while retaining
                    // 1.3 KiB priority-preemptible datagram framing and pre-socket deadline shedding.
                    let loss_pct = if conn.is_tcp() {
                        0.0
                    } else {
                        health.recent_loss_pct()
                    };
                    let is_wan = !conn.is_tcp() && health.is_wan();
                    if let Some(packets) = removent_proto::packetize_video_datagrams(
                        frame.hdr.frame_id,
                        &frame.wire,
                        max_dgram,
                        loss_pct,
                        is_wan,
                    ) {
                        health.begin_write();
                        let started = std::time::Instant::now();
                        let deadline = tokio::time::Instant::now() + DATAGRAM_FRAME_SEND_DEADLINE;
                        let mut total_bytes = 0usize;
                        let mut dropped = false;
                        let mut fallback_stream = false;

                        for pkt in packets {
                            let len = pkt.len();
                            match tokio::time::timeout_at(
                                deadline,
                                conn.inner().send_datagram_wait(pkt),
                            )
                            .await
                            {
                                Ok(Ok(())) => {
                                    total_bytes += len;
                                }
                                Ok(Err(
                                    removent_net::quinn::SendDatagramError::ConnectionLost(_),
                                )) => {
                                    health.end_write();
                                    return;
                                }
                                Ok(Err(_)) => {
                                    fallback_stream = true;
                                    break;
                                }
                                Err(_) => {
                                    dropped = true;
                                    break;
                                }
                            }
                        }

                        write_us_acc
                            .fetch_add(started.elapsed().as_micros() as u64, Ordering::Relaxed);
                        if !fallback_stream {
                            if dropped {
                                health.note_write_stall();
                                shared_dedup.lock().unwrap().reset();
                                need_recovery_kf.store(true, Ordering::Release);
                                writer_wake.notify_one();
                                batch_all_sent = false;
                            } else {
                                health.end_write_bytes(total_bytes);
                                sent_frames_acc.fetch_add(1, Ordering::Relaxed);
                            }
                            continue;
                        }
                        health.end_write();
                    }
                }

                // Reliable stream path (used for all keyframes/config anchors, oversized
                // frames, and legacy sessions without VIDEO_DATAGRAM).
                if video_datagram && stream_dirty {
                    let Some(conn) = delivery.as_ref().and_then(|d| d.conn()) else {
                        return;
                    };
                    let _ = stream.reset(removent_proto::VIDEO_STREAM_GOP_RESET.into());
                    match conn.open_media_stream().await {
                        Ok(fresh) => {
                            stream = fresh;
                            stream_dirty = false;
                        }
                        Err(_) => return,
                    }
                }

                if let Some(health) = &delivery {
                    health.begin_write();
                }
                let write_started = std::time::Instant::now();
                let write_outcome = if video_datagram {
                    let write_fut = removent_net::session::write_media(&mut stream, &frame.wire);
                    tokio::pin!(write_fut);
                    let hard_deadline = tokio::time::Instant::now() + Duration::from_secs(10);
                    let reset_grace = tokio::time::Instant::now() + GOP_RESET_STALL_THRESHOLD;
                    let mut check = tokio::time::interval(Duration::from_millis(100));
                    check.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
                    loop {
                        tokio::select! {
                            res = &mut write_fut => break Some(res),
                            _ = tokio::time::sleep_until(hard_deadline) => break None,
                            _ = check.tick(), if tokio::time::Instant::now() >= reset_grace => {
                                if newer_kf_waiting.load(Ordering::Acquire) {
                                    break None;
                                }
                            }
                        }
                    }
                } else {
                    tokio::time::timeout(
                        Duration::from_secs(10),
                        removent_net::session::write_media(&mut stream, &frame.wire),
                    )
                    .await
                    .ok()
                };
                write_us_acc.fetch_add(
                    write_started.elapsed().as_micros() as u64,
                    Ordering::Relaxed,
                );

                match write_outcome {
                    Some(Ok(())) => {
                        if let Some(health) = &delivery {
                            health.end_write_bytes(frame.wire.len());
                        }
                        sent_frames_acc.fetch_add(1, Ordering::Relaxed);
                    }
                    Some(Err(_)) => {
                        if let Some(health) = &delivery {
                            health.end_write();
                        }
                        return;
                    }
                    None if video_datagram && newer_kf_waiting.load(Ordering::Acquire) => {
                        if let Some(health) = &delivery {
                            health.note_write_stall();
                        }
                        shared_dedup.lock().unwrap().reset();
                        stream_dirty = true;
                        batch_all_sent = false;
                        break;
                    }
                    None => {
                        if let Some(health) = &delivery {
                            health.end_write();
                        }
                        return;
                    }
                }
            }

            if !batch_all_sent {
                let _ = batch.dedup_commit;
            }
        }
    })
}

pub(super) async fn start_encoder(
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

pub(super) fn stream_quality(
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

pub(super) fn cpu_pixels(
    frame: &CapturedVideoFrame,
    dims: (usize, usize),
) -> Result<Arc<Vec<u8>>, String> {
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
