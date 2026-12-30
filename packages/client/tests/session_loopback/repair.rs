use super::*;
use futures::SinkExt;
use removent_host::delivery::{DeliveryHealth, DeltaDisposition, VideoPacer};
use removent_proto::{
    ControlMsg, HandshakeClient, HandshakeServer, Hello, VideoDatagramAssembler, feature_bits,
    parse_video_datagram,
};

/// Deliberately discard exactly one data shard after authenticated decryption.
/// This tests a reproducible loss without counting QUIC ACK/control packets.
#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn quic_selective_repair_reuses_one_original_shard_once() {
    let (client_id, _cd) = identity_for("RepairViewer");
    let (host_id, _hd) = identity_for("RepairHost");
    let (server, _) = make_server_endpoint(
        "127.0.0.1:0".parse().unwrap(),
        &host_id,
        PinState::new([client_id.fingerprint], false),
    )
    .unwrap();
    let (client, _) = make_client_endpoint(
        "127.0.0.1:0".parse().unwrap(),
        &client_id,
        PinState::new([host_id.fingerprint], false),
    )
    .unwrap();
    let connecting = client
        .connect(server.local_addr().unwrap(), "removent")
        .unwrap();
    let (viewer, host) = tokio::join!(connecting, async { server.accept().await.unwrap().await });
    let viewer = RvpConnection::new(viewer.unwrap());
    let host = RvpConnection::new(host.unwrap());
    let (handshake, accepted) = tokio::join!(
        viewer.connect_handshake(HandshakeClient {
            magic: removent_proto::MAGIC,
            proto_version: 1,
            feature_bits: feature_bits::VIDEO_TRANSPORT,
            hello: Hello {
                app_version: "test".into(),
                device_name: "viewer".into(),
                os_version: "test".into(),
                caps: Caps::all(),
                resume_token: None
            }
        }),
        host.accept_handshake(|_| HandshakeServer {
            proto_version: 1,
            feature_bits: feature_bits::VIDEO_TRANSPORT,
            device_name: "host".into(),
            resume_accepted: None,
            peer_known: true
        })
    );
    let (ack, mut tx, _rx) = handshake.unwrap();
    let (hello, sink, source) = accepted.unwrap();
    let mut health = DeliveryHealth::new(host.clone());
    health.configure_media(hello.feature_bits & ack.feature_bits);
    let health = Arc::new(health);
    let (_commands, commands) = mpsc::channel(4);
    let cancel = tokio_util::sync::CancellationToken::new();
    let pump = removent_host::spawn_control_pump(
        source,
        sink,
        removent_host::ControlPumpDeps {
            automation: None,
            conn: host.clone(),
            kf_tx: None,
            controller: None,
            window_ms: 250,
            input: None,
            local_clip: None,
            quality_tx: None,
            caps: Caps::all(),
            clip_state: None,
            cancel: cancel.clone(),
            peer_fp: None,
            delivery: Some(health.clone()),
        },
        commands,
    );
    tokio::time::timeout(Duration::from_secs(2), async {
        let wire = vec![37; 7000];
        let mut pacer = VideoPacer::default();
        assert_eq!(
            pacer.send_delta(&health, 2, &wire).await,
            DeltaDisposition::Sent
        );
        let mut asm = VideoDatagramAssembler::new();
        let mut lost = None;
        let mut received = 0;
        loop {
            let packet = viewer.inner().read_datagram().await.unwrap();
            let h = parse_video_datagram(&packet).unwrap().0;
            assert!(!h.is_parity());
            if h.shard_index == 2 {
                lost = Some(packet);
            } else {
                assert!(asm.receive(&packet).is_none());
            }
            received += 1;
            if received == h.data_shards {
                break;
            }
        }
        let missing = asm.missing_data_mask(2).unwrap();
        assert_eq!(missing, 4);
        let msg = ControlMsg::VideoRepair {
            frame_id: 2,
            missing,
            remaining_ms: 45,
        };
        tx.send(msg.clone()).await.unwrap();
        let packet = viewer.inner().read_datagram().await.unwrap();
        assert_eq!(packet, lost.unwrap());
        assert_eq!(asm.receive(&packet), Some((2, wire)));
        tokio::time::sleep(Duration::from_millis(10)).await;
        tx.send(msg).await.unwrap();
        assert!(
            tokio::time::timeout(Duration::from_millis(25), viewer.inner().read_datagram())
                .await
                .is_err()
        );
    })
    .await
    .unwrap();
    cancel.cancel();
    pump.await.unwrap();
}
