use super::*;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn resume_rejects_unknown_token() {
    let (host_id, _hd) = identity_for("E2EHost2");
    let bogus = [7u8; 16];
    assert!(removent_host::validate_resume_for("unknown-fp", &bogus).is_none());
    let _ = host_id;
}

/// Quick-resume real reconnect: first connect pairs and gets a token → close →
/// quick_resume recovers without pairing, and the host rotates the token (the old token
/// is single-use; the new token reaches the client via NegotiateReply).
#[tokio::test(flavor = "multi_thread", worker_threads = 6)]
async fn quick_resume_reconnects_and_rotates_token() {
    let (client_id, _cd) = identity_for("ResumeClient");
    let (host_id, _hd) = identity_for("ResumeHost");

    let (ep_server, _server_pin) = make_server_endpoint(
        "127.0.0.1:0".parse().unwrap(),
        &host_id,
        PinState::new([], true),
    )
    .unwrap();
    let server_addr = ep_server.local_addr().unwrap();

    let (pin_tx, pin_from_host) = oneshot::channel::<String>();
    let pin_tx = std::sync::Mutex::new(Some(pin_tx));
    let (report_tx, mut report_rx) = mpsc::channel::<(String, [u8; 16], [u8; 16])>(1);

    let host_task = tokio::spawn(async move {
        let mut peers = PeersStore::in_memory();
        let display = removent_proto::DisplayInfo {
            id: 1,
            w_px: W as u32,
            h_px: H as u32,
            scale: 2.0,
            dpi: 192,
            is_main: true,
        };
        let mk_cfg = || HostConfig {
            authentication: removent_core::AuthenticationSettings {
                mode: removent_core::AuthenticationMode::PairingCode,
                ..Default::default()
            },
            auth_paths: None,
            audio_available: true,
            preapproved_only: false,
            device_name: "ResumeHost".into(),
            admission: AdmissionMode::AlwaysAsk,
            video_bitrate_kbps: 3_000,
            video_fps: 30,
            input_sink: None,
            local_clip: None,
            mobile_host: false,
        };
        // First connection: pairing + admission (auto-allow).
        let incoming1 = ep_server.accept().await.expect("incoming1");
        let conn1 = RvpConnection::new(incoming1.await.expect("conn1"));
        let interactions1 = {
            let pin_tx = pin_tx.lock().unwrap().take().expect("pin tx");
            HostInteractions {
                show_pairing_pin: Box::new(move |pin| {
                    let _ = pin_tx.send(pin);
                }),
                admission_prompt: Box::new(|_, _| {
                    Box::pin(async { true }) as std::pin::Pin<Box<dyn Future<Output = bool> + Send>>
                }),
            }
        };
        let (est1, _kf1, _br1, _cr1, _sink1, _src1) = serve_connection(
            conn1.clone(),
            &host_id,
            &mut peers,
            &mk_cfg(),
            interactions1,
            display.clone(),
        )
        .await
        .expect("serve1");

        // Resumed connection: skips pairing/admission, directly Accept + rotate token.
        let incoming2 = ep_server.accept().await.expect("incoming2");
        let conn2 = RvpConnection::new(incoming2.await.expect("conn2"));
        let (est2, _kf2, _br2, _cr2, _sink2, _src2) = serve_connection(
            conn2.clone(),
            &host_id,
            &mut peers,
            &mk_cfg(),
            HostInteractions {
                show_pairing_pin: Box::new(|_| panic!("resume must skip pairing")),
                admission_prompt: Box::new(|_, _| {
                    Box::pin(async {
                        panic!("resume must skip admission");
                        #[allow(unreachable_code)]
                        false
                    }) as std::pin::Pin<Box<dyn Future<Output = bool> + Send>>
                }),
            },
            display,
        )
        .await
        .expect("serve2 resume");
        let report = (
            est1.peer_fp_hex.clone(),
            est1.resume_token,
            est2.resume_token,
        );
        report_tx.send(report).await.expect("report");
        let _keep = (conn1, conn2, est1, est2);
        tokio::time::sleep(Duration::from_secs(30)).await;
    });

    // PIN forwarding (only when pairing actually asks for it).
    let pin_request: removent_client::PinRequest = Box::new(move |_, pin_tx| {
        tokio::spawn(async move {
            if let Ok(pin) = pin_from_host.await {
                let _ = pin_tx.send(pin);
            }
        });
    });

    let (ep_client, _client_pin) = make_client_endpoint(
        "127.0.0.1:0".parse().unwrap(),
        &client_id,
        PinState::new([], true),
    )
    .unwrap();
    let mk_cfg = || ClientConfig {
        native_video: false,
        video_quality: Default::default(),
        host_identity_verified: false,
        pairing_code: None,
        device_name: "ResumeClient".into(),
        caps: Caps::all(),
        local_clip: None,
    };

    let session1 = connect_session(
        ep_client.clone(),
        server_addr,
        &client_id,
        mk_cfg(),
        None,
        None,
        Some(pin_request),
    )
    .await
    .expect("first connect");
    let token1 = session1.current_resume_token().expect("token1");
    let ack1 = session1.negotiated.clone();
    session1.close().await.expect("close");

    let session2 = quick_resume(
        ep_client.clone(),
        server_addr,
        &client_id,
        mk_cfg(),
        token1,
        ack1,
    )
    .await
    .expect("quick resume");

    let (peer_fp, host_token1, host_token2) =
        tokio::time::timeout(Duration::from_secs(10), report_rx.recv())
            .await
            .expect("host report timeout")
            .expect("host report");

    assert_eq!(host_token1, token1, "host issued token matches client");
    assert_ne!(host_token2, token1, "token must rotate on resume");

    // The consumed token survives one more validation as the tolerated previous
    // generation (a lost rotation reply must not strand the client, §7.4); the
    // rotated token is the current one.
    assert!(removent_host::validate_resume_for(&peer_fp, &host_token2).is_some());
    assert!(
        removent_host::validate_resume_for(&peer_fp, &token1).is_some(),
        "previous-generation token is tolerated once"
    );

    // The client receives the rotated new token via the pump.
    let dl = tokio::time::Instant::now() + Duration::from_secs(3);
    loop {
        if session2.current_resume_token() == Some(host_token2) {
            break;
        }
        assert!(
            tokio::time::Instant::now() < dl,
            "client never received rotated token"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    session2.close().await.expect("close2");
    host_task.abort();
}

/// Verify that `FAST_START` collapses both trusted initial connect and quick-resume
/// into a single 1-RTT application control flight over an 80ms RTT WAN link
/// (QUIC 1 RTT + RVP 1 RTT = ~2 RTTs ≈ 160ms total, vs legacy 4 RTTs >= 320ms),
/// and populates the rotated `resume_token` synchronously upon returning.
#[tokio::test(flavor = "multi_thread", worker_threads = 6)]
async fn fast_start_establishes_trusted_and_resumed_sessions_in_single_control_flight() {
    let (client_id, _cd) = identity_for("FastStartClient");
    let (host_id, _hd) = identity_for("FastStartHost");
    let host_fp = host_id.fingerprint;

    let (ep_server, _) = make_server_endpoint(
        "127.0.0.1:0".parse().unwrap(),
        &host_id,
        PinState::new([client_id.fingerprint], false),
    )
    .unwrap();
    let real_host_addr = ep_server.local_addr().unwrap();

    // 80ms RTT FIFO UDP delay proxy (40ms one-way each direction, preserving wire order).
    let front = Arc::new(tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap());
    let back = Arc::new(tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap());
    back.connect(real_host_addr).await.unwrap();
    let proxy_addr = front.local_addr().unwrap();
    let front_rx = front.clone();
    let back_rx = back.clone();
    let proxy_task = tokio::spawn(async move {
        let peer_slot = Arc::new(std::sync::Mutex::new(None));
        let (up_tx, mut up_rx) =
            tokio::sync::mpsc::unbounded_channel::<(tokio::time::Instant, Vec<u8>)>();
        let (down_tx, mut down_rx) = tokio::sync::mpsc::unbounded_channel::<(
            tokio::time::Instant,
            std::net::SocketAddr,
            Vec<u8>,
        )>();
        let peer_set = peer_slot.clone();
        let f_in = front_rx.clone();
        let up_read = tokio::spawn(async move {
            let mut buf = [0u8; 65535];
            while let Ok((n, src)) = f_in.recv_from(&mut buf).await {
                *peer_set.lock().unwrap() = Some(src);
                let _ = up_tx.send((
                    tokio::time::Instant::now() + Duration::from_millis(40),
                    buf[..n].to_vec(),
                ));
            }
        });
        let b_out = back_rx.clone();
        let up_write = tokio::spawn(async move {
            while let Some((due, pkt)) = up_rx.recv().await {
                tokio::time::sleep_until(due).await;
                let _ = b_out.send(&pkt).await;
            }
        });
        let down_read = tokio::spawn(async move {
            let mut buf = [0u8; 65535];
            while let Ok(n) = back_rx.recv(&mut buf).await {
                if let Some(dst) = *peer_slot.lock().unwrap() {
                    let _ = down_tx.send((
                        tokio::time::Instant::now() + Duration::from_millis(40),
                        dst,
                        buf[..n].to_vec(),
                    ));
                }
            }
        });
        let down_write = tokio::spawn(async move {
            while let Some((due, dst, pkt)) = down_rx.recv().await {
                tokio::time::sleep_until(due).await;
                let _ = front_rx.send_to(&pkt, dst).await;
            }
        });
        let _ = tokio::join!(up_read, up_write, down_read, down_write);
    });

    let fp_hex = client_id.fingerprint_hex();
    let host_task = tokio::spawn(async move {
        let mut peers = PeersStore::in_memory();
        peers
            .upsert(removent_core::PeerRecord {
                fingerprint: fp_hex.clone(),
                name: "FastStartClient".into(),
                short_fp: fp_hex[..16].into(),
                granted_caps: Caps::all(),
                trusted: true,
                added_at_unix: 0,
                last_connected_unix: 0,
            })
            .unwrap();
        let display = removent_proto::DisplayInfo {
            id: 1,
            w_px: W as u32,
            h_px: H as u32,
            scale: 2.0,
            dpi: 192,
            is_main: true,
        };
        let cfg = HostConfig {
            authentication: removent_core::AuthenticationSettings {
                mode: removent_core::AuthenticationMode::PairingCode,
                ..Default::default()
            },
            auth_paths: None,
            audio_available: false,
            preapproved_only: false,
            device_name: "FastStartHost".into(),
            admission: AdmissionMode::TrustedAuto,
            video_bitrate_kbps: 12_000,
            video_fps: 60,
            input_sink: None,
            local_clip: None,
            mobile_host: false,
        };
        let mut sessions = Vec::new();
        for _ in 0..2 {
            let incoming = ep_server.accept().await.unwrap();
            let conn = RvpConnection::new(incoming.await.unwrap());
            let served = serve_connection(
                conn.clone(),
                &host_id,
                &mut peers,
                &cfg,
                HostInteractions {
                    show_pairing_pin: Box::new(|_| panic!("trusted peer must not pair")),
                    admission_prompt: Box::new(|_, _| Box::pin(async { false })),
                },
                display.clone(),
            )
            .await
            .expect("fast_start serve");
            sessions.push((conn, served));
        }
        tokio::time::sleep(Duration::from_secs(5)).await;
    });

    let (ep_client, _) = make_client_endpoint(
        "127.0.0.1:0".parse().unwrap(),
        &client_id,
        PinState::new([host_fp], false),
    )
    .unwrap();
    let mk_cfg = || ClientConfig {
        native_video: false,
        video_quality: removent_proto::VideoQuality::Ultra,
        host_identity_verified: true,
        pairing_code: None,
        device_name: "FastStartClient".into(),
        caps: Caps {
            audio: false,
            ..Caps::all()
        },
        local_clip: None,
    };

    // 1. Trusted initial connect over 80ms RTT: QUIC (1 RTT = 80ms) + RVP FAST_START (1 RTT = 80ms) ≈ 160ms.
    let t0 = std::time::Instant::now();
    let session1 = connect_session(
        ep_client.clone(),
        proxy_addr,
        &client_id,
        mk_cfg(),
        None,
        None,
        None,
    )
    .await
    .expect("1-RTT fast trusted connect");
    let initial_ms = t0.elapsed().as_millis();
    assert_ne!(
        session1.host_features & removent_proto::feature_bits::FAST_START,
        0
    );
    let token1 = session1
        .current_resume_token()
        .expect("token1 immediately available");
    let ack1 = session1.negotiated.clone();
    assert!(
        initial_ms < 300,
        "1-RTT FAST_START trusted connect over 80ms RTT should take ~160ms (<300ms, legacy 4-RTT >=320ms), got {initial_ms}ms"
    );
    session1.close().await.unwrap();

    // 2. Quick-resume over 80ms RTT: also completes in ~160ms and synchronously rotates token!
    let t1 = std::time::Instant::now();
    let session2 = quick_resume(ep_client, proxy_addr, &client_id, mk_cfg(), token1, ack1)
        .await
        .expect("1-RTT fast quick_resume");
    let resume_ms = t1.elapsed().as_millis();
    let token2 = session2
        .current_resume_token()
        .expect("rotated token2 synchronously available before pump poll");
    assert_ne!(token2, token1, "resume must rotate token synchronously");
    assert!(
        resume_ms < 300,
        "1-RTT FAST_START quick_resume over 80ms RTT should take ~160ms (<300ms), got {resume_ms}ms"
    );

    session2.close().await.unwrap();
    proxy_task.abort();
    host_task.abort();
}

/// Verify two-phase idempotent resume token rotation + automatic client transient
/// handshake retry under unstable network conditions:
/// Even if the host accepts `HandshakeClient(token1)` and rotates its internal
/// state twice while downstream reply packets are severed mid-handshake (before
/// the client ever confirms post-handshake traffic), `token1` is NOT burned and
/// automatic retry recovers the session seamlessly once packets pass again!
#[tokio::test(flavor = "multi_thread", worker_threads = 6)]
async fn flapping_network_mid_handshake_preserves_resume_token_and_auto_recovers() {
    let (client_id, _cd) = identity_for("FlapClient");
    let (host_id, _hd) = identity_for("FlapHost");
    let host_fp = host_id.fingerprint;

    let (ep_server, _) = make_server_endpoint(
        "127.0.0.1:0".parse().unwrap(),
        &host_id,
        PinState::new([client_id.fingerprint], false),
    )
    .unwrap();
    let real_host_addr = ep_server.local_addr().unwrap();

    // Controllable UDP proxy: when `drop_downstream_control` is true, drops
    // post-TLS server-to-client application packets to sever the RVP handshake
    // right after the host consumes and rotates `resume_token`!
    let front = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let back = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
    back.connect(real_host_addr).await.unwrap();
    let proxy_addr = front.local_addr().unwrap();
    let sever_downstream = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let sever_flag = sever_downstream.clone();
    let proxy_task = tokio::spawn(async move {
        let mut peer = None;
        let mut a = [0u8; 65535];
        let mut b = [0u8; 65535];
        loop {
            tokio::select! {
                Ok((n, src)) = front.recv_from(&mut a) => {
                    peer = Some(src);
                    let _ = back.send(&a[..n]).await;
                }
                Ok(n) = back.recv(&mut b) => {
                    if sever_flag.load(std::sync::atomic::Ordering::Acquire) {
                        continue;
                    }
                    if let Some(dst) = peer {
                        let _ = front.send_to(&b[..n], dst).await;
                    }
                }
            }
        }
    });

    let (rotated_twice_tx, rotated_twice_rx) = oneshot::channel::<()>();
    let sever_in_host = sever_downstream.clone();
    let host_task = tokio::spawn(async move {
        // Use Password auth mode so an invalidated resume_token CANNOT silently
        // succeed via trusted-device fallback without credentials!
        let mut peers = PeersStore::in_memory();
        let display = removent_proto::DisplayInfo {
            id: 1,
            w_px: W as u32,
            h_px: H as u32,
            scale: 1.0,
            dpi: 96,
            is_main: true,
        };
        let cfg = HostConfig {
            authentication: removent_core::AuthenticationSettings {
                mode: removent_core::AuthenticationMode::Password,
                password: "correct-horse-battery".into(),
                ..Default::default()
            },
            auth_paths: None,
            audio_available: false,
            preapproved_only: false,
            device_name: "FlapHost".into(),
            admission: AdmissionMode::TrustedAuto,
            video_bitrate_kbps: 4_000,
            video_fps: 30,
            input_sink: None,
            local_clip: None,
            mobile_host: false,
        };

        // Initial authenticated connection (issues token1).
        let conn1 = RvpConnection::new(ep_server.accept().await.unwrap().await.unwrap());
        let (est1, _, _, _, _, _) = serve_connection(
            conn1.clone(),
            &host_id,
            &mut peers,
            &cfg,
            HostInteractions {
                show_pairing_pin: Box::new(|_| {}),
                admission_prompt: Box::new(|_, _| Box::pin(async { true })),
            },
            display.clone(),
        )
        .await
        .expect("serve1");
        let _keep1 = (conn1, est1);

        // Two consecutive resume attempts where the network blackholes right after
        // the host rotates `token1` (before the client ever receives NegotiateReply!).
        let mut held = Vec::new();
        let mut signal = Some(rotated_twice_tx);
        for attempt in 0..3 {
            let incoming = ep_server.accept().await.unwrap();
            let conn = RvpConnection::new(incoming.await.unwrap());
            if attempt < 2 {
                // Sever downstream right after QUIC TLS finishes so HandshakeClient
                // reaches the host (rotating the token!), while HandshakeServer is lost!
                let flag = sever_in_host.clone();
                let served = removent_host::serve_connection_with_display(
                    conn.clone(),
                    &host_id,
                    &mut peers,
                    &cfg,
                    HostInteractions {
                        show_pairing_pin: Box::new(|_| {}),
                        admission_prompt: Box::new(|_, _| Box::pin(async { false })),
                    },
                    false,
                    || {
                        let d = display.clone();
                        async move {
                            flag.store(true, std::sync::atomic::Ordering::Release);
                            Ok(d)
                        }
                    },
                )
                .await
                .expect("host rotated token despite downstream drop");
                held.push((conn, served));
                if attempt == 1
                    && let Some(tx) = signal.take()
                {
                    let _ = tx.send(());
                }
            } else {
                let served = serve_connection(
                    conn.clone(),
                    &host_id,
                    &mut peers,
                    &cfg,
                    HostInteractions {
                        show_pairing_pin: Box::new(|_| {}),
                        admission_prompt: Box::new(|_, _| Box::pin(async { false })),
                    },
                    display.clone(),
                )
                .await
                .expect("3rd resume attempt must succeed with preserved token1");
                held.push((conn, served));
            }
        }
        tokio::time::sleep(Duration::from_secs(5)).await;
    });

    let (ep_client, _) = make_client_endpoint(
        "127.0.0.1:0".parse().unwrap(),
        &client_id,
        PinState::new([host_fp], false),
    )
    .unwrap();
    let mk_cfg = || ClientConfig {
        native_video: false,
        video_quality: Default::default(),
        host_identity_verified: true,
        pairing_code: None,
        device_name: "FlapClient".into(),
        caps: Caps {
            audio: false,
            ..Caps::all()
        },
        local_clip: None,
    };

    let session1 = connect_session(
        ep_client.clone(),
        proxy_addr,
        &client_id,
        mk_cfg(),
        None,
        None,
        Some(Box::new(|_, tx| {
            let _ = tx.send("correct-horse-battery".into());
        })),
    )
    .await
    .expect("initial password connect");
    let token1 = session1.current_resume_token().expect("token1");
    let ack1 = session1.negotiated.clone();
    session1.close().await.unwrap();

    // Simulate two severed reconnect handshakes where HandshakeServer is lost:
    for _ in 0..2 {
        sever_downstream.store(false, std::sync::atomic::Ordering::Release);
        let c = RvpConnection::new(
            ep_client
                .connect(proxy_addr, "removent")
                .unwrap()
                .await
                .unwrap(),
        );
        let res = c
            .connect_handshake_with_timeout(
                removent_proto::HandshakeClient {
                    magic: removent_proto::MAGIC,
                    proto_version: removent_proto::PROTO_VERSION,
                    feature_bits: removent_proto::feature_bits::AUTH_METHODS
                        | removent_proto::feature_bits::DYNAMIC_VIDEO
                        | removent_proto::VideoQuality::Ultra.to_fast_feature_bits(),
                    hello: removent_proto::Hello {
                        app_version: "test".into(),
                        device_name: "FlapClient".into(),
                        os_version: "test".into(),
                        caps: Caps {
                            audio: false,
                            ..Caps::all()
                        },
                        resume_token: Some(token1),
                    },
                },
                Duration::from_millis(250),
            )
            .await;
        assert!(res.is_err(), "severed downstream must drop HandshakeServer");
    }
    tokio::time::timeout(Duration::from_secs(3), rotated_twice_rx)
        .await
        .unwrap()
        .unwrap();

    // Network stabilizes: quick_resume with original `token1` MUST still succeed
    // without asking for the password (pin_request = None)!
    sever_downstream.store(false, std::sync::atomic::Ordering::Release);
    let session3 = quick_resume(ep_client, proxy_addr, &client_id, mk_cfg(), token1, ack1)
        .await
        .expect("token1 must survive repeated unconfirmed mid-handshake drops");
    let token_final = session3.current_resume_token().expect("rotated token");
    assert_ne!(token_final, token1);

    session3.close().await.unwrap();
    proxy_task.abort();
    host_task.abort();
}
