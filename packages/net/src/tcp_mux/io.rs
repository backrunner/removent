use super::*;
use std::io;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

impl TcpMuxCore {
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

    pub(super) async fn writer_loop<W: AsyncWrite + Unpin>(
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

    pub(super) async fn reader_loop<R: AsyncRead + Unpin>(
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
