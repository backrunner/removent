use super::AdaptationController;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum PathClass {
    /// Low-RTT local network where high-refresh motion can take precedence.
    #[default]
    Lan,
    /// Wide-area, relayed, cellular, or constrained path where resolution and
    /// text clarity balance dynamically with interaction smoothness.
    Wan,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct QualityState {
    pub bitrate_kbps: u32,
    pub fps: u8,
    pub scale: f32,
}

#[derive(Debug, Clone, Copy)]
pub struct Sample {
    pub rtt_ms: f32,
    pub loss_pct: f32,
    pub recv_kbps: u32,
    pub jitter_ms: f32,
    /// Submission to decoded-output latency, including decoder queueing.
    pub decode_ms: f32,
}

impl Sample {
    pub fn is_valid(&self) -> bool {
        [self.rtt_ms, self.loss_pct, self.jitter_ms, self.decode_ms]
            .iter()
            .all(|v| v.is_finite() && *v >= 0.)
            && self.loss_pct <= 100.
    }
}

/// Sender-side transport, queueing, and user-interaction context paired with a [`Sample`].
#[derive(Debug, Default, Clone, Copy)]
pub struct DeliveryContext {
    pub write_backpressure: bool,
    /// Consecutive windows with elevated RTT during active sends.
    pub queue_congested: bool,
    /// Downstream packet counters and a base RTT were available this window.
    pub measured_downstream: bool,
    /// Fresh ACK throughput collapsed during simultaneous queue growth and loss.
    pub ack_deficit: bool,
    /// A reference gap remained after receiver recovery.
    pub residual_gaps: bool,
    pub encoder_pressure: bool,
    /// Drained/delivered media throughput observed by the sender (kbps, 0 when unavailable).
    pub transport_kbps: u32,
    /// BBR congestion-window implied link capacity (kbps, 0 when unavailable).
    pub cwnd_kbps: u32,
    /// Recent post-congestion packet dispersion estimate, zero outside recovery.
    pub recovery_kbps: u32,
    /// Sender-observed QUIC queueing delay above base `min_rtt` (ms).
    pub queue_delay_ms: f32,
    /// True while the user is performing continuous interaction (drag, scroll, pointer/touch/gesture).
    pub active_interaction: bool,
}

pub(super) const MIN_CHANGE_INTERVAL_MS: u64 = 2000;
pub(super) const GUIDED_DOWNGRADE_INTERVAL_MS: u64 = 1000;
pub(super) const FAST_RECOVERY_UPGRADE_MS: u64 = 1250;
pub(super) const ACTIVE_PROBE_UPGRADE_MS: u64 = 2250;
pub(super) const GENTLE_CRUISE_UPGRADE_MS: u64 = 3500;
pub(super) const HEALTHY_UPGRADE_MS: u64 = 5000;
pub(super) const PRESSURE_DOWNGRADE_MS: u64 = 1000;
pub(super) const WRITE_BACKPRESSURE_MS: u64 = 500;
pub(super) const FAST_DOWNGRADE_INTERVAL_MS: u64 = 750;
pub(super) const INTERACTION_HOLD_MS: u64 = 2000;
pub const MIN_REFRESH_FPS: u8 = 2;
/// Minimum FPS kept at the current discrete resolution tier before stepping
/// down resolution on static/light-activity dynamic desktop streams.
pub(super) const CLARITY_TIER_MIN_FPS: u8 = 15;
/// Hysteresis FPS threshold required at the next higher discrete resolution
/// tier before stepping resolution back up (prevents rapid encoder rebuilds).
pub(super) const CLARITY_TIER_UPGRADE_FPS: u8 = 18;
/// During continuous user interaction (dragging, scrolling, gestures), ensure
/// the chosen resolution tier can sustain responsive motion frame rates.
pub(super) const INTERACTION_SMOOTH_MIN_FPS: u8 = 30;
pub(super) const INTERACTION_SMOOTH_UPGRADE_FPS: u8 = 36;
/// Base-RTT threshold (ms) above which a Normal path is treated as WAN.
pub(super) const WAN_ENTER_MIN_RTT_MS: f32 = 15.0;
pub(super) const WAN_EXIT_MIN_RTT_MS: f32 = 8.0;
pub(super) const DISCRETE_SCALES: [f32; 5] = [1.0, 0.75, 0.5, 0.375, 0.25];

/// 0.08 bits/pixel/frame, rounded up. An engineering guardrail for screen
/// content, complemented by a codec quantizer ceiling where supported.
pub fn readable_frame_bits(width: u32, height: u32) -> u64 {
    (u64::from(width.max(1)) * u64::from(height.max(1))).div_ceil(100) * 8
}

pub(super) fn scaled_dims_u32(width: u32, height: u32, scale: f32) -> (u32, u32) {
    (
        ((width as f32 * scale).round() as u32 & !1).max(2),
        ((height as f32 * scale).round() as u32 & !1).max(2),
    )
}

pub(super) fn scaled_frame_bits(width: u32, height: u32, scale: f32) -> u64 {
    let (w, h) = scaled_dims_u32(width, height, scale);
    readable_frame_bits(w, h)
}

/// Inter-frame predicted delta P-frame bit density during active motion (with
/// motion QP relaxation and post-settle low-QP refinement). HiDPI/UHD surfaces
/// share stronger spatial correlation across 2x backing pixels.
pub(super) fn scaled_motion_frame_bits(width: u32, height: u32, scale: f32) -> u64 {
    let (w, h) = scaled_dims_u32(width, height, scale);
    let readable = readable_frame_bits(w, h);
    let pixels = u64::from(w) * u64::from(h);
    let factor = if pixels >= 2_500_000 { 38 } else { 42 };
    (readable * factor).div_ceil(100).max(1)
}

pub(super) fn wan_initial_probe_kbps(quality: removent_proto::VideoQuality) -> u32 {
    match quality {
        removent_proto::VideoQuality::Low => 4_000,
        removent_proto::VideoQuality::Standard => 8_000,
        removent_proto::VideoQuality::High => 12_000,
        removent_proto::VideoQuality::Ultra => 16_000,
    }
}

pub(super) fn cellular_initial_probe_kbps(quality: Option<removent_proto::VideoQuality>) -> u32 {
    match quality {
        Some(removent_proto::VideoQuality::Low) => 3_000,
        Some(removent_proto::VideoQuality::Standard) | None => 6_000,
        Some(removent_proto::VideoQuality::High) => 10_000,
        Some(removent_proto::VideoQuality::Ultra) => 14_000,
    }
}

impl AdaptationController {
    pub(super) fn is_interaction_active(&self) -> bool {
        self.interaction_active_until_ms
            .is_some_and(|until| self.now_ms <= until)
    }

    pub(super) fn refresh_dynamic(&mut self) {
        let Some((quality, width, height)) = self.dynamic else {
            return;
        };
        let minimum = quality.minimum_scale(width, height);
        let budget = f64::from(self.state.bitrate_kbps) * 1000.;
        let unconstrained = self.state.bitrate_kbps >= self.negotiated_max_bitrate_kbps;
        let interaction = self.is_interaction_active();
        // Interaction-aware dynamic balance:
        // - Static / light interaction: hold the highest discrete resolution
        //   tier that sustains >= 15 readable fps (18 fps upgrade hysteresis).
        // - Continuous user interaction (dragging, scrolling, gestures): ensure
        //   the resolution tier also sustains >= 30 motion fps (36 fps upgrade
        //   hysteresis) so interaction feels silky smooth, then restore native
        //   resolution once motion settles.
        let keep_readable = f64::from(CLARITY_TIER_MIN_FPS.min(self.base_fps));
        let upgrade_readable = f64::from(CLARITY_TIER_UPGRADE_FPS.min(self.base_fps));
        let keep_motion = f64::from(INTERACTION_SMOOTH_MIN_FPS.min(self.base_fps));
        let upgrade_motion = f64::from(INTERACTION_SMOOTH_UPGRADE_FPS.min(self.base_fps));
        let current_scale = self.state.scale;
        let mut chosen_scale = minimum;
        for &rung in &DISCRETE_SCALES[self.processing_tier..] {
            let candidate = rung.max(minimum);
            let upgrading = candidate > current_scale + 0.01;
            let readable_bits = scaled_frame_bits(width, height, candidate) as f64;
            let affordable_readable = budget / readable_bits;
            let tier_ok = if unconstrained {
                true
            } else if interaction {
                let motion_bits = scaled_motion_frame_bits(width, height, candidate) as f64;
                let affordable_motion = budget / motion_bits;
                let req_motion = if upgrading {
                    upgrade_motion
                } else {
                    keep_motion
                };
                let min_readable = if upgrading {
                    keep_readable
                } else {
                    (keep_readable * 0.72).max(8.0)
                };
                affordable_motion >= req_motion && affordable_readable >= min_readable
            } else {
                let req_readable = if upgrading {
                    upgrade_readable
                } else {
                    keep_readable
                };
                affordable_readable >= req_readable
            };
            if tier_ok {
                chosen_scale = candidate;
                break;
            }
            if (candidate - minimum).abs() < f32::EPSILON {
                chosen_scale = minimum;
                break;
            }
        }
        self.state.scale = chosen_scale;
        if unconstrained {
            self.state.fps = self.processing_fps.max(self.min_fps);
            return;
        }
        let readable_bits = scaled_frame_bits(width, height, chosen_scale) as f64;
        let motion_bits = scaled_motion_frame_bits(width, height, chosen_scale) as f64;
        let readable_fps = budget / readable_bits;
        let motion_fps = budget / motion_bits;
        let target_fps = if readable_fps < 8.0 && !interaction {
            // Ultra-low survival bandwidth: preserve per-frame legibility down to MIN_REFRESH_FPS.
            readable_fps
        } else if readable_fps < 12.0 && !interaction {
            // Smooth blend from survival legibility pacing into full VRR motion headroom.
            let t = (readable_fps - 8.0) / 4.0;
            readable_fps + (motion_fps - readable_fps) * t
        } else {
            // Allow full inter-frame motion FPS; VrrScheduler still conserves
            // cadence on tiny/localized updates and sharpens on settle.
            motion_fps
        };
        self.state.fps = (target_fps.round() as u8).clamp(self.min_fps, self.processing_fps);
    }

    pub(super) fn reduce_processing_load(&mut self) {
        let floor = CLARITY_TIER_MIN_FPS.min(self.base_fps);
        let fps = self.state.fps;
        if fps > floor {
            self.processing_fps = ((u16::from(fps) * 7 / 10) as u8).max(floor);
        } else if let Some((quality, w, h)) = self.dynamic {
            // If 15 fps is still too expensive, take one real resolution
            // step below the current tier, including on a bandwidth cap.
            let min = quality.minimum_scale(w, h);
            if let Some(i) = DISCRETE_SCALES
                .iter()
                .position(|s| s.max(min) < self.state.scale)
            {
                self.processing_tier = i;
                self.processing_fps = fps;
            }
        }
    }

    pub fn path_class(&self) -> PathClass {
        self.path_class
    }

    /// Observe base path RTT (e.g. QUIC `min_rtt`) to classify LAN vs WAN
    /// automatically. On first WAN detection, cap only the initial probing
    /// rate so 4K/1080p120 sessions do not flood a narrow WAN link on startup;
    /// `max_bitrate_kbps` remains uncapped for fast fiber/5G WAN recovery.
    pub fn observe_path_rtt_ms(&mut self, min_rtt_ms: f32) -> Option<QualityState> {
        if !min_rtt_ms.is_finite() || min_rtt_ms <= 0. {
            return None;
        }
        let next = match self.path_class {
            PathClass::Lan if min_rtt_ms >= WAN_ENTER_MIN_RTT_MS => PathClass::Wan,
            PathClass::Wan
                if min_rtt_ms < WAN_EXIT_MIN_RTT_MS
                    && self.network_profile == removent_proto::NetworkProfile::Normal =>
            {
                PathClass::Lan
            }
            other => other,
        };
        let changed_class = next != self.path_class;
        self.path_class = next;
        let before = self.state;
        if self.path_class == PathClass::Wan && !self.wan_probe_applied {
            self.wan_probe_applied = true;
            if let Some((quality, _, _)) = self.dynamic {
                let probe = wan_initial_probe_kbps(quality)
                    .clamp(self.bitrate_floor_kbps(), self.max_bitrate_kbps);
                if self.state.bitrate_kbps > probe && self.now_ms < 3_000 {
                    self.state.bitrate_kbps = probe;
                    self.refresh_dynamic();
                }
            }
        } else if changed_class && self.dynamic.is_some() {
            self.refresh_dynamic();
        }
        (self.state != before).then_some(self.state)
    }

    pub fn state(&self) -> QualityState {
        self.state
    }

    pub(super) fn effective_max_bitrate_kbps(&self) -> u32 {
        // Only explicit Constrained (Low Data Mode) imposes a strict data-saver
        // ceiling; Cellular uses a safe handoff probe rate and then scales up
        // freely on healthy 5G / hotspot links unless the client requested a cap.
        let profile_cap = match self.network_profile {
            removent_proto::NetworkProfile::Normal | removent_proto::NetworkProfile::Cellular => {
                u32::MAX
            }
            removent_proto::NetworkProfile::Constrained => 2_000,
        };
        let requested_cap = if self.client_max_bitrate_kbps > 0 {
            profile_cap.min(self.client_max_bitrate_kbps)
        } else {
            profile_cap
        };
        let floor = self.bitrate_floor_for_ceiling(self.negotiated_max_bitrate_kbps);
        self.negotiated_max_bitrate_kbps
            .min(requested_cap)
            .max(floor)
    }

    /// Apply a client-reported network profile or congestion hint.
    /// Switching onto Cellular applies a safe initial probe rate without
    /// capping subsequent 5G recovery; Constrained (Low Data Mode) enforces a
    /// strict ceiling; congestion hints trigger a bounded step-down.
    pub fn set_network_hint(
        &mut self,
        profile: removent_proto::NetworkProfile,
        max_bitrate_kbps: u32,
        congested: bool,
    ) -> Option<QualityState> {
        let entering_cellular = profile == removent_proto::NetworkProfile::Cellular
            && self.network_profile != removent_proto::NetworkProfile::Cellular;
        self.network_profile = profile;
        if profile != removent_proto::NetworkProfile::Normal {
            self.path_class = PathClass::Wan;
        }
        self.client_max_bitrate_kbps = max_bitrate_kbps;
        self.client_congested = congested;
        self.max_bitrate_kbps = self.effective_max_bitrate_kbps();
        let before = self.state;
        if self.state.bitrate_kbps > self.max_bitrate_kbps {
            self.state.bitrate_kbps = self.max_bitrate_kbps;
            self.apply_bitrate_state();
            self.healthy_since_ms = None;
            self.change_cooldown_from_ms = self.now_ms;
            return (self.state != before).then_some(self.state);
        }
        if entering_cellular && max_bitrate_kbps == 0 {
            let probe = cellular_initial_probe_kbps(self.dynamic.map(|(q, _, _)| q))
                .clamp(self.bitrate_floor_kbps(), self.max_bitrate_kbps);
            if self.state.bitrate_kbps > probe {
                self.high_water_kbps = 0;
                self.state.bitrate_kbps = probe;
                self.apply_bitrate_state();
                self.healthy_since_ms = None;
                self.change_cooldown_from_ms = self.now_ms;
                if !congested {
                    return (self.state != before).then_some(self.state);
                }
            }
        }
        if congested {
            self.healthy_since_ms = None;
            if self.now_ms.saturating_sub(self.change_cooldown_from_ms)
                >= FAST_DOWNGRADE_INTERVAL_MS
            {
                let floor = self.bitrate_floor_kbps();
                self.state.bitrate_kbps =
                    ((u64::from(self.state.bitrate_kbps) * 7) / 10).max(u64::from(floor)) as u32;
                self.apply_bitrate_state();
                self.change_cooldown_from_ms = self.now_ms;
            }
        }
        (self.state != before).then_some(self.state)
    }

    fn apply_bitrate_state(&mut self) {
        if self.dynamic.is_some() {
            self.refresh_dynamic();
        } else {
            self.state.fps = self
                .state
                .fps
                .min(
                    (u64::from(self.state.bitrate_kbps) * 1000 / self.frame_bits).clamp(1, 255)
                        as u8,
                )
                .max(self.min_fps);
        }
    }

    /// Capture geometry can change when a monitor mode changes. Refresh the
    /// readability budget before consuming the next delivery sample.
    pub fn set_dimensions(&mut self, width: u32, height: u32) {
        let bits = readable_frame_bits(width, height);
        if self.frame_bits == bits
            && self
                .dynamic
                .is_none_or(|(_, w, h)| (w, h) == (width, height))
        {
            return;
        }
        self.frame_bits = bits;
        if let Some((quality, _, _)) = self.dynamic {
            self.dynamic = Some((quality, width, height));
            self.processing_tier = 0;
            self.processing_fps = self.base_fps;
            self.max_bitrate_kbps = self.effective_max_bitrate_kbps();
            self.preferred_frame_bits = (u64::from(self.negotiated_max_bitrate_kbps) * 1000
                / u64::from(self.base_fps))
            .max(bits);
            self.state.bitrate_kbps = self
                .state
                .bitrate_kbps
                .clamp(self.bitrate_floor_kbps(), self.max_bitrate_kbps);
            self.refresh_dynamic();
            self.pause_recovery();
            return;
        }
        self.max_bitrate_kbps = self.effective_max_bitrate_kbps();
        self.base_fps = self
            .negotiated_fps
            .min((u64::from(self.negotiated_max_bitrate_kbps) * 1000 / bits).clamp(1, 255) as u8);
        self.min_fps = MIN_REFRESH_FPS.min(self.base_fps);
        self.preferred_frame_bits = (u64::from(self.negotiated_max_bitrate_kbps) * 1000
            / u64::from(self.base_fps))
        .max(bits);
        self.state.bitrate_kbps = self
            .state
            .bitrate_kbps
            .clamp(self.bitrate_floor_kbps(), self.max_bitrate_kbps);
        self.state.fps = self
            .state
            .fps
            .min(self.base_fps)
            .min((u64::from(self.state.bitrate_kbps) * 1000 / bits).clamp(1, 255) as u8)
            .max(self.min_fps);
        self.pause_recovery();
    }

    pub(super) fn bitrate_floor_for_ceiling(&self, ceiling_kbps: u32) -> u32 {
        let frame_bits = self.dynamic.map_or(self.frame_bits, |(quality, w, h)| {
            let s = quality.minimum_scale(w, h);
            readable_frame_bits((w as f32 * s) as u32, (h as f32 * s) as u32)
        });
        (frame_bits * u64::from(self.min_fps))
            .div_ceil(1000)
            .max(64)
            .min(u64::from(ceiling_kbps)) as u32
    }

    pub fn bitrate_floor_kbps(&self) -> u32 {
        self.bitrate_floor_for_ceiling(self.max_bitrate_kbps)
    }
}
