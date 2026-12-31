use super::*;
use gpui::{AnyView, TestAppContext};

mod authentication;
#[cfg(any(target_os = "macos", windows))]
mod power;
mod sessions;
#[cfg(target_os = "macos")]
mod startup;
mod toolbar;

#[gpui::test]
fn saved_context_menu_edits_and_removes_clicked_connection(cx: &mut TestAppContext) {
    cx.update(gpui_component::init);
    let directory = tempfile::tempdir().unwrap();
    let paths = removent_core::DataPaths {
        root: directory.path().into(),
    };
    let mut store = removent_client::saved::SavedConnections::load(&paths).unwrap();
    let mut entries = Vec::new();
    for name in ["First", "Second"] {
        entries.push(
            store
                .upsert(SavedConnection {
                    name: name.into(),
                    host: format!("{name}.local"),
                    port: 5900,
                    protocol: ConnectionProtocol::Vnc,
                    ..Default::default()
                })
                .unwrap(),
        );
    }
    let (commands, _rx) = tokio::sync::mpsc::channel(1);
    let engine = Engine::for_ui_test(paths.clone(), commands);
    let slot = Rc::new(std::cell::RefCell::new(None));
    let out = slot.clone();
    let first_id = entries[0].id.clone();
    let (_, cx) = cx.add_window_view(move |window, cx| {
        let view = cx.new(|cx| HomeView::new(engine, window, cx));
        view.update(cx, |view, _| {
            view.selected = Some(Selection::Saved(first_id))
        });
        *out.borrow_mut() = Some(view.clone());
        gpui_component::Root::new(AnyView::from(view), window, cx)
    });
    let home = slot.borrow_mut().take().unwrap();
    cx.update(|window, cx| {
        gpui_component::Theme::change(gpui_component::ThemeMode::Dark, Some(window), cx);
        crate::theme::apply(true, cx);
    });
    cx.simulate_resize(gpui::size(px(860.), px(600.)));
    cx.run_until_parked();
    let selector: &'static str = Box::leak(format!("bookmark-{}", entries[1].id).into_boxed_str());
    let row = cx.debug_bounds(selector).unwrap();
    cx.simulate_mouse_down(row.center(), gpui::MouseButton::Right, Default::default());
    cx.simulate_mouse_up(row.center(), gpui::MouseButton::Right, Default::default());
    cx.run_until_parked();
    // Navigate backwards from the end: Remove, then Edit, skipping the separator.
    cx.simulate_keystrokes("up up enter");
    cx.run_until_parked();
    cx.update(|window, cx| {
        let dialog = home
            .read(cx)
            .connection_dialog
            .clone()
            .expect("edit opens the form");
        let form = dialog.read(cx);
        assert_eq!(form.saved_id(), Some(entries[1].id.as_str()));
        assert_eq!(form.memo_name(cx), "Second");
        assert_eq!(form.request(cx).unwrap().address.host, "second.local");
        let mut renamed = entries[1].clone();
        renamed.name = "Renamed".into();
        dialog.update(cx, |form, cx| {
            form.prefill(&renamed, None, window, cx);
            cx.emit(ConnectionDialogEvent::Save);
        });
    });
    cx.run_until_parked();
    let persisted = removent_client::saved::SavedConnections::load(&paths).unwrap();
    assert_eq!(persisted.all().len(), 2);
    assert_eq!(
        persisted
            .all()
            .iter()
            .find(|e| e.id == entries[1].id)
            .unwrap()
            .name,
        "Renamed"
    );
    // Restore the other selection to catch accidental deletion by selection.
    cx.update(|window, cx| {
        gpui_component::Theme::change(gpui_component::ThemeMode::Light, Some(window), cx);
        crate::theme::apply(false, cx);
        home.update(cx, |home, cx| {
            home.selected = Some(Selection::Saved(entries[0].id.clone()));
            cx.notify();
        })
    });
    cx.run_until_parked();
    let row = cx.debug_bounds(selector).unwrap();
    cx.simulate_mouse_down(row.center(), gpui::MouseButton::Right, Default::default());
    cx.simulate_mouse_up(row.center(), gpui::MouseButton::Right, Default::default());
    cx.run_until_parked();
    cx.simulate_keystrokes("up enter");
    cx.run_until_parked();
    let persisted = removent_client::saved::SavedConnections::load(&paths).unwrap();
    assert_eq!(persisted.all().len(), 1);
    assert_eq!(persisted.all()[0].id, entries[0].id);
    assert!(cx.debug_bounds(selector).is_none());
    cx.update(|_, cx| {
        assert!(matches!(&home.read(cx).selected,
        Some(Selection::Saved(id)) if id == &entries[0].id))
    });
}

#[gpui::test]
fn permissions_clear_during_restart_and_reappear_from_the_new_snapshot(cx: &mut TestAppContext) {
    cx.update(gpui_component::init);
    let directory = tempfile::tempdir().unwrap();
    let paths = removent_core::DataPaths {
        root: directory.path().into(),
    };
    let (commands, _rx) = tokio::sync::mpsc::channel(1);
    let engine = Engine::for_ui_test(paths, commands);
    let slot = Rc::new(std::cell::RefCell::new(None));
    let out = slot.clone();
    let (_, cx) = cx.add_window_view(move |window, cx| {
        let view = cx.new(|cx| HomeView::new(engine, window, cx));
        *out.borrow_mut() = Some(view.clone());
        gpui_component::Root::new(AnyView::from(view), window, cx)
    });
    let view = slot.borrow_mut().take().unwrap();
    cx.simulate_resize(gpui::size(px(1040.), px(1000.)));
    for event in [
        UiEvent::DaemonOnline(true),
        UiEvent::DaemonPermissions {
            screen_recording: true,
            accessibility: true,
        },
        UiEvent::DaemonOnline(false),
        UiEvent::DaemonOnline(true),
        UiEvent::DaemonPermissions {
            screen_recording: true,
            accessibility: true,
        },
        UiEvent::DaemonPermissions {
            screen_recording: true,
            accessibility: false,
        },
    ] {
        cx.update(|window, cx| {
            view.update(cx, |view, cx| view.handle_event(event, window, cx));
        });
        cx.run_until_parked();
        let grants = cx.update(|_, cx| view.read(cx).daemon_perms);
        for (selectors, grant) in [
            (
                [
                    "permission-granted-screen-capture",
                    "permission-settings-screen-capture",
                    "permission-unknown-screen-capture",
                ],
                grants.map(|pair| pair.0),
            ),
            (
                [
                    "permission-granted-accessibility",
                    "permission-settings-accessibility",
                    "permission-unknown-accessibility",
                ],
                grants.map(|pair| pair.1),
            ),
        ] {
            for (selector, visible) in selectors.into_iter().zip([
                grant == Some(true),
                grant == Some(false) && cfg!(target_os = "macos"),
                grant.is_none(),
            ]) {
                assert_eq!(cx.debug_bounds(selector).is_some(), visible);
            }
        }
    }
}

#[gpui::test]
fn quick_discovery_enable_persists_and_keeps_retry_available_on_save_failure(
    cx: &mut TestAppContext,
) {
    cx.update(gpui_component::init);
    let directory = tempfile::tempdir().unwrap();
    let paths = removent_core::DataPaths {
        root: directory.path().into(),
    };
    let (commands, _rx) = tokio::sync::mpsc::channel(1);
    let engine = Engine::for_ui_test(paths.clone(), commands);
    engine
        .update_settings(|s| {
            s.discovery.removent = false;
            s.discovery.vnc = false;
            s.discovery.rdp = false;
            s.host_enabled = false;
        })
        .unwrap();
    let before = engine.settings();
    let slot = Rc::new(std::cell::RefCell::new(None));
    let out = slot.clone();
    let (_, cx) = cx.add_window_view(move |window, cx| {
        let view = cx.new(|cx| HomeView::new(engine, window, cx));
        *out.borrow_mut() = Some(view.clone());
        gpui_component::Root::new(AnyView::from(view), window, cx)
    });
    let view = slot.borrow_mut().take().unwrap();
    cx.simulate_resize(gpui::size(px(860.), px(600.)));
    cx.run_until_parked();

    // A failed disk write must leave the disabled state and its retry action intact.
    std::fs::remove_file(paths.settings_file()).unwrap();
    std::fs::create_dir(paths.settings_file()).unwrap();
    let bounds = cx.debug_bounds("enable-discovery").unwrap();
    assert!(bounds.left() >= px(16.) && bounds.right() <= px(212.));
    assert!(bounds.bottom() <= px(600.));
    cx.simulate_mouse_move(bounds.center(), None, Default::default());
    cx.simulate_click(bounds.center(), Default::default());
    cx.run_until_parked();
    cx.update(|_, cx| {
        let state = view.read(cx);
        assert_eq!(state.engine.settings().discovery, before.discovery);
        assert!(matches!(
            state.status.as_ref().unwrap().tone,
            StatusTone::Err
        ));
    });
    assert!(cx.debug_bounds("enable-discovery").is_some());

    std::fs::remove_dir(paths.settings_file()).unwrap();
    before.save(&paths).unwrap();
    let bounds = cx.debug_bounds("enable-discovery").unwrap();
    cx.simulate_mouse_move(bounds.center(), None, Default::default());
    cx.simulate_click(bounds.center(), Default::default());
    cx.run_until_parked();
    let saved = removent_core::Settings::load(&paths).unwrap();
    assert!(saved.discovery.removent && saved.discovery.vnc && saved.discovery.rdp);
    assert_eq!(saved.host_enabled, before.host_enabled);
    assert_eq!(saved.vnc_enabled, before.vnc_enabled);
    assert!(cx.debug_bounds("enable-discovery").is_none());
    cx.update(|_, cx| {
        let state = view.read(cx);
        assert_eq!(state.engine.settings().discovery, saved.discovery);
        assert!(matches!(
            state.status.as_ref().unwrap().tone,
            StatusTone::Ok
        ));
        assert!(!state.settings_open);
    });
}

#[gpui::test]
fn settings_sidebar_switches_sections_and_preserves_device_selection(cx: &mut TestAppContext) {
    cx.update(gpui_component::init);
    let directory = tempfile::tempdir().unwrap();
    let paths = removent_core::DataPaths {
        root: directory.path().into(),
    };
    let (commands, _rx) = tokio::sync::mpsc::channel(1);
    let engine = Engine::for_ui_test(paths, commands);
    let slot = Rc::new(std::cell::RefCell::new(None));
    let out = slot.clone();
    let (_, cx) = cx.add_window_view(move |window, cx| {
        let view = cx.new(|cx| HomeView::new(engine, window, cx));
        view.update(cx, |view, _| {
            view.devices.insert(
                "office".into(),
                DeviceRow {
                    name: "Office Mac".into(),
                    hosts: vec![],
                    addr: "192.0.2.1:48688".parse().unwrap(),
                    protocol: ConnectionProtocol::Removent,
                },
            );
            view.selected = Some(Selection::Device("office".into()));
            view.settings_open = true;
        });
        *out.borrow_mut() = Some(view.clone());
        gpui_component::Root::new(AnyView::from(view), window, cx)
    });
    let view = slot.borrow_mut().take().unwrap();
    cx.simulate_resize(gpui::size(px(860.), px(600.)));
    cx.run_until_parked();
    for (section, selector) in [
        (1, "settings-nav-1"),
        (2, "settings-nav-2"),
        (3, "settings-nav-3"),
        (5, "settings-nav-5"),
        #[cfg(target_os = "macos")]
        (6, "settings-nav-6"),
        (4, "settings-nav-4"),
        (0, "settings-nav-0"),
    ] {
        let bounds = cx
            .debug_bounds(selector)
            .expect("settings category is available without scrolling");
        assert!(bounds.left() >= px(0.) && bounds.right() <= px(228.));
        assert!(bounds.bottom() <= px(600.));
        cx.simulate_mouse_move(bounds.center(), None, Default::default());
        cx.simulate_click(bounds.center(), Default::default());
        cx.run_until_parked();
        assert_eq!(
            cx.debug_bounds(selector),
            Some(bounds),
            "selection must not move the row"
        );
        cx.update(|_, cx| {
            let state = view.read(cx);
            assert_eq!(state.settings_section, section);
            assert!(state.settings_open);
            assert!(matches!(&state.selected, Some(Selection::Device(fp)) if fp == "office"));
        });
        if section == 6 {
            assert!(cx.debug_bounds("cloud-sync-toggle").is_some());
        }
    }
    let back = cx.debug_bounds("settings-back").unwrap();
    cx.simulate_mouse_move(back.center(), None, Default::default());
    cx.simulate_click(back.center(), Default::default());
    cx.run_until_parked();
    cx.update(|_, cx| {
        let state = view.read(cx);
        assert!(!state.settings_open);
        assert!(matches!(&state.selected, Some(Selection::Device(fp)) if fp == "office"));
    });
}

#[gpui::test]
fn home_actions_and_inline_name_editor_at_minimum_size(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_component::init(cx);
        cx.bind_keys([gpui::KeyBinding::new("ctrl-f", HomeSearch, Some("Home"))]);
    });
    let directory = tempfile::tempdir().unwrap();
    let paths = removent_core::DataPaths {
        root: directory.path().into(),
    };
    let (commands, _rx) = tokio::sync::mpsc::channel(1);
    let engine = Engine::for_ui_test(paths.clone(), commands);
    // Opening General normally starts a real macOS service status check.
    // Pin its snapshot so this layout test measures only edits to the name.
    #[cfg(target_os = "macos")]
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
    cx.simulate_resize(gpui::size(px(860.), px(600.)));
    cx.run_until_parked();
    assert!(cx.debug_bounds("open-connection-form").is_some());
    assert!(cx.debug_bounds("title-add-connection").is_none());
    let settings = cx.debug_bounds("title-settings").unwrap();
    cx.simulate_click(settings.center(), Default::default());
    cx.run_until_parked();
    assert!(cx.debug_bounds("open-connection-form").is_none());
    assert!(cx.debug_bounds("title-add-connection").is_some());
    assert!(cx.debug_bounds("save-device-name").is_none());
    let row = cx.debug_bounds("device-name-row").unwrap();
    let language = cx.debug_bounds("language-row").unwrap();
    assert!(language.bottom() < px(568.));
    assert_eq!(language.left(), row.left());
    cx.update(|window, cx| {
        view.read(cx)
            .device_name_input
            .clone()
            .update(cx, |input, cx| input.set_value("Workstation", window, cx));
    });
    cx.run_until_parked();
    let save = cx.debug_bounds("save-device-name").unwrap();
    assert!(save.left() >= row.left() && save.right() <= row.right());
    assert_eq!(cx.debug_bounds("device-name-row"), Some(row));
    assert!(save.top() >= row.top() && save.bottom() <= row.bottom());
    assert_eq!(cx.debug_bounds("language-row"), Some(language));
    cx.simulate_click(save.center(), Default::default());
    cx.run_until_parked();
    assert!(cx.debug_bounds("save-device-name").is_none());
    assert_eq!(
        removent_core::Settings::load(&paths).unwrap().device_name,
        "Workstation"
    );
    cx.simulate_keystrokes("ctrl-f");
    cx.run_until_parked();
    cx.update(|window, cx| {
        let state = view.read(cx);
        assert!(!state.settings_open);
        assert!(state.search_input.focus_handle(cx).is_focused(window));
    });
}

#[gpui::test]
fn cloud_sync_switch_persists_without_requiring_cloud_access(cx: &mut TestAppContext) {
    cx.update(gpui_component::init);
    let directory = tempfile::tempdir().unwrap();
    let paths = removent_core::DataPaths {
        root: directory.path().into(),
    };
    let (commands, _rx) = tokio::sync::mpsc::channel(1);
    let engine = Engine::for_ui_test(paths.clone(), commands);
    let (_, cx) = cx.add_window_view(move |window, cx| {
        let view = cx.new(|cx| HomeView::new(engine, window, cx));
        view.update(cx, |view, _| {
            view.settings_open = true;
            view.settings_section = 6;
        });
        gpui_component::Root::new(AnyView::from(view), window, cx)
    });
    cx.simulate_resize(gpui::size(px(860.), px(650.)));
    cx.run_until_parked();
    for expected in [true, false] {
        let bounds = cx
            .debug_bounds("cloud-sync-toggle")
            .expect("iCloud switch renders");
        assert!(bounds.right() <= px(860.) && bounds.bottom() <= px(650.));
        cx.simulate_mouse_move(bounds.center(), None, Default::default());
        cx.simulate_click(bounds.center(), Default::default());
        cx.run_until_parked();
        let status = removent_client::cloud_sync::dispatch(
            &paths,
            removent_client::cloud_sync::Command::Status,
        )
        .unwrap();
        assert_eq!(status["enabled"], expected);
        if expected {
            assert_eq!(status["code"], "configuration");
            let retry = cx
                .debug_bounds("cloud-sync-retry")
                .expect("manual sync action renders when enabled");
            assert!(retry.right() - retry.left() <= px(92.));
            assert!(retry.right() <= px(860.) && retry.bottom() <= px(650.));
        }
    }
}

#[gpui::test]
fn update_channel_controls_persist_and_ignore_obsolete_ready_events(cx: &mut TestAppContext) {
    cx.update(gpui_component::init);
    let directory = tempfile::tempdir().unwrap();
    let paths = removent_core::DataPaths {
        root: directory.path().into(),
    };
    let (commands, _rx) = tokio::sync::mpsc::channel(1);
    let engine = Engine::for_ui_test(paths.clone(), commands);
    // curl rejects non-HTTPS before connecting; UI tests never hit GitHub.
    engine
        .update_settings(|s| s.update_endpoint = "http://127.0.0.1:1/latest.json".into())
        .unwrap();
    let slot = Rc::new(std::cell::RefCell::new(None));
    let out = slot.clone();
    let (_, cx) = cx.add_window_view(move |window, cx| {
        let view = cx.new(|cx| HomeView::new(engine, window, cx));
        view.update(cx, |view, cx| {
            view.settings_open = true;
            view.settings_section = 4;
            view.handle_event(
                UiEvent::UpdateStatus(UpdateStatus::ReadyToInstall {
                    version: "9.0.0-beta.1".into(),
                }),
                window,
                cx,
            );
            assert_eq!(view.update_status, UpdateStatus::Idle);
        });
        *out.borrow_mut() = Some(view.clone());
        gpui_component::Root::new(AnyView::from(view), window, cx)
    });
    let view = slot.borrow_mut().take().unwrap();
    cx.simulate_resize(gpui::size(px(860.), px(1100.)));
    for dark in [false, true] {
        cx.update(|window, cx| {
            gpui_component::Theme::change(
                if dark {
                    gpui_component::ThemeMode::Dark
                } else {
                    gpui_component::ThemeMode::Light
                },
                Some(window),
                cx,
            );
            crate::theme::apply(dark, cx);
        });
        cx.run_until_parked();
        let stable = cx
            .debug_bounds("update-channel-0")
            .expect("stable choice renders");
        let beta = cx
            .debug_bounds("update-channel-1")
            .expect("beta choice renders");
        let row = cx
            .debug_bounds("update-channel-row")
            .expect("update channel row renders");
        let label = cx
            .debug_bounds("update-channel-label")
            .expect("update channel label renders");
        let control = cx
            .debug_bounds("update-channel-control")
            .expect("update channel control renders");
        assert!(
            label.right() < control.left(),
            "channel choices stay beside the description"
        );
        assert!(
            row.right() - control.right() <= px(20.),
            "channel choices align to the right"
        );
        assert!(control.top() >= row.top() && control.bottom() <= row.bottom());
        assert!(stable.left() >= px(0.) && beta.right() <= px(860.));
        assert!(beta.bottom() <= px(1100.));
    }
    let beta = cx.debug_bounds("update-channel-1").unwrap();
    cx.simulate_mouse_move(beta.center(), None, Default::default());
    cx.simulate_click(beta.center(), Default::default());
    cx.run_until_parked();
    assert_eq!(
        removent_core::Settings::load(&paths)
            .unwrap()
            .update_channel,
        UpdateChannel::Beta
    );
    cx.update(|_, cx| {
        assert_eq!(
            view.read(cx).engine.settings().update_channel,
            UpdateChannel::Beta
        )
    });
}

#[gpui::test]
fn update_action_stays_above_long_release_notes_in_both_themes(cx: &mut TestAppContext) {
    cx.update(gpui_component::init);
    let directory = tempfile::tempdir().unwrap();
    let paths = removent_core::DataPaths {
        root: directory.path().into(),
    };
    let (commands, _rx) = tokio::sync::mpsc::channel(1);
    let engine = Engine::for_ui_test(paths, commands);
    let slot = Rc::new(std::cell::RefCell::new(None));
    let out = slot.clone();
    let (_, cx) = cx.add_window_view(move |window, cx| {
        let view = cx.new(|cx| HomeView::new(engine, window, cx));
        view.update(cx, |view, _| {
            view.settings_open = true;
            view.settings_section = 4;
            view.update_status = UpdateStatus::Available {
                version: "9.0.0".into(),
                notes: "## 连接改进\n\n- **恢复连接**，改进远程画面与后台服务（包含 VNC、RDP）。\n- 支持 `Removent` 多窗口。\n\n".repeat(40),
            };
        });
        *out.borrow_mut() = Some(view.clone());
        gpui_component::Root::new(AnyView::from(view), window, cx)
    });
    let home = slot.borrow_mut().take().unwrap();
    for dark in [false, true] {
        cx.update(|window, cx| {
            let mode = if dark {
                gpui_component::ThemeMode::Dark
            } else {
                gpui_component::ThemeMode::Light
            };
            gpui_component::Theme::change(mode, Some(window), cx);
            crate::theme::apply(dark, cx);
        });
        for size in [
            gpui::size(px(860.), px(600.)),
            gpui::size(px(1040.), px(700.)),
        ] {
            cx.simulate_resize(size);
            cx.run_until_parked();
            let button = cx
                .debug_bounds("update-download")
                .expect("update action renders");
            let notes = cx
                .debug_bounds("update-release-notes")
                .expect("release notes render");
            assert!(
                button.bottom() <= notes.top(),
                "action must precede the release notes"
            );
            assert!(button.right() <= size.width);
            assert!(
                button.bottom() <= size.height,
                "action must be visible without scrolling"
            );
            let viewport = cx.debug_bounds("update-release-notes-viewport").unwrap();
            let content = cx.debug_bounds("update-release-notes-content").unwrap();
            assert!(viewport.size.height <= px(260.));
            assert!(viewport.right() <= size.width && viewport.bottom() <= size.height);
            assert!(content.size.height > viewport.size.height);
            cx.simulate_event(gpui::ScrollWheelEvent {
                position: viewport.center(),
                delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.), px(-200.))),
                ..Default::default()
            });
            cx.run_until_parked();
            assert!(
                cx.debug_bounds("update-release-notes-content")
                    .unwrap()
                    .top()
                    < content.top()
            );
            assert_eq!(cx.debug_bounds("update-download").unwrap(), button);
            assert_eq!(
                cx.debug_bounds("update-release-notes-viewport").unwrap(),
                viewport
            );

            // A new release must not inherit the previous release's scroll offset.
            cx.update(|_, cx| {
                home.update(cx, |home, cx| {
                    if let UpdateStatus::Available { version, .. } = &mut home.update_status {
                        version.push('1');
                    }
                    cx.notify();
                })
            });
            cx.run_until_parked();
            assert_eq!(
                cx.debug_bounds("update-release-notes-content")
                    .unwrap()
                    .top(),
                content.top()
            );
        }
    }
    cx.update(|_, cx| {
        home.update(cx, |home, cx| {
            home.update_status = UpdateStatus::Available {
                version: "9.1.0".into(),
                notes: " \n\t ".into(),
            };
            cx.notify();
        })
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("update-release-notes").is_none());
    assert!(cx.debug_bounds("update-download").is_some());
}

#[gpui::test]
fn discovery_switches_persist_independently_and_remove_disabled_rows(cx: &mut TestAppContext) {
    cx.update(gpui_component::init);
    let directory = tempfile::tempdir().unwrap();
    let paths = removent_core::DataPaths {
        root: directory.path().into(),
    };
    let (commands, _rx) = tokio::sync::mpsc::channel(1);
    let engine = Engine::for_ui_test(paths.clone(), commands);
    let slot = Rc::new(std::cell::RefCell::new(None));
    let out = slot.clone();
    let (_, cx) = cx.add_window_view(move |window, cx| {
        let view = cx.new(|cx| HomeView::new(engine, window, cx));
        view.update(cx, |view, _| {
            view.settings_open = true;
            view.settings_section = 5;
        });
        *out.borrow_mut() = Some(view.clone());
        gpui_component::Root::new(AnyView::from(view), window, cx)
    });
    let view = slot.borrow_mut().take().unwrap();
    cx.simulate_resize(gpui::size(px(860.), px(600.)));
    cx.run_until_parked();
    for (selector, expected) in [
        (
            "discovery-enabled-1",
            removent_core::DiscoverySettings {
                removent: true,
                vnc: true,
                rdp: false,
            },
        ),
        (
            "discovery-enabled-2",
            removent_core::DiscoverySettings {
                removent: true,
                vnc: true,
                rdp: true,
            },
        ),
        (
            "discovery-enabled-0",
            removent_core::DiscoverySettings {
                removent: false,
                vnc: true,
                rdp: true,
            },
        ),
    ] {
        let bounds = cx
            .debug_bounds(selector)
            .expect("discovery switch must render");
        assert!(bounds.bottom() <= px(600.));
        cx.simulate_mouse_move(bounds.center(), None, Default::default());
        cx.simulate_click(bounds.center(), Default::default());
        cx.run_until_parked();
        assert_eq!(
            removent_core::Settings::load(&paths).unwrap().discovery,
            expected
        );
    }
    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.handle_event(
                UiEvent::DeviceFound {
                    fp: "VNC:192.168.1.2:5900".into(),
                    name: "Office".into(),
                    hosts: vec![],
                    addr: "192.168.1.2:5900".parse().unwrap(),
                    protocol: ConnectionProtocol::Vnc,
                },
                window,
                cx,
            );
            view.selected = Some(Selection::Device("VNC:192.168.1.2:5900".into()));
        })
    });
    cx.run_until_parked();
    let bounds = cx.debug_bounds("discovery-enabled-1").unwrap();
    cx.simulate_mouse_move(bounds.center(), None, Default::default());
    cx.simulate_click(bounds.center(), Default::default());
    cx.run_until_parked();
    cx.update(|_, cx| {
        let view = view.read(cx);
        assert!(view.devices.is_empty());
        assert!(view.selected.is_none());
    });
    let settings = removent_core::Settings::load(&paths).unwrap();
    assert!(!settings.discovery.vnc);
    assert!(settings.discovery.rdp);
    assert!(
        !settings.vnc_enabled,
        "discovery must not enable the local VNC server"
    );
}

#[gpui::test]
fn no_update_result_only_renders_for_manual_checks_while_history_remains_visible(
    cx: &mut TestAppContext,
) {
    cx.update(gpui_component::init);
    let directory = tempfile::tempdir().unwrap();
    let paths = removent_core::DataPaths {
        root: directory.path().into(),
    };
    std::fs::write(
        paths.root.join("update-check.json"),
        r#"{"last_checked_at":1791829440}"#,
    )
    .unwrap();
    let (commands, _rx) = tokio::sync::mpsc::channel(1);
    let engine = Engine::for_ui_test(paths, commands);
    assert_eq!(engine.last_update_check(), Some(1791829440));
    let slot = Rc::new(std::cell::RefCell::new(None));
    let out = slot.clone();
    let (_, cx) = cx.add_window_view(move |window, cx| {
        let view = cx.new(|cx| HomeView::new(engine, window, cx));
        view.update(cx, |view, _| {
            view.settings_open = true;
            view.settings_section = 4;
        });
        *out.borrow_mut() = Some(view.clone());
        gpui_component::Root::new(AnyView::from(view), window, cx)
    });
    let view = slot.borrow_mut().take().unwrap();
    cx.simulate_resize(gpui::size(px(860.), px(700.)));
    for dark in [false, true] {
        cx.update(|window, cx| {
            gpui_component::Theme::change(
                if dark {
                    gpui_component::ThemeMode::Dark
                } else {
                    gpui_component::ThemeMode::Light
                },
                Some(window),
                cx,
            );
            crate::theme::apply(dark, cx);
        });
        for (status, result, available) in [
            (UpdateStatus::Idle, false, false),
            (UpdateStatus::UpToDate { manual: false }, false, false),
            (UpdateStatus::UpToDate { manual: true }, true, false),
            (
                UpdateStatus::Available {
                    version: "9.0.0".into(),
                    notes: String::new(),
                },
                false,
                true,
            ),
        ] {
            cx.update(|_, cx| {
                view.update(cx, |view, cx| {
                    view.update_status = status;
                    cx.notify();
                })
            });
            cx.run_until_parked();
            assert_eq!(cx.debug_bounds("update-up-to-date").is_some(), result);
            assert_eq!(cx.debug_bounds("update-download").is_some(), available);
            let time = cx
                .debug_bounds("update-last-check")
                .expect("historical check time remains visible");
            assert!(time.right() <= px(860.) && time.bottom() <= px(700.));
        }
    }
}

#[gpui::test]
fn saved_connections_hide_nearby_duplicates_and_reappear_after_bookmark_removal(
    cx: &mut TestAppContext,
) {
    cx.update(gpui_component::init);
    let directory = tempfile::tempdir().unwrap();
    let paths = removent_core::DataPaths {
        root: directory.path().into(),
    };
    let (commands, _rx) = tokio::sync::mpsc::channel(1);
    let engine = Engine::for_ui_test(paths, commands);
    engine.update_settings(|s| s.discovery.vnc = true).unwrap();
    let slot = Rc::new(std::cell::RefCell::new(None));
    let out = slot.clone();
    let (_, cx) = cx.add_window_view(move |window, cx| {
        let view = cx.new(|cx| HomeView::new(engine, window, cx));
        view.update(cx, |view, cx| {
            view.handle_event(
                UiEvent::DeviceFound {
                    fp: "office".into(),
                    name: "Mac mini".into(),
                    addr: "192.168.1.11:5900".parse().unwrap(),
                    hosts: vec!["mac-mini.local.".into(), "2001:db8::1".into()],
                    protocol: ConnectionProtocol::Vnc,
                },
                window,
                cx,
            );
            view.selected = Some(Selection::Device("office".into()));
        });
        *out.borrow_mut() = Some(view.clone());
        gpui_component::Root::new(AnyView::from(view), window, cx)
    });
    let view = slot.borrow_mut().take().unwrap();
    cx.simulate_resize(gpui::size(px(1040.), px(700.)));
    let saved = SavedConnection {
        id: "saved-office".into(),
        name: "br-gateway".into(),
        host: "192.168.1.11".into(),
        port: 5900,
        protocol: ConnectionProtocol::Vnc,
        ..Default::default()
    };
    for (entries, discovered) in [
        (vec![saved.clone()], false),
        (vec![], true),
        (
            vec![SavedConnection {
                port: 5901,
                ..saved.clone()
            }],
            true,
        ),
        (
            vec![SavedConnection {
                protocol: ConnectionProtocol::Rdp,
                ..saved.clone()
            }],
            true,
        ),
        (
            vec![SavedConnection {
                host: "MAC-MINI.LOCAL.".into(),
                ..saved.clone()
            }],
            false,
        ),
        (
            vec![SavedConnection {
                host: "[2001:0db8::1]".into(),
                ..saved.clone()
            }],
            false,
        ),
        (vec![], true),
    ] {
        let saved_visible = !entries.is_empty();
        cx.update(|window, cx| {
            view.update(cx, |view, cx| {
                view.handle_event(
                    UiEvent::CloudSync {
                        status: serde_json::json!({"code":"off"}),
                        entries,
                    },
                    window,
                    cx,
                );
                assert!(
                    view.devices.contains_key("office"),
                    "deduplication retains the live discovery source"
                );
                if !discovered {
                    assert!(
                        matches!(&view.selected, Some(Selection::Saved(id)) if id == "saved-office")
                    );
                }
            })
        });
        cx.run_until_parked();
        assert_eq!(cx.debug_bounds("discovered-office").is_some(), discovered);
        assert_eq!(
            cx.debug_bounds("bookmark-saved-office").is_some(),
            saved_visible
        );
        if discovered {
            cx.update(|_, cx| {
                view.update(cx, |view, _| {
                    view.selected = Some(Selection::Device("office".into()))
                })
            });
        }
    }
}
