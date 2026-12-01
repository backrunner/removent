//! Marks our synthetic events so the host's local-input monitor cannot feed back.
use core_graphics::event::{CGEvent, EventField};
use std::ffi::c_void;
use std::sync::OnceLock;

const FIELD_SOURCE_UNIX_PROCESS_ID: u32 = 41;
const FIELD_SOURCE_USER_DATA: u32 = 42;

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGEventGetIntegerValueField(event: *const c_void, field: u32) -> i64;
    fn CGEventSetIntegerValueField(event: *mut c_void, field: u32, value: i64);
}

fn marker() -> i64 {
    static MARKER: OnceLock<i64> = OnceLock::new();
    *MARKER.get_or_init(|| rand::random::<i64>() | 1)
}

/// Initialize before installing an event-tap callback, keeping OS entropy
/// access off the event-delivery path.
pub fn prepare() {
    let _ = marker();
}

pub fn mark(event: &CGEvent) {
    event.set_integer_value_field(EventField::EVENT_SOURCE_USER_DATA, marker());
}

/// Marks a raw `CGEventRef` with this process's origin token.
///
/// # Safety
/// `event` must be null or a valid `CGEventRef`.
pub unsafe fn mark_raw(event: *mut c_void) {
    if !event.is_null() {
        unsafe { CGEventSetIntegerValueField(event, FIELD_SOURCE_USER_DATA, marker()) };
    }
}

/// An origin hint, not an authentication mechanism. Other local automation is
/// treated as local input too; only this process's marked events are excluded.
pub fn is_our_event(event: &CGEvent) -> bool {
    is_our_source(
        event.get_integer_value_field(EventField::EVENT_SOURCE_USER_DATA),
        event.get_integer_value_field(EventField::EVENT_SOURCE_UNIX_PROCESS_ID),
    )
}

/// Checks whether a raw `CGEventRef` carries this process's origin token and PID.
///
/// # Safety
/// `event` must be null or a valid `CGEventRef`.
pub unsafe fn is_our_raw(event: *const c_void) -> bool {
    if event.is_null() {
        return false;
    }
    let user_data = unsafe { CGEventGetIntegerValueField(event, FIELD_SOURCE_USER_DATA) };
    let pid = unsafe { CGEventGetIntegerValueField(event, FIELD_SOURCE_UNIX_PROCESS_ID) };
    is_our_source(user_data, pid)
}

pub fn is_our_source(user_data: i64, process_id: i64) -> bool {
    user_data == marker() && process_id == i64::from(std::process::id())
}
