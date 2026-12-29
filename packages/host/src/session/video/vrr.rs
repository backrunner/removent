//! Variable Refresh Rate (VRR) scheduler for clarity-first screen streaming.
//!
//! Decouples instantaneous frame cadence from the network-allowed ceiling:
//! - Active user interaction (pointer motion, scrolling, gestures) and large
//!   screen updates immediately ramp up to full budget FPS with 0ms hold delay.
//! - Localized updates (blinking cursors, status bars, terminal/text streaming)
//!   step down smoothly to 12–24 fps so the encoder allocates far more bits per
//!   frame to crisp text and native resolution.
//! - Waking from a brief quiet window (>120ms) bypasses VRR pacing so single
//!   keystrokes and clicks have zero added pacing latency.
//! - After high-motion WAN bursts where QP was relaxed for smoothness, schedules
//!   a single low-QP refinement P-frame once the screen settles (~200ms).

use crate::delivery::InputActivity;
use removent_media_codec::{
    SCREEN_MAX_FRAME_QP, SCREEN_MOTION_FRAME_QP, SCREEN_REFINEMENT_FRAME_QP,
};
use std::time::{Duration, Instant};

const IDLE_WAKE_THRESHOLD: Duration = Duration::from_millis(120);
const CONTINUOUS_INPUT_WINDOW: Duration = Duration::from_millis(400);
const DISCRETE_INPUT_WINDOW: Duration = Duration::from_millis(300);
const HIGH_FPS_HOLD_DURATION: Duration = Duration::from_millis(250);
pub(super) const SETTLE_REFINEMENT_DELAY: Duration = Duration::from_millis(200);

const LARGE_DIRTY_THRESHOLD: f32 = 0.25;
const MEDIUM_DIRTY_THRESHOLD: f32 = 0.05;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct VrrDecision {
    /// Effective frame rate for encoder rate control and next-frame cooldown.
    pub fps: u8,
    /// Target MaxAllowedFrameQP for this frame.
    pub max_qp: i32,
    /// Skip inter-frame VRR cooldown when waking from idle.
    pub immediate: bool,
}

pub(super) struct VrrScheduler {
    active_fps: u8,
    last_high_demand_at: Option<Instant>,
    last_sent_at: Option<Instant>,
    needs_refinement: bool,
    refinement_ready_at: Option<Instant>,
}

impl VrrScheduler {
    pub(super) fn new(initial_fps: u8) -> Self {
        Self {
            active_fps: initial_fps.max(1),
            last_high_demand_at: None,
            last_sent_at: None,
            needs_refinement: false,
            refinement_ready_at: None,
        }
    }

    pub(super) fn reset_for_config(&mut self, budget_fps: u8) {
        self.active_fps = budget_fps.max(1);
        self.last_high_demand_at = None;
        self.needs_refinement = false;
        self.refinement_ready_at = None;
    }

    /// Evaluates the instantaneous VRR target for an incoming/pending frame.
    pub(super) fn decide(
        &mut self,
        now: Instant,
        budget_fps: u8,
        dirty_ratio: Option<f32>,
        input: InputActivity,
        wan_constrained: bool,
        refining: bool,
    ) -> VrrDecision {
        let budget = budget_fps.max(1);
        if refining {
            // Spend idle time coding crisp high-frequency text residuals as a P-frame.
            return VrrDecision {
                fps: budget.clamp(1, 10),
                max_qp: SCREEN_REFINEMENT_FRAME_QP,
                immediate: true,
            };
        }

        let continuous_input = input
            .continuous_age
            .is_some_and(|age| age <= CONTINUOUS_INPUT_WINDOW);
        let discrete_input = input
            .discrete_age
            .is_some_and(|age| age <= DISCRETE_INPUT_WINDOW);

        let large_dirty = dirty_ratio.is_some_and(|r| r >= LARGE_DIRTY_THRESHOLD);
        let medium_dirty = dirty_ratio
            .is_some_and(|r| (MEDIUM_DIRTY_THRESHOLD..LARGE_DIRTY_THRESHOLD).contains(&r));
        let tiny_dirty = dirty_ratio.is_some_and(|r| r < MEDIUM_DIRTY_THRESHOLD);

        let demand_fps = if continuous_input || large_dirty {
            budget
        } else if discrete_input {
            if !wan_constrained || dirty_ratio.is_some_and(|r| r >= 0.15) {
                budget
            } else {
                budget.min(30)
            }
        } else if medium_dirty {
            if wan_constrained {
                budget.min(24)
            } else {
                // On unconstrained LAN/high-headroom paths, allow passive windows
                // (e.g. embedded video playback or animations) to run at full FPS.
                budget
            }
        } else if tiny_dirty {
            if wan_constrained {
                budget.min(12)
            } else {
                budget.min(60)
            }
        } else {
            // Capture backends without dirty-rect metadata retain full budget FPS
            // so motion and deterministic tests are never unexpectedly throttled.
            budget
        }
        .max(1);

        // Attack fast (0ms ramp-up), release smoothly after a brief hold so
        // gestures and scrolling never stutter on a single low-dirty frame.
        let effective_fps = if demand_fps >= self.active_fps.min(budget) {
            self.active_fps = demand_fps;
            if demand_fps >= budget.min(30) {
                self.last_high_demand_at = Some(now);
            }
            demand_fps
        } else if self
            .last_high_demand_at
            .is_some_and(|at| now.saturating_duration_since(at) < HIGH_FPS_HOLD_DURATION)
        {
            self.active_fps.clamp(1, budget)
        } else {
            self.active_fps = demand_fps;
            demand_fps
        };

        let immediate = self
            .last_sent_at
            .is_none_or(|at| now.saturating_duration_since(at) >= IDLE_WAKE_THRESHOLD);

        // Under WAN/bitrate constraints, relax QP slightly during sustained
        // large motion or active scrolling to preserve resolution and motion,
        // and arm a post-motion settle refinement P-frame.
        let motion_burst = wan_constrained
            && effective_fps >= 20
            && (large_dirty
                || (continuous_input && dirty_ratio.is_none_or(|r| r >= MEDIUM_DIRTY_THRESHOLD)));
        let max_qp = if motion_burst {
            self.needs_refinement = true;
            SCREEN_MOTION_FRAME_QP
        } else if wan_constrained && tiny_dirty {
            // Low-VRR tiny updates have abundant bits/frame; keep text crisp.
            SCREEN_MAX_FRAME_QP - 4
        } else {
            SCREEN_MAX_FRAME_QP
        };

        VrrDecision {
            fps: effective_fps,
            max_qp,
            immediate,
        }
    }

    pub(super) fn on_frame_sent(&mut self, now: Instant, was_refinement: bool) {
        self.last_sent_at = Some(now);
        if was_refinement {
            self.needs_refinement = false;
            self.refinement_ready_at = None;
        } else if self.needs_refinement {
            self.refinement_ready_at = Some(now + SETTLE_REFINEMENT_DELAY);
        } else {
            self.refinement_ready_at = None;
        }
    }

    /// Deadline at which a post-motion refinement P-frame should fire if no
    /// new screen updates arrive in the meantime.
    pub(super) fn refinement_deadline(&self) -> Option<Instant> {
        self.needs_refinement
            .then_some(self.refinement_ready_at)
            .flatten()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tiny_updates_drop_vrr_fps_while_input_and_large_motion_ramp_immediately() {
        let mut vrr = VrrScheduler::new(60);
        let t0 = Instant::now();

        // First tiny update wakes from idle immediately, then lowers VRR cadence to 12 fps on WAN.
        let d0 = vrr.decide(t0, 60, Some(0.01), InputActivity::default(), true, false);
        assert!(d0.immediate);
        assert_eq!(d0.fps, 12);
        assert_eq!(d0.max_qp, SCREEN_MAX_FRAME_QP - 4);
        vrr.on_frame_sent(t0, false);

        // Continuous update 30ms later is paced at 12 fps (not immediate).
        let t1 = t0 + Duration::from_millis(30);
        let d1 = vrr.decide(t1, 60, Some(0.01), InputActivity::default(), true, false);
        assert!(!d1.immediate);
        assert_eq!(d1.fps, 12);

        // User starts scrolling / dragging: VRR immediately jumps back to full 60 fps.
        let t2 = t1 + Duration::from_millis(20);
        let d2 = vrr.decide(
            t2,
            60,
            Some(0.4),
            InputActivity {
                continuous_age: Some(Duration::from_millis(10)),
                discrete_age: None,
            },
            true,
            false,
        );
        assert_eq!(d2.fps, 60);
        assert_eq!(d2.max_qp, SCREEN_MOTION_FRAME_QP);
        vrr.on_frame_sent(t2, false);
        assert_eq!(
            vrr.refinement_deadline(),
            Some(t2 + SETTLE_REFINEMENT_DELAY)
        );

        // Brief hold prevents instant drop mid-gesture, then steps back down after hold expires.
        let t3 = t2 + Duration::from_millis(100);
        let d3 = vrr.decide(t3, 60, Some(0.01), InputActivity::default(), true, false);
        assert_eq!(d3.fps, 60);

        let t4 = t2 + Duration::from_millis(300);
        let d4 = vrr.decide(t4, 60, Some(0.01), InputActivity::default(), true, false);
        assert_eq!(d4.fps, 12);
    }

    #[test]
    fn settle_refinement_uses_sharp_qp_and_clears_pending_deadline() {
        let mut vrr = VrrScheduler::new(30);
        let t0 = Instant::now();
        let burst = vrr.decide(t0, 30, Some(0.5), InputActivity::default(), true, false);
        assert_eq!(burst.max_qp, SCREEN_MOTION_FRAME_QP);
        vrr.on_frame_sent(t0, false);
        assert!(vrr.refinement_deadline().is_some());

        let t1 = t0 + SETTLE_REFINEMENT_DELAY;
        let refine = vrr.decide(t1, 30, Some(0.0), InputActivity::default(), true, true);
        assert_eq!(refine.max_qp, SCREEN_REFINEMENT_FRAME_QP);
        assert_eq!(refine.fps, 10);
        assert!(refine.immediate);
        vrr.on_frame_sent(t1, true);
        assert!(vrr.refinement_deadline().is_none());
    }

    #[test]
    fn unknown_dirty_metadata_keeps_budget_fps() {
        let mut vrr = VrrScheduler::new(15);
        let t0 = Instant::now();
        let d = vrr.decide(t0, 15, None, InputActivity::default(), true, false);
        assert_eq!(d.fps, 15);
    }
}
