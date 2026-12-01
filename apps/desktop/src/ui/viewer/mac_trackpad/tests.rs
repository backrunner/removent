use super::super::gestures::MacGestureEvent;
use super::dock_tap::{
    CG_PHASE_BEGAN, CG_PHASE_CANCELLED, CG_PHASE_CHANGED, CG_PHASE_ENDED, CGS_EVENT_DOCK_CONTROL,
    CGS_EVENT_GESTURE, DockRawEvent, DockTapMachine, HID_TYPE_DOCK_SWIPE, TAP_DISABLED_BY_TIMEOUT,
};
use removent_proto::{GestureKind, GesturePhase};

fn dock_event(phase: i64, axis: i64, progress: f64, ts_ns: u64) -> DockRawEvent {
    DockRawEvent {
        event_type: CGS_EVENT_DOCK_CONTROL,
        source_pid: 0,
        source_user_data: 0,
        hid_type: HID_TYPE_DOCK_SWIPE,
        motion: axis,
        progress,
        phase,
        timestamp_ns: ts_ns,
    }
}

fn companion_event() -> DockRawEvent {
    DockRawEvent {
        event_type: CGS_EVENT_GESTURE,
        source_pid: 0,
        source_user_data: 0,
        hid_type: 0,
        motion: 0,
        progress: 0.0,
        phase: 0,
        timestamp_ns: 0,
    }
}

#[test]
fn captures_dock_swipe_emits_incremental_deltas_and_suppresses_companions() {
    let mut machine = DockTapMachine::default();

    let began = machine.process(
        &dock_event(CG_PHASE_BEGAN, 1, 0.10, 1_000_000),
        || Some(42),
        || false,
    );
    assert!(began.suppress);
    assert_eq!(began.target_id, Some(42));
    assert_eq!(
        began.event,
        Some(MacGestureEvent::Dock {
            kind: GestureKind::DockHorizontal,
            phase: GesturePhase::Began,
            delta: 0.10,
            velocity: 0.0,
        })
    );

    assert!(
        machine
            .process(&companion_event(), || None, || false)
            .suppress
    );

    let changed = machine.process(
        &dock_event(CG_PHASE_CHANGED, 1, 0.35, 11_000_000),
        || None,
        || false,
    );
    assert!(changed.suppress);
    assert_eq!(changed.target_id, Some(42));
    match changed.event {
        Some(MacGestureEvent::Dock {
            kind: GestureKind::DockHorizontal,
            phase: GesturePhase::Changed,
            delta,
            velocity,
        }) => {
            assert!((delta - 0.25).abs() < 1e-5, "{delta}");
            assert_eq!(velocity, 0.0);
        }
        other => panic!("unexpected event: {other:?}"),
    }

    let ended = machine.process(
        &dock_event(CG_PHASE_ENDED, 1, 0.45, 21_000_000),
        || None,
        || false,
    );
    assert!(ended.suppress);
    match ended.event {
        Some(MacGestureEvent::Dock {
            kind: GestureKind::DockHorizontal,
            phase: GesturePhase::Ended,
            delta,
            velocity,
        }) => {
            assert!((delta - 0.10).abs() < 1e-5, "{delta}");
            assert!(
                velocity > 0.0,
                "expected positive exit velocity, got {velocity}"
            );
        }
        other => panic!("unexpected event: {other:?}"),
    }

    // The companion CGS=29 right after Ended must still be suppressed, once.
    assert!(
        machine
            .process(&companion_event(), || None, || false)
            .suppress
    );
    assert!(
        !machine
            .process(&companion_event(), || None, || false)
            .suppress
    );
}

#[test]
fn outside_hit_and_expose_active_pass_through_unsuppressed() {
    let mut machine = DockTapMachine::default();

    let outside = machine.process(&dock_event(CG_PHASE_BEGAN, 2, 0.2, 100), || None, || false);
    assert!(!outside.suppress);
    assert_eq!(outside.event, None);
    assert!(
        !machine
            .process(&companion_event(), || None, || false)
            .suppress
    );

    let expose = machine.process(
        &dock_event(CG_PHASE_BEGAN, 2, 0.2, 200),
        || Some(7),
        || true,
    );
    assert!(!expose.suppress);
    assert_eq!(expose.event, None);
    assert!(
        !machine
            .process(&companion_event(), || None, || false)
            .suppress
    );
}

#[test]
fn same_machine_loopback_passes_through_without_cancelling_active_capture() {
    removent_input::origin::prepare();
    let mut machine = DockTapMachine::default();

    let began = machine.process(
        &dock_event(CG_PHASE_BEGAN, 3, 0.1, 100),
        || Some(9),
        || false,
    );
    assert!(began.suppress);

    let mut synthetic = dock_event(CG_PHASE_BEGAN, 3, 0.4, 200);
    synthetic.source_pid = 1234;
    let loopback = machine.process(&synthetic, || Some(9), || false);
    assert!(!loopback.suppress);
    assert_eq!(loopback.event, None);

    let mut injector = removent_input::gesture::GestureInjector::default();
    let (_, built) = injector
        .build_events(
            GestureKind::DockPinch,
            GesturePhase::Began,
            0.2,
            0.0,
            removent_proto::KeyModifiers::empty(),
        )
        .unwrap()
        .into_iter()
        .next()
        .unwrap();
    let marked = DockRawEvent {
        source_pid: built.get_int(super::dock_tap::FIELD_SOURCE_PID),
        source_user_data: built.get_int(super::dock_tap::FIELD_SOURCE_USER_DATA),
        ..dock_event(CG_PHASE_ENDED, 3, 0.5, 300)
    };
    assert!(removent_input::origin::is_our_source(
        marked.source_user_data,
        marked.source_pid,
    ));
    assert!(!machine.process(&marked, || None, || false).suppress);

    // Original physical capture is still intact and ends normally.
    let ended = machine.process(
        &dock_event(CG_PHASE_CANCELLED, 3, 0.1, 400),
        || None,
        || false,
    );
    assert!(ended.suppress);
    assert_eq!(
        ended.event,
        Some(MacGestureEvent::Dock {
            kind: GestureKind::DockPinch,
            phase: GesturePhase::Cancelled,
            delta: 0.0,
            velocity: 0.0,
        })
    );
}

#[test]
fn tap_disabled_resets_tracking_and_requests_reenable() {
    let mut machine = DockTapMachine::default();
    let began = machine.process(
        &dock_event(CG_PHASE_BEGAN, 1, 0.1, 100),
        || Some(3),
        || false,
    );
    assert!(began.suppress);

    let timeout = machine.process(
        &DockRawEvent {
            event_type: TAP_DISABLED_BY_TIMEOUT,
            ..dock_event(0, 0, 0.0, 200)
        },
        || None,
        || false,
    );
    assert!(!timeout.suppress);
    assert!(timeout.reenable_tap);
    assert_eq!(timeout.target_id, Some(3));
    assert_eq!(
        timeout.event,
        Some(MacGestureEvent::Dock {
            kind: GestureKind::DockHorizontal,
            phase: GesturePhase::Cancelled,
            delta: 0.0,
            velocity: 0.0,
        })
    );
}
