//! Clipboard snapshots use separate low-priority bidi streams after session
//! negotiation. A multi-megabyte paste must not precede key-up on the input stream.
use crate::{ControlItem, ControlSource, NetError, Result, RvpConnection};
use futures::StreamExt;
use removent_proto::{ControlDecodeOutcome, ControlMsg, decode_control, encode_control};
use std::time::Duration;
use tokio::sync::{mpsc, watch};

const MAGIC: &[u8; 4] = b"CLP1";
const TIMEOUT: Duration = Duration::from_secs(30);
const MAX_WIRE: usize = removent_core::clip::MAX_CLIPBOARD_BYTES + 128;
#[derive(Clone)]
pub struct ClipboardSender {
    snapshots: watch::Sender<Option<ControlMsg>>,
    reliable: mpsc::Sender<ControlMsg>,
}

impl ClipboardSender {
    /// Paste snapshots must survive replacement of the background sync slot.
    /// The caller waits for the peer's ClipboardAck before sending the key.
    pub async fn send_reliable(&self, message: ControlMsg) -> Result<()> {
        if !valid_snapshot(&message) {
            return Err(NetError::Rejected("invalid clipboard snapshot".into()));
        }
        self.reliable
            .send(message)
            .await
            .map_err(|_| NetError::Rejected("clipboard sender closed".into()))
    }
}

pub struct ClipboardReader {
    input_copy: Option<crate::input_copy::Receiver>,
    incoming: mpsc::Receiver<ControlMsg>,
    tasks: Vec<tokio::task::JoinHandle<()>>,
}

impl Drop for ClipboardReader {
    fn drop(&mut self) {
        for task in &self.tasks {
            task.abort();
        }
    }
}

impl ClipboardReader {
    /// The session must already have accepted its control/pairing streams.
    pub fn new(connection: RvpConnection) -> (Self, ClipboardSender) {
        Self::with_automation(connection, None)
    }

    pub fn with_automation(
        connection: RvpConnection,
        automation: Option<mpsc::Sender<crate::automation::Incoming>>,
    ) -> (Self, ClipboardSender) {
        let (outgoing, mut snapshots) = watch::channel(None::<ControlMsg>);
        let (reliable, mut paste) = mpsc::channel::<ControlMsg>(1);
        let (incoming_tx, incoming) = mpsc::channel(1);
        let conn = connection.clone();
        let sender = tokio::spawn(async move {
            let mut paste_seq: Option<u32> = None;
            loop {
                let (message, reliable) = tokio::select! {
                    biased;
                    Some(message) = paste.recv() => (message, true),
                    result = snapshots.changed() => {
                        if result.is_err() { break; }
                        let Some(message) = snapshots.borrow_and_update().clone() else { continue };
                        (message, false)
                    }
                };
                let ControlMsg::ClipboardSync { seq, .. } = &message else {
                    continue;
                };
                // A poll snapshot can have been queued before a forced paste but
                // reach this task later. Never let it overwrite the pasted text.
                if !reliable && paste_seq.is_some_and(|last| (*seq).wrapping_sub(last) as i32 <= 0)
                {
                    continue;
                }
                if reliable {
                    paste_seq = Some(*seq);
                }
                let Ok(wire) = encode_control(&message) else {
                    continue;
                };
                let Ok((mut send, _recv)) = conn.inner().open_bi().await else {
                    break;
                };
                let _ = send.set_priority(-20);
                let write = async {
                    send.write_all(MAGIC)
                        .await
                        .map_err(|e| NetError::Framing(e.to_string()))?;
                    crate::session::write_media(&mut send, &wire).await?;
                    send.finish()
                        .map_err(|e| NetError::Framing(e.to_string()))?;
                    send.stopped()
                        .await
                        .map_err(|e| NetError::Framing(e.to_string()))?;
                    Ok::<_, NetError>(())
                };
                if !matches!(tokio::time::timeout(TIMEOUT, write).await, Ok(Ok(()))) {
                    let _ = send.reset(0u32.into());
                    tracing::warn!("clipboard transfer expired; keeping input session alive");
                }
            }
        });
        let receiver = tokio::spawn(async move {
            let mut readers = tokio::task::JoinSet::new();
            let clip_read = std::sync::Arc::new(tokio::sync::Mutex::new(()));
            loop {
                tokio::select! {
                    result = connection.inner().accept_bi(), if readers.len() < 8 => {
                        let Ok((mut send, mut recv)) = result else { break };
                        let incoming_tx = incoming_tx.clone();
                        let automation = automation.clone();
                        let clip_read = clip_read.clone();
                        readers.spawn(async move {
                            let mut magic = [0; 4];
                            if !matches!(tokio::time::timeout(Duration::from_secs(3), recv.read_exact(&mut magic)).await, Ok(Ok(()))) {
                                return;
                            }
                            if &magic == removent_proto::automation::MAGIC {
                                if let Some(tx) = automation {
                                    let _ = tx.try_send(crate::automation::Incoming { send, recv });
                                } else {
                                    let _ = send.reset(1u32.into());
                                    let _ = recv.stop(1u32.into());
                                }
                                return;
                            }
                            if &magic != MAGIC { return; }
                            let read = async {
                                // Serialize complete clipboard snapshots while automation bypasses this lane.
                                let _guard = clip_read.lock().await;
                                let wire = recv.read_to_end(MAX_WIRE).await.ok()?;
                                let (ControlDecodeOutcome::Msg(message), used) = decode_control(&wire).ok()? else { return None };
                                if used != wire.len() || !valid_snapshot(&message) { return None; }
                                let _ = incoming_tx.send(*message).await;
                                Some(())
                            };
                            if !matches!(tokio::time::timeout(TIMEOUT, read).await, Ok(Some(()))) {
                                let _ = recv.stop(0u32.into());
                            }
                        });
                    }
                    _ = readers.join_next(), if !readers.is_empty() => {},
                }
            }
        });
        (
            Self {
                incoming,
                input_copy: None,
                tasks: vec![sender, receiver],
            },
            ClipboardSender {
                snapshots: outgoing,
                reliable,
            },
        )
    }

    /// The out-of-band clipboard inbox has no control-stream sequence number.
    pub fn enable_input_copies(&mut self, conn: RvpConnection) {
        self.input_copy = crate::input_copy::Receiver::new(conn);
    }

    pub async fn next(&mut self, control: &mut ControlSource) -> Option<Result<ControlItem>> {
        tokio::select! {
            item = async {
                match &mut self.input_copy {
                    Some(rx)=>rx.next(control).await,
                    None=>control.next().await,
                }
            } => item,
            Some(message) = self.incoming.recv() => Some(Ok(ControlItem::Msg(Box::new(message)))),
        }
    }
}

pub fn enqueue(sender: &ClipboardSender, message: ControlMsg) -> Result<()> {
    if !valid_snapshot(&message) {
        return Err(NetError::Rejected("invalid clipboard snapshot".into()));
    }
    // Only the newest unsent snapshot matters; in-flight transfer stays bounded.
    sender.snapshots.send_replace(Some(message));
    Ok(())
}

fn valid_snapshot(message: &ControlMsg) -> bool {
    matches!(message, ControlMsg::ClipboardSync { data, .. } if data.len() <= removent_core::clip::MAX_CLIPBOARD_BYTES)
}
