use super::*;
use std::io;
use std::pin::Pin;
use std::task::{Context, Poll};
use tokio::io::ReadBuf;

pub struct TcpMuxSendStream {
    pub(super) conn: Arc<TcpMuxConnection>,
    pub(super) id: u32,
    pub(super) shared: Arc<SendShared>,
    pub(super) finished_or_reset: bool,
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
                        let permit = tokio::select! {
                            _ = &mut closed => continue,
                            _ = &mut stopped => continue,
                            result = self.conn.core.media_tx.reserve() => result,
                        }
                        .map_err(|_| {
                            self.check_send_error()
                                .unwrap_or(quinn::WriteError::ClosedStream)
                        })?;
                        if let Some(err) = self.check_send_error() {
                            return Err(err);
                        }
                        if self.conn.queued_media_bytes()
                            >= self.conn.core.media_send_window.load(Ordering::Acquire) as usize
                        {
                            continue;
                        }
                        self.conn
                            .core
                            .queued_media_bytes
                            .fetch_add(len, Ordering::AcqRel);
                        permit.send(OutFrame {
                            tag: TAG_STREAM_DATA,
                            id: self.id,
                            payload: Bytes::copy_from_slice(chunk),
                            accounted_media_bytes: len,
                        });
                        break;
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
    pub(super) conn: Arc<TcpMuxConnection>,
    pub(super) id: u32,
    pub(super) shared: Arc<Mutex<RecvShared>>,
    pub(super) current: Bytes,
    pub(super) finished: bool,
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

impl TcpMuxConnection {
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
                // A deadline may cancel this future while the channel is full.
                // Reserve first. Never await while holding a byte charge.
                let permit = tokio::select! {
                    _ = &mut closed => continue,
                    result = self.core.dgram_tx.reserve() => result,
                }
                .map_err(|_| {
                    quinn::SendDatagramError::ConnectionLost(
                        self.core
                            .close_reason()
                            .unwrap_or(quinn::ConnectionError::Reset),
                    )
                })?;
                if let Some(err) = self.core.close_reason() {
                    return Err(quinn::SendDatagramError::ConnectionLost(err));
                }
                if self.queued_media_bytes()
                    >= self.core.media_send_window.load(Ordering::Acquire) as usize
                {
                    continue;
                }
                self.core
                    .queued_media_bytes
                    .fetch_add(len, Ordering::AcqRel);
                permit.send(OutFrame {
                    tag: TAG_DATAGRAM,
                    id: 0,
                    payload: data,
                    accounted_media_bytes: len,
                });
                return Ok(());
            }
            tokio::select! {
                _ = &mut notified => {}
                _ = &mut closed => {}
            }
        }
    }
}
