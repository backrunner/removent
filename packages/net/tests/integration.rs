//! Loopback integration tests: QUIC mutual-TLS connection → RVP handshake → control stream → pairing stream → media stream.

use futures::{SinkExt, StreamExt};
use removent_core::{DataPaths, DeviceIdentity, identity};
use removent_net::{
    ControlItem, PairingMsg, PinState, RvpConnection, client_begin, client_confirm_check,
    client_verify, host_on_begin, host_verify, make_client_endpoint, make_server_endpoint,
};
use removent_proto::{
    Caps, CodecId, ControlMsg, HandshakeClient, HandshakeServer, Hello, MAGIC, PROTO_VERSION,
    VideoFrameHeader, build_video_frame, parse_video_header, video_flags,
};
use std::time::Duration;
use tokio::time::timeout;

fn identity_for(name: &str) -> (DeviceIdentity, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let p = DataPaths {
        root: dir.path().to_path_buf(),
    };
    (identity::load_or_create(&p, name).unwrap(), dir)
}

/// Establish a mutual-TLS QUIC connection pair (both sides allow_unknown, simulating a first connection).
type Endpoints = (quinn::Endpoint, quinn::Endpoint);

async fn setup_pair() -> (
    RvpConnection,
    RvpConnection,
    DeviceIdentity,
    DeviceIdentity,
    Endpoints,
    tempfile::TempDir,
    tempfile::TempDir,
) {
    let (client_id, cd) = identity_for("ClientLoop");
    let (host_id, hd) = identity_for("HostLoop");

    let (ep_server, _server_pin) = make_server_endpoint(
        "127.0.0.1:0".parse().unwrap(),
        &host_id,
        PinState::new([], true),
    )
    .unwrap();
    let _unused = &_server_pin;
    let server_addr = ep_server.local_addr().unwrap();

    // Critical: accept must be driven concurrently with connect, otherwise the QUIC handshake cannot complete.
    let ep_server_for_accept = ep_server.clone();
    let acceptor = tokio::spawn(async move {
        let inc = timeout(Duration::from_secs(5), ep_server_for_accept.accept())
            .await
            .expect("accept timeout")
            .expect("no incoming");
        timeout(Duration::from_secs(5), inc)
            .await
            .expect("incoming handshake timeout")
            .expect("incoming handshake")
    });

    let (ep_client, _client_pin) = make_client_endpoint(
        "127.0.0.1:0".parse().unwrap(),
        &client_id,
        PinState::new([], true),
    )
    .unwrap();

    let conn_c = timeout(
        Duration::from_secs(5),
        ep_client.connect(server_addr, "removent").unwrap(),
    )
    .await
    .expect("connect timeout")
    .expect("quinn connect");

    let conn_h = acceptor.await.expect("acceptor task panicked");

    (
        RvpConnection::new(conn_c),
        RvpConnection::new(conn_h),
        client_id,
        host_id,
        (ep_client, ep_server),
        cd,
        hd,
    )
}

fn sample_hello(device_name: &str) -> HandshakeClient {
    HandshakeClient {
        magic: MAGIC,
        proto_version: PROTO_VERSION,
        feature_bits: 0b11,
        hello: Hello {
            app_version: "0.1.0".into(),
            device_name: device_name.to_string(),
            os_version: "macOS".into(),
            caps: Caps::all(),
            resume_token: None,
        },
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn control_writer_resumes_partial_frames_after_select_cancellation() {
    use removent_net::{ControlCodec, control_writer::ControlWriter};
    use tokio_util::codec::Framed;
    let (client, host, _, _, _eps, _cd, _hd) = setup_pair().await;
    client.inner().set_send_window(4096);
    let (send, _recv) = client.inner().open_bi().await.unwrap();
    let mut writer = ControlWriter::new(Framed::new(send, ControlCodec));
    let payload = vec![0x5a; 2 * 1024 * 1024];
    writer
        .enqueue(ControlMsg::ClipboardSync {
            seq: 123,
            format: removent_proto::ClipFormat::TextUtf8,
            data: payload.clone(),
        })
        .unwrap();
    writer.enqueue(ControlMsg::Ping { ts_us: 987 }).unwrap();
    // No receiver is consuming. This send must be partial and repeatedly
    // cancelled, just as inbound work cancels a select! progress branch.
    for _ in 0..4 {
        assert!(
            timeout(Duration::from_millis(20), writer.progress())
                .await
                .is_err()
        );
    }
    client.inner().set_send_window(64 * 1024);
    let (_send, recv) = host.inner().accept_bi().await.unwrap();
    let reader = tokio::spawn(async move {
        let mut source = Framed::new(recv, ControlCodec);
        assert_eq!(
            source.next().await.unwrap().unwrap(),
            ControlItem::Msg(Box::new(ControlMsg::ClipboardSync {
                seq: 123,
                format: removent_proto::ClipFormat::TextUtf8,
                data: payload,
            }))
        );
        assert_eq!(
            source.next().await.unwrap().unwrap(),
            ControlItem::Msg(Box::new(ControlMsg::Ping { ts_us: 987 }))
        );
    });
    timeout(Duration::from_secs(8), async {
        while writer.has_pending() {
            if let Ok(result) = timeout(Duration::from_millis(1), writer.progress()).await {
                assert!(!result.unwrap());
            }
        }
        reader.await.unwrap();
    })
    .await
    .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn minimal_stream_echo() {
    let (client, host, _cid, _hid, _eps, _cd, _hd) = setup_pair().await;
    let s = client.inner().clone();
    let h = host.inner().clone();

    let server = tokio::spawn(async move {
        let (mut send, mut recv) = h.accept_bi().await.unwrap();
        let mut buf = vec![0u8; 5];
        recv.read_exact(&mut buf).await.unwrap();
        send.write_all(b"WORLD").await.unwrap();
    });

    let (mut c_send, mut c_recv) = s.open_bi().await.unwrap();
    c_send.write_all(b"HELLO").await.unwrap();
    let mut buf = vec![0u8; 5];
    match tokio::time::timeout(Duration::from_secs(3), c_recv.read_exact(&mut buf)).await {
        Ok(Ok(())) => eprintln!("[m-c] got {buf:?}"),
        other => panic!("[m-c] recv failed: {other:?}"),
    }
    server.await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stalled_clipboard_does_not_hold_key_release_on_control_stream() {
    use removent_net::{
        ControlCodec, ControlSource, clipboard::ClipboardReader, control_writer::ControlWriter,
    };
    use tokio_util::codec::Framed;
    let (client, host, _, _, _eps, _cd, _hd) = setup_pair().await;
    let (mut send, _recv) = client.inner().open_bi().await.unwrap();
    send.write_all(&removent_proto::encode_control(&ControlMsg::Ping { ts_us: 1 }).unwrap())
        .await
        .unwrap();
    let (_send, recv) = host.inner().accept_bi().await.unwrap();
    let mut source = ControlSource::new(recv, ControlCodec);
    source.next().await.unwrap().unwrap();
    let (_client_clipboard, clipboard_tx) = ClipboardReader::new(client.clone());
    let mut writer = ControlWriter::with_clipboard(Framed::new(send, ControlCodec), clipboard_tx);
    let data = vec![b'a'; removent_core::clip::MAX_CLIPBOARD_BYTES];
    writer
        .enqueue(ControlMsg::ClipboardSync {
            seq: 42,
            format: removent_proto::ClipFormat::TextUtf8,
            data: data.clone(),
        })
        .unwrap();
    // No host task accepts the clipboard stream; its receive credit runs out.
    tokio::time::sleep(Duration::from_millis(100)).await;
    let release = ControlMsg::KeyEvent {
        vk_code: 7,
        modifiers: removent_proto::KeyModifiers::empty(),
        kind: removent_proto::KeyKind::Up,
        unicode: None,
    };
    writer.enqueue(release.clone()).unwrap();
    timeout(Duration::from_millis(500), async {
        writer.progress().await.unwrap();
        assert_eq!(
            source.next().await.unwrap().unwrap(),
            ControlItem::Msg(Box::new(release))
        );
    })
    .await
    .unwrap();
    // The independent snapshot is still intact and can finish after input.
    let (mut host_clipboard, _clipboard_tx) = ClipboardReader::new(host);
    let item = timeout(Duration::from_secs(5), host_clipboard.next(&mut source))
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(
        item,
        ControlItem::Msg(Box::new(ControlMsg::ClipboardSync {
            seq: 42,
            format: removent_proto::ClipFormat::TextUtf8,
            data
        }))
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn bare_connect_succeeds() {
    let (client_id, _cd) = identity_for("BareClient");
    let (host_id, _hd) = identity_for("BareHost");
    let (ep_server, _server_pin) = make_server_endpoint(
        "127.0.0.1:0".parse().unwrap(),
        &host_id,
        PinState::new([], true),
    )
    .unwrap();
    let _unused = &_server_pin;
    let addr = ep_server.local_addr().unwrap();
    eprintln!("server at {addr}");

    let acceptor = tokio::spawn(async move {
        match ep_server.accept().await {
            Some(inc) => match inc.await {
                Ok(_) => eprintln!("SERVER CONNECTED"),
                Err(e) => eprintln!("SERVER HANDSHAKE FAIL: {e}"),
            },
            None => eprintln!("SERVER CLOSED"),
        }
    });

    let (ep_client, _client_pin) = make_client_endpoint(
        "127.0.0.1:0".parse().unwrap(),
        &client_id,
        PinState::new([], true),
    )
    .unwrap();
    match ep_client.connect(addr, "removent").unwrap().await {
        Ok(_) => eprintln!("CLIENT CONNECTED"),
        Err(e) => panic!("CLIENT FAIL: {e}"),
    }
    acceptor.await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn handshake_control_and_media_roundtrip() {
    let (client, host, _cid, _hid, _eps, _cd, _hd) = setup_pair().await;

    let _host_alive = host.clone();
    let host_task = tokio::spawn(async move {
        let ack = HandshakeServer {
            proto_version: PROTO_VERSION,
            feature_bits: 0b11,
            device_name: "HostLoop".into(),
            resume_accepted: None,
            peer_known: false,
        };
        let (hello, mut sink, mut source) =
            timeout(Duration::from_secs(5), host.accept_handshake(|_| ack))
                .await
                .expect("[H] accept_handshake timeout")
                .unwrap();
        // Keep consuming client control messages (this is the control loop in the real engine).
        tokio::spawn(async move { while let Some(Ok(_)) = source.next().await {} });
        assert_eq!(hello.hello.device_name, "ClientMac");

        sink.send(ControlMsg::Pong { ts_us: 12345 }).await.unwrap();
        let _ = sink.get_mut().finish();

        let mut ms = host.open_media_stream().await.unwrap();
        let hdr = VideoFrameHeader {
            frame_id: 7,
            pts_us: 42_000,
            flags: video_flags::KEYFRAME | video_flags::CONFIG_CHANGED,
            codec: CodecId::Hevc,
            width: 1920,
            height: 1080,
            payload_len: 8,
        };
        ms.write_all(&build_video_frame(&hdr, b"NALUDATA"))
            .await
            .unwrap();
        let _ = ms.finish();
    });

    // ---- Client: handshake → Ping → receive video frame ----
    let handshake_fut = client.connect_handshake(sample_hello("ClientMac"));
    let (ack, mut sink, mut source) = timeout(Duration::from_secs(5), handshake_fut)
        .await
        .expect("[C] handshake timeout")
        .unwrap();
    assert_eq!(ack.proto_version, PROTO_VERSION);
    assert_eq!(ack.device_name, "HostLoop");
    assert!(ack.resume_accepted.is_none());

    sink.send(ControlMsg::Ping { ts_us: 12345 }).await.unwrap();
    let item = timeout(Duration::from_secs(3), source.next())
        .await
        .expect("pong timeout")
        .expect("stream ok")
        .expect("decode ok");
    match item {
        ControlItem::Msg(m) if matches!(*m, ControlMsg::Pong { ts_us: 12345 }) => {}
        other => panic!("expected Pong(12345), got {other:?}"),
    }

    let mut media = client.accept_media_stream().await.unwrap();
    let mut head_buf = vec![0u8; 27];
    timeout(Duration::from_secs(3), media.read_exact(&mut head_buf))
        .await
        .expect("video header timeout")
        .expect("read header");
    let (hdr, consumed) = parse_video_header(&head_buf).unwrap();
    assert_eq!(consumed, 27);
    assert_eq!(hdr.frame_id, 7);
    assert!(hdr.is_keyframe() && hdr.config_changed());
    assert_eq!(hdr.width, 1920);

    let mut payload = vec![0u8; hdr.payload_len as usize];
    timeout(Duration::from_secs(3), media.read_exact(&mut payload))
        .await
        .expect("payload timeout")
        .expect("read payload");
    assert_eq!(&payload, b"NALUDATA");

    host_task.await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn connect_handshake_times_out_when_host_never_replies() {
    let (client, host, _cid, _hid, _eps, _cd, _hd) = setup_pair().await;
    // A busy host never accepts the control stream, so no HandshakeServer reply ever
    // arrives; the client must fail with a timeout instead of hanging forever.
    let _host_alive = host;
    let started = std::time::Instant::now();
    let err = client
        .connect_handshake(sample_hello("BusyClient"))
        .await
        .expect_err("handshake must fail when the host never replies");
    assert!(
        matches!(err, removent_net::NetError::Timeout),
        "expected NetError::Timeout, got {err:?}"
    );
    assert!(
        started.elapsed() >= Duration::from_secs(12),
        "timed out too early: {:?}",
        started.elapsed()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn pairing_over_quinn_stream_succeeds_with_real_pin() {
    let (client, host, _cid, _hid, _eps, _cd, _hd) = setup_pair().await;
    let (client_id, _c2) = identity_for("PairClient");
    let (host_id, _h2) = identity_for("PairHost");
    let fp_c = client_id.fingerprint_hex();
    let fp_h = host_id.fingerprint_hex();

    // The PIN is passed from the server task to the client via a oneshot channel (in the real scenario the user copies it by eye).
    let (pin_tx, pin_rx) = tokio::sync::oneshot::channel::<String>();

    let _host_alive = host.clone();
    let host_host_id = host_id.clone();
    let host_fp_c = fp_c.clone();

    let host_task = tokio::spawn(async move {
        let (mut sink, mut source) = host.accept_pairing().await.unwrap();
        let begin = source.next().await.unwrap().unwrap();
        let hs = host_on_begin(&begin).unwrap();
        pin_tx.send(hs.pin.clone()).unwrap();
        sink.send(hs.reply.clone()).await.unwrap();

        let verify = source.next().await.unwrap().unwrap();
        let (confirm, shared) = host_verify(hs, &verify, &host_host_id, &host_fp_c).unwrap();
        assert!(
            shared.is_some(),
            "host pairing must succeed with matching pin"
        );
        sink.send(confirm).await.unwrap();
        let _ = sink.get_mut().finish();
    });

    let (mut psink, mut psource) = client.open_pairing().await.unwrap();
    let (begin, nonce_c) = client_begin(&fp_c);
    psink.send(begin).await.unwrap();

    let challenge = timeout(Duration::from_secs(3), psource.next())
        .await
        .expect("challenge timeout")
        .expect("stream ok")
        .expect("decode ok");
    let PairingMsg::Challenge { nonce_h, .. } = &challenge else {
        panic!("expected Challenge")
    };
    let nonce_h = *nonce_h;

    let pin = timeout(Duration::from_secs(3), pin_rx)
        .await
        .unwrap()
        .unwrap();
    let (verify, shared_c) =
        client_verify(&nonce_c, &challenge, &fp_c, &fp_h, &pin, &client_id).unwrap();
    psink.send(verify).await.unwrap();

    let confirm = timeout(Duration::from_secs(3), psource.next())
        .await
        .expect("confirm timeout")
        .expect("stream ok")
        .expect("decode ok");
    client_confirm_check(
        &shared_c,
        &nonce_c,
        &nonce_h,
        &fp_c,
        &fp_h,
        &confirm,
        &host_id.verifying_key(),
    )
    .expect("pairing confirm should succeed");

    timeout(Duration::from_secs(5), host_task)
        .await
        .unwrap()
        .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn tcp_mux_handshake_control_media_reset_datagram_and_priority_preemption() {
    use removent_net::{
        TransportKind, accept_tcp_connection, connect_tcp_rvp, make_tcp_server_listener,
    };

    let (client_id, _cd) = identity_for("TcpClientLoop");
    let (host_id, _hd) = identity_for("TcpHostLoop");

    let (listener, acceptor, _pin) = make_tcp_server_listener(
        "127.0.0.1:0".parse().unwrap(),
        &host_id,
        PinState::new([], true),
    )
    .await
    .unwrap();
    let addr = listener.local_addr().unwrap();

    let server_accept = tokio::spawn(async move {
        let (tcp, _) = listener.accept().await.unwrap();
        accept_tcp_connection(tcp, &acceptor).await.unwrap()
    });

    let (client, chosen) = connect_tcp_rvp(
        &[addr],
        "removent",
        &client_id,
        PinState::new([], true),
        Duration::from_secs(5),
    )
    .await
    .unwrap();
    assert_eq!(chosen, addr);
    let host = server_accept.await.unwrap();

    assert!(client.is_tcp() && host.is_tcp());
    assert_eq!(client.transport_kind(), TransportKind::Tcp);
    assert_eq!(
        client.peer_fingerprint().map(hex::encode),
        Some(host_id.fingerprint_hex())
    );
    assert_eq!(
        host.peer_fingerprint().map(hex::encode),
        Some(client_id.fingerprint_hex())
    );

    let host_for_task = host.clone();
    let host_task = tokio::spawn(async move {
        let ack = HandshakeServer {
            proto_version: PROTO_VERSION,
            feature_bits: 0b11,
            device_name: "TcpHost".into(),
            resume_accepted: None,
            peer_known: true,
        };
        let (hello, mut sink, mut source) = host_for_task.accept_handshake(|_| ack).await.unwrap();
        assert_eq!(hello.hello.device_name, "TcpClient");

        // Constrain media send window to exercise priority preemption while a large media stream is queued.
        host_for_task.inner().set_send_window(32 * 1024);
        let mut media = host_for_task.open_media_stream().await.unwrap();
        let hdr = VideoFrameHeader {
            frame_id: 99,
            pts_us: 100_000,
            flags: video_flags::KEYFRAME,
            codec: CodecId::H264,
            width: 1920,
            height: 1080,
            payload_len: 48 * 1024,
        };
        let big_frame = build_video_frame(&hdr, &vec![0xAB; 48 * 1024]);
        let media_writer = tokio::spawn(async move {
            media.write_all(&big_frame).await.unwrap();
            let _ = media.finish();
        });

        // Control Pong must still preempt and deliver immediately even before the client drains the 48 KiB media frame!
        if let Some(Ok(ControlItem::Msg(m))) = source.next().await
            && let ControlMsg::Ping { ts_us } = *m
        {
            sink.send(ControlMsg::Pong { ts_us }).await.unwrap();
        }

        host_for_task.inner().set_send_window(256 * 1024);
        media_writer.await.unwrap();

        // Test GOP stream reset propagation.
        let mut reset_stream = host_for_task.open_media_stream().await.unwrap();
        reset_stream.write_all(b"PARTIAL").await.unwrap();
        reset_stream
            .reset(quinn::VarInt::from_u32(
                removent_proto::VIDEO_STREAM_GOP_RESET,
            ))
            .unwrap();

        // Test datagram transport over TCP mux.
        host_for_task
            .inner()
            .send_datagram(bytes::Bytes::from_static(b"DGRM_FRAME"))
            .unwrap();
    });

    let (ack, mut sink, mut source) = client
        .connect_handshake(sample_hello("TcpClient"))
        .await
        .unwrap();
    assert_eq!(ack.device_name, "TcpHost");
    assert!(ack.peer_known);

    // Send Ping and read Pong BEFORE consuming the large media stream — verifying control preemption!
    sink.send(ControlMsg::Ping { ts_us: 777 }).await.unwrap();
    let pong = timeout(Duration::from_secs(2), source.next())
        .await
        .expect("control Pong blocked behind media backpressure")
        .unwrap()
        .unwrap();
    assert_eq!(
        pong,
        ControlItem::Msg(Box::new(ControlMsg::Pong { ts_us: 777 }))
    );

    // Now accept and verify the full 48 KiB media stream.
    let mut media_rx = timeout(Duration::from_secs(3), client.accept_media_stream())
        .await
        .unwrap()
        .unwrap();
    let full = media_rx.read_to_end(128 * 1024).await.unwrap();
    let (hdr, consumed) = parse_video_header(&full).unwrap();
    assert_eq!(hdr.frame_id, 99);
    assert_eq!(&full[consumed..], &vec![0xAB; 48 * 1024][..]);

    // Verify reset stream surfaces ReadError::Reset(VIDEO_STREAM_GOP_RESET).
    let mut reset_rx = timeout(Duration::from_secs(3), client.accept_media_stream())
        .await
        .unwrap()
        .unwrap();
    let reset_res = reset_rx.read_to_end(64 * 1024).await;
    match reset_res {
        Err(quinn::ReadToEndError::Read(quinn::ReadError::Reset(code))) => {
            assert_eq!(
                u64::from(code) as u32,
                removent_proto::VIDEO_STREAM_GOP_RESET
            );
        }
        other => panic!("expected ReadError::Reset(VIDEO_STREAM_GOP_RESET), got {other:?}"),
    }

    // Verify datagram delivery.
    let dg = timeout(Duration::from_secs(3), client.inner().read_datagram())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(&dg[..], b"DGRM_FRAME");

    host_task.await.unwrap();

    // Verify dropping all client handles (`client`, `sink`, `source`) without an
    // explicit `.close()` call tears down the underlying TCP connection immediately
    // (no Arc cycle or keepalive leak), even if an unaccepted peer stream was queued.
    let _unaccepted = host.open_media_stream().await.unwrap();
    tokio::time::sleep(Duration::from_millis(20)).await;
    drop((client, sink, source, media_rx, reset_rx));
    timeout(Duration::from_millis(600), host.inner().closed())
        .await
        .expect("dropping TcpMuxConnection handles must close peer promptly without leaking");
}

#[tokio::test]
async fn input_copy_can_arrive_before_the_control_stream_without_double_delivery() {
    use removent_proto::{KeyKind, KeyModifiers, feature_bits::INPUT_COPY, input_copy};
    let (client, host, _, _, _eps, _cd, _hd) = setup_pair().await;
    let mut hello = sample_hello("ClientMac");
    hello.feature_bits |= INPUT_COPY;
    let (c, h) = tokio::join!(
        client.connect_handshake(hello),
        host.accept_handshake(|_| HandshakeServer {
            proto_version: PROTO_VERSION,
            feature_bits: INPUT_COPY,
            device_name: "HostLoop".into(),
            resume_accepted: None,
            peer_known: false,
        })
    );
    let (_, mut tx, _client_rx) = c.unwrap();
    let (_, _host_tx, mut rx) = h.unwrap();
    let (mut reader, _clipboard) = removent_net::clipboard::ClipboardReader::new(host.clone());
    reader.enable_input_copies(host);
    let pair = [KeyKind::Down, KeyKind::Up].map(|kind| ControlMsg::KeyEvent {
        vk_code: 9,
        modifiers: KeyModifiers::SHIFT,
        kind,
        unicode: None,
    });
    let wire = input_copy::encode(1, &pair).unwrap();
    client.inner().send_datagram(wire.clone().into()).unwrap();
    for msg in &pair {
        assert_eq!(
            timeout(Duration::from_secs(2), reader.next(&mut rx))
                .await
                .unwrap()
                .unwrap()
                .unwrap(),
            ControlItem::Msg(Box::new(msg.clone()))
        );
    }
    client.inner().send_datagram(wire.into()).unwrap();
    for msg in pair {
        tx.send(msg).await.unwrap();
    }
    let ping = ControlMsg::Ping { ts_us: 77 };
    tx.send(ping.clone()).await.unwrap();
    assert_eq!(
        timeout(Duration::from_secs(2), reader.next(&mut rx))
            .await
            .unwrap()
            .unwrap()
            .unwrap(),
        ControlItem::Msg(Box::new(ping))
    );
}
