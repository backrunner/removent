//! Measurements from actual media writes, shared with the control pump.
mod feedback;
mod pacing;
pub use pacing::{DeltaDisposition, VideoPacer};
use removent_net::RvpConnection;
use std::sync::{
    Mutex,
    atomic::{AtomicU64, Ordering},
};
use std::time::{Duration, Instant};

#[derive(Debug, Default, Clone, Copy)]
pub struct InputActivity {
    /// Time since the most recent pointer move/drag, scroll, touch move, or gesture.
    pub continuous_age: Option<Duration>,
    /// Time since the most recent key press, mouse click, touch down/up, or action.
    pub discrete_age: Option<Duration>,
}

#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct DeliverySnapshot {
    pub healthy: Option<bool>,
    pub write_backpressure: bool,
    pub encoder_pressure: bool,
    pub queue_congested: bool,
    pub measured_downstream: bool,
    pub ack_deficit: bool,
    pub residual_gaps: bool,
    pub downstream_loss_pct: f32,
    pub min_rtt_ms: Option<f32>,
    pub queue_delay_ms: f32,
    pub transport_kbps: u32,
    pub cwnd_kbps: u32,
    pub recovery_kbps: u32,
}

pub struct DeliveryHealth {
    epoch: Instant,
    last_continuous_input_ms: AtomicU64,
    last_discrete_input_ms: AtomicU64,
    pub(crate) allow_fallback: bool,
    /// Negotiated RFC 9221 QUIC DATAGRAM real-time delta video mode.
    pub video_datagram: bool,
    video_delivery: bool,
    video_repair: bool,
    pub(crate) input_copy: bool,
    pub(crate) gamepad_features: u64,
    fallback: std::sync::atomic::AtomicBool,
    pub(crate) probes: std::sync::OnceLock<tokio::sync::mpsc::Sender<pacing::Train>>,
    window: Mutex<Window>,
    conn: Option<RvpConnection>,
}

impl Default for DeliveryHealth {
    fn default() -> Self {
        Self {
            epoch: Instant::now(),
            last_continuous_input_ms: AtomicU64::new(0),
            last_discrete_input_ms: AtomicU64::new(0),
            allow_fallback: false,
            video_datagram: false,
            video_delivery: false,
            video_repair: false,
            input_copy: false,
            gamepad_features: 0,
            probes: Default::default(),
            fallback: Default::default(),
            window: Mutex::default(),
            conn: None,
        }
    }
}

#[derive(Default)]
struct Window {
    link: pacing::LinkRate,
    feedback: feedback::Feedback,
    started: Option<Instant>,
    last_completed: Option<(Instant, bool)>,
    slow: bool,
    slow_write: bool,
    sent_packets: u64,
    lost_packets: u64,
    tx_bytes: u64,
    media_written_bytes: u64,
    last_stats_at: Option<Instant>,
    queue_bloat_streak: u8,
    capture_dims: Option<(u32, u32)>,
    encode_load: f64,
    last_encoded_at: Option<Instant>,
}

impl DeliveryHealth {
    pub fn new(conn: RvpConnection) -> Self {
        let stats = conn.inner().stats();
        let path = stats.path;
        let now = Instant::now();
        Self {
            epoch: now,
            last_continuous_input_ms: AtomicU64::new(0),
            last_discrete_input_ms: AtomicU64::new(0),
            allow_fallback: false,
            video_datagram: false,
            video_delivery: false,
            video_repair: false,
            input_copy: false,
            gamepad_features: 0,
            probes: Default::default(),
            fallback: Default::default(),
            window: Mutex::new(Window {
                sent_packets: path.sent_packets,
                lost_packets: path.lost_packets,
                tx_bytes: stats.udp_tx.bytes,
                last_stats_at: Some(now),
                capture_dims: None,
                encode_load: 0.,
                ..Default::default()
            }),
            conn: Some(conn),
        }
    }

    pub fn configure_media(&mut self, features: u64) {
        use removent_proto::feature_bits::*;
        self.gamepad_features = features & (GAMEPAD | LOCAL_GAMEPAD);
        self.input_copy =
            features & INPUT_COPY != 0 && self.conn.as_ref().is_some_and(|c| !c.is_tcp());
        self.video_datagram = features & VIDEO_DATAGRAM != 0;
        self.video_delivery = self.video_datagram && features & VIDEO_DELIVERY != 0;
        self.video_repair = self.video_datagram
            && features & VIDEO_REPAIR != 0
            && self.conn.as_ref().is_some_and(|c| !c.is_tcp());
    }

    fn stamp_ms(&self) -> u64 {
        (self.epoch.elapsed().as_millis() as u64).max(1)
    }

    pub fn note_continuous_input(&self) {
        self.last_continuous_input_ms
            .store(self.stamp_ms(), Ordering::Relaxed);
    }

    pub fn note_discrete_input(&self) {
        self.last_discrete_input_ms
            .store(self.stamp_ms(), Ordering::Relaxed);
    }

    pub fn input_activity(&self) -> InputActivity {
        let now = self.stamp_ms();
        let age =
            |stamp: u64| (stamp != 0).then(|| Duration::from_millis(now.saturating_sub(stamp)));
        InputActivity {
            continuous_age: age(self.last_continuous_input_ms.load(Ordering::Relaxed)),
            discrete_age: age(self.last_discrete_input_ms.load(Ordering::Relaxed)),
        }
    }

    pub(crate) fn request_h264(&self) -> bool {
        self.allow_fallback && !self.fallback.swap(true, Ordering::AcqRel)
    }

    pub(crate) fn h264_requested(&self) -> bool {
        self.fallback.load(Ordering::Acquire)
    }

    pub fn conn(&self) -> Option<&RvpConnection> {
        self.conn.as_ref()
    }

    pub fn note_write_stall(&self) {
        let mut window = self.window.lock().unwrap();
        window.started = None;
        window.last_completed = Some((Instant::now(), false));
        window.slow_write = true;
    }

    pub fn begin_write(&self) {
        self.window.lock().unwrap().started = Some(Instant::now());
    }

    pub fn end_write(&self) {
        self.end_write_bytes(0);
    }

    pub fn end_write_bytes(&self, bytes: usize) {
        let mut window = self.window.lock().unwrap();
        window.media_written_bytes = window.media_written_bytes.saturating_add(bytes as u64);
        if let Some(started) = window.started.take() {
            let healthy = started.elapsed() < Duration::from_millis(100);
            window.last_completed = Some((Instant::now(), healthy));
            window.slow_write |= !healthy;
        } else if bytes > 0 {
            window.last_completed = Some((Instant::now(), true));
        }
    }

    /// Exponentially weighted packet counts across adjacent observation windows.
    pub fn recent_loss_pct(&self) -> f32 {
        self.window.lock().unwrap().link.loss_pct(Instant::now())
    }

    pub(crate) fn reset_path(&self) {
        let mut window = self.window.lock().unwrap();
        window.link.reset();
        window.feedback = Default::default();
        window.queue_bloat_streak = 0;
    }

    pub fn encoder_limited(&self) {
        self.window.lock().unwrap().slow = true;
    }

    pub fn encoded(&self, elapsed: Duration, frame_budget: Duration) {
        self.encoded_at(elapsed, frame_budget, Instant::now());
    }

    fn encoded_at(&self, elapsed: Duration, frame_budget: Duration, now: Instant) {
        let mut window = self.window.lock().unwrap();
        // An idle screen may produce one cold encoder refresh each second.
        // Such isolated work cannot overload a 60 FPS stream; do not preserve
        // an old busy-window average across that idle interval.
        if window
            .last_encoded_at
            .replace(now)
            .is_none_or(|at| now.duration_since(at) > Duration::from_millis(250))
        {
            window.encode_load = 0.;
        }
        let load = elapsed.as_secs_f64() / frame_budget.as_secs_f64().max(0.001);
        window.encode_load += (load - window.encode_load) / 16.;
        window.slow |= window.encode_load > 1.2;
    }

    pub fn set_capture_dims(&self, width: u32, height: u32) {
        self.window.lock().unwrap().capture_dims = Some((width, height));
    }

    pub fn capture_dims(&self) -> Option<(u32, u32)> {
        self.window.lock().unwrap().capture_dims
    }

    pub fn frame_work_load(&self) -> f64 {
        self.window.lock().unwrap().encode_load
    }

    pub fn is_wan(&self) -> bool {
        self.conn.as_ref().is_some_and(|conn| {
            let path = conn.inner().stats().path;
            path.sent_packets > 0 && path.min_rtt >= Duration::from_millis(15)
        })
    }

    /// A fixed large send budget hides seconds of stale media on narrow links.
    /// Track the selected bitrate and base RTT, rather than a queue-inflated RTT.
    /// Keep a small burst allowance and bound fast/high-latency paths as well.
    pub fn update_send_budget(&self, bitrate_kbps: u32) {
        if let Some(conn) = &self.conn {
            let rtt = conn.inner().stats().path.min_rtt;
            conn.inner().set_send_window(send_budget(bitrate_kbps, rtt));
        }
    }

    /// None means no fresh evidence, not a healthy network. A degraded static
    /// screen sends a cached refresh once per second to obtain fresh evidence.
    pub fn sample(&self) -> Option<bool> {
        self.sample_with_write_backpressure().0
    }

    /// Distinguish blocked media writes from loss or encoder pressure. Only
    /// active stalls and newly completed slow writes count toward fast relief.
    pub(crate) fn sample_with_write_backpressure(&self) -> (Option<bool>, bool) {
        let snap = self.sample_delivery();
        (snap.healthy, snap.write_backpressure)
    }

    /// Rich transport and media-write snapshot including QUIC base RTT,
    /// queueing delay (`rtt - min_rtt`), BBR cwnd capacity, and drained throughput.
    pub(crate) fn sample_delivery(&self) -> DeliverySnapshot {
        let mut window = self.window.lock().unwrap();
        let now = Instant::now();
        let mut loss = false;
        let mut downstream_loss_pct = 0.0f32;
        let mut min_rtt_ms = None;
        let mut queue_delay_ms = 0.0f32;
        let mut queue_congested = false;
        let mut measured_downstream = false;
        let mut ack_deficit = false;
        let mut transport_kbps = 0u32;
        let mut cwnd_kbps = 0u32;
        let media_bytes = std::mem::take(&mut window.media_written_bytes);
        let elapsed_s = window
            .last_stats_at
            .replace(now)
            .map_or(0.0, |at| now.saturating_duration_since(at).as_secs_f64());

        if let Some(conn) = &self.conn {
            let stats = conn.inner().stats();
            let path = stats.path;
            let sent = path.sent_packets.saturating_sub(window.sent_packets);
            let lost = path.lost_packets.saturating_sub(window.lost_packets);
            let tx_bytes = stats.udp_tx.bytes.saturating_sub(window.tx_bytes);
            window.sent_packets = path.sent_packets;
            window.lost_packets = path.lost_packets;
            window.tx_bytes = stats.udp_tx.bytes;

            window.link.observe_loss(now, sent, lost);
            let loss_ratio = if sent.max(lost) > 0 {
                lost as f64 / sent.max(lost) as f64
            } else {
                0.0
            };
            measured_downstream = sent >= 4 && !path.min_rtt.is_zero() && !conn.is_tcp();
            downstream_loss_pct = window.link.loss_pct(now);
            loss = downstream_loss_pct > 2.;

            if path.min_rtt > Duration::ZERO && path.sent_packets > 0 {
                let base_ms = path.min_rtt.as_secs_f32() * 1000.0;
                min_rtt_ms = Some(base_ms);
                queue_delay_ms = path.rtt.saturating_sub(path.min_rtt).as_secs_f32() * 1000.0;
                // Ignore brief BBR ProbeBW RTT excursions; require sustained
                // queueing delay while actively sending media.
                let queue_threshold = (base_ms * 0.45).clamp(35.0, 90.0);
                let active_send = sent >= 4 || window.started.is_some();
                if active_send && queue_delay_ms > queue_threshold {
                    window.queue_bloat_streak = window.queue_bloat_streak.saturating_add(1);
                } else {
                    window.queue_bloat_streak = 0;
                }
                queue_congested = window.queue_bloat_streak >= 2;
            }

            if path.cwnd > 0 && path.min_rtt >= Duration::from_millis(2) && sent >= 4 {
                // Quinn BBR targets cwnd ≈ 2 * BDP in ProbeBW -> BDP/min_rtt = cwnd * 4 / min_rtt.
                let bdp_kbps = (path.cwnd as f64 * 4.0 / path.min_rtt.as_secs_f64() / 1000.0)
                    .min(f64::from(u32::MAX)) as u32;
                // Under queue bloat, effective pacing rate is bounded by actual inflated RTT.
                let rtt_s = path.rtt.max(path.min_rtt).as_secs_f64();
                let rtt_kbps =
                    (path.cwnd as f64 * 8.0 / rtt_s / 1000.0).min(f64::from(u32::MAX)) as u32;
                cwnd_kbps = bdp_kbps.min(rtt_kbps);
                if let Some(rate) = window.link.estimate(now) {
                    cwnd_kbps = cwnd_kbps.min(rate);
                }
            }

            if sent >= 4 && elapsed_s >= 0.05 {
                // QUIC declares losses for previous windows. A short interval
                // after a cut can report more losses than new sends. Smooth
                // the correction before using it as a rate signal.
                let good_ratio =
                    (1.0 - loss_ratio.min(f64::from(downstream_loss_pct) * 0.01)).clamp(0.05, 1.0);
                let udp_kbps = (tx_bytes as f64 * 8.0 * good_ratio / elapsed_s / 1000.0)
                    .min(f64::from(u32::MAX)) as u32;
                let drained_kbps = if media_bytes > 0 {
                    (media_bytes as f64 * 8.0 / elapsed_s / 1000.0).min(f64::from(u32::MAX)) as u32
                } else {
                    0
                };
                // A short, populated ACK window can detect an abrupt drop before
                // either cwnd or smoothed losses have caught up. Require three
                // independent signals, and never infer capacity from idle traffic.
                let ack = if measured_downstream
                    && sent >= 32
                    && lost <= sent
                    && loss_ratio >= 0.10
                    && queue_delay_ms >= 15.
                    && drained_kbps > 0
                    && !window.link.under_pressure(now)
                {
                    conn.inner()
                        .recent_ack_kbps()
                        .filter(|&r| u64::from(r) * 3 < u64::from(drained_kbps.min(udp_kbps)))
                } else {
                    None
                };
                ack_deficit = ack.is_some();
                let overloaded =
                    ack_deficit || queue_congested || (downstream_loss_pct >= 12. && lost > 0);
                if overloaded && media_bytes > 0 {
                    window.link.note_pressure(now, ack.unwrap_or(udp_kbps));
                }
                let raw_kbps = if let Some(rate) = ack {
                    rate
                } else if overloaded && udp_kbps > 0 {
                    udp_kbps
                } else if drained_kbps > 0 {
                    // Exclude FEC bytes from useful throughput. Local writes alone do not imply delivery.
                    drained_kbps.min(udp_kbps.max(drained_kbps / 2))
                } else {
                    udp_kbps
                };
                transport_kbps = if cwnd_kbps > 0 && raw_kbps > 0 {
                    raw_kbps.min(cwnd_kbps.saturating_mul(3) / 2)
                } else {
                    raw_kbps
                };
            }
        } else if media_bytes > 0 && elapsed_s >= 0.05 {
            transport_kbps =
                (media_bytes as f64 * 8.0 / elapsed_s / 1000.0).min(f64::from(u32::MAX)) as u32;
        }

        let stalled = window
            .started
            .is_some_and(|t| t.elapsed() >= Duration::from_millis(100));
        let write_backpressure = std::mem::take(&mut window.slow_write) || stalled;
        let healthy = if write_backpressure || window.slow || loss || queue_congested || ack_deficit
        {
            Some(false)
        } else {
            window
                .last_completed
                .filter(|(at, _)| at.elapsed() <= Duration::from_millis(1800))
                .map(|(_, healthy)| healthy)
        };
        let encoder_pressure = std::mem::take(&mut window.slow);
        DeliverySnapshot {
            encoder_pressure,
            queue_congested,
            measured_downstream,
            ack_deficit,
            residual_gaps: window.feedback.has_gaps(now),
            downstream_loss_pct,
            healthy,
            write_backpressure,
            min_rtt_ms,
            queue_delay_ms,
            transport_kbps,
            cwnd_kbps,
            recovery_kbps: window.link.recovery_rate(now).unwrap_or_default(),
        }
    }
}

fn send_budget(bitrate_kbps: u32, base_rtt: Duration) -> u64 {
    let in_flight = f64::from(bitrate_kbps) * 125. * base_rtt.as_secs_f64().clamp(0.001, 1.);
    (in_flight as u64 + 32 * 1024).clamp(64 * 1024, 2 * 1024 * 1024)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn idle_refreshes_do_not_reuse_a_busy_workload_or_ratchet_quality_down() {
        let health = DeliveryHealth::default();
        let budget = Duration::from_millis(16);
        let t = Instant::now();
        for i in 0..100 {
            health.encoded_at(
                Duration::from_millis(30),
                budget,
                t + Duration::from_millis(i * 16),
            );
        }
        assert_eq!(health.sample(), Some(false));
        for second in 2..30 {
            health.begin_write();
            health.end_write();
            health.encoded_at(
                Duration::from_millis(100),
                budget,
                t + Duration::from_secs(second),
            );
            assert_eq!(health.sample(), Some(true));
        }
    }
    #[test]
    fn send_budget_shrinks_with_quality_without_capping_fast_wan_to_lan_bursts() {
        assert_eq!(send_budget(1000, Duration::from_millis(150)), 64 * 1024);
        assert_eq!(send_budget(48000, Duration::from_millis(1)), 64 * 1024);
        assert!(send_budget(24000, Duration::from_millis(80)) >= 240_000);
        assert_eq!(
            send_budget(u32::MAX, Duration::from_secs(10)),
            2 * 1024 * 1024
        );
    }
    #[test]
    fn sustained_frame_work_pressure_is_detected_but_one_spike_is_not() {
        let health = DeliveryHealth::default();
        let budget = Duration::from_millis(8);
        health.begin_write();
        health.end_write();
        for _ in 0..100 {
            health.encoded(Duration::from_millis(3), budget);
        }
        health.encoded(Duration::from_millis(50), budget);
        assert_eq!(health.sample(), Some(true));
        for _ in 0..100 {
            health.encoded(Duration::from_millis(14), budget);
        }
        assert_eq!(health.sample(), Some(false));
        for _ in 0..100 {
            health.encoded(Duration::from_millis(3), budget);
        }
        health.sample();
        assert_eq!(health.sample(), Some(true));
    }
    #[test]
    fn idle_stalls_and_recovery_require_fresh_writes() {
        let health = DeliveryHealth::default();
        assert_eq!(health.sample(), None);
        health.begin_write();
        health.end_write();
        assert_eq!(health.sample(), Some(true));
        health
            .window
            .lock()
            .unwrap()
            .last_completed
            .as_mut()
            .unwrap()
            .0 -= Duration::from_secs(2);
        assert_eq!(health.sample(), None);
        health.begin_write();
        *health.window.lock().unwrap().started.as_mut().unwrap() -= Duration::from_secs(1);
        assert_eq!(health.sample(), Some(false));
        health.end_write();
        assert_eq!(health.sample(), Some(false));
        health.begin_write();
        health.end_write();
        assert_eq!(health.sample(), Some(true));
    }

    #[test]
    fn completed_slow_write_counts_once_and_encoder_pressure_is_distinct() {
        let health = DeliveryHealth::default();
        health.begin_write();
        *health.window.lock().unwrap().started.as_mut().unwrap() -= Duration::from_millis(200);
        assert_eq!(health.sample_with_write_backpressure(), (Some(false), true));
        health.end_write();
        assert_eq!(health.sample_with_write_backpressure(), (Some(false), true));
        assert_eq!(
            health.sample_with_write_backpressure(),
            (Some(false), false)
        );
        health.begin_write();
        health.end_write();
        health.encoder_limited();
        assert_eq!(
            health.sample_with_write_backpressure(),
            (Some(false), false)
        );
    }
}
