//! Home main window: device list + detail panel + pairing/admission dialogs + settings
//! (ui-design §4.1/§4.3/§4.4).
//!
//! Interaction flow: browse/search → single-click to select and view details
//! (double-click connects directly) → session window.
//! Layered surfaces, section navigation, and consistent responsive form controls.

use crate::engine::{Engine, UiEvent};
use crate::permissions::PermissionKind;
use crate::theme;
use crate::ui::connection::{ConnectionDialog, ConnectionDialogEvent};
use crate::ui::motion;
use crate::ui::viewer;
use crate::ui::widgets::*;
use crate::updater::UpdateStatus;
use gpui::{
    Animation, AnimationExt, App, Context, Div, ElementId, Entity, FocusHandle, Focusable, Render,
    Window, div, prelude::*, px, relative,
};
use gpui_component::{
    ActiveTheme, Disableable, Sizable, TitleBar,
    input::{InputEvent, InputState},
    separator::Separator as Divider,
    spinner::Spinner,
    switch::Switch,
};
use removent_client::connection::{ConnectionProtocol, ConnectionStage};
use removent_client::saved::SavedConnection;
use removent_core::{AdmissionMode, Language, Theme as ThemePref, UpdateChannel};
use rust_i18n::t;
use std::collections::BTreeMap;
use std::collections::HashSet;
use std::net::SocketAddr;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tokio::sync::oneshot;

gpui::actions!(
    home,
    [
        HomeEscape,
        HomeSettings,
        HomeConnect,
        HomeSearch,
        HomeToggleSidebar,
        HomeBack
    ]
);

pub(crate) fn bind_commands(cx: &mut App) {
    use gpui::KeyBinding;

    cx.bind_keys([
        KeyBinding::new("escape", HomeEscape, Some("Home")),
        KeyBinding::new(
            if cfg!(target_os = "macos") {
                "ctrl-cmd-s"
            } else {
                "ctrl-shift-s"
            },
            HomeToggleSidebar,
            Some("Home"),
        ),
        KeyBinding::new(
            if cfg!(target_os = "macos") {
                "cmd-["
            } else {
                "alt-left"
            },
            HomeBack,
            Some("Home"),
        ),
        KeyBinding::new(
            if cfg!(target_os = "macos") {
                "cmd-,"
            } else {
                "ctrl-,"
            },
            HomeSettings,
            Some("Home"),
        ),
        KeyBinding::new(
            if cfg!(target_os = "macos") {
                "cmd-l"
            } else {
                "ctrl-l"
            },
            HomeConnect,
            Some("Home"),
        ),
        KeyBinding::new(
            if cfg!(target_os = "macos") {
                "cmd-f"
            } else {
                "ctrl-f"
            },
            HomeSearch,
            Some("Home"),
        ),
    ]);
    #[cfg(target_os = "macos")]
    app_menu::init(cx);
}

// Sidebar headings, search, cards, and unselected item content share a grid.
// Reserve the 1px focus/selection border in every interaction state.
const SIDEBAR_INSET: f32 = 16.;
// Row surfaces extend beyond the content grid without moving content on selection.
const SIDEBAR_ROW_INSET: f32 = 8.;

#[derive(Clone)]
struct DeviceRow {
    name: String,
    addr: SocketAddr,
    hosts: Vec<String>,
    protocol: ConnectionProtocol,
}

/// Sidebar selection: a discovered device, a saved bookmark, or None (this Mac).
#[derive(Clone, PartialEq)]
enum Selection {
    Device(String),
    Saved(String),
}

#[derive(Clone, Copy)]
enum StatusTone {
    Info,
    HostTransition,
    Ok,
    Warn,
    Err,
}

struct PendingAdmission {
    request_id: u64,
    peer_name: String,
    peer_fp_short: String,
}

enum PinDialog {
    /// Controlled side: display the PIN for the peer to enter.
    Display(String),
    /// Controlling side: enter the PIN shown on the peer's screen.
    Entry(oneshot::Sender<crate::engine::AuthenticationAnswer>),
    Trust {
        destination: String,
        relay: bool,
        tx: oneshot::Sender<bool>,
    },
}

enum AuthenticationFormError {
    InvalidPassword,
    Save(String),
}

pub struct HomeView {
    engine: Engine,
    _subscriptions: Vec<gpui::Subscription>,
    devices: BTreeMap<String, DeviceRow>,
    /// Saved connection bookmarks (connections.json), refreshed on save/remove.
    saved: Vec<SavedConnection>,
    selected: Option<Selection>,
    status: Option<status::Notice>,
    sharing_open: bool,
    save_warning: Option<String>,
    host_on: bool,
    daemon_online: bool,
    /// daemon-reported TCC permissions (screen_recording, accessibility); None until
    /// the first StatusReport arrives.
    daemon_perms: Option<(bool, bool)>,
    daemon_power: Option<(bool, bool, Option<String>)>,
    #[cfg(target_os = "macos")]
    startup_error: Option<String>,
    #[cfg(target_os = "macos")]
    startup_details_open: bool,
    #[cfg(target_os = "macos")]
    inactive_since: Option<std::time::Instant>,
    /// Controlling in progress: waiting for SessionReady to open the viewer (stores the peer name).
    connecting: Option<String>,
    connection_stage: ConnectionStage,
    cancelled_generation: Option<usize>,
    /// Short-fingerprint cache of trusted devices: the render hot path must not hit disk;
    /// refreshed on pairing completion / settings save.
    trusted: HashSet<String>,
    admission: Option<PendingAdmission>,
    pin_dialog: Option<PinDialog>,
    /// Bumped every time a dialog opens: folded into the animation element id so the entry
    /// transition replays on each open (animation state is keyed by id and may survive remount).
    dialog_seq: u64,
    pin_input: Entity<InputState>,
    auth_username_input: Entity<InputState>,
    auth_mode: removent_core::AuthenticationMode,
    remember_auth: bool,
    auth_password_input: Entity<InputState>,
    otp_qr: Option<qrcode::QrCode>,
    otp_secret_visible: bool,
    otp_setup_error: bool,
    auth_password_pending: bool,
    auth_password_error: Option<AuthenticationFormError>,
    search_input: Entity<InputState>,
    connection_dialog: Option<Entity<ConnectionDialog>>,
    connection_subscription: Option<gpui::Subscription>,
    connection_save_task: Option<gpui::Task<()>>,
    sidebar_hidden: bool,
    settings_open: bool,
    settings_section: usize,
    device_name_input: Entity<InputState>,
    vnc_password_input: Entity<InputState>,
    /// Auto-update state machine snapshot (engine → UiEvent::UpdateStatus).
    update_status: UpdateStatus,
    cloud_sync_status: serde_json::Value,
    my_fp_short: String,
    focus: FocusHandle,
    /// Liveness flag for the ui-event-bridge thread: cleared on drop so the thread can
    /// exit even when the engine (the channel sender) outlives this window.
    bridge_alive: Arc<AtomicBool>,
}

/// Grouped PIN display: 6 digits → "123 456".
fn group_pin(pin: &str) -> String {
    if pin.len() == 12 && pin.is_ascii() {
        format!("{} {}", &pin[..6], &pin[6..])
    } else if pin.len() == 6 && pin.is_ascii() {
        format!("{} {}", &pin[..3], &pin[3..])
    } else {
        pin.to_string()
    }
}

/// Consistent device glyph; names carry identity instead of decorative avatars.
fn icon_tile(name: &'static str, size: f32, tone: gpui::Hsla) -> Div {
    div()
        .w(px(size))
        .h(px(size))
        .rounded(px(size * 0.3))
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_center()
        .bg(tone.opacity(0.12))
        .border_1()
        .border_color(tone.opacity(0.2))
        .child(icon(name).size(px(size * 0.55)).text_color(tone))
}

fn device_glyph(size: f32, colors: &gpui_component::ThemeColor) -> Div {
    icon_tile("monitor", size, colors.accent)
}

/// Each device source has its own heading and filtered result count.
fn list_group_label(text: String, count: usize, cx: &App) -> Div {
    div()
        .px(px(SIDEBAR_ROW_INSET))
        .pt_3()
        .pb_1()
        .flex()
        .items_center()
        .justify_between()
        .flex_shrink_0()
        .text_size(px(11.))
        .font_weight(gpui::FontWeight::MEDIUM)
        .text_color(cx.theme().muted_foreground)
        .child(text)
        .child(
            div()
                .h(px(24.))
                .min_w(px(24.))
                .when(count < 10, |el| el.w(px(24.)))
                .when(count >= 10, |el| el.px(px(6.)))
                .flex_shrink_0()
                .flex()
                .items_center()
                .justify_center()
                .line_height(px(14.))
                .rounded_full()
                .bg(cx.theme().muted_foreground.opacity(0.10))
                .child(count.to_string()),
        )
}

/// A single line that remeasures when its flex allocation changes. GPUI's
/// nowrap text can retain its intrinsic measurement and get clipped instead of
/// ellipsized; a one-line clamp keeps the available width in the layout key.
fn sidebar_line() -> Div {
    div()
        .w_full()
        .min_w_0()
        .whitespace_normal()
        .text_ellipsis()
        .line_clamp(1)
}

/// Protocol and address stay separate while sharing the available row width.
fn sidebar_labels(width: f32, title: String, protocol: &str, address: String, cx: &App) -> Div {
    div()
        .w(px(width))
        .flex_shrink_0()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(2.))
        .child(
            sidebar_line()
                .w(px(width))
                .text_size(px(13.))
                .line_height(px(16.))
                .font_weight(gpui::FontWeight::MEDIUM)
                .child(title),
        )
        .child(
            div()
                .w_full()
                .min_w_0()
                .flex()
                .items_center()
                .gap(px(6.))
                .child(sidebar_tag(protocol.to_string(), false, cx))
                .child(
                    sidebar_line()
                        .flex_1()
                        .text_size(px(11.))
                        .line_height(px(14.))
                        .text_color(cx.theme().muted_foreground)
                        .child(address),
                ),
        )
}

fn status_tag(text: String, tone: gpui::Hsla) -> Div {
    div()
        .flex()
        .items_center()
        .flex_shrink_0()
        .rounded_full()
        .h(px(22.))
        .px_2()
        .text_size(px(11.))
        .line_height(px(16.))
        .font_weight(gpui::FontWeight::MEDIUM)
        .text_color(tone)
        .bg(tone.opacity(0.09))
        .child(text)
}

/// Compact labels for device types and protocol names.
fn sidebar_tag(text: String, active: bool, cx: &App) -> Div {
    let colors = cx.theme().colors;
    div()
        .flex_shrink_0()
        .px(px(6.))
        .h(px(18.))
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .text_size(px(10.))
        .line_height(px(14.))
        .text_color(if active {
            colors.success
        } else {
            colors.muted_foreground
        })
        .bg(if active {
            colors.success.opacity(0.12)
        } else {
            colors.secondary_hover
        })
        .child(text)
}

/// Bookmark glyph keyed by protocol, matching the connection dialog picker.
fn saved_glyph(
    protocol: ConnectionProtocol,
    size: f32,
    colors: &gpui_component::ThemeColor,
) -> Div {
    let name = match protocol {
        ConnectionProtocol::Removent => "remote",
        ConnectionProtocol::Vnc => "monitor",
        ConnectionProtocol::Rdp => "windows",
    };
    icon_tile(name, size, protocol_color(protocol, colors))
}

impl Drop for HomeView {
    fn drop(&mut self) {
        self.bridge_alive.store(false, Ordering::Relaxed);
    }
}

/// Centered modal overlay (scrim background + click interception, preventing clicks from
/// falling through to controls beneath the dialog).
///
/// Entry transition: the scrim fades in while the card slides down into place. `seq` must
/// change on every open — animation state is keyed by element id and may survive a remount,
/// so a fixed id would skip the transition when a dialog is reopened.
fn modal_overlay(id: &'static str, seq: u64, card: Div, cx: &App) -> impl IntoElement {
    let fade = motion::modal_enter();
    let slide = fade.clone();
    div()
        .id(ElementId::Name(id.into()))
        .absolute()
        .inset_0()
        .bg(theme::scrim(cx.theme().is_dark()))
        .flex()
        .items_center()
        .justify_center()
        // Empty handlers for input interception only: prevents clicks and scrolls from
        // falling through to the layer below while a dialog is open (double-clicking a
        // device row, flipping a switch, scrolling the settings page).
        .on_mouse_down(gpui::MouseButton::Left, |_, _, _| {})
        .on_mouse_down(gpui::MouseButton::Right, |_, _, _| {})
        .on_mouse_down(gpui::MouseButton::Middle, |_, _, _| {})
        .on_scroll_wheel(|_, _, _| {})
        .child(card.with_animation(
            ElementId::NamedInteger(format!("{id}-slide").into(), seq),
            slide,
            |this, delta| this.mt(px(-8.) + delta * px(8.)),
        ))
        .with_animation(
            ElementId::NamedInteger(format!("{id}-fade").into(), seq),
            fade,
            |this, delta| this.opacity(delta),
        )
}

/// Apply the theme per settings (including the token overlay).
pub fn apply_theme_pref(pref: ThemePref, window: &mut Window, cx: &mut gpui::App) {
    use gpui_component::theme::{Theme, ThemeMode};
    let dark = match pref {
        ThemePref::Dark => true,
        ThemePref::Light => false,
        ThemePref::System => matches!(
            window.appearance(),
            gpui::WindowAppearance::Dark | gpui::WindowAppearance::VibrantDark
        ),
    };
    Theme::change(
        if dark {
            ThemeMode::Dark
        } else {
            ThemeMode::Light
        },
        Some(window),
        cx,
    );
    theme::apply(dark, cx);
}

mod actions;
mod admission;
#[cfg(target_os = "macos")]
pub(crate) mod app_menu;
mod cloud_sync;
mod connections;
mod details;
mod dialogs;
mod events;
mod lifecycle;
mod preferences;
mod render;
mod settings;
mod sidebar;
mod status;
#[cfg(test)]
mod tests;
mod timestamps;
mod toolbar;
#[cfg(target_os = "macos")]
pub use toolbar::HOME_TOOLBAR_HEIGHT;
mod updates;
mod wake;
