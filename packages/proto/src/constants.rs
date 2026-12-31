//! RVP/1 protocol constants (the single authoritative definition is docs/design/protocol.md §2).

pub const PROTOCOL_NAME: &str = "RVP/1";
pub const PROTO_VERSION: u16 = 1;
pub const DEFAULT_PORT: u16 = 48688;
pub const MDNS_SERVICE: &str = "_removent._udp.local.";
pub const MAGIC: [u8; 4] = [0x52, 0x56, 0x50, 0x31];
pub const RESUME_WINDOW_SECS: u64 = 60;

pub const STREAM_TYPE_VIDEO: u8 = 0x01;
pub const STREAM_TYPE_AUDIO: u8 = 0x02;
pub const STREAM_TYPE_VIDEO_DATAGRAM: u8 = 0x03;
pub const STREAM_TYPE_INPUT_COPY: u8 = 0x04;
/// QUIC `RESET_STREAM` code signaling an intentional GOP stream replacement
/// (a fresh `STREAM_TYPE_VIDEO` uni-stream follows with a new keyframe).
pub const VIDEO_STREAM_GOP_RESET: u32 = 1;

pub const VIDEO_HEADER_LEN: usize = 27;
pub const VIDEO_DATAGRAM_HEADER_LEN: usize = 20;
pub const MAX_VIDEO_DATAGRAM_DATA_SHARDS: u16 = 64;
pub const AUDIO_HEADER_LEN: usize = 14;

/// RVP audio is 48 kHz stereo Opus in 10 ms packets (§6.2).
pub const AUDIO_SAMPLE_RATE: u32 = 48_000;
pub const AUDIO_CHANNELS: usize = 2;
pub const AUDIO_FRAME_SAMPLES_PER_CHANNEL: usize = AUDIO_SAMPLE_RATE as usize / 100;

pub const CONTROL_LEN_PREFIX: usize = 4;

pub const MAX_CONTROL_MSG_LEN: u32 = 8 * 1024 * 1024;

pub mod video_flags {
    pub const KEYFRAME: u8 = 1 << 0;
    pub const CONFIG_CHANGED: u8 = 1 << 1;
    pub const END_OF_STREAM: u8 = 1 << 2;
}

pub mod audio_flags {
    pub const DTX: u8 = 1 << 0;
    pub const MIC_DIRECTION: u8 = 1 << 1;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[repr(u8)]
pub enum CodecId {
    H264 = 0x01,
    Hevc = 0x02,
    Av1 = 0x03,
}

impl CodecId {
    pub fn payload_tag(self) -> u8 {
        match self {
            CodecId::H264 => 0x01,
            CodecId::Hevc => 0x02,
            CodecId::Av1 => 0x03,
        }
    }
    pub fn from_payload_tag(tag: u8) -> Option<Self> {
        match tag {
            0x01 => Some(CodecId::H264),
            0x02 => Some(CodecId::Hevc),
            0x03 => Some(CodecId::Av1),
            _ => None,
        }
    }
}

pub mod feature_bits {
    /// Default to H.264 unless both sides also support HEVC_WITH_FALLBACK.
    pub const H264_ONLY: u64 = 1 << 12;
    /// Authenticated, separately authorized Computer Use RPC streams.
    pub const AUTOMATION: u64 = 1 << 10;
    pub const AUTOMATION_HANDOVER: u64 = 1 << 11;
    /// Version 1 automation RPC understands the optional Cua Driver commands.
    pub const AUTOMATION_DRIVER: u64 = 1 << 13;
    pub const FILE_TRANSFER: u64 = 1 << 0;
    pub const TWO_WAY_AUDIO: u64 = 1 << 1;
    pub const HDR: u64 = 1 << 2;
    pub const RELATIVE_POINTER: u64 = 1 << 3;
    pub const RICH_CLIPBOARD: u64 = 1 << 4;
    /// Peer can encode/decode the software AV1 temporal-unit wire format.
    pub const SOFTWARE_AV1: u64 = 1 << 5;
    pub const AUTH_METHODS: u64 = 1 << 6;
    /// System account credentials over authenticated TLS (no PIN fallback).
    pub const SYSTEM_ACCOUNT_AUTH: u64 = 1 << 8;
    pub const PAIRING_INVITATION: u64 = 1 << 7;
    /// Per-connection resolution range, up to 4K and 240 fps.
    pub const DYNAMIC_VIDEO: u64 = 1 << 9;
    /// Peer hosts a mobile touch-first OS surface (supports TouchEvent and SystemAction).
    pub const MOBILE_HOST: u64 = 1 << 14;
    /// Peer supports trackpad gesture forwarding (`ControlMsg::TrackpadGesture`).
    pub const TRACKPAD_GESTURES: u64 = 1 << 15;
    /// Host operating system advertised in `HandshakeServer::feature_bits`.
    pub const HOST_OS_MACOS: u64 = 1 << 16;
    pub const HOST_OS_WINDOWS: u64 = 1 << 17;
    pub const HOST_OS_LINUX: u64 = 1 << 18;
    /// Peer supports pausing video/audio transmission while keeping the control session alive.
    pub const MEDIA_PAUSE: u64 = 1 << 19;
    /// Peer supports client-reported network path/congestion negotiation (`ControlMsg::NetworkHint`).
    pub const NETWORK_HINT: u64 = 1 << 20;
    /// A viewer may advertise H264_ONLY for old hosts plus this bit to
    /// accept HEVC when the sender supports an in-stream H.264 fallback.
    pub const HEVC_WITH_FALLBACK: u64 = 1 << 21;
    /// Peer supports FEC-protected real-time QUIC DATAGRAM delta video frames
    /// paired with resettable reliable keyframe streams.
    pub const VIDEO_DATAGRAM: u64 = 1 << 22;
    /// Peer supports 1-RTT coalesced session admission, negotiation, and resumption,
    /// carrying initial `VideoQuality` inline in `FAST_QUALITY_MASK` of `HandshakeClient`.
    pub const FAST_START: u64 = 1 << 23;
    pub const FAST_QUALITY_SHIFT: u32 = 24;
    pub const FAST_QUALITY_MASK: u64 = 0b11 << FAST_QUALITY_SHIFT;
    /// Receiver-local video packet dispersion and gap reports.
    pub const VIDEO_DELIVERY: u64 = 1 << 26;
    /// Deadline-limited selective retransmission of QUIC video data shards.
    pub const VIDEO_REPAIR: u64 = 1 << 27;
    pub const VIDEO_TRANSPORT: u64 = VIDEO_DATAGRAM | VIDEO_DELIVERY | VIDEO_REPAIR;
    /// A viewer may send bounded duplicate QUIC datagrams for sparse input.
    pub const INPUT_COPY: u64 = 1 << 28;
    /// Host accepts an explicit subscription to text input focus on the shared display.
    pub const TEXT_INPUT_FOCUS: u64 = 1 << 29;
    /// The host can accept a separate virtual controller.
    pub const GAMEPAD: u64 = 1 << 30;
    /// The host can mirror a locally attached controller on request.
    pub const LOCAL_GAMEPAD: u64 = 1 << 31;
    pub const INTERACTIVE_TRANSPORT: u64 = VIDEO_TRANSPORT | INPUT_COPY;
}
