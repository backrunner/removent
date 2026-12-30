use crate::tcp_mux::{
    StreamClosed, TCP_MAX_DATAGRAM_SIZE, TcpMuxConnection, TcpMuxRecvStream, TcpMuxSendStream,
};
use bytes::Bytes;
use quinn::Connection;
use std::io;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

/// Underlying carrier type of an [`super::RvpConnection`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransportKind {
    Quic,
    Tcp,
}

/// Unified send stream backed by either QUIC (`quinn::SendStream`) or native
/// mutual-TLS 1.3 TCP multiplexing (`TcpMuxSendStream`).
#[derive(Debug)]
pub enum RvpSendStream {
    Quic(quinn::SendStream),
    Tcp(TcpMuxSendStream),
}

impl RvpSendStream {
    pub fn set_priority(&self, priority: i32) -> std::result::Result<(), StreamClosed> {
        match self {
            Self::Quic(s) => s.set_priority(priority).map_err(|_| StreamClosed),
            Self::Tcp(s) => s.set_priority(priority),
        }
    }

    pub async fn write_all(&mut self, buf: &[u8]) -> std::result::Result<(), quinn::WriteError> {
        match self {
            Self::Quic(s) => s.write_all(buf).await,
            Self::Tcp(s) => s.write_all(buf).await,
        }
    }

    pub fn finish(&mut self) -> std::result::Result<(), StreamClosed> {
        match self {
            Self::Quic(s) => s.finish().map_err(|_| StreamClosed),
            Self::Tcp(s) => s.finish(),
        }
    }

    pub fn reset(&mut self, error_code: quinn::VarInt) -> std::result::Result<(), StreamClosed> {
        match self {
            Self::Quic(s) => s.reset(error_code).map_err(|_| StreamClosed),
            Self::Tcp(s) => s.reset(error_code),
        }
    }

    pub async fn stopped(&self) -> std::result::Result<Option<quinn::VarInt>, quinn::StoppedError> {
        match self {
            Self::Quic(s) => s.stopped().await,
            Self::Tcp(s) => s.stopped().await,
        }
    }
}

impl AsyncWrite for RvpSendStream {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        match self.get_mut() {
            Self::Quic(s) => AsyncWrite::poll_write(Pin::new(s), cx, buf),
            Self::Tcp(s) => AsyncWrite::poll_write(Pin::new(s), cx, buf),
        }
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        match self.get_mut() {
            Self::Quic(s) => AsyncWrite::poll_flush(Pin::new(s), cx),
            Self::Tcp(s) => AsyncWrite::poll_flush(Pin::new(s), cx),
        }
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        match self.get_mut() {
            Self::Quic(s) => AsyncWrite::poll_shutdown(Pin::new(s), cx),
            Self::Tcp(s) => AsyncWrite::poll_shutdown(Pin::new(s), cx),
        }
    }
}

/// Unified receive stream backed by either QUIC (`quinn::RecvStream`) or native
/// mutual-TLS 1.3 TCP multiplexing (`TcpMuxRecvStream`).
#[derive(Debug)]
pub enum RvpRecvStream {
    Quic(quinn::RecvStream),
    Tcp(TcpMuxRecvStream),
}

impl RvpRecvStream {
    pub async fn read(
        &mut self,
        buf: &mut [u8],
    ) -> std::result::Result<Option<usize>, quinn::ReadError> {
        match self {
            Self::Quic(s) => s.read(buf).await,
            Self::Tcp(s) => s.read(buf).await,
        }
    }

    pub async fn read_exact(
        &mut self,
        buf: &mut [u8],
    ) -> std::result::Result<(), quinn::ReadExactError> {
        match self {
            Self::Quic(s) => s.read_exact(buf).await,
            Self::Tcp(s) => s.read_exact(buf).await,
        }
    }

    pub async fn read_to_end(
        &mut self,
        size_limit: usize,
    ) -> std::result::Result<Vec<u8>, quinn::ReadToEndError> {
        match self {
            Self::Quic(s) => s.read_to_end(size_limit).await,
            Self::Tcp(s) => s.read_to_end(size_limit).await,
        }
    }

    pub fn stop(&mut self, error_code: quinn::VarInt) -> std::result::Result<(), StreamClosed> {
        match self {
            Self::Quic(s) => s.stop(error_code).map_err(|_| StreamClosed),
            Self::Tcp(s) => s.stop(error_code),
        }
    }
}

impl AsyncRead for RvpRecvStream {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        match self.get_mut() {
            Self::Quic(s) => AsyncRead::poll_read(Pin::new(s), cx, buf),
            Self::Tcp(s) => AsyncRead::poll_read(Pin::new(s), cx, buf),
        }
    }
}

/// Unified underlying transport handle supporting both QUIC and TLS-1.3-over-TCP.
#[derive(Debug, Clone)]
pub enum RvpInner {
    Quic(Connection),
    Tcp(Arc<TcpMuxConnection>),
}

impl RvpInner {
    pub fn is_tcp(&self) -> bool {
        matches!(self, Self::Tcp(_))
    }

    pub fn transport_kind(&self) -> TransportKind {
        match self {
            Self::Quic(_) => TransportKind::Quic,
            Self::Tcp(_) => TransportKind::Tcp,
        }
    }

    pub async fn open_bi(
        &self,
    ) -> std::result::Result<(RvpSendStream, RvpRecvStream), quinn::ConnectionError> {
        match self {
            Self::Quic(c) => {
                let (s, r) = c.open_bi().await?;
                Ok((RvpSendStream::Quic(s), RvpRecvStream::Quic(r)))
            }
            Self::Tcp(c) => {
                let (s, r) = c.open_bi().await?;
                Ok((RvpSendStream::Tcp(s), RvpRecvStream::Tcp(r)))
            }
        }
    }

    pub async fn accept_bi(
        &self,
    ) -> std::result::Result<(RvpSendStream, RvpRecvStream), quinn::ConnectionError> {
        match self {
            Self::Quic(c) => {
                let (s, r) = c.accept_bi().await?;
                Ok((RvpSendStream::Quic(s), RvpRecvStream::Quic(r)))
            }
            Self::Tcp(c) => {
                let (s, r) = c.accept_bi().await?;
                Ok((RvpSendStream::Tcp(s), RvpRecvStream::Tcp(r)))
            }
        }
    }

    pub async fn open_uni(&self) -> std::result::Result<RvpSendStream, quinn::ConnectionError> {
        match self {
            Self::Quic(c) => c.open_uni().await.map(RvpSendStream::Quic),
            Self::Tcp(c) => c.open_uni().await.map(RvpSendStream::Tcp),
        }
    }

    pub async fn accept_uni(&self) -> std::result::Result<RvpRecvStream, quinn::ConnectionError> {
        match self {
            Self::Quic(c) => c.accept_uni().await.map(RvpRecvStream::Quic),
            Self::Tcp(c) => c.accept_uni().await.map(RvpRecvStream::Tcp),
        }
    }

    /// Estimate locally queued bytes, excluding packets already in flight.
    pub fn queued_media_bytes(&self) -> usize {
        match self {
            Self::Quic(c) => crate::transport::DATAGRAM_SEND_CAPACITY
                .saturating_sub(c.datagram_send_buffer_space()),
            Self::Tcp(c) => c.queued_media_bytes(),
        }
    }

    pub fn max_datagram_size(&self) -> Option<usize> {
        match self {
            Self::Quic(c) => c.max_datagram_size(),
            Self::Tcp(_) => Some(TCP_MAX_DATAGRAM_SIZE),
        }
    }

    pub fn send_datagram(&self, data: Bytes) -> std::result::Result<(), quinn::SendDatagramError> {
        match self {
            Self::Quic(c) => c.send_datagram(data),
            Self::Tcp(c) => c.send_datagram(data),
        }
    }

    pub async fn send_datagram_wait(
        &self,
        data: Bytes,
    ) -> std::result::Result<(), quinn::SendDatagramError> {
        match self {
            Self::Quic(c) => c.send_datagram_wait(data).await,
            Self::Tcp(c) => c.send_datagram_wait(data).await,
        }
    }

    pub async fn read_datagram(&self) -> std::result::Result<Bytes, quinn::ConnectionError> {
        match self {
            Self::Quic(c) => c.read_datagram().await,
            Self::Tcp(c) => c.read_datagram().await,
        }
    }

    pub fn close(&self, error_code: quinn::VarInt, reason: &[u8]) {
        match self {
            Self::Quic(c) => c.close(error_code, reason),
            Self::Tcp(c) => c.close(error_code, reason),
        }
    }

    pub async fn closed(&self) -> quinn::ConnectionError {
        match self {
            Self::Quic(c) => c.closed().await,
            Self::Tcp(c) => c.closed().await,
        }
    }

    pub fn close_reason(&self) -> Option<quinn::ConnectionError> {
        match self {
            Self::Quic(c) => c.close_reason(),
            Self::Tcp(c) => c.close_reason(),
        }
    }

    /// Confirmed wire delivery over the last four complete 25 ms intervals.
    pub fn recent_ack_kbps(&self) -> Option<u32> {
        match self {
            Self::Quic(c) => crate::ack_rate::recent_kbps(c),
            Self::Tcp(_) => None,
        }
    }

    pub fn stats(&self) -> quinn::ConnectionStats {
        match self {
            Self::Quic(c) => c.stats(),
            Self::Tcp(c) => c.stats(),
        }
    }

    pub fn rtt(&self) -> Duration {
        match self {
            Self::Quic(c) => c.rtt(),
            Self::Tcp(c) => c.rtt(),
        }
    }

    pub fn set_send_window(&self, window: u64) {
        match self {
            Self::Quic(c) => c.set_send_window(window),
            Self::Tcp(c) => c.set_send_window(window),
        }
    }

    pub fn peer_identity(&self) -> Option<Box<dyn std::any::Any>> {
        match self {
            Self::Quic(c) => c.peer_identity(),
            Self::Tcp(c) => c.peer_identity(),
        }
    }
}
