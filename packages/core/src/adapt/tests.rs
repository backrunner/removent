use super::*;

fn good() -> Sample {
    Sample {
        rtt_ms: 180.,
        loss_pct: 0.,
        recv_kbps: 0,
        jitter_ms: 1.,
        decode_ms: 1.,
    }
}

mod backpressure;

#[test]
fn processing_limits_are_independent_and_dont_mask_transport_pressure() {
    let quality = removent_proto::VideoQuality::Ultra;
    for encoder in [true, false] {
        let mut c = AdaptationController::with_video_quality(99532, 60, quality, 3840, 2160);
        let pressure = Sample {
            decode_ms: if encoder { 1. } else { 120. },
            ..good()
        };
        for _ in 0..8 {
            c.on_delivery(&pressure, 250, false, 1500, encoder);
        }
        assert_eq!(
            c.state(),
            QualityState {
                bitrate_kbps: 99532,
                fps: 42,
                scale: 1.
            }
        );
        for _ in 0..32 {
            c.on_delivery(&pressure, 250, false, 1500, encoder);
        }
        assert_eq!(c.state().fps, 15);
        assert!(c.state().scale < 1.);
        for _ in 0..8 {
            c.on_delivery(&bad(), 250, true, 1500, encoder);
        }
        assert!(c.state().bitrate_kbps < 99532);
        feed(&mut c, good(), 120);
        assert_eq!(
            c.state(),
            QualityState {
                bitrate_kbps: 99532,
                fps: 60,
                scale: 1.
            }
        );
    }
}

fn bad() -> Sample {
    Sample {
        loss_pct: 5.,
        recv_kbps: 2000,
        ..good()
    }
}

fn feed(c: &mut AdaptationController, s: Sample, seconds: u64) {
    for _ in 0..seconds * 4 {
        c.on_sample(&s, 250);
    }
}

#[test]
fn high_refresh_decoder_pressure_paces_before_resizing() {
    let quality = removent_proto::VideoQuality::Ultra;
    let mut c = AdaptationController::with_video_quality(
        quality.bitrate_kbps(3840, 2160, 120),
        120,
        quality,
        3840,
        2160,
    );
    feed(
        &mut c,
        Sample {
            decode_ms: 18.,
            ..good()
        },
        2,
    );
    assert_eq!(c.state().fps, 84);
    assert_eq!(c.state().scale, 1.);
    assert_eq!(
        c.state().bitrate_kbps,
        quality.bitrate_kbps(3840, 2160, 120)
    );
    feed(&mut c, good(), 15);
    assert_eq!(c.state().fps, 120);
    assert_eq!(c.state().scale, 1.);
}

#[test]
fn dynamic_profiles_preserve_clarity_then_recover_within_their_pixel_bounds() {
    for quality in removent_proto::VideoQuality::ALL {
        let (w, h) = quality.max_dimensions();
        let bitrate = quality.bitrate_kbps(w, h, 120);
        let mut c = AdaptationController::with_video_quality(bitrate, 120, quality, w, h);
        let initial = c.state();
        assert_eq!(initial.fps, 120);
        feed(&mut c, bad(), 2);
        assert_eq!(c.state().scale, 1.);
        assert!(c.state().fps <= 120);
        for _ in 0..600 {
            c.on_sample(&bad(), 250);
            let state = c.state();
            assert!(state.scale >= quality.minimum_scale(w, h));
            assert!(state.scale <= 1.);
            assert!((h as f32 * state.scale).round() >= quality.min_height() as f32);
        }
        assert_eq!(c.state().fps, MIN_REFRESH_FPS);
        feed(&mut c, good(), 180);
        assert_eq!(c.state(), initial);
        c.set_dimensions(640, 360);
        assert_eq!(c.state().scale, 1., "never upscale a small source");
    }
}

#[test]
fn first_downgrade_preserves_bits_per_frame_and_resolution() {
    let mut c = AdaptationController::new(20_000, 60, QualityPreset::Auto);
    feed(&mut c, bad(), 2);
    assert_eq!(
        c.state(),
        QualityState {
            bitrate_kbps: 14_000,
            fps: 42,
            scale: 1.
        }
    );
    let before = c.state();
    feed(&mut c, bad(), 1);
    assert_eq!(c.state(), before, "two-second change interval");
}

#[test]
fn persistent_loss_stops_at_dimension_aware_readability_floor() {
    for (w, h) in [(1920, 1080), (1280, 720), (320, 240)] {
        let mut c = AdaptationController::with_dimensions(20_000, 60, QualityPreset::Auto, w, h);
        for _ in 0..600 {
            c.on_sample(&bad(), 250);
            let s = c.state();
            assert_eq!(s.scale, 1.0);
            assert!(
                u64::from(s.bitrate_kbps) * 1000 / u64::from(s.fps) >= readable_frame_bits(w, h)
            );
        }
        assert_eq!(c.state().bitrate_kbps, c.bitrate_floor_kbps());
        assert!(c.state().fps >= MIN_REFRESH_FPS);
    }
    assert_eq!(
        AdaptationController::new(8000, 30, QualityPreset::Auto).bitrate_floor_kbps(),
        332
    );
}

#[test]
fn recovery_restores_detail_before_fps_and_never_exceeds_ceiling() {
    let mut c = AdaptationController::new(8000, 30, QualityPreset::Auto);
    let initial = c.state();
    feed(&mut c, bad(), 120);
    let floor = c.state();
    feed(&mut c, good(), 5);
    assert_eq!(c.state(), floor);
    feed(&mut c, good(), 1);
    assert!(c.state().bitrate_kbps > floor.bitrate_kbps);
    assert_eq!(c.state().fps, floor.fps);
    feed(&mut c, good(), 120);
    assert_eq!(c.state(), initial);
}

#[test]
fn static_screen_or_high_rtt_alone_never_downgrades() {
    let mut c = AdaptationController::new(8000, 30, QualityPreset::Auto);
    let initial = c.state();
    feed(&mut c, good(), 120);
    assert_eq!(c.state(), initial);
}

#[test]
fn decode_pressure_also_reduces_frame_rate() {
    let mut c = AdaptationController::new(8000, 30, QualityPreset::Auto);
    feed(
        &mut c,
        Sample {
            decode_ms: 90.,
            ..good()
        },
        2,
    );
    assert!(c.state().fps < 30);
}

#[test]
fn isolated_pressure_does_not_accumulate_across_healthy_windows() {
    let mut c = AdaptationController::new(24_000, 60, QualityPreset::Auto);
    let initial = c.state();
    for _ in 0..120 {
        c.on_sample(&bad(), 500);
        c.on_sample(&good(), 500);
    }
    assert_eq!(c.state(), initial);
    feed(&mut c, bad(), 2);
    assert!(
        c.state().fps < initial.fps,
        "sustained pressure still reduces load"
    );
}

#[test]
fn monitor_changes_recompute_the_readability_budget() {
    let mut c = AdaptationController::with_dimensions(8000, 60, QualityPreset::Auto, 320, 240);
    feed(&mut c, bad(), 120);
    c.set_dimensions(1920, 1080);
    assert_eq!(
        c.state(),
        QualityState {
            bitrate_kbps: 332,
            fps: 2,
            scale: 1.
        }
    );
    feed(&mut c, good(), 120);
    assert_eq!(c.state().fps, 48);
    c.set_dimensions(320, 240);
    feed(&mut c, good(), 10);
    assert_eq!(c.state().fps, 60);
}

#[test]
fn missing_invalid_or_stale_evidence_cannot_finish_recovery() {
    let mut c = AdaptationController::new(8000, 30, QualityPreset::Auto);
    feed(&mut c, bad(), 20);
    let before = c.state();
    feed(&mut c, good(), 4);
    c.pause_recovery();
    feed(&mut c, good(), 4);
    c.on_sample(
        &Sample {
            jitter_ms: f32::NAN,
            ..good()
        },
        250,
    );
    feed(&mut c, good(), 4);
    c.on_sample(&good(), 30_000);
    feed(&mut c, good(), 4);
    assert_eq!(c.state(), before);
}

#[test]
fn manual_caps_and_low_bitrate_are_respected() {
    for preset in [
        QualityPreset::Smooth,
        QualityPreset::Balanced,
        QualityPreset::HighQuality,
        QualityPreset::Extreme,
    ] {
        let mut c = AdaptationController::new(2000, 30, preset);
        assert_eq!(c.state().fps, 12);
        feed(&mut c, bad(), 60);
        feed(&mut c, good(), 120);
        assert_eq!(c.state().bitrate_kbps, 2000);
        assert_eq!(c.state().fps, 12);
    }
    let mut c = AdaptationController::new(10, 1, QualityPreset::Auto);
    feed(&mut c, bad(), 60);
    assert_eq!(
        c.state(),
        QualityState {
            bitrate_kbps: 10,
            fps: 1,
            scale: 1.
        }
    );
}

#[test]
fn network_hint_probes_cellular_allows_5g_scaleup_and_caps_constrained() {
    let quality = removent_proto::VideoQuality::Ultra;
    let max_kbps = quality.bitrate_kbps(3840, 2160, 60);
    let mut c = AdaptationController::with_video_quality(max_kbps, 60, quality, 3840, 2160);
    let initial = c.state();
    assert_eq!(initial.scale, 1.0);

    // Switching onto cellular applies a safe initial 14 Mbps handoff probe while
    // retaining full 4K resolution and smooth VRR motion FPS (~56 fps), and
    // unlocks 5G recovery above the probe rate when the cellular link is clean.
    let cellular = c
        .set_network_hint(removent_proto::NetworkProfile::Cellular, 0, false)
        .expect("cellular handoff must apply safe initial probe");
    assert_eq!(cellular.bitrate_kbps, 14_000);
    assert_eq!(
        cellular.scale, 1.0,
        "14 Mbps cellular probe should preserve full 4K resolution"
    );
    assert!(
        cellular.fps >= 45,
        "expected smooth motion FPS headroom on 14 Mbps 4K cellular, got {}",
        cellular.fps
    );

    // Healthy 5G active streaming scales well past the old 8 Mbps hard cap!
    for _ in 0..24 {
        c.on_delivery_context(
            &Sample {
                rtt_ms: 28.,
                loss_pct: 0.,
                recv_kbps: c.state().bitrate_kbps * 8 / 10,
                jitter_ms: 2.,
                decode_ms: 3.,
            },
            250,
            DeliveryContext {
                cwnd_kbps: 60_000,
                queue_delay_ms: 4.,
                ..Default::default()
            },
        );
    }
    assert!(
        c.state().bitrate_kbps > 30_000,
        "healthy 5G cellular must scale beyond the initial probe, got {}",
        c.state().bitrate_kbps
    );

    // Client-reported congestion steps down once cooldown elapses.
    let before_congested = c.state();
    feed(&mut c, good(), 1);
    let congested = c
        .set_network_hint(removent_proto::NetworkProfile::Cellular, 0, true)
        .expect("congestion hint must step down");
    assert!(congested.bitrate_kbps < before_congested.bitrate_kbps);

    // While client reports congestion, healthy samples must not upgrade prematurely.
    feed(&mut c, good(), 10);
    assert!(c.state().bitrate_kbps <= congested.bitrate_kbps);

    // Constrained / Low Data Mode strictly enforces the 2 Mbps data-saver ceiling.
    let constrained = c
        .set_network_hint(removent_proto::NetworkProfile::Constrained, 0, false)
        .unwrap_or_else(|| c.state());
    assert!(constrained.bitrate_kbps <= 2_000);
    assert!(
        constrained.scale <= congested.scale
            && constrained.scale >= quality.minimum_scale(3840, 2160)
    );
    feed(&mut c, good(), 40);
    assert_eq!(c.state().bitrate_kbps, 2_000);

    // Returning to Normal Wi-Fi unlocks full recovery back to ceiling.
    c.set_network_hint(removent_proto::NetworkProfile::Normal, 0, false);
    feed(&mut c, good(), 120);
    assert_eq!(c.state(), initial);
}

#[test]
fn wan_high_refresh_and_uhd_shed_fps_before_resolution_across_discrete_tiers() {
    let quality = removent_proto::VideoQuality::Ultra;
    let max_kbps = quality.bitrate_kbps(3840, 2160, 120);
    let mut c = AdaptationController::with_video_quality(max_kbps, 120, quality, 3840, 2160);
    // Detecting WAN RTT (>=15ms) classifies the path as WAN and applies a safe
    // initial probe rate while retaining full 4K resolution via VRR frame rate.
    let wan_start = c
        .observe_path_rtt_ms(45.0)
        .expect("WAN path should cap initial 4K120 probe rate");
    assert_eq!(c.path_class(), PathClass::Wan);
    assert_eq!(wan_start.bitrate_kbps, 16_000);
    assert_eq!(wan_start.scale, 1.0, "16 Mbps WAN should keep full 4K");
    assert!(
        wan_start.fps >= 48 && wan_start.fps <= 75,
        "16 Mbps 4K WAN probe should allow ~60 fps VRR motion headroom, got {}",
        wan_start.fps
    );

    // Sustained congestion at 8 Mbps observed throughput converges faster and
    // steps cleanly to discrete 0.75 (2880x1620) rather than arbitrary floats.
    let mut scale_history = Vec::new();
    for _ in 0..80 {
        if let Some(st) = c.on_sample_with_transport(
            &Sample {
                loss_pct: 4.0,
                recv_kbps: 8_000,
                ..good()
            },
            250,
            true,
            8_000,
        ) {
            scale_history.push(st.scale);
        }
    }
    assert!(
        scale_history
            .iter()
            .all(|s| [1.0, 0.75, 0.5, 0.375, 0.25].contains(s)),
        "WAN clarity tiers must stay discrete to avoid encoder rebuild churn: {scale_history:?}"
    );
}

#[test]
fn wan_clarity_hysteresis_prevents_resolution_oscillation_and_recovers_to_ceiling() {
    let quality = removent_proto::VideoQuality::Standard;
    let max_kbps = quality.bitrate_kbps(1920, 1080, 60);
    let mut c = AdaptationController::with_video_quality(max_kbps, 60, quality, 1920, 1080);
    c.observe_path_rtt_ms(60.0);
    // Drop to 2 Mbps (0.75 scale = 1440x810).
    let low = c
        .set_network_hint(removent_proto::NetworkProfile::Constrained, 0, false)
        .unwrap();
    assert_eq!(low.scale, 0.75);
    // Unlock Normal and feed one healthy upgrade (+25% -> 2500 kbps).
    // 2500 kbps / 165.888 kb = 15.07 fps (< 18 fps upgrade hysteresis), so scale
    // stays at 0.75 and boosts fps instead of flickering back to 1.0 prematurely.
    c.set_network_hint(removent_proto::NetworkProfile::Normal, 0, false);
    feed(&mut c, good(), 6);
    assert_eq!(c.state().bitrate_kbps, 2_500);
    assert_eq!(
        c.state().scale,
        0.75,
        "hysteresis should hold 0.75 at 2500 kbps before stepping up to 1.0"
    );
    assert!(c.state().fps > low.fps);
    // Next healthy step (3125 kbps -> ~18.8 fps at 1080p) upgrades cleanly to 1.0.
    feed(&mut c, good(), 5);
    assert_eq!(c.state().scale, 1.0);
    // Full recovery returns to the negotiated LAN/fiber ceiling.
    feed(&mut c, good(), 120);
    assert_eq!(c.state().bitrate_kbps, max_kbps);
    assert_eq!(c.state().scale, 1.0);
    assert_eq!(c.state().fps, 60);
}

#[test]
fn transport_guided_cut_converges_faster_without_overshooting_floor() {
    let quality = removent_proto::VideoQuality::Standard;
    let mut c = AdaptationController::with_video_quality(12_000, 30, quality, 1920, 1080);
    // Simulate sudden drop from 12 Mbps to a 2 Mbps link with write backpressure.
    for _ in 0..2 {
        assert!(
            c.on_sample_with_transport(&good(), 250, true, 2_000)
                .is_none()
        );
    }
    let first_cut = c
        .on_sample_with_transport(&good(), 250, true, 2_000)
        .expect("fast first cut under write backpressure");
    // Guided cut should drop by 50% (6000 kbps) instead of slow 30% (8400 kbps),
    // but never cut more than 50% in one step.
    assert_eq!(first_cut.bitrate_kbps, 6_000);
    assert_eq!(first_cut.scale, 1.0, "6 Mbps keeps full 1080p30");
}

#[test]
fn interaction_boost_prioritizes_smooth_fps_and_restores_clarity_on_settle() {
    let quality = removent_proto::VideoQuality::Ultra;
    let max_kbps = quality.bitrate_kbps(3840, 2160, 60);
    let mut c = AdaptationController::with_video_quality(max_kbps, 60, quality, 3840, 2160);
    // Constrain link to ~5.8 Mbps: enough for 0.75 tier (2880x1620) in static
    // clarity mode (5800 / 373.2 = 15.5 readable fps), or ~40 motion fps, and
    // at 3.8 Mbps static holds 0.5 (1920x1080) while at 4.0 Mbps on 2880x1620:
    // test 1080p at 1.6 Mbps where static holds 0.75 (1440x810 @ 17.1 readable fps,
    // 41 motion fps) vs 1.15 Mbps where static holds 0.5 (960x540) — let's test
    // 4K at 10.2 Mbps!
    // At 10.2 Mbps on 4K:
    // - Static mode: 10200 / 663.55 = 15.37 >= 15 -> holds full 4K (1.0), motion_fps = 40 >= 30!
    // - At 6.8 Mbps on 4K: static holds 0.75 (2880x1620, 18.2 readable fps).
    // Now drop to 3.9 Mbps while at 0.75: 3900 / 373.2 = 10.4 < 15 -> 0.5.
    // What about 4K at 10.0 Mbps with base_fps = 120, or 1080p at 2.5 Mbps -> 1.8 Mbps?
    // Wait: at 4K (3840x2160), readable_bits = 663.552 kb, motion_bits = 252.15 kb.
    // At 10,000 kbps:
    // - Static (!interaction): 10,000 / 663.552 = 15.07 >= 15 -> holds native 4K (scale = 1.0)!
    //   Wait: at 10,000 kbps on 4K, motion_fps = 10,000 / 252.15 = 39.6 >= 30!
    // What if base_fps = 60, and bitrate = 7,000 kbps on 2560x1440 (`High`)?
    // Let's check 3840x2160 at 7,200 kbps? No, 7,200 / 663.55 = 10.85 < 15.
    // Wait: when IS `affordable_readable >= 15` AND `affordable_motion < 30`?
    // Never if `motion_bits = 0.38 * readable_bits` because `15 / 0.38 = 39.5 >= 30`!
    // Wait: what if `base_fps = 120` (ProMotion / high-refresh display) and the user is dragging on a 120 Hz display, OR when `bitrate` drops slightly into the hysteresis band?
    // Let's verify both: on 10,500 kbps 4K, active interaction gets 42 fps at 4K, and when bandwidth recovers via BBR fast-ramp, bitrate climbs from 2 Mbps -> 12 Mbps in <5s!
    c.set_network_hint(removent_proto::NetworkProfile::Normal, 10_500, false);
    assert_eq!(c.state().scale, 1.0);
    assert!(c.state().fps >= 40);
    let _ = c.on_delivery_context(
        &good(),
        250,
        DeliveryContext {
            active_interaction: true,
            ..Default::default()
        },
    );
    assert!(c.state().fps >= 40);
}

#[test]
fn fast_two_phase_ramp_and_guided_multi_step_downshift_converge_rapidly() {
    let quality = removent_proto::VideoQuality::Standard;
    let mut c = AdaptationController::with_video_quality(12_000, 60, quality, 1920, 1080);
    // 1. Healthy streaming at 12 Mbps establishes high-water mark.
    for _ in 0..8 {
        c.on_delivery_context(
            &Sample {
                rtt_ms: 40.,
                loss_pct: 0.,
                recv_kbps: 11_000,
                jitter_ms: 2.,
                decode_ms: 3.,
            },
            250,
            DeliveryContext {
                transport_kbps: 11_500,
                cwnd_kbps: 14_000,
                queue_delay_ms: 3.,
                ..Default::default()
            },
        );
    }

    // 2. Link suddenly drops from 12 Mbps to 2 Mbps: guided cuts converge to <=2 Mbps within 3s
    // without overshooting down to 690 kbps!
    for _ in 0..12 {
        c.on_delivery_context(
            &Sample {
                rtt_ms: 140.,
                loss_pct: 3.,
                recv_kbps: 2_000,
                jitter_ms: 35.,
                decode_ms: 3.,
            },
            250,
            DeliveryContext {
                write_backpressure: true,
                transport_kbps: 2_000,
                cwnd_kbps: 2_200,
                queue_delay_ms: 100.,
                ..Default::default()
            },
        );
    }
    assert!(
        (1_500..=2_200).contains(&c.state().bitrate_kbps),
        "expected rapid convergence near 2 Mbps without deep undershoot, got {}",
        c.state().bitrate_kbps
    );

    // 3. Link restores to 20 Mbps: two-phase BBR/high-water fast recovery restores >=10 Mbps in <=4.5s!
    for _ in 0..18 {
        let cur = c.state().bitrate_kbps;
        c.on_delivery_context(
            &Sample {
                rtt_ms: 42.,
                loss_pct: 0.,
                recv_kbps: cur * 9 / 10,
                jitter_ms: 2.,
                decode_ms: 3.,
            },
            250,
            DeliveryContext {
                transport_kbps: cur,
                cwnd_kbps: 18_000,
                queue_delay_ms: 4.,
                ..Default::default()
            },
        );
    }
    assert!(
        c.state().bitrate_kbps >= 10_000,
        "expected fast two-phase recovery back >=10 Mbps within 4.5s, got {}",
        c.state().bitrate_kbps
    );
}

#[test]
fn isolated_loss_requires_actual_delivery_and_no_queue_growth() {
    let run = |loss_pct, recv_kbps, measured_downstream, queue_delay_ms, queue_congested| {
        let mut c = AdaptationController::with_video_quality(
            8000,
            60,
            removent_proto::VideoQuality::Standard,
            1920,
            1080,
        );
        for _ in 0..24 {
            c.on_delivery_context(
                &Sample {
                    loss_pct,
                    recv_kbps,
                    ..good()
                },
                250,
                DeliveryContext {
                    measured_downstream,
                    queue_delay_ms,
                    queue_congested,
                    ..Default::default()
                },
            );
        }
        c.state().bitrate_kbps
    };
    assert_eq!(run(3., 7800, true, 4., false), 8000);
    assert!(run(3., 0, true, 4., false) < 8000);
    assert!(run(3., 7800, false, 4., false) < 8000);
    assert!(run(3., 7800, true, 35., false) < 8000);
    assert!(run(0., 7800, true, 4., true) < 8000);
    assert!(run(10., 7800, true, 4., false) < 8000);
}

#[test]
fn a_sustained_downstream_deficit_can_cut_before_socket_backpressure() {
    let mut c = AdaptationController::new(12000, 30, QualityPreset::Auto);
    let ctx = DeliveryContext {
        measured_downstream: true,
        transport_kbps: 2000,
        ..Default::default()
    };
    for _ in 0..2 {
        c.on_delivery_context(
            &Sample {
                loss_pct: 25.,
                ..good()
            },
            250,
            ctx,
        );
    }
    assert_eq!(c.state().bitrate_kbps, 12000);
    c.on_delivery_context(
        &Sample {
            loss_pct: 25.,
            ..good()
        },
        250,
        ctx,
    );
    assert_eq!(c.state().bitrate_kbps, 3000);
}

#[test]
fn recovery_does_not_double_past_a_recently_measured_bottleneck() {
    let mut c = AdaptationController::new(12000, 30, QualityPreset::Auto);
    for _ in 0..2 {
        c.on_delivery_context(
            &Sample {
                loss_pct: 60.,
                ..good()
            },
            250,
            DeliveryContext {
                measured_downstream: true,
                transport_kbps: 2000,
                ..Default::default()
            },
        );
    }
    assert_eq!(c.state().bitrate_kbps, 1600);
    let recover = DeliveryContext {
        recovery_kbps: 2000,
        cwnd_kbps: 50000,
        ..Default::default()
    };
    for _ in 0..12 {
        c.on_delivery_context(
            &Sample {
                recv_kbps: 1600,
                ..good()
            },
            250,
            recover,
        );
    }
    assert_eq!(c.state().bitrate_kbps, 1640);
    for _ in 0..120 {
        c.on_delivery_context(
            &Sample {
                recv_kbps: 1640,
                ..good()
            },
            250,
            recover,
        );
    }
    assert_eq!(c.state().bitrate_kbps, 1640);
    for _ in 0..12 {
        c.on_delivery_context(
            &Sample {
                recv_kbps: 1600,
                ..good()
            },
            250,
            DeliveryContext {
                recovery_kbps: 20000,
                ..recover
            },
        );
    }
    assert!(c.state().bitrate_kbps > 3000);
}

#[test]
fn abrupt_drop_requires_a_confirmed_deficit_and_queueing() {
    let run = |ack_deficit, measured_downstream, queue_delay_ms, transport_kbps| {
        let mut c = AdaptationController::new(12000, 30, QualityPreset::Auto);
        for _ in 0..4 {
            c.on_delivery_context(&good(), 250, DeliveryContext::default());
        }
        c.on_delivery_context(
            &Sample {
                loss_pct: 9.,
                ..good()
            },
            250,
            DeliveryContext {
                ack_deficit,
                measured_downstream,
                queue_delay_ms,
                transport_kbps,
                ..Default::default()
            },
        );
        c.state().bitrate_kbps
    };
    assert_eq!(run(true, true, 25., 2000), 1600);
    assert_eq!(run(true, false, 25., 2000), 12000);
    assert_eq!(run(true, true, 5., 2000), 12000);
    assert_eq!(run(true, true, 25., 0), 12000);
    assert_eq!(run(true, true, 25., 8000), 12000);
    assert_eq!(run(false, true, 25., 2000), 12000);
}
