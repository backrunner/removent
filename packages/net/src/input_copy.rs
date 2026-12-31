//! One best-effort copy after the reliable write. Never duplicate the
//! injection itself, or wait for the copy to send the original.
use crate::{ControlItem, ControlSource, NetError, Result, RvpConnection};
use futures::StreamExt;
use removent_proto::{
    ControlMsg,
    input_copy::{self, MAX_EVENTS},
};
use std::{collections::VecDeque, time::Duration};
use tokio::{sync::mpsc, time::Instant};

const SPACING: Duration = Duration::from_millis(5);
const MIN_INTERVAL: Duration = Duration::from_millis(25);
const MAX_AGE: Duration = Duration::from_millis(25);
const MAX_AHEAD: usize = 32;

struct Event {
    seq: u64,
    msg: ControlMsg,
    at: Instant,
}

pub(crate) struct Ticket(mpsc::Sender<Event>, Event);
impl Ticket {
    pub(crate) fn written(self) {
        let _ = self.0.try_send(self.1);
    }
}

pub(crate) struct Sender {
    conn: RvpConnection,
    seq: u64,
    lost: u64,
    last_loss: Option<Instant>,
    tx: mpsc::Sender<Event>,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for Sender {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Sender {
    pub(crate) fn new(conn: RvpConnection) -> Option<Self> {
        if conn.is_tcp() {
            return None;
        }
        let (tx, rx) = mpsc::channel(MAX_EVENTS);
        let task = tokio::spawn(send_copies(conn.clone(), rx));
        Some(Self {
            conn,
            seq: 0,
            lost: 0,
            last_loss: None,
            tx,
            task,
        })
    }

    pub(crate) fn prepare(&mut self, msg: &ControlMsg) -> Option<Ticket> {
        if !input_copy::ordered(msg) {
            return None;
        }
        self.seq = self.seq.checked_add(1)?;
        if !input_copy::eligible(msg) {
            return None;
        }
        // Gamepad snapshots have a continuous real-time deadline. Send a
        // bounded early copy now, without delaying or replacing the stream.
        // The receiver's common sequence also covers keyboard/mouse barriers.
        if matches!(msg, ControlMsg::Gamepad(_)) {
            if self.conn.inner().queued_media_bytes() <= 4096
                && let Some(wire) = input_copy::encode(self.seq, std::slice::from_ref(msg))
            {
                let _ = self.conn.inner().send_datagram(wire.into());
            }
            return None;
        }
        let path = self.conn.inner().stats().path;
        let at = Instant::now();
        if path.lost_packets > self.lost {
            self.last_loss = Some(at);
        }
        self.lost = path.lost_packets;
        let lossy = self
            .last_loss
            .is_some_and(|t| at.duration_since(t) < Duration::from_secs(3));
        if !needs_copy(path.min_rtt, path.rtt, lossy) {
            return None;
        }
        Some(Ticket(
            self.tx.clone(),
            Event {
                seq: self.seq,
                msg: msg.clone(),
                at,
            },
        ))
    }
}

fn needs_copy(base: Duration, current: Duration, recent_loss: bool) -> bool {
    base >= Duration::from_millis(120) || (recent_loss && current >= Duration::from_millis(25))
}

async fn send_copies(conn: RvpConnection, mut rx: mpsc::Receiver<Event>) {
    let mut next = Instant::now();
    while let Some(first) = rx.recv().await {
        // Avoid coalescing the copy into the same QUIC packet as the original.
        tokio::time::sleep_until((Instant::now() + SPACING).max(next)).await;
        if first.at.elapsed() > MAX_AGE {
            continue;
        }
        let seq = first.seq;
        let mut batch = vec![first.msg];
        while batch.len() < MAX_EVENTS
            && let Ok(event) = rx.try_recv()
        {
            if Some(event.seq) != seq.checked_add(batch.len() as u64) {
                break;
            }
            batch.push(event.msg);
        }
        let Some(packet) = input_copy::encode(seq, &batch) else {
            continue;
        };
        if conn.inner().queued_media_bytes() > 4096 {
            continue;
        }
        next = Instant::now() + MIN_INTERVAL;
        let _ = tokio::time::timeout(
            Duration::from_millis(2),
            conn.inner().send_datagram_wait(packet.into()),
        )
        .await;
    }
}

#[derive(Default)]
struct Order {
    reliable: u64,
    ahead: VecDeque<ControlMsg>,
    ready: VecDeque<ControlMsg>,
}

impl Order {
    fn accept(&mut self, wire: &[u8]) {
        let Some((first, events)) = input_copy::decode(wire) else {
            return;
        };
        let next = self
            .reliable
            .saturating_add(self.ahead.len() as u64)
            .saturating_add(1);
        if first > next || !self.ready.is_empty() {
            return;
        }
        let skip = (next - first).min(events.len() as u64) as usize;
        self.ready.extend(
            events
                .into_iter()
                .skip(skip)
                .take(MAX_AHEAD - self.ahead.len()),
        );
    }

    fn early(&mut self) -> Option<ControlItem> {
        let event = self.ready.pop_front()?;
        self.ahead.push_back(event.clone());
        Some(ControlItem::Msg(Box::new(event)))
    }

    fn original(&mut self, item: ControlItem) -> Result<Option<ControlItem>> {
        if let ControlItem::Msg(msg) = &item
            && !input_copy::ordered(msg)
        {
            return Ok(Some(item));
        }
        self.reliable = self
            .reliable
            .checked_add(1)
            .ok_or_else(|| NetError::Framing("input sequence exhausted".into()))?;
        if let Some(expected) = self.ahead.pop_front() {
            if !matches!(&item, ControlItem::Msg(msg) if **msg == expected) {
                return Err(NetError::Framing(
                    "input copy disagrees with control stream".into(),
                ));
            }
            return Ok(None);
        }
        Ok(Some(item))
    }
}

pub(crate) struct Receiver {
    conn: RvpConnection,
    order: Order,
}

impl Receiver {
    pub(crate) fn new(conn: RvpConnection) -> Option<Self> {
        (!conn.is_tcp()).then_some(Self {
            conn,
            order: Order::default(),
        })
    }

    pub(crate) async fn next(&mut self, stream: &mut ControlSource) -> Option<Result<ControlItem>> {
        loop {
            if let Some(event) = self.order.early() {
                return Some(Ok(event));
            }
            tokio::select! {
                biased;
                item = stream.next() => match item? {
                    Ok(item) => match self.order.original(item) {
                        Ok(None) => continue,
                        result => return result.transpose(),
                    },
                    Err(e) => return Some(Err(e)),
                },
                packet = self.conn.inner().read_datagram() => match packet {
                    Ok(wire) => self.order.accept(&wire),
                    Err(e) => return Some(Err(e.into())),
                },
            }
        }
    }
}

#[cfg(test)]
mod tests;
