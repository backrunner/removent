//! Trackpad gesture injection on Windows and Linux via `enigo`.

use enigo::{Axis, Direction, Key, Keyboard, Mouse};
use removent_proto::{GestureKind, GesturePhase, KeyModifiers};

const ZOOM_STEP_THRESHOLD: f64 = 0.08;
const DOCK_PROGRESS_THRESHOLD: f64 = 0.35;
const DOCK_VELOCITY_THRESHOLD: f64 = 0.5;

#[derive(Debug, PartialEq, Eq)]
enum PortableGestureAction {
    ZoomNotches { notches: i32, hold_ctrl: bool },
    Shortcut { keys: Vec<Key> },
}

#[derive(Default)]
struct GestureState {
    magnify_residual: f64,
    dock_kind: Option<GestureKind>,
    dock_accum: f64,
    dock_fired: bool,
}

impl GestureState {
    fn reset_dock(&mut self) {
        self.dock_kind = None;
        self.dock_accum = 0.0;
        self.dock_fired = false;
    }

    fn plan(
        &mut self,
        kind: GestureKind,
        phase: GesturePhase,
        delta: f64,
        velocity: f64,
        modifiers: KeyModifiers,
        is_windows: bool,
    ) -> Option<PortableGestureAction> {
        if !delta.is_finite() || !velocity.is_finite() {
            return None;
        }
        match kind {
            GestureKind::Magnify => match phase {
                GesturePhase::Began => {
                    self.magnify_residual = delta;
                    None
                }
                GesturePhase::Changed => {
                    self.magnify_residual += delta;
                    let notches = (self.magnify_residual / ZOOM_STEP_THRESHOLD).trunc() as i32;
                    if notches == 0 {
                        return None;
                    }
                    self.magnify_residual -= f64::from(notches) * ZOOM_STEP_THRESHOLD;
                    Some(PortableGestureAction::ZoomNotches {
                        notches,
                        hold_ctrl: !modifiers.contains(KeyModifiers::CONTROL),
                    })
                }
                GesturePhase::Ended | GesturePhase::Cancelled => {
                    self.magnify_residual = 0.0;
                    None
                }
            },
            GestureKind::Rotate | GestureKind::SmartZoom => None,
            GestureKind::NavigateHorizontal => {
                if phase != GesturePhase::Ended || delta == 0.0 {
                    return None;
                }
                let arrow = if delta < 0.0 {
                    Key::LeftArrow
                } else {
                    Key::RightArrow
                };
                Some(PortableGestureAction::Shortcut {
                    keys: vec![Key::Alt, arrow],
                })
            }
            GestureKind::DockHorizontal | GestureKind::DockVertical | GestureKind::DockPinch => {
                if self.dock_kind.is_some_and(|prev| prev != kind) {
                    self.reset_dock();
                }
                match phase {
                    GesturePhase::Began => {
                        self.dock_kind = Some(kind);
                        self.dock_accum = delta;
                        self.dock_fired = false;
                        None
                    }
                    GesturePhase::Changed => {
                        if self.dock_kind.is_none() {
                            self.dock_kind = Some(kind);
                        }
                        self.dock_accum += delta;
                        if self.dock_fired || self.dock_accum.abs() < DOCK_PROGRESS_THRESHOLD {
                            return None;
                        }
                        self.dock_fired = true;
                        dock_shortcut(kind, self.dock_accum, is_windows)
                            .map(|keys| PortableGestureAction::Shortcut { keys })
                    }
                    GesturePhase::Ended => {
                        self.dock_accum += delta;
                        let fired = self.dock_fired;
                        let accum = self.dock_accum;
                        self.reset_dock();
                        if fired {
                            return None;
                        }
                        let dir = if accum.abs() >= 0.05 {
                            accum
                        } else if velocity.abs() >= DOCK_VELOCITY_THRESHOLD {
                            velocity
                        } else {
                            return None;
                        };
                        dock_shortcut(kind, dir, is_windows)
                            .map(|keys| PortableGestureAction::Shortcut { keys })
                    }
                    GesturePhase::Cancelled => {
                        self.reset_dock();
                        None
                    }
                }
            }
        }
    }
}

fn dock_shortcut(kind: GestureKind, dir: f64, is_windows: bool) -> Option<Vec<Key>> {
    match kind {
        GestureKind::DockHorizontal => {
            if dir == 0.0 {
                return None;
            }
            let arrow = if dir > 0.0 {
                Key::RightArrow
            } else {
                Key::LeftArrow
            };
            Some(if is_windows {
                vec![Key::Control, Key::Meta, arrow]
            } else {
                vec![Key::Control, Key::Alt, arrow]
            })
        }
        GestureKind::DockVertical => {
            if dir <= 0.0 {
                return None;
            }
            Some(if is_windows {
                vec![Key::Meta, Key::Tab]
            } else {
                vec![Key::Meta]
            })
        }
        GestureKind::DockPinch => {
            if dir > 0.0 {
                Some(vec![Key::Meta, Key::Unicode('d')])
            } else {
                None
            }
        }
        _ => None,
    }
}

/// Stateful per-session gesture translator for Windows/Linux hosts.
#[derive(Default)]
pub struct GestureInjector {
    state: GestureState,
}

impl GestureInjector {
    pub fn inject(
        &mut self,
        kind: GestureKind,
        phase: GesturePhase,
        delta: f64,
        velocity: f64,
        modifiers: KeyModifiers,
    ) -> Result<(), String> {
        let Some(action) = self
            .state
            .plan(kind, phase, delta, velocity, modifiers, cfg!(windows))
        else {
            return Ok(());
        };
        crate::portable::with(|e| match action {
            PortableGestureAction::ZoomNotches { notches, hold_ctrl } => {
                if hold_ctrl {
                    e.key(Key::Control, Direction::Press)?;
                }
                // enigo's Windows/X11 scroll treats negative lengths as wheel-up (zoom in).
                let res = e.scroll(-notches, Axis::Vertical);
                if hold_ctrl {
                    let _ = e.key(Key::Control, Direction::Release);
                }
                res
            }
            PortableGestureAction::Shortcut { keys } => {
                if let Some((last, mods)) = keys.split_last() {
                    for &m in mods {
                        e.key(m, Direction::Press)?;
                    }
                    let res = e.key(*last, Direction::Click);
                    for &m in mods.iter().rev() {
                        let _ = e.key(m, Direction::Release);
                    }
                    res
                } else {
                    Ok(())
                }
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn magnify_accumulates_zoom_notches_and_resets_on_end() {
        let mut state = GestureState::default();
        assert_eq!(
            state.plan(
                GestureKind::Magnify,
                GesturePhase::Began,
                0.0,
                0.0,
                KeyModifiers::empty(),
                true
            ),
            None
        );
        assert_eq!(
            state.plan(
                GestureKind::Magnify,
                GesturePhase::Changed,
                0.05,
                0.0,
                KeyModifiers::empty(),
                true
            ),
            None
        );
        assert_eq!(
            state.plan(
                GestureKind::Magnify,
                GesturePhase::Changed,
                0.05,
                0.0,
                KeyModifiers::empty(),
                true
            ),
            Some(PortableGestureAction::ZoomNotches {
                notches: 1,
                hold_ctrl: true,
            })
        );
        assert_eq!(
            state.plan(
                GestureKind::Magnify,
                GesturePhase::Changed,
                -0.12,
                0.0,
                KeyModifiers::CONTROL,
                true
            ),
            Some(PortableGestureAction::ZoomNotches {
                notches: -1,
                hold_ctrl: false,
            })
        );
        assert_eq!(
            state.plan(
                GestureKind::Magnify,
                GesturePhase::Ended,
                0.0,
                0.0,
                KeyModifiers::empty(),
                true
            ),
            None
        );
        assert_eq!(state.magnify_residual, 0.0);
    }

    #[test]
    fn dock_and_navigation_map_to_windows_and_linux_shortcuts() {
        let mut state = GestureState::default();
        assert_eq!(
            state.plan(
                GestureKind::NavigateHorizontal,
                GesturePhase::Ended,
                -1.0,
                0.0,
                KeyModifiers::empty(),
                true
            ),
            Some(PortableGestureAction::Shortcut {
                keys: vec![Key::Alt, Key::LeftArrow],
            })
        );
        assert_eq!(
            state.plan(
                GestureKind::DockHorizontal,
                GesturePhase::Began,
                0.1,
                0.0,
                KeyModifiers::empty(),
                true
            ),
            None
        );
        assert_eq!(
            state.plan(
                GestureKind::DockHorizontal,
                GesturePhase::Changed,
                0.3,
                0.0,
                KeyModifiers::empty(),
                true
            ),
            Some(PortableGestureAction::Shortcut {
                keys: vec![Key::Control, Key::Meta, Key::RightArrow],
            })
        );
        // Fires once per gesture.
        assert_eq!(
            state.plan(
                GestureKind::DockHorizontal,
                GesturePhase::Ended,
                0.1,
                0.0,
                KeyModifiers::empty(),
                true
            ),
            None
        );

        assert_eq!(
            state.plan(
                GestureKind::DockVertical,
                GesturePhase::Began,
                0.1,
                0.0,
                KeyModifiers::empty(),
                false
            ),
            None
        );
        assert_eq!(
            state.plan(
                GestureKind::DockVertical,
                GesturePhase::Ended,
                0.3,
                0.0,
                KeyModifiers::empty(),
                false
            ),
            Some(PortableGestureAction::Shortcut {
                keys: vec![Key::Meta],
            })
        );
    }
}
