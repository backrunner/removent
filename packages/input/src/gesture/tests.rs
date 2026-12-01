use super::*;

#[test]
fn magnify_rotate_smart_zoom_and_navigate_build_marked_events() {
    let mut injector = GestureInjector::default();

    let zoom = injector
        .build_events(
            GestureKind::Magnify,
            GesturePhase::Changed,
            0.15,
            0.0,
            KeyModifiers::empty(),
        )
        .unwrap();
    assert_eq!(zoom.len(), 1);
    assert!(matches!(zoom[0].0, CGEventTapLocation::HID));
    assert_eq!(zoom[0].1.event_type(), CGS_EVENT_GESTURE);
    assert_eq!(zoom[0].1.get_int(FIELD_GESTURE_HID_TYPE), HID_TYPE_ZOOM);
    assert_eq!(zoom[0].1.get_int(FIELD_GESTURE_PHASE), CG_PHASE_CHANGED);
    assert!((zoom[0].1.get_double(FIELD_ZOOM_VALUE) - 0.15).abs() < 1e-6);
    assert!(unsafe { crate::origin::is_our_raw(zoom[0].1.as_ptr()) });

    let rot = injector
        .build_events(
            GestureKind::Rotate,
            GesturePhase::Changed,
            -12.5,
            0.0,
            KeyModifiers::SHIFT,
        )
        .unwrap();
    assert_eq!(rot[0].1.get_int(FIELD_GESTURE_HID_TYPE), HID_TYPE_ROTATION);
    assert!((rot[0].1.get_double(FIELD_ROTATION_VALUE) + 12.5).abs() < 1e-6);
    assert!(unsafe { crate::origin::is_our_raw(rot[0].1.as_ptr()) });

    assert!(
        injector
            .build_events(
                GestureKind::SmartZoom,
                GesturePhase::Began,
                0.0,
                0.0,
                KeyModifiers::empty()
            )
            .unwrap()
            .is_empty()
    );
    let smart = injector
        .build_events(
            GestureKind::SmartZoom,
            GesturePhase::Ended,
            0.0,
            0.0,
            KeyModifiers::empty(),
        )
        .unwrap();
    assert_eq!(
        smart[0].1.get_int(FIELD_GESTURE_HID_TYPE),
        HID_TYPE_ZOOM_TOGGLE
    );
    assert!(unsafe { crate::origin::is_our_raw(smart[0].1.as_ptr()) });

    let nav_back = injector
        .build_events(
            GestureKind::NavigateHorizontal,
            GesturePhase::Ended,
            -1.0,
            0.0,
            KeyModifiers::empty(),
        )
        .unwrap();
    assert_eq!(nav_back.len(), 2);
    assert_eq!(nav_back[0].1.get_int(FIELD_GESTURE_PHASE), CG_PHASE_BEGAN);
    assert_eq!(nav_back[1].1.get_int(FIELD_GESTURE_PHASE), CG_PHASE_ENDED);
    assert_eq!(nav_back[1].1.get_int(FIELD_SWIPE_MASK), NAV_SWIPE_LEFT);
    assert!(unsafe { crate::origin::is_our_raw(nav_back[1].1.as_ptr()) });

    let nav_fwd = injector
        .build_events(
            GestureKind::NavigateHorizontal,
            GesturePhase::Ended,
            1.0,
            0.0,
            KeyModifiers::empty(),
        )
        .unwrap();
    assert_eq!(nav_fwd[1].1.get_int(FIELD_SWIPE_MASK), NAV_SWIPE_RIGHT);
}

#[test]
fn dock_swipe_state_tracks_progress_and_downgrades_reversals_to_cancelled() {
    let mut state = DockSwipeState::default();
    assert_eq!(
        state.advance(GestureKind::DockHorizontal, GesturePhase::Began, 0.1, 0.0),
        Some((CG_PHASE_BEGAN, 0.1, 0.0))
    );
    // Zero-delta changed ticks are skipped.
    assert_eq!(
        state.advance(GestureKind::DockHorizontal, GesturePhase::Changed, 0.0, 0.0),
        None
    );
    assert_eq!(
        state.advance(
            GestureKind::DockHorizontal,
            GesturePhase::Changed,
            0.25,
            0.0
        ),
        Some((CG_PHASE_CHANGED, 0.35, 0.0))
    );
    assert_eq!(
        state.advance(GestureKind::DockHorizontal, GesturePhase::Ended, 0.0, 0.0),
        Some((CG_PHASE_ENDED, 0.35, 25.0))
    );

    // Reversal: net positive offset ending on a negative step becomes Cancelled.
    assert_eq!(
        state.advance(GestureKind::DockVertical, GesturePhase::Began, 0.5, 0.0),
        Some((CG_PHASE_BEGAN, 0.5, 0.0))
    );
    assert_eq!(
        state.advance(GestureKind::DockVertical, GesturePhase::Ended, -0.1, 0.0),
        Some((CG_PHASE_CANCELLED, 0.4, -10.0))
    );
}

#[test]
fn dock_events_preserve_origin_marker_for_both_macos_27_and_legacy_paths() {
    for use_iohid_payload in [false, true] {
        for natural_scrolling in [false, true] {
            let events = build_dock_events(
                1,
                CG_PHASE_ENDED,
                0.42,
                12.0,
                0,
                use_iohid_payload,
                natural_scrolling,
            )
            .unwrap();
            assert_eq!(events.len(), 2);
            for (loc, ev) in &events {
                assert!(matches!(loc, CGEventTapLocation::Session));
                assert!(unsafe { crate::origin::is_our_raw(ev.as_ptr()) });
            }
            assert_eq!(events[0].1.get_int(FIELD_CGS_EVENT_TYPE), 30);
            assert_eq!(events[1].1.get_int(FIELD_CGS_EVENT_TYPE), 29);
            let expected_sign = if use_iohid_payload && natural_scrolling {
                -0.42
            } else {
                0.42
            };
            assert!((events[0].1.get_double(FIELD_SWIPE_PROGRESS) - expected_sign).abs() < 1e-6);
        }
    }
}

#[test]
fn iohid_payload_serializes_expected_length_and_fixed_point_values() {
    let ev = make_base_event(CGS_EVENT_DOCK_CONTROL, 0).unwrap();
    ev.set_int(FIELD_GESTURE_PHASE, CG_PHASE_ENDED);
    ev.set_int(FIELD_SWIPE_MOTION, 1);
    ev.set_double(FIELD_SWIPE_PROGRESS, -0.5);
    ev.set_double(FIELD_SWIPE_POS_X, 0.1);
    ev.set_double(FIELD_SWIPE_VEL_X, 1.0);
    let payload = generate_iohid_payload(&ev);
    assert_eq!(payload.len(), 28 + 40 + 28);
    // Header event_count = 2 at offset 24.
    assert_eq!(u32::from_le_bytes(payload[24..28].try_into().unwrap()), 2);
    // Fluid gesture swipe_progress = -0.5 * 65536 = -32768 at offset 28 + 36 = 64.
    assert_eq!(
        i32::from_le_bytes(payload[64..68].try_into().unwrap()),
        -32768
    );
}
