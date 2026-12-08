use super::*;

#[tokio::test]
async fn uhd_to_540p_and_back_decodes_without_replacing_the_stream() {
    dynamic_resolution(false).await;
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn native_uhd_to_540p_and_back_decodes_without_cpu_readback() {
    dynamic_resolution(true).await;
}

async fn dynamic_resolution(native: bool) {
    let codec = if cfg!(target_os = "macos") {
        CodecId::Hevc
    } else {
        CodecId::H264
    };
    let (_endpoints, client, host) = quic_pair().await;
    let (tx, rx) = removent_core::latest::channel();
    let (_kf, kf_rx) = mpsc::channel(1);
    let maximum = QualityState {
        bitrate_kbps: 100_000,
        fps: 120,
        scale: 1.,
    };
    let (quality, quality_rx) = tokio::sync::watch::channel(maximum);
    let cancel = CancellationToken::new();
    let _guard = cancel.clone().drop_guard();
    let video = spawn_video_loop(
        host.open_media_stream().await.unwrap(),
        rx,
        kf_rx,
        quality_rx,
        codec,
        3840,
        2160,
        100_000,
        120,
        cancel.clone(),
        None,
        0,
        None,
        None,
    );
    let frame = removent_media_capture::CapturedVideoFrame::new(
        [40, 90, 160, 255].repeat(3840 * 2160),
        3840,
        2160,
        1,
    );
    #[cfg(target_os = "macos")]
    let frame = {
        let mut frame = frame;
        if native {
            frame.pixels = removent_media_capture::CapturedPixels::Native(
                super::capture::native_buffer(3840, 2160, &frame.pixels.bgra(3840, 2160).unwrap()),
            );
        }
        frame
    };
    #[cfg(not(target_os = "macos"))]
    assert!(!native);
    tx.send(frame).unwrap();
    let mut stream = client.accept_media_stream().await.unwrap();
    let mut previous_pts = 0;
    for (index, (w, h, scale)) in [(3840, 2160, 1.), (960, 540, 0.25), (3840, 2160, 1.)]
        .into_iter()
        .enumerate()
    {
        if index != 0 {
            quality.send_replace(QualityState { scale, ..maximum });
        }
        let (header, payload) = video_packet(&mut stream).await;
        assert_eq!((header.width, header.height), (w, h));
        assert!(header.is_keyframe() && header.config_changed());
        assert!(header.pts_us > previous_pts);
        previous_pts = header.pts_us;
        let decoder = removent_media_codec::VideoDecoder::new(
            codec,
            w as usize,
            h as usize,
            &removent_media_codec::extract_param_sets(&payload, codec == CodecId::Hevc),
        )
        .unwrap();
        decoder.decode_annexb(&payload, header.pts_us).unwrap();
        let decoded = tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                if let Some(frame) = decoder.try_recv_decoded() {
                    break frame;
                }
                tokio::time::sleep(Duration::from_millis(2)).await;
            }
        })
        .await
        .unwrap();
        assert_eq!(decoded.data.len(), w as usize * h as usize * 4);
        assert!(
            decoded.data.as_chunks::<4>().0.iter().all(|p| p[2] > 140),
            "{w}x{h} first={:?} min_red={}",
            &decoded.data[..4],
            decoded
                .data
                .as_chunks::<4>()
                .0
                .iter()
                .map(|p| p[2])
                .min()
                .unwrap()
        );
        assert!(!cancel.is_cancelled());
    }
    cancel.cancel();
    video.await.unwrap();
}

#[tokio::test]
async fn media_pause_halts_video_and_forces_keyframe_on_resume() {
    let codec = if cfg!(target_os = "macos") {
        CodecId::Hevc
    } else {
        CodecId::H264
    };
    let (_endpoints, client, host) = quic_pair().await;
    let (tx, rx) = removent_core::latest::channel();
    let (_kf, kf_rx) = mpsc::channel(1);
    let maximum = QualityState {
        bitrate_kbps: 4_000,
        fps: 30,
        scale: 1.,
    };
    let (_quality, quality_rx) = tokio::sync::watch::channel(maximum);
    let (pause_tx, pause_rx) = tokio::sync::watch::channel(false);
    let cancel = CancellationToken::new();
    let _guard = cancel.clone().drop_guard();
    let video = spawn_video_loop_with_pause(
        host.open_media_stream().await.unwrap(),
        rx,
        kf_rx,
        quality_rx,
        codec,
        640,
        360,
        4_000,
        30,
        cancel.clone(),
        None,
        0,
        None,
        None,
        pause_rx,
    );
    let make_frame = |ts_us: i64, tint: u8| {
        removent_media_capture::CapturedVideoFrame::new(
            [tint, 90, 160, 255].repeat(640 * 360),
            640,
            360,
            ts_us,
        )
    };
    tx.send(make_frame(1_000, 40)).unwrap();
    let mut stream = client.accept_media_stream().await.unwrap();
    let (first, _) = video_packet(&mut stream).await;
    assert!(first.is_keyframe());

    // Pause media and continue pushing captured frames; none may be transmitted.
    pause_tx.send_replace(true);
    tokio::time::sleep(Duration::from_millis(50)).await;
    for i in 1..=3 {
        tx.send(make_frame(100_000 * i, (40 + i * 20) as u8))
            .unwrap();
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
    let paused_recv =
        tokio::time::timeout(Duration::from_millis(250), video_packet(&mut stream)).await;
    assert!(
        paused_recv.is_err(),
        "no video frames should be transmitted while media is paused"
    );

    // Resume media: host should immediately emit a fresh keyframe.
    pause_tx.send_replace(false);
    tx.send(make_frame(500_000, 200)).unwrap();
    let (resumed, _) = video_packet(&mut stream).await;
    assert!(
        resumed.is_keyframe(),
        "resuming from media pause must emit an immediate IDR keyframe"
    );

    cancel.cancel();
    video.await.unwrap();
}
