use super::*;
use removent_proto::{KeyKind, KeyModifiers};

fn key(kind: KeyKind) -> ControlMsg {
    ControlMsg::KeyEvent {
        vk_code: 42,
        modifiers: KeyModifiers::empty(),
        kind,
        unicode: None,
    }
}
fn item(msg: ControlMsg) -> ControlItem {
    ControlItem::Msg(Box::new(msg))
}

#[test]
fn gamepad_copy_cannot_skip_a_press_or_repeat_a_release() {
    let mut order = Order::default();
    let down = ControlMsg::Gamepad(Some(removent_proto::GamepadState {
        buttons: 0x1000,
        rx: 12000,
        ..Default::default()
    }));
    let up = ControlMsg::Gamepad(Some(Default::default()));
    let early_up = input_copy::encode(2, std::slice::from_ref(&up)).unwrap();
    order.accept(&early_up);
    assert_eq!(order.early(), None);
    assert_eq!(
        order.original(item(down.clone())).unwrap(),
        Some(item(down))
    );
    order.accept(&early_up);
    assert_eq!(order.early(), Some(item(up.clone())));
    order.accept(&early_up);
    assert_eq!(order.early(), None);
    assert_eq!(order.original(item(up)).unwrap(), None);
    let detach = ControlMsg::Gamepad(None);
    assert_eq!(
        order.original(item(detach.clone())).unwrap(),
        Some(item(detach))
    );
}

#[test]
fn copies_require_high_base_rtt_or_recent_loss_on_a_non_local_path() {
    let ms = Duration::from_millis;
    assert!(!needs_copy(ms(3), ms(5), true));
    assert!(!needs_copy(ms(80), ms(180), false));
    assert!(needs_copy(ms(80), ms(80), true));
    assert!(needs_copy(ms(120), ms(122), false));
}

#[test]
fn duplicates_never_skip_barriers_or_replay_key_transitions() {
    let mut order = Order::default();
    let pair = [key(KeyKind::Down), key(KeyKind::Up)];
    let wire = input_copy::encode(2, &pair).unwrap();
    order.accept(&wire);
    assert_eq!(order.early(), None);
    let geometry = ControlMsg::FrameGeometry {
        width: 1440,
        height: 900,
    };
    assert_eq!(
        order.original(item(geometry.clone())).unwrap(),
        Some(item(geometry))
    );
    order.accept(&wire);
    assert_eq!(order.early(), Some(item(pair[0].clone())));
    assert_eq!(order.early(), Some(item(pair[1].clone())));
    order.accept(&wire);
    assert_eq!(order.early(), None);
    let ping = ControlMsg::Ping { ts_us: 1 };
    assert_eq!(
        order.original(item(ping.clone())).unwrap(),
        Some(item(ping))
    );
    for event in pair {
        assert_eq!(order.original(item(event)).unwrap(), None);
    }
    order.accept(&wire);
    assert_eq!(order.early(), None);
    assert!(order.ahead.is_empty());
}

#[test]
fn reliable_prefix_can_overlap_a_copy_but_conflicting_events_fail_closed() {
    let mut order = Order::default();
    let pair = [key(KeyKind::Down), key(KeyKind::Up)];
    let wire = input_copy::encode(1, &pair).unwrap();
    assert_eq!(
        order.original(item(pair[0].clone())).unwrap(),
        Some(item(pair[0].clone()))
    );
    order.accept(&wire);
    assert_eq!(order.early(), Some(item(pair[1].clone())));
    assert!(order.original(item(pair[0].clone())).is_err());
}

#[test]
fn unconfirmed_input_is_bounded_even_if_reliable_delivery_stalls() {
    let mut order = Order::default();
    for seq in 1..=64 {
        order.accept(&input_copy::encode(seq, &[key(KeyKind::Down)]).unwrap());
        assert_eq!(order.early().is_some(), seq <= MAX_AHEAD as u64);
    }
    for _ in 0..MAX_AHEAD {
        assert_eq!(order.original(item(key(KeyKind::Down))).unwrap(), None);
    }
    assert!(order.original(item(key(KeyKind::Up))).unwrap().is_some());
}

#[tokio::test]
async fn tcp_uses_only_the_reliable_stream() {
    let (s, _peer) = tokio::io::duplex(64);
    let conn = RvpConnection::from_tcp(crate::TcpMuxConnection::new(s, true, Vec::new()));
    assert!(Receiver::new(conn.clone()).is_none());
    assert!(Sender::new(conn).is_none());
}
