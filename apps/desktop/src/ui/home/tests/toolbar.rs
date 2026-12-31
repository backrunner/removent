use super::*;

#[gpui::test]
fn sharing_indicator_and_notices_are_independent(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_component::init(cx);
        cx.bind_keys([gpui::KeyBinding::new("escape", HomeEscape, Some("Home"))]);
    });
    let directory = tempfile::tempdir().unwrap();
    let (commands, _rx) = tokio::sync::mpsc::channel(1);
    let engine = Engine::for_ui_test(
        removent_core::DataPaths {
            root: directory.path().into(),
        },
        commands,
    );
    use removent_core::ipc::IpcRequest;
    let mut requests = engine.capture_daemon_requests();
    let mut home = None;
    let (_, cx) = cx.add_window_view(|window, cx| {
        let view = cx.new(|cx| HomeView::new(engine, window, cx));
        view.update(cx, |v, _| {
            v.settings_open = true;
            v.settings_section = 1;
            v.host_on = true;
            v.daemon_online = true;
            v.daemon_perms = Some((true, true));
        });
        home = Some(view.clone());
        gpui_component::Root::new(AnyView::from(view), window, cx)
    });
    let view = home.unwrap();
    cx.simulate_resize(gpui::size(px(860.), px(600.)));
    cx.run_until_parked();
    let chip = cx.debug_bounds("sharing-indicator").unwrap();
    assert!(chip.right() < cx.debug_bounds("title-add-connection").unwrap().left());
    assert!(cx.debug_bounds("sharing-panel").is_none());
    assert!(cx.debug_bounds("status-notice").is_none());
    cx.simulate_mouse_move(chip.center(), None, Default::default());
    cx.simulate_click(chip.center(), Default::default());
    cx.run_until_parked();
    let panel = cx.debug_bounds("sharing-panel").unwrap();
    assert!(panel.top() >= chip.bottom() && panel.right() <= px(860.) && panel.bottom() < px(600.));
    assert_eq!(cx.debug_bounds("sharing-indicator"), Some(chip));
    assert!(
        cx.debug_bounds("permission-granted-screen-capture")
            .is_some()
    );
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(cx.debug_bounds("sharing-panel").is_none());
    cx.update(|_, cx| {
        let state = view.read(cx);
        assert!(state.settings_open && state.host_on);
        assert_eq!(state.settings_section, 1);
    });
    assert!(matches!(requests.try_recv(), Ok(IpcRequest::Status)));
    assert!(requests.try_recv().is_err());

    cx.simulate_click(chip.center(), Default::default());
    cx.run_until_parked();
    assert!(matches!(requests.try_recv(), Ok(IpcRequest::Status)));
    let switch = cx.debug_bounds("sharing-switch").unwrap();
    assert!(switch.right() < panel.right());
    cx.simulate_click(switch.center(), Default::default());
    cx.run_until_parked();
    assert!(matches!(
        requests.try_recv(),
        Ok(IpcRequest::SetEnabled { on: false })
    ));
    cx.update(|_, cx| assert!(view.read(cx).host_on, "wait for daemon confirmation"));
    cx.simulate_click(gpui::point(px(240.), px(560.)), Default::default());
    cx.run_until_parked();
    assert!(cx.debug_bounds("sharing-panel").is_none());
    view.update_in(cx, |v, window, cx| {
        v.set_status("Saved", StatusTone::Ok);
        v.handle_event(UiEvent::HostStateChanged(false), window, cx);
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("status-notice").is_some());
    cx.executor().advance_clock(Duration::from_secs(3));
    view.update_in(cx, |v, _, cx| {
        v.set_status("Saved", StatusTone::Ok);
        cx.notify();
    });
    cx.run_until_parked();
    cx.executor().advance_clock(Duration::from_secs(2));
    cx.run_until_parked();
    assert!(cx.debug_bounds("status-notice").is_some());
    cx.executor().advance_clock(Duration::from_secs(3));
    cx.run_until_parked();
    assert!(cx.debug_bounds("status-notice").is_none());
    view.update_in(cx, |v, window, cx| {
        v.set_status("Synthetic error", StatusTone::Err);
        v.save_warning = Some("Check credentials".into());
        v.handle_event(UiEvent::DaemonOnline(false), window, cx);
    });
    cx.run_until_parked();
    cx.executor().advance_clock(Duration::from_secs(5));
    cx.run_until_parked();
    for id in ["dismiss-status-notice", "dismiss-save-warning"] {
        let button = cx.debug_bounds(id).unwrap();
        cx.simulate_click(button.center(), Default::default());
        cx.run_until_parked();
        assert!(cx.debug_bounds(id).is_none());
    }
    assert!(cx.debug_bounds("sharing-indicator").is_some());
}

#[cfg(target_os = "macos")]
#[gpui::test]
fn mac_toolbar_and_menu_keep_navigation_and_editor_state(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_component::init(cx);
        bind_commands(cx);
    });
    let directory = tempfile::tempdir().unwrap();
    let (commands, _rx) = tokio::sync::mpsc::channel(1);
    let engine = Engine::for_ui_test(
        removent_core::DataPaths {
            root: directory.path().into(),
        },
        commands,
    );
    engine.set_startup_settings_for_test(crate::engine::StartupSettings {
        busy: true,
        ..Default::default()
    });
    let mut home = None;
    let (_, cx) = cx.add_window_view(|window, cx| {
        let view = cx.new(|cx| HomeView::new(engine, window, cx));
        home = Some(view.clone());
        gpui_component::Root::new(AnyView::from(view), window, cx)
    });
    let view = home.unwrap();
    for width in [1040., 860.] {
        cx.simulate_resize(gpui::size(px(width), px(600.)));
        cx.run_until_parked();
        let bar = cx.debug_bounds("sidebar-toolbar").unwrap();
        let sidebar = cx.debug_bounds("device-sidebar").unwrap();
        assert_eq!(bar.right(), sidebar.right());
        assert_eq!(bar.bottom(), sidebar.top());
        let toggle = cx.debug_bounds("toggle-sidebar").unwrap();
        assert!(toggle.left() >= px(88.) && toggle.right() <= bar.right());
    }
    let toggle = cx.debug_bounds("toggle-sidebar").unwrap();
    cx.simulate_click(toggle.center(), Default::default());
    cx.run_until_parked();
    assert!(cx.debug_bounds("device-sidebar").is_none());
    assert!(cx.debug_bounds("toggle-sidebar").unwrap().left() >= px(88.));
    cx.update(|window, cx| {
        let menus = cx.get_menus().unwrap();
        let gpui::OwnedMenuItem::Action { action, .. } = &menus[0].items[0] else {
            panic!("Settings command missing")
        };
        window.dispatch_action(action.boxed_clone(), cx);
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("settings-sidebar").is_some());
    assert_eq!(
        cx.debug_bounds("sidebar-toolbar").unwrap().right(),
        cx.debug_bounds("settings-sidebar").unwrap().right()
    );
    assert!(cx.debug_bounds("settings-back").unwrap().bottom() <= px(HOME_TOOLBAR_HEIGHT));
    let security = cx.debug_bounds("settings-nav-2").unwrap();
    cx.simulate_click(security.center(), Default::default());
    cx.run_until_parked();
    view.update_in(cx, |v, window, cx| {
        v.auth_password_pending = true;
        v.auth_password_input
            .update(cx, |input, cx| input.set_value("draft", window, cx));
        cx.notify();
    });
    cx.simulate_keystrokes("ctrl-cmd-s");
    cx.run_until_parked();
    assert!(cx.debug_bounds("settings-sidebar").is_none());
    cx.simulate_keystrokes("cmd-,");
    cx.run_until_parked();
    assert!(cx.debug_bounds("settings-sidebar").is_some());
    cx.update(|_, cx| {
        let state = view.read(cx);
        assert_eq!(state.settings_section, 2);
        assert!(state.auth_password_pending);
        assert_eq!(state.auth_password_input.read(cx).value().as_ref(), "draft");
    });
    cx.simulate_keystrokes("cmd-[");
    cx.run_until_parked();
    assert!(cx.debug_bounds("device-sidebar").is_some());
    cx.simulate_keystrokes("ctrl-cmd-s cmd-f");
    cx.run_until_parked();
    assert!(cx.debug_bounds("device-sidebar").is_some());
    cx.update(|window, cx| {
        assert!(
            view.read(cx)
                .search_input
                .focus_handle(cx)
                .is_focused(window)
        )
    });
}
