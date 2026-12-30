use super::*;
use crate::{CodecId, VideoFrameHeader, build_video_frame};

fn sample_wire_frame(frame_id: u64, payload_len: usize) -> Vec<u8> {
    let payload: Vec<u8> = (0..payload_len)
        .map(|i| ((i * 37 + frame_id as usize * 13) % 251) as u8)
        .collect();
    let hdr = VideoFrameHeader {
        frame_id,
        pts_us: frame_id as i64 * 16_667,
        flags: 0,
        codec: CodecId::Hevc,
        width: 1920,
        height: 1080,
        payload_len: payload.len() as u32,
    };
    build_video_frame(&hdr, &payload)
}

#[test]
fn clean_lan_packetizes_with_zero_fec_overhead_and_reassembles_out_of_order() {
    let wire = sample_wire_frame(7, 4500);
    let pkts = packetize_video_datagrams(7, &wire, 1200, 0.0, false).unwrap();
    // stride = 1180 -> ceil(4527 / 1180) = 4 data shards, 0 parity shards.
    assert_eq!(pkts.len(), 4);
    let mut asm = VideoDatagramAssembler::new();
    for i in [3, 1, 2] {
        assert!(asm.receive(&pkts[i]).is_none());
    }
    let (id, out) = asm.receive(&pkts[0]).expect("complete frame");
    assert_eq!(id, 7);
    assert_eq!(out, wire);
    assert_eq!(asm.fec_recovered_frames, 0);
}

#[test]
fn fec_recovers_any_single_lost_shard_per_group_including_short_tail_shard() {
    let wire = sample_wire_frame(12, 5123);
    // loss_pct = 2.5% -> G = 4 (25% parity). stride = 1000 -> ceil(5150 / 1000) = 6 data + 2 parity = 8 packets.
    let pkts = packetize_video_datagrams(12, &wire, 1020, 2.5, true).unwrap();
    assert_eq!(pkts.len(), 8);

    // Drop EVERY data shard one at a time (including the short tail shard #5),
    // and also drop both shard #1 (group 0) AND shard #5 (group 1) simultaneously!
    for dropped in 0..6 {
        let mut asm = VideoDatagramAssembler::new();
        let mut recovered = None;
        for (i, pkt) in pkts.iter().enumerate() {
            if i == dropped {
                continue;
            }
            if let Some(done) = asm.receive(pkt) {
                recovered = Some(done);
                break;
            }
        }
        let (id, out) =
            recovered.unwrap_or_else(|| panic!("failed to recover dropped shard {dropped}"));
        assert_eq!(id, 12);
        assert_eq!(out, wire);
        assert_eq!(asm.fec_recovered_frames, 1);
    }

    // Simultaneous loss of 1 packet in group 0 AND 1 packet in group 1 (25% packet loss!)
    let mut asm = VideoDatagramAssembler::new();
    let mut recovered = None;
    for pkt in &pkts {
        let i = parse_video_datagram(pkt).unwrap().0.shard_index;
        if i == 1 || i == 5 {
            continue;
        }
        if let Some(done) = asm.receive(pkt) {
            recovered = Some(done);
            break;
        }
    }
    assert_eq!(recovered.unwrap().1, wire);
}

#[test]
fn single_shard_frame_recovers_from_loss_via_parity_under_high_loss() {
    let wire = sample_wire_frame(3, 400);
    let pkts = packetize_video_datagrams(3, &wire, 1200, 5.0, true).unwrap();
    assert_eq!(pkts.len(), 2, "1 data shard + 1 parity shard under 5% loss");
    let mut asm = VideoDatagramAssembler::new();
    // Drop data shard 0; parity shard 1 alone recovers the full frame in 0 RTT!
    let (id, out) = asm
        .receive(&pkts[1])
        .expect("parity recovers 1-shard frame");
    assert_eq!(id, 3);
    assert_eq!(out, wire);
    assert_eq!(asm.fec_recovered_frames, 1);
}

#[test]
fn out_of_order_adjacent_frames_do_not_evict_in_flight_predecessor() {
    let wire10 = sample_wire_frame(10, 2200);
    let wire11 = sample_wire_frame(11, 500);
    let pkts10 = packetize_video_datagrams(10, &wire10, 1200, 0.0, false).unwrap();
    let pkts11 = packetize_video_datagrams(11, &wire11, 1200, 0.0, false).unwrap();
    let mut asm = VideoDatagramAssembler::new();
    assert!(asm.receive(&pkts10[0]).is_none());
    // Frame 11 (1 shard) arrives completely before frame 10's second shard!
    let (id11, out11) = asm.receive(&pkts11[0]).unwrap();
    assert_eq!((id11, out11), (11, wire11));
    // Frame 10's remaining shard must still reassemble cleanly!
    let (id10, out10) = asm.receive(&pkts10[1]).unwrap();
    assert_eq!((id10, out10), (10, wire10));
}

#[test]
fn malformed_and_oversized_datagrams_are_rejected_and_pending_is_bounded() {
    assert!(parse_video_datagram(&[0x03; 10]).is_err());
    // > 64 shards returns None so sender uses reliable stream.
    let huge = sample_wire_frame(1, 100_000);
    assert!(packetize_video_datagrams(1, &huge, 1200, 0.0, false).is_none());

    let mut asm = VideoDatagramAssembler::new();
    for id in 1..=30u64 {
        let wire = sample_wire_frame(id, 3000);
        let pkts = packetize_video_datagrams(id, &wire, 1200, 0.0, false).unwrap();
        let _ = asm.receive(&pkts[0]);
        assert!(asm.pending_len() <= MAX_PENDING_DATAGRAM_FRAMES);
    }
}

#[test]
fn interleaving_recovers_bursts_without_extra_wire_bytes() {
    let wire = sample_wire_frame(1, 15_001);
    let pkts = packetize_video_datagrams(1, &wire, 1020, 5., true).unwrap();
    assert_eq!(pkts.len(), 24);
    assert!(pkts.iter().map(Bytes::len).sum::<usize>() < wire.len() + 8000 + 24 * 20);
    for start in 0..=20 {
        let mut asm = VideoDatagramAssembler::new();
        let result = pkts
            .iter()
            .enumerate()
            .filter(|(i, _)| !(start..start + 4).contains(i))
            .find_map(|(_, p)| asm.receive(p));
        assert_eq!(result.unwrap().1, wire);
    }
    let singleton = sample_wire_frame(2, 4000);
    let packets = packetize_video_datagrams(2, &singleton, 1020, 2., true).unwrap();
    assert_eq!(
        packets.iter().map(Bytes::len).sum::<usize>(),
        singleton.len() + 1000 + 27 + 7 * 20
    );
}

#[test]
fn partial_fec_is_counted_even_if_the_last_packet_was_data() {
    let wire = sample_wire_frame(1, 63_973);
    let mut packets = packetize_video_datagrams(1, &wire, 1020, 5., true).unwrap();
    packets.sort_by_key(|p| parse_video_datagram(p).unwrap().0.shard_index);
    let mut asm = VideoDatagramAssembler::new();
    asm.receive(&packets[64]);
    for p in &packets[1..63] {
        asm.receive(p);
    }
    assert_eq!(asm.missing_data_mask(1), Some(1u64 << 63));
    assert_eq!(asm.receive(&packets[63]).unwrap().1, wire);
    assert_eq!(asm.fec_recovered_frames, 1);
    assert_eq!(asm.missing_data_mask(1), None);
}

#[test]
fn delivery_uses_receiver_span_excluding_the_first_packet() {
    let wire = sample_wire_frame(1, 7973);
    let packets = packetize_video_datagrams(1, &wire, 1020, 0., false).unwrap();
    let now = Instant::now();
    let mut asm = VideoDatagramAssembler::new();
    let (_, out, sample) = packets
        .iter()
        .enumerate()
        .find_map(|(i, p)| asm.receive_timed(p, now + std::time::Duration::from_millis(i as u64)))
        .unwrap();
    assert_eq!(out, wire);
    assert_eq!((sample.span_us, sample.bytes_after_first), (7000, 7140));
    let mut window = VideoDelivery::default();
    window.record(sample);
    window.record(VideoDelivery {
        frame_id: 2,
        complete_frames: 1,
        recovered_frames: 1,
        ..Default::default()
    });
    assert_eq!(
        (
            window.frame_id,
            window.complete_frames,
            window.recovered_frames
        ),
        (1, 2, 1)
    );
}
