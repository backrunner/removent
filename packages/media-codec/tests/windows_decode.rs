//! Mac-produced single-frame streams. The desktop may go idle after the IDR,
//! so the decoder must deliver the frame without a second packet or a flush.
use removent_media_codec::{VideoDecoder, extract_param_sets};
use removent_proto::CodecId;

fn check_frame(codec: CodecId, bytes: &[u8], width: usize, height: usize) {
    let params = extract_param_sets(bytes, codec == CodecId::Hevc);
    if codec == CodecId::H264 {
        assert_eq!(params[0][3], 52);
    }
    let decoder = VideoDecoder::new(codec, width, height, &params).unwrap();
    decoder.decode_annexb(bytes, 1000).unwrap();
    let start = std::time::Instant::now();
    let frame = loop {
        if let Some(frame) = decoder.try_recv_decoded() {
            break frame;
        }
        assert!(start.elapsed().as_secs() < 3, "no output after IDR");
        std::thread::sleep(std::time::Duration::from_millis(2));
    };
    assert_eq!(frame.pts_us, 1000);
    assert_eq!(frame.data.len(), width * height * 4);
    for pixel in [
        frame.data.first_chunk::<4>().unwrap(),
        frame.data.last_chunk::<4>().unwrap(),
    ] {
        assert!(
            matches!(pixel, [0..=80, 40..=125, 150..=230, 255]),
            "BGRA {pixel:?}"
        );
    }
    #[cfg(windows)]
    {
        eprintln!("codec={codec:?} dxva={}", decoder.using_dxva());
        if codec == CodecId::Hevc {
            assert!(decoder.using_dxva());
        }
    }
}

#[test]
fn mac_uhd_h264_idr_works_with_or_without_dxva() {
    // VideoEncoder::new(H264,3840,2160,99532,60), [32,80,192,255] BGRA, PTS 0.
    check_frame(
        CodecId::H264,
        include_bytes!("fixtures/mac-uhd.h264"),
        3840,
        2160,
    );
}

#[cfg(any(windows, target_os = "macos"))]
#[test]
fn mac_hevc_idr_matches_advertised_support() {
    if !removent_media_codec::hevc_hardware_support().0 {
        eprintln!("HEVC unavailable, H.264 required");
        return;
    }
    check_frame(
        CodecId::Hevc,
        include_bytes!("../src/windows/probe.hevc"),
        1920,
        1080,
    );
}

#[cfg(any(windows, target_os = "macos"))]
#[test]
#[cfg_attr(
    windows,
    ignore = "requires a Windows GPU and Media Foundation HEVC decoder supporting UHD"
)]
fn requires_uhd_hevc_hardware() {
    // Same pixels and bitrate as the AVC fixture, using HEVC Main instead.
    assert!(removent_media_codec::hevc_hardware_support().0);
    check_frame(
        CodecId::Hevc,
        include_bytes!("fixtures/mac-uhd.hevc"),
        3840,
        2160,
    );
}
