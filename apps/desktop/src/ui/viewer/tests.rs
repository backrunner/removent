use super::*;
use gpui::{AnyView, Entity, KeyBinding, TestAppContext, VisualTestContext, point};
use removent_proto::ControlMsg;

struct Fixture {
    viewer: Entity<ViewerView>,
    commands: tokio::sync::mpsc::Receiver<ControlMsg>,
    _frames: removent_core::latest::Sender<VideoFrame>,
    _directory: tempfile::TempDir,
}

#[gpui::test]
fn command_v_reaches_native_input_as_paired_paste_keys(cx: &mut TestAppContext) {
    let (mut fixture, cx) = setup(cx);
    cx.simulate_keystrokes("cmd-v");
    // GPUI's keystroke helper emits key-down only; exercise the release too.
    cx.simulate_event(gpui::KeyUpEvent {
        keystroke: Keystroke::parse("cmd-v").unwrap(),
    });
    let events: Vec<_> = std::iter::from_fn(|| fixture.commands.try_recv().ok()).collect();
    let paste_keys: Vec<_> = events
        .iter()
        .filter_map(|message| {
            if let ControlMsg::KeyEvent {
                vk_code: 9,
                modifiers,
                kind,
                unicode,
            } = message
            {
                assert!(modifiers.contains(KeyModifiers::COMMAND));
                assert!(unicode.is_none(), "paste must remain a shortcut");
                Some(*kind)
            } else {
                None
            }
        })
        .collect();
    assert_eq!(paste_keys, [KeyKind::Down, KeyKind::Up]);
}

#[gpui::test]
fn scroll_positions_the_pointer_and_focus_loss_ends_the_gesture(cx: &mut TestAppContext) {
    let (mut fixture, cx) = setup(cx);
    cx.simulate_resize(size(px(1000.), px(700.)));
    cx.run_until_parked();
    cx.simulate_event(gpui::ScrollWheelEvent {
        position: point(px(600.), px(350.)),
        delta: gpui::ScrollDelta::Pixels(point(px(0.), px(-10.))),
        touch_phase: TouchPhase::Started,
        modifiers: Default::default(),
    });
    assert!(matches!(
        fixture.commands.try_recv().unwrap(),
        ControlMsg::MouseEvent {
            kind: MouseKind::Moved,
            ..
        }
    ));
    assert!(matches!(
        fixture.commands.try_recv().unwrap(),
        ControlMsg::ScrollEvent {
            phase: ScrollPhase::Began,
            ..
        }
    ));
    cx.update(|_, cx| {
        fixture
            .viewer
            .update(cx, |view, _| view.release_held_inputs())
    });
    assert!(matches!(
        fixture.commands.try_recv().unwrap(),
        ControlMsg::ScrollEvent {
            phase: ScrollPhase::Ended,
            dx_mm: 0.,
            dy_mm: 0.,
            ..
        }
    ));
    cx.update(|_, cx| {
        fixture
            .viewer
            .update(cx, |view, _| view.release_held_inputs())
    });
    assert!(fixture.commands.try_recv().is_err());
}

#[gpui::test]
fn consecutive_clicks_are_forwarded_as_complete_pairs(cx: &mut TestAppContext) {
    let (mut fixture, cx) = setup(cx);
    cx.simulate_resize(size(px(1000.), px(700.)));
    cx.run_until_parked();
    for _ in 0..2 {
        cx.simulate_mouse_down(
            point(px(600.), px(350.)),
            MouseButton::Left,
            Default::default(),
        );
        cx.simulate_mouse_up(
            point(px(600.), px(350.)),
            MouseButton::Left,
            Default::default(),
        );
    }
    for _ in 0..2 {
        assert!(matches!(
            fixture.commands.try_recv().unwrap(),
            ControlMsg::MouseEvent {
                kind: MouseKind::LeftDown,
                buttons: 1,
                ..
            }
        ));
        assert!(matches!(
            fixture.commands.try_recv().unwrap(),
            ControlMsg::MouseEvent {
                kind: MouseKind::LeftUp,
                buttons: 0,
                ..
            }
        ));
    }
    assert!(fixture.commands.try_recv().is_err());
}

fn setup(cx: &mut TestAppContext) -> (Fixture, &mut VisualTestContext) {
    cx.update(|cx| {
        gpui_component::init(cx);
        cx.bind_keys([KeyBinding::new(
            "ctrl-cmd-i",
            ViewerToggleInfo,
            Some("Viewer"),
        )]);
    });
    let directory = tempfile::tempdir().unwrap();
    let (commands, mut commands_rx) = tokio::sync::mpsc::channel(64);
    let engine = Engine::for_ui_test(
        removent_core::DataPaths {
            root: directory.path().into(),
        },
        commands,
    );
    let (frames, frames_rx) = removent_core::latest::channel();
    let viewer_slot = std::rc::Rc::new(std::cell::RefCell::new(None));
    let slot = viewer_slot.clone();
    let (_, cx) = cx.add_window_view(move |window, cx| {
        let viewer =
            cx.new(|cx| ViewerView::new(engine, frames_rx, "Remote Mac".into(), window, cx));
        viewer.update(cx, |view, _| {
            view.handle_frame(
                VideoFrame {
                    surface: None,
                    width: 640,
                    height: 360,
                    data: vec![0; 640 * 360 * 4],
                    pts_us: 0,
                },
                window,
            );
        });
        *slot.borrow_mut() = Some(viewer.clone());
        gpui_component::Root::new(AnyView::from(viewer), window, cx)
    });
    let viewer = viewer_slot.borrow_mut().take().unwrap();
    while commands_rx.try_recv().is_ok() {}
    (
        Fixture {
            viewer,
            commands: commands_rx,
            _frames: frames,
            _directory: directory,
        },
        cx,
    )
}

#[gpui::test]
fn decoded_picture_is_uploaded_for_painting(cx: &mut TestAppContext) {
    let (fixture, cx) = setup(cx);
    for (width, height) in [(1280., 720.), (480., 320.), (640., 900.)] {
        cx.simulate_resize(size(px(width), px(height)));
        cx.update(|window, cx| {
            fixture.viewer.update(cx, |view, cx| {
                view.handle_frame(
                    VideoFrame {
                        surface: None,
                        width: 64,
                        height: 36,
                        data: [40, 80, 160, 255].repeat(64 * 36),
                        pts_us: 0,
                    },
                    window,
                );
                cx.notify();
            });
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            let image = fixture.viewer.read(cx).current.as_ref().unwrap();
            assert!(
                window.has_image_atlas_entry(image),
                "the decoded frame must reach paint_image, not just geometry and frame counters"
            );
        });
    }
}

#[gpui::test]
fn return_with_gpui_newline_is_forwarded_as_a_physical_key(cx: &mut TestAppContext) {
    let (mut fixture, cx) = setup(cx);
    cx.update(|_, cx| {
        fixture.viewer.update(cx, |viewer, _| {
            let mut enter = Keystroke::parse("enter").unwrap();
            enter.key_char = Some("\n".into());
            viewer.forward_key(&enter, KeyKind::Down);
            viewer.forward_key(&enter, KeyKind::Up);
        })
    });
    for expected in [KeyKind::Down, KeyKind::Up] {
        assert!(
            matches!(fixture.commands.try_recv().unwrap(), ControlMsg::KeyEvent {
            vk_code: 0x24, unicode: None, kind, ..
        } if kind == expected)
        );
    }
}

#[gpui::test]
fn info_toggle_and_panel_clicks_stay_local(cx: &mut TestAppContext) {
    let (mut fixture, cx) = setup(cx);
    cx.run_until_parked();
    assert!(cx.debug_bounds("viewer-info").is_none());
    cx.simulate_keystrokes("ctrl-cmd-i");
    cx.run_until_parked();
    let panel = cx.debug_bounds("viewer-info").unwrap();
    assert_eq!(panel.left(), px(16.));
    assert_eq!(panel.top(), TITLE_BAR_HEIGHT + px(16.));
    for button in [MouseButton::Left, MouseButton::Right, MouseButton::Middle] {
        cx.simulate_mouse_down(panel.center(), button, Default::default());
        cx.simulate_mouse_up(panel.center(), button, Default::default());
    }
    assert!(
        fixture.commands.try_recv().is_err(),
        "panel interactions must not move or click remotely"
    );
    let close = cx.debug_bounds("close-viewer-info").unwrap();
    cx.simulate_mouse_move(close.center(), None, Default::default());
    cx.simulate_click(close.center(), Default::default());
    cx.run_until_parked();
    cx.update(|_, cx| {
        fixture.viewer.update(cx, |view, _| {
            assert!(!view.info_visible);
            view.forward_key(&Keystroke::parse("i").unwrap(), KeyKind::Up);
        })
    });
    assert!(
        fixture.commands.try_recv().is_err(),
        "releasing a local shortcut must not send a stray key-up"
    );
    cx.update(|_, cx| {
        fixture.viewer.update(cx, |view, _| {
            view.forward_key(&Keystroke::parse("i").unwrap(), KeyKind::Down);
            view.forward_key(&Keystroke::parse("ctrl-cmd-i").unwrap(), KeyKind::Up);
        })
    });
    assert!(matches!(
        fixture.commands.try_recv().unwrap(),
        ControlMsg::KeyEvent {
            kind: KeyKind::Down,
            ..
        }
    ));
    assert!(
        matches!(
            fixture.commands.try_recv().unwrap(),
            ControlMsg::KeyEvent {
                kind: KeyKind::Up,
                ..
            }
        ),
        "a remotely held key must release even if local shortcut modifiers were added"
    );
}

#[gpui::test]
fn releasing_a_remote_drag_over_info_does_not_leave_a_held_button(cx: &mut TestAppContext) {
    let (mut fixture, cx) = setup(cx);
    cx.simulate_resize(size(px(1000.), px(700.)));
    cx.simulate_keystrokes("ctrl-cmd-i");
    cx.run_until_parked();
    let panel = cx.debug_bounds("viewer-info").unwrap();
    for (button, mask, down, up) in [
        (MouseButton::Left, 1, MouseKind::LeftDown, MouseKind::LeftUp),
        (
            MouseButton::Right,
            2,
            MouseKind::RightDown,
            MouseKind::RightUp,
        ),
        (
            MouseButton::Middle,
            4,
            MouseKind::MiddleDown,
            MouseKind::MiddleUp,
        ),
    ] {
        cx.simulate_mouse_down(point(px(800.), px(350.)), button, Default::default());
        cx.simulate_mouse_move(panel.center(), button, Default::default());
        cx.simulate_mouse_up(panel.center(), button, Default::default());
        let events: Vec<_> = std::iter::from_fn(|| fixture.commands.try_recv().ok()).collect();
        assert!(matches!(
            events.first(),
            Some(ControlMsg::MouseEvent { kind, buttons, .. })
                if *kind == down && *buttons == mask
        ));
        assert!(matches!(
            events.last(),
            Some(ControlMsg::MouseEvent { kind, buttons: 0, .. }) if *kind == up
        ));
        cx.update(|_, cx| {
            fixture
                .viewer
                .update(cx, |view, _| assert_eq!(view.buttons, 0))
        });
    }
}

#[gpui::test]
fn full_info_fits_minimum_window_and_idle_samples_reset_fps(cx: &mut TestAppContext) {
    let (mut fixture, cx) = setup(cx);
    cx.simulate_resize(size(px(480.), px(320.)));
    cx.simulate_keystrokes("ctrl-cmd-i");
    cx.update(|_, cx| {
        fixture.viewer.update(cx, |view, cx| {
            view.toolbar_until = Some(Instant::now() + TOOLBAR_HIDE_AFTER);
            view.diagnostics.input = Some(Default::default());
            view.diagnostics.vnc = Some(Default::default());
            cx.notify();
        })
    });
    cx.run_until_parked();
    let panel = cx.debug_bounds("viewer-info").unwrap();
    let close = cx.debug_bounds("close-viewer-info").unwrap();
    assert!(
        panel.bottom() <= px(320.),
        "panel should fit in window: {panel:?}"
    );
    assert!(panel.right() <= px(480.));
    assert!(close.bottom() < panel.bottom());
    let toolbar = cx.debug_bounds("viewer-toolbar-chip").unwrap();
    assert!(
        toolbar.left() > panel.right(),
        "{toolbar:?} overlaps {panel:?}"
    );
    cx.simulate_event(gpui::ScrollWheelEvent {
        position: panel.center(),
        delta: gpui::ScrollDelta::Pixels(point(px(0.), px(-100.))),
        touch_phase: TouchPhase::Moved,
        modifiers: Default::default(),
    });
    assert!(
        fixture.commands.try_recv().is_err(),
        "scrolling performance info must stay local"
    );
    cx.update(|_, cx| {
        fixture.viewer.update(cx, |view, _| {
            assert!(
                view.info_scroll.offset().y < px(0.),
                "all diagnostics must be reachable by scrolling"
            );
            view.fps_counter = 30;
            view.last_fps_tick = Instant::now() - Duration::from_secs(2);
            view.sample_diagnostics();
            assert!((14.9..=15.1).contains(&view.fps_shown));
            view.last_fps_tick = Instant::now() - Duration::from_secs(1);
            view.sample_diagnostics();
            assert_eq!(view.fps_shown, 0.);
        })
    });
}

#[test]
fn keystrokes_preserve_caps_lock_from_modifier_notifications() {
    let modifiers = gpui::Modifiers {
        shift: true,
        ..Default::default()
    };
    assert_eq!(
        key_modifiers(&modifiers, KeyModifiers::CAPS_LOCK),
        KeyModifiers::SHIFT | KeyModifiers::CAPS_LOCK
    );
    assert_eq!(
        key_modifiers(&modifiers, KeyModifiers::empty()),
        KeyModifiers::SHIFT
    );
}

#[test]
fn escape_and_find_belong_to_remote_except_explicit_local_chords() {
    for (key, local) in [
        ("escape", false),
        ("cmd-f", false),
        ("ctrl-cmd-escape", true),
        ("ctrl-cmd-f", true),
        ("ctrl-cmd-i", true),
        ("cmd-i", false),
    ] {
        assert_eq!(
            is_viewer_shortcut(&Keystroke::parse(key).unwrap()),
            local,
            "{key}"
        );
    }
}

#[gpui::test]
fn rendered_canvas_fits_window_and_clicks_follow_contained_pixels(cx: &mut TestAppContext) {
    let (mut fixture, cx) = setup(cx);
    for (width, height, fw, fh) in [
        (1280., 720., 2560, 1440),
        (480., 320., 2560, 1440),
        (1000., 700., 640, 480),
        (640., 900., 1920, 1080),
    ] {
        cx.simulate_resize(size(px(width), px(height)));
        cx.update(|window, cx| {
            fixture.viewer.update(cx, |view, cx| {
                view.handle_frame(
                    VideoFrame {
                        surface: None,
                        width: fw,
                        height: fh,
                        data: vec![0; (fw * fh * 4) as usize],
                        pts_us: 0,
                    },
                    window,
                );
                cx.notify();
            })
        });
        cx.run_until_parked();
        let bounds = cx.debug_bounds("viewer-canvas").unwrap();
        assert_eq!(bounds.top(), TITLE_BAR_HEIGHT);
        assert_eq!(
            bounds.bottom(),
            px(height),
            "the picture must not push past the bottom edge"
        );
        assert_eq!(bounds.size.width, px(width));
        let scale = (width / fw as f32).min(f32::from(bounds.size.height) / fh as f32);
        let left = f32::from(bounds.left()) + (width - fw as f32 * scale) / 2.;
        let top =
            f32::from(bounds.top()) + (f32::from(bounds.size.height) - fh as f32 * scale) / 2.;
        for (x, y) in [(0.1, 0.1), (0.5, 0.5), (0.9, 0.9)] {
            while fixture.commands.try_recv().is_ok() {}
            let position = point(
                px(left + fw as f32 * scale * x),
                px(top + fh as f32 * scale * y),
            );
            cx.simulate_mouse_down(position, MouseButton::Left, Default::default());
            cx.simulate_mouse_up(position, MouseButton::Left, Default::default());
            let ControlMsg::MouseEvent {
                x_px,
                y_px,
                kind: MouseKind::LeftDown,
                ..
            } = fixture.commands.try_recv().unwrap()
            else {
                panic!("expected click")
            };
            assert!((x_px - fw as f32 * x).abs() < 0.01, "{x_px}");
            assert!((y_px - fh as f32 * y).abs() < 0.01, "{y_px}");
        }
        cx.update(|window, cx| {
            fixture.viewer.update(cx, |view, _| {
                assert!(
                    view.frame_px(point(px(20.), px(5.)), window, false)
                        .is_none()
                );
                assert_eq!(
                    view.frame_px(point(px(-100.), px(-100.)), window, true),
                    Some((0., 0.))
                );
                assert_eq!(
                    view.frame_px(point(px(width + 100.), px(height + 100.)), window, true),
                    Some((fw as f32 - 1., fh as f32 - 1.))
                );
            })
        });
    }
}

#[gpui::test]
fn pinch_forwards_magnify_and_focus_loss_cancels(cx: &mut TestAppContext) {
    let (mut fixture, cx) = setup(cx);
    cx.simulate_resize(size(px(1000.), px(700.)));
    cx.run_until_parked();
    let pic = point(px(500.), px(350.));
    cx.simulate_mouse_move(pic, None, Default::default());
    while fixture.commands.try_recv().is_ok() {}

    cx.simulate_event(gpui::PinchEvent {
        position: pic,
        delta: 0.0,
        modifiers: Default::default(),
        phase: TouchPhase::Started,
    });
    assert!(matches!(
        fixture.commands.try_recv().unwrap(),
        ControlMsg::MouseEvent {
            kind: MouseKind::Moved,
            ..
        }
    ));
    assert!(matches!(
        fixture.commands.try_recv().unwrap(),
        ControlMsg::TrackpadGesture {
            kind: GestureKind::Magnify,
            phase: GesturePhase::Began,
            ..
        }
    ));

    cx.simulate_event(gpui::PinchEvent {
        position: pic,
        delta: 0.15,
        modifiers: Default::default(),
        phase: TouchPhase::Moved,
    });
    assert!(matches!(
        fixture.commands.try_recv().unwrap(),
        ControlMsg::TrackpadGesture {
            kind: GestureKind::Magnify,
            phase: GesturePhase::Changed,
            delta,
            ..
        } if (delta - 0.15).abs() < 1e-5
    ));

    cx.update(|_, cx| {
        fixture
            .viewer
            .update(cx, |view, _| view.release_held_inputs())
    });
    assert!(matches!(
        fixture.commands.try_recv().unwrap(),
        ControlMsg::TrackpadGesture {
            kind: GestureKind::Magnify,
            phase: GesturePhase::Cancelled,
            ..
        }
    ));
    cx.update(|_, cx| {
        fixture
            .viewer
            .update(cx, |view, _| view.release_held_inputs())
    });
    assert!(fixture.commands.try_recv().is_err());
}

#[gpui::test]
fn gestures_respect_overlays_letterbox_and_forward_navigation(cx: &mut TestAppContext) {
    let (mut fixture, cx) = setup(cx);
    cx.simulate_resize(size(px(1000.), px(700.)));
    cx.run_until_parked();
    let canvas = cx.debug_bounds("viewer-canvas").unwrap();
    let pic = canvas.center();

    cx.simulate_keystrokes("ctrl-cmd-i");
    cx.run_until_parked();
    let panel = cx.debug_bounds("viewer-info").unwrap();
    cx.simulate_mouse_move(panel.center(), None, Default::default());
    while fixture.commands.try_recv().is_ok() {}

    cx.simulate_event(gpui::PinchEvent {
        position: panel.center(),
        delta: 0.2,
        modifiers: Default::default(),
        phase: TouchPhase::Started,
    });
    cx.simulate_mouse_down(
        panel.center(),
        MouseButton::Navigate(gpui::NavigationDirection::Back),
        Default::default(),
    );
    assert!(
        fixture.commands.try_recv().is_err(),
        "gestures over viewer-info must stay local"
    );

    cx.update(|window, cx| {
        fixture.viewer.update(cx, |view, cx| {
            let mut hit = view.snapshot_hit_target(1);
            assert!(hit.contains_remote_point(pic));
            assert!(!hit.contains_remote_point(panel.center()));
            // Titlebar and top letterbox margin are outside the 16:9 picture in 1000x700.
            assert!(!hit.contains_remote_point(point(px(500.), px(10.))));
            assert!(!hit.contains_remote_point(point(px(500.), canvas.top() + px(2.))));
            hit.toolbar_visible = true;
            assert!(!hit.contains_remote_point(point(px(500.), px(TOOLBAR_HOVER_AREA - 5.))));
            view.toggle_info(window, cx);
        });
    });
    cx.run_until_parked();

    cx.simulate_mouse_move(pic, None, Default::default());
    while fixture.commands.try_recv().is_ok() {}
    for (dir, expected_delta) in [
        (gpui::NavigationDirection::Back, -1.0f32),
        (gpui::NavigationDirection::Forward, 1.0f32),
    ] {
        cx.simulate_mouse_down(pic, MouseButton::Navigate(dir), Default::default());
        assert!(matches!(
            fixture.commands.try_recv().unwrap(),
            ControlMsg::MouseEvent {
                kind: MouseKind::Moved,
                ..
            }
        ));
        assert!(matches!(
            fixture.commands.try_recv().unwrap(),
            ControlMsg::TrackpadGesture {
                kind: GestureKind::NavigateHorizontal,
                phase: GesturePhase::Ended,
                delta,
                ..
            } if delta == expected_delta
        ));
    }
}

#[gpui::test]
fn scroll_wheel_handles_momentum_start_and_zero_delta_ticks(cx: &mut TestAppContext) {
    let (mut fixture, cx) = setup(cx);
    cx.simulate_resize(size(px(1000.), px(700.)));
    cx.run_until_parked();
    let pic = point(px(500.), px(350.));

    cx.simulate_event(gpui::ScrollWheelEvent {
        position: pic,
        delta: gpui::ScrollDelta::Pixels(point(px(0.), px(-10.))),
        touch_phase: TouchPhase::Started,
        modifiers: Default::default(),
    });
    let _ = fixture.commands.try_recv().unwrap(); // MouseEvent
    assert!(matches!(
        fixture.commands.try_recv().unwrap(),
        ControlMsg::ScrollEvent {
            phase: ScrollPhase::Began,
            ..
        }
    ));

    // Stationary zero-delta Moved tick is dropped instead of spamming or ending early.
    cx.simulate_event(gpui::ScrollWheelEvent {
        position: pic,
        delta: gpui::ScrollDelta::Pixels(point(px(0.), px(0.))),
        touch_phase: TouchPhase::Moved,
        modifiers: Default::default(),
    });
    assert!(fixture.commands.try_recv().is_err());

    cx.simulate_event(gpui::ScrollWheelEvent {
        position: pic,
        delta: gpui::ScrollDelta::Pixels(point(px(0.), px(0.))),
        touch_phase: TouchPhase::Ended,
        modifiers: Default::default(),
    });
    let _ = fixture.commands.try_recv().unwrap(); // MouseEvent
    assert!(matches!(
        fixture.commands.try_recv().unwrap(),
        ControlMsg::ScrollEvent {
            phase: ScrollPhase::Ended,
            ..
        }
    ));

    // Momentum begins with GPUI TouchPhase::Moved after fingers lifted.
    cx.simulate_event(gpui::ScrollWheelEvent {
        position: pic,
        delta: gpui::ScrollDelta::Pixels(point(px(0.), px(-8.))),
        touch_phase: TouchPhase::Moved,
        modifiers: Default::default(),
    });
    let _ = fixture.commands.try_recv().unwrap(); // MouseEvent
    assert!(matches!(
        fixture.commands.try_recv().unwrap(),
        ControlMsg::ScrollEvent {
            phase: ScrollPhase::Began,
            ..
        }
    ));

    cx.update(|_, cx| {
        fixture.viewer.update(cx, |view, _| {
            view.handle_mac_gesture(super::gestures::MacGestureEvent::ScrollMomentumEnded);
        });
    });
    assert!(matches!(
        fixture.commands.try_recv().unwrap(),
        ControlMsg::ScrollEvent {
            phase: ScrollPhase::Ended,
            ..
        }
    ));
    assert!(fixture.commands.try_recv().is_err());
}

#[gpui::test]
fn mobile_host_translates_pinch_swipe_and_dock_vertical(cx: &mut TestAppContext) {
    let (mut fixture, cx) = setup(cx);
    cx.simulate_resize(size(px(1000.), px(700.)));
    cx.run_until_parked();
    let pic = point(px(500.), px(350.));
    cx.update(|_, cx| {
        fixture
            .viewer
            .read(cx)
            .engine
            .set_client_mobile_host_for_test(true);
    });
    cx.simulate_mouse_move(pic, None, Default::default());
    while fixture.commands.try_recv().is_ok() {}

    cx.simulate_event(gpui::PinchEvent {
        position: pic,
        delta: 0.0,
        modifiers: Default::default(),
        phase: TouchPhase::Started,
    });
    let ControlMsg::TouchEvent {
        phase: removent_proto::TouchPhase::Down,
        points: start_pts,
    } = fixture.commands.try_recv().unwrap()
    else {
        panic!("expected touch down");
    };
    assert_eq!(start_pts.len(), 2);
    let initial_span = start_pts[1].x_norm - start_pts[0].x_norm;

    cx.simulate_event(gpui::PinchEvent {
        position: pic,
        delta: 0.25,
        modifiers: Default::default(),
        phase: TouchPhase::Moved,
    });
    let ControlMsg::TouchEvent {
        phase: removent_proto::TouchPhase::Move,
        points: move_pts,
    } = fixture.commands.try_recv().unwrap()
    else {
        panic!("expected touch move");
    };
    assert!(move_pts[1].x_norm - move_pts[0].x_norm > initial_span);

    cx.simulate_event(gpui::PinchEvent {
        position: pic,
        delta: 0.0,
        modifiers: Default::default(),
        phase: TouchPhase::Ended,
    });
    assert!(matches!(
        fixture.commands.try_recv().unwrap(),
        ControlMsg::TouchEvent {
            phase: removent_proto::TouchPhase::Up,
            ..
        }
    ));

    cx.update(|_, cx| {
        fixture.viewer.update(cx, |view, _| {
            view.handle_mac_gesture(super::gestures::MacGestureEvent::Swipe { delta: -1.0 });
            view.handle_mac_gesture(super::gestures::MacGestureEvent::Dock {
                kind: GestureKind::DockVertical,
                phase: GesturePhase::Began,
                delta: 0.1,
                velocity: 0.0,
            });
            view.handle_mac_gesture(super::gestures::MacGestureEvent::Dock {
                kind: GestureKind::DockVertical,
                phase: GesturePhase::Changed,
                delta: 0.35,
                velocity: 0.0,
            });
            view.handle_mac_gesture(super::gestures::MacGestureEvent::Dock {
                kind: GestureKind::DockVertical,
                phase: GesturePhase::Ended,
                delta: 0.0,
                velocity: 0.0,
            });
        });
    });
    assert!(matches!(
        fixture.commands.try_recv().unwrap(),
        ControlMsg::SystemAction {
            action: removent_proto::SystemAction::Back
        }
    ));
    assert!(matches!(
        fixture.commands.try_recv().unwrap(),
        ControlMsg::SystemAction {
            action: removent_proto::SystemAction::Recents
        }
    ));
}

#[gpui::test]
fn legacy_rvp_host_maps_gestures_to_shortcuts(cx: &mut TestAppContext) {
    let (mut fixture, cx) = setup(cx);
    cx.simulate_resize(size(px(1000.), px(700.)));
    cx.run_until_parked();
    let pic = point(px(500.), px(350.));
    cx.update(|_, cx| {
        fixture
            .viewer
            .read(cx)
            .engine
            .set_client_trackpad_gestures_for_test(false);
    });
    cx.simulate_mouse_move(pic, None, Default::default());
    while fixture.commands.try_recv().is_ok() {}

    cx.simulate_event(gpui::PinchEvent {
        position: pic,
        delta: 0.0,
        modifiers: Default::default(),
        phase: TouchPhase::Started,
    });
    cx.simulate_event(gpui::PinchEvent {
        position: pic,
        delta: 0.10,
        modifiers: Default::default(),
        phase: TouchPhase::Moved,
    });
    cx.simulate_event(gpui::PinchEvent {
        position: pic,
        delta: 0.0,
        modifiers: Default::default(),
        phase: TouchPhase::Ended,
    });
    let cmds: Vec<_> = std::iter::from_fn(|| fixture.commands.try_recv().ok()).collect();
    assert!(cmds.iter().any(|c| matches!(
        c,
        ControlMsg::KeyEvent {
            vk_code: 0x18,
            modifiers,
            kind: KeyKind::Down,
            ..
        } if modifiers.contains(KeyModifiers::COMMAND)
    )));

    cx.update(|_, cx| {
        fixture.viewer.update(cx, |view, _| {
            view.handle_mac_gesture(super::gestures::MacGestureEvent::Swipe { delta: -1.0 });
            view.handle_mac_gesture(super::gestures::MacGestureEvent::Dock {
                kind: GestureKind::DockHorizontal,
                phase: GesturePhase::Ended,
                delta: 0.5,
                velocity: 1.0,
            });
        });
    });
    let cmds: Vec<_> = std::iter::from_fn(|| fixture.commands.try_recv().ok()).collect();
    assert!(cmds.iter().any(|c| matches!(
        c,
        ControlMsg::KeyEvent {
            vk_code: 0x21,
            modifiers,
            kind: KeyKind::Down,
            ..
        } if modifiers.contains(KeyModifiers::COMMAND)
    )));
    assert!(cmds.iter().any(|c| matches!(
        c,
        ControlMsg::KeyEvent {
            vk_code: 0x7C,
            modifiers,
            kind: KeyKind::Down,
            ..
        } if modifiers.contains(KeyModifiers::CONTROL)
    )));
}
