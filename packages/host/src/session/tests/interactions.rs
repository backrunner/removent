use super::*;
use crate::{RecordedInput, RecorderInputSink};
use removent_proto::KeyModifiers;
mod native;

async fn pump_with_input(
    client: &RvpConnection,
    host: &RvpConnection,
    input: Arc<dyn InputSink>,
) -> (
    ControlSink,
    tokio::task::JoinHandle<()>,
    (mpsc::Sender<ControlMsg>, removent_net::RvpRecvStream),
) {
    pump_with_caps(client, host, input, Caps::all()).await
}

async fn pump_with_caps(
    client: &RvpConnection,
    host: &RvpConnection,
    input: Arc<dyn InputSink>,
    caps: Caps,
) -> (
    ControlSink,
    tokio::task::JoinHandle<()>,
    (mpsc::Sender<ControlMsg>, removent_net::RvpRecvStream),
) {
    let (send, recv_client) = client.inner().open_bi().await.unwrap();
    let mut sink = ControlSink::new(send, removent_net::ControlCodec);
    sink.send(ControlMsg::Ping { ts_us: 0 }).await.unwrap();
    let (send, recv) = host.inner().accept_bi().await.unwrap();
    let (tx, rx) = mpsc::channel(4);
    let delivery = (input.gamepad_features() != 0).then(|| {
        let mut health = crate::delivery::DeliveryHealth::new(host.clone());
        health.configure_media(input.gamepad_features() | removent_proto::feature_bits::INPUT_COPY);
        Arc::new(health)
    });
    let task = spawn_control_pump(
        ControlSource::new(recv, removent_net::ControlCodec),
        ControlSink::new(send, removent_net::ControlCodec),
        ControlPumpDeps {
            automation: None,
            conn: host.clone(),
            kf_tx: None,
            controller: None,
            window_ms: 250,
            input: Some(input),
            local_clip: None,
            quality_tx: None,
            caps,
            clip_state: None,
            cancel: CancellationToken::new(),
            peer_fp: None,
            delivery,
        },
        rx,
    );
    (sink, task, (tx, recv_client))
}

fn mouse(kind: MouseKind, buttons: u8) -> ControlMsg {
    ControlMsg::MouseEvent {
        display_id: 0,
        x_px: 100.,
        y_px: 100.,
        buttons,
        kind,
    }
}

#[tokio::test]
async fn gamepad_quic_copies_dispatch_once_and_pause_releases_both_directions() {
    use removent_proto::GamepadState;
    use std::time::Instant;
    let (_endpoints, client, host) = quic_pair().await;
    let pad = Arc::new(std::sync::Mutex::new(crate::input_sink::RecordedGamepad {
        local: Some(GamepadState::default()),
        ..Default::default()
    }));
    let recorder = Arc::new(RecorderInputSink {
        gamepad: Some(pad.clone()),
        ..Default::default()
    });
    let (sink, task, (_commands, rx)) = pump_with_input(&client, &host, recorder).await;
    let mut writer = removent_net::control_writer::ControlWriter::new(sink);
    writer.enable_input_copies(client.clone());
    let mut replies = ControlSource::new(rx, removent_net::ControlCodec);
    let mut writes = Vec::new();
    let mut reads = Vec::new();
    tokio::time::timeout(Duration::from_secs(5), async {
        replies.next().await.unwrap().unwrap();
        writer
            .enqueue(ControlMsg::WatchGamepad { enabled: true })
            .unwrap();
        writer.progress().await.unwrap();
        assert!(matches!(replies.next().await.unwrap().unwrap(),
            ControlItem::Msg(m) if *m == ControlMsg::Gamepad(Some(GamepadState::default()))));
        for i in 1..=32 {
            let p = GamepadState {
                buttons: if i % 2 == 0 { 4096 } else { 0 },
                lx: i,
                ..Default::default()
            };
            let start = Instant::now();
            writer.enqueue(ControlMsg::Gamepad(Some(p))).unwrap();
            writer.progress().await.unwrap();
            while pad.lock().unwrap().reports.len() < i as usize {
                tokio::task::yield_now().await;
            }
            writes.push(start.elapsed());
            assert_eq!(pad.lock().unwrap().reports[i as usize - 1], Some(p));
            let local = GamepadState {
                ly: -i,
                ..Default::default()
            };
            let start = Instant::now();
            pad.lock().unwrap().local = Some(local);
            assert!(matches!(replies.next().await.unwrap().unwrap(),
                ControlItem::Msg(m) if *m == ControlMsg::Gamepad(Some(local))));
            reads.push(start.elapsed());
        }
        for message in [
            ControlMsg::MediaPause { paused: true },
            ControlMsg::WatchGamepad { enabled: true },
            ControlMsg::Gamepad(Some(Default::default())),
            ControlMsg::MediaPause { paused: false },
            ControlMsg::Ping { ts_us: 77 },
        ] {
            writer.enqueue(message).unwrap();
            writer.progress().await.unwrap();
        }
        assert!(matches!(replies.next().await.unwrap().unwrap(),
            ControlItem::Msg(m) if *m == ControlMsg::Pong {ts_us:77}));
        while pad.lock().unwrap().watching {
            tokio::task::yield_now().await;
        }
        assert_eq!(pad.lock().unwrap().reports.len(), 33);
        assert_eq!(pad.lock().unwrap().reports.last(), Some(&None));
        writer
            .enqueue(ControlMsg::WatchGamepad { enabled: true })
            .unwrap();
        writer.progress().await.unwrap();
        assert!(matches!(replies.next().await.unwrap().unwrap(),
            ControlItem::Msg(m) if matches!(*m,ControlMsg::Gamepad(Some(s)) if s.ly == -32)));
    })
    .await
    .unwrap();
    task.abort();
    writes.sort();
    reads.sort();
    eprintln!(
        "32 local QUIC reports, median/p95: writer to recorder {:?}/{:?}, simulated hardware to reader {:?}/{:?}",
        writes[15], writes[30], reads[15], reads[30]
    );
}

#[tokio::test]
async fn gamepad_directions_require_permission_and_do_not_feed_back() {
    use removent_proto::GamepadState;
    use tokio::time::{sleep, timeout};
    let local = GamepadState {
        buttons: 0x2000,
        ry: i16::MIN,
        ..Default::default()
    };
    let remote = GamepadState {
        buttons: 0x1000,
        lx: i16::MAX,
        left_trigger: 173,
        ..Default::default()
    };
    for allowed in [false, true] {
        let (_endpoints, client, host) = quic_pair().await;
        let pad = Arc::new(std::sync::Mutex::new(crate::input_sink::RecordedGamepad {
            local: Some(local),
            ..Default::default()
        }));
        let recorder = Arc::new(RecorderInputSink {
            gamepad: Some(pad.clone()),
            ..Default::default()
        });
        let (mut sink, task, (_commands, rx)) = pump_with_caps(
            &client,
            &host,
            recorder.clone(),
            Caps {
                input: allowed,
                ..Caps::all()
            },
        )
        .await;
        let mut replies = ControlSource::new(rx, removent_net::ControlCodec);
        assert!(matches!(replies.next().await.unwrap().unwrap(),
            ControlItem::Msg(m) if matches!(*m, ControlMsg::Pong { .. })));
        sink.send(ControlMsg::Gamepad(Some(GamepadState {
            buttons: 0x400,
            ..remote
        })))
        .await
        .unwrap();
        sink.send(ControlMsg::Gamepad(Some(remote))).await.unwrap();
        sink.send(ControlMsg::Ping { ts_us: 1 }).await.unwrap();
        assert!(matches!(replies.next().await.unwrap().unwrap(),
            ControlItem::Msg(m) if matches!(*m, ControlMsg::Pong {ts_us: 1})));
        assert_eq!(pad.lock().unwrap().samples, 0);
        sink.send(ControlMsg::WatchGamepad { enabled: true })
            .await
            .unwrap();
        if allowed {
            for expected in [Some(local), None] {
                pad.lock().unwrap().local = expected;
                let msg = timeout(Duration::from_secs(2), replies.next())
                    .await
                    .unwrap()
                    .unwrap()
                    .unwrap();
                assert!(matches!(msg, ControlItem::Msg(m) if *m == ControlMsg::Gamepad(expected)));
            }
            assert_eq!(pad.lock().unwrap().reports, [Some(remote)]);
            sink.send(ControlMsg::WatchGamepad { enabled: false })
                .await
                .unwrap();
            timeout(Duration::from_secs(2), async {
                while pad.lock().unwrap().watching {
                    sleep(Duration::from_millis(1)).await;
                }
            })
            .await
            .unwrap();
        }
        let samples = pad.lock().unwrap().samples;
        pad.lock().unwrap().local = Some(local);
        assert!(
            timeout(Duration::from_millis(40), replies.next())
                .await
                .is_err()
        );
        assert_eq!(pad.lock().unwrap().samples, samples);
        assert_eq!(samples > 0, allowed);
        task.abort();
        let _ = task.await;
        if allowed {
            timeout(Duration::from_secs(2), async {
                while pad.lock().unwrap().reports.len() < 2 {
                    sleep(Duration::from_millis(1)).await;
                }
            })
            .await
            .unwrap();
            assert_eq!(pad.lock().unwrap().reports, [Some(remote), None]);
        } else {
            assert!(pad.lock().unwrap().reports.is_empty());
        }
        assert!(recorder.events.lock().unwrap().is_empty());
    }
}

#[tokio::test]
async fn gamepad_attach_failure_stops_injection_until_explicit_detach() {
    let (_endpoints, client, host) = quic_pair().await;
    let pad = Arc::new(std::sync::Mutex::new(crate::input_sink::RecordedGamepad {
        fail_attach: true,
        ..Default::default()
    }));
    let recorder = Arc::new(RecorderInputSink {
        gamepad: Some(pad.clone()),
        ..Default::default()
    });
    let (mut sink, task, (_commands, rx)) = pump_with_input(&client, &host, recorder.clone()).await;
    let mut replies = ControlSource::new(rx, removent_net::ControlCodec);
    replies.next().await.unwrap().unwrap();
    let neutral = ControlMsg::Gamepad(Some(Default::default()));
    sink.send(neutral.clone()).await.unwrap();
    let msg = tokio::time::timeout(Duration::from_secs(2), replies.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert!(matches!(msg, ControlItem::Msg(m) if *m == ControlMsg::GamepadUnavailable));
    pad.lock().unwrap().fail_attach = false;
    sink.send(neutral.clone()).await.unwrap();
    sink.send(ControlMsg::Gamepad(None)).await.unwrap();
    sink.send(neutral).await.unwrap();
    sink.send(ControlMsg::Gamepad(None)).await.unwrap();
    tokio::time::timeout(Duration::from_secs(2), async {
        while pad.lock().unwrap().reports.len() < 3 {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(
        pad.lock().unwrap().reports,
        [None, Some(Default::default()), None]
    );
    assert!(recorder.events.lock().unwrap().is_empty());
    task.abort();
}

#[tokio::test]
async fn text_focus_requires_input_and_subscription_and_stops_after_unsubscribe() {
    use removent_proto::TextInputFocus;
    use tokio::time::timeout;
    let active = TextInputFocus::Active([20, 50000, 35000, 53000]);
    for allowed in [false, true] {
        let (_endpoints, client, host) = quic_pair().await;
        let recorder = Arc::new(RecorderInputSink::default());
        *recorder.text_focus.lock().unwrap() = Some(active);
        let caps = Caps {
            input: allowed,
            ..Caps::all()
        };
        let (mut sink, task, (_commands, rx)) =
            pump_with_caps(&client, &host, recorder.clone(), caps).await;
        let mut replies = ControlSource::new(rx, removent_net::ControlCodec);
        assert!(matches!(replies.next().await.unwrap().unwrap(),
            ControlItem::Msg(m) if matches!(*m, ControlMsg::Pong { .. })));
        let quiet = Duration::from_millis(360);
        assert!(timeout(quiet, replies.next()).await.is_err());
        assert_eq!(
            recorder
                .focus_queries
                .load(std::sync::atomic::Ordering::Relaxed),
            0
        );
        sink.send(ControlMsg::WatchTextInput { enabled: true })
            .await
            .unwrap();
        if allowed {
            for focus in [active, TextInputFocus::Inactive] {
                *recorder.text_focus.lock().unwrap() = Some(focus);
                let msg = timeout(Duration::from_secs(2), replies.next())
                    .await
                    .unwrap()
                    .unwrap()
                    .unwrap();
                assert!(
                    matches!(msg, ControlItem::Msg(m) if *m == ControlMsg::TextInputFocus(focus))
                );
                assert!(
                    timeout(quiet, replies.next()).await.is_err(),
                    "unchanged focus"
                );
            }
            sink.send(ControlMsg::WatchTextInput { enabled: false })
                .await
                .unwrap();
            sink.send(ControlMsg::Ping { ts_us: 42 }).await.unwrap();
            assert!(matches!(replies.next().await.unwrap().unwrap(),
                ControlItem::Msg(m) if matches!(*m, ControlMsg::Pong { ts_us: 42 })));
            *recorder.text_focus.lock().unwrap() = Some(active);
        }
        let queries = || {
            recorder
                .focus_queries
                .load(std::sync::atomic::Ordering::Relaxed)
        };
        let count = queries();
        assert!(timeout(quiet, replies.next()).await.is_err());
        assert_eq!(queries(), count);
        assert_eq!(count > 0, allowed);
        sink.send(ControlMsg::SessionEnd {
            reason: removent_proto::EndReason::ClientClosed,
        })
        .await
        .unwrap();
        timeout(Duration::from_secs(3), task)
            .await
            .unwrap()
            .unwrap();
    }
}

#[tokio::test]
async fn motion_pressure_preserves_clicks_typing_and_teardown_releases() {
    let (_endpoints, client, host) = quic_pair().await;
    let recorder = Arc::new(RecorderInputSink::default());
    let (mut sink, task, _keep) = pump_with_input(&client, &host, recorder.clone()).await;
    // Exhaust the continuous-event budget before sending a double click.
    for _ in 0..1200 {
        sink.send(mouse(MouseKind::Moved, 0)).await.unwrap();
    }
    for _ in 0..2 {
        sink.send(mouse(MouseKind::LeftDown, 1)).await.unwrap();
        sink.send(mouse(MouseKind::LeftUp, 0)).await.unwrap();
    }
    sink.send(ControlMsg::KeyEvent {
        vk_code: 0,
        modifiers: KeyModifiers::empty(),
        kind: KeyKind::Down,
        unicode: Some('a'),
    })
    .await
    .unwrap();
    sink.send(ControlMsg::SessionEnd {
        reason: removent_proto::EndReason::ClientClosed,
    })
    .await
    .unwrap();
    tokio::time::timeout(Duration::from_secs(3), task)
        .await
        .unwrap()
        .unwrap();
    let events = recorder.events.lock().unwrap();
    assert_eq!(
        events
            .iter()
            .filter(|e| matches!(
                e,
                RecordedInput::Mouse {
                    kind: MouseKind::LeftDown,
                    ..
                }
            ))
            .count(),
        2
    );
    assert_eq!(
        events
            .iter()
            .filter(|e| matches!(
                e,
                RecordedInput::Mouse {
                    kind: MouseKind::LeftUp,
                    ..
                }
            ))
            .count(),
        2
    );
    assert!(events.iter().any(|e| matches!(
        e,
        RecordedInput::Key {
            kind: KeyKind::Down,
            ..
        }
    )));
    assert!(matches!(
        events.last(),
        Some(RecordedInput::Key {
            kind: KeyKind::Up,
            ..
        })
    ));
}

#[tokio::test]
async fn disconnect_ends_scrolling_and_releases_all_three_buttons_and_modifiers() {
    let (_endpoints, client, host) = quic_pair().await;
    let recorder = Arc::new(RecorderInputSink::default());
    let (mut sink, task, _keep) = pump_with_input(&client, &host, recorder.clone()).await;
    sink.send(ControlMsg::ScrollEvent {
        display_id: 0,
        dx_mm: 0.,
        dy_mm: 1.,
        phase: ScrollPhase::Began,
    })
    .await
    .unwrap();
    for (kind, buttons) in [
        (MouseKind::LeftDown, 1),
        (MouseKind::RightDown, 3),
        (MouseKind::MiddleDown, 7),
    ] {
        sink.send(mouse(kind, buttons)).await.unwrap();
    }
    sink.send(ControlMsg::KeyEvent {
        vk_code: 0x37,
        modifiers: KeyModifiers::COMMAND,
        kind: KeyKind::FlagsChanged,
        unicode: None,
    })
    .await
    .unwrap();
    // Abrupt transport closure, without SessionEnd or any releases.
    tokio::time::timeout(Duration::from_secs(3), async {
        while recorder.events.lock().unwrap().len() < 5 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    client.inner().close(0u32.into(), b"test network loss");
    tokio::time::timeout(Duration::from_secs(3), task)
        .await
        .unwrap()
        .unwrap();
    let events = recorder.events.lock().unwrap();
    assert_eq!(events.len(), 10);
    assert!(events.iter().any(|e| matches!(
        e,
        RecordedInput::Scroll {
            phase: ScrollPhase::Ended,
            dx: 0.,
            dy: 0.,
            ..
        }
    )));
    for expected in [MouseKind::LeftUp, MouseKind::RightUp, MouseKind::MiddleUp] {
        assert!(
            events
                .iter()
                .any(|e| matches!(e, RecordedInput::Mouse { kind, .. } if *kind == expected))
        );
    }
    assert!(events.iter().any(|e| matches!(e, RecordedInput::Key { kind: KeyKind::FlagsChanged, mods, .. } if mods.is_empty())));
}
