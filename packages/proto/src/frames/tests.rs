use super::*;

fn sample_video() -> VideoFrameHeader {
    VideoFrameHeader {
        frame_id: 0x1122_3344_5566_7788,
        pts_us: -123_456,
        flags: video_flags::KEYFRAME | video_flags::CONFIG_CHANGED,
        codec: CodecId::Hevc,
        width: 2560,
        height: 1440,
        payload_len: 5,
    }
}

#[test]
fn geometry_is_appended_and_roundtrips() {
    let msg = ControlMsg::FrameGeometry {
        width: 960,
        height: 540,
    };
    let wire = encode_control(&msg).unwrap();
    assert_eq!(wire[4], 26);
    assert_eq!(
        decode_control(&wire).unwrap().0,
        ControlDecodeOutcome::Msg(Box::new(msg))
    );
}

#[test]
fn video_header_roundtrip() {
    let h = sample_video();
    let buf = build_video_frame(&h, b"HELLO");
    assert_eq!(buf.len(), VIDEO_HEADER_LEN + 5);
    // u16/u32 fields are little-endian per protocol.md §6.1.
    assert_eq!(&buf[19..21], &2560u16.to_le_bytes());
    assert_eq!(&buf[21..23], &1440u16.to_le_bytes());
    assert_eq!(&buf[23..27], &5u32.to_le_bytes());
    let (parsed, consumed) = parse_video_header(&buf).unwrap();
    assert_eq!(consumed, VIDEO_HEADER_LEN);
    assert_eq!(parsed, h);
    assert!(parsed.is_keyframe() && parsed.config_changed());
}

#[test]
fn av1_video_header_roundtrip() {
    let h = VideoFrameHeader {
        frame_id: 9,
        pts_us: 123,
        flags: video_flags::KEYFRAME,
        codec: CodecId::Av1,
        width: 320,
        height: 240,
        payload_len: 3,
    };
    let buf = build_video_frame(&h, &[0x0a, 0x01, 0x00]);
    let (parsed, consumed) = parse_video_header(&buf).unwrap();
    assert_eq!(consumed, VIDEO_HEADER_LEN);
    assert_eq!(parsed, h);
}

#[test]
fn video_header_rejects_bad_type_and_codec() {
    let mut buf = build_video_frame(&sample_video(), b"HELLO");
    buf[0] = 0x02;
    assert!(matches!(
        parse_video_header(&buf),
        Err(FrameError::InvalidStreamType(_))
    ));
    let mut buf2 = build_video_frame(&sample_video(), b"HELLO");
    buf2[18] = 0x7f;
    assert!(matches!(
        parse_video_header(&buf2),
        Err(FrameError::InvalidCodec(_))
    ));
}

#[test]
fn audio_header_roundtrip() {
    let h = AudioPacketHeader {
        seq: 0xBEEF,
        pts_us: 999_999,
        flags: audio_flags::DTX,
        payload_len: 3,
    };
    let buf = build_audio_packet(&h, &[1, 2, 3]);
    assert_eq!(buf.len(), AUDIO_HEADER_LEN + 3);
    // u16 fields are little-endian per protocol.md §6.2.
    assert_eq!(&buf[1..3], &0xBEEFu16.to_le_bytes());
    assert_eq!(&buf[12..14], &3u16.to_le_bytes());
    let (parsed, consumed) = parse_audio_header(&buf).unwrap();
    assert_eq!(consumed, AUDIO_HEADER_LEN);
    assert!(matches!(parsed, ref p if *p == h));
    assert!(parsed.is_dtx());
}

#[test]
fn control_encode_decode_roundtrip() {
    use crate::msg::*;
    let msgs = vec![
        ControlMsg::Ping { ts_us: 42 },
        ControlMsg::SessionRequest { caps: Caps::all() },
        ControlMsg::MouseEvent {
            display_id: 1,
            x_px: 123.5,
            y_px: 0.25,
            buttons: 1,
            kind: MouseKind::LeftDragged,
        },
        ControlMsg::KeyEvent {
            vk_code: 0x7D,
            modifiers: KeyModifiers::COMMAND | KeyModifiers::SHIFT,
            kind: KeyKind::Down,
            unicode: Some('é'),
        },
        ControlMsg::StatsReport {
            rtt_ms: 1.5,
            loss_pct: 0.0,
            recv_kbps: 12_000,
            jitter_ms: 0.3,
            decode_ms: 4.2,
            render_fps: 60.0,
        },
        ControlMsg::FileOffer {
            transfer_id: 7,
            name: "report.pdf".into(),
            size: 1024,
            sha256: [9u8; 32],
            to_remote: true,
        },
    ];
    for m in msgs {
        let wire = encode_control(&m).unwrap();
        let (out, consumed) = decode_control(&wire).unwrap();
        assert_eq!(consumed, wire.len());
        match out {
            ControlDecodeOutcome::Msg(got) => assert_eq!(*got, m),
            other => panic!("expected msg, got {other:?}"),
        }
    }
}

#[test]
fn control_incomplete_returns_error() {
    let wire = encode_control(&ControlMsg::KeyframeRequest).unwrap();
    assert!(matches!(
        decode_control(&wire[..3]),
        Err(FrameError::TooSmall { .. })
    ));
    let (out, _) = decode_control(&wire).unwrap();
    assert!(matches!(out, ControlDecodeOutcome::Msg(_)));
}

#[test]
fn unknown_variant_is_skipped_by_length_prefix() {
    let wire = encode_control(&ControlMsg::Ping { ts_us: 1 }).unwrap();
    let mut tampered = wire.clone();
    tampered[4] = 200;
    let (out, consumed) = decode_control(&tampered).unwrap();
    assert_eq!(consumed, wire.len());
    assert!(matches!(out, ControlDecodeOutcome::Skipped(n) if n == wire.len()));
}

#[test]
fn control_variant_ordinals_are_stable() {
    use crate::msg::*;
    use ControlMsg as M;
    let probes: Vec<(ControlMsg, u64)> = vec![
        (M::SessionRequest { caps: Caps::none() }, 0),
        (M::SessionAccept, 1),
        (
            M::SessionReject {
                reason: RejectReason::Busy,
            },
            2,
        ),
        (
            M::SessionEnd {
                reason: EndReason::Shutdown,
            },
            3,
        ),
        (M::Ping { ts_us: 0 }, 4),
        (M::Pong { ts_us: 0 }, 5),
        (M::DisplayListUpdate { displays: vec![] }, 6),
        (M::SelectDisplay { id: 0 }, 7),
        (
            M::QualityControl {
                bitrate_kbps: 0,
                fps: 0,
                scale: 1.0,
            },
            8,
        ),
        (M::KeyframeRequest, 9),
        (
            M::StatsReport {
                rtt_ms: 0.0,
                loss_pct: 0.0,
                recv_kbps: 0,
                jitter_ms: 0.0,
                decode_ms: 0.0,
                render_fps: 0.0,
            },
            10,
        ),
        (
            M::MouseEvent {
                display_id: 0,
                x_px: 0.0,
                y_px: 0.0,
                buttons: 0,
                kind: MouseKind::Moved,
            },
            11,
        ),
        (
            M::ScrollEvent {
                display_id: 0,
                dx_mm: 0.0,
                dy_mm: 0.0,
                phase: ScrollPhase::Began,
            },
            12,
        ),
        (
            M::KeyEvent {
                vk_code: 0,
                modifiers: KeyModifiers::empty(),
                kind: KeyKind::Down,
                unicode: None,
            },
            13,
        ),
        (
            M::CursorShape {
                cursor_id: 0,
                w: 0,
                h: 0,
                hotspot_x: 0,
                hotspot_y: 0,
                rgba: vec![],
            },
            14,
        ),
        (
            M::CursorPosition {
                x_px: 0.0,
                y_px: 0.0,
                visible: false,
            },
            15,
        ),
        (
            M::ClipboardSync {
                seq: 0,
                format: ClipFormat::TextUtf8,
                data: vec![],
            },
            16,
        ),
        (M::ClipboardAck { seq: 0 }, 17),
        (
            M::FileOffer {
                transfer_id: 0,
                name: String::new(),
                size: 0,
                sha256: [0; 32],
                to_remote: false,
            },
            18,
        ),
        (
            M::FileAccept {
                transfer_id: 0,
                offset: 0,
            },
            19,
        ),
        (
            M::FileProgress {
                transfer_id: 0,
                bytes_done: 0,
            },
            20,
        ),
        (
            M::FileComplete {
                transfer_id: 0,
                sha256_ok: true,
            },
            21,
        ),
        (
            M::FileCancel {
                transfer_id: 0,
                reason: String::new(),
            },
            22,
        ),
        (
            M::Error {
                code: ErrorCode::Internal,
            },
            23,
        ),
        (M::MediaPause { paused: true }, 31),
        (
            M::NetworkHint {
                profile: NetworkProfile::Cellular,
                max_bitrate_kbps: 4000,
                congested: true,
            },
            32,
        ),
        (M::RequestH264, 33),
    ];
    for (msg, expected) in probes {
        let wire = encode_control(&msg).unwrap();
        let (idx, _) = parse_varint(&wire[4..]).unwrap();
        assert_eq!(idx, expected, "variant ordinal drifted for {expected}");
    }
}

#[test]
fn appended_mobile_gesture_and_video_controls_roundtrip() {
    use crate::{
        AudioParams, CodecId, DisplayInfo, GestureKind, GesturePhase, Negotiate, NegotiateAck,
        SystemAction, TouchPhase, TouchPoint, VideoParams, VideoQuality,
    };
    let video = VideoParams {
        codec: CodecId::H264,
        max_fps: 60,
        max_bitrate_kbps: 12_000,
        initial_scale: 1.0,
    };
    let audio = AudioParams::default();
    for (msg, expected) in [
        (
            ControlMsg::NegotiateOffer {
                n: Box::new(Negotiate {
                    displays: vec![DisplayInfo {
                        id: 1,
                        w_px: 1080,
                        h_px: 2400,
                        scale: 3.0,
                        dpi: 288,
                        is_main: true,
                    }],
                    selected_display: 1,
                    video,
                    audio,
                }),
            },
            24,
        ),
        (
            ControlMsg::NegotiateReply {
                ack: Box::new(NegotiateAck {
                    video,
                    audio,
                    resume_token: None,
                }),
            },
            25,
        ),
        (
            ControlMsg::FrameGeometry {
                width: 1080,
                height: 2400,
            },
            26,
        ),
        (
            ControlMsg::VideoPreferences {
                quality: VideoQuality::Standard,
            },
            27,
        ),
        (
            ControlMsg::TouchEvent {
                phase: TouchPhase::Move,
                points: vec![TouchPoint {
                    id: 1,
                    x_norm: 32768,
                    y_norm: 16384,
                    pressure: 200,
                }],
            },
            28,
        ),
        (
            ControlMsg::SystemAction {
                action: SystemAction::Home,
            },
            29,
        ),
        (
            ControlMsg::TrackpadGesture {
                display_id: 0,
                kind: GestureKind::Magnify,
                phase: GesturePhase::Changed,
                delta: 0.125,
                velocity: 0.0,
            },
            30,
        ),
        (ControlMsg::RequestH264, 33),
        (
            ControlMsg::VideoDelivery(crate::VideoDelivery {
                frame_id: 88,
                bytes_after_first: 7000,
                span_us: 8123,
                complete_frames: 12,
                recovered_frames: 2,
                gaps: 1,
            }),
            34,
        ),
        (
            ControlMsg::VideoRepair {
                frame_id: 95,
                missing: 1 << 63,
                remaining_ms: 32,
            },
            35,
        ),
        (ControlMsg::WatchTextInput { enabled: true }, 36),
        (
            ControlMsg::Gamepad(Some(crate::GamepadState {
                buttons: 0xf3ff,
                lx: i16::MIN,
                ry: i16::MAX,
                right_trigger: 255,
                ..Default::default()
            })),
            38,
        ),
        (ControlMsg::Gamepad(None), 38),
        (ControlMsg::WatchGamepad { enabled: true }, 39),
        (ControlMsg::GamepadUnavailable, 40),
        (
            ControlMsg::TextInputFocus(crate::TextInputFocus::Inactive),
            37,
        ),
        (
            ControlMsg::TextInputFocus(crate::TextInputFocus::Active([10, 20, 30, 65535])),
            37,
        ),
    ] {
        let wire = encode_control(&msg).unwrap();
        let (idx, _) = parse_varint(&wire[4..]).unwrap();
        assert_eq!(idx, expected);
        let (outcome, used) = decode_control(&wire).unwrap();
        assert_eq!(used, wire.len());
        assert_eq!(outcome, ControlDecodeOutcome::Msg(Box::new(msg)));
    }
    assert_eq!(CONTROL_MSG_VARIANTS, 41);
}

#[test]
fn oversized_control_rejected() {
    assert!(matches!(
        decode_control(&[0xFF, 0xFF, 0xFF, 0xFF]),
        Err(FrameError::ControlTooLarge(_))
    ));
}
