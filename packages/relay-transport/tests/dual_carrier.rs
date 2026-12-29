use anyhow::Result;
use futures::{SinkExt, StreamExt};
use removent_core::removent_uri::RelayTransport;
use removent_core::{DataPaths, identity};
use removent_net::{PinState, RvpConnection, make_client_endpoint, make_server_endpoint};
use removent_proto::{Caps, ControlMsg, HandshakeClient, HandshakeServer, Hello};
use removent_relay::{
    client::{self, ClientBridge},
    config::{Room, ServerConfig, TunnelConfig, token_hash},
};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};
use tokio_util::sync::CancellationToken;

struct HostTask(tokio::task::JoinHandle<Result<()>>);
impl Drop for HostTask {
    fn drop(&mut self) {
        self.0.abort();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn dual_carrier_relay_falls_back_from_blocked_quic_to_tls_websocket_and_bridges_cross_carrier_rvp()
 {
    let dir = tempfile::tempdir().unwrap();
    let mk_id = |name: &str| {
        identity::load_or_create(
            &DataPaths {
                root: dir.path().join(name),
            },
            name,
        )
        .unwrap()
    };
    let relay_id = mk_id("dual-relay");
    let host_id = mk_id("dual-host");
    let viewer_id = mk_id("dual-viewer");

    // Start dual-carrier relay (QUIC UDP + TLS 1.3 WebSocket TCP sharing the same room router).
    let ep = removent_relay::server_endpoint("127.0.0.1:0".parse().unwrap(), &relay_id).unwrap();
    let relay_addr = ep.local_addr().unwrap();
    let relay_tcp = tokio::net::TcpListener::bind(relay_addr).await.unwrap();

    let host_token = "11".repeat(32);
    let client_token = "22".repeat(32);
    let server_cfg = ServerConfig {
        updates: Default::default(),
        listen: relay_addr,
        allowed_cidrs: vec![],
        identity_dir: dir.path().join("dual-relay"),
        max_connections: 64,
        max_clients_per_room: 4,
        max_bytes_per_second: 1_000_000_000,
        rooms: vec![Room {
            name: "office".into(),
            host_token_sha256: hex::encode(token_hash(&host_token).unwrap()),
            client_token_sha256: hex::encode(token_hash(&client_token).unwrap()),
            host_public_keys: vec![],
            client_public_keys: vec![],
        }],
    };
    let stop = CancellationToken::new();
    let relay_server = tokio::spawn(removent_relay::server::serve_dual(
        ep,
        relay_tcp,
        relay_id.clone(),
        server_cfg,
        stop.clone(),
    ));

    // Host connects to the relay over native QUIC (healthy host->relay UDP link).
    let host_cfg = TunnelConfig {
        server: format!("removent://{relay_addr}"),
        transport: RelayTransport::Quic,
        insecure_loopback: false,
        server_name: String::new(),
        accept_invalid_certificate: false,
        server_fingerprint: relay_id.fingerprint_hex(),
        host_fingerprint: host_id.fingerprint_hex(),
        room: "office".into(),
        token: host_token,
    };
    let (host_rvp_ep, _) = make_server_endpoint(
        "127.0.0.1:0".parse().unwrap(),
        &host_id,
        PinState::new([viewer_id.fingerprint], false),
    )
    .unwrap();
    let host_tunnel = client::connect_host(&host_cfg, &host_id).await.unwrap();
    assert!(
        !host_tunnel.is_websocket(),
        "host on healthy UDP must connect via QUIC"
    );
    let _host_runner = HostTask(tokio::spawn(
        host_tunnel.run(host_rvp_ep.local_addr().unwrap()),
    ));

    // Simulate an ISP blocking 100% of UDP on the viewer's path while allowing TCP:
    // bind a silent UDP blackhole socket + a TCP forwarder on `viewer_entry_addr`.
    let blackhole_udp = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    let viewer_entry_addr = blackhole_udp.local_addr().unwrap();
    let viewer_tcp_entry = tokio::net::TcpListener::bind(viewer_entry_addr)
        .await
        .unwrap();
    let tcp_forwarder = tokio::spawn(async move {
        while let Ok((mut inbound, _)) = viewer_tcp_entry.accept().await {
            tokio::spawn(async move {
                if let Ok(mut outbound) = tokio::net::TcpStream::connect(relay_addr).await {
                    let _ = inbound.set_nodelay(true);
                    let _ = outbound.set_nodelay(true);
                    let _ = tokio::io::copy_bidirectional(&mut inbound, &mut outbound).await;
                }
            });
        }
    });

    // Viewer profile still specifies `RelayTransport::Quic` + `relay_id.fingerprint_hex()`.
    let viewer_cfg = TunnelConfig {
        server: format!("removent://{viewer_entry_addr}"),
        transport: RelayTransport::Quic,
        insecure_loopback: false,
        server_name: String::new(),
        accept_invalid_certificate: false,
        server_fingerprint: relay_id.fingerprint_hex(),
        host_fingerprint: host_id.fingerprint_hex(),
        room: "office".into(),
        token: client_token,
    };

    let started = Instant::now();
    let bridge = ClientBridge::start(&viewer_cfg, &viewer_id)
        .await
        .expect("viewer must fall back from blackholed QUIC to TLS 1.3 WebSocket");
    assert!(
        bridge.used_websocket,
        "ClientBridge must automatically fall back to TLS 1.3 WebSocket when UDP is blocked"
    );
    assert_eq!(bridge.relay_fingerprint, Some(relay_id.fingerprint));
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "400ms staggered relay fallback took too long: {:?}",
        started.elapsed()
    );

    // Verify end-to-end RVP mutual TLS, control stream, and fragmented media stream
    // across the cross-carrier bridge (TLS-WebSocket Viewer <-> Relay <-> QUIC Host)!
    let (viewer_rvp_ep, _) = make_client_endpoint(
        "127.0.0.1:0".parse().unwrap(),
        &viewer_id,
        PinState::new([host_id.fingerprint], false),
    )
    .unwrap();
    let (viewer_q, host_q) = tokio::time::timeout(Duration::from_secs(8), async {
        tokio::join!(
            async {
                viewer_rvp_ep
                    .connect(bridge.address, "removent")
                    .unwrap()
                    .await
                    .unwrap()
            },
            async { host_rvp_ep.accept().await.unwrap().await.unwrap() }
        )
    })
    .await
    .expect("end-to-end RVP over cross-carrier relay timed out");

    let viewer_rvp = RvpConnection::new(viewer_q);
    let host_rvp = RvpConnection::new(host_q);
    assert_eq!(viewer_rvp.peer_fingerprint(), Some(host_id.fingerprint));
    assert_eq!(host_rvp.peer_fingerprint(), Some(viewer_id.fingerprint));

    let (c_hs, s_hs) = tokio::join!(
        viewer_rvp.connect_handshake(HandshakeClient {
            magic: removent_proto::MAGIC,
            proto_version: removent_proto::PROTO_VERSION,
            feature_bits: 0,
            hello: Hello {
                app_version: "test".into(),
                device_name: "viewer".into(),
                os_version: "test".into(),
                caps: Caps::all(),
                resume_token: None,
            },
        }),
        host_rvp.accept_handshake(|_| HandshakeServer {
            proto_version: removent_proto::PROTO_VERSION,
            feature_bits: 0,
            device_name: "host".into(),
            resume_accepted: None,
            peer_known: true,
        })
    );
    let (_, mut tx, _) = c_hs.unwrap();
    let (_, _, mut rx) = s_hs.unwrap();
    tx.send(ControlMsg::Ping { ts_us: 2026 }).await.unwrap();
    assert!(matches!(
        rx.next().await.unwrap().unwrap(),
        removent_net::ControlItem::Msg(msg) if *msg == ControlMsg::Ping { ts_us: 2026 }
    ));

    let payload = Arc::new((0..524_288).map(|i| (i % 251) as u8).collect::<Vec<_>>());
    let expected = payload.clone();
    let ((), actual) = tokio::time::timeout(Duration::from_secs(10), async {
        tokio::join!(
            async {
                let mut stream = host_rvp.open_media_stream().await.unwrap();
                stream.write_all(&payload).await.unwrap();
                stream.finish().unwrap();
                let _ = stream.stopped().await;
            },
            async {
                viewer_rvp
                    .accept_media_stream()
                    .await
                    .unwrap()
                    .read_to_end(1_000_000)
                    .await
                    .unwrap()
            }
        )
    })
    .await
    .expect("512 KiB cross-carrier media transfer timed out");
    assert_eq!(actual, *expected);

    drop(bridge);
    drop(blackhole_udp);
    tcp_forwarder.abort();
    stop.cancel();
    let _ = relay_server.await;
}
