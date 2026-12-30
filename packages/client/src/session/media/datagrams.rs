use super::reorder::{MAX_WAIT, Reorder};
use super::*;
use removent_proto::{VideoDatagramAssembler, VideoDatagramHeader};
use std::collections::BTreeMap;

/// A later frame or a parity tail is strong evidence of a hole. Leave
/// a short grace period for normal reordering and local XOR first.
const GRACE: Duration = Duration::from_millis(3);
const IDLE: Duration = Duration::from_millis(8);
const MAX_RTT: Duration = Duration::from_millis(38);

struct Pending {
    first: Instant,
    check: Instant,
    requested: bool,
}

#[derive(Default)]
struct Requests {
    pending: BTreeMap<u64, Pending>,
    last_requested: u64,
}

impl Requests {
    fn track(&mut self, asm: &VideoDatagramAssembler, h: VideoDatagramHeader, now: Instant) {
        self.pending.retain(|id, p| {
            if *id < h.frame_id && !p.requested {
                p.check = p.check.min(now + GRACE);
            }
            asm.is_pending(*id)
        });
        if h.frame_id <= self.last_requested || !asm.is_pending(h.frame_id) {
            return;
        }
        let p = self.pending.entry(h.frame_id).or_insert(Pending {
            first: now,
            check: now + IDLE,
            requested: false,
        });
        if !p.requested {
            let tail = h.shard_index + 1 == h.data_shards + h.parity_shards();
            p.check = if tail { now + GRACE } else { now + IDLE };
            p.check = p.check.min(p.first + MAX_WAIT);
        }
    }

    fn deadline(&self) -> Option<Instant> {
        self.pending.values().map(|p| p.check).min()
    }

    fn due(
        &mut self,
        asm: &VideoDatagramAssembler,
        order: &Reorder,
        rtt: Duration,
        now: Instant,
        commands: &mpsc::Sender<ControlMsg>,
    ) -> bool {
        let mut expired = false;
        self.pending.retain(|&id, p| {
            if id <= order.retired() {
                return false;
            }
            if p.check > now {
                return true;
            }
            let Some(missing) = asm.missing_data_mask(id) else {
                return false;
            };
            if p.requested {
                expired |= order.retired().checked_add(1) == Some(id);
                return false;
            }
            // Budget starts at detection, additionally bounded by frame age.
            let until = (now + rtt + Duration::from_millis(7)).min(p.first + MAX_WAIT);
            let left = until.saturating_duration_since(now);
            if order.retired() == 0
                || id != order.retired().saturating_add(1)
                || !(1..=4).contains(&missing.count_ones())
                || rtt > MAX_RTT
                || left <= rtt + GRACE
            {
                return false;
            }
            if commands
                .try_send(ControlMsg::VideoRepair {
                    frame_id: id,
                    missing,
                    remaining_ms: left.as_millis() as u16,
                })
                .is_err()
            {
                return false;
            }
            self.last_requested = id;
            p.requested = true;
            p.check = until;
            order.repairing(id, until);
            true
        });
        expired
    }
}

pub(super) struct Ingest {
    pub(super) conn: RvpConnection,
    pub(super) order: Arc<Reorder>,
    pub(super) feedback: Arc<VideoFeedback>,
    pub(super) commands: mpsc::Sender<ControlMsg>,
    pub(super) last_kf: Arc<Mutex<Option<Instant>>>,
    pub(super) delivery: bool,
    pub(super) repair: bool,
}

impl Ingest {
    pub(super) async fn run(self, out_tx: mpsc::Sender<IncomingVideoFrame>) {
        let mut assembler = VideoDatagramAssembler::new();
        let mut requests = Requests::default();
        loop {
            let deadline = requests.deadline();
            let packet = tokio::select! {
                _ = async {
                    if let Some(t) = deadline { tokio::time::sleep_until(t.into()).await; }
                }, if deadline.is_some() => {
                    let expired = requests.due(
                        &assembler, &self.order, self.conn.inner().rtt(), Instant::now(), &self.commands,
                    );
                    if expired && request_keyframe_with_interval(
                        &self.commands, &self.last_kf, sequencer::DATAGRAM_KEYFRAME_MIN_INTERVAL,
                    ) {
                        self.feedback.note_unrecovered_gap();
                    }
                    continue;
                }
                result = self.conn.inner().read_datagram() => match result {
                    Ok(packet) => packet,
                    Err(_) => break,
                }
            };
            let now = Instant::now();
            assembler.retire_up_to(self.order.retired());
            let complete = assembler.receive_timed(&packet, now);
            let Some((id, wire, mut sample)) = complete else {
                if self.repair
                    && self.conn.inner().rtt() <= MAX_RTT
                    && let Ok((h, _)) = removent_proto::parse_video_datagram(&packet)
                    && h.frame_id > self.order.retired()
                {
                    requests.track(&assembler, h, now);
                }
                continue;
            };
            requests.pending.remove(&id);
            if requests.last_requested == id {
                sample.bytes_after_first = 0;
                sample.span_us = 0;
            }
            let Ok((hdr, _)) = parse_video_header(&wire) else {
                continue;
            };
            if hdr.frame_id != id
                || !payload_len_ok(hdr.payload_len)
                || wire.len() != removent_proto::VIDEO_HEADER_LEN + hdr.payload_len as usize
            {
                continue;
            }
            if self.delivery {
                self.feedback.record_delivery(sample);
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
}

#[cfg(test)]
mod tests;
