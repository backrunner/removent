use super::*;
use tokio::io::AsyncReadExt;

#[test]
fn unicode_and_named_keys_use_x11_encoding() {
    let mods = KeyModifiers::empty();
    assert_eq!(keysym_for_key(u16::MAX, mods, Some('中')), 0x0100_4e2d);
    assert_eq!(keysym_for_key(u16::MAX, mods, Some('😀')), 0x0101_f600);
    assert_eq!(keysym_for_key(0x0e, mods, Some('é')), 0xe9);
    assert_eq!(keysym_for_key(0x24, mods, Some('\r')), 0xff0d);
    assert_eq!(keysym_for_key(0x7b, mods, Some('\u{f702}')), 0xff51);
}

#[tokio::test]
async fn release_and_repeat_keep_original_keysym_after_modifiers_change() {
    for (vk, character, expected) in [(0x00, 'A', 0x41u32), (0x0e, '中', 0x0100_4e2d)] {
        let mut input = InputState::default();
        let mut bytes = Vec::new();
        for (kind, modifiers, unicode) in [
            (KeyKind::Down, KeyModifiers::SHIFT, Some(character)),
            (KeyKind::Down, KeyModifiers::empty(), Some('a')),
            (KeyKind::Up, KeyModifiers::empty(), None),
        ] {
            write_command(
                &mut bytes,
                ControlMsg::KeyEvent {
                    vk_code: vk,
                    modifiers,
                    kind,
                    unicode,
                },
                &mut input,
            )
            .await
            .unwrap();
        }
        assert_eq!(bytes.len(), 24);
        for (packet, down) in bytes.as_chunks::<8>().0.iter().zip([1, 1, 0]) {
            assert_eq!(packet[1], down);
            assert_eq!(&packet[4..], &expected.to_be_bytes());
        }
        assert!(input.pressed_keys.is_empty());
    }
}

#[tokio::test]
async fn unicode_only_text_completes_each_character_without_keyup() {
    let mut input = InputState::default();
    let mut bytes = Vec::new();
    for character in ['中', '文'] {
        write_command(
            &mut bytes,
            ControlMsg::KeyEvent {
                vk_code: u16::MAX,
                modifiers: KeyModifiers::empty(),
                kind: KeyKind::Down,
                unicode: Some(character),
            },
            &mut input,
        )
        .await
        .unwrap();
    }
    assert_eq!(bytes.len(), 32);
    for (pair, expected) in bytes
        .as_chunks::<16>()
        .0
        .iter()
        .zip([0x0100_4e2du32, 0x0100_6587])
    {
        assert_eq!(pair[1], 1);
        assert_eq!(pair[9], 0);
        assert_eq!(&pair[4..8], &expected.to_be_bytes());
        assert_eq!(&pair[12..16], &expected.to_be_bytes());
    }
    assert!(input.pressed_keys.is_empty());
}

#[tokio::test]
async fn scrolling_preserves_held_buttons_on_both_axes() {
    for (buttons, held, kind) in [
        (1, 1, removent_proto::MouseKind::LeftDown),
        (2, 4, removent_proto::MouseKind::RightDown),
        (4, 2, removent_proto::MouseKind::MiddleDown),
        (3, 5, removent_proto::MouseKind::RightDown),
    ] {
        let mut input = InputState::default();
        let mut bytes = Vec::new();
        write_command(
            &mut bytes,
            ControlMsg::MouseEvent {
                display_id: 0,
                x_px: 10.,
                y_px: 20.,
                buttons,
                kind,
            },
            &mut input,
        )
        .await
        .unwrap();
        bytes.clear();
        write_command(
            &mut bytes,
            ControlMsg::ScrollEvent {
                display_id: 0,
                dx_mm: 3.,
                dy_mm: -3.,
                phase: removent_proto::ScrollPhase::Changed,
            },
            &mut input,
        )
        .await
        .unwrap();
        assert_eq!(bytes.len(), 24);
        for (packet, mask) in bytes
            .as_chunks::<6>()
            .0
            .iter()
            .zip([held | 8, held, held | 64, held])
        {
            assert_eq!(*packet, [5, mask, 0, 10, 0, 20]);
        }
    }
}

#[tokio::test]
async fn scroll_direction_is_encoded_as_rfb_button_four_or_five() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let client = tokio::net::TcpStream::connect(listener.local_addr().unwrap())
        .await
        .unwrap();
    let (mut server, _) = listener.accept().await.unwrap();
    let (_, mut writer) = client.into_split();
    let mut input = InputState {
        last_x: 10,
        last_y: 20,
        ..Default::default()
    };
    for (delta, button) in [(-3., 8), (3., 16)] {
        write_command(
            &mut writer,
            ControlMsg::ScrollEvent {
                display_id: 0,
                dx_mm: 0.,
                dy_mm: delta,
                phase: removent_proto::ScrollPhase::Changed,
            },
            &mut input,
        )
        .await
        .unwrap();
        let mut bytes = [0; 12];
        tokio::time::timeout(
            std::time::Duration::from_secs(2),
            server.read_exact(&mut bytes),
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(bytes, [5, button, 0, 10, 0, 20, 5, 0, 0, 10, 0, 20]);
    }
}

#[tokio::test]
async fn trackpad_magnify_and_dock_translate_to_rfb_shortcuts() {
    let mut input = InputState {
        last_x: 10,
        last_y: 20,
        ..Default::default()
    };
    let mut bytes = Vec::new();
    write_command(
        &mut bytes,
        ControlMsg::TrackpadGesture {
            display_id: 0,
            kind: GestureKind::Magnify,
            phase: GesturePhase::Changed,
            delta: 0.10,
            velocity: 0.0,
        },
        &mut input,
    )
    .await
    .unwrap();
    // Ctrl down (8B) + wheel4 down/up (12B) + Ctrl up (8B) = 28 bytes.
    assert_eq!(bytes.len(), 28);
    assert_eq!(&bytes[0..8], &[4, 1, 0, 0, 0x00, 0x00, 0xff, 0xe3]);
    assert_eq!(&bytes[8..20], &[5, 8, 0, 10, 0, 20, 5, 0, 0, 10, 0, 20]);
    assert_eq!(&bytes[20..28], &[4, 0, 0, 0, 0x00, 0x00, 0xff, 0xe3]);

    bytes.clear();
    write_command(
        &mut bytes,
        ControlMsg::TrackpadGesture {
            display_id: 0,
            kind: GestureKind::DockVertical,
            phase: GesturePhase::Ended,
            delta: 0.5,
            velocity: 0.0,
        },
        &mut input,
    )
    .await
    .unwrap();
    // Ctrl down + Up down + Up up + Ctrl up = 32 bytes.
    assert_eq!(bytes.len(), 32);
    assert_eq!(&bytes[8..16], &[4, 1, 0, 0, 0x00, 0x00, 0xff, 0x52]);
}
