//! Real-time QUIC DATAGRAM framing, systematic XOR parity FEC, and bounded
//! zero-RTT frame reassembly for delta video frames (`feature_bits::VIDEO_DATAGRAM`).
//!
//! Wire layout (`VIDEO_DATAGRAM_HEADER_LEN` = 20 bytes):
//! - `[0]`: `STREAM_TYPE_VIDEO_DATAGRAM` (`0x03`)
//! - `[1..9]`: `frame_id` (`u64` BE, matches [`crate::VideoFrameHeader::frame_id`])
//! - `[9..11]`: `data_shards` (`u16` LE, `K` in `1..=MAX_VIDEO_DATAGRAM_DATA_SHARDS`)
//! - `[11..13]`: `shard_index` (`u16` LE, `0..K` data shards, `K..K+P` parity shards)
//! - `[13]`: `fec_group_size` (`u8`, `G`: `0` = no parity, `1..=16` data shards per parity shard)
//! - `[14..16]`: `shard_stride` (`u16` LE, byte size `S` of data shards `0..K-1`)
//! - `[16..20]`: `total_frame_len` (`u32` LE, exact total length of `[27B VideoFrameHeader + payload]`)
//! - `[20..]`: shard bytes

use crate::VideoDelivery;
use crate::constants::{
    MAX_VIDEO_DATAGRAM_DATA_SHARDS, STREAM_TYPE_VIDEO_DATAGRAM, VIDEO_DATAGRAM_HEADER_LEN,
    VIDEO_HEADER_LEN,
};
use crate::frames::FrameError;
use bytes::{BufMut, Bytes, BytesMut};
use std::collections::BTreeMap;
use std::time::Instant;

/// Maximum concurrent partial frames retained by [`VideoDatagramAssembler`].
pub const MAX_PENDING_DATAGRAM_FRAMES: usize = 8;
/// Maximum FEC group size accepted on the wire.
pub const MAX_FEC_GROUP_SIZE: u8 = 16;
/// Minimum usable shard payload stride before falling back to reliable stream transport.
pub const MIN_DATAGRAM_SHARD_STRIDE: usize = 256;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VideoDatagramHeader {
    pub frame_id: u64,
    pub data_shards: u16,
    pub shard_index: u16,
    pub fec_group_size: u8,
    pub shard_stride: u16,
    pub total_frame_len: u32,
}

impl VideoDatagramHeader {
    pub fn parity_shards(&self) -> u16 {
        if self.fec_group_size == 0 {
            0
        } else {
            self.data_shards.div_ceil(u16::from(self.fec_group_size))
        }
    }

    pub fn is_parity(&self) -> bool {
        self.shard_index >= self.data_shards
    }

    /// Exact byte length of data shard `index` (`0..data_shards`).
    pub fn data_shard_len(&self, index: u16) -> Option<usize> {
        if index >= self.data_shards || self.data_shards == 0 || self.shard_stride == 0 {
            return None;
        }
        let prev = u32::from(self.data_shards - 1).checked_mul(u32::from(self.shard_stride))?;
        let max = u32::from(self.data_shards).checked_mul(u32::from(self.shard_stride))?;
        if self.total_frame_len < VIDEO_HEADER_LEN as u32
            || self.total_frame_len <= prev
            || self.total_frame_len > max
        {
            return None;
        }
        if index < self.data_shards - 1 {
            Some(usize::from(self.shard_stride))
        } else {
            Some((self.total_frame_len - prev) as usize)
        }
    }

    /// Exact byte length expected in `[20..]` for `self.shard_index`.
    pub fn expected_payload_len(&self) -> Option<usize> {
        if self.data_shards == 0
            || self.data_shards > MAX_VIDEO_DATAGRAM_DATA_SHARDS
            || self.fec_group_size > MAX_FEC_GROUP_SIZE
        {
            return None;
        }
        // Validate frame length bounds against (data_shards, shard_stride).
        let last_len = self.data_shard_len(self.data_shards - 1)?;
        let total_shards = self.data_shards.checked_add(self.parity_shards())?;
        if self.shard_index >= total_shards {
            return None;
        }
        if self.shard_index < self.data_shards {
            self.data_shard_len(self.shard_index)
        } else {
            let group = self.shard_index - self.data_shards;
            let start = group.checked_mul(u16::from(self.fec_group_size))?;
            if start < self.data_shards - 1 {
                Some(usize::from(self.shard_stride))
            } else {
                Some(last_len)
            }
        }
    }
}

pub fn write_video_datagram_header(dst: &mut BytesMut, h: &VideoDatagramHeader) {
    dst.put_u8(STREAM_TYPE_VIDEO_DATAGRAM);
    dst.put_u64(h.frame_id);
    dst.put_u16_le(h.data_shards);
    dst.put_u16_le(h.shard_index);
    dst.put_u8(h.fec_group_size);
    dst.put_u16_le(h.shard_stride);
    dst.put_u32_le(h.total_frame_len);
}

/// Parses and validates a complete video datagram packet, returning the header
/// and borrowed shard payload slice.
pub fn parse_video_datagram(buf: &[u8]) -> Result<(VideoDatagramHeader, &[u8]), FrameError> {
    if buf.len() < VIDEO_DATAGRAM_HEADER_LEN {
        return Err(FrameError::TooSmall {
            need: VIDEO_DATAGRAM_HEADER_LEN,
            got: buf.len(),
        });
    }
    if buf[0] != STREAM_TYPE_VIDEO_DATAGRAM {
        return Err(FrameError::InvalidStreamType(buf[0]));
    }
    let hdr = VideoDatagramHeader {
        frame_id: u64::from_be_bytes(buf[1..9].try_into().unwrap()),
        data_shards: u16::from_le_bytes(buf[9..11].try_into().unwrap()),
        shard_index: u16::from_le_bytes(buf[11..13].try_into().unwrap()),
        fec_group_size: buf[13],
        shard_stride: u16::from_le_bytes(buf[14..16].try_into().unwrap()),
        total_frame_len: u32::from_le_bytes(buf[16..20].try_into().unwrap()),
    };
    let expected = hdr
        .expected_payload_len()
        .ok_or_else(|| FrameError::Decode("invalid video datagram geometry".into()))?;
    let payload = &buf[VIDEO_DATAGRAM_HEADER_LEN..];
    if payload.len() != expected {
        return Err(FrameError::Decode(format!(
            "video datagram shard size mismatch: expected {expected}, got {}",
            payload.len()
        )));
    }
    Ok((hdr, payload))
}

/// Adaptive systematic FEC group size `G` (1 parity packet per `G` data packets; `0` = no parity):
/// - Clean LAN (`loss < 0.2%`, `!is_wan`): `0` (zero byte overhead).
/// - Low-loss WAN (`loss < 1.2%`): `8` (~12.5% parity on multi-shard frames) to absorb isolated drops in 0 RTT.
/// - Moderate loss (`1.2%..4.0%`): `4` (25% parity; `1` for single-shard frames).
/// - High loss (`>= 4.0%`): `2` (50% parity; `1` for single-shard frames) to protect smaller groups against multiple losses.
pub fn choose_fec_group_size(loss_pct: f32, is_wan: bool, data_shards: usize) -> u8 {
    let loss = if loss_pct.is_finite() && loss_pct >= 0.0 {
        loss_pct
    } else {
        0.0
    };
    if loss >= 4.0 {
        if data_shards <= 1 { 1 } else { 2 }
    } else if loss >= 1.2 {
        if data_shards <= 1 { 1 } else { 4 }
    } else if loss >= 0.2 || (is_wan && data_shards >= 2) {
        8
    } else {
        0
    }
}

fn xor_into(dst: &mut [u8], src: &[u8]) {
    let len = dst.len().min(src.len());
    let (dst_chunks, dst_rem) = dst[..len].as_chunks_mut::<8>();
    let (src_chunks, src_rem) = src[..len].as_chunks::<8>();
    for (d, s) in dst_chunks.iter_mut().zip(src_chunks.iter()) {
        let v = u64::from_ne_bytes(*d) ^ u64::from_ne_bytes(*s);
        *d = v.to_ne_bytes();
    }
    for (d, s) in dst_rem.iter_mut().zip(src_rem.iter()) {
        *d ^= *s;
    }
}

/// Splits a complete wire video frame (`[27B VideoFrameHeader + Annex-B payload]`)
/// into QUIC datagrams (plus optional XOR parity datagrams), each `<= max_datagram_size`.
/// Returns `None` if `max_datagram_size` is too small or the frame exceeds
/// [`MAX_VIDEO_DATAGRAM_DATA_SHARDS`] (oversized frames fall back to the resettable stream).
pub fn packetize_video_datagrams(
    frame_id: u64,
    wire_frame: &[u8],
    max_datagram_size: usize,
    loss_pct: f32,
    is_wan: bool,
) -> Option<Vec<Bytes>> {
    if wire_frame.len() < VIDEO_HEADER_LEN || wire_frame.len() > u32::MAX as usize {
        return None;
    }
    let stride = max_datagram_size
        .saturating_sub(VIDEO_DATAGRAM_HEADER_LEN)
        .min(u16::MAX as usize);
    if stride < MIN_DATAGRAM_SHARD_STRIDE {
        return None;
    }
    let data_shards = wire_frame.len().div_ceil(stride);
    if data_shards == 0 || data_shards > usize::from(MAX_VIDEO_DATAGRAM_DATA_SHARDS) {
        return None;
    }
    let fec_group_size = choose_fec_group_size(loss_pct, is_wan, data_shards);
    let data_shards_u16 = data_shards as u16;
    let total_frame_len = wire_frame.len() as u32;
    let parity_shards = if fec_group_size == 0 {
        0
    } else {
        data_shards.div_ceil(usize::from(fec_group_size))
    };

    // A singleton final group copies the exact tail. Balancing that tail
    // could cost more parity bytes than it saves across full groups.
    let g = usize::from(fec_group_size);
    let stride = if g > 1 && !(data_shards - 1).is_multiple_of(g) {
        wire_frame
            .len()
            .div_ceil(data_shards)
            .max(MIN_DATAGRAM_SHARD_STRIDE)
    } else {
        stride
    };
    let stride_u16 = stride as u16;
    let mut out = Vec::with_capacity(data_shards + parity_shards);
    // Transpose the send order, preserving every wire index and XOR group.
    // All systematic packets precede parity for deadline shedding.
    let columns = if parity_shards > 1 { g } else { 1 };
    for idx in (0..columns).flat_map(|c| (c..data_shards).step_by(columns)) {
        let chunk = &wire_frame[idx * stride..((idx + 1) * stride).min(wire_frame.len())];
        let hdr = VideoDatagramHeader {
            frame_id,
            data_shards: data_shards_u16,
            shard_index: idx as u16,
            fec_group_size,
            shard_stride: stride_u16,
            total_frame_len,
        };
        let mut pkt = BytesMut::with_capacity(VIDEO_DATAGRAM_HEADER_LEN + chunk.len());
        write_video_datagram_header(&mut pkt, &hdr);
        pkt.extend_from_slice(chunk);
        out.push(pkt.freeze());
    }

    if fec_group_size > 0 {
        for group_idx in 0..parity_shards {
            let start = group_idx * g;
            let end = ((group_idx + 1) * g).min(data_shards);
            let first_chunk =
                &wire_frame[start * stride..((start + 1) * stride).min(wire_frame.len())];
            let parity_len = first_chunk.len();
            let mut parity = vec![0u8; parity_len];
            for shard_idx in start..end {
                let s_start = shard_idx * stride;
                let s_end = (s_start + stride).min(wire_frame.len());
                xor_into(&mut parity, &wire_frame[s_start..s_end]);
            }
            let hdr = VideoDatagramHeader {
                frame_id,
                data_shards: data_shards_u16,
                shard_index: data_shards_u16 + group_idx as u16,
                fec_group_size,
                shard_stride: stride_u16,
                total_frame_len,
            };
            let mut pkt = BytesMut::with_capacity(VIDEO_DATAGRAM_HEADER_LEN + parity.len());
            write_video_datagram_header(&mut pkt, &hdr);
            pkt.extend_from_slice(&parity);
            out.push(pkt.freeze());
        }
    }

    Some(out)
}

struct PartialFrame {
    data_shards: u16,
    fec_group_size: u8,
    shard_stride: u16,
    total_frame_len: u32,
    data: Vec<Option<Vec<u8>>>,
    data_present: u16,
    recovered: bool,
    first: Option<(Instant, usize)>,
    parity: Vec<Option<Vec<u8>>>,
}

impl PartialFrame {
    fn new(hdr: &VideoDatagramHeader) -> Self {
        Self {
            data_shards: hdr.data_shards,
            fec_group_size: hdr.fec_group_size,
            shard_stride: hdr.shard_stride,
            total_frame_len: hdr.total_frame_len,
            data: vec![None; usize::from(hdr.data_shards)],
            data_present: 0,
            recovered: false,
            first: None,
            parity: vec![None; usize::from(hdr.parity_shards())],
        }
    }

    fn matches_geometry(&self, hdr: &VideoDatagramHeader) -> bool {
        self.data_shards == hdr.data_shards
            && self.fec_group_size == hdr.fec_group_size
            && self.shard_stride == hdr.shard_stride
            && self.total_frame_len == hdr.total_frame_len
    }

    fn expected_data_len(&self, index: usize) -> usize {
        if index + 1 < usize::from(self.data_shards) {
            usize::from(self.shard_stride)
        } else {
            let prev = usize::from(self.data_shards - 1) * usize::from(self.shard_stride);
            self.total_frame_len as usize - prev
        }
    }

    fn try_recover_group(&mut self, group: usize) {
        if self.fec_group_size == 0 {
            return;
        }
        let Some(Some(parity_bytes)) = self.parity.get(group) else {
            return;
        };
        let g = usize::from(self.fec_group_size);
        let start = group * g;
        let end = ((group + 1) * g).min(usize::from(self.data_shards));
        let mut missing_idx = None;
        for (offset, slot) in self.data[start..end].iter().enumerate() {
            if slot.is_none() {
                if missing_idx.is_some() {
                    // >= 2 missing shards in this group; cannot recover yet.
                    return;
                }
                missing_idx = Some(start + offset);
            }
        }
        let Some(missing) = missing_idx else {
            return;
        };
        let needed_len = self.expected_data_len(missing);
        let mut recovered = parity_bytes.clone();
        for (offset, slot) in self.data[start..end].iter().enumerate() {
            if start + offset != missing
                && let Some(present) = slot
            {
                xor_into(&mut recovered, present);
            }
        }
        recovered.truncate(needed_len);
        self.data[missing] = Some(recovered);
        self.data_present += 1;
    }

    fn assemble(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.total_frame_len as usize);
        for shard in &self.data {
            out.extend_from_slice(shard.as_deref().expect("all data shards present"));
        }
        debug_assert_eq!(out.len(), self.total_frame_len as usize);
        out
    }
}

/// Bounded reassembler for incoming [`STREAM_TYPE_VIDEO_DATAGRAM`] packets.
#[derive(Default)]
pub struct VideoDatagramAssembler {
    retired_up_to: u64,
    /// Sliding 64-frame completion mask above `retired_up_to`: bit `i` (`0..64`)
    /// marks `retired_up_to + 1 + i` as already delivered, so trailing parity
    /// shards are ignored without evicting an in-flight `frame_id - 1`.
    completed_mask: u64,
    pending: BTreeMap<u64, PartialFrame>,
    pub fec_recovered_frames: u64,
}

impl VideoDatagramAssembler {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn pending_len(&self) -> usize {
        self.pending.len()
    }

    pub fn is_pending(&self, frame_id: u64) -> bool {
        self.pending.contains_key(&frame_id)
    }

    /// Missing systematic shards after any possible local XOR recovery.
    pub fn missing_data_mask(&self, frame_id: u64) -> Option<u64> {
        let frame = self.pending.get(&frame_id)?;
        Some(frame.data.iter().enumerate().fold(0, |mask, (i, shard)| {
            mask | (u64::from(shard.is_none()) << i)
        }))
    }

    fn is_completed(&self, frame_id: u64) -> bool {
        if frame_id == 0 || frame_id <= self.retired_up_to {
            return true;
        }
        let delta = frame_id - self.retired_up_to;
        delta <= 64 && (self.completed_mask & (1u64 << (delta - 1))) != 0
    }

    fn mark_completed(&mut self, frame_id: u64) {
        self.pending.remove(&frame_id);
        if frame_id <= self.retired_up_to {
            return;
        }
        let delta = frame_id - self.retired_up_to;
        if delta > 64 {
            let shift = delta - 64;
            self.retired_up_to += shift;
            self.completed_mask = if shift >= 64 {
                0
            } else {
                self.completed_mask >> shift
            };
            let cutoff = self.retired_up_to;
            self.pending.retain(|&id, _| id > cutoff);
        }
        let bit = (frame_id - self.retired_up_to) - 1;
        self.completed_mask |= 1u64 << bit;
        let advance = self.completed_mask.trailing_ones();
        if advance > 0 {
            self.retired_up_to += u64::from(advance);
            self.completed_mask = if advance >= 64 {
                0
            } else {
                self.completed_mask >> advance
            };
            let cutoff = self.retired_up_to;
            self.pending.retain(|&id, _| id > cutoff);
        }
    }

    /// Discards all partial state for `frame_id <= up_to` (e.g. when a newer
    /// keyframe or sequential frame has already been decoded).
    pub fn retire_up_to(&mut self, up_to: u64) {
        if up_to > self.retired_up_to {
            let shift = up_to - self.retired_up_to;
            self.retired_up_to = up_to;
            self.completed_mask = if shift >= 64 {
                0
            } else {
                self.completed_mask >> shift
            };
            let advance = self.completed_mask.trailing_ones();
            if advance > 0 {
                self.retired_up_to += u64::from(advance);
                self.completed_mask = if advance >= 64 {
                    0
                } else {
                    self.completed_mask >> advance
                };
            }
            let cutoff = self.retired_up_to;
            self.pending.retain(|&id, _| id > cutoff);
        }
    }

    /// Feeds one raw QUIC datagram. Returns `Some((frame_id, complete_wire_frame))`
    /// the instant all data shards are available (directly or via 0-RTT XOR FEC).
    pub fn receive(&mut self, packet: &[u8]) -> Option<(u64, Vec<u8>)> {
        self.receive_inner(packet, None)
            .map(|(id, wire, _)| (id, wire))
    }

    /// Only use receiver-local deltas. A one-packet or XOR-recovered frame
    /// contributes counts but cannot supply a clean dispersion sample.
    pub fn receive_timed(
        &mut self,
        packet: &[u8],
        now: Instant,
    ) -> Option<(u64, Vec<u8>, VideoDelivery)> {
        self.receive_inner(packet, Some(now))
    }

    fn receive_inner(
        &mut self,
        packet: &[u8],
        now: Option<Instant>,
    ) -> Option<(u64, Vec<u8>, VideoDelivery)> {
        let (hdr, payload) = parse_video_datagram(packet).ok()?;
        if self.is_completed(hdr.frame_id) {
            return None;
        }
        // Fast path: 1-shard frame arriving directly as data shard 0.
        if hdr.data_shards == 1 && hdr.shard_index == 0 {
            self.mark_completed(hdr.frame_id);
            return Some((
                hdr.frame_id,
                payload.to_vec(),
                VideoDelivery {
                    frame_id: hdr.frame_id,
                    complete_frames: 1,
                    ..Default::default()
                },
            ));
        }

        if !self.pending.contains_key(&hdr.frame_id)
            && self.pending.len() >= MAX_PENDING_DATAGRAM_FRAMES
        {
            let oldest = *self.pending.keys().next()?;
            if hdr.frame_id < oldest {
                return None;
            }
            self.pending.remove(&oldest);
            self.retire_up_to(oldest);
        }

        let entry = self
            .pending
            .entry(hdr.frame_id)
            .or_insert_with(|| PartialFrame::new(&hdr));
        if !entry.matches_geometry(&hdr) {
            self.pending.remove(&hdr.frame_id);
            return None;
        }

        if entry.data_present == 0 && !hdr.is_parity() {
            entry.first = now.map(|t| (t, packet.len()));
        }
        let used_fec = if hdr.shard_index < hdr.data_shards {
            let idx = usize::from(hdr.shard_index);
            if entry.data[idx].is_some() {
                return None;
            }
            entry.data[idx] = Some(payload.to_vec());
            entry.data_present += 1;
            let before = entry.data_present;
            if hdr.fec_group_size > 0 {
                let group = idx / usize::from(hdr.fec_group_size);
                entry.try_recover_group(group);
            }
            entry.data_present > before
        } else {
            let group = usize::from(hdr.shard_index - hdr.data_shards);
            if entry.parity.get(group)?.is_some() {
                return None;
            }
            entry.parity[group] = Some(payload.to_vec());
            let before = entry.data_present;
            entry.try_recover_group(group);
            entry.data_present > before
        };

        entry.recovered |= used_fec;
        if entry.data_present == entry.data_shards {
            if entry.recovered {
                self.fec_recovered_frames = self.fec_recovered_frames.saturating_add(1);
            }
            let partial = self.pending.remove(&hdr.frame_id)?;
            let mut sample = VideoDelivery {
                frame_id: hdr.frame_id,
                complete_frames: 1,
                recovered_frames: u16::from(partial.recovered),
                ..Default::default()
            };
            if !partial.recovered
                && hdr.data_shards >= 4
                && let (Some((first, first_bytes)), Some(now)) = (partial.first, now)
            {
                let us = now.saturating_duration_since(first).as_micros();
                if (1500..=200_000).contains(&us) {
                    sample.bytes_after_first = hdr.total_frame_len
                        + u32::from(hdr.data_shards) * VIDEO_DATAGRAM_HEADER_LEN as u32
                        - first_bytes as u32;
                    sample.span_us = us as u32;
                }
            }
            let assembled = partial.assemble();
            self.mark_completed(hdr.frame_id);
            return Some((hdr.frame_id, assembled, sample));
        }
        None
    }
}

impl VideoDelivery {
    /// Keep the longest packet train (by bytes), accumulating all frame counts.
    pub fn record(&mut self, sample: Self) {
        if self.frame_id == 0 || sample.bytes_after_first > self.bytes_after_first {
            self.frame_id = sample.frame_id;
            self.span_us = sample.span_us;
            self.bytes_after_first = sample.bytes_after_first;
        }
        self.complete_frames = self.complete_frames.saturating_add(sample.complete_frames);
        self.recovered_frames = self
            .recovered_frames
            .saturating_add(sample.recovered_frames);
        self.gaps = self.gaps.saturating_add(sample.gaps);
    }
}

#[cfg(test)]
mod tests;
