use super::*;

#[test]
fn pairing_begin_limiter_blocks_rapid_retries() {
    let t0 = std::time::Instant::now();
    let mut l = PairingBeginLimiter {
        last_begin: HashMap::new(),
    };
    assert!(l.allow("peer-a", t0));
    // Immediate reconnect from the same peer: blocked (no PIN popup).
    assert!(!l.allow("peer-a", t0 + Duration::from_secs(1)));
    // A different peer is unaffected.
    assert!(l.allow("peer-b", t0 + Duration::from_secs(1)));
    // After the interval the peer may pair again.
    assert!(l.allow("peer-a", t0 + PAIRING_BEGIN_MIN_INTERVAL));
}

fn test_ack() -> NegotiateAck {
    NegotiateAck {
        video: VideoParams {
            codec: CodecId::H264,
            max_fps: 30,
            max_bitrate_kbps: 1_000,
            initial_scale: 1.0,
        },
        audio: removent_proto::AudioParams::default(),
        resume_token: None,
    }
}

/// §7.3: the 30s window runs from session end ("peer last seen"), so a session
/// longer than the window must still be resumable once it ends.
#[test]
fn refresh_resume_reanchors_window_to_session_end() {
    let fp = "fp-refresh-test";
    let token = [3u8; 16];
    remember_resume(fp, &token, &test_ack(), Caps::all(), None);
    // Simulate a long session: issuance is backdated to the edge of the window.
    {
        let mut store = resume_store().lock().unwrap();
        store.get_mut(fp).unwrap().issued_at = now_unix() - (RESUME_WINDOW_SECS - 1);
    }
    // The session ends now: the window re-anchors to this moment.
    refresh_resume(fp);
    {
        let store = resume_store().lock().unwrap();
        let issued_at = store.get(fp).unwrap().issued_at;
        assert!(
            now_unix().saturating_sub(issued_at) <= 1,
            "issued_at must be re-anchored to session end"
        );
    }
    assert!(validate_resume(fp, &token).is_some());
    invalidate_resume(fp);
}

/// §7.4: a lost rotation reply must not strand the client — the previous
/// generation validates once, then is retired for good.
#[test]
fn previous_generation_token_is_tolerated_once() {
    let fp = "fp-prev-gen-test";
    let t1 = [1u8; 16];
    let t2 = [2u8; 16];
    let t3 = [4u8; 16];
    // Rotation after consuming t1: t2 is current, t1 is the tolerated previous generation.
    remember_resume(fp, &t2, &test_ack(), Caps::all(), Some(t1));
    let (_, _, matched_prev) = validate_resume_full(fp, &t1).expect("prev generation validates");
    assert!(matched_prev);
    let (_, _, matched_prev) = validate_resume_full(fp, &t2).expect("current token validates");
    assert!(!matched_prev);
    // Consuming the previous generation rotates without a prev: t1 is retired.
    invalidate_resume(fp);
    remember_resume(fp, &t3, &test_ack(), Caps::all(), None);
    assert!(validate_resume_full(fp, &t1).is_none());
    assert!(validate_resume_full(fp, &t2).is_none());
    invalidate_resume(fp);
}

#[test]
fn resume_policy_requires_same_authentication_credentials() {
    let fp = "authentication-policy-resume-test";
    let token = [73; 16];
    let ack = removent_proto::NegotiateAck {
        video: removent_proto::VideoParams {
            codec: CodecId::H264,
            max_bitrate_kbps: 3000,
            max_fps: 30,
            initial_scale: 1.0,
        },
        audio: removent_proto::AudioParams {
            enabled: false,
            sample_rate: 48000,
            channels: 2,
            bitrate_kbps: 64,
            frame_ms: 10,
        },
        resume_token: Some(token),
    };
    let mut auth = removent_core::AuthenticationSettings {
        mode: removent_core::AuthenticationMode::Password,
        password: "first".into(),
        ..Default::default()
    };
    remember_resume(fp, &token, &ack, Caps::all(), None);
    remember_resume_policy(fp, &auth);
    assert!(resume_policy_matches(fp, &auth));
    auth.password = "second".into();
    assert!(!resume_policy_matches(fp, &auth));
    auth.mode = removent_core::AuthenticationMode::None;
    assert!(!resume_policy_matches(fp, &auth));
    invalidate_resume(fp);
}

#[test]
fn every_connection_policy_rejects_even_matching_fresh_resume_token() {
    let fp = "every-connection-resume-test";
    let token = [91; 16];
    let auth = removent_core::AuthenticationSettings {
        mode: removent_core::AuthenticationMode::PairingCode,
        pairing_policy: removent_core::authentication::PairingPolicy::EveryConnection,
        ..Default::default()
    };
    remember_resume(fp, &token, &test_ack(), Caps::all(), None);
    remember_resume_policy(fp, &auth);
    assert!(validate_resume_full(fp, &token).is_some());
    assert!(!resume_policy_matches(fp, &auth));
    invalidate_resume(fp);
}

#[tokio::test]
async fn resume_handshake_rechecks_revoked_trust_and_reduced_capability_grants() {
    for trusted in [true, false] {
        let (_endpoints, client, host) = quic_pair().await;
        let fp = hex::encode(host.peer_fingerprint().unwrap());
        let token = [47; 16];
        let auth = removent_core::AuthenticationSettings {
            mode: removent_core::AuthenticationMode::PairingCode,
            ..Default::default()
        };
        remember_resume(&fp, &token, &test_ack(), Caps::all(), None);
        remember_resume_policy(&fp, &auth);
        let mut peers = PeersStore::in_memory();
        peers
            .upsert(PeerRecord {
                fingerprint: fp.clone(),
                short_fp: fp[..16].into(),
                name: "Restricted".into(),
                trusted,
                granted_caps: Caps {
                    video: true,
                    ..Caps::none()
                },
                added_at_unix: 0,
                last_connected_unix: 0,
            })
            .unwrap();
        let dir = tempfile::tempdir().unwrap();
        let id = removent_core::identity::load_or_create(
            &removent_core::DataPaths {
                root: dir.path().into(),
            },
            "ResumePolicyTest",
        )
        .unwrap();
        let task = tokio::spawn(async move {
            serve_connection(
                host,
                &id,
                &mut peers,
                &HostConfig {
                    authentication: auth,
                    auth_paths: None,
                    audio_available: false,
                    preapproved_only: false,
                    device_name: "ResumePolicyTest".into(),
                    admission: AdmissionMode::TrustedAuto,
                    video_bitrate_kbps: 1000,
                    video_fps: 30,
                    input_sink: Some(Arc::new(crate::input_sink::RecorderInputSink::default())),
                    local_clip: None,
                    mobile_host: false,
                },
                HostInteractions {
                    show_pairing_pin: Box::new(|_| {}),
                    admission_prompt: Box::new(|_, _| Box::pin(async { false })),
                },
                removent_proto::DisplayInfo {
                    id: 1,
                    w_px: 320,
                    h_px: 240,
                    scale: 1.,
                    dpi: 96,
                    is_main: true,
                },
            )
            .await
        });
        let (ack, _sink, _source) = client
            .connect_handshake(removent_proto::HandshakeClient {
                magic: removent_proto::MAGIC,
                proto_version: PROTO_VERSION,
                feature_bits: removent_proto::feature_bits::AUTH_METHODS,
                hello: removent_proto::Hello {
                    app_version: "test".into(),
                    device_name: "Restricted".into(),
                    os_version: "test".into(),
                    caps: Caps::all(),
                    resume_token: Some(token),
                },
            })
            .await
            .unwrap();
        assert_eq!(
            ack.resume_accepted,
            Some(false),
            "A fresh token must not bypass updated grants or trust"
        );
        client.inner().close(0u32.into(), b"test complete");
        task.abort();
        let _ = task.await;
        invalidate_resume(&fp);
    }
}

#[test]
fn resume_without_recorded_authentication_policy_is_rejected() {
    let fingerprint = "unrecorded-system-auth-policy";
    remember_resume(fingerprint, &[17; 16], &test_ack(), Caps::all(), None);
    assert!(!resume_policy_matches(
        fingerprint,
        &removent_core::AuthenticationSettings::default()
    ));
    invalidate_resume(fingerprint);
}

#[test]
fn active_session_never_expires_mid_session_and_unconfirmed_rotations_preserve_prev_token() {
    let fp = "active-and-two-phase-resume-test";
    let t1 = [11u8; 16];
    let t2 = [22u8; 16];
    let t3 = [33u8; 16];
    let t4 = [44u8; 16];
    remember_resume(fp, &t1, &test_ack(), Caps::all(), None);
    {
        let mut store = resume_store().lock().unwrap();
        // Simulate a 2-hour continuous session before a sudden Wi-Fi -> 5G switch.
        store.get_mut(fp).unwrap().issued_at = now_unix().saturating_sub(7200);
    }
    assert!(
        validate_resume_full(fp, &t1).is_some(),
        "live session entry must remain valid for zombie preemption regardless of session age"
    );

    // Rotation 1: client presents t1 -> host issues t2 (unconfirmed).
    let (_, caps, matched_prev, was_confirmed) = validate_resume_state(fp, &t1).unwrap();
    assert!(!matched_prev);
    stage_resume_rotation(fp, &t2, &test_ack(), caps, &t1, matched_prev, was_confirmed);

    // Rotation 2 (mid-handshake drop before client ever confirmed t2!): client
    // retries with t1 -> t1 must STILL be preserved as prev_token alongside t3!
    let (_, caps, matched_prev, was_confirmed) = validate_resume_state(fp, &t1).unwrap();
    assert!(matched_prev && !was_confirmed);
    stage_resume_rotation(fp, &t3, &test_ack(), caps, &t1, matched_prev, was_confirmed);
    assert!(
        validate_resume_state(fp, &t1).is_some(),
        "unconfirmed mid-handshake drops must not burn client's last confirmed token"
    );

    // Once t3 IS confirmed by post-handshake session traffic, one final fallback
    // presentation of t1 retires t1 cleanly per §7.4.
    confirm_resume(fp);
    let (_, caps, matched_prev, was_confirmed) = validate_resume_state(fp, &t1).unwrap();
    assert!(matched_prev && was_confirmed);
    stage_resume_rotation(fp, &t4, &test_ack(), caps, &t1, matched_prev, was_confirmed);
    assert!(validate_resume_state(fp, &t1).is_none());
    assert!(validate_resume_state(fp, &t4).is_some());

    // After session teardown (`refresh_resume`), entry expires once RESUME_WINDOW_SECS passes.
    refresh_resume(fp);
    {
        let mut store = resume_store().lock().unwrap();
        store.get_mut(fp).unwrap().issued_at = now_unix().saturating_sub(RESUME_WINDOW_SECS + 1);
    }
    assert!(validate_resume_state(fp, &t4).is_none());
    invalidate_resume(fp);
}
