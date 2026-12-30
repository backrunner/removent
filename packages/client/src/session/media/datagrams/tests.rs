use super::*;

#[test]
fn xor_precedes_a_single_selective_request_and_expiry() {
    let now = Instant::now();
    let rtt = Duration::from_millis(5);
    let order = Reorder::default();
    order.retire(1);
    let (tx, mut rx) = mpsc::channel(4);
    for lost in [1, 2] {
        let mut requests = Requests::default();
        let mut asm = VideoDatagramAssembler::new();
        let wire = vec![7; 8000];
        let packets = removent_proto::packetize_video_datagrams(2, &wire, 1020, 2., true).unwrap();
        for p in &packets {
            let (h, _) = removent_proto::parse_video_datagram(p).unwrap();
            if h.shard_index < lost {
                continue;
            }
            asm.receive(p);
            requests.track(&asm, h, now);
        }
        assert!(!requests.due(&asm, &order, rtt, now, &tx));
        assert!(rx.try_recv().is_err());
        assert!(!requests.due(&asm, &order, rtt, now + GRACE, &tx));
        if lost == 1 {
            assert!(rx.try_recv().is_err());
            assert_eq!(asm.fec_recovered_frames, 1);
        } else {
            assert!(matches!(
                rx.try_recv(),
                Ok(ControlMsg::VideoRepair {
                    frame_id: 2,
                    missing: 3,
                    ..
                })
            ));
            assert!(!requests.due(&asm, &order, rtt, now + GRACE, &tx));
            assert!(rx.try_recv().is_err());
            assert!(requests.due(&asm, &order, rtt, now + MAX_WAIT, &tx));
            assert_eq!(asm.receive(&packets[0]).unwrap().1, wire);
        }
    }
}

#[test]
fn no_repair_before_anchor_after_retirement_or_outside_budget() {
    let now = Instant::now();
    let (tx, mut rx) = mpsc::channel(4);
    for (last, rtt) in [(0, 2), (1, 80), (2, 5)] {
        let mut requests = Requests::default();
        let order = Reorder::default();
        order.retire(last);
        let mut asm = VideoDatagramAssembler::new();
        let packets =
            removent_proto::packetize_video_datagrams(2, &[5; 2000], 1020, 0., false).unwrap();
        asm.receive(&packets[1]);
        requests.track(
            &asm,
            removent_proto::parse_video_datagram(&packets[1]).unwrap().0,
            now,
        );
        assert!(!requests.due(&asm, &order, Duration::from_millis(rtt), now + GRACE, &tx));
        assert!(rx.try_recv().is_err());
        assert!(requests.deadline().is_none());
    }
}
