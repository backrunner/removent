use super::bookmarks::same_credential_scope;
use super::*;
use crate::request::Request;
use removent_client::saved::SavedConnection;

#[test]
fn session_failure_reasons_keep_diagnostics_and_leave_unrecognized_errors_alone() {
    use removent_client::{ConnectError, VncError};
    let error = anyhow::Error::from(VncError::Io(std::io::ErrorKind::ConnectionRefused.into()))
        .context("Automatic reconnect stopped");
    assert_eq!(session_failure_reason(&error), Some("vnc_network"));
    let auth = anyhow::Error::from(VncError::Authentication);
    assert_eq!(session_failure_reason(&auth), Some("vnc_authentication"));
    let input = anyhow::Error::from(ConnectError::Timeout("system account input"));
    assert_eq!(session_failure_reason(&input), Some("input_timeout"));
    let saved = ConnectError::Pairing("saved_native_credentials_failed".into());
    assert_eq!(
        session_failure_reason(&anyhow::Error::from(saved).context("Reconnect")),
        Some("saved_native_credentials_failed")
    );
    let tls = ConnectError::Net(removent_net::NetError::Tls("VNC network: timeout".into()));
    assert_eq!(session_failure_reason(&tls.into()), None);
    assert_eq!(
        session_failure_reason(&anyhow::anyhow!("VNC network: timeout")),
        None
    );

    let dir = tempfile::tempdir().unwrap();
    let engine = Engine::new(dir.path().to_str().unwrap(), "test").unwrap();
    let attempt = Attempt {
        recovery: Default::default(),
        shared: engine.shared.clone(),
        generation: 0,
        allow_auth_on_resume: false,
    };
    let diagnostic = format!("{error:#}");
    attempt.finish(Err(error));
    let state = engine.shared.state.lock().unwrap();
    let event = state.events.back().unwrap();
    assert_eq!(event["type"], "closed");
    assert_eq!(event["reason"], "vnc_network");
    assert_eq!(event["error"], diagnostic);
}

#[test]
fn cancelled_attempt_cannot_publish_frames_pins_or_ready() {
    let dir = tempfile::tempdir().unwrap();
    let mut engine = Engine::new(dir.path().to_str().unwrap(), "test").unwrap();
    let old = Attempt {
        recovery: Default::default(),
        shared: engine.shared.clone(),
        generation: 0,
        allow_auth_on_resume: false,
    };
    engine.stop();
    old.frame(DecodedFrame {
        surface: None,
        data: vec![0; 4],
        width: 1,
        height: 1,
        pts_us: 0,
    });
    old.event(json!({"type":"ready"}));
    old.finish(Ok(()));
    let s = engine.shared.state.lock().unwrap();
    assert!(s.frame.is_none());
    assert!(s.events.is_empty());
}
#[test]
fn invalid_new_request_does_not_cancel_existing_attempt() {
    let dir = tempfile::tempdir().unwrap();
    let mut engine = Engine::new(dir.path().to_str().unwrap(), "test").unwrap();
    let command = serde_json::from_value(json!({"op":"connect", "request":{
        "protocol":"vnc", "host":"", "port":0 }}))
    .unwrap();
    assert!(engine.command(command).is_err());
    assert_eq!(engine.shared.state.lock().unwrap().generation, 0);
}

#[test]
fn saved_credentials_are_scoped_to_the_computer_and_account() {
    let request: Request = serde_json::from_value(json!({
        "protocol":"rdp", "host":"pc.local", "port":3389, "username":"alice"
    }))
    .unwrap();
    let connection = request.connection().unwrap();
    let entry = SavedConnection::from_request(&connection, "Before");
    assert!(same_credential_scope(&entry, &connection));
    let mut changed = request.connection().unwrap();
    changed.address.host = "other.local".into();
    assert!(!same_credential_scope(&entry, &changed));
    changed = request.connection().unwrap();
    changed.address.port += 1;
    assert!(!same_credential_scope(&entry, &changed));
    changed = request.connection().unwrap();
    changed.username = "bob".into();
    assert!(!same_credential_scope(&entry, &changed));
    changed = request.connection().unwrap();
    changed.domain = "other".into();
    assert!(!same_credential_scope(&entry, &changed));
    changed = request.connection().unwrap();
    changed.protocol = ConnectionProtocol::Vnc;
    assert!(!same_credential_scope(&entry, &changed));
}

#[test]
fn form_validation_never_starts_or_cancels_a_session() {
    let dir = tempfile::tempdir().unwrap();
    let mut engine = Engine::new(dir.path().to_str().unwrap(), "test").unwrap();
    let command = serde_json::from_value(json!({"op":"validate", "request":{
        "protocol":"vnc", "host":"pc.local", "port":5900 }}))
    .unwrap();
    assert!(engine.command(command).is_ok());
    assert_eq!(engine.shared.state.lock().unwrap().generation, 0);
    assert!(engine.task.is_none());
}

#[test]
fn authentication_input_is_validated_by_host_mode_and_stale_generations_cannot_consume_it() {
    let dir = tempfile::tempdir().unwrap();
    let mut engine = Engine::new(dir.path().to_str().unwrap(), "AuthMobile").unwrap();
    let (tx, mut rx) = oneshot::channel();
    {
        let mut state = engine.shared.state.lock().unwrap();
        state.auth_mode = removent_core::AuthenticationMode::Password;
        state.pin = Some(tx);
    }
    assert!(
        engine
            .command(Command::Pin {
                generation: 99,
                remember: false,
                pin: "correct-password".into()
            })
            .is_err()
    );
    assert!(
        engine
            .command(Command::Pin {
                generation: 0,
                remember: false,
                pin: "".into()
            })
            .is_err()
    );
    engine
        .command(Command::Pin {
            generation: 0,
            remember: false,
            pin: "correct-password".into(),
        })
        .unwrap();
    assert_eq!(rx.try_recv().unwrap().value, "correct-password");
    let (tx, mut rx) = oneshot::channel();
    {
        let mut state = engine.shared.state.lock().unwrap();
        state.auth_mode = removent_core::AuthenticationMode::Otp;
        state.pin = Some(tx);
    }
    assert!(
        engine
            .command(Command::Pin {
                generation: 0,
                remember: false,
                pin: "password".into()
            })
            .is_err()
    );
    engine
        .command(Command::Pin {
            generation: 0,
            remember: false,
            pin: "123456".into(),
        })
        .unwrap();
    assert_eq!(rx.try_recv().unwrap().value, "123456");
}

#[test]
fn certificate_confirmation_cannot_be_consumed_by_a_stale_attempt_or_survive_cancellation() {
    let dir = tempfile::tempdir().unwrap();
    let mut engine = Engine::new(dir.path().to_str().unwrap(), "TrustMobile").unwrap();
    let (tx, mut rx) = oneshot::channel();
    engine.shared.state.lock().unwrap().certificate = Some(tx);
    assert!(
        engine
            .command(Command::ConfirmCertificate {
                generation: 99,
                accept: true
            })
            .is_err()
    );
    assert!(matches!(
        rx.try_recv(),
        Err(oneshot::error::TryRecvError::Empty)
    ));
    engine
        .command(Command::ConfirmCertificate {
            generation: 0,
            accept: false,
        })
        .unwrap();
    assert!(!rx.try_recv().unwrap());
    let (tx, mut rx) = oneshot::channel();
    engine.shared.state.lock().unwrap().certificate = Some(tx);
    engine.stop();
    assert!(matches!(
        rx.try_recv(),
        Err(oneshot::error::TryRecvError::Closed)
    ));
    let old = Attempt {
        recovery: Default::default(),
        shared: engine.shared.clone(),
        generation: 0,
        allow_auth_on_resume: false,
    };
    let (tx, mut rx) = oneshot::channel();
    (old.certificate_confirmation("office".into(), false))([1; 32], tx);
    assert!(matches!(
        rx.try_recv(),
        Err(oneshot::error::TryRecvError::Closed)
    ));
    assert!(engine.shared.state.lock().unwrap().events.is_empty());
}

#[test]
fn client_contract_cannot_start_a_port_scan() {
    assert!(
        serde_json::from_value::<Command>(json!({"op":"scan", "vnc":true, "rdp":true})).is_err()
    );
}

#[test]
fn insert_only_reports_the_existing_id_and_preserves_legacy_save_behavior() {
    let dir = tempfile::tempdir().unwrap();
    let mut engine = Engine::new(dir.path().to_str().unwrap(), "Mobile").unwrap();
    let mut command = json!({
        "op": "save", "name": "Studio", "insert_only": true,
        "request": { "protocol": "removent", "host": "studio.local", "port": 48688 }
    });
    let save = |engine: &mut Engine, value: &Value| {
        engine.command(serde_json::from_value(value.clone()).unwrap())
    };
    let saved = save(&mut engine, &command).unwrap();
    command["name"] = json!("Replacement");
    command["request"]["host"] = json!("removent://studio.local:48688");
    let duplicate = save(&mut engine, &command).unwrap();
    assert_eq!(duplicate, json!({"existing_id": saved["id"]}));
    let list = engine.command(Command::List).unwrap();
    assert_eq!(list["connections"][0]["name"], "Studio");
    command["id"] = saved["id"].clone();
    assert!(save(&mut engine, &command).is_err());
    let object = command.as_object_mut().unwrap();
    object.remove("id");
    object.remove("insert_only");
    let replaced = save(&mut engine, &command).unwrap();
    assert_eq!(replaced["id"], saved["id"]);
    assert_eq!(replaced["name"], "Replacement");
}

#[test]
fn wake_configure_validates_direct_target_and_roundtrips() {
    let dir = tempfile::tempdir().unwrap();
    let mut engine = Engine::new(dir.path().to_str().unwrap(), "WakeMobile").unwrap();
    let saved = engine
        .command(Command::Save {
            request: serde_json::from_value(json!({
                "protocol": "removent",
                "host": "192.168.1.40",
                "port": 48688
            }))
            .unwrap(),
            name: "Studio Mac".into(),
            id: None,
            credential_id: None,
            insert_only: false,
        })
        .unwrap();
    let id = saved["id"].as_str().unwrap().to_string();

    assert!(
        engine
            .command(Command::WakeConfigure {
                id: Some(id.clone()),
                request: None,
                name: None,
                mac_address: Some("invalid-mac".into()),
                destination: Some("255.255.255.255".into()),
                port: Some("9".into()),
            })
            .is_err()
    );

    let configured = engine
        .command(Command::WakeConfigure {
            id: Some(id.clone()),
            request: None,
            name: None,
            mac_address: Some("02-11-22-33-44-aa".into()),
            destination: Some("192.168.1.255".into()),
            port: Some("9".into()),
        })
        .unwrap();
    assert_eq!(
        configured["wake_on_lan"]["mac_address"],
        "02:11:22:33:44:AA"
    );
    assert_eq!(configured["wake_on_lan"]["destination"], "192.168.1.255");
    assert_eq!(configured["wake_on_lan"]["port"], 9);

    let cleared = engine
        .command(Command::WakeConfigure {
            id: Some(id),
            request: None,
            name: None,
            mac_address: Some("".into()),
            destination: None,
            port: None,
        })
        .unwrap();
    assert!(cleared.get("wake_on_lan").is_none());
}

#[test]
fn suspend_preserves_session_for_resume_and_disconnect_clears_it() {
    let dir = tempfile::tempdir().unwrap();
    let mut engine = Engine::new(dir.path().to_str().unwrap(), "SuspendMobile").unwrap();

    // Nothing active yet: suspend is not resumable and resume fails cleanly.
    let idle = engine.command(Command::Suspend).unwrap();
    assert_eq!(idle["resumable"], false);
    assert!(engine.command(Command::Resume).is_err());

    // Simulate an active session with a NativeResume token.
    let req: Request = serde_json::from_value(json!({
        "protocol": "removent",
        "host": "127.0.0.1",
        "port": 48688
    }))
    .unwrap();
    engine.active_session = Some((req.connection().unwrap(), true, true));
    *engine
        .shared
        .state
        .lock()
        .unwrap()
        .recovery
        .native
        .lock()
        .unwrap() = Some(removent_client::recovery::NativeResume {
        token: Arc::new(Mutex::new(Some([9u8; 16]))),
        negotiated: removent_proto::NegotiateAck {
            video: removent_proto::VideoParams {
                codec: removent_proto::CodecId::H264,
                max_fps: 60,
                max_bitrate_kbps: 8000,
                initial_scale: 1.0,
            },
            audio: removent_proto::AudioParams::default(),
            resume_token: Some([9u8; 16]),
        },
        fingerprint: [7u8; 32],
    });

    let suspended = engine.command(Command::Suspend).unwrap();
    assert_eq!(suspended["resumable"], true);
    assert!(engine.suspended.is_some());
    assert!(engine.suspended.as_ref().unwrap().native.is_some());

    // Explicit disconnect clears the suspended snapshot.
    engine.command(Command::Disconnect).unwrap();
    assert!(engine.suspended.is_none());
    assert!(engine.command(Command::Resume).is_err());
}

#[test]
fn mobile_clipboard_pushes_remote_updates_coalesces_events_and_wakes_local_writes() {
    use removent_core::TextClipboard;

    let dir = tempfile::tempdir().unwrap();
    let mut engine = Engine::new(dir.path().to_str().unwrap(), "ClipMobile").unwrap();
    let attempt = Attempt {
        shared: engine.shared.clone(),
        generation: 0,
        recovery: Default::default(),
        allow_auth_on_resume: false,
    };
    let clip = clipboard::MobileClipboard::new(attempt);
    engine.shared.state.lock().unwrap().clipboard = Some(clip.clone());

    // Before any clipboard text is shared, ReadClipboard returns null (not "").
    assert_eq!(
        engine
            .command(Command::ReadClipboard { generation: 0 })
            .unwrap()["text"],
        Value::Null
    );
    assert_eq!(
        engine
            .command(Command::TakeRemoteClipboard { generation: 0 })
            .unwrap()["text"],
        Value::Null
    );
    assert!(!clip.should_force_paste_snapshot(0));

    // Multiple rapid inbound remote writes coalesce into a single event with the latest text.
    clip.write("first remote").unwrap();
    clip.write("second remote 中文").unwrap();
    {
        let mut state = engine.shared.state.lock().unwrap();
        assert_eq!(state.events.len(), 1);
        let ev = state.events.pop_front().unwrap();
        assert_eq!(ev["type"], "clipboard");
        assert_eq!(ev["generation"], 0);
    }
    assert_eq!(
        engine
            .command(Command::TakeRemoteClipboard { generation: 0 })
            .unwrap()["text"],
        "second remote 中文"
    );
    // Consuming remote_clipboard leaves ReadClipboard populated for manual fallback.
    assert_eq!(
        engine
            .command(Command::ReadClipboard { generation: 0 })
            .unwrap()["text"],
        "second remote 中文"
    );
    assert_eq!(
        engine
            .command(Command::TakeRemoteClipboard { generation: 0 })
            .unwrap()["text"],
        Value::Null
    );
    assert!(!clip.should_force_paste_snapshot(0));

    // Next inbound remote write emits a fresh notification event.
    clip.write("third remote").unwrap();
    assert_eq!(engine.shared.state.lock().unwrap().events.len(), 1);
    engine.shared.state.lock().unwrap().events.clear();
    let _ = engine
        .command(Command::TakeRemoteClipboard { generation: 0 })
        .unwrap();

    // Local write via Command::Clipboard updates change_count, marks unacked local text,
    // and never emits a remote clipboard event back to the UI.
    let cc_before = clip.change_count().unwrap();
    engine
        .command(Command::Clipboard {
            generation: 0,
            text: "local from iOS 🚀".into(),
        })
        .unwrap();
    let cc_after = clip.change_count().unwrap();
    assert_eq!(cc_after, cc_before + 1);
    assert!(engine.shared.state.lock().unwrap().events.is_empty());
    assert!(clip.should_force_paste_snapshot(cc_before));
    assert_eq!(
        clip.unacked_local_text(cc_before).as_deref(),
        Some("local from iOS 🚀")
    );
    assert!(!clip.should_force_paste_snapshot(cc_after));
    assert!(clip.unacked_local_text(cc_after).is_none());
}
