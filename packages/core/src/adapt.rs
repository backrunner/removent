//! Dynamic desktop sessions balance text clarity and responsive motion across
//! diverse network paths. Compute limits are independent from transport capacity.
//! Legacy peers preserve negotiated dimensions.
//! The per-frame budget is a conservative rate-control floor, not a proof that
//! arbitrary content/font sizes remain legible (see the codec quantizer ceiling).

mod tier;

use tier::*;
pub use tier::{
    DeliveryContext, MIN_REFRESH_FPS, PathClass, QualityState, Sample, readable_frame_bits,
};

use crate::QualityPreset;

pub struct AdaptationController {
    pub(super) state: QualityState,
    pub(super) negotiated_max_bitrate_kbps: u32,
    pub(super) max_bitrate_kbps: u32,
    pub(super) high_water_kbps: u32,
    pub(super) network_profile: removent_proto::NetworkProfile,
    pub(super) path_class: PathClass,
    pub(super) wan_probe_applied: bool,
    pub(super) client_max_bitrate_kbps: u32,
    pub(super) client_congested: bool,
    pub(super) negotiated_fps: u8,
    pub(super) base_fps: u8,
    pub(super) processing_fps: u8,
    pub(super) processing_tier: usize,
    pub(super) min_fps: u8,
    pub(super) frame_bits: u64,
    pub(super) preferred_frame_bits: u64,
    pub(super) healthy_since_ms: Option<u64>,
    pub(super) pressure_since_ms: Option<u64>,
    pub(super) write_backpressure_since_ms: Option<u64>,
    pub(super) interaction_active_until_ms: Option<u64>,
    pub(super) fast_cut_used: bool,
    pub(super) change_cooldown_from_ms: u64,
    pub(super) now_ms: u64,
    pub(super) dynamic: Option<(removent_proto::VideoQuality, u32, u32)>,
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
            high_water_kbps: 0,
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
            interaction_active_until_ms: None,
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

    /// No fresh delivery evidence: idle time must not count toward recovery.
    pub fn pause_recovery(&mut self) {
        self.healthy_since_ms = None;
        self.pressure_since_ms = None;
        self.write_backpressure_since_ms = None;
    }

    pub fn on_sample(&mut self, sample: &Sample, window_ms: u64) -> Option<QualityState> {
        self.on_delivery_context(sample, window_ms, DeliveryContext::default())
    }

    /// Respond sooner to sustained media writes that cannot keep up with the
    /// connection. Loss, jitter and decoder pressure keep the normal timing.
    pub fn on_sample_with_write_backpressure(
        &mut self,
        sample: &Sample,
        window_ms: u64,
        write_backpressure: bool,
    ) -> Option<QualityState> {
        self.on_delivery_context(
            sample,
            window_ms,
            DeliveryContext {
                write_backpressure,
                ..Default::default()
            },
        )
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
        self.on_delivery_context(
            sample,
            window_ms,
            DeliveryContext {
                write_backpressure,
                transport_kbps,
                ..Default::default()
            },
        )
    }

    pub fn on_delivery(
        &mut self,
        sample: &Sample,
        window_ms: u64,
        write_backpressure: bool,
        transport_kbps: u32,
        encoder_pressure: bool,
    ) -> Option<QualityState> {
        self.on_delivery_context(
            sample,
            window_ms,
            DeliveryContext {
                write_backpressure,
                encoder_pressure,
                transport_kbps,
                ..Default::default()
            },
        )
    }

    pub fn on_delivery_context(
        &mut self,
        sample: &Sample,
        window_ms: u64,
        ctx: DeliveryContext,
    ) -> Option<QualityState> {
        self.now_ms = self.now_ms.saturating_add(window_ms);
        let was_interacting = self.is_interaction_active();
        if ctx.active_interaction {
            self.interaction_active_until_ms =
                Some(self.now_ms.saturating_add(INTERACTION_HOLD_MS));
        }
        let now_interacting = self.is_interaction_active();
        if !sample.is_valid() {
            self.pause_recovery();
            return None;
        }
        // A scheduler pause is not several seconds of healthy observations.
        if window_ms > 1000 {
            self.pause_recovery();
        }
        let before = self.state;
        // Re-balance clarity vs smooth motion immediately on interaction edges
        // (with INTERACTION_HOLD_MS hysteresis on release to prevent churn).
        if was_interacting != now_interacting && self.dynamic.is_some() {
            self.refresh_dynamic();
        }

        // Absolute RTT is not congestion: an otherwise healthy distant path
        // should retain quality. A slow decoder is receiver-side pressure too.
        let decode_budget_ms = if self.dynamic.is_some() {
            (1500.0 / f32::from(self.state.fps)).max(8.0)
        } else {
            (1000.0 / f32::from(self.state.fps)).max(40.0)
        };
        let decoder_bound = sample.decode_ms > decode_budget_ms;
        // Random loss already covered by FEC should inhibit growth, but should
        // not repeatedly cut a stream delivering its target without queueing.
        let isolated_loss = ctx.measured_downstream
            && !ctx.residual_gaps
            && sample.loss_pct <= 8.
            && sample.jitter_ms < 10.
            && (0.0..15.).contains(&ctx.queue_delay_ms)
            && sample.recv_kbps > 0
            && u64::from(sample.recv_kbps) * 5 >= u64::from(self.state.bitrate_kbps) * 4;
        let abrupt_drop = ctx.measured_downstream
            && ctx.ack_deficit
            && ctx.queue_delay_ms.is_finite()
            && ctx.queue_delay_ms >= 15.
            && ctx.transport_kbps > 0
            && u64::from(ctx.transport_kbps) * 3 < u64::from(self.state.bitrate_kbps);
        let network_pressure = abrupt_drop
            || ctx.write_backpressure
            || ctx.queue_congested
            || self.client_congested
            || (sample.loss_pct > 2.0 && !isolated_loss)
            || sample.jitter_ms > 20.0;
        let processing_pressure = decoder_bound || ctx.encoder_pressure;
        let bad = network_pressure || processing_pressure;
        let observed_kbps = if sample.recv_kbps > 0 {
            sample.recv_kbps
        } else {
            ctx.transport_kbps
        };

        if !bad && sample.loss_pct < 0.5 && sample.jitter_ms < 10. {
            let since = *self.healthy_since_ms.get_or_insert(self.now_ms);
            if self.now_ms.saturating_sub(since) >= 1000
                && observed_kbps >= self.state.bitrate_kbps / 2
            {
                self.high_water_kbps = self
                    .high_water_kbps
                    .max(observed_kbps.min(self.state.bitrate_kbps));
            }
        } else {
            self.healthy_since_ms = None;
        }
        if bad {
            self.pressure_since_ms.get_or_insert(self.now_ms);
        } else {
            self.pressure_since_ms = None;
        }
        if ctx.write_backpressure {
            self.write_backpressure_since_ms.get_or_insert(self.now_ms);
        } else {
            self.write_backpressure_since_ms = None;
        }

        let queue_delay_ms = if ctx.queue_delay_ms.is_finite() && ctx.queue_delay_ms >= 0.0 {
            ctx.queue_delay_ms
        } else {
            0.0
        };
        let active_tested = !bad
            && observed_kbps >= (self.state.bitrate_kbps / 3).max(256)
            && sample.loss_pct < 0.2
            && sample.jitter_ms < 8.0
            && queue_delay_ms < 22.0;
        let bbr_safe_kbps = (u64::from(ctx.cwnd_kbps) * 85 / 100).min(u64::from(u32::MAX)) as u32;
        // Reserve room for framing and parity after a drop. Old BBR cwnd
        // and high-water observations can both predate the new bottleneck.
        let recovery_budget = if ctx.recovery_kbps > 0 {
            (u64::from(ctx.recovery_kbps) * 82 / 100) as u32
        } else {
            u32::MAX
        };
        let fast_target_kbps = ((u64::from(self.high_water_kbps) * 85 / 100) as u32)
            .max(bbr_safe_kbps)
            .min(recovery_budget)
            .min(self.max_bitrate_kbps);
        let upgrade_wait_ms = if active_tested && self.state.bitrate_kbps < fast_target_kbps {
            FAST_RECOVERY_UPGRADE_MS
        } else if active_tested && queue_delay_ms < 12.0 {
            ACTIVE_PROBE_UPGRADE_MS
        } else if active_tested {
            GENTLE_CRUISE_UPGRADE_MS
        } else {
            HEALTHY_UPGRADE_MS
        };

        if self
            .healthy_since_ms
            .is_some_and(|t| self.now_ms.saturating_sub(t) >= upgrade_wait_ms)
        {
            self.fast_cut_used = false;
        }
        // A burst overflowing the router queue may never block the local
        // socket. Shed load before reliable control packets time out.
        let severe_loss = sample.loss_pct >= 35.
            && u64::from(ctx.transport_kbps) * 3 < u64::from(self.state.bitrate_kbps);
        let overload = abrupt_drop
            || ctx.measured_downstream
                && ctx.transport_kbps > 0
                && (sample.loss_pct >= 12. || ctx.queue_congested)
                && u64::from(ctx.transport_kbps) * 10 < u64::from(self.state.bitrate_kbps) * 9
                && self.pressure_since_ms.is_some_and(|t| {
                    self.now_ms.saturating_sub(t)
                        >= if severe_loss {
                            250
                        } else {
                            WRITE_BACKPRESSURE_MS
                        }
                });
        let severe_deficit = abrupt_drop || (overload && severe_loss);
        let fast_down = overload
            || !self.fast_cut_used
                && self
                    .write_backpressure_since_ms
                    .is_some_and(|t| self.now_ms.saturating_sub(t) >= WRITE_BACKPRESSURE_MS);
        let guided_severe_down = self.dynamic.is_some()
            && network_pressure
            && ctx.write_backpressure
            && ctx.transport_kbps > 0
            && u64::from(self.state.bitrate_kbps) > u64::from(observed_kbps) * 13 / 10;
        let ready_for_fast_up = !bad
            && self
                .healthy_since_ms
                .is_some_and(|t| self.now_ms.saturating_sub(t) >= upgrade_wait_ms);
        let cooldown = if severe_deficit {
            500
        } else if fast_down {
            FAST_DOWNGRADE_INTERVAL_MS
        } else if guided_severe_down {
            GUIDED_DOWNGRADE_INTERVAL_MS
        } else if ready_for_fast_up {
            upgrade_wait_ms.min(MIN_CHANGE_INTERVAL_MS)
        } else {
            MIN_CHANGE_INTERVAL_MS
        };
        if self.now_ms.saturating_sub(self.change_cooldown_from_ms) < cooldown {
            return (self.state != before).then_some(self.state);
        }

        if fast_down
            || (bad
                && self
                    .pressure_since_ms
                    .is_some_and(|t| self.now_ms.saturating_sub(t) >= PRESSURE_DOWNGRADE_MS))
        {
            if network_pressure && self.high_water_kbps > self.state.bitrate_kbps {
                self.high_water_kbps = ((u64::from(self.high_water_kbps) * 85) / 100) as u32;
            }
            let mut bitrate = (u64::from(self.state.bitrate_kbps) * 7 / 10) as u32;
            if overload {
                bitrate = bitrate.min(
                    ((u64::from(ctx.transport_kbps) * 4 / 5) as u32)
                        .max(self.state.bitrate_kbps / if severe_deficit { 8 } else { 4 }),
                );
            }
            let mut fps = self.state.fps;
            if self.dynamic.is_some() {
                if processing_pressure {
                    self.reduce_processing_load();
                }
                if !network_pressure {
                    bitrate = self.state.bitrate_kbps;
                }
                if network_pressure
                    && (ctx.write_backpressure || sample.loss_pct > 2.0 || sample.jitter_ms > 20.0)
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
            } else if !overload && fps > 15 {
                fps = ((u16::from(fps) * 7 / 10) as u8).max(15);
                bitrate = (u64::from(self.state.bitrate_kbps) * u64::from(fps)
                    / u64::from(self.state.fps)) as u32;
            } else if !overload && observed_kbps > 0 {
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
        } else if ready_for_fast_up {
            let cur = u64::from(self.state.bitrate_kbps);
            let next_bitrate = if active_tested && self.state.bitrate_kbps < fast_target_kbps {
                let half_gap = cur + (u64::from(fast_target_kbps) - cur).div_ceil(2);
                half_gap.clamp((cur * 3).div_ceil(2), cur.saturating_mul(2))
            } else if active_tested && queue_delay_ms < 12.0 {
                (cur * 27).div_ceil(20)
            } else if active_tested {
                (cur * 23).div_ceil(20)
            } else {
                (cur * 5).div_ceil(4)
            };
            // Natural, unpaced trains can detect a faster path independently.
            // Repeated percentage probes would compound past a stable bottleneck.
            // A stale or low estimate must never cut bitrate on the upgrade path.
            let probe_limit = u64::from(recovery_budget).max(cur);
            self.state.bitrate_kbps = next_bitrate
                .min(probe_limit)
                .min(u64::from(self.max_bitrate_kbps)) as u32;
            if self.processing_tier > 0 {
                self.processing_tier -= 1;
            } else {
                let next = u16::from(self.processing_fps) * 5;
                self.processing_fps = next.div_ceil(4).min(u16::from(self.base_fps)) as u8;
            }
            let affordable = (u64::from(self.state.bitrate_kbps) * 1000 / self.preferred_frame_bits)
                .clamp(1, u64::from(self.base_fps)) as u8;
            self.state.fps = self.state.fps.max(affordable);
            self.refresh_dynamic();
            // If capped, stay ready for the next pair of fresh measurements.
            if self.state != before {
                self.healthy_since_ms = Some(self.now_ms);
            }
        }
        if self.state != before {
            let changed_bitrate_or_fps_from_adapt = fast_down
                || ready_for_fast_up
                || (bad
                    && self
                        .pressure_since_ms
                        .is_some_and(|t| self.now_ms.saturating_sub(t) >= PRESSURE_DOWNGRADE_MS));
            if changed_bitrate_or_fps_from_adapt {
                self.fast_cut_used |= fast_down;
                self.change_cooldown_from_ms = if fast_down && !guided_severe_down && !overload {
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
            }
            Some(self.state)
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests;
