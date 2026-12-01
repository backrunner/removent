//! Trackpad gesture injection on macOS (`CGEventPost`).

mod iohid;

use core_graphics::event::CGEventTapLocation;
use iohid::augment_with_iohid_payload;
#[cfg(test)]
use iohid::generate_iohid_payload;
use removent_proto::{GestureKind, GesturePhase, KeyModifiers};
use std::ffi::{CStr, c_char, c_void};
use std::ptr::{self, NonNull};
use std::sync::OnceLock;

const CGS_EVENT_GESTURE: u32 = 29;
const CGS_EVENT_DOCK_CONTROL: u32 = 30;

const FIELD_CGS_EVENT_TYPE: u32 = 55;
const FIELD_GESTURE_HID_TYPE: u32 = 110;
const FIELD_ZOOM_VALUE: u32 = 113;
const FIELD_ROTATION_VALUE: u32 = 114;
pub(super) const FIELD_SWIPE_MASK: u32 = 115;
const FIELD_SWIPE_WEIRD_AXIS: u32 = 119;
pub(super) const FIELD_SWIPE_MOTION: u32 = 123;
pub(super) const FIELD_SWIPE_PROGRESS: u32 = 124;
pub(super) const FIELD_SWIPE_POS_X: u32 = 125;
pub(super) const FIELD_SWIPE_POS_Y: u32 = 126;
pub(super) const FIELD_SWIPE_VEL_X: u32 = 129;
pub(super) const FIELD_SWIPE_VEL_Y: u32 = 130;
pub(super) const FIELD_GESTURE_PHASE: u32 = 132;
const FIELD_GESTURE_PHASE_ALIAS: u32 = 134;
const FIELD_SWIPE_RAW_FLOAT: u32 = 135;
const FIELD_INVERTED_FROM_DEVICE: u32 = 136;
const FIELD_ZOOM_DELTA_Y: u32 = 138;
const FIELD_SWIPE_WEIRD_AXIS_2: u32 = 139;
const FIELD_SWIPE_AXIS_ALIAS: u32 = 165;

const HID_TYPE_ROTATION: i64 = 5;
const HID_TYPE_ZOOM: i64 = 8;
const HID_TYPE_NAV_SWIPE: i64 = 16;
const HID_TYPE_ZOOM_TOGGLE: i64 = 22;
const HID_TYPE_DOCK_SWIPE: i64 = 23;

const NAV_SWIPE_LEFT: i64 = 4;
const NAV_SWIPE_RIGHT: i64 = 8;

const CG_PHASE_BEGAN: i64 = 1;
const CG_PHASE_CHANGED: i64 = 2;
pub(super) const CG_PHASE_ENDED: i64 = 4;
const CG_PHASE_CANCELLED: i64 = 8;

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGEventCreate(source: *const c_void) -> *mut c_void;
    fn CGEventCreateData(allocator: *const c_void, event: *const c_void) -> *const c_void;
    fn CGEventCreateFromData(allocator: *const c_void, data: *const c_void) -> *mut c_void;
    fn CGEventGetType(event: *const c_void) -> u32;
    fn CGEventSetType(event: *mut c_void, kind: u32);
    fn CGEventSetFlags(event: *mut c_void, flags: u64);
    fn CGEventGetTimestamp(event: *const c_void) -> u64;
    fn CGEventGetIntegerValueField(event: *const c_void, field: u32) -> i64;
    fn CGEventSetIntegerValueField(event: *mut c_void, field: u32, value: i64);
    fn CGEventGetDoubleValueField(event: *const c_void, field: u32) -> f64;
    fn CGEventSetDoubleValueField(event: *mut c_void, field: u32, value: f64);
    fn CGEventPost(tap: u32, event: *mut c_void);
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    static kCFPreferencesAnyApplication: *const c_void;
    fn CFRelease(cf: *const c_void);
    fn CFGetTypeID(cf: *const c_void) -> usize;
    fn CFDataCreate(allocator: *const c_void, bytes: *const u8, length: isize) -> *const c_void;
    fn CFDataGetBytePtr(data: *const c_void) -> *const u8;
    fn CFDataGetLength(data: *const c_void) -> isize;
    fn CFStringCreateWithCString(
        allocator: *const c_void,
        c_str: *const c_char,
        encoding: u32,
    ) -> *const c_void;
    fn CFPreferencesCopyAppValue(
        key: *const c_void,
        application_id: *const c_void,
    ) -> *const c_void;
    fn CFBooleanGetTypeID() -> usize;
    fn CFBooleanGetValue(boolean: *const c_void) -> bool;
    fn CFNumberGetTypeID() -> usize;
    fn CFNumberGetValue(number: *const c_void, the_type: isize, value_ptr: *mut i32) -> bool;
}

unsafe extern "C" {
    fn sysctlbyname(
        name: *const c_char,
        oldp: *mut c_void,
        oldlenp: *mut usize,
        newp: *const c_void,
        newlen: usize,
    ) -> i32;
}

/// Owned `CGEventRef` released on drop.
pub struct CgEvent(NonNull<c_void>);

impl Drop for CgEvent {
    fn drop(&mut self) {
        unsafe { CFRelease(self.0.as_ptr()) };
    }
}

impl CgEvent {
    fn new() -> Result<Self, String> {
        let ptr = unsafe { CGEventCreate(ptr::null()) };
        let non_null = NonNull::new(ptr).ok_or_else(|| "CGEventCreate failed".to_string())?;
        unsafe { crate::origin::mark_raw(non_null.as_ptr()) };
        Ok(Self(non_null))
    }

    pub(super) fn from_data(bytes: &[u8]) -> Result<Self, String> {
        let len = isize::try_from(bytes.len()).map_err(|_| "event data too large".to_string())?;
        let data = unsafe { CFDataCreate(ptr::null(), bytes.as_ptr(), len) };
        if data.is_null() {
            return Err("CFDataCreate failed".into());
        }
        let ptr = unsafe { CGEventCreateFromData(ptr::null(), data) };
        unsafe { CFRelease(data) };
        let non_null =
            NonNull::new(ptr).ok_or_else(|| "CGEventCreateFromData failed".to_string())?;
        // CGEventCreateFromData resets kCGEventSourceUserData; re-apply our origin marker.
        unsafe { crate::origin::mark_raw(non_null.as_ptr()) };
        Ok(Self(non_null))
    }

    pub fn as_ptr(&self) -> *mut c_void {
        self.0.as_ptr()
    }

    pub fn event_type(&self) -> u32 {
        unsafe { CGEventGetType(self.0.as_ptr()) }
    }

    pub fn get_int(&self, field: u32) -> i64 {
        unsafe { CGEventGetIntegerValueField(self.0.as_ptr(), field) }
    }

    pub fn get_double(&self, field: u32) -> f64 {
        unsafe { CGEventGetDoubleValueField(self.0.as_ptr(), field) }
    }

    fn set_type(&self, kind: u32) {
        unsafe { CGEventSetType(self.0.as_ptr(), kind) };
    }

    fn set_flags(&self, flags: u64) {
        unsafe { CGEventSetFlags(self.0.as_ptr(), flags) };
    }

    fn set_int(&self, field: u32, value: i64) {
        unsafe { CGEventSetIntegerValueField(self.0.as_ptr(), field, value) };
    }

    fn set_double(&self, field: u32, value: f64) {
        unsafe { CGEventSetDoubleValueField(self.0.as_ptr(), field, value) };
    }

    pub(super) fn timestamp(&self) -> u64 {
        unsafe { CGEventGetTimestamp(self.0.as_ptr()) }
    }

    pub(super) fn to_data(&self) -> Result<Vec<u8>, String> {
        let data = unsafe { CGEventCreateData(ptr::null(), self.0.as_ptr()) };
        if data.is_null() {
            return Err("CGEventCreateData failed".into());
        }
        let len = unsafe { CFDataGetLength(data) };
        let ptr = unsafe { CFDataGetBytePtr(data) };
        let out = if len > 0 && !ptr.is_null() {
            unsafe { std::slice::from_raw_parts(ptr, len as usize) }.to_vec()
        } else {
            Vec::new()
        };
        unsafe { CFRelease(data) };
        Ok(out)
    }

    pub fn post(&self, location: CGEventTapLocation) {
        unsafe { CGEventPost(location as u32, self.0.as_ptr()) };
    }
}

#[derive(Default)]
struct DockSwipeState {
    active: Option<GestureKind>,
    origin_offset: f64,
    last_delta: f64,
}

impl DockSwipeState {
    fn reset(&mut self) {
        self.active = None;
        self.origin_offset = 0.0;
        self.last_delta = 0.0;
    }

    /// Advances dock-swipe cumulative progress and returns `(cg_phase, progress, exit_velocity)`
    /// or `None` when a zero-delta `Changed` update should be elided.
    fn advance(
        &mut self,
        kind: GestureKind,
        phase: GesturePhase,
        delta: f64,
        velocity: f64,
    ) -> Option<(i64, f64, f64)> {
        if self.active.is_some_and(|prev| prev != kind) {
            self.reset();
        }
        match phase {
            GesturePhase::Began => {
                self.active = Some(kind);
                self.origin_offset = delta;
                self.last_delta = delta;
                Some((CG_PHASE_BEGAN, self.origin_offset, 0.0))
            }
            GesturePhase::Changed => {
                if delta == 0.0 {
                    return None;
                }
                if self.active.is_none() {
                    self.active = Some(kind);
                    self.origin_offset = delta;
                    self.last_delta = delta;
                    return Some((CG_PHASE_BEGAN, self.origin_offset, 0.0));
                }
                self.origin_offset += delta;
                self.last_delta = delta;
                Some((CG_PHASE_CHANGED, self.origin_offset, 0.0))
            }
            GesturePhase::Ended => {
                self.active?;
                self.origin_offset += delta;
                if delta != 0.0 {
                    self.last_delta = delta;
                }
                let exit_vel = if velocity != 0.0 {
                    velocity
                } else {
                    self.last_delta * 100.0
                };
                let reversed = (self.last_delta > 0.0 && self.origin_offset < 0.0)
                    || (self.last_delta < 0.0 && self.origin_offset > 0.0);
                let progress = self.origin_offset;
                self.reset();
                Some((
                    if reversed {
                        CG_PHASE_CANCELLED
                    } else {
                        CG_PHASE_ENDED
                    },
                    progress,
                    exit_vel,
                ))
            }
            GesturePhase::Cancelled => {
                self.active?;
                let progress = self.origin_offset;
                self.reset();
                Some((CG_PHASE_CANCELLED, progress, 0.0))
            }
        }
    }
}

/// Stateful per-session macOS trackpad gesture injector.
#[derive(Default)]
pub struct GestureInjector {
    dock: DockSwipeState,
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
        for (location, event) in self.build_events(kind, phase, delta, velocity, modifiers)? {
            event.post(location);
        }
        Ok(())
    }

    pub fn build_events(
        &mut self,
        kind: GestureKind,
        phase: GesturePhase,
        delta: f64,
        velocity: f64,
        modifiers: KeyModifiers,
    ) -> Result<Vec<(CGEventTapLocation, CgEvent)>, String> {
        if !delta.is_finite() || !velocity.is_finite() {
            return Ok(Vec::new());
        }
        let flags = crate::keyboard::flags_of(modifiers).bits();
        match kind {
            GestureKind::Magnify => Ok(vec![(
                CGEventTapLocation::HID,
                build_hid_gesture(HID_TYPE_ZOOM, FIELD_ZOOM_VALUE, delta, phase, flags)?,
            )]),
            GestureKind::Rotate => Ok(vec![(
                CGEventTapLocation::HID,
                build_hid_gesture(HID_TYPE_ROTATION, FIELD_ROTATION_VALUE, delta, phase, flags)?,
            )]),
            GestureKind::SmartZoom => {
                if phase != GesturePhase::Ended {
                    return Ok(Vec::new());
                }
                let ev = make_base_event(CGS_EVENT_GESTURE, flags)?;
                ev.set_int(FIELD_GESTURE_HID_TYPE, HID_TYPE_ZOOM_TOGGLE);
                Ok(vec![(CGEventTapLocation::HID, ev)])
            }
            GestureKind::NavigateHorizontal => {
                if phase != GesturePhase::Ended || delta == 0.0 {
                    return Ok(Vec::new());
                }
                let dir = if delta < 0.0 {
                    NAV_SWIPE_LEFT
                } else {
                    NAV_SWIPE_RIGHT
                };
                let began = make_base_event(CGS_EVENT_GESTURE, flags)?;
                began.set_int(FIELD_GESTURE_HID_TYPE, HID_TYPE_NAV_SWIPE);
                began.set_int(FIELD_GESTURE_PHASE, CG_PHASE_BEGAN);
                let ended = make_base_event(CGS_EVENT_GESTURE, flags)?;
                ended.set_int(FIELD_GESTURE_HID_TYPE, HID_TYPE_NAV_SWIPE);
                ended.set_int(FIELD_GESTURE_PHASE, CG_PHASE_ENDED);
                ended.set_int(FIELD_SWIPE_MASK, dir);
                Ok(vec![
                    (CGEventTapLocation::HID, began),
                    (CGEventTapLocation::HID, ended),
                ])
            }
            GestureKind::DockHorizontal | GestureKind::DockVertical | GestureKind::DockPinch => {
                let Some((cg_phase, progress, exit_vel)) =
                    self.dock.advance(kind, phase, delta, velocity)
                else {
                    return Ok(Vec::new());
                };
                let axis = dock_axis(kind);
                build_dock_events(
                    axis,
                    cg_phase,
                    progress,
                    exit_vel,
                    flags,
                    macos_27_or_newer(),
                    natural_scrolling_enabled(),
                )
            }
        }
    }
}

fn cg_phase_of(phase: GesturePhase) -> i64 {
    match phase {
        GesturePhase::Began => CG_PHASE_BEGAN,
        GesturePhase::Changed => CG_PHASE_CHANGED,
        GesturePhase::Ended => CG_PHASE_ENDED,
        GesturePhase::Cancelled => CG_PHASE_CANCELLED,
    }
}

fn dock_axis(kind: GestureKind) -> i64 {
    match kind {
        GestureKind::DockHorizontal => 1,
        GestureKind::DockVertical => 2,
        GestureKind::DockPinch => 3,
        _ => 1,
    }
}

fn make_base_event(cgs_type: u32, flags: u64) -> Result<CgEvent, String> {
    let ev = CgEvent::new()?;
    ev.set_type(cgs_type);
    ev.set_flags(flags);
    ev.set_int(FIELD_CGS_EVENT_TYPE, i64::from(cgs_type));
    Ok(ev)
}

fn build_hid_gesture(
    hid_type: i64,
    value_field: u32,
    value: f64,
    phase: GesturePhase,
    flags: u64,
) -> Result<CgEvent, String> {
    let ev = make_base_event(CGS_EVENT_GESTURE, flags)?;
    ev.set_int(FIELD_GESTURE_HID_TYPE, hid_type);
    ev.set_int(FIELD_GESTURE_PHASE, cg_phase_of(phase));
    ev.set_double(value_field, value);
    Ok(ev)
}

fn build_dock_events(
    axis: i64,
    cg_phase: i64,
    progress: f64,
    exit_vel: f64,
    flags: u64,
    use_iohid_payload: bool,
    natural_scrolling: bool,
) -> Result<Vec<(CGEventTapLocation, CgEvent)>, String> {
    let (progress, vel) = if use_iohid_payload && natural_scrolling {
        (-progress, -exit_vel)
    } else {
        (progress, exit_vel)
    };
    let e30 = make_base_event(CGS_EVENT_DOCK_CONTROL, flags)?;
    e30.set_int(FIELD_GESTURE_HID_TYPE, HID_TYPE_DOCK_SWIPE);
    e30.set_int(FIELD_GESTURE_PHASE, cg_phase);
    e30.set_int(FIELD_GESTURE_PHASE_ALIAS, cg_phase);
    e30.set_double(FIELD_SWIPE_PROGRESS, progress);
    e30.set_int(FIELD_SWIPE_MOTION, axis);

    let e30 = if use_iohid_payload {
        e30.set_double(FIELD_SWIPE_VEL_X, vel);
        e30.set_double(FIELD_SWIPE_VEL_Y, 0.0);
        e30.set_double(FIELD_ZOOM_DELTA_Y, 3.0);
        e30.set_double(FIELD_SWIPE_POS_X, 0.1);
        augment_with_iohid_payload(&e30)?
    } else {
        let weird_float = f64::from(f32::from_bits(axis as u32));
        e30.set_int(
            FIELD_SWIPE_RAW_FLOAT,
            i64::from((progress as f32).to_bits()),
        );
        e30.set_double(FIELD_SWIPE_WEIRD_AXIS, weird_float);
        e30.set_double(FIELD_SWIPE_WEIRD_AXIS_2, weird_float);
        e30.set_int(FIELD_SWIPE_AXIS_ALIAS, axis);
        e30.set_int(FIELD_INVERTED_FROM_DEVICE, 0);
        if matches!(cg_phase, CG_PHASE_ENDED | CG_PHASE_CANCELLED) {
            e30.set_double(FIELD_SWIPE_VEL_X, vel);
            e30.set_double(FIELD_SWIPE_VEL_Y, vel);
        }
        e30
    };

    let companion = make_base_event(CGS_EVENT_GESTURE, flags)?;
    Ok(vec![
        (CGEventTapLocation::Session, e30),
        (CGEventTapLocation::Session, companion),
    ])
}

fn macos_27_or_newer() -> bool {
    static MACOS_27: OnceLock<bool> = OnceLock::new();
    *MACOS_27.get_or_init(|| {
        let mut buf = [0u8; 64];
        let mut len = buf.len();
        let rc = unsafe {
            sysctlbyname(
                c"kern.osproductversion".as_ptr(),
                buf.as_mut_ptr().cast(),
                &mut len,
                ptr::null(),
                0,
            )
        };
        if rc != 0 || len == 0 {
            return false;
        }
        let Ok(ver) = CStr::from_bytes_until_nul(&buf[..len]).map(|s| s.to_string_lossy()) else {
            return false;
        };
        ver.split('.')
            .next()
            .and_then(|major| major.parse::<u32>().ok())
            .is_some_and(|major| major >= 27)
    })
}

fn natural_scrolling_enabled() -> bool {
    const UTF8: u32 = 0x0800_0100;
    const CF_NUMBER_SINT32_TYPE: isize = 3;
    let key = unsafe {
        CFStringCreateWithCString(
            ptr::null(),
            c"com.apple.swipescrolldirection".as_ptr(),
            UTF8,
        )
    };
    if key.is_null() {
        return true;
    }
    let val = unsafe { CFPreferencesCopyAppValue(key, kCFPreferencesAnyApplication) };
    unsafe { CFRelease(key) };
    if val.is_null() {
        return true;
    }
    let enabled = unsafe {
        let tid = CFGetTypeID(val);
        if tid == CFBooleanGetTypeID() {
            CFBooleanGetValue(val)
        } else if tid == CFNumberGetTypeID() {
            let mut n = 1i32;
            if CFNumberGetValue(val, CF_NUMBER_SINT32_TYPE, &mut n) {
                n != 0
            } else {
                true
            }
        } else {
            true
        }
    };
    unsafe { CFRelease(val) };
    enabled
}

#[cfg(test)]
mod tests;
