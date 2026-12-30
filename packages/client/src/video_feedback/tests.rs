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
        let (stats, hint) = f.report_with_network(Duration::from_millis(500), 160., 0., now, net);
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

#[test]
fn timing_reports_are_consumed_once_and_cleared_on_pause() {
    let f = VideoFeedback::default();
    let sample = removent_proto::VideoDelivery {
        frame_id: 7,
        complete_frames: 1,
        ..Default::default()
    };
    assert!(f.take_delivery().is_none());
    f.record_delivery(sample);
    f.note_unrecovered_gap();
    assert_eq!(
        f.take_delivery(),
        Some(ControlMsg::VideoDelivery(removent_proto::VideoDelivery {
            gaps: 1,
            ..sample
        }))
    );
    assert!(f.take_delivery().is_none());
    f.record_delivery(sample);
    f.reset_for_pause();
    assert!(f.take_delivery().is_none());
}
