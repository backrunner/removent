use super::*;

fn frame(id: u64, shards: usize) -> Vec<Bytes> {
    let mut packets =
        removent_proto::packetize_video_datagrams(id, &vec![7; 1000 * shards], 1020, 5., true)
            .unwrap();
    packets.truncate(shards);
    packets
}

#[test]
fn repair_bounds_and_indices_are_independent_of_wire_order() {
    let mut f = Feedback::default();
    let now = Instant::now();
    let rtt = Duration::from_millis(6);
    let data = frame(1, 64);
    f.cache(now, 1, &data, 64 * 1020);
    for (mask, left) in [(0, 30), (1, 5), (31, 30), (1, 100)] {
        assert!(f.take(now, 1, mask, left, rtt).is_none());
    }
    let sent = f.take(now, 1, (1 << 63) | 2, 30, rtt).unwrap();
    assert_eq!(sent.len(), 2);
    assert_eq!(parse_video_datagram(&sent[0]).unwrap().0.shard_index, 1);
    assert_eq!(parse_video_datagram(&sent[1]).unwrap().0.shard_index, 63);
    assert!(
        f.take(now + Duration::from_millis(12), 1, 2, 30, rtt)
            .is_none()
    );
    let data = frame(2, 4);
    f.cache(now, 2, &data, 4080);
    assert!(f.take(now, 2, 1, 30, rtt).is_none());
    assert!(
        f.take(now + Duration::from_millis(10), 2, 16, 30, rtt)
            .is_none()
    );
    assert!(
        f.take(now + MAX_AGE + Duration::from_millis(1), 2, 1, 30, rtt)
            .is_none()
    );
}

#[test]
fn cache_is_bounded_and_reports_require_fresh_sent_frames() {
    let mut f = Feedback::default();
    let now = Instant::now();
    for i in 1..=12 {
        let data = frame(i, 64);
        f.cache(now, i, &data, 64 * 1020);
    }
    assert!(f.cache.len() <= MAX_FRAMES);
    assert!(f.cache.iter().map(|x| x.bytes).sum::<usize>() <= MAX_BYTES);
    assert!(f.cache.front().unwrap().id > 1);
    let mut d = DeliveryHealth::default();
    d.configure_media(removent_proto::feature_bits::VIDEO_DELIVERY);
    assert!(!d.video_delivery);
    d.configure_media(removent_proto::feature_bits::VIDEO_TRANSPORT);
    let data = frame(1, 8);
    d.remember(1, &data, false);
    let sample = VideoDelivery {
        frame_id: 1,
        bytes_after_first: 7140,
        span_us: 7000,
        complete_frames: 1,
        gaps: 1,
        ..Default::default()
    };
    d.observe_delivery(VideoDelivery {
        bytes_after_first: 123456,
        ..sample
    });
    assert!(!d.window.lock().unwrap().feedback.has_gaps(Instant::now()));
    d.observe_delivery(sample);
    assert!(d.window.lock().unwrap().feedback.has_gaps(Instant::now()));
    d.observe_delivery(sample);
    assert_eq!(d.window.lock().unwrap().link.estimate(Instant::now()), None);
    d.remember(2, &frame(2, 8), false);
    d.observe_delivery(VideoDelivery {
        frame_id: 2,
        ..sample
    });
    assert_eq!(
        d.window.lock().unwrap().link.estimate(Instant::now()),
        Some(8160)
    );
    d.reset_path();
    assert_eq!(d.window.lock().unwrap().link.estimate(Instant::now()), None);
}

#[tokio::test]
async fn legacy_and_tcp_capabilities_do_not_enable_quic_repairs() {
    use removent_proto::feature_bits::*;
    let (stream, _peer) = tokio::io::duplex(128);
    let mux = removent_net::tcp_mux::TcpMuxConnection::new(stream, true, Vec::new());
    let mut d = DeliveryHealth::new(removent_net::RvpConnection::from_tcp(mux));
    d.configure_media(VIDEO_DATAGRAM);
    assert!(d.video_datagram && !d.video_delivery && !d.video_repair);
    d.configure_media(VIDEO_TRANSPORT);
    assert!(d.video_datagram && d.video_delivery && !d.video_repair);
    d.remember(1, &frame(1, 4), false);
    assert!(d.window.lock().unwrap().feedback.cache.is_empty());
}
