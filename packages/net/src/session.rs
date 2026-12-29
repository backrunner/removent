//! Session connection wrappers: unified QUIC / TLS-1.3-TCP streams, control/pairing codecs, and RVP handshake.

mod streams;

pub use streams::{RvpInner, RvpRecvStream, RvpSendStream, TransportKind};

use crate::error::{NetError, Result};
use crate::pairing::PairingMsg;
use crate::tcp_mux::TcpMuxConnection;
use bytes::{BufMut, BytesMut};
use quinn::Connection;
use removent_proto::{
    ControlDecodeOutcome, ControlMsg, ErrorCode, HandshakeClient, HandshakeServer, MAGIC,
    MAX_CONTROL_MSG_LEN, PROTO_VERSION, PROTOCOL_NAME, decode_control, encode_control,
    negotiate_proto_version,
};
use std::sync::Arc;
use std::time::Duration;
use tokio_util::codec::{Decoder, Encoder, Framed};

/// Client-side handshake timeout: the HandshakeServer reply must arrive within this
/// window. A busy host never accepts the control stream, and without a deadline the
/// QUIC/TCP keepalive keeps the connection idle timeout from ever firing.
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(12);

/// Server-side accept timeout: bounds "accept the control stream + read the Hello".
const SERVER_ACCEPT_TIMEOUT: Duration = Duration::from_secs(10);

pub type ControlSink = Framed<RvpSendStream, ControlCodec>;
pub type ControlSource = Framed<RvpRecvStream, ControlCodec>;
pub type PairSink = Framed<RvpSendStream, PairCodec>;
pub type PairSource = Framed<RvpRecvStream, PairCodec>;

/// A live transport can keep acknowledging keepalives while its application
/// never consumes control bytes. Bound writes separately from idle time.
/// On error the caller must end the stream: a timed-out send may be partial.
pub async fn send_control(sink: &mut ControlSink, msg: ControlMsg) -> Result<()> {
    use futures::SinkExt;
    tokio::time::timeout(Duration::from_secs(10), sink.send(msg))
        .await
        .map_err(|_| NetError::Timeout)?
}

/// Keep retransmission / mux chunks in small allocations so high-priority control
/// bytes interleave cleanly even during 4K keyframes.
pub async fn write_media(stream: &mut RvpSendStream, wire: &[u8]) -> Result<()> {
    for (idx, chunk) in wire.chunks(4096).enumerate() {
        stream.write_all(chunk).await.map_err(write_err)?;
        if idx % 4 == 3 {
            tokio::task::yield_now().await;
        }
    }
    Ok(())
}

/// Control-stream item: a normal message or a skipped unknown variant (protocol.md §8).
#[derive(Debug, PartialEq)]
pub enum ControlItem {
    Msg(Box<ControlMsg>),
    Skipped,
}

#[derive(Debug, Default)]
pub struct ControlCodec;

impl Encoder<ControlMsg> for ControlCodec {
    type Error = NetError;
    fn encode(&mut self, item: ControlMsg, dst: &mut BytesMut) -> Result<()> {
        let wire = encode_control(&item).map_err(|e| NetError::Framing(e.to_string()))?;
        dst.put_slice(&wire);
        Ok(())
    }
}

impl Decoder for ControlCodec {
    type Item = ControlItem;
    type Error = NetError;
    fn decode(&mut self, src: &mut BytesMut) -> Result<Option<ControlItem>> {
        if src.len() < 4 {
            return Ok(None);
        }
        let body_len = u32::from_be_bytes([src[0], src[1], src[2], src[3]]) as usize;
        if body_len as u32 > MAX_CONTROL_MSG_LEN {
            return Err(NetError::Framing(format!(
                "control msg too large: {body_len}"
            )));
        }
        let total = 4 + body_len;
        if src.len() < total {
            src.reserve(total - src.len());
            return Ok(None);
        }
        let frame = src.split_to(total).freeze();
        match decode_control(&frame) {
            Ok((ControlDecodeOutcome::Msg(m), _)) => Ok(Some(ControlItem::Msg(m))),
            Ok((ControlDecodeOutcome::Skipped(_), _)) => Ok(Some(ControlItem::Skipped)),
            Err(e) => Err(NetError::Framing(e.to_string())),
        }
    }
}

#[derive(Debug, Default)]
pub struct PairCodec;

const MAX_PAIRING_MSG_LEN: usize = 4096;

impl Encoder<PairingMsg> for PairCodec {
    type Error = NetError;
    fn encode(&mut self, item: PairingMsg, dst: &mut BytesMut) -> Result<()> {
        let body = postcard::to_allocvec(&item).map_err(|e| NetError::Framing(e.to_string()))?;
        if body.len() > MAX_PAIRING_MSG_LEN {
            return Err(NetError::Framing("pairing msg too large".into()));
        }
        dst.put_u32(body.len() as u32);
        dst.put_slice(&body);
        Ok(())
    }
}

impl Decoder for PairCodec {
    type Item = PairingMsg;
    type Error = NetError;
    fn decode(&mut self, src: &mut BytesMut) -> Result<Option<PairingMsg>> {
        if src.len() < 4 {
            return Ok(None);
        }
        let body_len = u32::from_be_bytes([src[0], src[1], src[2], src[3]]) as usize;
        if body_len > MAX_PAIRING_MSG_LEN {
            return Err(NetError::Framing("pairing msg too large".into()));
        }
        let total = 4 + body_len;
        if src.len() < total {
            src.reserve(total - src.len());
            return Ok(None);
        }
        let frame = src.split_to(total).freeze();
        postcard::from_bytes(&frame[4..])
            .map(Some)
            .map_err(|e| NetError::Framing(e.to_string()))
    }
}

/// Pre-accepted control stream and parsed [`HandshakeClient`], allowing the host
/// runner to inspect `resume_token` before deciding between session preemption
/// and immediate `Busy` rejection without opening a second stream.
pub struct PreReadHandshake {
    pub hello: HandshakeClient,
    pub send: RvpSendStream,
    pub recv: RvpRecvStream,
}

/// Encode `HandshakeServer` and any trailing `ControlMsg` frames into a single
/// contiguous buffer and send them in one stream write (zero split flights).
pub async fn reply_handshake_with_frames(
    mut send: RvpSendStream,
    recv: RvpRecvStream,
    mut ack: HandshakeServer,
    trailing: &[ControlMsg],
) -> Result<(ControlSink, ControlSource)> {
    ack.proto_version = PROTO_VERSION;
    let body = postcard::to_allocvec(&ack).map_err(|e| NetError::Framing(e.to_string()))?;
    let mut encoded_trailing = Vec::with_capacity(trailing.len());
    let mut total_len = 4 + body.len();
    for msg in trailing {
        let frame = encode_control(msg).map_err(|e| NetError::Framing(e.to_string()))?;
        total_len += frame.len();
        encoded_trailing.push(frame);
    }
    let mut wire = Vec::with_capacity(total_len);
    wire.extend_from_slice(&(body.len() as u32).to_be_bytes());
    wire.extend_from_slice(&body);
    for frame in &encoded_trailing {
        wire.extend_from_slice(frame);
    }
    send.write_all(&wire).await.map_err(write_err)?;
    flush_if_needed(&mut send).await?;
    Ok((
        Framed::new(send, ControlCodec),
        Framed::new(recv, ControlCodec),
    ))
}

/// RVP connection: unified wrapper over QUIC or native mutual-TLS 1.3 TCP multiplexing.
#[derive(Debug, Clone)]
pub struct RvpConnection {
    inner: RvpInner,
}

impl RvpConnection {
    pub fn new(conn: Connection) -> Self {
        Self {
            inner: RvpInner::Quic(conn),
        }
    }

    pub fn from_tcp(mux: Arc<TcpMuxConnection>) -> Self {
        Self {
            inner: RvpInner::Tcp(mux),
        }
    }

    pub fn inner(&self) -> &RvpInner {
        &self.inner
    }

    pub fn is_tcp(&self) -> bool {
        self.inner.is_tcp()
    }

    pub fn transport_kind(&self) -> TransportKind {
        self.inner.transport_kind()
    }

    /// Peer certificate fingerprint of this connection (SHA-256 of end-entity DER).
    pub fn peer_fingerprint(&self) -> Option<[u8; 32]> {
        use sha2::Digest;
        let chain = self
            .inner
            .peer_identity()?
            .downcast::<Vec<rustls::pki_types::CertificateDer<'static>>>()
            .ok()?;
        let end_entity = chain.first()?;
        Some(sha2::Sha256::digest(end_entity.as_ref()).into())
    }

    pub fn rtt_estimate(&self) -> f32 {
        self.inner.rtt().as_secs_f32() * 1000.0
    }

    /// Client side: open the control bidi stream (stream id 0) and complete the handshake.
    pub async fn connect_handshake(
        &self,
        hello: HandshakeClient,
    ) -> Result<(HandshakeServer, ControlSink, ControlSource)> {
        self.connect_handshake_with_timeout(hello, HANDSHAKE_TIMEOUT)
            .await
    }

    /// Client side handshake with an explicit reply deadline.
    pub async fn connect_handshake_with_timeout(
        &self,
        hello: HandshakeClient,
        reply_timeout: Duration,
    ) -> Result<(HandshakeServer, ControlSink, ControlSource)> {
        let (mut send, mut recv) = self.inner.open_bi().await?;
        let _ = send.set_priority(crate::control_writer::CONTROL_PRIORITY);

        let body = postcard::to_allocvec(&hello).map_err(|e| NetError::Framing(e.to_string()))?;
        let mut wire = Vec::with_capacity(8 + body.len());
        wire.extend_from_slice(&MAGIC);
        wire.extend_from_slice(&(body.len() as u32).to_be_bytes());
        wire.extend_from_slice(&body);
        send.write_all(&wire).await.map_err(write_err)?;
        flush_if_needed(&mut send).await?;

        let ack = tokio::time::timeout(
            reply_timeout,
            read_postcard_prefixed::<HandshakeServer>(&mut recv),
        )
        .await
        .map_err(|_| NetError::Timeout)??;
        negotiate_proto_version(PROTO_VERSION, ack.proto_version).map_err(|_| {
            NetError::VersionMismatch {
                local: PROTO_VERSION,
                remote: ack.proto_version,
            }
        })?;
        Ok((
            ack,
            Framed::new(send, ControlCodec),
            Framed::new(recv, ControlCodec),
        ))
    }

    /// Server side: accept the control stream and read/validate [`HandshakeClient`]
    /// without sending [`HandshakeServer`] yet.
    pub async fn read_client_hello(&self) -> Result<PreReadHandshake> {
        let (mut send, recv, hello) =
            tokio::time::timeout(SERVER_ACCEPT_TIMEOUT, self.accept_control_and_hello())
                .await
                .map_err(|_| NetError::Timeout)??;
        if negotiate_proto_version(PROTO_VERSION, hello.proto_version).is_err() {
            if let Ok(wire) = encode_control(&ControlMsg::Error {
                code: ErrorCode::VersionMismatch,
            }) {
                let _ = send.write_all(&wire).await;
            }
            return Err(NetError::VersionMismatch {
                local: PROTO_VERSION,
                remote: hello.proto_version,
            });
        }
        Ok(PreReadHandshake { hello, send, recv })
    }

    /// Server side: accept the control stream, read the Hello, send the reply.
    pub async fn accept_handshake(
        &self,
        ack: impl FnOnce(&HandshakeClient) -> HandshakeServer,
    ) -> Result<(HandshakeClient, ControlSink, ControlSource)> {
        let PreReadHandshake { hello, send, recv } = self.read_client_hello().await?;
        let reply = ack(&hello);
        let (sink, source) = reply_handshake_with_frames(send, recv, reply, &[]).await?;
        Ok((hello, sink, source))
    }

    async fn accept_control_and_hello(
        &self,
    ) -> Result<(RvpSendStream, RvpRecvStream, HandshakeClient)> {
        let (send, mut recv) = self.inner.accept_bi().await?;
        let _ = send.set_priority(crate::control_writer::CONTROL_PRIORITY);

        let mut head = [0u8; 8];
        recv.read_exact(&mut head).await.map_err(read_err)?;
        if head[..4] != MAGIC {
            return Err(NetError::Handshake(format!(
                "bad magic, expected {PROTOCOL_NAME}"
            )));
        }
        let body_len = u32::from_be_bytes([head[4], head[5], head[6], head[7]]) as usize;
        if body_len > (1 << 20) {
            return Err(NetError::Handshake("hello too large".into()));
        }
        let mut buf = vec![0u8; body_len];
        recv.read_exact(&mut buf).await.map_err(read_err)?;
        let hello: HandshakeClient = match postcard::from_bytes(&buf) {
            Ok(h) => h,
            Err(e) => {
                return Err(NetError::Handshake(e.to_string()));
            }
        };
        Ok((send, recv, hello))
    }

    /// Pairing-specific bidi stream.
    pub async fn open_pairing(&self) -> Result<(PairSink, PairSource)> {
        let (send, recv) = self.inner.open_bi().await?;
        Ok((Framed::new(send, PairCodec), Framed::new(recv, PairCodec)))
    }

    pub async fn accept_pairing(&self) -> Result<(PairSink, PairSource)> {
        let (send, recv) = self.inner.accept_bi().await?;
        Ok((Framed::new(send, PairCodec), Framed::new(recv, PairCodec)))
    }

    /// Open a media uni-stream (sending).
    pub async fn open_media_stream(&self) -> Result<RvpSendStream> {
        let stream = self.inner.open_uni().await?;
        let _ = stream.set_priority(crate::control_writer::MEDIA_PRIORITY);
        Ok(stream)
    }

    /// Accept a media uni-stream (receiving).
    pub async fn accept_media_stream(&self) -> Result<RvpRecvStream> {
        Ok(self.inner.accept_uni().await?)
    }
}

fn write_err(e: quinn::WriteError) -> NetError {
    match e {
        quinn::WriteError::ConnectionLost(ce) => NetError::Quinn(ce),
        quinn::WriteError::Stopped(_) => NetError::Io(std::io::Error::new(
            std::io::ErrorKind::BrokenPipe,
            "stream stopped",
        )),
        quinn::WriteError::ClosedStream | quinn::WriteError::ZeroRttRejected => NetError::Io(
            std::io::Error::new(std::io::ErrorKind::BrokenPipe, "stream unavailable"),
        ),
    }
}

fn read_err(e: quinn::ReadExactError) -> NetError {
    match e {
        quinn::ReadExactError::FinishedEarly(_) => NetError::Io(std::io::Error::new(
            std::io::ErrorKind::UnexpectedEof,
            "stream finished",
        )),
        quinn::ReadExactError::ReadError(re) => match re {
            quinn::ReadError::ConnectionLost(ce) => NetError::Quinn(ce),
            quinn::ReadError::Reset(code) => NetError::Io(std::io::Error::new(
                std::io::ErrorKind::ConnectionReset,
                format!("stream reset ({code})"),
            )),
            other => NetError::Io(std::io::Error::other(other.to_string())),
        },
    }
}

async fn flush_if_needed(_send: &mut RvpSendStream) -> Result<()> {
    Ok(())
}

async fn read_postcard_prefixed<T: serde::de::DeserializeOwned>(
    recv: &mut RvpRecvStream,
) -> Result<T> {
    let mut head = [0u8; 4];
    recv.read_exact(&mut head).await.map_err(read_err)?;
    let body_len = u32::from_be_bytes(head) as usize;
    if body_len > (1 << 20) {
        return Err(NetError::Handshake("handshake frame too large".into()));
    }
    let mut buf = vec![0u8; body_len];
    recv.read_exact(&mut buf).await.map_err(read_err)?;
    postcard::from_bytes(&buf).map_err(|e| NetError::Handshake(e.to_string()))
}

#[cfg(test)]
mod pairing_codec_security_tests {
    use super::*;
    #[test]
    fn oversized_frames_are_rejected_before_body_allocation() {
        let mut codec = PairCodec;
        let mut frame =
            bytes::BytesMut::from(&((MAX_PAIRING_MSG_LEN + 1) as u32).to_be_bytes()[..]);
        assert!(codec.decode(&mut frame).is_err());
        let mut frame = bytes::BytesMut::new();
        assert!(
            codec
                .encode(
                    PairingMsg::AuthVerify {
                        proofs: vec![crate::pairing::PairingProof {
                            msg_c: vec![0; MAX_PAIRING_MSG_LEN + 1],
                            confirm_c: [0; 32],
                            vk_c: [0; 32],
                            sig_c: vec![]
                        }],
                    },
                    &mut frame
                )
                .is_err()
        );
        assert!(frame.is_empty());
    }
}
