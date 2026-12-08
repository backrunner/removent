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
fn high_refresh_decoder_pressure_reduces_pixels_before_motion() {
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
    assert_eq!(c.state().fps, 120);
    assert!(c.state().scale < 1.);
    feed(&mut c, good(), 15);
    assert_eq!(c.state().scale, 1.);
}

#[test]
fn dynamic_profiles_preserve_motion_then_recover_within_their_pixel_bounds() {
    for quality in removent_proto::VideoQuality::ALL {
        let (w, h) = quality.max_dimensions();
        let bitrate = quality.bitrate_kbps(w, h, 120);
        let mut c = AdaptationController::with_video_quality(bitrate, 120, quality, w, h);
        let initial = c.state();
        assert_eq!(initial.fps, 120);
        feed(&mut c, bad(), 2);
        assert_eq!(c.state().fps, 120, "first shed pixels, not motion");
        assert!(c.state().scale < 1.);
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
fn network_hint_caps_cellular_and_constrained_and_recovers_on_normal() {
    let quality = removent_proto::VideoQuality::Standard;
    let max_kbps = quality.bitrate_kbps(1920, 1080, 60);
    let mut c = AdaptationController::with_video_quality(max_kbps, 60, quality, 1920, 1080);
    let initial = c.state();
    assert_eq!(initial.scale, 1.0);

    // Switching to cellular immediately caps bitrate & lowers pixel scale.
    let cellular = c
        .set_network_hint(removent_proto::NetworkProfile::Cellular, 0, false)
        .expect("cellular profile must cap bitrate immediately");
    assert!(cellular.bitrate_kbps <= 5_000);
    assert!(cellular.scale < 1.0);

    // Client-reported congestion steps down further once cooldown elapses.
    feed(&mut c, good(), 1);
    let congested = c
        .set_network_hint(removent_proto::NetworkProfile::Cellular, 0, true)
        .expect("congestion hint must step down clarity");
    assert!(congested.bitrate_kbps < cellular.bitrate_kbps);
    assert!(congested.scale <= cellular.scale);

    // While client reports congestion, healthy samples must not upgrade prematurely.
    feed(&mut c, good(), 10);
    assert!(c.state().bitrate_kbps <= congested.bitrate_kbps);

    // Constrained / Low Data Mode caps even tighter.
    let constrained = c
        .set_network_hint(removent_proto::NetworkProfile::Constrained, 0, false)
        .unwrap_or_else(|| c.state());
    assert!(constrained.bitrate_kbps <= 2_000);

    // Returning to Normal Wi-Fi unlocks smooth recovery back to full 1080p clarity.
    c.set_network_hint(removent_proto::NetworkProfile::Normal, 0, false);
    feed(&mut c, good(), 120);
    assert_eq!(c.state(), initial);
}
