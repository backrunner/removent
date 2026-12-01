//! Local trackpad gesture routing, hit-testing, and protocol/fallback translation.

use super::*;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct ViewerHitTarget {
    pub(super) window_number: isize,
    pub(super) input_active: bool,
    pub(super) frame_width: u32,
    pub(super) frame_height: u32,
    pub(super) canvas_bounds: Option<Bounds<gpui::Pixels>>,
    pub(super) toolbar_visible: bool,
    pub(super) info_bounds: Option<Bounds<gpui::Pixels>>,
}

/// Map a window coordinate into remote frame pixels inside `ObjectFit::Contain`
/// canvas bounds. Returns `None` when `clamp == false` and the point falls in
/// letterbox margins or the title bar.
pub(super) fn map_canvas_point(
    bounds: Bounds<gpui::Pixels>,
    fw: u32,
    fh: u32,
    pos: Point<gpui::Pixels>,
    clamp: bool,
) -> Option<(f32, f32)> {
    if fw == 0 || fh == 0 {
        return None;
    }
    let content_w = f32::from(bounds.size.width);
    let content_h = f32::from(bounds.size.height);
    if content_w <= 0. || content_h <= 0. {
        return None;
    }
    let (fw_f, fh_f) = (fw as f32, fh as f32);
    let scale = (content_w / fw_f).min(content_h / fh_f);
    let ox = f32::from(bounds.origin.x) + (content_w - fw_f * scale) / 2.;
    let oy = f32::from(bounds.origin.y) + (content_h - fh_f * scale) / 2.;
    let x = (f32::from(pos.x) - ox) / scale;
    let y = (f32::from(pos.y) - oy) / scale;
    if clamp {
        Some((x.clamp(0., fw_f - 1.), y.clamp(0., fh_f - 1.)))
    } else if x < 0. || y < 0. || x >= fw_f || y >= fh_f {
        None
    } else {
        Some((x, y))
    }
}

impl ViewerHitTarget {
    pub(super) fn contains_remote_point(&self, pos: Point<gpui::Pixels>) -> bool {
        if !self.input_active || self.frame_width == 0 || self.frame_height == 0 {
            return false;
        }
        if self.toolbar_visible && f32::from(pos.y) < TOOLBAR_HOVER_AREA {
            return false;
        }
        if self.info_bounds.is_some_and(|b| b.contains(&pos)) {
            return false;
        }
        self.canvas_bounds
            .and_then(|bounds| {
                map_canvas_point(bounds, self.frame_width, self.frame_height, pos, false)
            })
            .is_some()
    }
}

#[cfg_attr(not(any(target_os = "macos", test)), allow(dead_code))]
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum MacGestureEvent {
    Rotate {
        phase: GesturePhase,
        delta: f32,
    },
    SmartZoom,
    Swipe {
        delta: f32,
    },
    MagnifyCancelled,
    ScrollMomentumEnded,
    Dock {
        kind: GestureKind,
        phase: GesturePhase,
        delta: f32,
        velocity: f32,
    },
}

const LEGACY_ZOOM_STEP: f32 = 0.08;
const DOCK_PROGRESS_THRESHOLD: f32 = 0.35;
const DOCK_VELOCITY_THRESHOLD: f32 = 0.5;

fn is_continuous_gesture(kind: GestureKind) -> bool {
    matches!(
        kind,
        GestureKind::Magnify
            | GestureKind::Rotate
            | GestureKind::DockHorizontal
            | GestureKind::DockVertical
            | GestureKind::DockPinch
    )
}

impl ViewerView {
    pub(super) fn snapshot_hit_target(&self, window_number: isize) -> ViewerHitTarget {
        let info_visible = self.info_visible && !self.ended;
        let info_bounds = if info_visible {
            self.info_bounds.get()
        } else {
            self.info_bounds.set(None);
            None
        };
        let toolbar_visible = !self.ended
            && self
                .toolbar_until
                .is_some_and(|until| Instant::now() < until);
        ViewerHitTarget {
            window_number,
            input_active: self.input_active() && !self.observing,
            frame_width: self.width,
            frame_height: self.height,
            canvas_bounds: self.canvas_bounds.get(),
            toolbar_visible,
            info_bounds,
        }
    }

    pub(super) fn sync_hit_target(&self, window: &Window) {
        #[cfg(target_os = "macos")]
        let window_number = super::mac_trackpad::window_number_for(window);
        #[cfg(not(target_os = "macos"))]
        let window_number = {
            let _ = window;
            0
        };
        self.hit_target.set(self.snapshot_hit_target(window_number));
    }

    pub(super) fn pointer_in_remote_picture(&self, pos: Point<gpui::Pixels>) -> bool {
        self.snapshot_hit_target(self.hit_target.get().window_number)
            .contains_remote_point(pos)
    }

    fn magnify_is_active(&self) -> bool {
        self.active_gesture == Some(GestureKind::Magnify)
            || self.mobile_pinch_active
            || self.legacy_gesture_active
    }

    pub(super) fn forward_pinch(&mut self, ev: &gpui::PinchEvent, window: &Window) {
        if !ev.delta.is_finite() {
            return;
        }
        match ev.phase {
            TouchPhase::Started => {
                if !self.pointer_in_remote_picture(ev.position) {
                    return;
                }
                if self.toolbar_until.is_some() {
                    self.toolbar_until = None;
                }
                if self.engine.client_is_mobile_host() {
                    if let Some(center) = self.frame_px(ev.position, window, false) {
                        self.last_mouse = Some(center);
                    }
                } else {
                    self.forward_mouse(ev.position, MouseKind::Moved, window);
                }
                self.dispatch_gesture(GestureKind::Magnify, GesturePhase::Began, ev.delta, 0.0);
            }
            TouchPhase::Moved => {
                if self.magnify_is_active() {
                    self.dispatch_gesture(
                        GestureKind::Magnify,
                        GesturePhase::Changed,
                        ev.delta,
                        0.0,
                    );
                }
            }
            TouchPhase::Ended => {
                if self.magnify_is_active() {
                    self.dispatch_gesture(GestureKind::Magnify, GesturePhase::Ended, ev.delta, 0.0);
                }
            }
            TouchPhase::Cancelled => {
                if self.magnify_is_active() {
                    self.dispatch_gesture(GestureKind::Magnify, GesturePhase::Cancelled, 0.0, 0.0);
                }
            }
        }
    }

    pub(super) fn forward_navigation(
        &mut self,
        dir: gpui::NavigationDirection,
        pos: Point<gpui::Pixels>,
        window: &Window,
    ) {
        if !self.pointer_in_remote_picture(pos) {
            return;
        }
        if !self.engine.client_is_mobile_host() {
            self.forward_mouse(pos, MouseKind::Moved, window);
        }
        let delta = match dir {
            gpui::NavigationDirection::Back => -1.0,
            gpui::NavigationDirection::Forward => 1.0,
        };
        self.dispatch_gesture(
            GestureKind::NavigateHorizontal,
            GesturePhase::Ended,
            delta,
            0.0,
        );
    }

    #[cfg_attr(not(any(target_os = "macos", test)), allow(dead_code))]
    pub(super) fn handle_mac_gesture(&mut self, ev: MacGestureEvent) {
        match ev {
            MacGestureEvent::ScrollMomentumEnded => {
                if self.engine.client_generation() == self.session_generation
                    && std::mem::take(&mut self.scrolling)
                {
                    self.engine.send_input_scroll(0, 0., 0., ScrollPhase::Ended);
                }
            }
            MacGestureEvent::MagnifyCancelled => {
                if self.magnify_is_active() {
                    self.dispatch_gesture(GestureKind::Magnify, GesturePhase::Cancelled, 0.0, 0.0);
                }
            }
            MacGestureEvent::SmartZoom => {
                if self.input_active() && !self.observing {
                    self.dispatch_gesture(GestureKind::SmartZoom, GesturePhase::Ended, 0.0, 0.0);
                }
            }
            MacGestureEvent::Swipe { delta } => {
                if self.input_active() && !self.observing && delta.is_finite() && delta != 0.0 {
                    self.dispatch_gesture(
                        GestureKind::NavigateHorizontal,
                        GesturePhase::Ended,
                        delta,
                        0.0,
                    );
                }
            }
            MacGestureEvent::Rotate { phase, delta } => {
                self.dispatch_gesture(GestureKind::Rotate, phase, delta, 0.0);
            }
            MacGestureEvent::Dock {
                kind,
                phase,
                delta,
                velocity,
            } => {
                self.dispatch_gesture(kind, phase, delta, velocity);
            }
        }
    }

    fn dispatch_gesture(
        &mut self,
        kind: GestureKind,
        phase: GesturePhase,
        delta: f32,
        velocity: f32,
    ) {
        if !delta.is_finite() || !velocity.is_finite() || self.observing {
            return;
        }
        let terminating = matches!(phase, GesturePhase::Ended | GesturePhase::Cancelled);
        let active_for_kind = self.active_gesture == Some(kind)
            || (kind == GestureKind::Magnify
                && (self.mobile_pinch_active || self.legacy_gesture_active))
            || (matches!(
                kind,
                GestureKind::DockHorizontal | GestureKind::DockVertical | GestureKind::DockPinch
            ) && self.legacy_dock_kind == Some(kind));
        if !self.input_active() {
            let can_finish = terminating
                && active_for_kind
                && self.engine.client_generation() == self.session_generation;
            if !can_finish {
                return;
            }
        }

        if self.engine.client_is_mobile_host() {
            self.dispatch_mobile_gesture(kind, phase, delta, velocity);
            return;
        }
        if self.engine.client_supports_trackpad_gestures() {
            if is_continuous_gesture(kind) {
                if let Some(prev) = self.active_gesture
                    && prev != kind
                {
                    self.engine
                        .send_input_gesture(0, prev, GesturePhase::Cancelled, 0.0, 0.0);
                }
                self.active_gesture = (!terminating).then_some(kind);
            }
            self.engine
                .send_input_gesture(0, kind, phase, delta, velocity);
            return;
        }
        self.dispatch_legacy_gesture(kind, phase, delta, velocity);
    }

    fn send_mobile_pinch_touches(&self, phase: removent_proto::TouchPhase, pressure: u8) {
        let fw = self.width as f32;
        let fh = self.height as f32;
        if fw <= 0.0 || fh <= 0.0 {
            return;
        }
        let (cx, cy) = self.last_mouse.unwrap_or((fw * 0.5, fh * 0.5));
        let half = self.mobile_pinch_span * 0.5;
        let x1 = (cx - half).clamp(0.0, (fw - 1.0).max(0.0));
        let x2 = (cx + half).clamp(0.0, (fw - 1.0).max(0.0));
        let mut points = Vec::with_capacity(2);
        if let Some(mut p1) = self.mobile_touch_point(x1, cy, pressure) {
            p1.id = 1;
            points.push(p1);
        }
        if let Some(mut p2) = self.mobile_touch_point(x2, cy, pressure) {
            p2.id = 2;
            points.push(p2);
        }
        if !points.is_empty() {
            self.engine.send_input_touch(phase, points);
        }
    }

    fn dispatch_mobile_gesture(
        &mut self,
        kind: GestureKind,
        phase: GesturePhase,
        delta: f32,
        velocity: f32,
    ) {
        use removent_proto::{SystemAction, TouchPhase as ProtoTouchPhase};
        match kind {
            GestureKind::Magnify => {
                let min_dim = (self.width.min(self.height) as f32).max(1.0);
                let max_span = (min_dim * 0.90).max(32.0);
                match phase {
                    GesturePhase::Began => {
                        self.mobile_pinch_span = (min_dim * 0.20).max(40.0);
                        self.mobile_pinch_active = true;
                        self.send_mobile_pinch_touches(ProtoTouchPhase::Down, 255);
                    }
                    GesturePhase::Changed => {
                        if !self.mobile_pinch_active {
                            return;
                        }
                        let scale = (1.0 + delta).clamp(0.5, 2.0);
                        self.mobile_pinch_span =
                            (self.mobile_pinch_span * scale).clamp(16.0, max_span);
                        self.send_mobile_pinch_touches(ProtoTouchPhase::Move, 255);
                    }
                    GesturePhase::Ended => {
                        if std::mem::take(&mut self.mobile_pinch_active) {
                            self.send_mobile_pinch_touches(ProtoTouchPhase::Up, 0);
                        }
                    }
                    GesturePhase::Cancelled => {
                        if std::mem::take(&mut self.mobile_pinch_active) {
                            self.send_mobile_pinch_touches(ProtoTouchPhase::Cancel, 0);
                        }
                    }
                }
            }
            GestureKind::NavigateHorizontal => {
                if phase == GesturePhase::Ended && delta < 0.0 {
                    self.engine.send_input_system_action(SystemAction::Back);
                }
            }
            GestureKind::DockVertical => {
                if let Some(dir) = self.step_thresholded_dock(kind, phase, delta, velocity) {
                    let action = if dir > 0.0 {
                        SystemAction::Recents
                    } else {
                        SystemAction::Notifications
                    };
                    self.engine.send_input_system_action(action);
                }
            }
            GestureKind::DockPinch => {
                if let Some(dir) = self.step_thresholded_dock(kind, phase, delta, velocity)
                    && dir > 0.0
                {
                    self.engine.send_input_system_action(SystemAction::Home);
                }
            }
            GestureKind::Rotate | GestureKind::SmartZoom | GestureKind::DockHorizontal => {}
        }
    }

    fn step_thresholded_dock(
        &mut self,
        kind: GestureKind,
        phase: GesturePhase,
        delta: f32,
        velocity: f32,
    ) -> Option<f32> {
        if self.legacy_dock_kind.is_some_and(|prev| prev != kind) {
            self.legacy_dock_kind = None;
            self.legacy_dock_accum = 0.0;
            self.legacy_dock_fired = false;
        }
        match phase {
            GesturePhase::Began => {
                self.legacy_dock_kind = Some(kind);
                self.legacy_dock_accum = delta;
                self.legacy_dock_fired = false;
                None
            }
            GesturePhase::Changed => {
                if self.legacy_dock_kind.is_none() {
                    self.legacy_dock_kind = Some(kind);
                }
                self.legacy_dock_accum += delta;
                if !self.legacy_dock_fired
                    && self.legacy_dock_accum.abs() >= DOCK_PROGRESS_THRESHOLD
                {
                    self.legacy_dock_fired = true;
                    Some(self.legacy_dock_accum)
                } else {
                    None
                }
            }
            GesturePhase::Ended => {
                self.legacy_dock_accum += delta;
                let fired = self.legacy_dock_fired;
                let accum = self.legacy_dock_accum;
                self.legacy_dock_kind = None;
                self.legacy_dock_accum = 0.0;
                self.legacy_dock_fired = false;
                if fired {
                    return None;
                }
                if accum.abs() >= 0.05 {
                    Some(accum)
                } else if velocity.abs() >= DOCK_VELOCITY_THRESHOLD {
                    Some(velocity)
                } else {
                    None
                }
            }
            GesturePhase::Cancelled => {
                self.legacy_dock_kind = None;
                self.legacy_dock_accum = 0.0;
                self.legacy_dock_fired = false;
                None
            }
        }
    }

    fn dispatch_legacy_gesture(
        &mut self,
        kind: GestureKind,
        phase: GesturePhase,
        delta: f32,
        velocity: f32,
    ) {
        match kind {
            GestureKind::Magnify => match phase {
                GesturePhase::Began => {
                    self.legacy_gesture_active = true;
                    self.legacy_zoom_residual = delta;
                }
                GesturePhase::Changed => {
                    self.legacy_zoom_residual += delta;
                    let steps = (self.legacy_zoom_residual / LEGACY_ZOOM_STEP).trunc() as i32;
                    if steps == 0 {
                        return;
                    }
                    self.legacy_zoom_residual -= steps as f32 * LEGACY_ZOOM_STEP;
                    let key_vk = if steps > 0 { 0x18 } else { 0x1B };
                    for _ in 0..steps.abs().min(8) {
                        self.tap_legacy_shortcut(KeyModifiers::COMMAND, 0x37, key_vk);
                    }
                }
                GesturePhase::Ended | GesturePhase::Cancelled => {
                    self.legacy_gesture_active = false;
                    self.legacy_zoom_residual = 0.0;
                }
            },
            GestureKind::NavigateHorizontal => {
                if phase == GesturePhase::Ended && delta != 0.0 {
                    let key_vk = if delta < 0.0 { 0x21 } else { 0x1E };
                    self.tap_legacy_shortcut(KeyModifiers::COMMAND, 0x37, key_vk);
                }
            }
            GestureKind::DockHorizontal => {
                if let Some(dir) = self.step_thresholded_dock(kind, phase, delta, velocity)
                    && dir != 0.0
                {
                    let key_vk = if dir > 0.0 { 0x7C } else { 0x7B };
                    self.tap_legacy_shortcut(KeyModifiers::CONTROL, 0x3B, key_vk);
                }
            }
            GestureKind::DockVertical => {
                if let Some(dir) = self.step_thresholded_dock(kind, phase, delta, velocity)
                    && dir != 0.0
                {
                    let key_vk = if dir > 0.0 { 0x7E } else { 0x7D };
                    self.tap_legacy_shortcut(KeyModifiers::CONTROL, 0x3B, key_vk);
                }
            }
            GestureKind::Rotate | GestureKind::SmartZoom | GestureKind::DockPinch => {}
        }
    }

    fn tap_legacy_shortcut(&self, mod_bit: KeyModifiers, mod_vk: u16, key_vk: u16) {
        let already_held = self.sent_modifiers.contains(mod_bit);
        let active_mods = self.sent_modifiers | mod_bit;
        if !already_held {
            self.engine
                .send_input_key(mod_vk, active_mods, KeyKind::FlagsChanged, None);
        }
        self.engine
            .send_input_key(key_vk, active_mods, KeyKind::Down, None);
        self.engine
            .send_input_key(key_vk, active_mods, KeyKind::Up, None);
        if !already_held {
            self.engine
                .send_input_key(mod_vk, self.sent_modifiers, KeyKind::FlagsChanged, None);
        }
    }

    pub(super) fn reset_gesture_state_local(&mut self) {
        self.active_gesture = None;
        self.mobile_pinch_active = false;
        self.mobile_pinch_span = 0.0;
        self.legacy_gesture_active = false;
        self.legacy_zoom_residual = 0.0;
        self.legacy_dock_kind = None;
        self.legacy_dock_accum = 0.0;
        self.legacy_dock_fired = false;
    }

    pub(super) fn cancel_active_gestures(&mut self) {
        let active_gesture = self.active_gesture.take();
        let mobile_pinch_active = std::mem::take(&mut self.mobile_pinch_active);
        let send = self.engine.client_generation() == self.session_generation;
        if send {
            if mobile_pinch_active {
                self.send_mobile_pinch_touches(removent_proto::TouchPhase::Cancel, 0);
            }
            if let Some(kind) = active_gesture {
                self.engine
                    .send_input_gesture(0, kind, GesturePhase::Cancelled, 0.0, 0.0);
            }
        }
        self.reset_gesture_state_local();
    }
}
