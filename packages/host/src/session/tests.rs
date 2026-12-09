use super::*;
mod capture;
mod interactions;
mod resolution;
mod resume;

#[tokio::test]
async fn adaptive_recovery_uses_real_static_refreshes_without_reducing_text_size() {
    let (_endpoints, client, host) = quic_pair().await;
    let (send, recv_client) = client.inner().open_bi().await.unwrap();
    let mut client_sink = ControlSink::new(send, removent_net::ControlCodec);
    client_sink
        .send(ControlMsg::Ping { ts_us: 0 })
        .await
        .unwrap();
    let (send, recv) = host.inner().accept_bi().await.unwrap();
    let mut source = ControlSource::new(recv, removent_net::ControlCodec);
    source.next().await.unwrap().unwrap();
    let mut controller = AdaptationController::with_dimensions(
        3000,
        30,
        removent_core::QualityPreset::Auto,
        320,
        240,
    );
    for _ in 0..200 {
        controller.on_sample(
            &Sample {
                rtt_ms: 0.,
                loss_pct: 10.,
                recv_kbps: 0,
                jitter_ms: 100.,
                decode_ms: 0.,
            },
            250,
        );
    }
    assert_eq!(controller.state().scale, 1.0);
    let degraded = controller.state();
    assert!(
        degraded.bitrate_kbps < 3000,
        "fixture must establish sustained pressure"
    );
    let (quality_tx, quality_rx) = tokio::sync::watch::channel(controller.state());
    let health = Arc::new(crate::delivery::DeliveryHealth::new(host.clone()));
    let (cmd_tx, cmd_rx) = mpsc::channel(4);
    let cancel = CancellationToken::new();
    let _stop_on_drop = cancel.clone().drop_guard();
    let control = spawn_control_pump(
        source,
        ControlSink::new(send, removent_net::ControlCodec),
        ControlPumpDeps {
            automation: None,
            conn: host.clone(),
            kf_tx: None,
            controller: Some(Arc::new(std::sync::Mutex::new(controller))),
            window_ms: 250,
            input: None,
            local_clip: None,
            quality_tx: Some(quality_tx),
            caps: Caps {
                input: false,
                ..Caps::all()
            },
            clip_state: None,
            cancel: cancel.clone(),
            peer_fp: None,
            delivery: Some(health.clone()),
        },
        cmd_rx,
    );
    let (frames, rx) = removent_core::latest::channel();
    let (_kf, kf_rx) = mpsc::channel(4);
    let video = spawn_video_loop(
        host.open_media_stream().await.unwrap(),
        rx,
        kf_rx,
        quality_rx,
        CodecId::H264,
        320,
        240,
        3000,
        30,
        cancel.clone(),
        None,
        0,
        Some(health),
        None,
    );
    frames
        .send(removent_media_capture::CapturedVideoFrame::new(
            [40, 80, 160, 255].repeat(320 * 240),
            320,
            240,
            0,
        ))
        .unwrap();
    let mut stream = client.accept_media_stream().await.unwrap();
    let (first, _) = video_packet(&mut stream).await;
    assert_eq!((first.width, first.height), (320, 240));
    let start = tokio::time::Instant::now();
    let mut replies = ControlSource::new(recv_client, removent_net::ControlCodec);
    let mut refreshed_frames = 0u32;
    let reply = tokio::time::timeout(Duration::from_secs(9), async {
        loop {
            tokio::select! {
                (header, _) = video_packet(&mut stream) => {
                    assert_eq!((header.width, header.height), (320, 240));
                    assert!(
                        !header.config_changed() && !header.is_keyframe(),
                        "same-resolution static probes and bitrate recovery must keep P-frame references"
                    );
                    refreshed_frames += 1;
                }
                item = replies.next() => {
                    let item = item.unwrap().unwrap();
                    if matches!(item, ControlItem::Msg(ref msg) if matches!(**msg, ControlMsg::QualityControl { .. })) {
                        break item;
                    }
                }
            }
        }
    })
    .await
    .unwrap();
    assert!(
        start.elapsed() >= Duration::from_secs(4),
        "must not immediately upgrade from one write"
    );
    assert!(
        refreshed_frames >= 3,
        "recovery must be driven by real static refresh frames, saw {refreshed_frames}"
    );
    assert!(
        matches!(reply, ControlItem::Msg(msg) if matches!(*msg, ControlMsg::QualityControl { scale: 1.0, fps, bitrate_kbps } if fps >= degraded.fps && bitrate_kbps > degraded.bitrate_kbps))
    );
    // Upward bitrate recovery on a static screen should also push a sharp P-frame refresh.
    let (refined, _) = video_packet(&mut stream).await;
    assert_eq!((refined.width, refined.height), (320, 240));
    assert!(!refined.is_keyframe() && !refined.config_changed());
    drop(cmd_tx);
    cancel.cancel();
    video.await.unwrap();
    control.await.unwrap();
}

#[derive(Default)]
struct GeometryInput {
    dims: std::sync::Mutex<(u32, u32)>,
    points: std::sync::Mutex<Vec<(f32, f32)>>,
}
impl InputSink for GeometryInput {
    fn set_capture_dims(&self, w: u32, h: u32) {
        *self.dims.lock().unwrap() = (w, h);
    }
    fn mouse(&self, _: u64, x: f32, y: f32, _: u8, _: MouseKind) -> Result<(), String> {
        let (w, h) = *self.dims.lock().unwrap();
        self.points
            .lock()
            .unwrap()
            .push((x / w as f32, y / h as f32));
        Ok(())
    }
    fn key(
        &self,
        _: u16,
        _: removent_proto::KeyModifiers,
        _: KeyKind,
        _: Option<char>,
    ) -> Result<(), String> {
        Ok(())
    }
    fn scroll(&self, _: u64, _: f32, _: f32, _: ScrollPhase) -> Result<(), String> {
        Ok(())
    }
}

#[tokio::test]
async fn displayed_geometry_orders_with_mouse_input_across_resize() {
    let (_endpoints, client, host) = quic_pair().await;
    let (send, _recv) = client.inner().open_bi().await.unwrap();
    let mut sink = ControlSink::new(send, removent_net::ControlCodec);
    for (width, height) in [(320, 240), (160, 120), (320, 240)] {
        sink.send(ControlMsg::FrameGeometry { width, height })
            .await
            .unwrap();
        sink.send(ControlMsg::MouseEvent {
            display_id: 0,
            x_px: width as f32 / 2.,
            y_px: height as f32 / 2.,
            buttons: 0,
            kind: MouseKind::Moved,
        })
        .await
        .unwrap();
    }
    sink.send(ControlMsg::SessionEnd {
        reason: removent_proto::EndReason::ClientClosed,
    })
    .await
    .unwrap();
    let (send, recv) = host.inner().accept_bi().await.unwrap();
    let input = Arc::new(GeometryInput::default());
    let (_tx, rx) = mpsc::channel(4);
    let cancel = CancellationToken::new();
    let task = spawn_control_pump(
        ControlSource::new(recv, removent_net::ControlCodec),
        ControlSink::new(send, removent_net::ControlCodec),
        ControlPumpDeps {
            automation: None,
            conn: host.clone(),
            kf_tx: None,
            controller: None,
            window_ms: 250,
            input: Some(input.clone()),
            local_clip: None,
            quality_tx: None,
            caps: Caps::all(),
            clip_state: None,
            cancel,
            peer_fp: None,
            delivery: None,
        },
        rx,
    );
    tokio::time::timeout(Duration::from_secs(2), task)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(*input.points.lock().unwrap(), vec![(0.5, 0.5); 3]);
}

async fn video_packet(
    stream: &mut removent_net::quinn::RecvStream,
) -> (removent_proto::VideoFrameHeader, Vec<u8>) {
    tokio::time::timeout(Duration::from_secs(3), async {
        let mut header = [0; 27];
        stream.read_exact(&mut header).await.unwrap();
        let (header, _) = removent_proto::parse_video_header(&header).unwrap();
        let mut payload = vec![0; header.payload_len as usize];
        stream.read_exact(&mut payload).await.unwrap();
        (header, payload)
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn static_recovery_probe_uses_temporal_compression_and_explicit_refresh_is_keyframe() {
    for codec in [CodecId::H264, CodecId::Hevc]
        .into_iter()
        .filter(|codec| cfg!(target_os = "macos") || *codec != CodecId::Hevc)
    {
        let (_endpoints, client, host) = quic_pair().await;
        let max = QualityState {
            bitrate_kbps: 3000,
            fps: 30,
            scale: 1.0,
        };
        let (tx, rx) = removent_core::latest::channel();
        let (kf_tx, kf_rx) = mpsc::channel(4);
        let (quality_tx, quality_rx) = tokio::sync::watch::channel(max);
        let cancel = CancellationToken::new();
        let _stop_on_drop = cancel.clone().drop_guard();
        let task = spawn_video_loop(
            host.open_media_stream().await.unwrap(),
            rx,
            kf_rx,
            quality_rx,
            codec,
            320,
            240,
            3000,
            30,
            cancel.clone(),
            None,
            0,
            None,
            None,
        );
        let frame: Vec<_> = (0..320 * 240)
            .flat_map(|i| {
                [
                    ((i % 320) / 8 * 7) as u8,
                    ((i / 320) / 8 * 5) as u8,
                    160,
                    255,
                ]
            })
            .collect();
        tx.send(removent_media_capture::CapturedVideoFrame::new(
            frame, 320, 240, 10,
        ))
        .unwrap();
        let mut stream = client.accept_media_stream().await.unwrap();
        let (initial, initial_payload) = video_packet(&mut stream).await;
        assert!(initial.is_keyframe());
        let params =
            removent_media_codec::extract_param_sets(&initial_payload, codec == CodecId::Hevc);
        let decoder = removent_media_codec::VideoDecoder::new(codec, 320, 240, &params).unwrap();
        decoder
            .decode_annexb(&initial_payload, initial.pts_us)
            .unwrap();
        // Lowering bitrate without changing resolution hot-updates the encoder
        // in place without forcing a redundant IDR keyframe; the 1s static
        // recovery probe must stay inter-frame compressed and decodable.
        quality_tx.send_replace(QualityState {
            bitrate_kbps: 1000,
            ..max
        });
        let (probe, delta) = video_packet(&mut stream).await;
        assert!(
            !probe.is_keyframe(),
            "hot bitrate drop and static probe must preserve temporal references"
        );
        assert!(
            delta.len() < initial_payload.len(),
            "probe should avoid another full refresh"
        );
        decoder.decode_annexb(&delta, probe.pts_us).unwrap();
        tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                if let Some(frame) = decoder.try_recv_decoded()
                    && frame.pts_us == probe.pts_us
                {
                    assert_eq!(frame.data.len(), 320 * 240 * 4);
                    break;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
        kf_tx.send(()).await.unwrap();
        let (requested, _) = video_packet(&mut stream).await;
        assert!(
            requested.is_keyframe(),
            "explicit decoder recovery still forces a keyframe"
        );
        cancel.cancel();
        task.await.unwrap();
    }
}

#[tokio::test]
async fn dynamic_quality_refreshes_static_frame_and_decodes_each_size() {
    for codec in [CodecId::H264, CodecId::Hevc, CodecId::Av1]
        .into_iter()
        .filter(|codec| cfg!(target_os = "macos") || *codec != CodecId::Hevc)
    {
        let (_endpoints, client, host) = quic_pair().await;
        let max = QualityState {
            bitrate_kbps: 3000,
            fps: 30,
            scale: 1.0,
        };
        let (tx, rx) = removent_core::latest::channel();
        let (_kf_tx, kf_rx) = mpsc::channel(4);
        let (quality_tx, quality_rx) = tokio::sync::watch::channel(max);
        let cancel = CancellationToken::new();
        let _stop_on_drop = cancel.clone().drop_guard();
        let task = spawn_video_loop(
            host.open_media_stream().await.unwrap(),
            rx,
            kf_rx,
            quality_rx,
            codec,
            320,
            240,
            3000,
            30,
            cancel.clone(),
            None,
            0,
            None,
            None,
        );
        tx.send(removent_media_capture::CapturedVideoFrame::new(
            [40, 90, 160, 255].repeat(320 * 240),
            320,
            240,
            10,
        ))
        .unwrap();
        let mut stream = client.accept_media_stream().await.unwrap();
        let (initial, _) = video_packet(&mut stream).await;
        assert_eq!((initial.width, initial.height), (320, 240));
        let mut previous_pts = initial.pts_us;
        let mut previous_dims = (320usize, 240usize);
        let mut decoder: Option<removent_media_codec::VideoDecoder> = None;
        for quality in [
            QualityState {
                bitrate_kbps: 1000,
                fps: 15,
                scale: 0.5,
            },
            QualityState {
                bitrate_kbps: 1000,
                fps: 15,
                scale: 0.75,
            },
            QualityState {
                bitrate_kbps: 1000,
                fps: 15,
                scale: 1.0,
            },
            max,
        ] {
            quality_tx.send_replace(quality);
            // No new captures: resolution changes and upward bitrate recovery
            // refresh the cached screen without tearing down on bitrate-only steps.
            let (header, payload) = video_packet(&mut stream).await;
            let dims = scaled_dims((320, 240), quality.scale);
            let dims_changed = dims != previous_dims;
            previous_dims = dims;
            assert_eq!((header.width as usize, header.height as usize), dims);
            if dims_changed {
                assert!(header.is_keyframe() && header.config_changed());
                let params = if codec == CodecId::Av1 {
                    Vec::new()
                } else {
                    removent_media_codec::extract_param_sets(&payload, codec == CodecId::Hevc)
                };
                decoder = Some(
                    removent_media_codec::VideoDecoder::new(codec, dims.0, dims.1, &params)
                        .unwrap(),
                );
            } else {
                assert!(
                    !header.config_changed(),
                    "bitrate/fps recovery at the same resolution must not trigger decoder rebuild"
                );
                if codec != CodecId::Av1 {
                    assert!(
                        !header.is_keyframe(),
                        "same-resolution bitrate recovery should refine with a P-frame"
                    );
                }
            }
            assert!(header.pts_us > previous_pts);
            previous_pts = header.pts_us;
            let active_decoder = decoder.as_ref().expect("decoder initialized");
            active_decoder
                .decode_annexb(&payload, header.pts_us)
                .unwrap();
            let decoded = tokio::time::timeout(Duration::from_secs(2), async {
                loop {
                    if let Some(frame) = active_decoder.try_recv_decoded()
                        && frame.pts_us == header.pts_us
                    {
                        break frame;
                    }
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            })
            .await
            .unwrap();
            assert_eq!(decoded.data.len(), dims.0 * dims.1 * 4);
        }
        // A newer watch value replaces queued stale decisions, including recovery.
        quality_tx.send_replace(QualityState {
            fps: 15,
            scale: 0.5,
            ..max
        });
        quality_tx.send_replace(max);
        cancel.cancel();
        tokio::time::timeout(Duration::from_secs(1), task)
            .await
            .unwrap()
            .unwrap();
    }
}

#[tokio::test]
async fn dynamic_fps_limits_real_wire_frame_rate_under_capture_flood() {
    let (_endpoints, client, host) = quic_pair().await;
    let max = QualityState {
        bitrate_kbps: 3000,
        fps: 60,
        scale: 1.0,
    };
    let (tx, rx) = removent_core::latest::channel();
    let (_kf_tx, kf_rx) = mpsc::channel(4);
    let (quality_tx, quality_rx) = tokio::sync::watch::channel(max);
    let cancel = CancellationToken::new();
    let _stop_on_drop = cancel.clone().drop_guard();
    let task = spawn_video_loop(
        host.open_media_stream().await.unwrap(),
        rx,
        kf_rx,
        quality_rx,
        CodecId::H264,
        64,
        64,
        3000,
        60,
        cancel.clone(),
        None,
        0,
        None,
        None,
    );
    tx.send(removent_media_capture::CapturedVideoFrame::new(
        [0, 80, 170, 255].repeat(64 * 64),
        64,
        64,
        0,
    ))
    .unwrap();
    let mut stream = client.accept_media_stream().await.unwrap();
    video_packet(&mut stream).await;
    // Changing only FPS hot-updates pacing without forcing a spurious keyframe.
    quality_tx.send_replace(QualityState { fps: 15, ..max });
    tokio::time::sleep(Duration::from_millis(25)).await;
    let stop = cancel.clone();
    let producer = tokio::spawn(async move {
        let mut pts = 1;
        loop {
            tokio::select! {
                _ = stop.cancelled() => break,
                _ = tokio::time::sleep(Duration::from_millis(1)) => {
                    if tx.send(removent_media_capture::CapturedVideoFrame::new([pts as u8, 80, 170, 255].repeat(64 * 64), 64, 64, pts)).is_err() { break; }
                    pts += 1;
                }
            }
        }
    });
    let start = tokio::time::Instant::now();
    // Observe ten complete frames; at 15 fps they cannot arrive as a burst.
    for _ in 0..10 {
        let (hdr, _) = video_packet(&mut stream).await;
        assert!(
            !hdr.config_changed(),
            "hot FPS cap must not trigger decoder rebuilds"
        );
    }
    assert!(start.elapsed() >= Duration::from_millis(550));
    cancel.cancel();
    task.await.unwrap();
    producer.await.unwrap();
}

#[tokio::test]
async fn vrr_throttles_tiny_dirty_updates_and_emits_settle_refinement_p_frame() {
    let (_endpoints, client, host) = quic_pair().await;
    let ceiling = QualityState {
        bitrate_kbps: 4000,
        fps: 60,
        scale: 1.0,
    };
    let constrained = QualityState {
        bitrate_kbps: 2000,
        fps: 60,
        scale: 1.0,
    };
    let (tx, rx) = removent_core::latest::channel();
    let (_kf_tx, kf_rx) = mpsc::channel(4);
    let (quality_tx, quality_rx) = tokio::sync::watch::channel(constrained);
    let cancel = CancellationToken::new();
    let _stop_on_drop = cancel.clone().drop_guard();
    let task = spawn_video_loop(
        host.open_media_stream().await.unwrap(),
        rx,
        kf_rx,
        quality_rx,
        CodecId::H264,
        128,
        128,
        ceiling.bitrate_kbps,
        ceiling.fps,
        cancel.clone(),
        None,
        0,
        None,
        None,
    );
    let _keep_quality = quality_tx;

    // Feed continuous tiny-dirty frames (1% area, e.g. blinking cursor / terminal)
    // at 60 Hz; WAN-constrained VRR should pace output down to ~12 fps (~83ms/frame).
    // Spawn before accept_media_stream because QUIC uni-streams materialize on first write.
    let stop = cancel.clone();
    let tx_tiny = tx.clone();
    let tiny_producer = tokio::spawn(async move {
        for i in 0..40i64 {
            if stop.is_cancelled() {
                break;
            }
            let mut pixels = [40, 80, 170, 255].repeat(128 * 128);
            // Update a realistic ~1% cursor patch (16x10 px) instead of flipping 100% of pixels,
            // so screen-content encoders do not treat tiny cursor blinks as full scene cuts.
            for y in 0..10 {
                for x in 0..16 {
                    let offset = (y * 128 + x) * 4;
                    pixels[offset] = ((i * 7) % 256) as u8;
                }
            }
            let frame =
                removent_media_capture::CapturedVideoFrame::new(pixels, 128, 128, (i + 1) * 16_667)
                    .with_dirty_ratio(0.01);
            if tx_tiny.send(frame).is_err() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(16)).await;
        }
    });
    let mut stream = client.accept_media_stream().await.unwrap();
    let (first, _) = video_packet(&mut stream).await;
    assert!(first.is_keyframe());
    let t_start = tokio::time::Instant::now();
    for _ in 0..5 {
        let (hdr, _) = video_packet(&mut stream).await;
        assert!(!hdr.is_keyframe());
    }
    let elapsed = t_start.elapsed();
    assert!(
        elapsed >= Duration::from_millis(320),
        "VRR should pace tiny 1% updates near 12 fps (~415ms for 5 frames), got {elapsed:?}"
    );
    tiny_producer.await.unwrap();

    // Send a large-motion frame (50% dirty) and then go quiet: VRR should emit
    // the motion frame followed by a settle-refinement P-frame ~200ms later.
    let motion_pts = 2_000_000;
    let mut motion_pixels = [40, 80, 170, 255].repeat(128 * 64);
    motion_pixels.extend([200, 120, 60, 255].repeat(128 * 64));
    tx.send(
        removent_media_capture::CapturedVideoFrame::new(motion_pixels, 128, 128, motion_pts)
            .with_dirty_ratio(0.5),
    )
    .unwrap();
    // Drain any in-flight tiny frame until we see the motion frame.
    loop {
        let (hdr, _) = video_packet(&mut stream).await;
        if hdr.pts_us >= motion_pts {
            assert!(!hdr.is_keyframe());
            break;
        }
    }
    let refine_start = tokio::time::Instant::now();
    let (refined, _) = video_packet(&mut stream).await;
    assert!(
        !refined.is_keyframe() && !refined.config_changed(),
        "settle refinement must be an inter-frame P-frame"
    );
    assert!(
        refine_start.elapsed() < Duration::from_millis(800),
        "settle refinement should fire promptly (~200ms), not wait for the 1s probe"
    );

    cancel.cancel();
    task.await.unwrap();
}

pub(super) async fn quic_pair() -> (
    [removent_net::quinn::Endpoint; 2],
    RvpConnection,
    RvpConnection,
) {
    let dir = tempfile::tempdir().unwrap();
    let identity = removent_core::identity::load_or_create(
        &removent_core::DataPaths {
            root: dir.path().to_owned(),
        },
        "stall-test",
    )
    .unwrap();
    let (client, _) = removent_net::make_client_endpoint(
        "127.0.0.1:0".parse().unwrap(),
        &identity,
        removent_net::PinState::new([], true),
    )
    .unwrap();
    let (host, _) = removent_net::make_server_endpoint(
        "127.0.0.1:0".parse().unwrap(),
        &identity,
        removent_net::PinState::new([], true),
    )
    .unwrap();
    let (c, h) = tokio::join!(
        client
            .connect(host.local_addr().unwrap(), "removent")
            .unwrap(),
        async { host.accept().await.unwrap().await }
    );
    (
        [client, host],
        RvpConnection::new(c.unwrap()),
        RvpConnection::new(h.unwrap()),
    )
}

#[tokio::test]
async fn blocked_control_write_releases_inputs_on_cancel_abort_and_timeout() {
    use crate::input_sink::{RecordedInput, RecorderInputSink};
    use removent_proto::{KeyKind, KeyModifiers};
    for mode in 0..3 {
        let (_endpoints, client, host) = quic_pair().await;
        let (send, _recv) = client.inner().open_bi().await.unwrap();
        let mut client_sink = ControlSink::new(send, removent_net::ControlCodec);
        client_sink
            .send(ControlMsg::KeyEvent {
                vk_code: 0,
                modifiers: KeyModifiers::empty(),
                kind: KeyKind::Down,
                unicode: None,
            })
            .await
            .unwrap();
        let (send, recv) = host.inner().accept_bi().await.unwrap();
        // Exhaust the sender's write budget while QUIC itself remains live.
        host.inner().set_send_window(0);
        let recorder = Arc::new(RecorderInputSink::default());
        let cancel = CancellationToken::new();
        let (tx, rx) = mpsc::channel(4);
        let mut task = spawn_control_pump(
            ControlSource::new(recv, removent_net::ControlCodec),
            ControlSink::new(send, removent_net::ControlCodec),
            ControlPumpDeps {
                automation: None,
                conn: host.clone(),
                kf_tx: None,
                controller: None,
                window_ms: 250,
                input: Some(recorder.clone()),
                local_clip: None,
                quality_tx: None,
                caps: Caps::all(),
                clip_state: None,
                cancel: cancel.clone(),
                peer_fp: None,
                delivery: None,
            },
            rx,
        );
        tokio::time::timeout(Duration::from_secs(2), async {
            while recorder.events.lock().unwrap().is_empty() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        tx.send(ControlMsg::Ping { ts_us: 1 }).await.unwrap();
        tokio::time::timeout(Duration::from_secs(2), async {
            while tx.capacity() != 4 {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        assert!(!task.is_finished());
        if mode == 0 {
            // A blocked outgoing Pong/command must not prevent a real
            // incoming release from being injected before teardown.
            client_sink
                .send(ControlMsg::KeyEvent {
                    vk_code: 0,
                    modifiers: KeyModifiers::empty(),
                    kind: KeyKind::Up,
                    unicode: None,
                })
                .await
                .unwrap();
            tokio::time::timeout(Duration::from_millis(500), async {
                while recorder.events.lock().unwrap().len() != 2 {
                    tokio::task::yield_now().await;
                }
            })
            .await
            .expect("outgoing congestion blocked an incoming key release");
            assert!(!task.is_finished());
        }
        match mode {
            0 => cancel.cancel(),
            1 => task.abort(),
            _ => {} // Keep the connection live; the write deadline must fire.
        }
        let result = tokio::time::timeout(Duration::from_secs(12), &mut task)
            .await
            .unwrap();
        assert_eq!(result.is_err(), mode == 1);
        assert!(cancel.is_cancelled());
        let events = recorder.events.lock().unwrap();
        assert_eq!(events.len(), 2);
        assert!(matches!(
            events[1],
            RecordedInput::Key {
                kind: KeyKind::Up,
                ..
            }
        ));
    }
}

#[test]
fn token_bucket_allows_burst_up_to_capacity() {
    let t0 = std::time::Instant::now();
    let mut b = TokenBucket::new(100.0);
    b.last = t0;
    for _ in 0..100 {
        assert!(b.try_take_at(t0), "burst within capacity should pass");
    }
    assert!(!b.try_take_at(t0), "capacity exhausted should drop");
}

#[test]
fn token_bucket_refills_over_time() {
    let t0 = std::time::Instant::now();
    let mut b = TokenBucket::new(600.0);
    b.last = t0;
    for _ in 0..600 {
        assert!(b.try_take_at(t0));
    }
    assert!(!b.try_take_at(t0));
    // 100ms later: 60 tokens refilled.
    let t1 = t0 + Duration::from_millis(100);
    for _ in 0..60 {
        assert!(b.try_take_at(t1));
    }
    assert!(!b.try_take_at(t1));
}

#[test]
fn token_bucket_caps_refill_at_capacity() {
    let t0 = std::time::Instant::now();
    let mut b = TokenBucket::new(10.0);
    b.last = t0;
    // Long idle: tokens saturate at capacity, no unbounded accumulation.
    let t1 = t0 + Duration::from_secs(60);
    for _ in 0..10 {
        assert!(b.try_take_at(t1));
    }
    assert!(!b.try_take_at(t1));
}

#[test]
fn fit_capture_dims_preserves_aspect_ratio() {
    // A Retina panel within the 4K ceiling retains its native pixels.
    assert_eq!(fit_capture_dims(2880, 1800), (2880, 1800));
    // 16:9 exactly at the box: unchanged.
    assert_eq!(fit_capture_dims(1920, 1080), (1920, 1080));
    // 4K 16:9: width binds.
    assert_eq!(fit_capture_dims(3840, 2160), (3840, 2160));
    assert_eq!(fit_capture_dims(5760, 3600), (3456, 2160));
    // Smaller than the box: never upscale.
    assert_eq!(fit_capture_dims(1280, 720), (1280, 720));
}

#[test]
fn fit_capture_dims_forces_even_and_nonzero() {
    // 1440×900 @1x fits as-is (already even); an odd fit must round down.
    let (w, h) = fit_capture_dims(2881, 1801);
    assert_eq!(w % 2, 0);
    assert_eq!(h % 2, 0);
    assert!(w >= 2 && h >= 2);
}

#[test]
fn delayed_packet_commits_its_own_submitted_pixels() {
    let frame_a = Arc::new(vec![1, 2, 3, 4]);
    let frame_b = Arc::new(vec![5, 6, 7, 8]);
    let mut submitted = HashMap::new();
    submitted.insert(10, frame_a.clone());
    submitted.insert(20, frame_b.clone());
    let mut dedup = FrameDeduplicator::new();

    // AV1 can return A while the encode call is currently submitting B.
    mark_submitted_frame_sent(&mut dedup, &mut submitted, 10);
    assert!(!dedup.should_encode(&frame_a, false));
    assert!(dedup.should_encode(&frame_b, false));

    mark_submitted_frame_sent(&mut dedup, &mut submitted, 20);
    assert!(!dedup.should_encode(&frame_b, false));
}
