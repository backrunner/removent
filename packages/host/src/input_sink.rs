//! Input injection abstraction: real CGEventPost and a test recorder.

use removent_proto::{
    GestureKind, GesturePhase, KeyKind, KeyModifiers, MouseKind, ScrollPhase, SystemAction,
    TextInputFocus, TouchPhase, TouchPoint,
};

/// Mouse button bits carried in `MouseEvent.buttons` (client convention:
/// bit0=left, bit1=right, bit2=middle).
pub const BUTTON_LEFT: u8 = 1 << 0;
pub const BUTTON_RIGHT: u8 = 1 << 1;
pub const BUTTON_MIDDLE: u8 = 1 << 2;

/// Host-side input injection surface.
pub trait InputSink: Send + Sync {
    fn gamepad_features(&self) -> u64 {
        0
    }
    fn gamepad_backend(&self) -> Option<Box<dyn crate::gamepad::Backend>> {
        None
    }
    /// Stateful sinks return a fresh coordinate mapper for each session.
    /// Stateless recorders may keep sharing the original sink.
    fn for_session(&self) -> Option<std::sync::Arc<dyn InputSink>> {
        None
    }
    fn mouse(
        &self,
        display_id: u64,
        x_px: f32,
        y_px: f32,
        buttons: u8,
        kind: MouseKind,
    ) -> Result<(), String>;
    fn key(
        &self,
        vk_code: u16,
        modifiers: KeyModifiers,
        kind: KeyKind,
        unicode: Option<char>,
    ) -> Result<(), String>;
    fn scroll(
        &self,
        display_id: u64,
        dx_mm: f32,
        dy_mm: f32,
        phase: ScrollPhase,
    ) -> Result<(), String>;
    /// Tells the sink the capture-frame pixel dimensions the wire coordinates
    /// refer to (called when capture starts or restarts with new dimensions).
    /// Default no-op (test recorders don't need it).
    fn set_capture_dims(&self, _width_px: u32, _height_px: u32) {}
    fn set_capture_display(&self, _display_id: u64) {}
    fn supports_text_focus(&self) -> bool {
        false
    }
    /// Blocking OS query. None means unavailable rather than loss of focus.
    fn text_input_focus(&self) -> Option<TextInputFocus> {
        None
    }
    fn touch(&self, _phase: TouchPhase, _points: &[TouchPoint]) -> Result<(), String> {
        Ok(())
    }
    fn system_action(&self, _action: SystemAction) -> Result<(), String> {
        Ok(())
    }
    fn gesture(
        &self,
        _display_id: u64,
        _kind: GestureKind,
        _phase: GesturePhase,
        _delta: f32,
        _velocity: f32,
    ) -> Result<(), String> {
        Ok(())
    }
}

/// Maps a Moved event to the matching drag kind when a button is held; all
/// other kinds pass through unchanged.
pub fn drag_kind_for(buttons: u8, kind: MouseKind) -> MouseKind {
    if kind != MouseKind::Moved {
        return kind;
    }
    if buttons & BUTTON_LEFT != 0 {
        MouseKind::LeftDragged
    } else if buttons & BUTTON_RIGHT != 0 {
        MouseKind::RightDragged
    } else if buttons & BUTTON_MIDDLE != 0 {
        MouseKind::MiddleDragged
    } else {
        MouseKind::Moved
    }
}

/// Resolves the target display's geometry, falling back to the main display
/// when the id is unknown (e.g. the display was just unplugged).
fn display_geometry(display_id: u64) -> Option<removent_input::DisplayGeometry> {
    removent_input::DisplayGeometry::by_id(display_id)
        .or_else(removent_input::DisplayGeometry::main)
}

/// Real implementation: CGEvent injection (requires Accessibility permission).
pub struct RealInputSink {
    login_window: bool,
    /// Capture-frame pixel dims the peer's wire coordinates refer to. The
    /// capture is capped at 1920×1080, so on Retina displays capture pixels
    /// are smaller than physical pixels and must be rescaled before the
    /// scale/origin conversion. None = wire coords are physical pixels.
    capture_dims: std::sync::Mutex<Option<(u32, u32)>>,
    capture_display: std::sync::atomic::AtomicU64,
    injection: std::sync::Mutex<SessionInjection>,
}

#[derive(Default)]
struct SessionInjection {
    mouse: removent_input::mouse::MouseInjector,
    keyboard: removent_input::keyboard::KeyboardInjector,
    gesture: removent_input::gesture::GestureInjector,
    #[cfg(not(target_os = "macos"))]
    scroll: removent_input::keyboard::ScrollInjector,
}

impl RealInputSink {
    pub fn for_login_window() -> Self {
        Self {
            login_window: true,
            ..Self::new()
        }
    }
    pub fn new() -> Self {
        Self {
            login_window: false,
            capture_dims: std::sync::Mutex::new(None),
            capture_display: std::sync::atomic::AtomicU64::new(0),
            injection: Default::default(),
        }
    }
}

impl Default for RealInputSink {
    fn default() -> Self {
        Self::new()
    }
}

impl InputSink for RealInputSink {
    fn gamepad_features(&self) -> u64 {
        if self.login_window {
            0
        } else {
            crate::gamepad::capabilities()
        }
    }
    fn gamepad_backend(&self) -> Option<Box<dyn crate::gamepad::Backend>> {
        if self.login_window {
            None
        } else {
            crate::gamepad::native()
        }
    }
    #[cfg(target_os = "macos")]
    fn supports_text_focus(&self) -> bool {
        true
    }
    #[cfg(target_os = "macos")]
    fn text_input_focus(&self) -> Option<TextInputFocus> {
        let id = self
            .capture_display
            .load(std::sync::atomic::Ordering::Relaxed);
        let display = removent_input::DisplayGeometry::by_id(id)?;
        removent_automation::text_input_focus(display)
    }
    fn for_session(&self) -> Option<std::sync::Arc<dyn InputSink>> {
        Some(std::sync::Arc::new(if self.login_window {
            Self::for_login_window()
        } else {
            Self::new()
        }))
    }
    fn mouse(
        &self,
        display_id: u64,
        x_px: f32,
        y_px: f32,
        buttons: u8,
        kind: MouseKind,
    ) -> Result<(), String> {
        let kind = drag_kind_for(buttons, kind);
        let captured = self
            .capture_display
            .load(std::sync::atomic::Ordering::Relaxed);
        let display_id = if captured == 0 { display_id } else { captured };
        // Wire coords are capture-frame pixels of the target display; CGEvent
        // expects global display points. Rescale capture px → display physical
        // px (the capture may be downscaled), then divide by the display scale
        // and translate by the display's global origin.
        let (x_pt, y_pt) = match display_geometry(display_id) {
            Some(g) => match *self.capture_dims.lock().unwrap() {
                Some((cw, ch)) => {
                    g.capture_px_to_global_pt(x_px as f64, y_px as f64, cw as f64, ch as f64)
                }
                None => g.px_to_global_pt(x_px as f64, y_px as f64),
            },
            None => (x_px as f64, y_px as f64),
        };
        let mut injection = self.injection.lock().unwrap();
        let modifiers = injection.keyboard.modifiers;
        injection.mouse.inject(kind, x_pt, y_pt, modifiers)
    }
    fn key(
        &self,
        vk_code: u16,
        modifiers: KeyModifiers,
        kind: KeyKind,
        unicode: Option<char>,
    ) -> Result<(), String> {
        self.injection
            .lock()
            .unwrap()
            .keyboard
            .inject(vk_code, modifiers, kind, unicode)
    }
    fn scroll(
        &self,
        display_id: u64,
        dx_mm: f32,
        dy_mm: f32,
        phase: ScrollPhase,
    ) -> Result<(), String> {
        // mm → px using the target display's real DPI (96 × scale), falling
        // back to 96dpi when the display cannot be resolved.
        let captured = self
            .capture_display
            .load(std::sync::atomic::Ordering::Relaxed);
        let display_id = if captured == 0 { display_id } else { captured };
        let dpi = display_geometry(display_id)
            .map(|g| g.dpi())
            .unwrap_or(96.0);
        let px_per_mm = dpi / 25.4;
        #[cfg(target_os = "macos")]
        return removent_input::keyboard::inject_scroll_with_modifiers(
            dx_mm as f64 * px_per_mm,
            dy_mm as f64 * px_per_mm,
            phase,
            self.injection.lock().unwrap().keyboard.modifiers,
        );
        #[cfg(not(target_os = "macos"))]
        self.injection.lock().unwrap().scroll.inject(
            dx_mm as f64 * px_per_mm,
            dy_mm as f64 * px_per_mm,
            phase,
        )
    }

    fn set_capture_dims(&self, width_px: u32, height_px: u32) {
        *self.capture_dims.lock().unwrap() = Some((width_px, height_px));
    }
    fn set_capture_display(&self, display_id: u64) {
        self.capture_display
            .store(display_id, std::sync::atomic::Ordering::Relaxed);
    }
    fn gesture(
        &self,
        _display_id: u64,
        kind: GestureKind,
        phase: GesturePhase,
        delta: f32,
        velocity: f32,
    ) -> Result<(), String> {
        let mut injection = self.injection.lock().unwrap();
        let modifiers = injection.keyboard.modifiers;
        injection
            .gesture
            .inject(kind, phase, delta as f64, velocity as f64, modifiers)
    }
}

/// Tracks pressed keys and held mouse buttons so the host can inject the
/// matching releases when a session tears down — including abrupt network
/// loss, where the client never gets to send the release events.
#[derive(Clone, Default)]
pub struct InputReleaseTracker {
    pub(crate) gamepad_held: bool,
    keys: std::collections::HashSet<u16>,
    /// Modifier keys currently held (tracked via FlagsChanged direction
    /// inference, since macOS FlagsChanged has no explicit down/up).
    mod_keys: std::collections::HashSet<u16>,
    buttons: u8,
    last_pos: Option<(u64, f32, f32)>,
    scrolling: Option<u64>,
    touches: std::collections::HashMap<u32, TouchPoint>,
    gesture: Option<(u64, GestureKind)>,
}

impl InputReleaseTracker {
    pub fn has_held_input(&self) -> bool {
        self.gamepad_held
            || !self.keys.is_empty()
            || self.mod_keys.iter().any(|vk| *vk != 0x39)
            || self.buttons != 0
            || self.scrolling.is_some()
            || !self.touches.is_empty()
            || self.gesture.is_some()
    }
    pub fn note_gesture(&mut self, display_id: u64, kind: GestureKind, phase: GesturePhase) {
        match phase {
            GesturePhase::Began | GesturePhase::Changed => {
                self.gesture = Some((display_id, kind));
            }
            GesturePhase::Ended | GesturePhase::Cancelled => {
                self.gesture = None;
            }
        }
    }
    pub fn note_touch(&mut self, phase: TouchPhase, points: &[TouchPoint]) {
        match phase {
            TouchPhase::Down | TouchPhase::Move => {
                for &p in points {
                    self.touches.insert(p.id, p);
                }
            }
            TouchPhase::Up => {
                for p in points {
                    self.touches.remove(&p.id);
                }
            }
            TouchPhase::Cancel => {
                self.touches.clear();
            }
        }
    }
    pub fn note_scroll(&mut self, display_id: u64, phase: ScrollPhase) {
        self.scrolling = (phase != ScrollPhase::Ended).then_some(display_id);
    }
    pub fn note_key(&mut self, vk_code: u16, modifiers: KeyModifiers, kind: KeyKind) {
        match kind {
            KeyKind::Down => {
                self.keys.insert(vk_code);
            }
            KeyKind::Up => {
                self.keys.remove(&vk_code);
            }
            // FlagsChanged carries no explicit direction: infer it from whether
            // the event's modifiers include this key's flag (same mapping as
            // inject_key uses), so release_all can unstick held modifiers.
            KeyKind::FlagsChanged => {
                if let Some(bit) = removent_input::modifier_of_vk(vk_code) {
                    if modifiers.contains(bit) {
                        self.mod_keys.insert(vk_code);
                    } else {
                        self.mod_keys.remove(&vk_code);
                    }
                }
            }
        }
    }

    pub fn note_mouse(&mut self, display_id: u64, x_px: f32, y_px: f32, kind: MouseKind) {
        self.last_pos = Some((display_id, x_px, y_px));
        match kind {
            MouseKind::LeftDown => self.buttons |= BUTTON_LEFT,
            MouseKind::LeftUp => self.buttons &= !BUTTON_LEFT,
            MouseKind::RightDown => self.buttons |= BUTTON_RIGHT,
            MouseKind::RightUp => self.buttons &= !BUTTON_RIGHT,
            MouseKind::MiddleDown => self.buttons |= BUTTON_MIDDLE,
            MouseKind::MiddleUp => self.buttons &= !BUTTON_MIDDLE,
            _ => {}
        }
    }

    /// Keep teardown's button-up at the same physical position when the viewer
    /// acknowledges a resize without sending another mouse event.
    pub fn rescale_position(&mut self, old: (u32, u32), new: (u32, u32)) {
        if old.0 > 0
            && old.1 > 0
            && let Some((_, x, y)) = &mut self.last_pos
        {
            *x *= new.0 as f32 / old.0 as f32;
            *y *= new.1 as f32 / old.1 as f32;
        }
    }

    /// Injects key-up / button-up for everything currently held, then clears
    /// the tracked state. Injection errors are ignored (teardown path).
    pub fn release_all(&mut self, sink: &dyn InputSink) {
        if let Some((display_id, kind)) = self.gesture.take() {
            let _ = sink.gesture(display_id, kind, GesturePhase::Cancelled, 0.0, 0.0);
        }
        if let Some(display_id) = self.scrolling.take() {
            let _ = sink.scroll(display_id, 0., 0., ScrollPhase::Ended);
        }
        let keys: Vec<u16> = self.keys.drain().collect();
        for vk in keys {
            let _ = sink.key(vk, KeyModifiers::empty(), KeyKind::Up, None);
        }
        // Held modifiers: a FlagsChanged with the key's flag cleared reads as a
        // release on the receiving end (inject_key infers direction from flags).
        let mod_keys: Vec<u16> = self.mod_keys.drain().collect();
        for vk in mod_keys {
            let _ = sink.key(vk, KeyModifiers::empty(), KeyKind::FlagsChanged, None);
        }
        let held = std::mem::take(&mut self.buttons);
        if held != 0
            && let Some((display_id, x, y)) = self.last_pos
        {
            for (bit, up) in [
                (BUTTON_LEFT, MouseKind::LeftUp),
                (BUTTON_RIGHT, MouseKind::RightUp),
                (BUTTON_MIDDLE, MouseKind::MiddleUp),
            ] {
                if held & bit != 0 {
                    let _ = sink.mouse(display_id, x, y, 0, up);
                }
            }
        }
        if !self.touches.is_empty() {
            let cancelled: Vec<TouchPoint> = self.touches.drain().map(|(_, p)| p).collect();
            let _ = sink.touch(TouchPhase::Cancel, &cancelled);
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum RecordedInput {
    Mouse {
        display_id: u64,
        x: f32,
        y: f32,
        buttons: u8,
        kind: MouseKind,
    },
    Key {
        vk: u16,
        mods: KeyModifiers,
        kind: KeyKind,
        unicode: Option<char>,
    },
    Scroll {
        display_id: u64,
        dx: f32,
        dy: f32,
        phase: ScrollPhase,
    },
    Touch {
        phase: TouchPhase,
        points: Vec<TouchPoint>,
    },
    SystemAction(SystemAction),
    Gesture {
        display_id: u64,
        kind: GestureKind,
        phase: GesturePhase,
        delta: f32,
        velocity: f32,
    },
}

/// Test recorder: records all injection requests.
#[derive(Default)]
pub struct RecorderInputSink {
    pub events: std::sync::Mutex<Vec<RecordedInput>>,
    pub text_focus: std::sync::Mutex<Option<TextInputFocus>>,
    pub focus_queries: std::sync::atomic::AtomicUsize,
    pub gamepad: Option<std::sync::Arc<std::sync::Mutex<RecordedGamepad>>>,
}

#[derive(Default)]
pub struct RecordedGamepad {
    pub local: Option<removent_proto::GamepadState>,
    pub reports: Vec<Option<removent_proto::GamepadState>>,
    pub watching: bool,
    pub samples: usize,
    pub fail_attach: bool,
}

impl crate::gamepad::Backend for std::sync::Arc<std::sync::Mutex<RecordedGamepad>> {
    fn write(&mut self, state: Option<removent_proto::GamepadState>) -> Result<(), String> {
        let mut pad = self.lock().unwrap();
        if state.is_some() && pad.fail_attach {
            return Err("fixture unavailable".into());
        }
        pad.reports.push(state);
        Ok(())
    }
    fn sample(&mut self, enabled: bool) -> Option<removent_proto::GamepadState> {
        let mut pad = self.lock().unwrap();
        pad.watching = enabled;
        pad.samples += enabled as usize;
        pad.local.filter(|_| enabled)
    }
}

impl InputSink for RecorderInputSink {
    fn gamepad_features(&self) -> u64 {
        if self.gamepad.is_some() {
            removent_proto::feature_bits::GAMEPAD | removent_proto::feature_bits::LOCAL_GAMEPAD
        } else {
            0
        }
    }
    fn gamepad_backend(&self) -> Option<Box<dyn crate::gamepad::Backend>> {
        Some(Box::new(self.gamepad.clone()?))
    }
    fn supports_text_focus(&self) -> bool {
        self.text_focus.lock().unwrap().is_some()
    }
    fn text_input_focus(&self) -> Option<TextInputFocus> {
        self.focus_queries
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        *self.text_focus.lock().unwrap()
    }
    fn mouse(
        &self,
        display_id: u64,
        x_px: f32,
        y_px: f32,
        buttons: u8,
        kind: MouseKind,
    ) -> Result<(), String> {
        self.events.lock().unwrap().push(RecordedInput::Mouse {
            display_id,
            x: x_px,
            y: y_px,
            buttons,
            kind,
        });
        Ok(())
    }
    fn key(
        &self,
        vk_code: u16,
        modifiers: KeyModifiers,
        kind: KeyKind,
        unicode: Option<char>,
    ) -> Result<(), String> {
        self.events.lock().unwrap().push(RecordedInput::Key {
            vk: vk_code,
            mods: modifiers,
            kind,
            unicode,
        });
        Ok(())
    }
    fn scroll(
        &self,
        display_id: u64,
        dx_mm: f32,
        dy_mm: f32,
        phase: ScrollPhase,
    ) -> Result<(), String> {
        self.events.lock().unwrap().push(RecordedInput::Scroll {
            display_id,
            dx: dx_mm,
            dy: dy_mm,
            phase,
        });
        Ok(())
    }
    fn touch(&self, phase: TouchPhase, points: &[TouchPoint]) -> Result<(), String> {
        self.events.lock().unwrap().push(RecordedInput::Touch {
            phase,
            points: points.to_vec(),
        });
        Ok(())
    }
    fn system_action(&self, action: SystemAction) -> Result<(), String> {
        self.events
            .lock()
            .unwrap()
            .push(RecordedInput::SystemAction(action));
        Ok(())
    }
    fn gesture(
        &self,
        display_id: u64,
        kind: GestureKind,
        phase: GesturePhase,
        delta: f32,
        velocity: f32,
    ) -> Result<(), String> {
        self.events.lock().unwrap().push(RecordedInput::Gesture {
            display_id,
            kind,
            phase,
            delta,
            velocity,
        });
        Ok(())
    }
}

#[cfg(test)]
mod tests;
