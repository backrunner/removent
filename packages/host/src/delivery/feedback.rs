//! Negotiated delivery samples and one-shot retransmission of existing data shards.
use super::DeliveryHealth;
use bytes::Bytes;
use removent_proto::{VideoDelivery, parse_video_datagram};
use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

const HISTORY: usize = 64;
const MAX_BYTES: usize = 512 * 1024;
const MAX_FRAMES: usize = 8;
const MAX_AGE: Duration = Duration::from_millis(100);
const MAX_REPAIR_RTT: Duration = Duration::from_millis(38);

struct Sent {
    id: u64,
    at: Instant,
    data_bytes: usize,
    first_size: usize,
    tail_size: usize,
    paced: bool,
}

struct Cached {
    id: u64,
    at: Instant,
    data: Vec<Bytes>,
    bytes: usize,
}

#[derive(Default)]
pub(super) struct Feedback {
    sent: VecDeque<Sent>,
    cache: VecDeque<Cached>,
    last_request: Option<Instant>,
    gaps_at: Option<Instant>,
}

impl Feedback {
    pub(super) fn has_gaps(&self, now: Instant) -> bool {
        self.gaps_at
            .is_some_and(|t| now.duration_since(t) < Duration::from_millis(750))
    }

    fn validate(&mut self, now: Instant, report: VideoDelivery) -> Option<bool> {
        if report.recovered_frames > report.complete_frames
            || report.complete_frames == 0
            || report.complete_frames > 256
        {
            return None;
        }
        let index = self.sent.iter().position(|s| s.id == report.frame_id)?;
        let sent = &self.sent[index];
        // The first arrived shard may be the short tail after reordering.
        let first = sent
            .data_bytes
            .saturating_sub(report.bytes_after_first as usize);
        if now.duration_since(sent.at) > Duration::from_secs(1)
            || (report.span_us == 0) != (report.bytes_after_first == 0)
            || (report.span_us != 0 && first != sent.first_size && first != sent.tail_size)
        {
            return None;
        }
        let paced = sent.paced;
        self.sent.drain(..=index);
        if report.gaps > 0 {
            self.gaps_at = Some(now);
        }
        Some(paced)
    }

    fn cache(&mut self, now: Instant, id: u64, data: &[Bytes], bytes: usize) {
        if bytes > MAX_BYTES {
            return;
        }
        let mut total = bytes + self.cache.iter().map(|c| c.bytes).sum::<usize>();
        while self.cache.len() >= MAX_FRAMES
            || total > MAX_BYTES
            || self
                .cache
                .front()
                .is_some_and(|c| now.duration_since(c.at) > MAX_AGE)
        {
            let Some(old) = self.cache.pop_front() else {
                break;
            };
            total -= old.bytes;
        }
        let mut ordered = vec![Bytes::new(); data.len()];
        for p in data {
            let Ok((header, _)) = parse_video_datagram(p) else {
                return;
            };
            let Some(slot) = ordered.get_mut(usize::from(header.shard_index)) else {
                return;
            };
            *slot = p.clone();
        }
        self.cache.push_back(Cached {
            id,
            at: now,
            data: ordered,
            bytes,
        });
    }

    fn take(
        &mut self,
        now: Instant,
        id: u64,
        missing: u64,
        remaining_ms: u16,
        rtt: Duration,
    ) -> Option<Vec<Bytes>> {
        if !(1..=4).contains(&missing.count_ones())
            || !(1..=45).contains(&remaining_ms)
            || rtt > MAX_REPAIR_RTT
            || rtt + Duration::from_millis(2) >= Duration::from_millis(remaining_ms.into())
            || self
                .last_request
                .is_some_and(|t| now.duration_since(t) < Duration::from_millis(8))
        {
            return None;
        }
        let i = self.cache.iter().position(|c| c.id == id)?;
        let frame = &self.cache[i];
        if now.duration_since(frame.at) > MAX_AGE
            || missing.checked_shr(frame.data.len() as u32).unwrap_or(0) != 0
        {
            return None;
        }
        self.last_request = Some(now);
        let frame = self.cache.remove(i)?;
        Some(
            frame
                .data
                .into_iter()
                .enumerate()
                .filter_map(|(idx, p)| (missing & (1 << idx) != 0).then_some(p))
                .collect(),
        )
    }
}

impl DeliveryHealth {
    pub(crate) fn clear_repairs(&self) {
        self.window.lock().unwrap().feedback.cache.clear();
    }

    pub(super) fn remember(&self, id: u64, data: &[Bytes], paced: bool) {
        let repair = self.video_repair
            && self
                .conn
                .as_ref()
                .is_some_and(|c| c.inner().rtt() <= MAX_REPAIR_RTT);
        if !self.video_delivery && !repair {
            return;
        }
        let data_bytes = data.iter().map(Bytes::len).sum();
        let mut w = self.window.lock().unwrap();
        let f = &mut w.feedback;
        let at = Instant::now();
        if self.video_delivery {
            if f.sent.len() >= HISTORY {
                f.sent.pop_front();
            }
            f.sent.push_back(Sent {
                id,
                at,
                data_bytes,
                first_size: data[0].len(),
                tail_size: data.iter().map(Bytes::len).min().unwrap_or(0),
                paced,
            });
        }
        if repair {
            f.cache(at, id, data, data_bytes);
        }
    }

    pub(crate) fn observe_delivery(&self, report: VideoDelivery) {
        if !self.video_delivery {
            return;
        }
        let now = Instant::now();
        let mut w = self.window.lock().unwrap();
        let Some(paced) = w.feedback.validate(now, report) else {
            return;
        };
        let span = Duration::from_micros(report.span_us.into());
        // A self-paced train is only a lower bound. Don't let it replace a
        // faster observation unless receiver dispersion shows real slowing.
        if !paced
            || w.link.estimate(now).is_none_or(|rate| {
                u64::from(report.bytes_after_first) * 8000 * 10
                    < u64::from(rate) * u64::from(report.span_us) * 8
            })
        {
            w.link.observe(
                now,
                report.bytes_after_first as usize,
                span,
                (!paced).then_some(report.frame_id),
            );
        }
    }

    pub(crate) fn repair(&self, id: u64, missing: u64, remaining_ms: u16) {
        if !self.video_repair {
            return;
        }
        let Some(conn) = self.conn.as_ref() else {
            return;
        };
        if conn.inner().queued_media_bytes() > 4096 {
            return;
        }
        let rtt = conn.inner().rtt();
        let Some(data) = self.window.lock().unwrap().feedback.take(
            Instant::now(),
            id,
            missing,
            remaining_ms,
            rtt,
        ) else {
            return;
        };
        // Never wait in the control pump or evict existing QUIC datagrams.
        let conn = conn.clone();
        let deadline = tokio::time::Instant::now() + Duration::from_millis(2);
        tokio::spawn(async move {
            for pkt in data {
                if tokio::time::Instant::now() >= deadline
                    || !matches!(
                        tokio::time::timeout_at(deadline, conn.inner().send_datagram_wait(pkt))
                            .await,
                        Ok(Ok(()))
                    )
                {
                    break;
                }
            }
        });
    }
}

#[cfg(test)]
mod tests;
