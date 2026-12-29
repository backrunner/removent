use super::*;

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
        let (probe_tcp, _) = tcp_listener.accept().await.unwrap();
        let probe_conn = accept_tcp_connection(probe_tcp, &tcp_acceptor)
            .await
            .expect("accept TCP probe");
        let _ = tokio::time::timeout(Duration::from_secs(3), probe_conn.inner().closed()).await;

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
/// packet policing (60% downstream UDP drop overwhelming XOR FEC while TCP on the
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

    udp_drop_pct.store(60, std::sync::atomic::Ordering::Release);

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
