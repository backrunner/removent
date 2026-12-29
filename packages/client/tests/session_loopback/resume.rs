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

/// Verify that when an ISP or enterprise firewall completely blackholes UDP on
/// the host port, `connect_session_happy_eyeballs` (including first-use TOFU
/// certificate confirmation) automatically falls back after the 350ms stagger to
/// native mutual-TLS 1.3 TCP on the exact same port, decodes hybrid keyframe +
/// datagram video frames, and delivers real-time pointer input.
#[tokio::test(flavor = "multi_thread", worker_threads = 6)]
async fn udp_blackhole_staggered_connect_falls_back_to_same_port_tcp_and_streams_media_and_input() {
    use removent_client::connect_session_happy_eyeballs;
    use removent_net::{accept_tcp_connection, make_tcp_server_listener};

    let (client_id, _cd) = identity_for("TcpFallbackClient");
    let (host_id, _hd) = identity_for("TcpFallbackHost");
    let expected_host_fp = host_id.fingerprint;

    // Bind a silent UDP socket that never responds (simulating 100% ISP UDP blackhole),
    // and bind the native mutual-TLS 1.3 TCP RVP listener on the EXACT same port.
    let blackhole_udp = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    let dual_addr = blackhole_udp.local_addr().unwrap();
    let (tcp_listener, tcp_acceptor, _) =
        make_tcp_server_listener(dual_addr, &host_id, PinState::new([], true))
            .await
            .expect("bind same-port TCP listener");

    let recorder = Arc::new(removent_host::RecorderInputSink::default());
    let recorder_for_host = recorder.clone();
    let fp_hex = client_id.fingerprint_hex();

    let host_task = tokio::spawn(async move {
        // First inbound TCP connection is the certificate confirmation probe: accept TLS
        // and let the client close it after reading the certificate fingerprint.
        let (probe_tcp, _) = tcp_listener.accept().await.unwrap();
        let probe_conn = accept_tcp_connection(probe_tcp, &tcp_acceptor)
            .await
            .expect("accept TCP probe");
        let _ = tokio::time::timeout(Duration::from_secs(3), probe_conn.inner().closed()).await;

        // Second inbound TCP connection is the real session after confirmation.
        let (sess_tcp, _) = tcp_listener.accept().await.unwrap();
        let conn = accept_tcp_connection(sess_tcp, &tcp_acceptor)
            .await
            .expect("accept TCP session");
        assert!(conn.is_tcp());

        let mut peers = PeersStore::in_memory();
        peers
            .upsert(removent_core::PeerRecord {
                fingerprint: fp_hex.clone(),
                name: "TcpFallbackClient".into(),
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
            scale: 1.0,
            dpi: 96,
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
            device_name: "TcpFallbackHost".into(),
            admission: AdmissionMode::TrustedAuto,
            video_bitrate_kbps: 6_000,
            video_fps: 30,
            input_sink: Some(recorder_for_host),
            local_clip: None,
            mobile_host: false,
        };

        let (established, kf_rx, quality_rx, cmd_rx, sink, source) = serve_connection(
            conn.clone(),
            &host_id,
            &mut peers,
            &cfg,
            HostInteractions {
                show_pairing_pin: Box::new(|_| panic!("trusted peer must not pair")),
                admission_prompt: Box::new(|_, _| Box::pin(async { false })),
            },
            display,
        )
        .await
        .expect("serve TCP connection");

        let mut d = removent_host::delivery::DeliveryHealth::new(conn.clone());
        d.video_datagram = established.video_datagram;
        let delivery_dgram = Arc::new(d);
        let pump_deps = removent_host::ControlPumpDeps {
            automation: None,
            conn: conn.clone(),
            kf_tx: Some(established.keyframe_req_tx.clone()),
            controller: Some(established.controller.clone()),
            window_ms: 250,
            input: cfg.input_sink.clone(),
            local_clip: None,
            quality_tx: Some(established.quality_tx.clone()),
            caps: established.peer_caps,
            clip_state: None,
            cancel: established.cancel.clone(),
            peer_fp: Some(established.peer_fp_hex.clone()),
            delivery: Some(delivery_dgram.clone()),
        };
        let _pump = removent_host::spawn_control_pump(source, sink, pump_deps, cmd_rx);
        let (video_tx, video_rx) =
            removent_core::latest::channel::<removent_media_capture::CapturedVideoFrame>();
        let media_stream = conn.open_media_stream().await.unwrap();
        let _video = spawn_video_loop(
            media_stream,
            video_rx,
            kf_rx,
            quality_rx,
            established.ack.video.codec,
            W,
            H,
            established.ack.video.max_bitrate_kbps,
            established.ack.video.max_fps,
            established.cancel.clone(),
            None,
            1,
            Some(delivery_dgram),
            None,
        );

        for t in 0..14 {
            let _ = video_tx.send(removent_media_capture::CapturedVideoFrame {
                pixels: removent_media_capture::CapturedPixels::Bgra(synthetic_bgra(t).into()),
                pts_us: (t as i64 + 1) * 33_333,
                width: W,
                height: H,
                generation: 0,
                dirty_ratio: Some(1.0),
            });
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
        let _ = conn.inner().closed().await;
        established.cancel.cancel();
    });

    let confirmed_once = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let confirmed_flag = confirmed_once.clone();
    let started = std::time::Instant::now();
    let (mut session, chosen_addr) = connect_session_happy_eyeballs(
        &[dual_addr],
        PinState::new([], true),
        &client_id,
        ClientConfig {
            native_video: false,
            video_quality: Default::default(),
            host_identity_verified: true,
            pairing_code: None,
            device_name: "TcpFallbackClient".into(),
            caps: Caps {
                audio: false,
                ..Caps::all()
            },
            local_clip: None,
        },
        None,
        None,
        None,
        Some(Box::new(move |fp, answer| {
            assert_eq!(fp, expected_host_fp);
            assert!(
                !confirmed_flag.swap(true, std::sync::atomic::Ordering::AcqRel),
                "must confirm certificate only once"
            );
            let _ = answer.send(true);
        })),
    )
    .await
    .expect("staggered TCP fallback must succeed despite 100% UDP blackhole");

    assert!(confirmed_once.load(std::sync::atomic::Ordering::Acquire));
    assert_eq!(chosen_addr, dual_addr);
    assert!(
        session.is_tcp(),
        "session must run over native TLS 1.3 TCP when UDP is blackholed"
    );
    assert!(
        started.elapsed() < Duration::from_millis(1800),
        "staggered TCP fallback took too long: {:?}",
        started.elapsed()
    );

    // Verify both initial keyframe and subsequent delta P-frames decode cleanly over TCP mux.
    let mut decoded_count = 0usize;
    let mut last_pts = -1i64;
    let decode_deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while decoded_count < 4 && tokio::time::Instant::now() < decode_deadline {
        let frame = tokio::time::timeout(Duration::from_secs(2), session.decoded_bgra_rx.recv())
            .await
            .expect("video frame timeout over TCP")
            .expect("video channel open");
        assert_eq!((frame.width, frame.height), (W as u32, H as u32));
        if frame.pts_us > last_pts {
            last_pts = frame.pts_us;
            decoded_count += 1;
        }
    }
    assert!(
        decoded_count >= 4,
        "expected keyframe + delta frames over TCP mux, got {decoded_count}"
    );

    // Verify priority-preempted pointer input arrives cleanly while media streams.
    session
        .send_input_mouse(1, 128.0, 96.0, 1, removent_proto::MouseKind::LeftDown)
        .await
        .expect("send mouse over TCP");
    tokio::time::timeout(Duration::from_secs(2), async {
        while recorder.events.lock().unwrap().is_empty() {
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
    })
    .await
    .expect("host must receive pointer input over TCP mux");

    session.close().await.expect("clean close over TCP");
    drop(blackhole_udp);
    host_task.abort();
}

/// Verify that an active QUIC session experiencing sustained severe ISP UDP QoS
/// packet policing (55% downstream UDP drop overwhelming XOR FEC while TCP on the
/// same port remains healthy) detects `quic_qos_degraded()` within ~4s and
/// seamlessly hot-migrates the live session to native TLS 1.3 TCP in 1 RTT via
/// `Recovery` + `NativeResume` (`resume_token`) without re-authenticating.
#[tokio::test(flavor = "multi_thread", worker_threads = 6)]
async fn live_quic_session_under_severe_isp_udp_qos_hot_switches_to_tcp_via_resume_token() {
    use removent_client::{
        connect_session_dual_path,
        recovery::{NativeResume, Recovery},
    };
    use removent_net::{accept_tcp_connection, make_tcp_server_listener};

    let (client_id, _cd) = identity_for("QosSwitchClient");
    let (host_id, _hd) = identity_for("QosSwitchHost");
    let host_fp = host_id.fingerprint;

    let auth_settings = removent_core::AuthenticationSettings {
        mode: removent_core::AuthenticationMode::Password,
        password: "qos-hot-switch-pw".into(),
        ..Default::default()
    };

    // Host listens on both UDP (QUIC) and TCP (TLS 1.3 RVP) on `real_host_addr`.
    let (tcp_host_listener, tcp_acceptor, _) = make_tcp_server_listener(
        "127.0.0.1:0".parse().unwrap(),
        &host_id,
        PinState::new([], true),
    )
    .await
    .unwrap();
    let real_host_addr = tcp_host_listener.local_addr().unwrap();
    let (ep_server, _) =
        make_server_endpoint(real_host_addr, &host_id, PinState::new([], true)).unwrap();

    // Dual-protocol proxy on `proxy_addr`:
    // - TCP forwards losslessly to `real_host_addr`
    // - UDP forwards to `real_host_addr`, dropping `udp_drop_pct`% of downstream packets.
    let tcp_proxy_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let proxy_addr = tcp_proxy_listener.local_addr().unwrap();
    let udp_front = Arc::new(tokio::net::UdpSocket::bind(proxy_addr).await.unwrap());
    let udp_back = Arc::new(tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap());
    udp_back.connect(real_host_addr).await.unwrap();

    let udp_drop_pct = Arc::new(std::sync::atomic::AtomicU32::new(0));
    let drop_cfg = udp_drop_pct.clone();

    let tcp_proxy_task = tokio::spawn(async move {
        while let Ok((mut inbound, _)) = tcp_proxy_listener.accept().await {
            tokio::spawn(async move {
                if let Ok(mut outbound) = tokio::net::TcpStream::connect(real_host_addr).await {
                    let _ = inbound.set_nodelay(true);
                    let _ = outbound.set_nodelay(true);
                    let _ = tokio::io::copy_bidirectional(&mut inbound, &mut outbound).await;
                }
            });
        }
    });

    let udp_proxy_task = tokio::spawn(async move {
        let client_slot = Arc::new(std::sync::Mutex::new(None));
        let slot_up = client_slot.clone();
        let f_up = udp_front.clone();
        let b_up = udp_back.clone();
        let up = tokio::spawn(async move {
            let mut buf = [0u8; 65535];
            while let Ok((n, src)) = f_up.recv_from(&mut buf).await {
                *slot_up.lock().unwrap() = Some(src);
                let _ = b_up.send(&buf[..n]).await;
            }
        });
        let down = tokio::spawn(async move {
            let mut buf = [0u8; 65535];
            let mut counter = 0u32;
            while let Ok(n) = udp_back.recv(&mut buf).await {
                let pct = drop_cfg.load(std::sync::atomic::Ordering::Relaxed);
                counter = counter.wrapping_add(1);
                // Deterministic uniform drop (`pct` out of every 100 packets, minimum
                // keeping periodic ACKs alive while obliterating multi-shard video bursts).
                if pct > 0 && (counter.wrapping_mul(37) % 100) < pct {
                    continue;
                }
                let dst = *client_slot.lock().unwrap();
                if let Some(dst) = dst {
                    let _ = udp_front.send_to(&buf[..n], dst).await;
                }
            }
        });
        let _ = tokio::join!(up, down);
    });

    let host_task = tokio::spawn(async move {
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
            authentication: auth_settings,
            auth_paths: None,
            audio_available: false,
            preapproved_only: false,
            device_name: "QosSwitchHost".into(),
            admission: AdmissionMode::TrustedAuto,
            video_bitrate_kbps: 8_000,
            video_fps: 30,
            input_sink: None,
            local_clip: None,
            mobile_host: false,
        };

        // Session 1 arrives over QUIC; Session 2 hot-resumes over TCP!
        let mut active_cancels: Vec<tokio_util::sync::CancellationToken> = Vec::new();
        let mut held_sessions = Vec::new();
        for idx in 0..2 {
            let conn = tokio::select! {
                inc = ep_server.accept() => {
                    RvpConnection::new(inc.unwrap().await.unwrap())
                }
                tcp = tcp_host_listener.accept() => {
                    let (stream, _) = tcp.unwrap();
                    accept_tcp_connection(stream, &tcp_acceptor).await.unwrap()
                }
            };
            if idx == 0 {
                assert!(!conn.is_tcp(), "initial session must use QUIC");
            } else {
                assert!(
                    conn.is_tcp(),
                    "failover session must use native TLS 1.3 TCP"
                );
            }
            for old in active_cancels.drain(..) {
                old.cancel();
            }

            let fp_peer = conn.peer_fingerprint().map(hex::encode);
            let (established, kf_rx, quality_rx, cmd_rx, sink, source) = serve_connection(
                conn.clone(),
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
            .expect("host serve_connection");

            active_cancels.push(established.cancel.clone());
            let (video_tx, video_rx) =
                removent_core::latest::channel::<removent_media_capture::CapturedVideoFrame>();
            let mut d = removent_host::delivery::DeliveryHealth::new(conn.clone());
            d.video_datagram = established.video_datagram;
            let delivery = Arc::new(d);
            let pump_deps = removent_host::ControlPumpDeps {
                automation: None,
                conn: conn.clone(),
                kf_tx: Some(established.keyframe_req_tx.clone()),
                controller: Some(established.controller.clone()),
                window_ms: 250,
                input: None,
                local_clip: None,
                quality_tx: Some(established.quality_tx.clone()),
                caps: established.peer_caps,
                clip_state: None,
                cancel: established.cancel.clone(),
                peer_fp: fp_peer,
                delivery: Some(delivery.clone()),
            };
            let _pump = removent_host::spawn_control_pump(source, sink, pump_deps, cmd_rx);
            let media_stream = conn.open_media_stream().await.unwrap();
            let _video = spawn_video_loop(
                media_stream,
                video_rx,
                kf_rx,
                quality_rx,
                established.ack.video.codec,
                W,
                H,
                established.ack.video.max_bitrate_kbps,
                established.ack.video.max_fps,
                established.cancel.clone(),
                None,
                1,
                Some(delivery),
                None,
            );
            let feed_cancel = established.cancel.clone();
            tokio::spawn(async move {
                let mut t = 0usize;
                while !feed_cancel.is_cancelled() {
                    let _ = video_tx.send(removent_media_capture::CapturedVideoFrame {
                        pixels: removent_media_capture::CapturedPixels::Bgra(
                            synthetic_bgra(t).into(),
                        ),
                        pts_us: (t as i64 + 1) * 33_333,
                        width: W,
                        height: H,
                        generation: 0,
                        dirty_ratio: Some(1.0),
                    });
                    t = t.wrapping_add(1);
                    tokio::time::sleep(Duration::from_millis(33)).await;
                }
            });
            held_sessions.push((conn, established, _pump, _video));
        }
        tokio::time::sleep(Duration::from_secs(15)).await;
        drop(held_sessions);
    });

    let mk_cfg = || ClientConfig {
        native_video: false,
        video_quality: Default::default(),
        host_identity_verified: true,
        pairing_code: None,
        device_name: "QosSwitchClient".into(),
        caps: Caps {
            audio: false,
            ..Caps::all()
        },
        local_clip: None,
    };

    let recovery = Recovery::default();
    assert!(!recovery.prefers_tcp());

    // Phase 1: Healthy network -> connects over QUIC in <350ms and decodes frames.
    let (mut session1, _) = connect_session_dual_path(
        &[proxy_addr],
        PinState::new([host_fp], false),
        &client_id,
        mk_cfg(),
        None,
        None,
        Some(Box::new(|_, tx| {
            let _ = tx.send("qos-hot-switch-pw".into());
        })),
        None,
        true,
        recovery.prefers_tcp(),
    )
    .await
    .expect("initial QUIC connect");
    assert!(!session1.is_tcp(), "healthy network must choose QUIC");
    let token1 = session1
        .current_resume_token()
        .expect("initial resume token");
    let native_resume = NativeResume {
        token: session1.resume_token.clone(),
        negotiated: session1.negotiated.clone(),
        fingerprint: host_fp,
    };

    let first_frame = tokio::time::timeout(Duration::from_secs(3), session1.decoded_bgra_rx.recv())
        .await
        .expect("initial QUIC frame timeout")
        .expect("initial QUIC frame");
    assert_eq!(
        (first_frame.width, first_frame.height),
        (W as u32, H as u32)
    );

    // Phase 2: ISP UDP QoS kicks in -> 60% downstream UDP packet policing!
    udp_drop_pct.store(60, std::sync::atomic::Ordering::Release);

    // Wait for `ClientSession`'s QoS watchdog to detect 4 consecutive degraded 1s windows
    // and close the degraded QUIC transport for TCP hot-failover.
    tokio::time::timeout(Duration::from_secs(9), async {
        while session1.decoded_bgra_rx.recv().await.is_some() {}
    })
    .await
    .expect("degraded QUIC session must self-interrupt for TCP hot-failover");

    assert!(session1.was_interrupted());
    assert!(
        session1.quic_qos_degraded(),
        "QoS detector must flag sustained UDP policing"
    );
    recovery.observe_session_outcome(&session1);
    assert!(
        recovery.prefers_tcp(),
        "Recovery must switch preference to TCP after QUIC QoS degradation"
    );

    // Phase 3: Even if ISP UDP blackholes 100% now, hot-resume switches straight to TCP
    // at 0ms using `resume_token` WITHOUT prompting for the password (`pin_request = None`)!
    udp_drop_pct.store(100, std::sync::atomic::Ordering::Release);
    let switch_started = std::time::Instant::now();
    let mut session2 = native_resume
        .reconnect_addrs_dual_path(
            &[proxy_addr],
            &client_id,
            mk_cfg(),
            None,
            true,
            recovery.prefers_tcp(),
        )
        .await
        .expect("hot-resume over TCP must succeed with resume_token and zero re-auth");

    assert!(
        session2.is_tcp(),
        "resumed session must run over native TLS 1.3 TCP"
    );
    assert!(
        switch_started.elapsed() < Duration::from_millis(320),
        "prefer_tcp hot-switch must dial TCP immediately without 350ms QUIC wait: {:?}",
        switch_started.elapsed()
    );
    let token2 = session2
        .current_resume_token()
        .expect("rotated resume token over TCP");
    assert_ne!(token2, token1, "resume token must rotate on TCP takeover");

    let tcp_frame = tokio::time::timeout(Duration::from_secs(3), session2.decoded_bgra_rx.recv())
        .await
        .expect("resumed TCP video frame timeout")
        .expect("resumed TCP video frame");
    assert_eq!((tcp_frame.width, tcp_frame.height), (W as u32, H as u32));

    session2.close().await.unwrap();
    tcp_proxy_task.abort();
    udp_proxy_task.abort();
    host_task.abort();
}
