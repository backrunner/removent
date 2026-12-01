//! Media frame packing/parsing (protocol.md §6.1–6.2) and control-stream framing (§6.3).
//!
//! Pure functions, no IO: upper layers use these primitives to drive QUIC streams.

use crate::constants::*;
use crate::msg::ControlMsg;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum FrameError {
    #[error("buffer too small: need {need} bytes, got {got}")]
    TooSmall { need: usize, got: usize },
    #[error("invalid stream type: {0:#x}")]
    InvalidStreamType(u8),
    #[error("invalid codec tag: {0:#x}")]
    InvalidCodec(u8),
    #[error("payload length {declared} exceeds available {available}")]
    PayloadTooLarge { declared: u32, available: usize },
    #[error("control message too large: {0} bytes")]
    ControlTooLarge(u32),
    #[error("postcard decode failed: {0}")]
    Decode(String),
}

/// Parsed video frame header (payload not included).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VideoFrameHeader {
    pub frame_id: u64,
    pub pts_us: i64,
    pub flags: u8,
    pub codec: CodecId,
    pub width: u16,
    pub height: u16,
    pub payload_len: u32,
}

impl VideoFrameHeader {
    pub fn is_keyframe(&self) -> bool {
        self.flags & video_flags::KEYFRAME != 0
    }
    pub fn config_changed(&self) -> bool {
        self.flags & video_flags::CONFIG_CHANGED != 0
    }
    pub fn end_of_stream(&self) -> bool {
        self.flags & video_flags::END_OF_STREAM != 0
    }
}

/// Write the header into `dst`; the `payload` should follow immediately (the caller can append zero-copy).
/// u16/u32 fields are little-endian per protocol.md §6.1; u64/i64 stay big-endian.
pub fn write_video_header(dst: &mut Vec<u8>, h: &VideoFrameHeader) {
    dst.push(STREAM_TYPE_VIDEO);
    dst.extend_from_slice(&h.frame_id.to_be_bytes());
    dst.extend_from_slice(&h.pts_us.to_be_bytes());
    dst.push(h.flags);
    dst.push(h.codec.payload_tag());
    dst.extend_from_slice(&h.width.to_le_bytes());
    dst.extend_from_slice(&h.height.to_le_bytes());
    dst.extend_from_slice(&h.payload_len.to_le_bytes());
}

pub fn build_video_frame(h: &VideoFrameHeader, payload: &[u8]) -> Vec<u8> {
    debug_assert_eq!(payload.len() as u32, h.payload_len);
    let mut out = Vec::with_capacity(VIDEO_HEADER_LEN + payload.len());
    write_video_header(&mut out, h);
    out.extend_from_slice(payload);
    out
}

/// Parse the header from a buffer; returns (header, bytes consumed). Does not verify payload completeness (streamed reading is the upper layer's job).
pub fn parse_video_header(buf: &[u8]) -> Result<(VideoFrameHeader, usize), FrameError> {
    if buf.len() < VIDEO_HEADER_LEN {
        return Err(FrameError::TooSmall {
            need: VIDEO_HEADER_LEN,
            got: buf.len(),
        });
    }
    if buf[0] != STREAM_TYPE_VIDEO {
        return Err(FrameError::InvalidStreamType(buf[0]));
    }
    let frame_id = u64::from_be_bytes(buf[1..9].try_into().unwrap());
    let pts_us = i64::from_be_bytes(buf[9..17].try_into().unwrap());
    let flags = buf[17];
    let codec = CodecId::from_payload_tag(buf[18]).ok_or(FrameError::InvalidCodec(buf[18]))?;
    let width = u16::from_le_bytes(buf[19..21].try_into().unwrap());
    let height = u16::from_le_bytes(buf[21..23].try_into().unwrap());
    let payload_len = u32::from_le_bytes(buf[23..27].try_into().unwrap());
    Ok((
        VideoFrameHeader {
            frame_id,
            pts_us,
            flags,
            codec,
            width,
            height,
            payload_len,
        },
        VIDEO_HEADER_LEN,
    ))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AudioPacketHeader {
    pub seq: u16,
    pub pts_us: i64,
    pub flags: u8,
    pub payload_len: u16,
}

impl AudioPacketHeader {
    pub fn is_dtx(&self) -> bool {
        self.flags & audio_flags::DTX != 0
    }
}

pub fn write_audio_header(dst: &mut Vec<u8>, h: &AudioPacketHeader) {
    dst.push(STREAM_TYPE_AUDIO);
    dst.extend_from_slice(&h.seq.to_le_bytes());
    dst.extend_from_slice(&h.pts_us.to_be_bytes());
    dst.push(h.flags);
    dst.extend_from_slice(&h.payload_len.to_le_bytes());
}

pub fn build_audio_packet(h: &AudioPacketHeader, payload: &[u8]) -> Vec<u8> {
    debug_assert_eq!(payload.len() as u16, h.payload_len);
    let mut out = Vec::with_capacity(AUDIO_HEADER_LEN + payload.len());
    write_audio_header(&mut out, h);
    out.extend_from_slice(payload);
    out
}

pub fn parse_audio_header(buf: &[u8]) -> Result<(AudioPacketHeader, usize), FrameError> {
    if buf.len() < AUDIO_HEADER_LEN {
        return Err(FrameError::TooSmall {
            need: AUDIO_HEADER_LEN,
            got: buf.len(),
        });
    }
    if buf[0] != STREAM_TYPE_AUDIO {
        return Err(FrameError::InvalidStreamType(buf[0]));
    }
    let seq = u16::from_le_bytes(buf[1..3].try_into().unwrap());
    let pts_us = i64::from_be_bytes(buf[3..11].try_into().unwrap());
    let flags = buf[11];
    let payload_len = u16::from_le_bytes(buf[12..14].try_into().unwrap());
    Ok((
        AudioPacketHeader {
            seq,
            pts_us,
            flags,
            payload_len,
        },
        AUDIO_HEADER_LEN,
    ))
}

/// Total number of ControlMsg variants (protocol discipline: append only at the enum tail, protocol.md §8).
pub const CONTROL_MSG_VARIANTS: u64 = 31;

/// Parse a postcard varint (LEB128). Returns (value, bytes consumed).
pub fn parse_varint(buf: &[u8]) -> Option<(u64, usize)> {
    let mut value: u64 = 0;
    let mut shift = 0u32;
    for (i, &b) in buf.iter().enumerate() {
        if shift >= 64 {
            return None;
        }
        value |= ((b & 0x7F) as u64) << shift;
        if b & 0x80 == 0 {
            return Some((value, i + 1));
        }
        shift += 7;
    }
    None
}

/// Control message framing: `[u32 BE len][postcard]`. len covers the postcard part,
/// so a receiver can skip unknown variants wholesale (protocol.md §8).
pub fn encode_control(msg: &ControlMsg) -> Result<Vec<u8>, FrameError> {
    let body = postcard::to_allocvec(msg).map_err(|e| FrameError::Decode(e.to_string()))?;
    let total = CONTROL_LEN_PREFIX + body.len();
    if total > MAX_CONTROL_MSG_LEN as usize {
        return Err(FrameError::ControlTooLarge(total as u32));
    }
    let mut out = Vec::with_capacity(total);
    out.extend_from_slice(&(body.len() as u32).to_be_bytes());
    out.extend_from_slice(&body);
    Ok(out)
}

#[derive(Debug, PartialEq)]
pub enum ControlDecodeOutcome {
    Msg(Box<ControlMsg>),
    /// Unknown variant or undecodable message, skipped via the length prefix; value = total message length (including prefix).
    Skipped(usize),
}

/// Parse one control message from buffered bytes. Returns the total bytes consumed (including the 4-byte prefix).
pub fn decode_control(buf: &[u8]) -> Result<(ControlDecodeOutcome, usize), FrameError> {
    if buf.len() < CONTROL_LEN_PREFIX {
        return Err(FrameError::TooSmall {
            need: CONTROL_LEN_PREFIX,
            got: buf.len(),
        });
    }
    let body_len = u32::from_be_bytes(buf[..4].try_into().unwrap()) as usize;
    let total = CONTROL_LEN_PREFIX + body_len;
    if body_len as u32 > MAX_CONTROL_MSG_LEN {
        return Err(FrameError::ControlTooLarge(body_len as u32));
    }
    if buf.len() < total {
        return Err(FrameError::PayloadTooLarge {
            declared: body_len as u32,
            available: buf.len() - 4,
        });
    }
    match postcard::from_bytes::<ControlMsg>(&buf[4..total]) {
        Ok(msg) => Ok((ControlDecodeOutcome::Msg(Box::new(msg)), total)),
        Err(_) => match parse_varint(&buf[4..]) {
            Some((idx, _)) if idx >= CONTROL_MSG_VARIANTS => {
                Ok((ControlDecodeOutcome::Skipped(total), total))
            }
            Some(_) => Err(FrameError::Decode("postcard deserialization failed".into())),
            None => Err(FrameError::Decode("truncated control body".into())),
        },
    }
}

#[cfg(test)]
mod tests;
