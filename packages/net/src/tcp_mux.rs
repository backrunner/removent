//! Native mutual-TLS 1.3 stream & real-time datagram multiplexer over TCP.
//!
//! Provides an `RvpConnection` backend over `TCP_NODELAY` + TLS 1.3 without
//! tunneling QUIC-over-TCP (eliminating double congestion control, nested PTO
//! retransmission storms, and double AEAD encryption).
//!
//! Wire frame layout (9-byte header):
//!   `[u8 tag][u32 id_or_code BE][u32 payload_len BE][payload]`
//! - High-priority control/pairing/ping/pong frames preempt bulk video chunks
//!   between 16 KiB boundaries.
//! - Media streams and real-time datagrams share a dynamically bounded send
//!   window (`set_send_window`) so TCP socket congestion surfaces immediately
//!   as `write_backpressure` and stale delta frames are shed before entering
//!   the kernel TCP send buffer.

mod io;
mod streams;

pub use streams::{TcpMuxRecvStream, TcpMuxSendStream};

use bytes::Bytes;
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::task::Waker;
use std::time::{Duration, Instant};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::{Notify, mpsc};

pub(super) const TAG_STREAM_OPEN: u8 = 0x01;
pub(super) const TAG_STREAM_DATA: u8 = 0x02;
pub(super) const TAG_STREAM_FIN: u8 = 0x03;
pub(super) const TAG_STREAM_RESET: u8 = 0x04;
pub(super) const TAG_STREAM_STOP: u8 = 0x05;
pub(super) const TAG_DATAGRAM: u8 = 0x06;
pub(super) const TAG_PING: u8 = 0x07;
pub(super) const TAG_PONG: u8 = 0x08;
pub(super) const TAG_CLOSE: u8 = 0x09;

pub(super) const HEADER_LEN: usize = 9;
/// Maximum payload per multiplexed frame so high-priority control frames can
/// interleave between 16 KiB chunks of large keyframes with sub-millisecond latency.
pub(super) const MAX_CHUNK_LEN: usize = 16 * 1024;
/// Maximum frame length accepted off the wire (guards against malformed headers).
pub(super) const MAX_FRAME_LEN: usize = 64 * 1024;
/// Advertised datagram payload MTU over TCP mux (matches inner QUIC shard sizing).
pub const TCP_MAX_DATAGRAM_SIZE: usize = 1300;

/// Error returned when operating on a send or receive stream that is already closed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("stream already closed")]
pub struct StreamClosed;

pub(super) const KEEPALIVE_INTERVAL: Duration = Duration::from_millis(1500);
pub(super) const IDLE_TIMEOUT: Duration = Duration::from_secs(10);
pub(super) const CLOSE_DRAIN_TIMEOUT: Duration = Duration::from_millis(250);
const INITIAL_SEND_WINDOW: u64 = 512 * 1024;

#[derive(Debug)]
pub(super) struct OutFrame {
    pub(super) tag: u8,
    pub(super) id: u32,
    pub(super) payload: Bytes,
    /// Media budget bytes accounted to `queued_media_bytes` until flushed.
    pub(super) accounted_media_bytes: usize,
}

#[derive(Debug)]
pub(super) enum RecvEvent {
    Data(Bytes),
    Fin,
    Reset(u32),
    ConnectionLost(quinn::ConnectionError),
}

pub(super) struct RecvShared {
    pub(super) queue: VecDeque<RecvEvent>,
    pub(super) waker: Option<Waker>,
    pub(super) terminal: bool,
    pub(super) stopped_by_local: bool,
}

pub(super) struct SendShared {
    pub(super) priority: AtomicI32,
    pub(super) closed: AtomicBool,
    pub(super) stop_code: Mutex<Option<u32>>,
    pub(super) stop_notify: Notify,
    pub(super) write_wakers: Mutex<Vec<Waker>>,
}

pub(super) type PendingBi = (u32, Arc<SendShared>, Arc<Mutex<RecvShared>>);
pub(super) type PendingUni = (u32, Arc<Mutex<RecvShared>>);

/// Internal shared multiplexer state. Background reader/writer tasks and
/// pending-accept queues hold only `Arc<TcpMuxCore>` (never `Arc<TcpMuxConnection>`),
/// preventing reference cycles so dropping all external connection/stream handles
/// tears down the socket deterministically.
pub(super) struct TcpMuxCore {
    pub(super) is_server: bool,
    pub(super) next_bi_index: AtomicU64,
    pub(super) next_uni_index: AtomicU64,
    pub(super) peer_certs: Vec<rustls::pki_types::CertificateDer<'static>>,
    pub(super) ctrl_tx: mpsc::Sender<OutFrame>,
    pub(super) media_tx: mpsc::Sender<OutFrame>,
    pub(super) dgram_tx: mpsc::Sender<OutFrame>,
    pub(super) accept_bi_rx: tokio::sync::Mutex<mpsc::Receiver<PendingBi>>,
    pub(super) accept_uni_rx: tokio::sync::Mutex<mpsc::Receiver<PendingUni>>,
    pub(super) dgram_rx: tokio::sync::Mutex<mpsc::Receiver<Bytes>>,
    pub(super) streams_rx: Mutex<HashMap<u32, Arc<Mutex<RecvShared>>>>,
    pub(super) streams_tx: Mutex<HashMap<u32, Arc<SendShared>>>,
    pub(super) queued_media_bytes: AtomicUsize,
    pub(super) media_send_window: AtomicU64,
    pub(super) media_space_notify: Notify,
    pub(super) close_reason: Mutex<Option<quinn::ConnectionError>>,
    pub(super) closed_notify: Notify,
    pub(super) epoch: Instant,
    pub(super) smoothed_rtt_us: AtomicU64,
    pub(super) min_rtt_us: AtomicU64,
    pub(super) tx_frames: AtomicU64,
    pub(super) rx_frames: AtomicU64,
    pub(super) tx_bytes: AtomicU64,
    pub(super) rx_bytes: AtomicU64,
}

pub struct TcpMuxConnection {
    pub(super) core: Arc<TcpMuxCore>,
}

impl std::fmt::Debug for TcpMuxConnection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TcpMuxConnection")
            .field("is_server", &self.core.is_server)
            .finish()
    }
}

impl Drop for TcpMuxConnection {
    fn drop(&mut self) {
        if self.core.close_reason().is_none() {
            self.core.close(quinn::VarInt::from_u32(0), b"dropped");
        }
    }
}

impl TcpMuxCore {
    pub(super) fn now_us(&self) -> u64 {
        (self.epoch.elapsed().as_micros() as u64).max(1)
    }

    pub(super) fn enqueue_ping(&self, seq: u32) {
        let payload = Bytes::copy_from_slice(&self.now_us().to_be_bytes());
        let _ = self.ctrl_tx.try_send(OutFrame {
            tag: TAG_PING,
            id: seq,
            payload,
            accounted_media_bytes: 0,
        });
    }

    pub(super) fn close_reason(&self) -> Option<quinn::ConnectionError> {
        self.close_reason.lock().unwrap().clone()
    }

    pub(super) fn close(&self, error_code: quinn::VarInt, reason: &[u8]) {
        let code = u64::from(error_code).min(u64::from(u32::MAX)) as u32;
        let _ = self.ctrl_tx.try_send(OutFrame {
            tag: TAG_CLOSE,
            id: code,
            payload: Bytes::copy_from_slice(&reason[..reason.len().min(256)]),
            accounted_media_bytes: 0,
        });
        self.set_terminal_error(quinn::ConnectionError::LocallyClosed);
    }

    pub(super) fn set_terminal_error(&self, err: quinn::ConnectionError) {
        {
            let mut reason = self.close_reason.lock().unwrap();
            if reason.is_some() {
                return;
            }
            *reason = Some(err.clone());
        }
        self.closed_notify.notify_waiters();
        self.media_space_notify.notify_waiters();

        // Wake all active receive streams.
        let rx_streams: Vec<_> = self
            .streams_rx
            .lock()
            .unwrap()
            .drain()
            .map(|(_, s)| s)
            .collect();
        for rx in rx_streams {
            let mut g = rx.lock().unwrap();
            if !g.terminal {
                g.terminal = true;
                g.queue.push_back(RecvEvent::ConnectionLost(err.clone()));
            }
            if let Some(w) = g.waker.take() {
                w.wake();
            }
        }

        // Wake all active send streams.
        let tx_streams: Vec<_> = self
            .streams_tx
            .lock()
            .unwrap()
            .drain()
            .map(|(_, s)| s)
            .collect();
        for tx in tx_streams {
            tx.closed.store(true, Ordering::Release);
            tx.stop_notify.notify_waiters();
            for w in tx.write_wakers.lock().unwrap().drain(..) {
                w.wake();
            }
        }
    }

    pub(super) fn wake_all_media_writers(&self) {
        self.media_space_notify.notify_waiters();
        let streams: Vec<_> = self.streams_tx.lock().unwrap().values().cloned().collect();
        for tx in streams {
            let mut wakers = tx.write_wakers.lock().unwrap();
            for w in wakers.drain(..) {
                w.wake();
            }
        }
    }

    pub(super) fn release_media_bytes(&self, bytes: usize) {
        if bytes > 0 {
            self.queued_media_bytes.fetch_sub(bytes, Ordering::AcqRel);
            self.wake_all_media_writers();
        }
    }
}

impl TcpMuxConnection {
    pub fn new<S>(
        stream: S,
        is_server: bool,
        peer_certs: Vec<rustls::pki_types::CertificateDer<'static>>,
    ) -> Arc<Self>
    where
        S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    {
        let (reader, writer) = tokio::io::split(stream);
        let (ctrl_tx, ctrl_rx) = mpsc::channel::<OutFrame>(512);
        let (media_tx, media_rx) = mpsc::channel::<OutFrame>(512);
        let (dgram_tx, dgram_rx_out) = mpsc::channel::<OutFrame>(256);
        let (accept_bi_tx, accept_bi_rx) = mpsc::channel(32);
        let (accept_uni_tx, accept_uni_rx) = mpsc::channel(32);
        let (dgram_in_tx, dgram_in_rx) = mpsc::channel(512);

        let core = Arc::new(TcpMuxCore {
            is_server,
            next_bi_index: AtomicU64::new(0),
            next_uni_index: AtomicU64::new(0),
            peer_certs,
            ctrl_tx,
            media_tx,
            dgram_tx,
            accept_bi_rx: tokio::sync::Mutex::new(accept_bi_rx),
            accept_uni_rx: tokio::sync::Mutex::new(accept_uni_rx),
            dgram_rx: tokio::sync::Mutex::new(dgram_in_rx),
            streams_rx: Mutex::new(HashMap::new()),
            streams_tx: Mutex::new(HashMap::new()),
            queued_media_bytes: AtomicUsize::new(0),
            media_send_window: AtomicU64::new(INITIAL_SEND_WINDOW),
            media_space_notify: Notify::new(),
            close_reason: Mutex::new(None),
            closed_notify: Notify::new(),
            epoch: Instant::now(),
            // Start with a conservative 20ms initial estimate until first PONG arrives.
            smoothed_rtt_us: AtomicU64::new(20_000),
            min_rtt_us: AtomicU64::new(0),
            tx_frames: AtomicU64::new(0),
            rx_frames: AtomicU64::new(0),
            tx_bytes: AtomicU64::new(0),
            rx_bytes: AtomicU64::new(0),
        });

        let writer_core = core.clone();
        tokio::spawn(async move {
            writer_core
                .writer_loop(writer, ctrl_rx, media_rx, dgram_rx_out)
                .await;
        });

        let reader_core = core.clone();
        tokio::spawn(async move {
            reader_core
                .reader_loop(reader, accept_bi_tx, accept_uni_tx, dgram_in_tx)
                .await;
        });

        // Send an immediate initial PING so `min_rtt` and `rtt` populate in 1 RTT.
        core.enqueue_ping(0);
        Arc::new(Self { core })
    }

    pub async fn open_bi(
        self: &Arc<Self>,
    ) -> std::result::Result<(TcpMuxSendStream, TcpMuxRecvStream), quinn::ConnectionError> {
        if let Some(err) = self.core.close_reason() {
            return Err(err);
        }
        let idx = self.core.next_bi_index.fetch_add(1, Ordering::Relaxed) as u32;
        let initiator_bit = u32::from(self.core.is_server);
        let id = (idx << 2) | initiator_bit;

        let rx_shared = Arc::new(Mutex::new(RecvShared {
            queue: VecDeque::new(),
            waker: None,
            terminal: false,
            stopped_by_local: false,
        }));
        let tx_shared = Arc::new(SendShared {
            priority: AtomicI32::new(0),
            closed: AtomicBool::new(false),
            stop_code: Mutex::new(None),
            stop_notify: Notify::new(),
            write_wakers: Mutex::new(Vec::new()),
        });
        self.core
            .streams_rx
            .lock()
            .unwrap()
            .insert(id, rx_shared.clone());
        self.core
            .streams_tx
            .lock()
            .unwrap()
            .insert(id, tx_shared.clone());

        self.core
            .ctrl_tx
            .send(OutFrame {
                tag: TAG_STREAM_OPEN,
                id,
                payload: Bytes::new(),
                accounted_media_bytes: 0,
            })
            .await
            .map_err(|_| {
                self.core
                    .close_reason()
                    .unwrap_or(quinn::ConnectionError::Reset)
            })?;

        Ok((
            TcpMuxSendStream {
                conn: self.clone(),
                id,
                shared: tx_shared,
                finished_or_reset: false,
            },
            TcpMuxRecvStream {
                conn: self.clone(),
                id,
                shared: rx_shared,
                current: Bytes::new(),
                finished: false,
            },
        ))
    }

    pub async fn open_uni(
        self: &Arc<Self>,
    ) -> std::result::Result<TcpMuxSendStream, quinn::ConnectionError> {
        if let Some(err) = self.core.close_reason() {
            return Err(err);
        }
        let idx = self.core.next_uni_index.fetch_add(1, Ordering::Relaxed) as u32;
        let initiator_bit = u32::from(self.core.is_server);
        let id = (idx << 2) | 0b10 | initiator_bit;

        let tx_shared = Arc::new(SendShared {
            priority: AtomicI32::new(0),
            closed: AtomicBool::new(false),
            stop_code: Mutex::new(None),
            stop_notify: Notify::new(),
            write_wakers: Mutex::new(Vec::new()),
        });
        self.core
            .streams_tx
            .lock()
            .unwrap()
            .insert(id, tx_shared.clone());

        self.core
            .ctrl_tx
            .send(OutFrame {
                tag: TAG_STREAM_OPEN,
                id,
                payload: Bytes::new(),
                accounted_media_bytes: 0,
            })
            .await
            .map_err(|_| {
                self.core
                    .close_reason()
                    .unwrap_or(quinn::ConnectionError::Reset)
            })?;

        Ok(TcpMuxSendStream {
            conn: self.clone(),
            id,
            shared: tx_shared,
            finished_or_reset: false,
        })
    }

    pub async fn accept_bi(
        self: &Arc<Self>,
    ) -> std::result::Result<(TcpMuxSendStream, TcpMuxRecvStream), quinn::ConnectionError> {
        let closed = self.core.closed_notify.notified();
        tokio::pin!(closed);
        closed.as_mut().enable();
        if let Some(err) = self.core.close_reason() {
            return Err(err);
        }
        let mut rx = self.core.accept_bi_rx.lock().await;
        if let Some(err) = self.core.close_reason() {
            return Err(err);
        }
        tokio::select! {
            item = rx.recv() => {
                let (id, tx_shared, rx_shared) =
                    item.ok_or_else(|| self.core.close_reason().unwrap_or(quinn::ConnectionError::Reset))?;
                Ok((
                    TcpMuxSendStream {
                        conn: self.clone(),
                        id,
                        shared: tx_shared,
                        finished_or_reset: false,
                    },
                    TcpMuxRecvStream {
                        conn: self.clone(),
                        id,
                        shared: rx_shared,
                        current: Bytes::new(),
                        finished: false,
                    },
                ))
            }
            _ = &mut closed => {
                Err(self.core.close_reason().unwrap_or(quinn::ConnectionError::Reset))
            }
        }
    }

    pub async fn accept_uni(
        self: &Arc<Self>,
    ) -> std::result::Result<TcpMuxRecvStream, quinn::ConnectionError> {
        let closed = self.core.closed_notify.notified();
        tokio::pin!(closed);
        closed.as_mut().enable();
        if let Some(err) = self.core.close_reason() {
            return Err(err);
        }
        let mut rx = self.core.accept_uni_rx.lock().await;
        if let Some(err) = self.core.close_reason() {
            return Err(err);
        }
        tokio::select! {
            item = rx.recv() => {
                let (id, rx_shared) =
                    item.ok_or_else(|| self.core.close_reason().unwrap_or(quinn::ConnectionError::Reset))?;
                Ok(TcpMuxRecvStream {
                    conn: self.clone(),
                    id,
                    shared: rx_shared,
                    current: Bytes::new(),
                    finished: false,
                })
            }
            _ = &mut closed => {
                Err(self.core.close_reason().unwrap_or(quinn::ConnectionError::Reset))
            }
        }
    }

    pub fn send_datagram(&self, data: Bytes) -> std::result::Result<(), quinn::SendDatagramError> {
        if let Some(err) = self.core.close_reason() {
            return Err(quinn::SendDatagramError::ConnectionLost(err));
        }
        if data.len() > TCP_MAX_DATAGRAM_SIZE {
            return Err(quinn::SendDatagramError::TooLarge);
        }
        let window = self.core.media_send_window.load(Ordering::Acquire) as usize;
        let cur = self.core.queued_media_bytes.load(Ordering::Acquire);
        if cur >= window {
            // Drop real-time datagram immediately under TCP send-buffer congestion.
            return Ok(());
        }
        let len = data.len();
        self.core
            .queued_media_bytes
            .fetch_add(len, Ordering::AcqRel);
        if self
            .core
            .dgram_tx
            .try_send(OutFrame {
                tag: TAG_DATAGRAM,
                id: 0,
                payload: data,
                accounted_media_bytes: len,
            })
            .is_err()
        {
            self.core.release_media_bytes(len);
        }
        Ok(())
    }

    pub async fn send_datagram_wait(
        &self,
        data: Bytes,
    ) -> std::result::Result<(), quinn::SendDatagramError> {
        if data.len() > TCP_MAX_DATAGRAM_SIZE {
            return Err(quinn::SendDatagramError::TooLarge);
        }
        let len = data.len();
        loop {
            let notified = self.core.media_space_notify.notified();
            let closed = self.core.closed_notify.notified();
            tokio::pin!(notified);
            tokio::pin!(closed);
            notified.as_mut().enable();
            closed.as_mut().enable();
            if let Some(err) = self.core.close_reason() {
                return Err(quinn::SendDatagramError::ConnectionLost(err));
            }
            let window = self.core.media_send_window.load(Ordering::Acquire) as usize;
            let cur = self.core.queued_media_bytes.load(Ordering::Acquire);
            if window > 0 && cur < window {
                self.core
                    .queued_media_bytes
                    .fetch_add(len, Ordering::AcqRel);
                match self
                    .core
                    .dgram_tx
                    .send(OutFrame {
                        tag: TAG_DATAGRAM,
                        id: 0,
                        payload: data,
                        accounted_media_bytes: len,
                    })
                    .await
                {
                    Ok(()) => return Ok(()),
                    Err(_) => {
                        self.core.release_media_bytes(len);
                        return Err(quinn::SendDatagramError::ConnectionLost(
                            self.core
                                .close_reason()
                                .unwrap_or(quinn::ConnectionError::Reset),
                        ));
                    }
                }
            }
            tokio::select! {
                _ = &mut notified => {}
                _ = &mut closed => {}
            }
        }
    }

    pub async fn read_datagram(&self) -> std::result::Result<Bytes, quinn::ConnectionError> {
        let closed = self.core.closed_notify.notified();
        tokio::pin!(closed);
        closed.as_mut().enable();
        if let Some(err) = self.core.close_reason() {
            return Err(err);
        }
        let mut rx = self.core.dgram_rx.lock().await;
        if let Some(err) = self.core.close_reason() {
            return Err(err);
        }
        tokio::select! {
            pkt = rx.recv() => {
                pkt.ok_or_else(|| self.core.close_reason().unwrap_or(quinn::ConnectionError::Reset))
            }
            _ = &mut closed => {
                Err(self.core.close_reason().unwrap_or(quinn::ConnectionError::Reset))
            }
        }
    }

    pub fn close(&self, error_code: quinn::VarInt, reason: &[u8]) {
        self.core.close(error_code, reason);
    }

    pub async fn closed(&self) -> quinn::ConnectionError {
        loop {
            let notified = self.core.closed_notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if let Some(err) = self.core.close_reason() {
                return err;
            }
            notified.await;
        }
    }

    pub fn close_reason(&self) -> Option<quinn::ConnectionError> {
        self.core.close_reason()
    }

    pub fn rtt(&self) -> Duration {
        Duration::from_micros(self.core.smoothed_rtt_us.load(Ordering::Relaxed))
    }

    pub fn set_send_window(&self, window: u64) {
        self.core.media_send_window.store(window, Ordering::Release);
        self.core.wake_all_media_writers();
    }

    pub fn peer_identity(&self) -> Option<Box<dyn std::any::Any>> {
        if self.core.peer_certs.is_empty() {
            None
        } else {
            Some(Box::new(self.core.peer_certs.clone()))
        }
    }

    pub fn stats(&self) -> quinn::ConnectionStats {
        let mut st = quinn::ConnectionStats::default();
        let tx_pkts = self.core.tx_frames.load(Ordering::Relaxed);
        let rx_pkts = self.core.rx_frames.load(Ordering::Relaxed);
        st.udp_tx.datagrams = tx_pkts;
        st.udp_tx.bytes = self.core.tx_bytes.load(Ordering::Relaxed);
        st.udp_rx.datagrams = rx_pkts;
        st.udp_rx.bytes = self.core.rx_bytes.load(Ordering::Relaxed);
        st.path.sent_packets = tx_pkts;
        st.path.lost_packets = 0;
        st.path.rtt = self.rtt();
        let min_us = self.core.min_rtt_us.load(Ordering::Relaxed);
        if min_us > 0 {
            st.path.min_rtt = Duration::from_micros(min_us);
        }
        st
    }
}
