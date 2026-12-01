//! macOS AppKit local event monitor and session CGEventTap for trackpad gestures.

mod dock_tap;
#[cfg(test)]
mod tests;

use super::gestures::{MacGestureEvent, ViewerHitTarget};
use block2::RcBlock;
use core_foundation::array::{CFArrayGetCount, CFArrayGetValueAtIndex, CFArrayRef};
use core_foundation::base::{CFGetTypeID, CFRelease, TCFType};
use core_foundation::boolean::CFBoolean;
use core_foundation::dictionary::{CFDictionary, CFDictionaryGetValue, CFDictionaryRef};
use core_foundation::mach_port::{CFMachPort, CFMachPortInvalidate, CFMachPortRef};
use core_foundation::number::{CFNumberGetTypeID, CFNumberGetValue};
use core_foundation::runloop::{CFRunLoop, CFRunLoopSource, kCFRunLoopCommonModes};
use core_foundation::string::{CFString, CFStringRef};
use dock_tap::{
    CGS_EVENT_DOCK_CONTROL, CGS_EVENT_GESTURE, DockRawEvent, DockTapMachine,
    FIELD_GESTURE_HID_TYPE, FIELD_GESTURE_PHASE, FIELD_SOURCE_PID, FIELD_SOURCE_USER_DATA,
    FIELD_SWIPE_MOTION, FIELD_SWIPE_PROGRESS,
};
use futures::channel::mpsc::{self, UnboundedReceiver, UnboundedSender};
use gpui::{Point, Window, px};
use objc2::encode::{Encode, Encoding};
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{class, msg_send};
use removent_proto::GesturePhase;
use std::cell::{Cell, RefCell};
use std::ffi::c_void;
use std::path::Path;
use std::ptr::{self, NonNull};
use std::rc::Rc;

const NSEVENT_TYPE_ROTATE: u64 = 18;
const NSEVENT_TYPE_SCROLL_WHEEL: u64 = 22;
const NSEVENT_TYPE_MAGNIFY: u64 = 30;
const NSEVENT_TYPE_SWIPE: u64 = 31;
const NSEVENT_TYPE_SMART_MAGNIFY: u64 = 32;

const NSEVENT_PHASE_BEGAN: u64 = 1 << 0;
const NSEVENT_PHASE_STATIONARY: u64 = 1 << 1;
const NSEVENT_PHASE_CHANGED: u64 = 1 << 2;
const NSEVENT_PHASE_ENDED: u64 = 1 << 3;
const NSEVENT_PHASE_CANCELLED: u64 = 1 << 4;

const K_CG_SESSION_EVENT_TAP: u32 = 1;
const K_CG_HEAD_INSERT_EVENT_TAP: u32 = 0;
const K_CG_EVENT_TAP_OPTION_DEFAULT: u32 = 0;
const K_CG_WINDOW_LIST_OPTION_ON_SCREEN_ONLY: u32 = 1;
const CF_NUMBER_SINT32_TYPE: u32 = 3;

#[repr(C)]
#[derive(Clone, Copy)]
struct NsPoint {
    x: f64,
    y: f64,
}

unsafe impl Encode for NsPoint {
    const ENCODING: Encoding = Encoding::Struct("CGPoint", &[f64::ENCODING, f64::ENCODING]);
}

#[repr(C)]
#[derive(Clone, Copy)]
struct NsSize {
    width: f64,
    height: f64,
}

unsafe impl Encode for NsSize {
    const ENCODING: Encoding = Encoding::Struct("CGSize", &[f64::ENCODING, f64::ENCODING]);
}

#[repr(C)]
#[derive(Clone, Copy)]
struct NsRect {
    origin: NsPoint,
    size: NsSize,
}

unsafe impl Encode for NsRect {
    const ENCODING: Encoding = Encoding::Struct("CGRect", &[NsPoint::ENCODING, NsSize::ENCODING]);
}

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    static kCGWindowLayer: CFStringRef;
    fn CGEventTapCreate(
        tap: u32,
        place: u32,
        options: u32,
        events_of_interest: u64,
        callback: unsafe extern "C" fn(*mut c_void, u32, *mut c_void, *mut c_void) -> *mut c_void,
        user_info: *mut c_void,
    ) -> CFMachPortRef;
    fn CGEventTapEnable(tap: CFMachPortRef, enable: bool);
    fn CGEventGetTimestamp(event: *const c_void) -> u64;
    fn CGEventGetIntegerValueField(event: *const c_void, field: u32) -> i64;
    fn CGEventGetDoubleValueField(event: *const c_void, field: u32) -> f64;
    fn CGWindowListCopyWindowInfo(option: u32, relative_to_window: u32) -> CFArrayRef;
}

#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    static kAXTrustedCheckOptionPrompt: CFStringRef;
    fn AXIsProcessTrustedWithOptions(options: CFDictionaryRef) -> bool;
}

pub(super) struct TrackpadRegistration {
    id: u64,
}

impl Drop for TrackpadRegistration {
    fn drop(&mut self) {
        COORDINATOR.with(|cell| cell.borrow_mut().unregister(self.id));
    }
}

struct ViewerEntry {
    id: u64,
    target: Rc<Cell<ViewerHitTarget>>,
    tx: UnboundedSender<MacGestureEvent>,
}

struct MonitorHandle {
    monitor: Retained<AnyObject>,
    _block: RcBlock<dyn Fn(NonNull<AnyObject>) -> *mut AnyObject>,
}

impl Drop for MonitorHandle {
    fn drop(&mut self) {
        unsafe {
            let _: () = msg_send![class!(NSEvent), removeMonitor: &*self.monitor];
        }
    }
}

struct InstalledTap {
    port: CFMachPort,
    source: CFRunLoopSource,
}

impl Drop for InstalledTap {
    fn drop(&mut self) {
        unsafe {
            CGEventTapEnable(self.port.as_concrete_TypeRef(), false);
            CFMachPortInvalidate(self.port.as_concrete_TypeRef());
        }
        CFRunLoop::get_main().remove_source(&self.source, unsafe { kCFRunLoopCommonModes });
    }
}

#[derive(Default)]
struct Coordinator {
    next_id: u64,
    entries: Vec<ViewerEntry>,
    monitor: Option<MonitorHandle>,
    rotate_owner: Option<u64>,
    dock_tap: Option<InstalledTap>,
    dock_machine: DockTapMachine,
}

thread_local! {
    static COORDINATOR: RefCell<Coordinator> = RefCell::new(Coordinator::default());
}

/// Return the macOS `NSWindow.windowNumber` backing `window`, or `0` in headless tests.
pub(super) fn window_number_for(window: &Window) -> isize {
    let Ok(handle) = raw_window_handle::HasWindowHandle::window_handle(window) else {
        return 0;
    };
    let raw_window_handle::RawWindowHandle::AppKit(appkit) = handle.as_raw() else {
        return 0;
    };
    let ns_view = appkit.ns_view.as_ptr().cast::<AnyObject>();
    if ns_view.is_null() {
        return 0;
    }
    unsafe {
        let ns_win: *mut AnyObject = msg_send![&*ns_view, window];
        if ns_win.is_null() {
            return 0;
        }
        msg_send![&*ns_win, windowNumber]
    }
}

/// Prompt once per install when a real interactive viewer opens without Accessibility trust.
pub(super) fn request_accessibility_once(data_root: &Path) {
    if cfg!(test) || removent_input::accessibility_trusted() {
        return;
    }
    let marker = data_root.join("permissions/client-v1/accessibility-requested");
    if marker.exists() {
        return;
    }
    if let Some(parent) = marker.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if std::fs::write(&marker, b"1").is_err() {
        return;
    }
    let key = unsafe { CFString::wrap_under_get_rule(kAXTrustedCheckOptionPrompt) };
    let options = CFDictionary::from_CFType_pairs(&[(key, CFBoolean::true_value())]);
    unsafe {
        AXIsProcessTrustedWithOptions(options.as_concrete_TypeRef());
    }
}

/// Register an interactive viewer for macOS trackpad gesture interception.
/// Returns `None` under headless `TestAppContext`.
pub(super) fn register(
    window: &Window,
    target: Rc<Cell<ViewerHitTarget>>,
) -> Option<(TrackpadRegistration, UnboundedReceiver<MacGestureEvent>)> {
    let win_num = window_number_for(window);
    if win_num == 0 {
        return None;
    }
    let (tx, rx) = mpsc::unbounded();
    let id = COORDINATOR.with(|cell| {
        let mut coord = cell.borrow_mut();
        coord.next_id += 1;
        let id = coord.next_id;
        coord.entries.push(ViewerEntry { id, target, tx });
        coord.ensure_hooks();
        id
    });
    Some((TrackpadRegistration { id }, rx))
}

/// Retry installing the Dock `CGEventTap` if Accessibility trust was granted mid-session.
pub(super) fn poll_permission() {
    COORDINATOR.with(|cell| {
        if let Ok(mut coord) = cell.try_borrow_mut() {
            coord.ensure_dock_tap();
        }
    });
}

impl Coordinator {
    fn unregister(&mut self, id: u64) {
        self.entries.retain(|e| e.id != id);
        if self.rotate_owner == Some(id) {
            self.rotate_owner = None;
        }
        if self.entries.is_empty() {
            if let Some((owner_id, ev)) = self.dock_machine.reset() {
                self.send_to(owner_id, ev);
            }
            self.dock_tap = None;
            self.monitor = None;
            self.rotate_owner = None;
        }
    }

    fn ensure_hooks(&mut self) {
        if self.monitor.is_none() {
            self.monitor = install_local_monitor();
        }
        self.ensure_dock_tap();
    }

    fn ensure_dock_tap(&mut self) {
        if self.entries.is_empty() || self.dock_tap.is_some() {
            return;
        }
        if !removent_input::accessibility_trusted() {
            return;
        }
        self.dock_tap = install_dock_tap();
    }

    fn send_to(&self, id: u64, ev: MacGestureEvent) {
        if let Some(entry) = self.entries.iter().find(|e| e.id == id) {
            let _ = entry.tx.unbounded_send(ev);
        }
    }

    fn hit_test_cursor(&self) -> Option<u64> {
        let screen_pt: NsPoint = unsafe { msg_send![class!(NSEvent), mouseLocation] };
        let top_win: isize = unsafe {
            msg_send![class!(NSWindow), windowNumberAtPoint: screen_pt, belowWindowWithWindowNumber: 0_isize]
        };
        if top_win <= 0 {
            return None;
        }
        let entry = self
            .entries
            .iter()
            .find(|e| e.target.get().window_number == top_win)?;
        let gpui_pt = window_point_from_screen(top_win, screen_pt)?;
        entry
            .target
            .get()
            .contains_remote_point(gpui_pt)
            .then_some(entry.id)
    }

    fn handle_ns_event(&mut self, ev: NonNull<AnyObject>) -> *mut AnyObject {
        let ev_ref: &AnyObject = unsafe { ev.as_ref() };
        let ev_type: u64 = unsafe { msg_send![ev_ref, type] };
        let phase: u64 = unsafe { msg_send![ev_ref, phase] };
        match ev_type {
            NSEVENT_TYPE_SCROLL_WHEEL => {
                let momentum_phase: u64 = unsafe { msg_send![ev_ref, momentumPhase] };
                if (momentum_phase & (NSEVENT_PHASE_ENDED | NSEVENT_PHASE_CANCELLED)) != 0 {
                    for entry in &self.entries {
                        let _ = entry
                            .tx
                            .unbounded_send(MacGestureEvent::ScrollMomentumEnded);
                    }
                }
                ev.as_ptr()
            }
            NSEVENT_TYPE_MAGNIFY => {
                if (phase & NSEVENT_PHASE_CANCELLED) != 0 {
                    if let Some(id) = self.hit_test_cursor() {
                        self.send_to(id, MacGestureEvent::MagnifyCancelled);
                        return ptr::null_mut();
                    }
                    let screen_pt: NsPoint = unsafe { msg_send![class!(NSEvent), mouseLocation] };
                    let top_win: isize = unsafe {
                        msg_send![class!(NSWindow), windowNumberAtPoint: screen_pt, belowWindowWithWindowNumber: 0_isize]
                    };
                    if let Some(entry) = self
                        .entries
                        .iter()
                        .find(|e| e.target.get().window_number == top_win)
                    {
                        let _ = entry.tx.unbounded_send(MacGestureEvent::MagnifyCancelled);
                        return ptr::null_mut();
                    }
                }
                ev.as_ptr()
            }
            NSEVENT_TYPE_ROTATE => {
                let rotation: f32 = unsafe { msg_send![ev_ref, rotation] };
                if (phase & NSEVENT_PHASE_BEGAN) != 0 {
                    let Some(id) = self.hit_test_cursor() else {
                        self.rotate_owner = None;
                        return ev.as_ptr();
                    };
                    self.rotate_owner = Some(id);
                    self.send_to(
                        id,
                        MacGestureEvent::Rotate {
                            phase: GesturePhase::Began,
                            delta: rotation,
                        },
                    );
                    return ptr::null_mut();
                }
                let Some(owner) = self.rotate_owner else {
                    if (phase & NSEVENT_PHASE_CHANGED) != 0
                        && let Some(id) = self.hit_test_cursor()
                    {
                        self.rotate_owner = Some(id);
                        self.send_to(
                            id,
                            MacGestureEvent::Rotate {
                                phase: GesturePhase::Began,
                                delta: rotation,
                            },
                        );
                        return ptr::null_mut();
                    }
                    return ev.as_ptr();
                };
                if (phase & (NSEVENT_PHASE_ENDED | NSEVENT_PHASE_CANCELLED)) != 0 {
                    self.rotate_owner = None;
                    let proto_phase = if (phase & NSEVENT_PHASE_CANCELLED) != 0 {
                        GesturePhase::Cancelled
                    } else {
                        GesturePhase::Ended
                    };
                    self.send_to(
                        owner,
                        MacGestureEvent::Rotate {
                            phase: proto_phase,
                            delta: rotation,
                        },
                    );
                    return ptr::null_mut();
                }
                if (phase & (NSEVENT_PHASE_CHANGED | NSEVENT_PHASE_STATIONARY)) != 0
                    && rotation != 0.0
                {
                    self.send_to(
                        owner,
                        MacGestureEvent::Rotate {
                            phase: GesturePhase::Changed,
                            delta: rotation,
                        },
                    );
                }
                ptr::null_mut()
            }
            NSEVENT_TYPE_SMART_MAGNIFY => {
                if let Some(id) = self.hit_test_cursor() {
                    self.send_to(id, MacGestureEvent::SmartZoom);
                    return ptr::null_mut();
                }
                ev.as_ptr()
            }
            NSEVENT_TYPE_SWIPE => {
                let dx: f64 = unsafe { msg_send![ev_ref, deltaX] };
                if dx != 0.0
                    && let Some(id) = self.hit_test_cursor()
                {
                    self.send_to(
                        id,
                        MacGestureEvent::Swipe {
                            delta: -(dx as f32),
                        },
                    );
                    return ptr::null_mut();
                }
                ev.as_ptr()
            }
            _ => ev.as_ptr(),
        }
    }
}

fn window_point_from_screen(win_num: isize, screen_pt: NsPoint) -> Option<Point<gpui::Pixels>> {
    unsafe {
        let app: *mut AnyObject = msg_send![class!(NSApplication), sharedApplication];
        if app.is_null() {
            return None;
        }
        let ns_win: *mut AnyObject = msg_send![&*app, windowWithWindowNumber: win_num];
        if ns_win.is_null() {
            return None;
        }
        let win_pt: NsPoint = msg_send![&*ns_win, convertPointFromScreen: screen_pt];
        let content_view: *mut AnyObject = msg_send![&*ns_win, contentView];
        if content_view.is_null() {
            return None;
        }
        let view_pt: NsPoint =
            msg_send![&*content_view, convertPoint: win_pt, fromView: None::<&AnyObject>];
        let flipped: bool = msg_send![&*content_view, isFlipped];
        let y = if flipped {
            view_pt.y
        } else {
            let bounds: NsRect = msg_send![&*content_view, bounds];
            bounds.size.height - view_pt.y
        };
        Some(Point {
            x: px(view_pt.x as f32),
            y: px(y as f32),
        })
    }
}

fn expose_layer_18_active() -> bool {
    unsafe {
        let arr = CGWindowListCopyWindowInfo(K_CG_WINDOW_LIST_OPTION_ON_SCREEN_ONLY, 0);
        if arr.is_null() {
            return false;
        }
        let count = CFArrayGetCount(arr);
        let mut found = false;
        for idx in 0..count {
            let dict: CFDictionaryRef = CFArrayGetValueAtIndex(arr, idx).cast();
            if dict.is_null() {
                continue;
            }
            let val = CFDictionaryGetValue(dict, kCGWindowLayer.cast());
            if !val.is_null() && CFGetTypeID(val) == CFNumberGetTypeID() {
                let mut layer = 0i32;
                if CFNumberGetValue(
                    val.cast(),
                    CF_NUMBER_SINT32_TYPE,
                    (&mut layer as *mut i32).cast(),
                ) && layer == 18
                {
                    found = true;
                    break;
                }
            }
        }
        CFRelease(arr.cast());
        found
    }
}

fn install_local_monitor() -> Option<MonitorHandle> {
    let mask = (1u64 << NSEVENT_TYPE_ROTATE)
        | (1u64 << NSEVENT_TYPE_SCROLL_WHEEL)
        | (1u64 << NSEVENT_TYPE_MAGNIFY)
        | (1u64 << NSEVENT_TYPE_SWIPE)
        | (1u64 << NSEVENT_TYPE_SMART_MAGNIFY);
    let block = RcBlock::new(|ev: NonNull<AnyObject>| {
        COORDINATOR.with(|cell| {
            if let Ok(mut coord) = cell.try_borrow_mut() {
                coord.handle_ns_event(ev)
            } else {
                ev.as_ptr()
            }
        })
    });
    let monitor: Option<Retained<AnyObject>> = unsafe {
        msg_send![
            class!(NSEvent),
            addLocalMonitorForEventsMatchingMask: mask,
            handler: &*block
        ]
    };
    monitor.map(|monitor| MonitorHandle {
        monitor,
        _block: block,
    })
}

fn install_dock_tap() -> Option<InstalledTap> {
    removent_input::origin::prepare();
    let mask = (1u64 << CGS_EVENT_GESTURE) | (1u64 << CGS_EVENT_DOCK_CONTROL);
    let raw = unsafe {
        CGEventTapCreate(
            K_CG_SESSION_EVENT_TAP,
            K_CG_HEAD_INSERT_EVENT_TAP,
            K_CG_EVENT_TAP_OPTION_DEFAULT,
            mask,
            dock_tap_callback,
            ptr::null_mut(),
        )
    };
    if raw.is_null() {
        return None;
    }
    let port = unsafe { CFMachPort::wrap_under_create_rule(raw) };
    let Ok(source) = port.create_runloop_source(0) else {
        unsafe { CFMachPortInvalidate(port.as_concrete_TypeRef()) };
        return None;
    };
    CFRunLoop::get_main().add_source(&source, unsafe { kCFRunLoopCommonModes });
    unsafe { CGEventTapEnable(raw, true) };
    Some(InstalledTap { port, source })
}

unsafe extern "C" fn dock_tap_callback(
    _proxy: *mut c_void,
    event_type: u32,
    event: *mut c_void,
    _user_info: *mut c_void,
) -> *mut c_void {
    if event.is_null() {
        return event;
    }
    let raw = unsafe {
        DockRawEvent {
            event_type,
            source_pid: CGEventGetIntegerValueField(event, FIELD_SOURCE_PID),
            source_user_data: CGEventGetIntegerValueField(event, FIELD_SOURCE_USER_DATA),
            hid_type: CGEventGetIntegerValueField(event, FIELD_GESTURE_HID_TYPE),
            motion: CGEventGetIntegerValueField(event, FIELD_SWIPE_MOTION),
            progress: CGEventGetDoubleValueField(event, FIELD_SWIPE_PROGRESS),
            phase: CGEventGetIntegerValueField(event, FIELD_GESTURE_PHASE),
            timestamp_ns: CGEventGetTimestamp(event),
        }
    };
    let suppress = COORDINATOR.with(|cell| {
        let Ok(mut coord) = cell.try_borrow_mut() else {
            return false;
        };
        let coord_ref = &mut *coord;
        let action = coord_ref.dock_machine.process(
            &raw,
            || hit_test_entries(&coord_ref.entries),
            expose_layer_18_active,
        );
        if action.reenable_tap
            && let Some(tap) = &coord_ref.dock_tap
        {
            unsafe { CGEventTapEnable(tap.port.as_concrete_TypeRef(), true) };
        }
        if let (Some(id), Some(ev)) = (action.target_id, action.event)
            && let Some(entry) = coord_ref.entries.iter().find(|e| e.id == id)
        {
            let _ = entry.tx.unbounded_send(ev);
        }
        action.suppress
    });
    if suppress { ptr::null_mut() } else { event }
}

fn hit_test_entries(entries: &[ViewerEntry]) -> Option<u64> {
    let screen_pt: NsPoint = unsafe { msg_send![class!(NSEvent), mouseLocation] };
    let top_win: isize = unsafe {
        msg_send![class!(NSWindow), windowNumberAtPoint: screen_pt, belowWindowWithWindowNumber: 0_isize]
    };
    if top_win <= 0 {
        return None;
    }
    let entry = entries
        .iter()
        .find(|e| e.target.get().window_number == top_win)?;
    let gpui_pt = window_point_from_screen(top_win, screen_pt)?;
    entry
        .target
        .get()
        .contains_remote_point(gpui_pt)
        .then_some(entry.id)
}
