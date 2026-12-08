use super::Attempt;
use removent_core::TextClipboard;
use std::sync::{Arc, Mutex};
use tokio::sync::Notify;

#[derive(Default)]
struct MobileClipboardInner {
    change_count: u64,
    text: Option<String>,
    /// Change count of the most recent local write pushed from the mobile UI.
    /// Cleared whenever remote clipboard content supersedes it.
    local_cc: Option<u64>,
}

/// Mobile clipboard bridge connecting `removent_client`'s `TextClipboard`
/// lifecycle to the poll-based FFI boundary:
///
/// - Inbound remote updates (`TextClipboard::write`) publish immediately to
///   `State.remote_clipboard` with a coalesced `{"type": "clipboard"}` event so
///   the iOS/Android frontend can write to the system pasteboard right away.
/// - Outbound local updates (`set_local`) increment `change_count` and wake the
///   outbound poller via `Notify` immediately without emitting a remote event.
/// - Pre-paste forced snapshots only run when a local update has not yet been
///   acknowledged by the host (`local_cc > acked_cc`), preventing paste keys
///   from wiping remote non-text or pre-existing clipboard data.
pub(super) struct MobileClipboard {
    inner: Mutex<MobileClipboardInner>,
    notify: Arc<Notify>,
    attempt: Attempt,
}

impl MobileClipboard {
    pub(super) fn new(attempt: Attempt) -> Arc<Self> {
        Arc::new(Self {
            inner: Mutex::new(MobileClipboardInner::default()),
            notify: Arc::new(Notify::new()),
            attempt,
        })
    }

    pub(super) fn set_local(&self, text: &str) {
        {
            let mut inner = self.inner.lock().unwrap();
            inner.change_count += 1;
            inner.text = Some(text.to_string());
            inner.local_cc = Some(inner.change_count);
        }
        self.notify.notify_one();
    }

    pub(super) fn read_latest(&self) -> Option<String> {
        self.inner.lock().unwrap().text.clone()
    }

    /// Returns local clipboard text that was written by the mobile UI but has not yet
    /// been acknowledged by the remote host, so seamless recovery can replay it without
    /// re-reading the OS pasteboard.
    pub(super) fn unacked_local_text(&self, acked_cc: u64) -> Option<String> {
        let inner = self.inner.lock().unwrap();
        if inner.local_cc.is_some_and(|lcc| lcc > acked_cc) {
            inner.text.clone()
        } else {
            None
        }
    }
}

impl TextClipboard for MobileClipboard {
    fn change_count(&self) -> Result<u64, String> {
        Ok(self.inner.lock().unwrap().change_count)
    }

    fn read(&self) -> Result<String, String> {
        self.inner
            .lock()
            .unwrap()
            .text
            .clone()
            .ok_or_else(|| "clipboard empty".to_string())
    }

    fn write(&self, text: &str) -> Result<(), String> {
        let incoming = text.to_string();
        {
            let mut inner = self.inner.lock().unwrap();
            inner.change_count += 1;
            inner.text = Some(incoming.clone());
            inner.local_cc = None;
        }
        self.attempt.remote_clipboard(incoming);
        Ok(())
    }

    fn change_notify(&self) -> Option<Arc<Notify>> {
        Some(self.notify.clone())
    }

    fn should_force_paste_snapshot(&self, acked_cc: u64) -> bool {
        self.inner
            .lock()
            .unwrap()
            .local_cc
            .is_some_and(|lcc| lcc > acked_cc)
    }
}
