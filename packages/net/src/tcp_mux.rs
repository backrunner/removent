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

use bytes::Bytes;
use std::collections::{HashMap, VecDeque};
use std::io;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Waker};
use std::time::{Duration, Instant};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadBuf};
use tokio::sync::{Notify, mpsc};

const TAG_STREAM_OPEN: u8 = 0x01;
const TAG_STREAM_DATA: u8 = 0x02;
const TAG_STREAM_FIN: u8 = 0x03;
const TAG_STREAM_RESET: u8 = 0x04;
const TAG_STREAM_STOP: u8 = 0x05;
const TAG_DATAGRAM: u8 = 0x06;
const TAG_PING: u8 = 0x07;
const TAG_PONG: u8 = 0x08;
const TAG_CLOSE: u8 = 0x09;

const HEADER_LEN: usize = 9;
/// Maximum payload per multiplexed frame so high-priority control frames can
/// interleave between 16 KiB chunks of large keyframes with sub-millisecond latency.
const MAX_CHUNK_LEN: usize = 16 * 1024;
/// Maximum frame length accepted off the wire (guards against malformed headers).
const MAX_FRAME_LEN: usize = 64 * 1024;
/// Advertised datagram payload MTU over TCP mux (matches inner QUIC shard sizing).
pub const TCP_MAX_DATAGRAM_SIZE: usize = 1300;

/// Error returned when operating on a send or receive stream that is already closed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("stream already closed")]
pub struct StreamClosed;

const KEEPALIVE_INTERVAL: Duration = Duration::from_millis(1500);
const IDLE_TIMEOUT: Duration = Duration::from_secs(10);
const CLOSE_DRAIN_TIMEOUT: Duration = Duration::from_millis(250);
const INITIAL_SEND_WINDOW: u64 = 512 * 1024;

#[derive(Debug)]
struct OutFrame {
    tag: u8,
    id: u32,
    payload: Bytes,
    /// Media budget bytes accounted to `queued_media_bytes` until flushed.
    accounted_media_bytes: usize,
}

#[derive(Debug)]
enum RecvEvent {
    Data(Bytes),
    Fin,
    Reset(u32),
    ConnectionLost(quinn::ConnectionError),
}

struct RecvShared {
    queue: VecDeque<RecvEvent>,
    waker: Option<Waker>,
    terminal: bool,
    stopped_by_local: bool,
}

struct SendShared {
    priority: AtomicI32,
    closed: AtomicBool,
    stop_code: Mutex<Option<u32>>,
    stop_notify: Notify,
    write_wakers: Mutex<Vec<Waker>>,
}

type PendingBi = (u32, Arc<SendShared>, Arc<Mutex<RecvShared>>);
type PendingUni = (u32, Arc<Mutex<RecvShared>>);

/// Internal shared multiplexer state. Background reader/writer tasks and
/// pending-accept queues hold only `Arc<TcpMuxCore>` (never `Arc<TcpMuxConnection>`),
/// preventing reference cycles so dropping all external connection/stream handles
/// tears down the socket deterministically.
struct TcpMuxCore {
    is_server: bool,
    next_bi_index: AtomicU64,
    next_uni_index: AtomicU64,
    peer_certs: Vec<rustls::pki_types::CertificateDer<'static>>,
    ctrl_tx: mpsc::Sender<OutFrame>,
    media_tx: mpsc::Sender<OutFrame>,
    dgram_tx: mpsc::Sender<OutFrame>,
    accept_bi_rx: tokio::sync::Mutex<mpsc::Receiver<PendingBi>>,
    accept_uni_rx: tokio::sync::Mutex<mpsc::Receiver<PendingUni>>,
    dgram_rx: tokio::sync::Mutex<mpsc::Receiver<Bytes>>,
    streams_rx: Mutex<HashMap<u32, Arc<Mutex<RecvShared>>>>,
    streams_tx: Mutex<HashMap<u32, Arc<SendShared>>>,
    queued_media_bytes: AtomicUsize,
    media_send_window: AtomicU64,
    media_space_notify: Notify,
    close_reason: Mutex<Option<quinn::ConnectionError>>,
    closed_notify: Notify,
    epoch: Instant,
    smoothed_rtt_us: AtomicU64,
    min_rtt_us: AtomicU64,
    tx_frames: AtomicU64,
    rx_frames: AtomicU64,
    tx_bytes: AtomicU64,
    rx_bytes: AtomicU64,
}

pub struct TcpMuxConnection {
    core: Arc<TcpMuxCore>,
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
    fn now_us(&self) -> u64 {
        (self.epoch.elapsed().as_micros() as u64).max(1)
    }

    fn enqueue_ping(&self, seq: u32) {
        let payload = Bytes::copy_from_slice(&self.now_us().to_be_bytes());
        let _ = self.ctrl_tx.try_send(OutFrame {
            tag: TAG_PING,
            id: seq,
            payload,
            accounted_media_bytes: 0,
        });
    }

    fn close_reason(&self) -> Option<quinn::ConnectionError> {
        self.close_reason.lock().unwrap().clone()
    }

    fn close(&self, error_code: quinn::VarInt, reason: &[u8]) {
        let code = u64::from(error_code).min(u64::from(u32::MAX)) as u32;
        let _ = self.ctrl_tx.try_send(OutFrame {
            tag: TAG_CLOSE,
            id: code,
            payload: Bytes::copy_from_slice(&reason[..reason.len().min(256)]),
            accounted_media_bytes: 0,
        });
        self.set_terminal_error(quinn::ConnectionError::LocallyClosed);
    }

    fn set_terminal_error(&self, err: quinn::ConnectionError) {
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

    fn wake_all_media_writers(&self) {
        self.media_space_notify.notify_waiters();
        let streams: Vec<_> = self.streams_tx.lock().unwrap().values().cloned().collect();
        for tx in streams {
            let mut wakers = tx.write_wakers.lock().unwrap();
            for w in wakers.drain(..) {
                w.wake();
            }
        }
    }

    fn release_media_bytes(&self, bytes: usize) {
        if bytes > 0 {
            self.queued_media_bytes.fetch_sub(bytes, Ordering::AcqRel);
            self.wake_all_media_writers();
        }
    }

    async fn write_wire_frame<W: AsyncWrite + Unpin>(
        writer: &mut W,
        buf: &mut Vec<u8>,
        frame: &OutFrame,
    ) -> io::Result<usize> {
        buf.clear();
        buf.reserve(HEADER_LEN + frame.payload.len());
        buf.push(frame.tag);
        buf.extend_from_slice(&frame.id.to_be_bytes());
        buf.extend_from_slice(&(frame.payload.len() as u32).to_be_bytes());
        buf.extend_from_slice(&frame.payload);
        writer.write_all(buf).await?;
        Ok(buf.len())
    }

    async fn writer_loop<W: AsyncWrite + Unpin>(
        self: Arc<Self>,
        mut writer: W,
        mut ctrl_rx: mpsc::Receiver<OutFrame>,
        mut media_rx: mpsc::Receiver<OutFrame>,
        mut dgram_rx: mpsc::Receiver<OutFrame>,
    ) {
        let mut keepalive = tokio::time::interval(KEEPALIVE_INTERVAL);
        keepalive.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let _ = keepalive.tick().await;
        let mut ping_seq: u32 = 1;
        let mut wire_buf = Vec::with_capacity(HEADER_LEN + MAX_CHUNK_LEN);

        loop {
            let closed = self.closed_notify.notified();
            tokio::pin!(closed);
            closed.as_mut().enable();
            let already_closed = self.close_reason().is_some();

            let frame = if already_closed {
                match ctrl_rx.try_recv() {
                    Ok(f) => f,
                    Err(_) => {
                        let _ = tokio::time::timeout(CLOSE_DRAIN_TIMEOUT, writer.shutdown()).await;
                        break;
                    }
                }
            } else {
                tokio::select! {
                    biased;
                    maybe_ctrl = ctrl_rx.recv() => {
                        match maybe_ctrl {
                            Some(f) => f,
                            None => break,
                        }
                    }
                    maybe_dgram = dgram_rx.recv() => {
                        match maybe_dgram {
                            Some(f) => f,
                            None => break,
                        }
                    }
                    maybe_media = media_rx.recv() => {
                        match maybe_media {
                            Some(f) => f,
                            None => break,
                        }
                    }
                    _ = keepalive.tick() => {
                        if self.close_reason().is_some() {
                            continue;
                        }
                        let seq = ping_seq;
                        ping_seq = ping_seq.wrapping_add(1);
                        OutFrame {
                            tag: TAG_PING,
                            id: seq,
                            payload: Bytes::copy_from_slice(&self.now_us().to_be_bytes()),
                            accounted_media_bytes: 0,
                        }
                    }
                    _ = &mut closed => {
                        continue;
                    }
                }
            };

            let is_close = frame.tag == TAG_CLOSE;
            let accounted = frame.accounted_media_bytes;
            let write_res = if is_close || already_closed {
                tokio::time::timeout(
                    CLOSE_DRAIN_TIMEOUT,
                    Self::write_wire_frame(&mut writer, &mut wire_buf, &frame),
                )
                .await
                .unwrap_or_else(|_| Err(io::Error::new(io::ErrorKind::TimedOut, "close flush")))
            } else {
                Self::write_wire_frame(&mut writer, &mut wire_buf, &frame).await
            };
            self.release_media_bytes(accounted);

            match write_res {
                Ok(written) => {
                    self.tx_frames.fetch_add(1, Ordering::Relaxed);
                    self.tx_bytes.fetch_add(written as u64, Ordering::Relaxed);
                    if is_close {
                        let _ = tokio::time::timeout(CLOSE_DRAIN_TIMEOUT, async {
                            let _ = writer.flush().await;
                            let _ = writer.shutdown().await;
                        })
                        .await;
                        return;
                    }
                    // Coalesce immediately-ready high-priority control frames before flushing.
                    while let Ok(ctrl_more) = ctrl_rx.try_recv() {
                        let more_close = ctrl_more.tag == TAG_CLOSE;
                        let acc = ctrl_more.accounted_media_bytes;
                        let res =
                            Self::write_wire_frame(&mut writer, &mut wire_buf, &ctrl_more).await;
                        self.release_media_bytes(acc);
                        match res {
                            Ok(n) => {
                                self.tx_frames.fetch_add(1, Ordering::Relaxed);
                                self.tx_bytes.fetch_add(n as u64, Ordering::Relaxed);
                                if more_close {
                                    let _ = tokio::time::timeout(CLOSE_DRAIN_TIMEOUT, async {
                                        let _ = writer.flush().await;
                                        let _ = writer.shutdown().await;
                                    })
                                    .await;
                                    return;
                                }
                            }
                            Err(_) => {
                                self.set_terminal_error(quinn::ConnectionError::Reset);
                                return;
                            }
                        }
                    }
                    if writer.flush().await.is_err() {
                        self.set_terminal_error(quinn::ConnectionError::Reset);
                        return;
                    }
                }
                Err(_) => {
                    self.set_terminal_error(quinn::ConnectionError::Reset);
                    return;
                }
            }
        }
    }

    async fn reader_loop<R: AsyncRead + Unpin>(
        self: Arc<Self>,
        mut reader: R,
        accept_bi_tx: mpsc::Sender<PendingBi>,
        accept_uni_tx: mpsc::Sender<PendingUni>,
        dgram_in_tx: mpsc::Sender<Bytes>,
    ) {
        let mut hdr = [0u8; HEADER_LEN];
        loop {
            let closed = self.closed_notify.notified();
            tokio::pin!(closed);
            closed.as_mut().enable();
            if self.close_reason().is_some() {
                return;
            }
            let read_hdr = tokio::select! {
                biased;
                _ = &mut closed => return,
                res = tokio::time::timeout(IDLE_TIMEOUT, reader.read_exact(&mut hdr)) => res,
            };
            match read_hdr {
                Err(_) => {
                    self.set_terminal_error(quinn::ConnectionError::TimedOut);
                    return;
                }
                Ok(Err(_)) => {
                    self.set_terminal_error(quinn::ConnectionError::Reset);
                    return;
                }
                Ok(Ok(_)) => {}
            }

            let tag = hdr[0];
            let id = u32::from_be_bytes([hdr[1], hdr[2], hdr[3], hdr[4]]);
            let len = u32::from_be_bytes([hdr[5], hdr[6], hdr[7], hdr[8]]) as usize;
            if len > MAX_FRAME_LEN {
                self.set_terminal_error(quinn::ConnectionError::Reset);
                return;
            }
            let mut payload = vec![0u8; len];
            if len > 0 {
                let closed_body = self.closed_notify.notified();
                tokio::pin!(closed_body);
                closed_body.as_mut().enable();
                if self.close_reason().is_some() {
                    return;
                }
                let read_body = tokio::select! {
                    biased;
                    _ = &mut closed_body => return,
                    res = tokio::time::timeout(IDLE_TIMEOUT, reader.read_exact(&mut payload)) => res,
                };
                match read_body {
                    Ok(Ok(_)) => {}
                    Ok(Err(_)) => {
                        self.set_terminal_error(quinn::ConnectionError::Reset);
                        return;
                    }
                    Err(_) => {
                        self.set_terminal_error(quinn::ConnectionError::TimedOut);
                        return;
                    }
                }
            }

            self.rx_frames.fetch_add(1, Ordering::Relaxed);
            self.rx_bytes
                .fetch_add((HEADER_LEN + len) as u64, Ordering::Relaxed);

            match tag {
                TAG_PING => {
                    let _ = self.ctrl_tx.try_send(OutFrame {
                        tag: TAG_PONG,
                        id,
                        payload: Bytes::from(payload),
                        accounted_media_bytes: 0,
                    });
                }
                TAG_PONG => {
                    if payload.len() == 8 {
                        let sent_us = u64::from_be_bytes(payload.try_into().unwrap());
                        let now_us = self.now_us();
                        if now_us >= sent_us {
                            let rtt_us = (now_us - sent_us).max(50);
                            let prev_min = self.min_rtt_us.load(Ordering::Relaxed);
                            if prev_min == 0 || rtt_us < prev_min {
                                self.min_rtt_us.store(rtt_us, Ordering::Relaxed);
                            }
                            let prev_srtt = self.smoothed_rtt_us.load(Ordering::Relaxed);
                            let next_srtt = if prev_min == 0 {
                                rtt_us
                            } else {
                                (prev_srtt * 7 + rtt_us) / 8
                            };
                            self.smoothed_rtt_us.store(next_srtt, Ordering::Relaxed);
                        }
                    }
                }
                TAG_CLOSE => {
                    let err = quinn::ConnectionError::ApplicationClosed(quinn::ApplicationClose {
                        error_code: quinn::VarInt::from_u32(id),
                        reason: Bytes::from(payload),
                    });
                    self.set_terminal_error(err);
                    return;
                }
                TAG_DATAGRAM => {
                    let _ = dgram_in_tx.try_send(Bytes::from(payload));
                }
                TAG_STREAM_OPEN => {
                    self.register_remote_stream(id, &accept_bi_tx, &accept_uni_tx);
                }
                TAG_STREAM_DATA => {
                    let rx = {
                        let guard = self.streams_rx.lock().unwrap();
                        guard.get(&id).cloned()
                    };
                    let rx = match rx {
                        Some(rx) => rx,
                        None => {
                            if !self.is_peer_initiated(id) {
                                continue;
                            }
                            self.register_remote_stream(id, &accept_bi_tx, &accept_uni_tx);
                            let guard = self.streams_rx.lock().unwrap();
                            match guard.get(&id).cloned() {
                                Some(rx) => rx,
                                None => continue,
                            }
                        }
                    };
                    if !payload.is_empty() {
                        let mut g = rx.lock().unwrap();
                        if !g.terminal && !g.stopped_by_local {
                            g.queue.push_back(RecvEvent::Data(Bytes::from(payload)));
                            if let Some(w) = g.waker.take() {
                                w.wake();
                            }
                        }
                    }
                }
                TAG_STREAM_FIN => {
                    let rx = self.streams_rx.lock().unwrap().remove(&id);
                    if let Some(rx) = rx {
                        let mut g = rx.lock().unwrap();
                        if !g.terminal {
                            g.terminal = true;
                            g.queue.push_back(RecvEvent::Fin);
                            if let Some(w) = g.waker.take() {
                                w.wake();
                            }
                        }
                    }
                }
                TAG_STREAM_RESET => {
                    let code = if payload.len() >= 4 {
                        u32::from_be_bytes([payload[0], payload[1], payload[2], payload[3]])
                    } else {
                        0
                    };
                    let rx = self.streams_rx.lock().unwrap().remove(&id);
                    if let Some(rx) = rx {
                        let mut g = rx.lock().unwrap();
                        if !g.terminal {
                            g.terminal = true;
                            g.queue.push_back(RecvEvent::Reset(code));
                            if let Some(w) = g.waker.take() {
                                w.wake();
                            }
                        }
                    }
                }
                TAG_STREAM_STOP => {
                    let code = if payload.len() >= 4 {
                        u32::from_be_bytes([payload[0], payload[1], payload[2], payload[3]])
                    } else {
                        0
                    };
                    let tx = self.streams_tx.lock().unwrap().remove(&id);
                    if let Some(tx) = tx {
                        *tx.stop_code.lock().unwrap() = Some(code);
                        tx.closed.store(true, Ordering::Release);
                        tx.stop_notify.notify_waiters();
                        for w in tx.write_wakers.lock().unwrap().drain(..) {
                            w.wake();
                        }
                    }
                }
                _ => {}
            }
        }
    }

    fn is_peer_initiated(&self, stream_id: u32) -> bool {
        let server_initiated = (stream_id & 1) == 1;
        server_initiated != self.is_server
    }

    fn register_remote_stream(
        &self,
        id: u32,
        accept_bi_tx: &mpsc::Sender<PendingBi>,
        accept_uni_tx: &mpsc::Sender<PendingUni>,
    ) {
        if !self.is_peer_initiated(id) {
            return;
        }
        let is_uni = (id & 2) != 0;
        let rx_shared = Arc::new(Mutex::new(RecvShared {
            queue: VecDeque::new(),
            waker: None,
            terminal: false,
            stopped_by_local: false,
        }));
        {
            let mut rx_map = self.streams_rx.lock().unwrap();
            if rx_map.contains_key(&id) {
                return;
            }
            rx_map.insert(id, rx_shared.clone());
        }
        if is_uni {
            if accept_uni_tx.try_send((id, rx_shared)).is_err() {
                self.streams_rx.lock().unwrap().remove(&id);
            }
        } else {
            let tx_shared = Arc::new(SendShared {
                priority: AtomicI32::new(0),
                closed: AtomicBool::new(false),
                stop_code: Mutex::new(None),
                stop_notify: Notify::new(),
                write_wakers: Mutex::new(Vec::new()),
            });
            self.streams_tx
                .lock()
                .unwrap()
                .insert(id, tx_shared.clone());
            if accept_bi_tx.try_send((id, tx_shared, rx_shared)).is_err() {
                self.streams_rx.lock().unwrap().remove(&id);
                self.streams_tx.lock().unwrap().remove(&id);
            }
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

pub struct TcpMuxSendStream {
    conn: Arc<TcpMuxConnection>,
    id: u32,
    shared: Arc<SendShared>,
    finished_or_reset: bool,
}

impl std::fmt::Debug for TcpMuxSendStream {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TcpMuxSendStream")
            .field("id", &self.id)
            .finish()
    }
}

impl Drop for TcpMuxSendStream {
    fn drop(&mut self) {
        if !self.finished_or_reset {
            let _ = self.reset(quinn::VarInt::from_u32(0));
        }
    }
}

impl TcpMuxSendStream {
    pub fn set_priority(&self, priority: i32) -> std::result::Result<(), StreamClosed> {
        if self.shared.closed.load(Ordering::Acquire) {
            return Err(StreamClosed);
        }
        self.shared.priority.store(priority, Ordering::Relaxed);
        Ok(())
    }

    fn check_send_error(&self) -> Option<quinn::WriteError> {
        if let Some(code) = *self.shared.stop_code.lock().unwrap() {
            return Some(quinn::WriteError::Stopped(quinn::VarInt::from_u32(code)));
        }
        if let Some(ce) = self.conn.core.close_reason() {
            return Some(quinn::WriteError::ConnectionLost(ce));
        }
        if self.shared.closed.load(Ordering::Acquire) || self.finished_or_reset {
            return Some(quinn::WriteError::ClosedStream);
        }
        None
    }

    pub async fn write_all(&mut self, buf: &[u8]) -> std::result::Result<(), quinn::WriteError> {
        if let Some(err) = self.check_send_error() {
            return Err(err);
        }
        if buf.is_empty() {
            return Ok(());
        }
        let high_prio = self.shared.priority.load(Ordering::Relaxed) >= 0;
        for chunk in buf.chunks(MAX_CHUNK_LEN) {
            if high_prio {
                if let Some(err) = self.check_send_error() {
                    return Err(err);
                }
                self.conn
                    .core
                    .ctrl_tx
                    .send(OutFrame {
                        tag: TAG_STREAM_DATA,
                        id: self.id,
                        payload: Bytes::copy_from_slice(chunk),
                        accounted_media_bytes: 0,
                    })
                    .await
                    .map_err(|_| {
                        self.check_send_error().unwrap_or_else(|| {
                            quinn::WriteError::ConnectionLost(
                                self.conn
                                    .core
                                    .close_reason()
                                    .unwrap_or(quinn::ConnectionError::Reset),
                            )
                        })
                    })?;
            } else {
                loop {
                    let space = self.conn.core.media_space_notify.notified();
                    let closed = self.conn.core.closed_notify.notified();
                    let stopped = self.shared.stop_notify.notified();
                    tokio::pin!(space);
                    tokio::pin!(closed);
                    tokio::pin!(stopped);
                    space.as_mut().enable();
                    closed.as_mut().enable();
                    stopped.as_mut().enable();
                    if let Some(err) = self.check_send_error() {
                        return Err(err);
                    }
                    let window = self.conn.core.media_send_window.load(Ordering::Acquire) as usize;
                    let cur = self.conn.core.queued_media_bytes.load(Ordering::Acquire);
                    if window > 0 && cur < window {
                        let len = chunk.len();
                        self.conn
                            .core
                            .queued_media_bytes
                            .fetch_add(len, Ordering::AcqRel);
                        match self
                            .conn
                            .core
                            .media_tx
                            .send(OutFrame {
                                tag: TAG_STREAM_DATA,
                                id: self.id,
                                payload: Bytes::copy_from_slice(chunk),
                                accounted_media_bytes: len,
                            })
                            .await
                        {
                            Ok(()) => break,
                            Err(_) => {
                                self.conn.core.release_media_bytes(len);
                                return Err(self.check_send_error().unwrap_or_else(|| {
                                    quinn::WriteError::ConnectionLost(
                                        self.conn
                                            .core
                                            .close_reason()
                                            .unwrap_or(quinn::ConnectionError::Reset),
                                    )
                                }));
                            }
                        }
                    }
                    tokio::select! {
                        _ = &mut space => {}
                        _ = &mut closed => {}
                        _ = &mut stopped => {}
                    }
                }
            }
        }
        Ok(())
    }

    pub fn finish(&mut self) -> std::result::Result<(), StreamClosed> {
        if self.finished_or_reset || self.shared.closed.swap(true, Ordering::AcqRel) {
            return Err(StreamClosed);
        }
        self.finished_or_reset = true;
        self.conn.core.streams_tx.lock().unwrap().remove(&self.id);
        let high_prio = self.shared.priority.load(Ordering::Relaxed) >= 0;
        let frame = OutFrame {
            tag: TAG_STREAM_FIN,
            id: self.id,
            payload: Bytes::new(),
            accounted_media_bytes: 0,
        };
        if high_prio {
            let _ = self.conn.core.ctrl_tx.try_send(frame);
        } else if let Err(mpsc::error::TrySendError::Full(frame)) =
            self.conn.core.media_tx.try_send(frame)
        {
            let tx = self.conn.core.media_tx.clone();
            tokio::spawn(async move {
                let _ = tx.send(frame).await;
            });
        }
        Ok(())
    }

    pub fn reset(&mut self, error_code: quinn::VarInt) -> std::result::Result<(), StreamClosed> {
        if self.finished_or_reset {
            return Err(StreamClosed);
        }
        self.finished_or_reset = true;
        self.shared.closed.store(true, Ordering::Release);
        self.conn.core.streams_tx.lock().unwrap().remove(&self.id);
        let code = u64::from(error_code).min(u64::from(u32::MAX)) as u32;
        let _ = self.conn.core.ctrl_tx.try_send(OutFrame {
            tag: TAG_STREAM_RESET,
            id: self.id,
            payload: Bytes::copy_from_slice(&code.to_be_bytes()),
            accounted_media_bytes: 0,
        });
        Ok(())
    }

    pub async fn stopped(&self) -> std::result::Result<Option<quinn::VarInt>, quinn::StoppedError> {
        loop {
            let notified = self.shared.stop_notify.notified();
            let closed = self.conn.core.closed_notify.notified();
            tokio::pin!(notified);
            tokio::pin!(closed);
            notified.as_mut().enable();
            closed.as_mut().enable();
            if let Some(code) = *self.shared.stop_code.lock().unwrap() {
                return Ok(Some(quinn::VarInt::from_u32(code)));
            }
            if let Some(ce) = self.conn.core.close_reason() {
                return Err(quinn::StoppedError::ConnectionLost(ce));
            }
            tokio::select! {
                _ = &mut notified => {}
                _ = &mut closed => {}
            }
        }
    }
}

impl AsyncWrite for TcpMuxSendStream {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        let this = self.get_mut();
        if let Some(err) = this.check_send_error() {
            return Poll::Ready(Err(io::Error::new(io::ErrorKind::BrokenPipe, err)));
        }
        if buf.is_empty() {
            return Poll::Ready(Ok(0));
        }
        let n = buf.len().min(MAX_CHUNK_LEN);
        let high_prio = this.shared.priority.load(Ordering::Relaxed) >= 0;
        if high_prio {
            match this.conn.core.ctrl_tx.try_send(OutFrame {
                tag: TAG_STREAM_DATA,
                id: this.id,
                payload: Bytes::copy_from_slice(&buf[..n]),
                accounted_media_bytes: 0,
            }) {
                Ok(()) => Poll::Ready(Ok(n)),
                Err(mpsc::error::TrySendError::Full(_)) => {
                    let waker = cx.waker().clone();
                    tokio::spawn(async move {
                        tokio::task::yield_now().await;
                        waker.wake();
                    });
                    Poll::Pending
                }
                Err(mpsc::error::TrySendError::Closed(_)) => Poll::Ready(Err(io::Error::new(
                    io::ErrorKind::BrokenPipe,
                    "tcp mux closed",
                ))),
            }
        } else {
            loop {
                let window = this.conn.core.media_send_window.load(Ordering::Acquire) as usize;
                let cur = this.conn.core.queued_media_bytes.load(Ordering::Acquire);
                if window == 0 || cur >= window {
                    this.shared
                        .write_wakers
                        .lock()
                        .unwrap()
                        .push(cx.waker().clone());
                    if let Some(err) = this.check_send_error() {
                        return Poll::Ready(Err(io::Error::new(io::ErrorKind::BrokenPipe, err)));
                    }
                    // Re-check window after registering waker to avoid lost wakeups.
                    let w2 = this.conn.core.media_send_window.load(Ordering::Acquire) as usize;
                    let c2 = this.conn.core.queued_media_bytes.load(Ordering::Acquire);
                    if w2 > 0 && c2 < w2 {
                        continue;
                    }
                    return Poll::Pending;
                }
                this.conn
                    .core
                    .queued_media_bytes
                    .fetch_add(n, Ordering::AcqRel);
                return match this.conn.core.media_tx.try_send(OutFrame {
                    tag: TAG_STREAM_DATA,
                    id: this.id,
                    payload: Bytes::copy_from_slice(&buf[..n]),
                    accounted_media_bytes: n,
                }) {
                    Ok(()) => Poll::Ready(Ok(n)),
                    Err(mpsc::error::TrySendError::Full(_)) => {
                        this.conn.core.release_media_bytes(n);
                        let waker = cx.waker().clone();
                        tokio::spawn(async move {
                            tokio::task::yield_now().await;
                            waker.wake();
                        });
                        Poll::Pending
                    }
                    Err(mpsc::error::TrySendError::Closed(_)) => {
                        this.conn.core.release_media_bytes(n);
                        Poll::Ready(Err(io::Error::new(
                            io::ErrorKind::BrokenPipe,
                            "tcp mux closed",
                        )))
                    }
                };
            }
        }
    }

    fn poll_flush(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }

    fn poll_shutdown(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        let _ = this.finish();
        Poll::Ready(Ok(()))
    }
}

pub struct TcpMuxRecvStream {
    conn: Arc<TcpMuxConnection>,
    id: u32,
    shared: Arc<Mutex<RecvShared>>,
    current: Bytes,
    finished: bool,
}

impl std::fmt::Debug for TcpMuxRecvStream {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TcpMuxRecvStream")
            .field("id", &self.id)
            .finish()
    }
}

impl Drop for TcpMuxRecvStream {
    fn drop(&mut self) {
        if !self.finished {
            let _ = self.stop(quinn::VarInt::from_u32(0));
        }
    }
}

impl TcpMuxRecvStream {
    fn poll_next_chunk(
        &mut self,
        cx: &mut Context<'_>,
    ) -> Poll<std::result::Result<Option<Bytes>, quinn::ReadError>> {
        if self.finished {
            return Poll::Ready(Ok(None));
        }
        if !self.current.is_empty() {
            return Poll::Ready(Ok(Some(std::mem::take(&mut self.current))));
        }
        let mut g = self.shared.lock().unwrap();
        if g.stopped_by_local {
            return Poll::Ready(Err(quinn::ReadError::ClosedStream));
        }
        if let Some(ev) = g.queue.pop_front() {
            match ev {
                RecvEvent::Data(bytes) => Poll::Ready(Ok(Some(bytes))),
                RecvEvent::Fin => {
                    self.finished = true;
                    Poll::Ready(Ok(None))
                }
                RecvEvent::Reset(code) => {
                    self.finished = true;
                    Poll::Ready(Err(quinn::ReadError::Reset(quinn::VarInt::from_u32(code))))
                }
                RecvEvent::ConnectionLost(ce) => {
                    self.finished = true;
                    Poll::Ready(Err(quinn::ReadError::ConnectionLost(ce)))
                }
            }
        } else {
            g.waker = Some(cx.waker().clone());
            Poll::Pending
        }
    }

    pub async fn read(
        &mut self,
        buf: &mut [u8],
    ) -> std::result::Result<Option<usize>, quinn::ReadError> {
        if buf.is_empty() {
            return Ok(Some(0));
        }
        let chunk = std::future::poll_fn(|cx| self.poll_next_chunk(cx)).await?;
        let Some(mut bytes) = chunk else {
            return Ok(None);
        };
        let take = buf.len().min(bytes.len());
        buf[..take].copy_from_slice(&bytes[..take]);
        if take < bytes.len() {
            self.current = bytes.split_off(take);
        }
        Ok(Some(take))
    }

    pub async fn read_exact(
        &mut self,
        buf: &mut [u8],
    ) -> std::result::Result<(), quinn::ReadExactError> {
        let mut filled = 0usize;
        while filled < buf.len() {
            let chunk = std::future::poll_fn(|cx| self.poll_next_chunk(cx))
                .await
                .map_err(quinn::ReadExactError::ReadError)?;
            let Some(mut bytes) = chunk else {
                return Err(quinn::ReadExactError::FinishedEarly(filled));
            };
            let take = (buf.len() - filled).min(bytes.len());
            buf[filled..filled + take].copy_from_slice(&bytes[..take]);
            filled += take;
            if take < bytes.len() {
                self.current = bytes.split_off(take);
            }
        }
        Ok(())
    }

    pub async fn read_to_end(
        &mut self,
        size_limit: usize,
    ) -> std::result::Result<Vec<u8>, quinn::ReadToEndError> {
        let mut out = Vec::new();
        loop {
            let chunk = std::future::poll_fn(|cx| self.poll_next_chunk(cx))
                .await
                .map_err(quinn::ReadToEndError::Read)?;
            let Some(bytes) = chunk else {
                return Ok(out);
            };
            if out.len().saturating_add(bytes.len()) > size_limit {
                return Err(quinn::ReadToEndError::TooLong);
            }
            out.extend_from_slice(&bytes);
        }
    }

    pub fn stop(&mut self, error_code: quinn::VarInt) -> std::result::Result<(), StreamClosed> {
        self.conn.core.streams_rx.lock().unwrap().remove(&self.id);
        let mut g = self.shared.lock().unwrap();
        if g.stopped_by_local || g.terminal {
            return Err(StreamClosed);
        }
        g.stopped_by_local = true;
        g.queue.clear();
        self.finished = true;
        let code = u64::from(error_code).min(u64::from(u32::MAX)) as u32;
        let _ = self.conn.core.ctrl_tx.try_send(OutFrame {
            tag: TAG_STREAM_STOP,
            id: self.id,
            payload: Bytes::copy_from_slice(&code.to_be_bytes()),
            accounted_media_bytes: 0,
        });
        Ok(())
    }
}

impl AsyncRead for TcpMuxRecvStream {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        if buf.remaining() == 0 {
            return Poll::Ready(Ok(()));
        }
        match this.poll_next_chunk(cx) {
            Poll::Pending => Poll::Pending,
            Poll::Ready(Ok(None)) => Poll::Ready(Ok(())),
            Poll::Ready(Ok(Some(mut bytes))) => {
                let take = buf.remaining().min(bytes.len());
                buf.put_slice(&bytes[..take]);
                if take < bytes.len() {
                    this.current = bytes.split_off(take);
                }
                Poll::Ready(Ok(()))
            }
            Poll::Ready(Err(quinn::ReadError::Reset(code))) => Poll::Ready(Err(io::Error::new(
                io::ErrorKind::ConnectionReset,
                format!("stream reset ({code})"),
            ))),
            Poll::Ready(Err(quinn::ReadError::ConnectionLost(ce))) => {
                Poll::Ready(Err(io::Error::new(io::ErrorKind::ConnectionAborted, ce)))
            }
            Poll::Ready(Err(other)) => Poll::Ready(Err(io::Error::other(other.to_string()))),
        }
    }
}
