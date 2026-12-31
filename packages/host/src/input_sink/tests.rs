use super::*;

#[cfg(target_os = "macos")]
#[test]
fn macos_gamepad_is_receive_only() {
    let input = RealInputSink::new().for_session().unwrap();
    assert_eq!(
        input.gamepad_features(),
        removent_proto::feature_bits::LOCAL_GAMEPAD
    );
    let mut device = input.gamepad_backend().unwrap();
    assert!(device.write(Some(Default::default())).is_err());
    assert!(device.write(None).is_ok());
}

#[test]
fn login_window_never_exposes_or_creates_gamepads() {
    let input = RealInputSink::for_login_window().for_session().unwrap();
    assert_eq!(input.gamepad_features(), 0);
    assert!(input.gamepad_backend().is_none());
}

#[test]
fn release_after_resize_keeps_the_same_relative_position() {
    let sink = RecorderInputSink::default();
    let mut tracker = InputReleaseTracker::default();
    tracker.note_mouse(1, 160., 120., MouseKind::LeftDown);
    tracker.rescale_position((320, 240), (160, 120));
    tracker.release_all(&sink);
    assert!(matches!(
        sink.events.lock().unwrap()[0],
        RecordedInput::Mouse {
            x: 80.,
            y: 60.,
            kind: MouseKind::LeftUp,
            ..
        }
    ));
}

#[test]
fn moved_with_left_button_becomes_left_drag() {
    assert_eq!(
        drag_kind_for(BUTTON_LEFT, MouseKind::Moved),
        MouseKind::LeftDragged
    );
    assert_eq!(
        drag_kind_for(BUTTON_RIGHT, MouseKind::Moved),
        MouseKind::RightDragged
    );
    assert_eq!(
        drag_kind_for(BUTTON_MIDDLE, MouseKind::Moved),
        MouseKind::MiddleDragged
    );
    assert_eq!(drag_kind_for(0, MouseKind::Moved), MouseKind::Moved);
}

#[test]
fn non_moved_kinds_pass_through() {
    assert_eq!(
        drag_kind_for(BUTTON_LEFT, MouseKind::LeftDown),
        MouseKind::LeftDown
    );
    assert_eq!(drag_kind_for(0, MouseKind::RightUp), MouseKind::RightUp);
}

#[test]
fn takeover_held_state_ignores_latched_caps_lock_but_tracks_gestures() {
    let mut t = InputReleaseTracker::default();
    t.note_key(0x39, KeyModifiers::CAPS_LOCK, KeyKind::FlagsChanged);
    assert!(!t.has_held_input());
    t.note_key(0x38, KeyModifiers::SHIFT, KeyKind::FlagsChanged);
    assert!(t.has_held_input());
    t.note_key(0x38, KeyModifiers::empty(), KeyKind::FlagsChanged);
    assert!(!t.has_held_input());
    t.note_scroll(1, ScrollPhase::Began);
    assert!(t.has_held_input());
    t.note_scroll(1, ScrollPhase::Ended);
    assert!(!t.has_held_input());
    t.note_gesture(1, GestureKind::DockHorizontal, GesturePhase::Began);
    assert!(t.has_held_input());
    t.note_gesture(1, GestureKind::DockHorizontal, GesturePhase::Ended);
    assert!(!t.has_held_input());
}

#[test]
fn release_tracker_replays_held_keys_and_buttons() {
    let sink = RecorderInputSink::default();
    let mut t = InputReleaseTracker::default();
    t.note_key(0x00, KeyModifiers::empty(), KeyKind::Down);
    t.note_key(0x01, KeyModifiers::empty(), KeyKind::Down);
    t.note_key(0x01, KeyModifiers::empty(), KeyKind::Up); // released before teardown: not replayed
    t.note_mouse(7, 10.0, 20.0, MouseKind::LeftDown);
    t.note_mouse(7, 12.0, 24.0, MouseKind::Moved);
    t.release_all(&sink);

    let events = sink.events.lock().unwrap();
    assert!(events.iter().any(|e| matches!(
        e,
        RecordedInput::Key {
            vk: 0x00,
            kind: KeyKind::Up,
            ..
        }
    )));
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, RecordedInput::Key { vk: 0x01, .. }))
    );
    assert!(events.iter().any(|e| matches!(
        e,
        RecordedInput::Mouse {
            display_id: 7,
            kind: MouseKind::LeftUp,
            x,
            y,
            ..
        } if *x == 12.0 && *y == 24.0
    )));
    drop(events);

    // State is cleared: a second release_all injects nothing.
    t.release_all(&sink);
    assert_eq!(sink.events.lock().unwrap().len(), 2);
}

#[test]
fn release_tracker_replays_held_modifiers() {
    let sink = RecorderInputSink::default();
    let mut t = InputReleaseTracker::default();
    // Shift down (0x38 with SHIFT set), Command down (0x37), Shift up again.
    t.note_key(0x38, KeyModifiers::SHIFT, KeyKind::FlagsChanged);
    t.note_key(0x37, KeyModifiers::COMMAND, KeyKind::FlagsChanged);
    t.note_key(0x38, KeyModifiers::empty(), KeyKind::FlagsChanged);
    t.release_all(&sink);

    let events = sink.events.lock().unwrap();
    // Only Command is still held: exactly one release, as a FlagsChanged
    // with the flag cleared (direction inferred as up by inject_key).
    assert_eq!(events.len(), 1);
    assert!(matches!(
        events[0],
        RecordedInput::Key {
            vk: 0x37,
            mods,
            kind: KeyKind::FlagsChanged,
            ..
        } if mods == KeyModifiers::empty()
    ));
}

#[test]
fn release_tracker_cancels_active_touches_and_gestures_on_drop() {
    let sink = RecorderInputSink::default();
    let mut t = InputReleaseTracker::default();
    let pt = TouchPoint {
        id: 7,
        x_norm: 32768,
        y_norm: 16384,
        pressure: 128,
    };
    t.note_touch(TouchPhase::Down, &[pt]);
    t.note_gesture(2, GestureKind::Magnify, GesturePhase::Changed);
    assert!(t.has_held_input());
    t.release_all(&sink);
    assert!(!t.has_held_input());
    let events = sink.events.lock().unwrap();
    assert!(events.iter().any(|e| matches!(
        e,
        RecordedInput::Gesture {
            display_id: 2,
            kind: GestureKind::Magnify,
            phase: GesturePhase::Cancelled,
            ..
        }
    )));
    assert!(events.iter().any(|e| matches!(
        e,
        RecordedInput::Touch { phase: TouchPhase::Cancel, points } if points == &[pt]
    )));
}
