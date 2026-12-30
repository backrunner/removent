//! Application pacing only controls admission to the transport. Quinn and
//! the kernel remain responsible for packets in flight and congestion control.
use super::DeliveryHealth;
use removent_net::RvpConnection;
use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};
use tokio::time::{Instant as Clock, sleep_until};

const FRESH: Duration = Duration::from_secs(3);
const BURST: Duration = Duration::from_micros(3500);
const QUEUE_MS: usize = 10;
const MIN_SAMPLE: usize = 4096;

#[derive(Default)]
pub(super) struct LinkRate {
    samples: VecDeque<(Instant, u32)>,
    last_probe: Option<Instant>,
    in_flight: Option<(u64, Train)>,
    loss: Option<(Instant, f32, f32)>,
    clean_windows: u8,
    pressure_rate: Option<(Instant, u32)>,
    // Confirm an increase on independent bursts. Ping and receiver feedback
    // for the same frame are not independent capacity probes.
    recovery_probes: VecDeque<(Instant, u64, u32)>,
}

#[derive(Clone, Copy)]
pub(crate) struct Train {
    frame_id: u64,
    pub(crate) started: Instant,
    bytes: usize,
}

impl LinkRate {
    pub(super) fn observe_loss(&mut self, now: Instant, sent: u64, lost: u64) {
        if sent.max(lost) == 0 {
            return;
        }
        // Loss declarations can lag the cut by a full RTT. Two clean,
        // populated windows after overload retire that burst, otherwise
        // stale losses would dominate the much smaller post-cut samples.
        self.clean_windows = if lost == 0 && sent >= 16 {
            self.clean_windows.saturating_add(1)
        } else {
            0
        };
        if self.clean_windows == 2 && self.loss_pct(now) >= 12. {
            self.loss = None;
        }
        let (mut count, mut missing) = (0., 0.);
        if let Some((at, n, l)) = self.loss {
            let age = now.duration_since(at).as_secs_f32();
            if age < 2. {
                let w = (-age / 0.6).exp();
                count = n * w;
                missing = l * w;
            }
        }
        self.loss = Some((now, count + sent.max(lost) as f32, missing + lost as f32));
    }

    pub(super) fn loss_pct(&self, now: Instant) -> f32 {
        match self.loss {
            Some((at, n, l)) if n >= 4. && now.duration_since(at) < Duration::from_secs(2) => {
                (100. * l / n).min(100.)
            }
            _ => 0.,
        }
    }

    pub(super) fn observe(
        &mut self,
        now: Instant,
        bytes: usize,
        elapsed: Duration,
        natural: Option<u64>,
    ) {
        if bytes < MIN_SAMPLE || !(1500..=200_000).contains(&elapsed.as_micros()) {
            return;
        }
        let kbps = (bytes as u64 * 8000 / elapsed.as_micros() as u64).min(1_000_000) as u32;
        if kbps < 128 {
            return;
        }
        if self.samples.len() >= 7 {
            self.samples.pop_front();
        }
        self.samples.push_back((now, kbps));
        if let Some(id) = natural
            && self.pressure_rate.is_some()
        {
            if let Some((_, _, last)) = self
                .recovery_probes
                .iter_mut()
                .find(|(_, frame, _)| *frame == id)
            {
                // Prefer the shorter receive dispersion over a queued Pong.
                *last = (*last).max(kbps);
                return;
            }
            if self.recovery_probes.len() >= 3 {
                self.recovery_probes.pop_front();
            }
            self.recovery_probes.push_back((now, id, kbps));
        }
    }

    pub(super) fn estimate(&self, now: Instant) -> Option<u32> {
        let mut buf = [0; 7];
        let mut n = 0;
        for &(at, rate) in &self.samples {
            if now.duration_since(at) < FRESH {
                buf[n] = rate;
                n += 1;
            }
        }
        if n < 2 {
            return None;
        }
        buf[..n].sort_unstable();
        Some(buf[n / 2])
    }

    pub(super) fn note_pressure(&mut self, now: Instant, rate: u32) {
        if rate > 0 {
            if self
                .pressure_rate
                .is_none_or(|(at, _)| now.duration_since(at) >= Duration::from_secs(1))
            {
                self.samples.clear();
                self.recovery_probes.clear();
                self.in_flight = None;
            }
            self.pressure_rate = Some((now, rate));
        }
    }

    pub(super) fn recovery_rate(&self, now: Instant) -> Option<u32> {
        let (at, rate) = self.pressure_rate?;
        // Don't step back to stale cwnd/high-water after a fixed timeout.
        // Keep following the bottleneck while probes are still arriving.
        let mut rates = [0; 3];
        let mut n = 0;
        for &(t, _, r) in &self.recovery_probes {
            if now.duration_since(t) < FRESH {
                rates[n] = r;
                n += 1;
            }
        }
        if n >= 2 {
            rates[..n].sort_unstable();
            return Some(rates[n - 2]); // at least two trains support this rate
        }
        if now.duration_since(at) < Duration::from_secs(4) {
            return Some(rate);
        }
        None
    }

    pub(super) fn under_pressure(&self, now: Instant) -> bool {
        self.pressure(now).is_some()
    }

    fn pressure(&self, now: Instant) -> Option<u32> {
        self.pressure_rate
            .filter(|(at, _)| now.duration_since(*at) < Duration::from_secs(1))
            .map(|(_, r)| r)
    }

    pub(super) fn reset(&mut self) {
        *self = Self::default();
    }
}

/// Local deadline clock shared by all sequential frames of a video writer.
#[derive(Default)]
pub struct VideoPacer {
    next: Option<Clock>,
}

pub(super) struct Schedule {
    pub rate: Option<u32>,
    queue: usize,
    probe: bool,
}

impl Schedule {
    fn new(wan: bool, estimate: Option<u32>, bytes: usize, probe: bool) -> Self {
        if !wan {
            return Self {
                rate: None,
                queue: usize::MAX,
                probe: false,
            };
        }
        // Admission budget is distinct from the BDP. A partially sent frame
        // cannot be revoked. Always leave time for the last shard to enqueue.
        let rate = estimate
            .filter(|_| !probe)
            .map(|r| r.max((bytes as u32).saturating_mul(8) / 40));
        let queue = estimate.map_or(32 * 1024, |r| {
            (r as usize * QUEUE_MS / 8).clamp(4096, 96 * 1024)
        });
        Self { rate, queue, probe }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DeltaDisposition {
    Sent,
    Stalled,
    Stream,
    Closed,
}

impl VideoPacer {
    /// Keep a single absolute deadline across admission, pacing and enqueue.
    pub async fn send_delta(
        &mut self,
        health: &DeliveryHealth,
        frame_id: u64,
        wire: &[u8],
    ) -> DeltaDisposition {
        use DeltaDisposition::*;
        let Some(conn) = health.conn() else {
            return Stream;
        };
        let quic = !conn.is_tcp();
        let wan = health.is_wan();
        let pressure = health.window.lock().unwrap().link.pressure(Instant::now());
        let loss = if quic { health.recent_loss_pct() } else { 0. };
        // During persistent queueing use the lowest parity tier. Adding 50%
        // parity on top of an already overloaded path feeds back into loss.
        let Some(packets) = removent_proto::packetize_video_datagrams(
            frame_id,
            wire,
            conn.inner().max_datagram_size().unwrap_or(0),
            if pressure.is_some() {
                loss.min(1.)
            } else {
                loss
            },
            quic && wan,
        ) else {
            return Stream;
        };
        let data = usize::from(
            removent_proto::parse_video_datagram(&packets[0])
                .unwrap()
                .0
                .data_shards,
        );
        let plan = health.schedule(wan, packets.iter().take(data).map(|p| p.len()).sum());
        health.begin_write();
        let started = Instant::now();
        let deadline = Clock::now() + Duration::from_millis(45);
        let mut total = 0;
        for (i, pkt) in packets.iter().cloned().enumerate() {
            let len = pkt.len();
            let result = tokio::time::timeout_at(deadline, async {
                self.admit(conn, &plan, len).await;
                // timeout_at polls its inner future first, even after a late wake.
                if Clock::now() >= deadline {
                    return None;
                }
                Some(conn.inner().send_datagram_wait(pkt).await)
            })
            .await
            .unwrap_or(None);
            match result {
                Some(Ok(())) => total += len,
                Some(Err(removent_net::quinn::SendDatagramError::ConnectionLost(_))) => {
                    health.end_write();
                    return Closed;
                }
                _ if i >= data => break, // optional parity, all data already queued
                None => {
                    health.note_write_stall();
                    return Stalled;
                }
                Some(Err(_)) => {
                    health.end_write();
                    return Stream;
                }
            }
        }
        health.remember(frame_id, &packets[..data], plan.rate.is_some());
        health.end_write_bytes(wire.len());
        health.finish_train(&plan, frame_id, started, total);
        Sent
    }

    pub(super) async fn admit(&mut self, conn: &RvpConnection, plan: &Schedule, len: usize) {
        if let Some(rate) = plan.rate {
            let now = Clock::now();
            let next = self.next.unwrap_or(now - BURST).max(now - BURST);
            if next > now {
                sleep_until(next).await;
            }
            self.next = Some(next + Duration::from_nanos(len as u64 * 8_000_000 / u64::from(rate)));
        } else {
            self.next = None;
        }
        if plan.queue != usize::MAX {
            while conn.inner().queued_media_bytes().saturating_add(len) > plan.queue {
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
        }
    }
}

impl DeliveryHealth {
    fn schedule(&self, wan: bool, bytes: usize) -> Schedule {
        let mut window = self.window.lock().unwrap();
        let link = &mut window.link;
        let now = Instant::now();
        let pressure = link.pressure(now);
        let estimate = pressure.or_else(|| link.estimate(now));
        // Use an occasional unpaced natural burst to avoid measuring our
        // own throttle forever. No synthetic media is generated.
        let interval = if let Some((at, _)) = link.pressure_rate
            && estimate.is_some()
        {
            if now.duration_since(at) < Duration::from_secs(15) {
                Duration::from_millis(750)
            } else {
                Duration::from_millis(1250)
            }
        } else if estimate.is_some() {
            Duration::from_secs(2)
        } else {
            Duration::from_millis(250)
        };
        let probe = wan
            && pressure.is_none()
            && bytes >= MIN_SAMPLE
            && self.probes.get().is_some()
            && link
                .last_probe
                .is_none_or(|t| now.duration_since(t) >= interval)
            && link
                .in_flight
                .is_none_or(|(_, t)| now.duration_since(t.started) > Duration::from_secs(1));
        if probe {
            link.last_probe = Some(now);
        }
        let mut plan = Schedule::new(wan, estimate, bytes, probe);
        if wan && plan.rate.is_none() && bytes >= 16384 && !probe {
            // Bound the cold-start burst even before a dispersion sample is usable.
            plan.rate = Some((bytes as u32).saturating_mul(8) / 16);
        }
        plan
    }

    pub(super) fn finish_train(
        &self,
        plan: &Schedule,
        frame_id: u64,
        started: Instant,
        bytes: usize,
    ) {
        if !plan.probe {
            return;
        }
        let (Some(conn), Some(tx)) = (self.conn.clone(), self.probes.get().cloned()) else {
            return;
        };
        // The control stream can overtake queued media. Ignore a train if
        // the local queue never drained or the pump cannot send promptly.
        tokio::spawn(async move {
            while conn.inner().queued_media_bytes() > 256 {
                if started.elapsed() >= Duration::from_millis(40) || tx.is_closed() {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
            let _ = tx.try_send(Train {
                frame_id,
                started,
                bytes,
            });
        });
    }

    pub(crate) fn probe_ping(&self, train: Train) -> Option<u64> {
        if train.started.elapsed() > Duration::from_millis(45) {
            return None;
        }
        let id = self.epoch.elapsed().as_micros() as u64;
        self.window.lock().unwrap().link.in_flight = Some((id, train));
        Some(id)
    }

    pub(crate) fn observe_pong(&self, id: u64) {
        let Some(c) = &self.conn else {
            return;
        };
        let base = c.inner().stats().path.min_rtt;
        let mut w = self.window.lock().unwrap();
        let Some((sent, train)) = w.link.in_flight else {
            return;
        };
        if id != sent {
            return;
        }
        w.link.in_flight = None;
        let span = train.started.elapsed().saturating_sub(base);
        if !base.is_zero() && span >= Duration::from_millis(4) && span <= Duration::from_millis(60)
        {
            w.link
                .observe(Instant::now(), train.bytes, span, Some(train.frame_id));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rate_requires_fresh_evidence_and_resists_one_bad_train() {
        let now = Instant::now();
        let mut link = LinkRate::default();
        link.observe(now, 8000, Duration::from_millis(8), Some(1));
        assert_eq!(link.estimate(now), None);
        link.observe(now, 8000, Duration::from_millis(8), Some(1));
        link.observe(now, 8000, Duration::from_millis(2), Some(1));
        assert_eq!(link.estimate(now), Some(8000));
        assert_eq!(link.estimate(now + FRESH), None);
        link.observe_loss(now, 100, 4);
        link.observe_loss(now, 0, 0);
        assert_eq!(link.loss_pct(now), 4.);
        assert_eq!(link.loss_pct(now + FRESH), 0.);
    }
    #[test]
    fn recovery_forgets_pre_drop_capacity_and_releases_its_limit() {
        let now = Instant::now();
        let mut link = LinkRate::default();
        for _ in 0..2 {
            link.observe(now, 20000, Duration::from_millis(8), Some(1));
        }
        assert_eq!(link.estimate(now), Some(20000));
        assert_eq!(link.recovery_rate(now), None);
        link.note_pressure(now, 2000);
        assert_eq!(link.estimate(now), None);
        assert_eq!(link.recovery_rate(now), Some(2000));
        assert_eq!(link.recovery_rate(now + Duration::from_secs(4)), None);
        let restored = now + Duration::from_secs(6);
        link.observe(restored, 20000, Duration::from_millis(8), Some(1));
        assert_eq!(link.recovery_rate(restored), None);
        let second = restored + Duration::from_millis(750);
        link.observe(second, 20000, Duration::from_millis(8), Some(1));
        assert_eq!(link.recovery_rate(second), None);
        link.observe(second, 20000, Duration::from_millis(8), Some(2));
        assert_eq!(link.recovery_rate(second), Some(20000));
        assert_eq!(
            link.recovery_rate(now + Duration::from_secs(8)),
            Some(20000)
        );
        assert_eq!(link.recovery_rate(second + FRESH), None);
    }

    #[test]
    fn post_cut_clean_windows_retire_old_bursts_but_not_isolated_losses() {
        let now = Instant::now();
        let mut link = LinkRate::default();
        link.observe_loss(now, 300, 180);
        link.observe_loss(now + Duration::from_millis(250), 30, 0);
        assert!(link.loss_pct(now + Duration::from_millis(250)) > 12.);
        link.observe_loss(now + Duration::from_millis(500), 30, 0);
        assert_eq!(link.loss_pct(now + Duration::from_millis(500)), 0.);
        link.observe_loss(now + Duration::from_millis(750), 30, 1);
        for time in [1000, 1250] {
            link.observe_loss(now + Duration::from_millis(time), 30, 0);
        }
        assert!(link.loss_pct(now + Duration::from_millis(1250)) > 0.);
    }
    #[test]
    fn queue_tracks_rate_and_pacing_keeps_a_frame_within_its_deadline() {
        assert_eq!(Schedule::new(true, Some(8000), 15000, false).queue, 10000);
        assert_eq!(
            Schedule::new(true, Some(2000), 60000, false).rate,
            Some(12000)
        );
        assert_eq!(Schedule::new(true, Some(2000), 60000, true).rate, None);
        assert_eq!(
            Schedule::new(false, Some(2000), 60000, false).queue,
            usize::MAX
        );
    }
}
