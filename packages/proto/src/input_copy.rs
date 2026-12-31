//! Small, optional copies of ordered input transitions. The reliable
//! control stream remains authoritative and carries every event unchanged.
use crate::{
    ControlDecodeOutcome, ControlMsg, MouseKind, STREAM_TYPE_INPUT_COPY, decode_control,
    encode_control,
};

pub const MAX_EVENTS: usize = 8;
pub const MAX_BYTES: usize = 384;

/// Count messages at the stream boundary, after motion coalescing. Only
/// telemetry can be overtaken. The separate clipboard stream never enters
/// this count. An unknown in-band control message consumes one position.
pub fn ordered(msg: &ControlMsg) -> bool {
    !matches!(
        msg,
        ControlMsg::Ping { .. }
            | ControlMsg::Pong { .. }
            | ControlMsg::StatsReport { .. }
            | ControlMsg::VideoDelivery(_)
            | ControlMsg::VideoRepair { .. }
    )
}

pub fn eligible(msg: &ControlMsg) -> bool {
    match msg {
        ControlMsg::KeyEvent { .. } => true,
        ControlMsg::Gamepad(state) => state.is_none_or(|pad| pad.valid()),
        ControlMsg::MouseEvent {
            x_px, y_px, kind, ..
        } => {
            x_px.is_finite()
                && y_px.is_finite()
                && matches!(
                    kind,
                    MouseKind::LeftDown
                        | MouseKind::LeftUp
                        | MouseKind::MiddleDown
                        | MouseKind::MiddleUp
                        | MouseKind::RightDown
                        | MouseKind::RightUp
                )
        }
        _ => false,
    }
}

/// A big-endian starting sequence followed by consecutive framed controls.
pub fn encode(first: u64, events: &[ControlMsg]) -> Option<Vec<u8>> {
    if first == 0 || events.is_empty() || events.len() > MAX_EVENTS {
        return None;
    }
    first.checked_add(events.len() as u64)?;
    let mut packet = vec![STREAM_TYPE_INPUT_COPY];
    packet.extend_from_slice(&first.to_be_bytes());
    for event in events {
        if !eligible(event) {
            return None;
        }
        packet.extend(encode_control(event).ok()?);
    }
    (packet.len() <= MAX_BYTES).then_some(packet)
}

pub fn decode(packet: &[u8]) -> Option<(u64, Vec<ControlMsg>)> {
    if !(10..=MAX_BYTES).contains(&packet.len()) || packet[0] != STREAM_TYPE_INPUT_COPY {
        return None;
    }
    let first = u64::from_be_bytes(packet[1..9].try_into().ok()?);
    let mut wire = &packet[9..];
    let mut events = Vec::new();
    while !wire.is_empty() {
        // Refuse variable-length clipboard/file payloads before deserialization.
        if events.len() == MAX_EVENTS || !matches!(wire.get(4), Some(11 | 13 | 38)) {
            return None;
        }
        let (ControlDecodeOutcome::Msg(msg), used) = decode_control(wire).ok()? else {
            return None;
        };
        if !eligible(&msg) || encode_control(&msg).ok()?.as_slice() != &wire[..used] {
            return None;
        }
        events.push(*msg);
        wire = &wire[used..];
    }
    first.checked_add(events.len() as u64)?;
    (first > 0).then_some((first, events))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{KeyKind, KeyModifiers};
    #[test]
    fn copy_wire_is_bounded_and_only_carries_transitions() {
        let key = ControlMsg::KeyEvent {
            vk_code: 9,
            modifiers: KeyModifiers::SHIFT,
            kind: KeyKind::Up,
            unicode: Some('字'),
        };
        let mouse = ControlMsg::MouseEvent {
            display_id: 5,
            x_px: 7.,
            y_px: 20.,
            buttons: 1,
            kind: MouseKind::LeftDown,
        };
        let pair = [key.clone(), mouse];
        let wire = encode(18, &pair).unwrap();
        assert_eq!(decode(&wire), Some((18, pair.to_vec())));
        assert!(decode(&wire[..wire.len() - 1]).is_none());
        assert!(encode(0, &pair).is_none());
        assert!(encode(1, &vec![key; MAX_EVENTS + 1]).is_none());
        let barrier = ControlMsg::FrameGeometry {
            width: 320,
            height: 240,
        };
        assert!(ordered(&barrier));
        assert!(encode(1, &[barrier]).is_none());
        let mut invalid = wire.clone();
        invalid.extend(encode_control(&ControlMsg::KeyframeRequest).unwrap());
        assert!(decode(&invalid).is_none());
        invalid.resize(MAX_BYTES + 1, 0);
        assert!(decode(&invalid).is_none());
    }
}
