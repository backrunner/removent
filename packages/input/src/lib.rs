//! Native keyboard/mouse injection, clipboard, and display geometry.

#[cfg(target_os = "android")]
pub mod android;
#[cfg(target_vendor = "apple")]
pub mod clipboard;
#[cfg(target_os = "android")]
#[path = "android/clipboard.rs"]
pub mod clipboard;
#[cfg(not(any(target_vendor = "apple", target_os = "android")))]
#[path = "portable/clipboard.rs"]
pub mod clipboard;
pub mod display;
#[cfg(target_vendor = "apple")]
pub mod gesture;
#[cfg(target_os = "android")]
#[path = "android/gesture.rs"]
pub mod gesture;
#[cfg(not(any(target_vendor = "apple", target_os = "android")))]
#[path = "portable/gesture.rs"]
pub mod gesture;
#[cfg(target_vendor = "apple")]
pub mod keyboard;
#[cfg(target_os = "android")]
#[path = "android/keyboard.rs"]
pub mod keyboard;
#[cfg(not(any(target_vendor = "apple", target_os = "android")))]
#[path = "portable/keyboard.rs"]
pub mod keyboard;
#[cfg(target_vendor = "apple")]
pub mod mouse;
#[cfg(target_os = "android")]
#[path = "android/mouse.rs"]
pub mod mouse;
#[cfg(not(any(target_vendor = "apple", target_os = "android")))]
#[path = "portable/mouse.rs"]
pub mod mouse;
#[cfg(target_vendor = "apple")]
pub mod origin;
#[cfg(not(any(target_vendor = "apple", target_os = "android")))]
mod portable;

pub use clipboard::{ClipboardError, change_count, read, read_text, write_text};
pub use display::DisplayGeometry;
pub use keyboard::{UNICODE_ONLY_VK, build_key, inject_key, inject_scroll_pixels, modifier_of_vk};
pub use mouse::inject_mouse;

/// Accessibility (TCC) preflight: whether this process is trusted to post
/// CGEvents. Never prompts; intended for logging a warning when a session
/// starts without the permission (injection would fail silently otherwise).
#[cfg(target_os = "macos")]
pub fn accessibility_trusted() -> bool {
    // SAFETY: a NULL options dictionary is documented as "check only, no prompt".
    unsafe { AXIsProcessTrustedWithOptions(std::ptr::null()) }
}

#[cfg(target_os = "macos")]
#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    fn AXIsProcessTrustedWithOptions(options: *const std::ffi::c_void) -> bool;
}

#[cfg(target_os = "android")]
pub fn accessibility_trusted() -> bool {
    android::accessibility_trusted()
}

#[cfg(not(any(target_os = "macos", target_os = "android")))]
pub fn accessibility_trusted() -> bool {
    portable::available()
}

/// Call at host process startup, before display APIs or windows are created.
/// Capture geometry must use physical pixels even on scaled Windows desktops.
#[cfg(windows)]
pub fn initialize_host_dpi() {
    // An existing manifest/toolkit DPI policy cannot be changed and is retained.
    let _ = enigo::set_dpi_awareness();
}

use removent_proto::DisplayInfo as ProtoDisplay;

#[derive(Debug, thiserror::Error)]
pub enum InputError {
    #[error("injection failed: {0}")]
    Injection(String),
    #[error("clipboard: {0}")]
    Clipboard(#[from] ClipboardError),
}

/// Current display list (protocol DisplayListUpdate payload).
pub fn display_list() -> Vec<ProtoDisplay> {
    DisplayGeometry::all()
        .into_iter()
        .map(|g| ProtoDisplay {
            id: u64::from(g.id),
            w_px: g.width_px as u32,
            h_px: g.height_px as u32,
            scale: g.scale as f32,
            dpi: (96.0 * g.scale) as u32,
            is_main: g.is_main,
        })
        .collect()
}
