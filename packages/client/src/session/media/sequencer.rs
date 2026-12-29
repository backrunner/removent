use super::*;
use std::collections::BTreeMap;

const DATAGRAM_KEYFRAME_MIN_INTERVAL: Duration = Duration::from_millis(200);
const MAX_REORDER_FRAMES: usize = 8;
const GAP_WAIT_THRESHOLD: Duration = Duration::from_millis(22);

pub(super) fn request_keyframe_with_interval(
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

pub(super) struct IncomingVideoFrame {
    pub(super) hdr: removent_proto::VideoFrameHeader,
    pub(super) payload: Vec<u8>,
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

pub(super) async fn video_stream_ingest_loop(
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

pub(super) async fn video_datagram_ingest_loop(
    conn: RvpConnection,
    out_tx: mpsc::Sender<IncomingVideoFrame>,
) {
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

pub(super) struct DecoderDriver {
    decoder: Option<VideoDecoder>,
    cur_cfg: Option<(removent_proto::CodecId, u16, u16)>,
    logged_cfg: Option<(removent_proto::CodecId, u16, u16)>,
    waiting_for_h264: bool,
    catching_up: bool,
    last_catchup: Option<Instant>,
    #[cfg(windows)]
    software_h264: bool,
}

pub(super) enum FrameDecodeAction {
    Decoded,
    NeedKeyframe,
    FatalAbort,
}

impl DecoderDriver {
    pub(super) fn new() -> Self {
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

    pub(super) fn needs_retry_poll(&self) -> bool {
        self.catching_up || (self.decoder.is_none() && !self.waiting_for_h264)
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) async fn process_frame(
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
pub(super) async fn video_sequenced_recv_loop(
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
