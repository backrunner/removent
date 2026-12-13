//! Dynamic desktop sessions preserve text via frame pacing before changing
//! resolution. Compute limits are independent from transport capacity.
//! Legacy peers preserve negotiated dimensions.
//! The per-frame budget is a conservative rate-control floor, not a proof that
//! arbitrary content/font sizes remain legible (see the codec quantizer ceiling).

use crate::QualityPreset;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum PathClass {
    /// Low-RTT local network where high-refresh motion can take precedence.
    #[default]
    Lan,
    /// Wide-area, relayed, cellular, or constrained path where resolution and
    /// text clarity take priority over high constant frame rates.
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

const MIN_CHANGE_INTERVAL_MS: u64 = 2000;
const HEALTHY_UPGRADE_MS: u64 = 5000;
const PRESSURE_DOWNGRADE_MS: u64 = 1000;
const WRITE_BACKPRESSURE_MS: u64 = 500;
const FAST_DOWNGRADE_INTERVAL_MS: u64 = 750;
pub const MIN_REFRESH_FPS: u8 = 2;
/// Minimum FPS kept at the current discrete resolution tier before stepping
/// down resolution on dynamic desktop streams.
const CLARITY_TIER_MIN_FPS: u8 = 15;
/// Hysteresis FPS threshold required at the next higher discrete resolution
/// tier before stepping resolution back up (prevents rapid encoder rebuilds).
const CLARITY_TIER_UPGRADE_FPS: u8 = 18;
/// Base-RTT threshold (ms) above which a Normal path is treated as WAN.
const WAN_ENTER_MIN_RTT_MS: f32 = 15.0;
const WAN_EXIT_MIN_RTT_MS: f32 = 8.0;
const DISCRETE_SCALES: [f32; 5] = [1.0, 0.75, 0.5, 0.375, 0.25];

/// 0.08 bits/pixel/frame, rounded up. An engineering guardrail for screen
/// content, complemented by a codec quantizer ceiling where supported.
pub fn readable_frame_bits(width: u32, height: u32) -> u64 {
    (u64::from(width.max(1)) * u64::from(height.max(1))).div_ceil(100) * 8
}

fn scaled_frame_bits(width: u32, height: u32, scale: f32) -> u64 {
    let w = ((width as f32 * scale).round() as u32 & !1).max(2);
    let h = ((height as f32 * scale).round() as u32 & !1).max(2);
    readable_frame_bits(w, h)
}

fn wan_initial_probe_kbps(quality: removent_proto::VideoQuality) -> u32 {
    match quality {
        removent_proto::VideoQuality::Low => 4_000,
        removent_proto::VideoQuality::Standard => 8_000,
        removent_proto::VideoQuality::High => 12_000,
        removent_proto::VideoQuality::Ultra => 16_000,
    }
}

pub struct AdaptationController {
    state: QualityState,
    negotiated_max_bitrate_kbps: u32,
    max_bitrate_kbps: u32,
    network_profile: removent_proto::NetworkProfile,
    path_class: PathClass,
    wan_probe_applied: bool,
    client_max_bitrate_kbps: u32,
    client_congested: bool,
    negotiated_fps: u8,
    base_fps: u8,
    processing_fps: u8,
    processing_tier: usize,
    min_fps: u8,
    frame_bits: u64,
    preferred_frame_bits: u64,
    healthy_since_ms: Option<u64>,
    pressure_since_ms: Option<u64>,
    write_backpressure_since_ms: Option<u64>,
    fast_cut_used: bool,
    change_cooldown_from_ms: u64,
    now_ms: u64,
    dynamic: Option<(removent_proto::VideoQuality, u32, u32)>,
}

impl AdaptationController {
    pub fn new(bitrate_kbps: u32, fps: u8, preset: QualityPreset) -> Self {
        Self::with_dimensions(bitrate_kbps, fps, preset, 1920, 1080)
    }

    pub fn with_dimensions(
        bitrate_kbps: u32,
        fps: u8,
        preset: QualityPreset,
        width: u32,
        height: u32,
    ) -> Self {
        let cap = match preset {
            QualityPreset::Smooth => 4_000,
            QualityPreset::Balanced => 12_000,
            QualityPreset::HighQuality => 24_000,
            QualityPreset::Extreme => 48_000,
            QualityPreset::Auto => u32::MAX,
        };
        let max_bitrate_kbps = bitrate_kbps.clamp(1, cap);
        let frame_bits = readable_frame_bits(width, height);
        // A low manual bitrate may not afford the requested frame rate even
        // before congestion. Never start below the per-frame budget if avoidable.
        let base_fps = fps
            .max(1)
            .min((u64::from(max_bitrate_kbps) * 1000 / frame_bits).clamp(1, 255) as u8);
        Self {
            state: QualityState {
                bitrate_kbps: max_bitrate_kbps,
                fps: base_fps,
                scale: 1.0,
            },
            negotiated_max_bitrate_kbps: max_bitrate_kbps,
            max_bitrate_kbps,
            network_profile: removent_proto::NetworkProfile::Normal,
            path_class: PathClass::Lan,
            wan_probe_applied: false,
            client_max_bitrate_kbps: 0,
            client_congested: false,
            negotiated_fps: fps.max(1),
            base_fps,
            processing_fps: fps.max(1),
            processing_tier: 0,
            min_fps: MIN_REFRESH_FPS.min(base_fps),
            frame_bits,
            preferred_frame_bits: (u64::from(max_bitrate_kbps) * 1000 / u64::from(base_fps))
                .max(frame_bits),
            healthy_since_ms: None,
            pressure_since_ms: None,
            write_backpressure_since_ms: None,
            fast_cut_used: false,
            change_cooldown_from_ms: 0,
            now_ms: 0,
            dynamic: None,
        }
    }

    pub fn with_video_quality(
        bitrate_kbps: u32,
        fps: u8,
        quality: removent_proto::VideoQuality,
        width: u32,
        height: u32,
    ) -> Self {
        let mut controller =
            Self::with_dimensions(bitrate_kbps, fps, QualityPreset::Auto, width, height);
        controller.dynamic = Some((quality, width, height));
        controller.base_fps = fps.max(1);
        controller.preferred_frame_bits =
            (u64::from(bitrate_kbps) * 1000 / u64::from(fps.max(1))).max(controller.frame_bits);
        controller.refresh_dynamic();
        controller
    }

    fn refresh_dynamic(&mut self) {
        let Some((quality, width, height)) = self.dynamic else {
            return;
        };
        let minimum = quality.minimum_scale(width, height);
        let budget = f64::from(self.state.bitrate_kbps) * 1000.;
        // Clarity-first allocation: keep the highest discrete resolution
        // tier that sustains readable screen frames (>= 15 fps, with 18 fps
        // hysteresis before upgrading resolution) and spend remaining budget on
        // smoother VRR frame rates up to base_fps.
        let keep_fps = f64::from(CLARITY_TIER_MIN_FPS.min(self.base_fps));
        let upgrade_fps = f64::from(CLARITY_TIER_UPGRADE_FPS.min(self.base_fps));
        let current_scale = self.state.scale;
        let mut chosen_scale = minimum;
        for &rung in &DISCRETE_SCALES[self.processing_tier..] {
            let candidate = rung.max(minimum);
            let bits = scaled_frame_bits(width, height, candidate) as f64;
            let affordable = budget / bits;
            let required = if candidate > current_scale + 0.01 {
                upgrade_fps
            } else {
                keep_fps
            };
            if affordable >= required || self.state.bitrate_kbps >= self.negotiated_max_bitrate_kbps
            {
                chosen_scale = candidate;
                break;
            }
            if (candidate - minimum).abs() < f32::EPSILON {
                chosen_scale = minimum;
                break;
            }
        }
        self.state.scale = chosen_scale;
        let bits = scaled_frame_bits(width, height, chosen_scale) as f64;
        self.state.fps = ((budget / bits).round() as u8).clamp(self.min_fps, self.processing_fps);
    }

    fn reduce_processing_load(&mut self) {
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
    /// rate so 4K/1080p60 sessions do not flood a narrow WAN link on startup;
    /// `max_bitrate_kbps` remains uncapped for fast fiber WAN recovery.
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

    fn effective_max_bitrate_kbps(&self) -> u32 {
        let profile_cap = match self.network_profile {
            removent_proto::NetworkProfile::Normal => u32::MAX,
            removent_proto::NetworkProfile::Cellular => match self.dynamic.map(|(q, _, _)| q) {
                Some(removent_proto::VideoQuality::Low) => 3_000,
                Some(removent_proto::VideoQuality::Standard) => 5_000,
                Some(removent_proto::VideoQuality::High | removent_proto::VideoQuality::Ultra) => {
                    8_000
                }
                None => 5_000,
            },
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
    /// Tighter ceilings (e.g. switching Wi-Fi → Cellular or Low Data Mode) take
    /// effect immediately; congestion hints trigger a bounded resolution/bitrate
    /// step-down, and returning to `Normal` unlocks smooth recovery back up.
    pub fn set_network_hint(
        &mut self,
        profile: removent_proto::NetworkProfile,
        max_bitrate_kbps: u32,
        congested: bool,
    ) -> Option<QualityState> {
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

    fn bitrate_floor_for_ceiling(&self, ceiling_kbps: u32) -> u32 {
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

    /// No fresh delivery evidence: idle time must not count toward recovery.
    pub fn pause_recovery(&mut self) {
        self.healthy_since_ms = None;
        self.pressure_since_ms = None;
        self.write_backpressure_since_ms = None;
    }

    pub fn on_sample(&mut self, sample: &Sample, window_ms: u64) -> Option<QualityState> {
        self.on_sample_with_write_backpressure(sample, window_ms, false)
    }

    /// Respond sooner to sustained media writes that cannot keep up with the
    /// connection. Loss, jitter and decoder pressure keep the normal timing.
    pub fn on_sample_with_write_backpressure(
        &mut self,
        sample: &Sample,
        window_ms: u64,
        write_backpressure: bool,
    ) -> Option<QualityState> {
        self.on_sample_with_transport(sample, window_ms, write_backpressure, 0)
    }

    /// Full delivery sample incorporating host-observed QUIC transport
    /// throughput (`transport_kbps`, 0 when unavailable) for faster WAN
    /// convergence under bandwidth drops without overshooting below capacity.
    pub fn on_sample_with_transport(
        &mut self,
        sample: &Sample,
        window_ms: u64,
        write_backpressure: bool,
        transport_kbps: u32,
    ) -> Option<QualityState> {
        self.on_delivery(sample, window_ms, write_backpressure, transport_kbps, false)
    }

    pub fn on_delivery(
        &mut self,
        sample: &Sample,
        window_ms: u64,
        write_backpressure: bool,
        transport_kbps: u32,
        encoder_pressure: bool,
    ) -> Option<QualityState> {
        self.now_ms = self.now_ms.saturating_add(window_ms);
        if !sample.is_valid() {
            self.pause_recovery();
            return None;
        }
        // A scheduler pause is not several seconds of healthy observations.
        if window_ms > 1000 {
            self.pause_recovery();
        }
        // Absolute RTT is not congestion: an otherwise healthy distant path
        // should retain quality. A slow decoder is receiver-side pressure too.
        let decode_budget_ms = if self.dynamic.is_some() {
            (1500.0 / f32::from(self.state.fps)).max(8.0)
        } else {
            (1000.0 / f32::from(self.state.fps)).max(40.0)
        };
        let decoder_bound = sample.decode_ms > decode_budget_ms;
        let network_pressure = write_backpressure
            || self.client_congested
            || sample.loss_pct > 2.0
            || sample.jitter_ms > 20.0;
        let processing_pressure = decoder_bound || encoder_pressure;
        let bad = network_pressure || processing_pressure;
        if !bad && sample.loss_pct < 0.5 && sample.jitter_ms < 10. {
            self.healthy_since_ms.get_or_insert(self.now_ms);
        } else {
            self.healthy_since_ms = None;
        }
        if bad {
            self.pressure_since_ms.get_or_insert(self.now_ms);
        } else {
            self.pressure_since_ms = None;
        }
        if write_backpressure {
            self.write_backpressure_since_ms.get_or_insert(self.now_ms);
        } else {
            self.write_backpressure_since_ms = None;
        }
        if self
            .healthy_since_ms
            .is_some_and(|t| self.now_ms.saturating_sub(t) >= HEALTHY_UPGRADE_MS)
        {
            self.fast_cut_used = false;
        }
        // One early cut starts draining the backlog. Later cuts need time to
        // observe its effect and avoid pushing quality far below capacity.
        let fast_down = !self.fast_cut_used
            && self
                .write_backpressure_since_ms
                .is_some_and(|t| self.now_ms.saturating_sub(t) >= WRITE_BACKPRESSURE_MS);
        let cooldown = if fast_down {
            FAST_DOWNGRADE_INTERVAL_MS
        } else {
            MIN_CHANGE_INTERVAL_MS
        };
        if self.now_ms.saturating_sub(self.change_cooldown_from_ms) < cooldown {
            return None;
        }
        let before = self.state;
        if fast_down
            || (bad
                && self
                    .pressure_since_ms
                    .is_some_and(|t| self.now_ms.saturating_sub(t) >= PRESSURE_DOWNGRADE_MS))
        {
            let mut bitrate = (u64::from(self.state.bitrate_kbps) * 7 / 10) as u32;
            let observed_kbps = if sample.recv_kbps > 0 {
                sample.recv_kbps
            } else {
                transport_kbps
            };
            let mut fps = self.state.fps;
            if self.dynamic.is_some() {
                if processing_pressure {
                    self.reduce_processing_load();
                }
                if !network_pressure {
                    // A busy decoder is not evidence of reduced network capacity.
                    bitrate = self.state.bitrate_kbps;
                }
                // Under genuine network congestion (not decoder-only stalls),
                // use measured delivery throughput to converge faster toward
                // true link capacity without cutting more than 50% per step.
                if network_pressure
                    && (write_backpressure || sample.loss_pct > 2.0 || sample.jitter_ms > 20.0)
                    && observed_kbps > 0
                    && observed_kbps < self.state.bitrate_kbps
                {
                    let guided = (u64::from(observed_kbps) * 85 / 100)
                        .max(u64::from(self.state.bitrate_kbps) / 2)
                        as u32;
                    bitrate = bitrate.min(guided);
                }
                self.state.bitrate_kbps = bitrate.max(self.bitrate_floor_kbps());
                self.refresh_dynamic();
            } else if fps > 15 {
                // Keep bits/frame while first shedding motion smoothness.
                fps = ((u16::from(fps) * 7 / 10) as u8).max(15);
                bitrate = (u64::from(self.state.bitrate_kbps) * u64::from(fps)
                    / u64::from(self.state.fps)) as u32;
            } else if observed_kbps > 0 {
                // Goodput is meaningful only WITH pressure. An idle screen's
                // tiny byte rate must never be mistaken for a slow link.
                let observed = (u64::from(observed_kbps) * 85 / 100) as u32;
                bitrate = bitrate.min(observed.max(self.state.bitrate_kbps / 2));
            }
            if self.dynamic.is_none() {
                self.state.bitrate_kbps = bitrate.max(self.bitrate_floor_kbps());
                self.state.fps = fps
                    .min(
                        (u64::from(self.state.bitrate_kbps) * 1000 / self.frame_bits).clamp(1, 255)
                            as u8,
                    )
                    .max(self.min_fps);
            }
        } else if !bad
            && self
                .healthy_since_ms
                .is_some_and(|t| self.now_ms.saturating_sub(t) >= HEALTHY_UPGRADE_MS)
        {
            self.state.bitrate_kbps = ((u64::from(self.state.bitrate_kbps) * 5)
                .div_ceil(4)
                .min(u64::from(self.max_bitrate_kbps)))
                as u32;
            if self.processing_tier > 0 {
                self.processing_tier -= 1;
            } else {
                let next = u16::from(self.processing_fps) * 5;
                self.processing_fps = next.div_ceil(4).min(u16::from(self.base_fps)) as u8;
            }
            // Restore detail budget before increasing motion smoothness.
            let affordable = (u64::from(self.state.bitrate_kbps) * 1000 / self.preferred_frame_bits)
                .clamp(1, u64::from(self.base_fps)) as u8;
            self.state.fps = self.state.fps.max(affordable);
            self.refresh_dynamic();
            self.healthy_since_ms = Some(self.now_ms);
        }
        if self.state != before {
            self.fast_cut_used |= fast_down;
            self.change_cooldown_from_ms = if fast_down {
                // Start clearing the queue sooner without pulling every later
                // cut forward. Wait through the normal first-cut deadline
                // before starting the regular cooldown.
                self.change_cooldown_from_ms
                    .saturating_add(MIN_CHANGE_INTERVAL_MS)
                    .max(
                        self.pressure_since_ms
                            .unwrap_or(self.now_ms)
                            .saturating_add(PRESSURE_DOWNGRADE_MS),
                    )
                    .max(self.now_ms)
            } else {
                self.now_ms
            };
            Some(self.state)
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests;
