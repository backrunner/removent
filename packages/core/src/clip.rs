//! Clipboard sync: abstract bridge + outbound polling + inbound apply (architecture.md §7.3).
//!
//! Each side holds a local [`TextClipboard`] (an NSPasteboard wrapper on real
//! machines, an in-memory implementation in tests); remote writes are prevented
//! from looping back via a suppressed change count and serialized access.

use removent_proto::{ClipFormat, ControlMsg};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use tokio::sync::mpsc::Sender;

/// Text clipboard abstraction.
pub trait TextClipboard: Send + Sync {
    fn change_count(&self) -> Result<u64, String>;
    fn read(&self) -> Result<String, String>;
    fn write(&self, text: &str) -> Result<(), String>;
    /// Optional wake handle signaled when local clipboard content changes out-of-band,
    /// allowing the poller to dispatch updates immediately without waiting for the next tick.
    fn change_notify(&self) -> Option<Arc<tokio::sync::Notify>> {
        None
    }
    /// Whether a forced pre-paste snapshot should be taken before forwarding a paste
    /// shortcut (`Cmd+V` / `Ctrl+V`). Direct OS bridges default to `true`; push-based
    /// mirror bridges return `true` only when a local update has not yet been acknowledged
    /// by the peer (`acked_cc`), avoiding overwriting remote non-text or pre-existing
    /// clipboard contents with an empty or stale mirror.
    fn should_force_paste_snapshot(&self, _acked_cc: u64) -> bool {
        true
    }
}

/// In-memory clipboard for tests / headless environments.
#[derive(Default)]
pub struct MemoryClipboard {
    inner: std::sync::Mutex<(u64, String)>,
}

impl MemoryClipboard {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }
}

impl TextClipboard for MemoryClipboard {
    fn change_count(&self) -> Result<u64, String> {
        Ok(self.inner.lock().unwrap().0)
    }
    fn read(&self) -> Result<String, String> {
        Ok(self.inner.lock().unwrap().1.clone())
    }
    fn write(&self, text: &str) -> Result<(), String> {
        let mut g = self.inner.lock().unwrap();
        g.0 += 1;
        g.1 = text.to_string();
        Ok(())
    }
}

/// Clipboard payloads are otherwise bounded only by the 8 MiB frame limit; cap sync
/// payloads well below that and drop oversized content instead of queueing it on the
/// control channel.
pub const MAX_CLIPBOARD_BYTES: usize = 4 * 1024 * 1024;

/// Session-level sync state.
pub struct ClipSyncState {
    pub seq: AtomicU32,
    /// Serialize snapshots and remote writes, including suppression registration.
    access: Mutex<()>,
    /// Count of "from remote" writes to the local clipboard, skipped by the poller.
    pub suppress_cc: AtomicU64,
    /// Last seen local change count.
    pub last_seen_cc: AtomicU64,
    /// Highest local change count whose `ClipboardSync` has been acknowledged by the peer.
    acked_cc: AtomicU64,
    /// Bounded in-flight `(seq, cc)` pairs awaiting `ClipboardAck`.
    in_flight: Mutex<std::collections::VecDeque<(u32, u64)>>,
}

impl ClipSyncState {
    pub fn new(local: &dyn TextClipboard) -> Self {
        let cc = local.change_count().unwrap_or(0);
        Self {
            seq: AtomicU32::new(0),
            access: Mutex::new(()),
            suppress_cc: AtomicU64::new(0),
            last_seen_cc: AtomicU64::new(cc),
            acked_cc: AtomicU64::new(0),
            in_flight: Mutex::new(std::collections::VecDeque::new()),
        }
    }
    /// Record peer acknowledgement of a previously emitted clipboard sequence.
    pub fn note_ack(&self, seq: u32) {
        let mut in_flight = self.in_flight.lock().unwrap();
        if let Some(pos) = in_flight.iter().position(|(s, _)| *s == seq) {
            let (_, cc) = in_flight.remove(pos).unwrap();
            let acked = self.acked_cc.fetch_max(cc, Ordering::SeqCst).max(cc);
            in_flight.retain(|(_, c)| *c > acked);
        }
    }
    /// Highest local change count acknowledged by the peer.
    pub fn acked_change_count(&self) -> u64 {
        self.acked_cc.load(Ordering::SeqCst)
    }
    /// Capture a stable text snapshot. A paste forces a snapshot even if the
    /// content predates this connection or was already received from the peer.
    pub fn snapshot(
        &self,
        local: &dyn TextClipboard,
        force: bool,
    ) -> Result<Option<ControlMsg>, String> {
        let _access = self.access.lock().unwrap();
        for _ in 0..3 {
            let cc = local.change_count()?;
            if !force
                && (cc == self.suppress_cc.load(Ordering::SeqCst)
                    || cc == self.last_seen_cc.load(Ordering::SeqCst))
            {
                self.last_seen_cc.store(cc, Ordering::SeqCst);
                return Ok(None);
            }
            let text = local.read();
            if local.change_count()? != cc {
                continue;
            }
            self.last_seen_cc.store(cc, Ordering::SeqCst);
            let text = text?;
            if !force && text.is_empty() {
                return Ok(None);
            }
            if text.len() > MAX_CLIPBOARD_BYTES {
                return Err("clipboard content exceeds cap".into());
            }
            let seq = self.seq.fetch_add(1, Ordering::SeqCst);
            {
                let mut in_flight = self.in_flight.lock().unwrap();
                if in_flight.len() >= 32 {
                    in_flight.pop_front();
                }
                in_flight.push_back((seq, cc));
            }
            return Ok(Some(ControlMsg::ClipboardSync {
                seq,
                format: ClipFormat::TextUtf8,
                data: text.into_bytes(),
            }));
        }
        Err("clipboard changed during snapshot".into())
    }
}

/// Outbound polling task: local clipboard change → ClipboardSync message to the peer.
pub fn spawn_clipboard_poller(
    local: Arc<dyn TextClipboard>,
    state: Arc<ClipSyncState>,
    cmd_tx: Sender<ControlMsg>,
    interval_ms: u64,
) -> tokio::task::JoinHandle<()> {
    let notify = local.change_notify();
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(std::time::Duration::from_millis(interval_ms));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            match &notify {
                Some(notify) => {
                    tokio::select! {
                        _ = tick.tick() => {}
                        _ = notify.notified() => {}
                    }
                }
                None => {
                    tick.tick().await;
                }
            }
            let Ok(Some(msg)) = state.snapshot(local.as_ref(), false) else {
                continue;
            };
            if cmd_tx.send(msg).await.is_err() {
                return;
            }
        }
    })
}

/// Inbound apply: write remote text into the local clipboard and register the suppress count.
pub fn apply_incoming(
    local: &dyn TextClipboard,
    state: &ClipSyncState,
    text: &[u8],
) -> Result<(), String> {
    // Enforce the same cap as the outbound poller; inbound frames can otherwise
    // carry close to the 8 MiB frame limit straight into the local clipboard.
    if text.len() > MAX_CLIPBOARD_BYTES {
        return Err(format!(
            "clipboard content exceeds cap: {} bytes",
            text.len()
        ));
    }
    let Ok(text) = std::str::from_utf8(text) else {
        return Err("non-utf8 clipboard".into());
    };
    let _access = state.access.lock().unwrap();
    local.write(text)?;
    // Native bridges may increment changeCount more than once. Read the actual
    // count under the poller's lock, and suppress only if this is still our text.
    // A concurrent local copy of different content must remain observable.
    let cc = local.change_count()?;
    if local.read().is_ok_and(|value| value == text) && local.change_count()? == cc {
        state.suppress_cc.store(cc, Ordering::SeqCst);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn poller_detects_local_change_and_emits_sync() {
        let local = MemoryClipboard::new();
        local.write("v0").unwrap();
        let state = Arc::new(ClipSyncState::new(local.as_ref()));
        let (tx, mut rx) = tokio::sync::mpsc::channel(8);
        let _h = spawn_clipboard_poller(local.clone(), state.clone(), tx, 20);

        local.write("hello").unwrap();
        let msg = tokio::time::timeout(std::time::Duration::from_secs(2), rx.recv())
            .await
            .expect("poll timeout")
            .expect("channel open");
        let ControlMsg::ClipboardSync { seq, format, data } = msg else {
            panic!("wrong msg");
        };
        assert_eq!(format, ClipFormat::TextUtf8);
        assert_eq!(data, b"hello");
        assert_eq!(seq, 0);
    }

    #[test]
    fn incoming_write_sets_suppress() {
        let local = MemoryClipboard::new();
        let state = ClipSyncState::new(local.as_ref());
        apply_incoming(local.as_ref(), &state, b"remote-text").unwrap();
        assert_eq!(local.read().unwrap(), "remote-text");
        // The poller skips exactly our own write.
        assert_eq!(state.suppress_cc.load(Ordering::SeqCst), 1);
        assert_eq!(local.change_count().unwrap(), 1);
        // After applying again with the correct suppress value, the poller will not echo it back.
        apply_incoming(local.as_ref(), &state, b"second").unwrap();
        assert_eq!(local.read().unwrap(), "second");
        assert_eq!(state.suppress_cc.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn incoming_over_cap_is_rejected() {
        let local = MemoryClipboard::new();
        let state = ClipSyncState::new(local.as_ref());
        let big = vec![b'x'; MAX_CLIPBOARD_BYTES + 1];
        assert!(apply_incoming(local.as_ref(), &state, &big).is_err());
        // The local clipboard is left untouched.
        assert_eq!(local.read().unwrap(), "");
    }
    #[test]
    fn forced_snapshot_includes_existing_and_empty_text() {
        let local = MemoryClipboard::new();
        local.write("连接前复制\n中文 🚀").unwrap();
        let state = ClipSyncState::new(local.as_ref());
        assert!(state.snapshot(local.as_ref(), false).unwrap().is_none());
        let Some(ControlMsg::ClipboardSync { data, .. }) =
            state.snapshot(local.as_ref(), true).unwrap()
        else {
            panic!()
        };
        assert_eq!(String::from_utf8(data).unwrap(), "连接前复制\n中文 🚀");
        local.write("").unwrap();
        let Some(ControlMsg::ClipboardSync { data, .. }) =
            state.snapshot(local.as_ref(), true).unwrap()
        else {
            panic!()
        };
        assert!(data.is_empty());
    }

    struct MultiChangeClipboard {
        inner: Arc<MemoryClipboard>,
        concurrent_copy: bool,
    }
    impl TextClipboard for MultiChangeClipboard {
        fn change_count(&self) -> Result<u64, String> {
            self.inner.change_count()
        }
        fn read(&self) -> Result<String, String> {
            self.inner.read()
        }
        fn write(&self, text: &str) -> Result<(), String> {
            self.inner.write("")?;
            self.inner.write(text)?;
            if self.concurrent_copy {
                self.inner.write("local copy during remote write")?;
            }
            Ok(())
        }
    }

    #[test]
    fn suppression_uses_actual_write_count_and_preserves_concurrent_local_copy() {
        for concurrent_copy in [false, true] {
            let local = MultiChangeClipboard {
                inner: MemoryClipboard::new(),
                concurrent_copy,
            };
            let state = ClipSyncState::new(&local);
            apply_incoming(&local, &state, b"remote").unwrap();
            let snapshot = state.snapshot(&local, false).unwrap();
            if concurrent_copy {
                let Some(ControlMsg::ClipboardSync { data, .. }) = snapshot else {
                    panic!("local copy lost")
                };
                assert_eq!(data, b"local copy during remote write");
            } else {
                assert!(snapshot.is_none(), "remote text must not echo");
                assert_eq!(state.suppress_cc.load(Ordering::SeqCst), 2);
            }
        }
    }

    #[test]
    fn malformed_or_oversized_text_never_changes_clipboard() {
        let local = MemoryClipboard::new();
        local.write("keep").unwrap();
        let state = ClipSyncState::new(local.as_ref());
        assert!(apply_incoming(local.as_ref(), &state, &[0xff]).is_err());
        assert_eq!(local.read().unwrap(), "keep");
        local.write(&"x".repeat(MAX_CLIPBOARD_BYTES + 1)).unwrap();
        assert!(state.snapshot(local.as_ref(), true).is_err());
    }

    struct NotifyingClipboard {
        inner: Arc<MemoryClipboard>,
        notify: Arc<tokio::sync::Notify>,
    }

    impl TextClipboard for NotifyingClipboard {
        fn change_count(&self) -> Result<u64, String> {
            self.inner.change_count()
        }
        fn read(&self) -> Result<String, String> {
            self.inner.read()
        }
        fn write(&self, text: &str) -> Result<(), String> {
            self.inner.write(text)?;
            self.notify.notify_one();
            Ok(())
        }
        fn change_notify(&self) -> Option<Arc<tokio::sync::Notify>> {
            Some(self.notify.clone())
        }
    }

    #[tokio::test]
    async fn poller_wakes_immediately_on_change_notify() {
        let clip = Arc::new(NotifyingClipboard {
            inner: MemoryClipboard::new(),
            notify: Arc::new(tokio::sync::Notify::new()),
        });
        let state = Arc::new(ClipSyncState::new(clip.as_ref()));
        let (tx, mut rx) = tokio::sync::mpsc::channel(8);
        // Use a very long interval so only the Notify wake can deliver in time.
        let handle = spawn_clipboard_poller(clip.clone(), state.clone(), tx, 60_000);
        tokio::task::yield_now().await;
        clip.write("instant push").unwrap();
        let msg = tokio::time::timeout(std::time::Duration::from_millis(500), rx.recv())
            .await
            .expect("notify wake timed out")
            .expect("channel open");
        let ControlMsg::ClipboardSync { seq, data, .. } = msg else {
            panic!("wrong msg");
        };
        assert_eq!(data, b"instant push");
        assert_eq!(state.acked_change_count(), 0);
        state.note_ack(seq);
        assert_eq!(state.acked_change_count(), 1);
        handle.abort();
    }

    #[test]
    fn clip_sync_state_tracks_acked_change_counts_across_superseded_snapshots() {
        let local = MemoryClipboard::new();
        let state = ClipSyncState::new(local.as_ref());
        local.write("first").unwrap();
        let Some(ControlMsg::ClipboardSync { seq: seq1, .. }) =
            state.snapshot(local.as_ref(), false).unwrap()
        else {
            panic!()
        };
        local.write("second").unwrap();
        let Some(ControlMsg::ClipboardSync { seq: seq2, .. }) =
            state.snapshot(local.as_ref(), false).unwrap()
        else {
            panic!()
        };
        assert_eq!(state.acked_change_count(), 0);
        // Acking the newer snapshot advances acked_change_count past superseded ones.
        state.note_ack(seq2);
        assert_eq!(state.acked_change_count(), 2);
        // Late/duplicate ack for seq1 does not regress acked_change_count.
        state.note_ack(seq1);
        assert_eq!(state.acked_change_count(), 2);
    }
}
