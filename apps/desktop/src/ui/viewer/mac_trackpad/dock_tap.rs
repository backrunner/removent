//! Pure state machine for intercepting and suppressing macOS system Dock gestures.

use super::super::gestures::MacGestureEvent;
use removent_proto::{GestureKind, GesturePhase};

pub(super) const CGS_EVENT_GESTURE: u32 = 29;
pub(super) const CGS_EVENT_DOCK_CONTROL: u32 = 30;
pub(super) const TAP_DISABLED_BY_TIMEOUT: u32 = 0xFFFF_FFFE;
pub(super) const TAP_DISABLED_BY_USER: u32 = 0xFFFF_FFFF;

pub(super) const FIELD_SOURCE_PID: u32 = 41;
pub(super) const FIELD_SOURCE_USER_DATA: u32 = 42;
pub(super) const FIELD_GESTURE_HID_TYPE: u32 = 110;
pub(super) const FIELD_SWIPE_MOTION: u32 = 123;
pub(super) const FIELD_SWIPE_PROGRESS: u32 = 124;
pub(super) const FIELD_GESTURE_PHASE: u32 = 132;

pub(super) const HID_TYPE_DOCK_SWIPE: i64 = 23;
pub(super) const CG_PHASE_BEGAN: i64 = 1;
pub(super) const CG_PHASE_CHANGED: i64 = 2;
pub(super) const CG_PHASE_ENDED: i64 = 4;
pub(super) const CG_PHASE_CANCELLED: i64 = 8;

#[derive(Debug, Clone, Copy)]
pub(super) struct DockRawEvent {
    pub(super) event_type: u32,
    pub(super) source_pid: i64,
    pub(super) source_user_data: i64,
    pub(super) hid_type: i64,
    pub(super) motion: i64,
    pub(super) progress: f64,
    pub(super) phase: i64,
    pub(super) timestamp_ns: u64,
}

#[derive(Debug, Default, PartialEq)]
pub(super) struct DockTapAction {
    pub(super) suppress: bool,
    pub(super) reenable_tap: bool,
    pub(super) target_id: Option<u64>,
    pub(super) event: Option<MacGestureEvent>,
}

#[derive(Debug, Clone, Copy)]
struct DockTracking {
    viewer_id: u64,
    kind: GestureKind,
    prev_progress: f64,
    last_ts_ns: u64,
    velocity: f32,
}

#[derive(Default)]
pub(super) struct DockTapMachine {
    tracking: Option<DockTracking>,
    suppress_next_companion: bool,
}

fn dock_kind_of_axis(axis: i64) -> Option<GestureKind> {
    match axis {
        1 => Some(GestureKind::DockHorizontal),
        2 => Some(GestureKind::DockVertical),
        3 => Some(GestureKind::DockPinch),
        _ => None,
    }
}

impl DockTapMachine {
    pub(super) fn reset(&mut self) -> Option<(u64, MacGestureEvent)> {
        self.suppress_next_companion = false;
        self.tracking.take().map(|t| {
            (
                t.viewer_id,
                MacGestureEvent::Dock {
                    kind: t.kind,
                    phase: GesturePhase::Cancelled,
                    delta: 0.0,
                    velocity: 0.0,
                },
            )
        })
    }

    pub(super) fn process(
        &mut self,
        ev: &DockRawEvent,
        hit_test: impl FnOnce() -> Option<u64>,
        expose_active: impl FnOnce() -> bool,
    ) -> DockTapAction {
        if matches!(
            ev.event_type,
            TAP_DISABLED_BY_TIMEOUT | TAP_DISABLED_BY_USER
        ) {
            let cancel = self.reset();
            return DockTapAction {
                suppress: false,
                reenable_tap: true,
                target_id: cancel.as_ref().map(|(id, _)| *id),
                event: cancel.map(|(_, ev)| ev),
            };
        }

        if ev.event_type != CGS_EVENT_GESTURE && ev.event_type != CGS_EVENT_DOCK_CONTROL {
            return DockTapAction::default();
        }

        if ev.source_pid != 0
            || removent_input::origin::is_our_source(ev.source_user_data, ev.source_pid)
        {
            return DockTapAction::default();
        }

        if ev.event_type == CGS_EVENT_GESTURE {
            let suppress =
                self.tracking.is_some() || std::mem::take(&mut self.suppress_next_companion);
            return DockTapAction {
                suppress,
                ..Default::default()
            };
        }

        self.suppress_next_companion = false;
        if ev.hid_type != HID_TYPE_DOCK_SWIPE {
            return DockTapAction::default();
        }
        let Some(kind) = dock_kind_of_axis(ev.motion) else {
            return DockTapAction::default();
        };
        let progress = if ev.progress.is_finite() {
            ev.progress
        } else {
            0.0
        };

        match ev.phase {
            CG_PHASE_BEGAN => {
                if expose_active() {
                    self.tracking = None;
                    return DockTapAction::default();
                }
                let Some(viewer_id) = hit_test() else {
                    self.tracking = None;
                    return DockTapAction::default();
                };
                self.tracking = Some(DockTracking {
                    viewer_id,
                    kind,
                    prev_progress: progress,
                    last_ts_ns: ev.timestamp_ns,
                    velocity: 0.0,
                });
                DockTapAction {
                    suppress: true,
                    target_id: Some(viewer_id),
                    event: Some(MacGestureEvent::Dock {
                        kind,
                        phase: GesturePhase::Began,
                        delta: progress as f32,
                        velocity: 0.0,
                    }),
                    ..Default::default()
                }
            }
            CG_PHASE_CHANGED => {
                let Some(t) = self.tracking.as_mut().filter(|t| t.kind == kind) else {
                    return DockTapAction::default();
                };
                let step = progress - t.prev_progress;
                if ev.timestamp_ns > t.last_ts_ns {
                    let dt_s = (ev.timestamp_ns - t.last_ts_ns) as f64 * 1e-9;
                    if step != 0.0 && dt_s >= 1e-4 {
                        t.velocity = (step / dt_s).clamp(-25.0, 25.0) as f32;
                    }
                }
                t.prev_progress = progress;
                t.last_ts_ns = ev.timestamp_ns;
                DockTapAction {
                    suppress: true,
                    target_id: (step != 0.0).then_some(t.viewer_id),
                    event: (step != 0.0).then_some(MacGestureEvent::Dock {
                        kind,
                        phase: GesturePhase::Changed,
                        delta: step as f32,
                        velocity: 0.0,
                    }),
                    ..Default::default()
                }
            }
            CG_PHASE_ENDED | CG_PHASE_CANCELLED => {
                let Some(t) = self.tracking.take() else {
                    return DockTapAction::default();
                };
                self.suppress_next_companion = true;
                if t.kind != kind {
                    return DockTapAction {
                        suppress: true,
                        target_id: Some(t.viewer_id),
                        event: Some(MacGestureEvent::Dock {
                            kind: t.kind,
                            phase: GesturePhase::Cancelled,
                            delta: 0.0,
                            velocity: 0.0,
                        }),
                        ..Default::default()
                    };
                }
                let step = progress - t.prev_progress;
                let phase = if ev.phase == CG_PHASE_ENDED {
                    GesturePhase::Ended
                } else {
                    GesturePhase::Cancelled
                };
                let velocity = if phase == GesturePhase::Ended {
                    t.velocity
                } else {
                    0.0
                };
                DockTapAction {
                    suppress: true,
                    target_id: Some(t.viewer_id),
                    event: Some(MacGestureEvent::Dock {
                        kind,
                        phase,
                        delta: step as f32,
                        velocity,
                    }),
                    ..Default::default()
                }
            }
            _ => DockTapAction {
                suppress: self.tracking.is_some(),
                ..Default::default()
            },
        }
    }
}
