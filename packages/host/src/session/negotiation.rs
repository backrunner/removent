use super::*;

pub(super) fn server_feature_bits(mobile_host: bool, automation_supported: bool) -> u64 {
    // File-transfer/two-way-audio/hdr remain unimplemented; the
    // software AV1 codec is available on every build and is still
    // opt-in during negotiation.
    removent_proto::feature_bits::SOFTWARE_AV1
        | removent_proto::feature_bits::AUTH_METHODS
        | if !mobile_host && cfg!(any(target_os = "macos", target_os = "linux", windows)) {
            removent_proto::feature_bits::SYSTEM_ACCOUNT_AUTH
        } else {
            0
        }
        | removent_proto::feature_bits::DYNAMIC_VIDEO
        | removent_proto::feature_bits::MEDIA_PAUSE
        | removent_proto::feature_bits::NETWORK_HINT
        | removent_proto::feature_bits::INTERACTIVE_TRANSPORT
        | removent_proto::feature_bits::FAST_START
        | if mobile_host {
            removent_proto::feature_bits::MOBILE_HOST
        } else {
            removent_proto::feature_bits::TRACKPAD_GESTURES
                | if cfg!(target_os = "macos") {
                    removent_proto::feature_bits::HOST_OS_MACOS
                        | removent_proto::feature_bits::HEVC_WITH_FALLBACK
                } else if cfg!(windows) {
                    removent_proto::feature_bits::HOST_OS_WINDOWS
                } else if cfg!(target_os = "linux") {
                    removent_proto::feature_bits::HOST_OS_LINUX
                } else {
                    0
                }
        }
        | if automation_supported {
            removent_proto::feature_bits::AUTOMATION_HANDOVER
                | removent_proto::feature_bits::AUTOMATION
                | if mobile_host {
                    0
                } else {
                    removent_proto::feature_bits::AUTOMATION_DRIVER
                }
        } else {
            0
        }
}

pub(super) fn video_limits(
    cfg: &HostConfig,
    display: &removent_proto::DisplayInfo,
    quality: Option<removent_proto::VideoQuality>,
) -> (u8, u32) {
    let fps = cfg
        .video_fps
        .min(if quality.is_some() {
            removent_input::display::capture_frame_rate(display.id as u32)
        } else {
            60
        })
        .max(1);
    let bitrate = cfg
        .video_bitrate_kbps
        .min(quality.map_or(24_000, |q| q.bitrate_kbps(display.w_px, display.h_px, fps)))
        .max(1);
    (fps, bitrate)
}

pub(super) fn accepts_hevc(features: u64, mobile_host: bool) -> bool {
    use removent_proto::feature_bits::{H264_ONLY, HEVC_WITH_FALLBACK};
    features & H264_ONLY == 0
        || (!mobile_host && cfg!(target_os = "macos") && features & HEVC_WITH_FALLBACK != 0)
}

/// AV1 is intentionally opt-in for remote desktop sessions. Software AV1 has
/// materially higher CPU cost and a few frames of encoder pipeline delay, so a
/// peer must advertise the decoder feature and the operator must request it via
/// `REMOVENT_VIDEO_CODEC=av1`. A failed probe keeps the compatible default.
pub(super) fn preferred_video_codec(
    peer_features: u64,
    mobile_host: bool,
    display_w: u32,
    display_h: u32,
    bitrate_kbps: u32,
    fps: u8,
) -> CodecId {
    let (w, h) = fit_capture_dims(display_w, display_h);
    let allow_hevc = accepts_hevc(peer_features, mobile_host)
        && (cfg!(target_vendor = "apple")
            || (cfg!(target_os = "android") && removent_media_codec::hevc_hardware_support().1));
    let fallback = if allow_hevc
        && (cfg!(target_vendor = "apple")
            || removent_media_codec::VideoEncoder::new(
                CodecId::Hevc,
                w as usize,
                h as usize,
                bitrate_kbps,
                fps,
            )
            .is_ok())
    {
        CodecId::Hevc
    } else {
        CodecId::H264
    };
    let requested = std::env::var("REMOVENT_VIDEO_CODEC")
        .ok()
        .is_some_and(|v| v.eq_ignore_ascii_case("av1") || v.eq_ignore_ascii_case("software-av1"));
    if !requested || peer_features & removent_proto::feature_bits::SOFTWARE_AV1 == 0 {
        return fallback;
    }
    if removent_media_codec::VideoEncoder::new(
        CodecId::Av1,
        w as usize,
        h as usize,
        bitrate_kbps,
        fps,
    )
    .is_ok()
    {
        CodecId::Av1
    } else {
        tracing::warn!(?fallback, "software AV1 probe failed");
        fallback
    }
}
