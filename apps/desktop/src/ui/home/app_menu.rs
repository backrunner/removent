//! macOS menu bar. Keep local shortcuts scoped to the home window so the
//! session viewer can still forward key combinations to the remote computer.
use super::*;
use gpui::{KeyBinding, Menu, MenuItem, SystemMenuType};
use gpui_component::input;

gpui::actions!(
    home,
    [
        Hide,
        HideOthers,
        ShowAll,
        Quit,
        CloseWindow,
        Minimize,
        Zoom,
        FullScreen
    ]
);

pub(crate) fn init(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("cmd-h", Hide, Some("Home")),
        KeyBinding::new("cmd-alt-h", HideOthers, Some("Home")),
        KeyBinding::new("cmd-q", Quit, Some("Home")),
        KeyBinding::new("cmd-w", CloseWindow, Some("Home")),
        KeyBinding::new("cmd-m", Minimize, Some("Home")),
        KeyBinding::new("ctrl-cmd-f", FullScreen, Some("Home")),
    ]);
    update_labels(cx);
}

pub(super) fn update_labels(cx: &App) {
    cx.set_menus([
        Menu::new("Removent").items([
            MenuItem::action(t!("menu.settings").to_string(), HomeSettings),
            MenuItem::separator(),
            MenuItem::os_submenu(t!("menu.services").to_string(), SystemMenuType::Services),
            MenuItem::separator(),
            MenuItem::action(t!("menu.hide").to_string(), Hide),
            MenuItem::action(t!("menu.hide_others").to_string(), HideOthers),
            MenuItem::action(t!("menu.show_all").to_string(), ShowAll),
            MenuItem::separator(),
            MenuItem::action(t!("menu.quit").to_string(), Quit),
        ]),
        Menu::new(t!("menu.file").to_string()).items([
            MenuItem::action(t!("menu.add_connection").to_string(), HomeConnect),
            MenuItem::separator(),
            MenuItem::action(t!("viewer.close_window").to_string(), CloseWindow),
        ]),
        Menu::new(t!("action.edit").to_string()).items([
            MenuItem::action(t!("menu.undo").to_string(), input::Undo),
            MenuItem::action(t!("menu.redo").to_string(), input::Redo),
            MenuItem::separator(),
            MenuItem::action(t!("menu.cut").to_string(), input::Cut),
            MenuItem::action(t!("menu.copy").to_string(), input::Copy),
            MenuItem::action(t!("menu.paste").to_string(), input::Paste),
            MenuItem::action(t!("menu.select_all").to_string(), input::SelectAll),
            MenuItem::separator(),
            MenuItem::action(t!("menu.find_device").to_string(), HomeSearch),
        ]),
        Menu::new(t!("menu.view").to_string()).items([
            MenuItem::action(t!("settings.back_to_devices").to_string(), HomeBack),
            MenuItem::action(t!("menu.toggle_sidebar").to_string(), HomeToggleSidebar),
            MenuItem::separator(),
            MenuItem::action(t!("menu.full_screen").to_string(), FullScreen),
        ]),
        Menu::new(t!("menu.window").to_string()).items([
            MenuItem::action(t!("menu.minimize").to_string(), Minimize),
            MenuItem::action(t!("menu.zoom").to_string(), Zoom),
        ]),
    ]);
}

pub(super) fn window_commands(root: Div, overlay_open: bool) -> Div {
    root.on_action(|_: &Hide, _, cx| cx.hide())
        .on_action(|_: &HideOthers, _, cx| cx.hide_other_apps())
        .on_action(|_: &ShowAll, _, cx| cx.unhide_other_apps())
        .on_action(|_: &Quit, _, cx| cx.quit())
        .on_action(|_: &Minimize, window, _| window.minimize_window())
        .on_action(|_: &Zoom, window, _| window.zoom_window())
        .on_action(|_: &FullScreen, window, _| window.toggle_fullscreen())
        .on_action(move |_: &CloseWindow, window, cx| {
            if overlay_open {
                window.dispatch_action(Box::new(HomeEscape), cx);
            } else {
                window.remove_window();
            }
        })
}
