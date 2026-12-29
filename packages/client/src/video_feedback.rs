//! Bounded, event-driven receiver measurements. A quiet static screen produces
//! no healthy samples; the host uses actual refresh writes to probe recovery.
use removent_net::RvpConnection;
use removent_proto::ControlMsg;
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::mpsc;

/// Measurements for the most recent receiver report. No renderer timing is
/// inferred from decoded frames, and an idle screen has no decode sample.
#[derive(Debug, Default, Clone, Copy)]
pub struct VideoSnapshot {
    pub codec: Option<removent_proto::CodecId>,
    pub dxva: Option<bool>,
    pub rtt_ms: f32,
    pub recv_kbps: u32,
    pub decode_peak_ms: Option<f32>,
}

#[derive(Clone)]
pub struct VideoDiagnostics(pub(crate) Arc<Mutex<ClientNetworkState>>);
impl VideoDiagnostics {
    pub fn snapshot(&self) -> VideoSnapshot {
        self.0.lock().unwrap().video
    }
}

#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct ClientNetworkState {
    pub profile: removent_proto::NetworkProfile,
    pub max_bitrate_kbps: u32,
    pub supports_network_hint: bool,
    pub video_datagram: bool,
    pub hevc_fallback: bool,
    pub paused: bool,
    pub video: VideoSnapshot,
}

#[derive(Default)]
pub(crate) struct VideoFeedback {
    window: Mutex<Window>,
    pub(crate) decoded_frames: std::sync::atomic::AtomicU64,
    pub(crate) unrecovered_gaps: std::sync::atomic::AtomicU64,
}

#[derive(Default)]
struct Window {
    codec: Option<removent_proto::CodecId>,
    dxva: Option<bool>,
    bytes: u64,
    partial_since: Option<Instant>,
    previous: Option<(i64, Instant)>,
    jitter_ms: f32,
    jitter_observed: bool,
    decode_ms: f32,
    sync_work_ms: f32,
    decode_lag_ms: f32,
    busy_frames: u8,
    pending: VecDeque<(i64, Instant)>,
    min_rtt_ms: Option<f32>,
    min_rtt_at: Option<Instant>,
    bad_streak: u8,
    good_streak: u8,
    congested: bool,
    last_hint_at: Option<Instant>,
}

impl VideoFeedback {
    pub(crate) fn note_unrecovered_gap(&self) {
        self.unrecovered_gaps
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }

    pub(crate) fn backend(&self, codec: removent_proto::CodecId, dxva: Option<bool>) {
        let mut window = self.window.lock().unwrap();
        window.codec = Some(codec);
        window.dxva = dxva;
    }

    fn snapshot(&self, rtt_ms: f32, report: Option<&ControlMsg>) -> VideoSnapshot {
        let window = self.window.lock().unwrap();
        let (recv_kbps, decode_peak_ms) = match report {
            Some(ControlMsg::StatsReport {
                recv_kbps,
                decode_ms,
                ..
            }) => (*recv_kbps, (*decode_ms > 0.).then_some(*decode_ms)),
            _ => (0, None),
        };
        VideoSnapshot {
            codec: window.codec,
            dxva: window.dxva,
            rtt_ms,
            recv_kbps,
            decode_peak_ms,
        }
    }

    pub(crate) fn begin_frame(&self) {
        self.window.lock().unwrap().partial_since = Some(Instant::now());
    }

    pub(crate) fn decode_returned(&self, elapsed: Duration) {
        self.window.lock().unwrap().sync_work_ms = elapsed.as_secs_f32() * 1000.;
    }

    pub(crate) fn received(&self, pts: i64, bytes: usize) -> bool {
        self.received_at(pts, bytes, Instant::now())
    }

    fn received_at(&self, pts: i64, bytes: usize, now: Instant) -> bool {
        let mut w = self.window.lock().unwrap();
        w.bytes = w.bytes.saturating_add(bytes as u64);
        w.partial_since = None;
        let work = std::mem::take(&mut w.sync_work_ms);
        if let Some((previous_pts, at)) = w.previous.replace((pts, now)) {
            let source_us = pts.saturating_sub(previous_pts);
            // Cached-screen refreshes use monotonic PTS (+1us), not a new
            // capture timestamp. Neither those nor long idle gaps are jitter.
            if (4_000..=500_000).contains(&source_us)
                && now.duration_since(at) < Duration::from_secs(2)
            {
                let arrival_ms = now.duration_since(at).as_secs_f32() * 1000.;
                let frame_ms = source_us as f32 / 1000.;
                // Only count synchronous decoder work that prevented reading
                // the next packet. Network stalls and idle gaps reset the run.
                // Using deltas avoids comparing clocks across two machines.
                let busy = work > 0. && arrival_ms - work < 3. && frame_ms <= 100.;
                if busy {
                    w.decode_lag_ms = (w.decode_lag_ms + work - frame_ms).clamp(0., 1000.);
                    w.busy_frames = w.busy_frames.saturating_add(1);
                } else {
                    w.decode_lag_ms = 0.;
                    w.busy_frames = 0;
                }
                let variation = (arrival_ms - frame_ms.max(work)).abs();
                // Smooth interarrival variation across frames. A window maximum
                // mistakes a single scheduler/keyframe burst for sustained
                // congestion, repeatedly reducing even a healthy wired LAN.
                w.jitter_ms += (variation - w.jitter_ms) / 16.;
                w.jitter_observed = true;
            } else {
                // Capture restarts and static refreshes break the timing series.
                w.jitter_ms = 0.;
                w.decode_lag_ms = 0.;
                w.busy_frames = 0;
            }
        }
        w.busy_frames >= 4 && w.decode_lag_ms >= 180.
    }

    pub(crate) fn decoding(&self, pts: i64) {
        let mut w = self.window.lock().unwrap();
        if w.pending.len() == 32 {
            w.pending.pop_front();
        }
        w.pending.push_back((pts, Instant::now()));
    }

    pub(crate) fn decoded(&self, pts: i64) {
        self.decoded_frames
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let mut w = self.window.lock().unwrap();
        if let Some(index) = w.pending.iter().position(|(id, _)| *id == pts) {
            let (_, at) = w.pending[index];
            w.decode_ms = w.decode_ms.max(at.elapsed().as_secs_f32() * 1000.);
            // Low-latency decoders are ordered; discard skipped old outputs.
            w.pending.drain(..=index);
        }
    }

    pub(crate) fn decode_failed(&self, pts: i64) {
        self.window
            .lock()
            .unwrap()
            .pending
            .retain(|(id, _)| *id != pts);
    }

    pub(crate) fn reset_for_pause(&self) {
        let mut w = self.window.lock().unwrap();
        w.bytes = 0;
        w.partial_since = None;
        w.previous = None;
        w.sync_work_ms = 0.;
        w.decode_lag_ms = 0.;
        w.busy_frames = 0;
        w.jitter_ms = 0.;
        w.jitter_observed = false;
        w.decode_ms = 0.;
        w.pending.clear();
        w.bad_streak = 0;
        w.good_streak = 0;
    }

    #[cfg(test)]
    fn report(
        &self,
        elapsed: Duration,
        rtt_ms: f32,
        loss_pct: f32,
        now: Instant,
    ) -> Option<ControlMsg> {
        self.report_with_network(
            elapsed,
            rtt_ms,
            loss_pct,
            now,
            ClientNetworkState::default(),
        )
        .0
    }

    fn report_with_network(
        &self,
        elapsed: Duration,
        rtt_ms: f32,
        loss_pct: f32,
        now: Instant,
        network: ClientNetworkState,
    ) -> (Option<ControlMsg>, Option<ControlMsg>) {
        if network.paused {
            self.reset_for_pause();
            return (None, None);
        }
        let mut w = self.window.lock().unwrap();
        let active =
            w.bytes > 0 || w.partial_since.is_some() || !w.pending.is_empty() || w.decode_ms > 0.;
        let recv_kbps = (w.bytes as f64 * 8. / elapsed.as_secs_f64().max(0.001) / 1000.)
            .min(f64::from(u32::MAX)) as u32;
        if rtt_ms.is_finite() && rtt_ms > 0. {
            match (w.min_rtt_ms, w.min_rtt_at) {
                (Some(base), Some(_)) if rtt_ms < base => {
                    w.min_rtt_ms = Some(rtt_ms);
                    w.min_rtt_at = Some(now);
                }
                (Some(base), Some(at)) if now.duration_since(at) >= Duration::from_secs(60) => {
                    // Gently relax baseline over 60s so a permanent Wi-Fi → cellular
                    // route shift recalibrates without triggering permanent bloat.
                    w.min_rtt_ms = Some(base * 0.85 + rtt_ms * 0.15);
                    w.min_rtt_at = Some(now);
                }
                (None, _) => {
                    w.min_rtt_ms = Some(rtt_ms);
                    w.min_rtt_at = Some(now);
                }
                _ => {}
            }
        }
        let baseline_rtt = w.min_rtt_ms.unwrap_or(rtt_ms);
        let rtt_bloat_ms = if rtt_ms.is_finite() && baseline_rtt.is_finite() {
            (rtt_ms - baseline_rtt).max(0.)
        } else {
            0.
        };
        let mut jitter_ms = if w.jitter_observed { w.jitter_ms } else { 0. };
        let mut stall_excess_ms = 0.0f32;
        if let Some(at) = w.partial_since {
            // Anchor stall allowance to baseline RTT so cellular bufferbloat cannot
            // stretch the allowance and mask congestion.
            let allowance = (baseline_rtt * 2.).max(200.);
            stall_excess_ms = (now.duration_since(at).as_secs_f32() * 1000. - allowance).max(0.);
            jitter_ms = jitter_ms.max(stall_excess_ms);
        }
        // Surface severe cellular/WAN bufferbloat (>80ms above baseline RTT) to
        // legacy hosts via StatsReport jitter as well as explicit NetworkHint.
        if active && rtt_bloat_ms > 80. {
            jitter_ms = jitter_ms.max(rtt_bloat_ms - 55.);
        }
        let decode_ms = w.pending.front().map_or(w.decode_ms, |(_, at)| {
            w.decode_ms
                .max(now.duration_since(*at).as_secs_f32() * 1000.)
        });
        w.bytes = 0;
        w.jitter_observed = false;
        w.decode_ms = 0.;

        let mut hint = None;
        if active && network.supports_network_hint {
            let degraded =
                loss_pct > 2.0 || jitter_ms > 25.0 || rtt_bloat_ms > 80.0 || stall_excess_ms > 50.0;
            let clean =
                loss_pct < 0.5 && jitter_ms < 10.0 && rtt_bloat_ms < 25.0 && stall_excess_ms == 0.0;
            if degraded {
                w.bad_streak = w.bad_streak.saturating_add(1);
                w.good_streak = 0;
                if w.bad_streak >= 2
                    && w.last_hint_at
                        .is_none_or(|t| now.duration_since(t) >= Duration::from_millis(1500))
                {
                    w.congested = true;
                    w.last_hint_at = Some(now);
                    hint = Some(ControlMsg::NetworkHint {
                        profile: network.profile,
                        max_bitrate_kbps: network.max_bitrate_kbps,
                        congested: true,
                    });
                }
            } else if clean {
                w.bad_streak = 0;
                w.good_streak = w.good_streak.saturating_add(1);
                if w.congested && w.good_streak >= 6 {
                    w.congested = false;
                    w.last_hint_at = Some(now);
                    hint = Some(ControlMsg::NetworkHint {
                        profile: network.profile,
                        max_bitrate_kbps: network.max_bitrate_kbps,
                        congested: false,
                    });
                }
            } else {
                w.bad_streak = 0;
                w.good_streak = 0;
            }
        }

        let stats = active.then_some(ControlMsg::StatsReport {
            rtt_ms,
            loss_pct,
            recv_kbps,
            jitter_ms,
            decode_ms,
            // Decoded output is not presentation; do not invent renderer FPS.
            render_fps: 0.,
        });
        (stats, hint)
    }
}

pub(crate) async fn report_loop(
    conn: RvpConnection,
    feedback: Arc<VideoFeedback>,
    commands: mpsc::Sender<ControlMsg>,
    network_state: Arc<Mutex<ClientNetworkState>>,
) {
    let mut tick = tokio::time::interval(Duration::from_millis(250));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut previous = conn.inner().stats().path;
    let mut last = Instant::now();
    loop {
        tokio::select! {
            _ = commands.closed() => break,
            _ = conn.inner().closed() => break,
            _ = tick.tick() => {
                let now = Instant::now();
                let path = conn.inner().stats().path;
                let sent = path.sent_packets.saturating_sub(previous.sent_packets);
                let lost = path.lost_packets.saturating_sub(previous.lost_packets);
                // Locally observable upstream loss. Host delivery health also
                // measures its own downstream losses and blocked writes.
                let loss = if sent == 0 { 0. } else { (lost as f32 * 100. / sent as f32).min(100.) };
                let network = *network_state.lock().unwrap();
                let rtt_ms = conn.inner().rtt().as_secs_f32() * 1000.;
                let (report, hint) = feedback.report_with_network(
                    now.duration_since(last),
                    rtt_ms,
                    loss,
                    now,
                    network,
                );
                let snapshot = feedback.snapshot(rtt_ms, report.as_ref());
                network_state.lock().unwrap().video = snapshot;
                previous = path;
                last = now;
                if let Some(hint) = hint {
                    let _ = commands.try_send(hint);
                }
                if let Some(report) = report {
                    // Telemetry must never wait ahead of input/control messages.
                    let _ = commands.try_send(report);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn synchronous_decoder_backlog_is_distinct_from_network_wait() {
        let f = VideoFeedback::default();
        let mut t = Instant::now();
        f.received_at(0, 100, t);
        for i in 1..=12 {
            f.decode_returned(Duration::from_millis(1));
            t += Duration::from_millis(50);
            assert!(!f.received_at(i * 16_000, 100, t));
        }
        for i in 13..=18 {
            f.decode_returned(Duration::from_millis(49));
            t += Duration::from_millis(50);
            assert_eq!(f.received_at(i * 16_000, 100, t), i == 18);
        }
        // An idle refresh cannot trigger another catch-up.
        assert!(!f.received_at(288001, 100, t + Duration::from_secs(1)));
    }

    #[test]
    fn snapshots_follow_fallback_and_clear_idle_rates() {
        use removent_proto::CodecId;
        let f = VideoFeedback::default();
        f.backend(CodecId::Hevc, Some(true));
        let active = f.snapshot(
            3.,
            Some(&ControlMsg::StatsReport {
                rtt_ms: 3.,
                recv_kbps: 18_000,
                decode_ms: 12.,
                jitter_ms: 0.,
                loss_pct: 0.,
                render_fps: 0.,
            }),
        );
        assert_eq!(active.codec, Some(CodecId::Hevc));
        assert_eq!(active.dxva, Some(true));
        assert_eq!(active.decode_peak_ms, Some(12.));
        assert_eq!(active.recv_kbps, 18000);
        f.backend(CodecId::H264, Some(false));
        let idle = f.snapshot(2., None);
        assert_eq!(idle.codec, Some(CodecId::H264));
        assert_eq!(idle.dxva, Some(false));
        assert_eq!(idle.decode_peak_ms, None);
        assert_eq!(idle.recv_kbps, 0);
    }
    #[test]
    fn static_probes_are_not_jitter_and_idle_is_not_bandwidth_evidence() {
        let f = VideoFeedback::default();
        let t = Instant::now();
        assert!(f.report(Duration::from_millis(500), 80., 0., t).is_none());
        f.received_at(1, 1000, t);
        f.received_at(2, 1000, t + Duration::from_secs(1));
        let r = f
            .report(Duration::from_secs(1), 80., 0., t + Duration::from_secs(1))
            .unwrap();
        assert!(matches!(
            r,
            ControlMsg::StatsReport {
                jitter_ms: 0.,
                recv_kbps: 16,
                ..
            }
        ));
        assert!(
            f.report(
                Duration::from_millis(500),
                80.,
                0.,
                t + Duration::from_secs(2)
            )
            .is_none()
        );
    }

    #[test]
    fn sustained_arrival_jitter_and_partial_frame_stalls_reach_feedback() {
        let f = VideoFeedback::default();
        let t = Instant::now();
        f.received_at(0, 1000, t);
        for i in 1..=32 {
            f.received_at(
                i * 33_333,
                1000,
                t + Duration::from_micros(i as u64 * 133_333),
            );
        }
        let r = f
            .report(
                Duration::from_millis(500),
                80.,
                0.,
                t + Duration::from_secs(5),
            )
            .unwrap();
        assert!(matches!(r, ControlMsg::StatsReport { jitter_ms, .. } if jitter_ms > 85.));
        f.window.lock().unwrap().partial_since = Some(t);
        let r = f
            .report(
                Duration::from_millis(500),
                80.,
                0.,
                t + Duration::from_millis(500),
            )
            .unwrap();
        assert!(matches!(
            r,
            ControlMsg::StatsReport {
                jitter_ms: 300.,
                recv_kbps: 0,
                ..
            }
        ));
    }

    #[test]
    fn isolated_lan_bursts_do_not_ratchet_down_a_healthy_session() {
        use removent_core::{AdaptationController, QualityPreset, Sample};
        let f = VideoFeedback::default();
        let mut controller = AdaptationController::new(24_000, 60, QualityPreset::Auto);
        let initial = controller.state();
        let t = Instant::now();
        for i in 0..7200u64 {
            let source_us = i * 16_667;
            // Two frames arrive together after a 28ms scheduling delay every
            // half second; transport catches up instead of accumulating delay.
            let arrival_us = match i % 30 {
                26 => source_us + 28_000,
                27 => source_us + 12_000,
                _ => source_us,
            };
            f.received_at(
                source_us as i64,
                50_000,
                t + Duration::from_micros(arrival_us),
            );
            if i % 30 == 29 {
                let Some(ControlMsg::StatsReport {
                    jitter_ms,
                    recv_kbps,
                    ..
                }) = f.report(
                    Duration::from_millis(500),
                    1.,
                    0.,
                    t + Duration::from_micros(source_us),
                )
                else {
                    panic!("missing active feedback")
                };
                controller.on_sample(
                    &Sample {
                        rtt_ms: 1.,
                        loss_pct: 0.,
                        recv_kbps,
                        jitter_ms,
                        decode_ms: 4.,
                    },
                    500,
                );
                assert_eq!(controller.state(), initial);
            }
        }
    }

    #[test]
    fn decoder_queue_is_bounded_and_slow_decode_is_reported() {
        let f = VideoFeedback::default();
        for pts in 0..100 {
            f.decoding(pts);
        }
        assert_eq!(f.window.lock().unwrap().pending.len(), 32);
        let r = f
            .report(
                Duration::from_millis(500),
                1.,
                0.,
                Instant::now() + Duration::from_millis(100),
            )
            .unwrap();
        assert!(
            matches!(r, ControlMsg::StatsReport { decode_ms, render_fps: 0., .. } if decode_ms >= 100.)
        );
        f.decoded(99);
        assert!(f.window.lock().unwrap().pending.is_empty());
        f.decoding(100);
        f.decode_failed(100);
        assert!(f.window.lock().unwrap().pending.is_empty());
    }

    #[test]
    fn completed_decode_is_reported_even_after_its_bytes_were_reported() {
        let f = VideoFeedback::default();
        let now = Instant::now();
        f.window
            .lock()
            .unwrap()
            .pending
            .push_back((1, now - Duration::from_millis(100)));
        f.decoded(1);
        let report = f
            .report(Duration::from_millis(500), 1., 0., Instant::now())
            .unwrap();
        assert!(
            matches!(report, ControlMsg::StatsReport { decode_ms, recv_kbps: 0, .. } if decode_ms >= 100.)
        );
    }

    #[test]
    fn rtt_bufferbloat_triggers_network_hint_and_clears_on_recovery() {
        let f = VideoFeedback::default();
        let net = ClientNetworkState {
            profile: removent_proto::NetworkProfile::Cellular,
            max_bitrate_kbps: 0,
            supports_network_hint: true,
            ..Default::default()
        };
        let t = Instant::now();
        // Establish a steady 35ms baseline RTT: no hint emitted.
        for i in 0..4u64 {
            let now = t + Duration::from_millis(i * 500);
            f.received_at((i as i64) * 500_000, 10_000, now);
            let (_, hint) = f.report_with_network(Duration::from_millis(500), 35., 0., now, net);
            assert!(hint.is_none());
        }
        // Cellular bufferbloat spikes RTT to 160ms (+125ms bloat) for two windows.
        let mut saw_congested = false;
        for i in 4..7u64 {
            let now = t + Duration::from_millis(i * 500);
            f.received_at((i as i64) * 500_000, 10_000, now);
            let (stats, hint) =
                f.report_with_network(Duration::from_millis(500), 160., 0., now, net);
            assert!(
                matches!(stats, Some(ControlMsg::StatsReport { jitter_ms, .. }) if jitter_ms > 50.)
            );
            if let Some(ControlMsg::NetworkHint {
                profile: removent_proto::NetworkProfile::Cellular,
                congested: true,
                ..
            }) = hint
            {
                saw_congested = true;
            }
        }
        assert!(
            saw_congested,
            "sustained RTT bloat must trigger client NetworkHint"
        );

        // Clean RTT returns for 3s -> congestion hint clears so host recovers clarity.
        let mut saw_clear = false;
        for i in 7..16u64 {
            let now = t + Duration::from_millis(i * 500);
            f.received_at((i as i64) * 500_000, 10_000, now);
            let (_, hint) = f.report_with_network(Duration::from_millis(500), 40., 0., now, net);
            if let Some(ControlMsg::NetworkHint {
                congested: false, ..
            }) = hint
            {
                saw_clear = true;
            }
        }
        assert!(
            saw_clear,
            "clean network recovery must clear client congestion hint"
        );
    }
}
