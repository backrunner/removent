use super::*;

mod datagrams;
mod reorder;
mod sequencer;

use sequencer::{
    DecoderDriver, FrameDecodeAction, IncomingVideoFrame, request_keyframe_with_interval,
    video_sequenced_recv_loop, video_stream_ingest_loop,
};

/// Accept media uni-streams (and QUIC datagrams when `VIDEO_DATAGRAM` was
/// negotiated) and dispatch to the video/audio decode pipelines.
/// Stream count follows the negotiation result: when audio.enabled=false only the
/// video stream is expected (§5.2).
/// The dispatch task owns its sub-loops, so dropping it also aborts them.
#[allow(clippy::too_many_arguments)]
pub(super) fn spawn_media_loops(
    conn: RvpConnection,
    bgra_tx: removent_core::latest::Sender<DecodedFrame>,
    pcm_tx: mpsc::Sender<crate::audio::DecodedAudio>,
    audio_enabled: bool,
    native_video: bool,
    cmd_tx: mpsc::Sender<ControlMsg>,
    last_kf: Arc<Mutex<Option<Instant>>>,
    network_state: Arc<Mutex<crate::video_feedback::ClientNetworkState>>,
    feedback: Arc<VideoFeedback>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(media_dispatch_loop(
        conn,
        bgra_tx,
        pcm_tx,
        audio_enabled,
        native_video,
        cmd_tx,
        last_kf,
        network_state,
        feedback,
    ))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum MediaTaskOutcome {
    AudioEnded,
    VideoClosed,
    VideoStreamGopReset,
    VideoStreamClosed,
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn media_dispatch_loop(
    conn: RvpConnection,
    bgra_tx: removent_core::latest::Sender<DecodedFrame>,
    pcm_tx: mpsc::Sender<crate::audio::DecodedAudio>,
    audio_enabled: bool,
    native_video: bool,
    cmd_tx: mpsc::Sender<ControlMsg>,
    last_kf: Arc<Mutex<Option<Instant>>>,
    network_state: Arc<Mutex<crate::video_feedback::ClientNetworkState>>,
    feedback: Arc<VideoFeedback>,
) {
    use removent_proto::{STREAM_TYPE_AUDIO, STREAM_TYPE_VIDEO};
    let mut media = tokio::task::JoinSet::new();
    let (hevc_fallback, video_datagram, delivery, repair) = {
        let state = network_state.lock().unwrap();
        (
            state.hevc_fallback,
            state.video_datagram,
            state.video_delivery,
            state.video_repair,
        )
    };
    let _reporter = AbortOnDrop(tokio::spawn(crate::video_feedback::report_loop(
        conn.clone(),
        feedback.clone(),
        cmd_tx.clone(),
        network_state,
    )));
    let mut headers = tokio::task::JoinSet::new();
    let mut audio_tx = audio_enabled.then_some(pcm_tx);
    let video_deadline = tokio::time::sleep(Duration::from_secs(10));
    tokio::pin!(video_deadline);

    let mut sequenced_tx = None;
    let mut _datagram_reader = None;
    let mut video_started = false;
    let mut active_video_streams = 0usize;
    let mut video_tx = if video_datagram {
        let (in_tx, in_rx) = mpsc::channel::<IncomingVideoFrame>(16);
        let order = Arc::new(reorder::Reorder::default());
        let seq_conn = conn.clone();
        let ingest = datagrams::Ingest {
            conn: conn.clone(),
            order: order.clone(),
            feedback: feedback.clone(),
            commands: cmd_tx.clone(),
            last_kf: last_kf.clone(),
            delivery,
            repair,
        };
        _datagram_reader = Some(AbortOnDrop(tokio::spawn(ingest.run(in_tx.clone()))));
        let seq_cmd = cmd_tx.clone();
        let seq_kf = last_kf.clone();
        let seq_fb = feedback.clone();
        media.spawn(async move {
            video_sequenced_recv_loop(
                in_rx,
                seq_conn,
                order,
                bgra_tx,
                seq_cmd,
                seq_kf,
                seq_fb,
                native_video,
                hevc_fallback,
            )
            .await;
            MediaTaskOutcome::VideoClosed
        });
        sequenced_tx = Some(in_tx);
        None
    } else {
        Some(bgra_tx)
    };

    let mut accepted = 0usize;
    loop {
        let can_accept = if video_datagram {
            headers.len() < 4 && (active_video_streams < 2 || audio_tx.is_some())
        } else {
            accepted < 8 && (video_tx.is_some() || audio_tx.is_some())
        };
        tokio::select! {
            _ = &mut video_deadline, if !video_started => {
                tracing::warn!("video stream failed to start within deadline");
                return;
            }
            stream = conn.accept_media_stream(), if can_accept => {
                let Ok(mut stream) = stream else { return };
                accepted += 1;
                headers.spawn(async move {
                    let mut first = [0u8; 1];
                    stream.read_exact(&mut first).await.map(|_| (first[0], stream))
                });
            }
            header = headers.join_next(), if !headers.is_empty() => {
                match header {
                    Some(Ok(Ok((STREAM_TYPE_VIDEO, stream)))) if video_datagram && active_video_streams < 2 => {
                        video_started = true;
                        active_video_streams += 1;
                        let in_tx = sequenced_tx.as_ref().unwrap().clone();
                        let fb = feedback.clone();
                        media.spawn(async move {
                            video_stream_ingest_loop(stream, in_tx, fb).await
                        });
                    }
                    Some(Ok(Ok((STREAM_TYPE_VIDEO, stream)))) if !video_datagram && video_tx.is_some() => {
                        video_started = true;
                        let tx = video_tx.take().unwrap();
                        let cmd_tx = cmd_tx.clone();
                        let last_kf = last_kf.clone();
                        let feedback = feedback.clone();
                        media.spawn(async move {
                            video_recv_loop(stream, tx, cmd_tx, last_kf, feedback, native_video, hevc_fallback).await;
                            MediaTaskOutcome::VideoClosed
                        });
                    }
                    Some(Ok(Ok((STREAM_TYPE_AUDIO, stream)))) if audio_tx.is_some() => {
                        let tx = audio_tx.take().unwrap();
                        media.spawn(async move {
                            audio_recv_loop(stream, tx).await;
                            MediaTaskOutcome::AudioEnded
                        });
                    }
                    Some(Ok(Ok((kind, _)))) => tracing::warn!(kind, "unexpected or duplicate media stream"),
                    _ => tracing::warn!("media stream header failed"),
                }
            }
            ended = media.join_next(), if !media.is_empty() => {
                match ended {
                    Some(Ok(MediaTaskOutcome::AudioEnded)) => {
                        tracing::warn!("audio stream ended; retaining video");
                    }
                    Some(Ok(MediaTaskOutcome::VideoStreamGopReset)) => {
                        active_video_streams = active_video_streams.saturating_sub(1);
                        tracing::debug!("retired reset video GOP stream; awaiting replacement stream");
                    }
                    Some(Ok(MediaTaskOutcome::VideoStreamClosed)) => {
                        active_video_streams = active_video_streams.saturating_sub(1);
                        if active_video_streams == 0 {
                            return;
                        }
                    }
                    _ => return,
                }
            }
        }
    }
}

/// Rebuild the decoder on demand (hot) from the frame header: on CONFIG_CHANGED or a
/// resolution/codec change, rebuild using the keyframe's inline parameter sets
/// (protocol.md §6.1).
pub(super) fn rebuild_decoder(
    hdr: &removent_proto::VideoFrameHeader,
    payload: &[u8],
    tx: removent_core::latest::Sender<DecodedFrame>,
    feedback: Arc<VideoFeedback>,
    native_video: bool,
    _software_h264: bool,
) -> Option<VideoDecoder> {
    let ps = if hdr.codec == removent_proto::CodecId::Av1 {
        Vec::new()
    } else {
        extract_param_sets(payload, hdr.codec == removent_proto::CodecId::Hevc)
    };
    let (width, height) = (u32::from(hdr.width), u32::from(hdr.height));
    let output = move |frame: removent_media_codec::DecodedBgra| {
        feedback.decoded(frame.pts_us);
        let _ = tx.send(DecodedFrame {
            surface: frame.surface,
            data: frame.data,
            width,
            height,
            pts_us: frame.pts_us,
        });
    };
    #[cfg(windows)]
    let result = {
        let _ = native_video;
        VideoDecoder::with_backend(
            hdr.codec,
            width as usize,
            height as usize,
            &ps,
            !_software_h264,
            output,
        )
    };
    #[cfg(not(windows))]
    let result = VideoDecoder::with_surface_output(
        hdr.codec,
        width as usize,
        height as usize,
        &ps,
        native_video,
        output,
    );
    match result {
        Ok(d) => Some(d),
        Err(e) => {
            tracing::error!(err=%e, "decoder init failed");
            None
        }
    }
}

/// Dropping a JoinHandle does not stop the task; wrap it in abort-on-drop to prevent leaks.
pub(super) struct AbortOnDrop(pub(super) tokio::task::JoinHandle<()>);
impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Sanity bound on one compressed video payload.
pub(super) const MAX_VIDEO_PAYLOAD_BYTES: u32 = 64 * 1024 * 1024;

pub(super) fn payload_len_ok(len: u32) -> bool {
    if len > MAX_VIDEO_PAYLOAD_BYTES {
        tracing::error!(
            payload_len = len,
            "video payload exceeds sanity bound, dropping stream"
        );
        return false;
    }
    true
}

pub(super) fn request_keyframe(
    cmd_tx: &mpsc::Sender<ControlMsg>,
    last_kf: &Mutex<Option<Instant>>,
) -> bool {
    request_keyframe_with_interval(cmd_tx, last_kf, KEYFRAME_MIN_INTERVAL)
}

pub(super) async fn read_media_part(
    stream: &mut removent_net::RvpRecvStream,
    bytes: &mut [u8],
) -> bool {
    matches!(
        tokio::time::timeout(Duration::from_secs(10), stream.read_exact(bytes)).await,
        Ok(Ok(()))
    )
}

pub(super) async fn video_recv_loop(
    mut stream: removent_net::RvpRecvStream,
    bgra_tx: removent_core::latest::Sender<DecodedFrame>,
    cmd_tx: mpsc::Sender<ControlMsg>,
    last_kf: Arc<Mutex<Option<Instant>>>,
    feedback: Arc<VideoFeedback>,
    native_video: bool,
    hevc_fallback: bool,
) {
    let mut first = true;
    let mut head_bytes = [0u8; 27];
    head_bytes[0] = removent_proto::STREAM_TYPE_VIDEO;
    let mut driver = DecoderDriver::new();
    while !bgra_tx.is_closed() {
        if !first {
            if driver.needs_retry_poll() {
                match tokio::time::timeout(
                    Duration::from_secs(1),
                    stream.read_exact(&mut head_bytes[..1]),
                )
                .await
                {
                    Ok(Ok(())) => {}
                    Ok(Err(_)) => break,
                    Err(_) => {
                        request_keyframe(&cmd_tx, &last_kf);
                        continue;
                    }
                }
            } else if stream.read_exact(&mut head_bytes[..1]).await.is_err() {
                break;
            }
        }
        first = false;
        feedback.begin_frame();
        if !read_media_part(&mut stream, &mut head_bytes[1..]).await {
            break;
        }
        let Ok((hdr, _)) = parse_video_header(&head_bytes) else {
            tracing::warn!("bad video header, dropping stream");
            break;
        };
        if !payload_len_ok(hdr.payload_len) {
            break;
        }
        let mut payload = vec![0u8; hdr.payload_len as usize];
        if !read_media_part(&mut stream, &mut payload).await {
            break;
        }
        if matches!(
            driver
                .process_frame(
                    hdr,
                    payload,
                    &bgra_tx,
                    &cmd_tx,
                    &last_kf,
                    &feedback,
                    native_video,
                    hevc_fallback,
                    KEYFRAME_MIN_INTERVAL,
                )
                .await,
            FrameDecodeAction::FatalAbort
        ) {
            break;
        }
    }
}

pub(super) async fn audio_recv_loop(
    mut stream: removent_net::RvpRecvStream,
    pcm_tx: mpsc::Sender<crate::audio::DecodedAudio>,
) {
    let jb = Arc::new(Mutex::new(JitterBuffer::new(60)));
    let arrived = Arc::new(tokio::sync::Notify::new());
    let _playout = AbortOnDrop(tokio::spawn(audio_playout_loop(
        jb.clone(),
        arrived.clone(),
        pcm_tx,
    )));

    let mut head = [0u8; 14];
    head[0] = removent_proto::STREAM_TYPE_AUDIO;
    let mut first = true;
    let trace_started = Instant::now();
    let mut trace_remaining = 2_000u32;
    loop {
        let r = if first {
            first = false;
            read_media_part(&mut stream, &mut head[1..]).await
        } else {
            stream.read_exact(&mut head[..1]).await.is_ok()
                && read_media_part(&mut stream, &mut head[1..]).await
        };
        if !r {
            break;
        }
        if head[0] != removent_proto::STREAM_TYPE_AUDIO {
            tracing::warn!("audio stream type byte mismatch, dropping stream");
            break;
        }
        let Ok((hdr, _)) = parse_audio_header(&head) else {
            tracing::warn!("bad audio header, dropping stream");
            break;
        };
        let mut payload = vec![0u8; hdr.payload_len as usize];
        if !read_media_part(&mut stream, &mut payload).await {
            break;
        }
        let now = Instant::now();
        let mut buffer = jb.lock().unwrap();
        if trace_remaining > 0 {
            trace_remaining -= 1;
            let source_offset_us = buffer.source_time(hdr.pts_us).map(|source| {
                if now >= source {
                    now.duration_since(source).as_micros() as i64
                } else {
                    -(source.duration_since(now).as_micros() as i64)
                }
            });
            tracing::trace!(
                seq = hdr.seq,
                pts_us = hdr.pts_us,
                arrival_us = now.duration_since(trace_started).as_micros() as u64,
                source_offset_us,
                "audio arrival timing"
            );
        }
        buffer.push_at(
            AudioPacketIn {
                seq: hdr.seq,
                pts_us: hdr.pts_us,
                flags: hdr.flags,
                payload,
            },
            now,
        );
        drop(buffer);
        arrived.notify_one();
    }
}

pub(super) async fn audio_playout_loop(
    jb: Arc<Mutex<JitterBuffer>>,
    arrived: Arc<tokio::sync::Notify>,
    pcm_tx: mpsc::Sender<crate::audio::DecodedAudio>,
) {
    let Ok(mut decoder) = AudioDecoder::new() else {
        tracing::warn!("audio decoder init failed");
        return;
    };
    let mut ticker = tokio::time::interval(Duration::from_millis(10));
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut dropped_output = 0u64;
    let mut last_log = Instant::now();
    loop {
        tokio::select! {
            _ = pcm_tx.closed() => return,
            _ = ticker.tick() => {},
            _ = arrived.notified() => {},
        }
        for _ in 0..6 {
            let (outcome, timing) = {
                let mut buffer = jb.lock().unwrap();
                let outcome = buffer.pop();
                (outcome, buffer.output_timing())
            };
            let Some((pts_us, source_at, discontinuity)) = timing else {
                break;
            };
            if discontinuity {
                let Ok(fresh) = AudioDecoder::new() else {
                    return;
                };
                decoder = fresh;
            }
            let decoded = match outcome {
                PopOutcome::Packet(p) if p.flags & removent_proto::audio_flags::DTX == 0 => {
                    decoder.decode_frame(&p.payload)
                }
                PopOutcome::Packet(_) | PopOutcome::Plc(_) => decoder.conceal(),
                PopOutcome::Wait => break,
            };
            match decoded {
                Ok(samples) => {
                    let frame = crate::audio::DecodedAudio {
                        samples,
                        pts_us,
                        source_at,
                        discontinuity,
                    };
                    match pcm_tx.try_send(frame) {
                        Ok(()) => {}
                        Err(mpsc::error::TrySendError::Closed(_)) => return,
                        Err(mpsc::error::TrySendError::Full(_)) => dropped_output += 1,
                    }
                }
                Err(error) => tracing::warn!(%error, "opus decode"),
            }
        }
        if last_log.elapsed() >= Duration::from_secs(5) {
            let buffer = jb.lock().unwrap();
            tracing::debug!(
                depth_ms = buffer.depth_ms(),
                late_dropped = buffer.late_dropped,
                plc_frames = buffer.concealed_frames,
                dropped_output,
                "audio delivery"
            );
            last_log = Instant::now();
        }
    }
}
