use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
#[cfg(unix)]
use std::os::unix::{fs::OpenOptionsExt, fs::PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use tracing_subscriber::fmt::MakeWriter;

pub(super) const MAX_EVENT_BYTES: usize = 64 * 1024;
const TRUNCATED: &[u8] = b" [truncated]\n";
const DEDUP_WINDOW: Duration = Duration::from_secs(10);

pub(super) fn append_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut raw = path.as_os_str().to_os_string();
    raw.push(suffix);
    PathBuf::from(raw)
}

pub(super) fn private_dir(path: &Path) -> io::Result<()> {
    fs::create_dir_all(path)?;
    #[cfg(unix)]
    fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
    Ok(())
}

pub(super) fn private_file(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.append(true).create(true);
    // Windows byte-range locks require read or write access, not append-only.
    // The same helper opens the log's inter-process lock descriptor.
    #[cfg(windows)]
    options.read(true);
    #[cfg(unix)]
    options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    let file = options.open(path)?;
    #[cfg(unix)]
    file.set_permissions(fs::Permissions::from_mode(0o600))?;
    Ok(file)
}

/// A fresh descriptor per acquisition also serializes independent threads in one process.
pub(super) fn lock_file(path: &Path) -> io::Result<File> {
    let file = private_file(path)?;
    file.lock()?;
    Ok(file)
}

/// Enforce 0600 permissions and bound an existing log file in place to its newest
/// `max_bytes` tail on a clean line/UTF-8 boundary. Preserving the inode keeps
/// `O_APPEND` descriptors (such as launchd StandardErrorPath) valid.
pub(super) fn compact_file_in_place(path: &Path, max_bytes: u64) -> io::Result<()> {
    let meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Err(io::Error::other("refusing non-regular log file"));
    }
    let mut options = OpenOptions::new();
    options.read(true).write(true);
    #[cfg(unix)]
    options.custom_flags(libc::O_NOFOLLOW);
    let mut file = options.open(path)?;
    #[cfg(unix)]
    file.set_permissions(fs::Permissions::from_mode(0o600))?;
    let len = file.metadata()?.len();
    if len <= max_bytes {
        return Ok(());
    }
    if max_bytes == 0 {
        return file.set_len(0);
    }
    let base_offset = len - max_bytes;
    file.seek(SeekFrom::Start(base_offset))?;
    let mut probe = vec![0u8; (max_bytes.min(MAX_EVENT_BYTES as u64)) as usize];
    let probe_len = file.read(&mut probe)?;
    let probe = &probe[..probe_len];
    let delta = match probe.iter().position(|&b| b == b'\n') {
        Some(pos) if (base_offset + pos as u64 + 1) < len => pos as u64 + 1,
        _ => {
            let mut idx = 0;
            while idx < probe.len() && (probe[idx] & 0b1100_0000) == 0b1000_0000 {
                idx += 1;
            }
            idx as u64
        }
    };
    let mut read_pos = base_offset + delta;
    let mut write_pos = 0u64;
    let mut buf = vec![0u8; MAX_EVENT_BYTES];
    while read_pos < len {
        file.seek(SeekFrom::Start(read_pos))?;
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        file.seek(SeekFrom::Start(write_pos))?;
        file.write_all(&buf[..n])?;
        read_pos += n as u64;
        write_pos += n as u64;
    }
    file.set_len(write_pos)?;
    file.flush()
}

/// Compact existing active/backup files and prune excess backups for `base_log`
/// without creating `base_log` when it does not already exist.
pub(super) fn maintain_component_files(
    base_log: &Path,
    max_bytes: u64,
    backups: usize,
) -> io::Result<()> {
    let Some(dir) = base_log.parent() else {
        return Ok(());
    };
    compact_file_in_place(base_log, max_bytes)?;
    for index in 1..=backups {
        let _ = compact_file_in_place(&append_suffix(base_log, &format!(".{index}")), max_bytes);
    }
    if let Some(prefix) = base_log
        .file_name()
        .and_then(|n| n.to_str())
        .map(|n| format!("{n}."))
        && let Ok(entries) = fs::read_dir(dir)
    {
        for entry in entries.flatten() {
            if let Some(name) = entry.file_name().to_str()
                && let Some(suffix) = name.strip_prefix(&prefix)
                && let Ok(index) = suffix.parse::<usize>()
                && index > backups
            {
                let _ = fs::remove_file(entry.path());
            }
        }
    }
    Ok(())
}

struct DedupState {
    last_signature: Vec<u8>,
    suppressed: u64,
    window_started: Instant,
}

impl Default for DedupState {
    fn default() -> Self {
        Self {
            last_signature: Vec::new(),
            suppressed: 0,
            window_started: Instant::now(),
        }
    }
}

/// Normalize a formatted log line so identical consecutive events coalesce even
/// as timestamps advance or async tasks hop across worker threads.
fn event_signature(bytes: &[u8]) -> Vec<u8> {
    let mut rest = bytes;
    if rest.len() > 20
        && rest[..4].iter().all(u8::is_ascii_digit)
        && rest[4] == b'-'
        && let Some(space) = rest[..rest.len().min(40)].iter().position(|&b| b == b' ')
        && rest[space - 1] == b'Z'
    {
        rest = &rest[space..];
        while rest.first() == Some(&b' ') {
            rest = &rest[1..];
        }
        if let Some(level_end) = rest.iter().position(|&b| b == b' ') {
            let level = &rest[..level_end];
            if matches!(level, b"TRACE" | b"DEBUG" | b"INFO" | b"WARN" | b"ERROR") {
                let mut after_level = &rest[level_end..];
                while after_level.first() == Some(&b' ') {
                    after_level = &after_level[1..];
                }
                if after_level.starts_with(b"ThreadId(")
                    && let Some(close) = after_level.iter().position(|&b| b == b')')
                {
                    let mut after_tid = &after_level[close + 1..];
                    while after_tid.first() == Some(&b' ') {
                        after_tid = &after_tid[1..];
                    }
                    let mut normalized = Vec::with_capacity(level.len() + 1 + after_tid.len());
                    normalized.extend_from_slice(level);
                    normalized.push(b' ');
                    normalized.extend_from_slice(after_tid);
                    return normalized;
                }
            }
        }
    }
    rest.to_vec()
}

pub(super) struct RollingLog {
    pub(super) path: PathBuf,
    max_bytes: u64,
    backups: usize,
    write_failed: AtomicBool,
    dedup: Mutex<DedupState>,
}

impl RollingLog {
    pub(super) fn new(path: PathBuf, max_bytes: u64, backups: usize) -> io::Result<Self> {
        let dir = path
            .parent()
            .ok_or_else(|| io::Error::other("missing log directory"))?;
        private_dir(dir)?;
        let log = Self {
            path,
            max_bytes,
            backups,
            write_failed: AtomicBool::new(false),
            dedup: Mutex::new(DedupState::default()),
        };
        log.maintain_existing()?;
        Ok(log)
    }

    pub(super) fn backup(&self, index: usize) -> PathBuf {
        append_suffix(&self.path, &format!(".{index}"))
    }

    fn lock_path(&self) -> PathBuf {
        append_suffix(&self.path, ".lock")
    }

    /// Ensure the active log exists, compact any oversized pre-existing active
    /// or backup files, enforce 0600 permissions, and prune excess backups.
    fn maintain_existing(&self) -> io::Result<()> {
        let _lock = lock_file(&self.lock_path())?;
        private_file(&self.path)?;
        maintain_component_files(&self.path, self.max_bytes, self.backups)
    }

    fn record(&self, bytes: &[u8]) -> io::Result<()> {
        let sig = event_signature(bytes);
        let mut dedup = self.dedup.lock().unwrap();
        if !dedup.last_signature.is_empty() && sig == dedup.last_signature {
            if dedup.window_started.elapsed() < DEDUP_WINDOW {
                dedup.suppressed += 1;
                return Ok(());
            }
            let prev = std::mem::replace(&mut dedup.suppressed, 0);
            dedup.window_started = Instant::now();
            if prev > 0 {
                let notice = format!("[previous log entry repeated {prev} times]\n");
                self.append_raw(notice.as_bytes())?;
            }
            return self.append_raw(bytes);
        }
        let prev = std::mem::replace(&mut dedup.suppressed, 0);
        dedup.last_signature = sig;
        dedup.window_started = Instant::now();
        if prev > 0 {
            let notice = format!("[previous log entry repeated {prev} times]\n");
            self.append_raw(notice.as_bytes())?;
        }
        self.append_raw(bytes)
    }

    fn append_raw(&self, bytes: &[u8]) -> io::Result<()> {
        let _lock = lock_file(&self.lock_path())?;
        let mut file = private_file(&self.path)?;
        let len = file.metadata()?.len();
        if len > 0 && len.saturating_add(bytes.len() as u64) > self.max_bytes {
            drop(file);
            if self.backups == 0 {
                compact_file_in_place(&self.path, 0)?;
            } else {
                if len > self.max_bytes {
                    compact_file_in_place(&self.path, self.max_bytes)?;
                }
                for index in (1..=self.backups).rev() {
                    let from = if index == 1 {
                        self.path.clone()
                    } else {
                        self.backup(index - 1)
                    };
                    match fs::rename(from, self.backup(index)) {
                        Ok(()) => {}
                        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                        Err(e) => return Err(e),
                    }
                }
            }
            file = private_file(&self.path)?;
        }
        file.write_all(bytes)
    }
}

impl Drop for RollingLog {
    fn drop(&mut self) {
        let suppressed = self
            .dedup
            .get_mut()
            .map_or(0, |state| std::mem::take(&mut state.suppressed));
        if suppressed > 0 {
            let notice = format!("[previous log entry repeated {suppressed} times]\n");
            let _ = self.append_raw(notice.as_bytes());
        }
    }
}

/// Format a whole event before taking the file lock. This prevents interleaved
/// records and bounds oversized events. Each event reaches the OS before return.
pub(super) struct LogEvent<'a> {
    log: &'a RollingLog,
    bytes: Vec<u8>,
    truncated: bool,
}

impl<'a> MakeWriter<'a> for RollingLog {
    type Writer = LogEvent<'a>;
    fn make_writer(&'a self) -> Self::Writer {
        LogEvent {
            log: self,
            bytes: Vec::new(),
            truncated: false,
        }
    }
}

impl Write for LogEvent<'_> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let available = MAX_EVENT_BYTES - TRUNCATED.len() - self.bytes.len();
        self.bytes
            .extend_from_slice(&buf[..buf.len().min(available)]);
        self.truncated |= buf.len() > available;
        Ok(buf.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Drop for LogEvent<'_> {
    fn drop(&mut self) {
        if self.truncated {
            // Truncation can cut a UTF-8 code point; keep the file valid text.
            while std::str::from_utf8(&self.bytes).is_err() && !self.bytes.is_empty() {
                self.bytes.pop();
            }
            self.bytes.extend_from_slice(TRUNCATED);
        }
        if self.bytes.is_empty() {
            return;
        }
        if let Err(error) = self.log.record(&self.bytes) {
            // Never log through tracing here: doing so recursively enters this writer.
            if !self.log.write_failed.swap(true, Ordering::Relaxed) {
                eprintln!("Removent: local log write failed: {error}");
            }
        } else {
            self.log.write_failed.store(false, Ordering::Relaxed);
        }
    }
}
