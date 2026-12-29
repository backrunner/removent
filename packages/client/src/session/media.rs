use super::*;
use std::collections::BTreeMap;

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
    let (hevc_fallback, video_datagram) = {
        let state = network_state.lock().unwrap();
        (state.hevc_fallback, state.video_datagram)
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

    // When VIDEO_DATAGRAM is negotiated, keyframes arrive on resettable reliable
    // STREAM_TYPE_VIDEO uni-streams while delta P-frames arrive over FEC-protected
    // QUIC DATAGRAMs, unified by a single reference-safe VideoFrameSequencer.
    let mut sequenced_tx = None;
    let mut _datagram_reader = None;
    let mut video_started = false;
    let mut active_video_streams = 0usize;
    let mut video_tx = if video_datagram {
        let (in_tx, in_rx) = mpsc::channel::<IncomingVideoFrame>(16);
        let dgram_conn = conn.clone();
        let dgram_tx = in_tx.clone();
        _datagram_reader = Some(AbortOnDrop(tokio::spawn(async move {
            video_datagram_ingest_loop(dgram_conn, dgram_tx).await;
        })));
        let seq_cmd = cmd_tx.clone();
        let seq_kf = last_kf.clone();
        let seq_fb = feedback.clone();
        media.spawn(async move {
            video_sequenced_recv_loop(
                in_rx,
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

/// Sanity bound on one compressed video payload: `payload_len` is an unchecked u32 from
/// the wire, and an absurd value must not force a multi-GiB allocation (a real keyframe
/// is orders of magnitude smaller).
pub(super) const MAX_VIDEO_PAYLOAD_BYTES: u32 = 64 * 1024 * 1024;
const DATAGRAM_KEYFRAME_MIN_INTERVAL: Duration = Duration::from_millis(200);
const MAX_REORDER_FRAMES: usize = 8;
const GAP_WAIT_THRESHOLD: Duration = Duration::from_millis(22);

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
    request_keyframe_with_interval(cmd_tx, last_kf, KEYFRAME_MIN_INTERVAL)
}

fn request_keyframe_with_interval(
    cmd_tx: &mpsc::Sender<ControlMsg>,
    last_kf: &Mutex<Option<Instant>>,
    min_interval: Duration,
) -> bool {
    let mut last = last_kf.lock().unwrap();
    let now = Instant::now();
    if last.is_some_and(|t| now.duration_since(t) < min_interval)
        || cmd_tx.try_send(ControlMsg::KeyframeRequest).is_err()
    {
        return false;
    }
    *last = Some(now);
    true
}

struct IncomingVideoFrame {
    hdr: removent_proto::VideoFrameHeader,
    payload: Vec<u8>,
}

async fn read_media_part_outcome(
    stream: &mut removent_net::RvpRecvStream,
    bytes: &mut [u8],
) -> Result<(), Option<removent_net::quinn::ReadExactError>> {
    match tokio::time::timeout(Duration::from_secs(10), stream.read_exact(bytes)).await {
        Ok(Ok(())) => Ok(()),
        Ok(Err(e)) => Err(Some(e)),
        Err(_) => Err(None),
    }
}

fn is_gop_reset(err: &Option<removent_net::quinn::ReadExactError>) -> bool {
    matches!(
        err,
        Some(removent_net::quinn::ReadExactError::ReadError(
            removent_net::quinn::ReadError::Reset(code)
        )) if *code == removent_net::quinn::VarInt::from_u32(removent_proto::VIDEO_STREAM_GOP_RESET)
    )
}

async fn video_stream_ingest_loop(
    mut stream: removent_net::RvpRecvStream,
    out_tx: mpsc::Sender<IncomingVideoFrame>,
    feedback: Arc<VideoFeedback>,
) -> MediaTaskOutcome {
    let mut first = true;
    let mut head_bytes = [0u8; 27];
    head_bytes[0] = removent_proto::STREAM_TYPE_VIDEO;
    loop {
        if !first {
            match stream.read_exact(&mut head_bytes[..1]).await {
                Ok(()) => {}
                Err(e) => {
                    return if is_gop_reset(&Some(e)) {
                        MediaTaskOutcome::VideoStreamGopReset
                    } else {
                        MediaTaskOutcome::VideoStreamClosed
                    };
                }
            }
        }
        first = false;
        feedback.begin_frame();
        if let Err(e) = read_media_part_outcome(&mut stream, &mut head_bytes[1..]).await {
            return if is_gop_reset(&e) {
                MediaTaskOutcome::VideoStreamGopReset
            } else {
                MediaTaskOutcome::VideoStreamClosed
            };
        }
        let Ok((hdr, _)) = parse_video_header(&head_bytes) else {
            tracing::warn!("bad video header, dropping stream");
            return MediaTaskOutcome::VideoStreamClosed;
        };
        if !payload_len_ok(hdr.payload_len) {
            return MediaTaskOutcome::VideoStreamClosed;
        }
        let mut payload = vec![0u8; hdr.payload_len as usize];
        if let Err(e) = read_media_part_outcome(&mut stream, &mut payload).await {
            return if is_gop_reset(&e) {
                MediaTaskOutcome::VideoStreamGopReset
            } else {
                MediaTaskOutcome::VideoStreamClosed
            };
        }
        if out_tx
            .send(IncomingVideoFrame { hdr, payload })
            .await
            .is_err()
        {
            return MediaTaskOutcome::VideoStreamClosed;
        }
    }
}

async fn video_datagram_ingest_loop(conn: RvpConnection, out_tx: mpsc::Sender<IncomingVideoFrame>) {
    let mut assembler = removent_proto::VideoDatagramAssembler::new();
    while let Ok(pkt) = conn.inner().read_datagram().await {
        if pkt.first() != Some(&removent_proto::STREAM_TYPE_VIDEO_DATAGRAM) {
            continue;
        }
        let Some((_frame_id, wire)) = assembler.receive(&pkt) else {
            continue;
        };
        let Ok((hdr, _)) = parse_video_header(&wire) else {
            continue;
        };
        if !payload_len_ok(hdr.payload_len)
            || wire.len() != removent_proto::VIDEO_HEADER_LEN + hdr.payload_len as usize
        {
            continue;
        }
        let payload = wire[removent_proto::VIDEO_HEADER_LEN..].to_vec();
        if out_tx
            .send(IncomingVideoFrame { hdr, payload })
            .await
            .is_err()
        {
            break;
        }
    }
}

struct DecoderDriver {
    decoder: Option<VideoDecoder>,
    cur_cfg: Option<(removent_proto::CodecId, u16, u16)>,
    logged_cfg: Option<(removent_proto::CodecId, u16, u16)>,
    waiting_for_h264: bool,
    catching_up: bool,
    last_catchup: Option<Instant>,
    #[cfg(windows)]
    software_h264: bool,
}

enum FrameDecodeAction {
    Decoded,
    NeedKeyframe,
    FatalAbort,
}

impl DecoderDriver {
    fn new() -> Self {
        Self {
            decoder: None,
            cur_cfg: None,
            logged_cfg: None,
            waiting_for_h264: false,
            catching_up: false,
            last_catchup: None,
            #[cfg(windows)]
            software_h264: false,
        }
    }

    fn needs_retry_poll(&self) -> bool {
        self.catching_up || (self.decoder.is_none() && !self.waiting_for_h264)
    }

    #[allow(clippy::too_many_arguments)]
    async fn process_frame(
        &mut self,
        hdr: removent_proto::VideoFrameHeader,
        payload: Vec<u8>,
        bgra_tx: &removent_core::latest::Sender<DecodedFrame>,
        cmd_tx: &mpsc::Sender<ControlMsg>,
        last_kf: &Arc<Mutex<Option<Instant>>>,
        feedback: &Arc<VideoFeedback>,
        native_video: bool,
        hevc_fallback: bool,
        kf_interval: Duration,
    ) -> FrameDecodeAction {
        use removent_proto::CodecId;
        let overloaded = feedback.received(hdr.pts_us, payload.len() + 27);
        if self.waiting_for_h264 && hdr.codec != CodecId::H264 {
            return FrameDecodeAction::Decoded;
        }
        self.waiting_for_h264 = false;

        if hdr.is_keyframe() {
            self.catching_up = false;
        } else if self.catching_up {
            request_keyframe_with_interval(cmd_tx, last_kf, kf_interval);
            return FrameDecodeAction::NeedKeyframe;
        } else if overloaded
            && matches!(hdr.codec, CodecId::H264 | CodecId::Hevc)
            && self
                .last_catchup
                .is_none_or(|t| t.elapsed() >= Duration::from_secs(2))
            && request_keyframe_with_interval(cmd_tx, last_kf, kf_interval)
        {
            tracing::warn!("decoder fell behind, draining video to next keyframe");
            self.last_catchup = Some(Instant::now());
            self.catching_up = true;
            return FrameDecodeAction::NeedKeyframe;
        }

        let cfg = (hdr.codec, hdr.width, hdr.height);
        if hdr.config_changed() || self.cur_cfg != Some(cfg) {
            self.decoder = None;
        }
        if self.decoder.is_none() && !hdr.is_keyframe() {
            request_keyframe_with_interval(cmd_tx, last_kf, kf_interval);
            return FrameDecodeAction::NeedKeyframe;
        }

        #[cfg(not(windows))]
        let software_h264 = false;
        #[cfg(windows)]
        let mut software_h264 = self.software_h264;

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
            let initializing = self.decoder.is_none();
            if initializing {
                self.decoder = rebuild();
            }
            let Some(current) = self.decoder.as_ref() else {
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
                self.decoder = None;
                if !cfg!(windows)
                    && !initializing
                    && hdr.is_keyframe()
                    && let Some(fresh) = rebuild()
                {
                    feedback.decoding(hdr.pts_us);
                    if fresh.decode_annexb(&payload, hdr.pts_us).is_ok() {
                        self.decoder = Some(fresh);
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
                if self.logged_cfg != Some(cfg) {
                    self.logged_cfg = Some(cfg);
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
            tokio::task::block_in_place(&mut decode)
        } else {
            decode()
        };
        #[cfg(windows)]
        {
            self.software_h264 = software_h264;
        }
        if ok {
            self.cur_cfg = Some(cfg);
            FrameDecodeAction::Decoded
        } else if hevc_fallback && hdr.codec == CodecId::Hevc {
            tracing::warn!("requesting H.264 after HEVC decoder failure");
            if cmd_tx.send(ControlMsg::RequestH264).await.is_err() {
                return FrameDecodeAction::FatalAbort;
            }
            self.waiting_for_h264 = true;
            FrameDecodeAction::NeedKeyframe
        } else {
            request_keyframe_with_interval(cmd_tx, last_kf, kf_interval);
            FrameDecodeAction::NeedKeyframe
        }
    }
}

/// Unified reference-safe frame sequencer and decoder for `VIDEO_DATAGRAM` sessions:
/// - Delivers sequential frames (`frame_id == last_decoded + 1`) with 0 ms added delay.
/// - Absorbs brief reordering between reliable keyframe streams and QUIC datagram P-frames.
/// - Jumps straight to newer keyframes across reference gaps without decoder corruption.
/// - Requests a single throttled keyframe if an unrecovered multi-packet burst loss leaves
///   a reference gap past [`GAP_WAIT_THRESHOLD`].
#[allow(clippy::too_many_arguments)]
async fn video_sequenced_recv_loop(
    mut in_rx: mpsc::Receiver<IncomingVideoFrame>,
    bgra_tx: removent_core::latest::Sender<DecodedFrame>,
    cmd_tx: mpsc::Sender<ControlMsg>,
    last_kf: Arc<Mutex<Option<Instant>>>,
    feedback: Arc<VideoFeedback>,
    native_video: bool,
    hevc_fallback: bool,
) {
    let mut driver = DecoderDriver::new();
    let mut last_decoded_id: Option<u64> = None;
    let mut awaiting_keyframe_since: Option<Instant> = None;
    let mut last_kf_poll_at: Option<Instant> = None;
    let mut reorder_buf: BTreeMap<u64, (Instant, removent_proto::VideoFrameHeader, Vec<u8>)> =
        BTreeMap::new();

    while !bgra_tx.is_closed() {
        let gap_deadline = if !reorder_buf.is_empty() {
            reorder_buf
                .values()
                .next()
                .map(|(at, _, _)| tokio::time::Instant::from_std(*at + GAP_WAIT_THRESHOLD))
        } else if awaiting_keyframe_since.is_some() || driver.needs_retry_poll() {
            let base = last_kf_poll_at.unwrap_or_else(Instant::now);
            Some(tokio::time::Instant::from_std(
                base + Duration::from_millis(450),
            ))
        } else {
            None
        };

        tokio::select! {
            maybe = in_rx.recv() => {
                let Some(incoming) = maybe else { break };
                let id = incoming.hdr.frame_id;
                if last_decoded_id.is_some_and(|last| id <= last && !incoming.hdr.config_changed()) {
                    continue;
                }
                if awaiting_keyframe_since.is_some() && !incoming.hdr.is_keyframe() {
                    // Already requested a recovery keyframe for a broken reference chain;
                    // discard dependent delta P-frames until the anchor IDR arrives, while
                    // still enforcing the 450ms keyframe-retry & QoS-gap cadence so arriving
                    // P-frames never starve keyframe recovery or mask UDP policing.
                    let _ = feedback.received(incoming.hdr.pts_us, incoming.payload.len() + 27);
                    let now = Instant::now();
                    if last_kf_poll_at.is_none_or(|t| now.saturating_duration_since(t) >= Duration::from_millis(450)) {
                        last_kf_poll_at = Some(now);
                        feedback.note_unrecovered_gap();
                        let _ = request_keyframe_with_interval(&cmd_tx, &last_kf, DATAGRAM_KEYFRAME_MIN_INTERVAL);
                    }
                    continue;
                }
                if !reorder_buf.contains_key(&id) && reorder_buf.len() >= MAX_REORDER_FRAMES {
                    if let Some((&evict_id, _)) = reorder_buf.iter().find(|(_, (_, h, _))| !h.is_keyframe()) {
                        reorder_buf.remove(&evict_id);
                    } else if let Some(&oldest_id) = reorder_buf.keys().next() {
                        reorder_buf.remove(&oldest_id);
                    }
                }
                reorder_buf.insert(id, (Instant::now(), incoming.hdr, incoming.payload));
            }
            _ = async {
                match gap_deadline {
                    Some(dl) => tokio::time::sleep_until(dl).await,
                    None => std::future::pending::<()>().await,
                }
            }, if gap_deadline.is_some() => {
                if reorder_buf.is_empty()
                    && (awaiting_keyframe_since.is_some() || driver.needs_retry_poll())
                {
                    let now = Instant::now();
                    last_kf_poll_at = Some(now);
                    if awaiting_keyframe_since.is_some() {
                        feedback.note_unrecovered_gap();
                    }
                    if request_keyframe_with_interval(&cmd_tx, &last_kf, DATAGRAM_KEYFRAME_MIN_INTERVAL)
                        && awaiting_keyframe_since.is_none()
                    {
                        awaiting_keyframe_since = Some(now);
                    }
                }
            }
        }

        // Drain all consecutively decodable frames (or jump directly to an available keyframe).
        loop {
            if last_decoded_id.is_none() || awaiting_keyframe_since.is_some() {
                let newest_kf = reorder_buf
                    .iter()
                    .rev()
                    .find(|(_, (_, h, _))| h.is_keyframe())
                    .map(|(&id, _)| id);
                if let Some(kf_id) = newest_kf {
                    reorder_buf.retain(|&id, _| id >= kf_id);
                    let (_, hdr, payload) = reorder_buf.remove(&kf_id).unwrap();
                    match driver
                        .process_frame(
                            hdr,
                            payload,
                            &bgra_tx,
                            &cmd_tx,
                            &last_kf,
                            &feedback,
                            native_video,
                            hevc_fallback,
                            DATAGRAM_KEYFRAME_MIN_INTERVAL,
                        )
                        .await
                    {
                        FrameDecodeAction::Decoded => {
                            last_decoded_id = Some(kf_id);
                            awaiting_keyframe_since = None;
                            last_kf_poll_at = None;
                            continue;
                        }
                        FrameDecodeAction::NeedKeyframe => {
                            let now = Instant::now();
                            awaiting_keyframe_since = Some(now);
                            last_kf_poll_at = Some(now);
                            reorder_buf.clear();
                            break;
                        }
                        FrameDecodeAction::FatalAbort => return,
                    }
                } else {
                    break;
                }
            }

            let Some(last) = last_decoded_id else {
                break;
            };
            let next_id = last + 1;
            if let Some((_, hdr, payload)) = reorder_buf.remove(&next_id) {
                match driver
                    .process_frame(
                        hdr,
                        payload,
                        &bgra_tx,
                        &cmd_tx,
                        &last_kf,
                        &feedback,
                        native_video,
                        hevc_fallback,
                        DATAGRAM_KEYFRAME_MIN_INTERVAL,
                    )
                    .await
                {
                    FrameDecodeAction::Decoded => {
                        last_decoded_id = Some(next_id);
                        awaiting_keyframe_since = None;
                        last_kf_poll_at = None;
                        continue;
                    }
                    FrameDecodeAction::NeedKeyframe => {
                        let now = Instant::now();
                        awaiting_keyframe_since = Some(now);
                        last_kf_poll_at = Some(now);
                        reorder_buf.retain(|_, (_, h, _)| h.is_keyframe());
                        break;
                    }
                    FrameDecodeAction::FatalAbort => return,
                }
            }

            // Missing `last + 1`: if a newer keyframe is already buffered, jump straight to it!
            let newer_kf = reorder_buf
                .iter()
                .rev()
                .find(|(id, (_, h, _))| **id > next_id && h.is_keyframe())
                .map(|(&id, _)| id);
            if let Some(kf_id) = newer_kf {
                reorder_buf.retain(|&id, _| id >= kf_id);
                let (_, hdr, payload) = reorder_buf.remove(&kf_id).unwrap();
                match driver
                    .process_frame(
                        hdr,
                        payload,
                        &bgra_tx,
                        &cmd_tx,
                        &last_kf,
                        &feedback,
                        native_video,
                        hevc_fallback,
                        DATAGRAM_KEYFRAME_MIN_INTERVAL,
                    )
                    .await
                {
                    FrameDecodeAction::Decoded => {
                        last_decoded_id = Some(kf_id);
                        awaiting_keyframe_since = None;
                        continue;
                    }
                    FrameDecodeAction::NeedKeyframe => {
                        awaiting_keyframe_since = Some(Instant::now());
                        reorder_buf.clear();
                        break;
                    }
                    FrameDecodeAction::FatalAbort => return,
                }
            }

            // Only dependent delta P-frames `> last + 1` are buffered: wait briefly for UDP
            // reordering, then declare reference loss and request one clean keyframe.
            if let Some(&(earliest_at, _, _)) = reorder_buf.values().next() {
                let now = Instant::now();
                if now.saturating_duration_since(earliest_at) >= GAP_WAIT_THRESHOLD
                    || reorder_buf.len() >= 3
                {
                    for (_, (_, hdr, payload)) in std::mem::take(&mut reorder_buf) {
                        let _ = feedback.received(hdr.pts_us, payload.len() + 27);
                    }
                    feedback.note_unrecovered_gap();
                    let _ = request_keyframe_with_interval(
                        &cmd_tx,
                        &last_kf,
                        DATAGRAM_KEYFRAME_MIN_INTERVAL,
                    );
                    awaiting_keyframe_since = Some(now);
                    last_kf_poll_at = Some(now);
                }
            }
            break;
        }
    }
}

/// Once a frame has started, partial headers/payloads cannot wait forever
/// while transport keepalives continue. Quiet static screens may still wait
/// indefinitely for the first byte of the next frame.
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
    // A blocked reliable read must not freeze the audio timeline. The playout
    // task conceals short gaps and expires retransmitted packets that are late.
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
