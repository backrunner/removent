use super::*;

/// Accept media uni-streams and dispatch by the first-byte stream_type to the
/// video/audio loops.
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
    ))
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
) {
    use removent_proto::{STREAM_TYPE_AUDIO, STREAM_TYPE_VIDEO};
    let mut media = tokio::task::JoinSet::new();
    let hevc_fallback = network_state.lock().unwrap().hevc_fallback;
    let feedback = Arc::new(VideoFeedback::default());
    let _reporter = AbortOnDrop(tokio::spawn(crate::video_feedback::report_loop(
        conn.clone(),
        feedback.clone(),
        cmd_tx.clone(),
        network_state,
    )));
    let mut headers = tokio::task::JoinSet::new();
    let mut video_tx = Some(bgra_tx);
    let mut audio_tx = audio_enabled.then_some(pcm_tx);
    let video_deadline = tokio::time::sleep(Duration::from_secs(10));
    tokio::pin!(video_deadline);
    // Audio can be silent or unavailable even when negotiated. Its absence or
    // EOF must never tear down an already running video stream. Keep accepting
    // late audio, but bound header tasks from malformed/duplicate streams.
    let mut accepted = 0;
    loop {
        tokio::select! {
            _ = &mut video_deadline, if video_tx.is_some() => {
                tracing::warn!("video stream failed to start within deadline");
                return;
            }
            stream = conn.accept_media_stream(), if accepted < 8 && (video_tx.is_some() || audio_tx.is_some()) => {
                let Ok(mut stream) = stream else { return };
                accepted += 1;
                headers.spawn(async move {
                    let mut first = [0u8; 1];
                    stream.read_exact(&mut first).await.map(|_| (first[0], stream))
                });
            }
            header = headers.join_next(), if !headers.is_empty() => {
                match header {
                    Some(Ok(Ok((STREAM_TYPE_VIDEO, stream)))) if video_tx.is_some() => {
                        let tx = video_tx.take().unwrap();
                        let cmd_tx = cmd_tx.clone();
                        let last_kf = last_kf.clone();
                        let feedback = feedback.clone();
                        media.spawn(async move {
                            video_recv_loop(stream, tx, cmd_tx, last_kf, feedback, native_video, hevc_fallback).await;
                            STREAM_TYPE_VIDEO
                        });
                    }
                    Some(Ok(Ok((STREAM_TYPE_AUDIO, stream)))) if audio_tx.is_some() => {
                        let tx = audio_tx.take().unwrap();
                        media.spawn(async move {
                            audio_recv_loop(stream, tx).await;
                            STREAM_TYPE_AUDIO
                        });
                    }
                    Some(Ok(Ok((kind, _)))) => tracing::warn!(kind, "unexpected or duplicate media stream"),
                    _ => tracing::warn!("media stream header failed"),
                }
            }
            ended = media.join_next(), if !media.is_empty() => {
                match ended {
                    Some(Ok(STREAM_TYPE_AUDIO)) => tracing::warn!("audio stream ended; retaining video"),
                    // Video EOF/failure closes the frame channel promptly, even
                    // when an optional audio stream/header is still pending.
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

/// Sanity bound on one compressed video payload: `payload_len` is an unchecked u32 from
/// the wire, and an absurd value must not force a multi-GiB allocation (a real keyframe
/// is orders of magnitude smaller).
pub(super) const MAX_VIDEO_PAYLOAD_BYTES: u32 = 64 * 1024 * 1024;

/// Reject an absurd payload length before allocating; the stream is desynced/corrupt at
/// that point, so the caller drops it.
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

/// Enqueue a KeyframeRequest, rate-limited to one per KEYFRAME_MIN_INTERVAL. The limiter
/// state is shared with [`ClientSession::request_keyframe`] so every request path (app,
/// first-frame, config-change, decode failure) honours the same 500ms minimum interval
/// (protocol.md §7.1).
pub(super) fn request_keyframe(
    cmd_tx: &mpsc::Sender<ControlMsg>,
    last_kf: &Mutex<Option<Instant>>,
) -> bool {
    let mut last = last_kf.lock().unwrap();
    let now = Instant::now();
    if last.is_some_and(|t| now.duration_since(t) < KEYFRAME_MIN_INTERVAL)
        || cmd_tx.try_send(ControlMsg::KeyframeRequest).is_err()
    {
        return false;
    }
    *last = Some(now);
    true
}

/// Once a frame has started, partial headers/payloads cannot wait forever
/// while transport keepalives continue. Quiet static screens may still wait
/// indefinitely for the first byte of the next frame.
pub(super) async fn read_media_part(
    stream: &mut removent_net::quinn::RecvStream,
    bytes: &mut [u8],
) -> bool {
    matches!(
        tokio::time::timeout(Duration::from_secs(10), stream.read_exact(bytes)).await,
        Ok(Ok(()))
    )
}

pub(super) async fn video_recv_loop(
    mut stream: removent_net::quinn::RecvStream,
    bgra_tx: removent_core::latest::Sender<DecodedFrame>,
    cmd_tx: mpsc::Sender<ControlMsg>,
    last_kf: Arc<Mutex<Option<Instant>>>,
    feedback: Arc<VideoFeedback>,
    native_video: bool,
    hevc_fallback: bool,
) {
    use removent_proto::CodecId;
    // The dispatcher consumed the first stream type byte.
    let mut first = true;
    let mut head_bytes = [0u8; 27];
    head_bytes[0] = removent_proto::STREAM_TYPE_VIDEO;
    let mut decoder: Option<VideoDecoder> = None;
    let mut cur_cfg = None;
    let mut logged_cfg = None;
    let mut waiting_for_h264 = false;
    let mut catching_up = false;
    let mut last_catchup: Option<Instant> = None;
    #[cfg(windows)]
    let mut software_h264 = false;
    #[cfg(not(windows))]
    let software_h264 = false;
    while !bgra_tx.is_closed() {
        if !first {
            // If the peer throttled an IDR request on an otherwise static
            // screen, retry without timing out a healthy quiet stream.
            if catching_up || (decoder.is_none() && !waiting_for_h264) {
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
        let overloaded = feedback.received(hdr.pts_us, payload.len() + 27);
        // Drain the tail of the HEVC GOP without rebuilding a failed device.
        if waiting_for_h264 && hdr.codec != CodecId::H264 {
            continue;
        }
        waiting_for_h264 = false;
        // Never drop an arbitrary reference picture. Drain the entire stale
        // GOP only after the reliable control queue accepted a fresh IDR.
        if hdr.is_keyframe() {
            catching_up = false;
        } else if catching_up {
            request_keyframe(&cmd_tx, &last_kf);
            continue;
        } else if overloaded
            && matches!(hdr.codec, CodecId::H264 | CodecId::Hevc)
            && last_catchup.is_none_or(|t| t.elapsed() >= Duration::from_secs(2))
            && request_keyframe(&cmd_tx, &last_kf)
        {
            tracing::warn!("decoder fell behind, draining video to next keyframe");
            last_catchup = Some(Instant::now());
            catching_up = true;
            continue;
        }
        let cfg = (hdr.codec, hdr.width, hdr.height);
        if hdr.config_changed() || cur_cfg != Some(cfg) {
            decoder = None;
        }
        if decoder.is_none() && !hdr.is_keyframe() {
            request_keyframe(&cmd_tx, &last_kf);
            continue;
        }

        // DXVA waits on a dedicated COM thread. Keep the runtime available
        // for input and transport even when a driver stalls on a device reset.
        let mut decode = || {
            let prefer_software = software_h264;
            let rebuild = || {
                rebuild_decoder(
                    &hdr,
                    &payload,
                    bgra_tx.clone(),
                    feedback.clone(),
                    native_video,
                    prefer_software,
                )
            };
            let initializing = decoder.is_none();
            if initializing {
                decoder = rebuild();
            }
            let Some(current) = decoder.as_ref() else {
                return false;
            };
            feedback.decoding(hdr.pts_us);
            let started = Instant::now();
            let result = current.decode_annexb(&payload, hdr.pts_us);
            feedback.decode_returned(started.elapsed());
            #[cfg(windows)]
            if hdr.codec == CodecId::H264 && (result.is_err() || !current.using_dxva()) {
                software_h264 = true;
            }
            if let Err(e) = result {
                feedback.decode_failed(hdr.pts_us);
                tracing::warn!(err = %e, codec = ?hdr.codec, "video decode failed");
                decoder = None;
                // VideoToolbox sessions can be invalidated on backgrounding.
                // Retry the same IDR once on a fresh session in that case.
                if !cfg!(windows)
                    && !initializing
                    && hdr.is_keyframe()
                    && let Some(fresh) = rebuild()
                {
                    feedback.decoding(hdr.pts_us);
                    if fresh.decode_annexb(&payload, hdr.pts_us).is_ok() {
                        decoder = Some(fresh);
                        return true;
                    }
                    feedback.decode_failed(hdr.pts_us);
                }
                return false;
            }
            #[cfg(windows)]
            let dxva = Some(current.using_dxva());
            #[cfg(not(windows))]
            let dxva = None;
            if initializing || dxva.is_some() {
                feedback.backend(hdr.codec, dxva);
            }
            if initializing {
                if logged_cfg != Some(cfg) {
                    logged_cfg = Some(cfg);
                    #[cfg(windows)]
                    tracing::info!(dxva = current.using_dxva(), "Windows video backend");
                    tracing::info!(
                        codec = ?hdr.codec,
                        w = hdr.width,
                        h = hdr.height,
                        "video decoder initialised"
                    );
                } else {
                    tracing::debug!(
                        codec = ?hdr.codec,
                        w = hdr.width,
                        h = hdr.height,
                        "video decoder reinitialised"
                    );
                }
            }
            true
        };
        let ok = if cfg!(windows)
            && tokio::runtime::Handle::current().runtime_flavor()
                == tokio::runtime::RuntimeFlavor::MultiThread
        {
            tokio::task::block_in_place(decode)
        } else {
            decode()
        };
        if ok {
            cur_cfg = Some(cfg);
        } else if hevc_fallback && hdr.codec == CodecId::Hevc {
            tracing::warn!("requesting H.264 after HEVC decoder failure");
            if cmd_tx.send(ControlMsg::RequestH264).await.is_err() {
                break;
            }
            waiting_for_h264 = true;
        } else {
            request_keyframe(&cmd_tx, &last_kf);
        }
    }
}

pub(super) async fn audio_recv_loop(
    mut stream: removent_net::quinn::RecvStream,
    pcm_tx: mpsc::Sender<crate::audio::DecodedAudio>,
) {
    // A blocked reliable read must not freeze the audio timeline. The playout
    // task conceals short gaps and expires retransmitted packets that are late.
    let jb = Arc::new(Mutex::new(JitterBuffer::new(60)));
    let arrived = Arc::new(tokio::sync::Notify::new());
    let _playout = AbortOnDrop(tokio::spawn(audio_playout_loop(
        jb.clone(),
        arrived.clone(),
        pcm_tx,
    )));

    // On the wire every packet is [14-byte header (incl. type byte)][payload] (same as
    // video frames); the first packet's type byte was already consumed by the media
    // dispatcher, so only the first packet needs it patched back in.
    let mut head = [0u8; 14];
    head[0] = removent_proto::STREAM_TYPE_AUDIO;
    let mut first = true;
    // Opt-in trace diagnostics are bounded per session and contain timing only.
    // Keep real capture cadence available for deterministic regression replay.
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

/// Expire late media on source time; never block this clock behind a consumer.
/// The device renderer owns its own small prebuffer and clock-drift correction.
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
            // Decode arrivals immediately. The periodic tick only keeps loss
            // concealment alive when a reliable stream is stalled.
            _ = arrived.notified() => {},
        }
        // Decode a bounded capture batch together. Only the device callback
        // meters sample consumption; a second one-block timer would spread a
        // normal 40/60 ms capture batch and add another prebuffer of latency.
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
