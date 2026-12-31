use super::*;
use crate::engine::StartupSettings;
use removent_core::system_service::SystemServiceStatus;

#[gpui::test]
fn startup_setup_blocks_duplicate_actions_and_clears_resolved_errors(cx: &mut TestAppContext) {
    cx.update(gpui_component::init);
    let directory = tempfile::tempdir().unwrap();
    let paths = removent_core::DataPaths {
        root: directory.path().into(),
    };
    let (commands, _rx) = tokio::sync::mpsc::channel(1);
    let engine = Engine::for_ui_test(paths.clone(), commands);
    engine.set_startup_settings_for_test(StartupSettings {
        busy: true,
        launch_at_login: Some(false),
        system: Some(SystemServiceStatus::default()),
        ..Default::default()
    });
    let control = engine.clone();
    let slot = Rc::new(std::cell::RefCell::new(None));
    let out = slot.clone();
    let (_, cx) = cx.add_window_view(move |window, cx| {
        let view = cx.new(|cx| HomeView::new(engine, window, cx));
        view.update(cx, |view, _| {
            view.settings_open = true;
            view.settings_section = 0;
        });
        *out.borrow_mut() = Some(view.clone());
        gpui_component::Root::new(AnyView::from(view), window, cx)
    });
    let view = slot.borrow_mut().take().unwrap();
    cx.simulate_resize(gpui::size(px(860.), px(600.)));
    for mode in [
        gpui_component::ThemeMode::Dark,
        gpui_component::ThemeMode::Light,
    ] {
        cx.update(|window, cx| gpui_component::Theme::change(mode, Some(window), cx));
        cx.run_until_parked();
        for selector in ["install-system-startup", "launch-at-login-toggle"] {
            let bounds = cx.debug_bounds(selector).unwrap();
            assert!(bounds.right() <= px(860.) && bounds.top() >= px(0.));
            cx.simulate_click(bounds.center(), Default::default());
        }
        cx.run_until_parked();
        assert!(control.startup_settings().busy);
        assert!(!paths.run_dir().join("system-startup-configured").exists());
        assert!(!paths.run_dir().join("login-startup-configured").exists());
        for (pending, upgrade, revoke, selector) in [
            (false, false, false, "recheck-system-approval"),
            (true, false, false, "refresh-system-approval"),
            (false, true, false, "refresh-system-approval"),
            (true, false, true, "refresh-system-approval"),
            (true, true, true, "refresh-system-approval"),
        ] {
            let mut system = SystemServiceStatus {
                installed: true,
                enabled: true,
                version: if upgrade {
                    "old"
                } else {
                    env!("CARGO_PKG_VERSION")
                }
                .into(),
                ..Default::default()
            };
            if revoke {
                system
                    .approved_devices
                    .push(removent_core::system_service::ApprovedDevice {
                        name: "Controller".into(),
                        fingerprint: "ab".repeat(32),
                        input: true,
                    });
            }
            control.set_startup_settings_for_test(StartupSettings {
                system: Some(system),
                approval_outdated: pending,
                ..Default::default()
            });
            cx.update(|window, cx| {
                view.update(cx, |view, cx| {
                    view.handle_event(UiEvent::StartupChanged, window, cx)
                });
            });
            cx.run_until_parked();
            let bounds = cx.debug_bounds(selector).unwrap();
            assert!(bounds.right() <= px(860.) && bounds.top() >= px(0.));
            assert!(cx.debug_bounds("language-row").unwrap().bottom() < px(568.));
            let details = cx.debug_bounds("system-approval-details").unwrap();
            assert!(details.right() <= bounds.left());
            assert!(cx.debug_bounds("system-approval-list").is_none());
            cx.simulate_click(details.center(), Default::default());
            cx.run_until_parked();
            let list = cx.debug_bounds("system-approval-list").unwrap();
            assert!(list.top() >= details.bottom() && list.right() <= px(860.));
            assert_eq!(
                cx.debug_bounds("open-security-for-pairing").is_some(),
                !pending && !upgrade
            );
            cx.simulate_click(details.center(), Default::default());
            cx.run_until_parked();
            assert!(cx.debug_bounds("system-approval-list").is_none());
            if !pending && !upgrade {
                let name_row = cx.debug_bounds("device-name-row");
                let auth = control.settings().authentication.mode;
                let security = cx.debug_bounds("open-security-for-pairing").unwrap();
                cx.simulate_click(security.center(), Default::default());
                cx.run_until_parked();
                assert!(cx.debug_bounds("authentication-picker").is_some());
                assert_eq!(control.settings().authentication.mode, auth);

                // Return while the existing snapshot is refreshing.
                let mut refreshing = control.startup_settings();
                refreshing.busy = true;
                control.set_startup_settings_for_test(refreshing);
                let general = cx.debug_bounds("settings-nav-0").unwrap();
                cx.simulate_click(general.center(), Default::default());
                cx.run_until_parked();
                assert!(cx.debug_bounds("startup-in-progress").is_some());
                assert_eq!(cx.debug_bounds("device-name-row"), name_row);
            }
        }
        control.set_startup_settings_for_test(StartupSettings {
            busy: true,
            launch_at_login: Some(false),
            system: Some(SystemServiceStatus::default()),
            ..Default::default()
        });
    }
    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            control.set_startup_settings_for_test(StartupSettings {
                error: Some("Synthetic startup failure".into()),
                ..Default::default()
            });
            view.handle_event(UiEvent::StartupChanged, window, cx);
            assert_eq!(
                view.status.as_ref().unwrap().text,
                "Synthetic startup failure"
            );
            control.set_startup_settings_for_test(StartupSettings {
                launch_at_login: Some(true),
                system: Some(SystemServiceStatus::default()),
                ..Default::default()
            });
            view.handle_event(UiEvent::StartupChanged, window, cx);
            assert!(view.status.is_none());
        })
    });
}

#[gpui::test]
fn unattended_updates_wait_for_edits_and_connections(cx: &mut TestAppContext) {
    cx.update(gpui_component::init);
    let dir = tempfile::tempdir().unwrap();
    let (commands, _rx) = tokio::sync::mpsc::channel(1);
    let engine = Engine::for_ui_test(
        removent_core::DataPaths {
            root: dir.path().into(),
        },
        commands,
    );
    let slot = Rc::new(std::cell::RefCell::new(None));
    let out = slot.clone();
    let (_, cx) = cx.add_window_view(move |window, cx| {
        let home = cx.new(|cx| HomeView::new(engine, window, cx));
        *out.borrow_mut() = Some(home.clone());
        gpui_component::Root::new(AnyView::from(home), window, cx)
    });
    let home = slot.borrow_mut().take().unwrap();
    cx.update(|window, cx| {
        home.update(cx, |home, cx| {
            assert!(home.can_yield_for_update(cx));
            assert!(home.can_relaunch_for_update());
            home.connecting = Some("remote".into());
            assert!(!home.can_yield_for_update(cx));
            assert!(!home.can_relaunch_for_update());
            home.connecting = None;
            assert!(home.can_relaunch_for_update());
            home.auth_password_pending = true;
            assert!(!home.can_yield_for_update(cx));
            home.auth_password_pending = false;
            home.device_name_input
                .update(cx, |s, cx| s.set_value("unsaved edit", window, cx));
            assert!(!home.can_yield_for_update(cx));
        });
    });
}
