//! Settings persistence (settings.toml, FR-60).

use crate::error::Result;
use crate::paths::DataPaths;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

pub mod control;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub device_name: String,
    pub language: Language,
    pub theme: Theme,
    /// Client-side LAN discovery; independent of the local sharing service.
    pub discovery: DiscoverySettings,
    /// Controlled-side admission mode (FR-06).
    pub admission: AdmissionMode,
    pub authentication: crate::authentication::AuthenticationSettings,
    /// Service master switch (toggleable from the menu bar).
    pub host_enabled: bool,
    /// Keep the computer available while removentd runs; the display may sleep.
    /// Opt-in and independent of the sharing switch.
    pub prevent_idle_sleep: bool,
    pub host_port: u16,
    /// Opt-in legacy WindowServer capture for lock/login-window compatibility.
    /// Video/input only; requires signed-app validation on the target macOS.
    pub window_server_capture: bool,
    /// Refuse unknown/untrusted device certificates before RVP negotiation.
    pub paired_only: bool,
    /// Explicit Computer Use grant, comma-separated full client certificate fingerprints.
    pub automation_allowed_peers: String,
    /// Bundled driver, absolute local executable path, or empty to disable it.
    pub automation_cua_driver: String,
    /// Enable typed Chromium page operations through Cua Driver.
    pub automation_browser_enabled: bool,
    /// Separate certificate grants for attaching an existing Chromium profile.
    pub automation_existing_browser_peers: String,
    /// Optional legacy RFB/VNC listener for Apple Remote Desktop and other
    /// standard VNC clients. Disabled by default because RFB is LAN-only and
    /// its password authentication is intentionally legacy-compatible.
    pub vnc_enabled: bool,
    pub vnc_port: u16,
    /// Password for the local VNC compatibility listener. Empty selects RFB `None`.
    /// Remote client passwords are supplied per connection and are not persisted.
    pub vnc_password: String,
    pub audio_enabled_default: bool,
    /// Seconds to wait after the session window loses focus before clearing the remote-written clipboard; 0 = never clear (architecture.md §7.3).
    pub clipboard_clear_after_secs: u64,
    pub video_quality: QualityPreset,
    /// Update check (release.md §3).
    pub update_check_enabled: bool,
    /// Install signed upgrades automatically when no connection is active.
    pub update_auto_install: bool,
    pub update_channel: UpdateChannel,
    pub update_endpoint: String,
    #[serde(skip)]
    pub loaded_from: Option<PathBuf>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DiscoverySettings {
    pub removent: bool,
    pub vnc: bool,
    pub rdp: bool,
}

impl Default for DiscoverySettings {
    fn default() -> Self {
        Self {
            removent: true,
            vnc: false,
            rdp: false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AdmissionMode {
    AlwaysAsk,
    TrustedAuto,
    DenyAll,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Language {
    System,
    ZhCn,
    En,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Theme {
    System,
    Dark,
    Light,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum UpdateChannel {
    #[default]
    Stable,
    Beta,
}

/// FR-15 quality presets: the Auto preset's clamp upper bound (kbps, fps, scale).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum QualityPreset {
    Auto,
    Smooth,
    Balanced,
    HighQuality,
    Extreme,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            device_name: default_device_name(),
            language: Language::System,
            theme: Theme::System,
            discovery: DiscoverySettings::default(),
            admission: AdmissionMode::AlwaysAsk,
            authentication: Default::default(),
            host_enabled: true,
            prevent_idle_sleep: false,
            host_port: removent_proto::DEFAULT_PORT,
            window_server_capture: false,
            paired_only: false,
            automation_allowed_peers: String::new(),
            automation_cua_driver: String::new(),
            automation_browser_enabled: false,
            automation_existing_browser_peers: String::new(),
            vnc_enabled: false,
            vnc_port: 5900,
            vnc_password: String::new(),
            audio_enabled_default: true,
            clipboard_clear_after_secs: 60,
            video_quality: QualityPreset::Auto,
            update_check_enabled: true,
            update_auto_install: true,
            update_channel: UpdateChannel::Stable,
            update_endpoint: String::new(),
            loaded_from: None,
        }
    }
}

const DEVICE_NAME_MAX_BYTES: usize = 63;

fn normalized_default_device_name(name: &str) -> String {
    let filtered: String = name.chars().filter(|c| !c.is_control()).collect();
    let name = filtered.trim();
    let mut end = name.len().min(DEVICE_NAME_MAX_BYTES);
    while !name.is_char_boundary(end) {
        end -= 1;
    }
    let name = name[..end].trim();
    if name.is_empty() {
        "Mac".into()
    } else {
        name.into()
    }
}

fn default_device_name() -> String {
    if let Ok(name) = std::env::var("REMOVENT_DEVICE_NAME") {
        return normalized_default_device_name(&name);
    }
    #[cfg(windows)]
    return normalized_default_device_name(
        &std::env::var("COMPUTERNAME").unwrap_or_else(|_| "Windows PC".into()),
    );
    #[cfg(unix)]
    {
        // System hostname (macOS: same source as `scutil --get LocalHostName`).
        let mut buf = [0u8; 256];
        let rc = unsafe { libc::gethostname(buf.as_mut_ptr().cast(), buf.len()) };
        if rc == 0 {
            let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
            return normalized_default_device_name(&String::from_utf8_lossy(&buf[..end]));
        }
        "Removent".to_string()
    }
}

impl Settings {
    /// Non-mutating read for management tools. Malformed files are never replaced,
    /// and parse errors never include source lines that might contain credentials.
    pub fn load_strict(paths: &DataPaths) -> Result<Self> {
        let file = paths.settings_file();
        let mut settings = match std::fs::read_to_string(&file) {
            Ok(text) => toml::from_str::<Self>(&text).map_err(|_| {
                crate::CoreError::Serialization(
                    "Invalid settings.toml; repair the file before changing settings".into(),
                )
            })?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Self::default(),
            Err(error) => return Err(error.into()),
        };
        settings.loaded_from = Some(file);
        Ok(settings)
    }

    /// Read-modify-write transaction shared by the daemon and settings UI.
    pub fn update(paths: &DataPaths, edit: impl FnOnce(&mut Self)) -> Result<Self> {
        let _lock = crate::DataDirLock::acquire_blocking(&paths.root.join(".settings.lock"))?;
        let mut next = Self::load(paths)?;
        edit(&mut next);
        next.save(paths)?;
        Ok(next)
    }

    pub fn load(paths: &DataPaths) -> Result<Self> {
        let file = paths.settings_file();
        let mut s: Settings = match std::fs::read_to_string(&file) {
            Ok(txt) => match toml::from_str(&txt) {
                Ok(s) => s,
                Err(e) => {
                    // Never silently reset a corrupt file: rename it to
                    // settings.toml.bak (replacing an older backup) so the user's
                    // original content survives the next save overwriting the file.
                    let bak = file.with_extension("toml.bak");
                    if let Err(re) = std::fs::rename(&file, &bak) {
                        return Err(re.into());
                    }
                    // TOML error Display includes source lines, potentially a VNC password.
                    tracing::warn!(
                        byte_offset = e.span().map(|span| span.start),
                        "settings.toml is corrupt; backed up to settings.toml.bak, using defaults"
                    );
                    Self::default()
                }
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Self::default(),
            Err(e) => return Err(e.into()),
        };
        s.loaded_from = Some(file);
        Ok(s)
    }

    pub fn save(&self, paths: &DataPaths) -> Result<()> {
        let _activity = crate::update_gate::ActivityLease::acquire(paths)?;
        self.authentication
            .validate()
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidInput, e))?;
        paths.ensure_layout()?;
        let file = paths.settings_file();
        let txt = toml::to_string_pretty(self)?;
        atomic_write(&file, txt.as_bytes())?;
        Ok(())
    }
}

/// Atomic write via tmp + rename to avoid half-written files.
pub fn atomic_write(path: &std::path::Path, bytes: &[u8]) -> Result<()> {
    use std::io::Write;
    #[cfg(unix)]
    use std::os::unix::fs::OpenOptionsExt;
    // Each writer owns a separate sibling file. A shared .tmp can be renamed
    // while another writer is still modifying it, corrupting the final file.
    let tmp = path.with_extension(format!("{:032x}.tmp", rand::random::<u128>()));
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    options.mode(0o600);
    let mut file = options.open(&tmp)?;
    let result = (|| -> std::io::Result<()> {
        file.write_all(bytes)?;
        file.sync_all()?;
        // Finish and close the writer before the platform replacement step.
        drop(file);
        replace_written_file(&tmp, path)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result.map_err(Into::into)
}

#[cfg(not(windows))]
fn replace_written_file(from: &std::path::Path, to: &std::path::Path) -> std::io::Result<()> {
    std::fs::rename(from, to)
}

#[cfg(windows)]
fn replace_written_file(from: &std::path::Path, to: &std::path::Path) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Foundation::GENERIC_WRITE;
    use windows_sys::Win32::Storage::FileSystem::{
        DELETE, FILE_FLAG_WRITE_THROUGH, FILE_RENAME_INFO, FileRenameInfoEx,
        SetFileInformationByHandle,
    };
    // Canonicalize the existing parent, not the possibly new destination, so
    // Windows extended-length paths and non-ASCII data directories both work.
    let parent = from.parent().filter(|p| !p.as_os_str().is_empty());
    let parent = std::fs::canonicalize(parent.unwrap_or(std::path::Path::new(".")))?;
    let to: Vec<u16> = parent
        .join(to.file_name().ok_or(std::io::ErrorKind::InvalidInput)?)
        .as_os_str()
        .encode_wide()
        .collect();
    let file = std::fs::OpenOptions::new()
        .access_mode(DELETE | GENERIC_WRITE)
        .custom_flags(FILE_FLAG_WRITE_THROUGH)
        .open(from)?;
    // Unlike MoveFileExW, POSIX replacement keeps existing readers valid and
    // makes every new open resolve to the new file, without a delete-pending
    // interval that returns AccessDenied. Both flags are documented in
    // FILE_RENAME_INFORMATION; they are not exported by windows-sys.
    const REPLACE_IF_EXISTS: u32 = 1;
    const POSIX_SEMANTICS: u32 = 2;
    let size = std::mem::size_of::<FILE_RENAME_INFO>() + to.len() * 2;
    let size_u32 = u32::try_from(size).map_err(|_| std::io::ErrorKind::InvalidInput)?;
    // usize storage supplies the HANDLE alignment and room for the variable
    // UTF-16 tail. Derive its pointer from the entire allocation, not the
    // struct's one-element FileName array.
    let mut storage = vec![0usize; size.div_ceil(std::mem::size_of::<usize>())];
    let information = storage.as_mut_ptr().cast::<FILE_RENAME_INFO>();
    unsafe {
        (*information).Anonymous.Flags = REPLACE_IF_EXISTS | POSIX_SEMANTICS;
        (*information).FileNameLength = (to.len() * 2) as u32;
        let name = storage
            .as_mut_ptr()
            .cast::<u8>()
            .add(std::mem::offset_of!(FILE_RENAME_INFO, FileName))
            .cast::<u16>();
        std::ptr::copy_nonoverlapping(to.as_ptr(), name, to.len());
    }
    // External software may temporarily open a file without delete sharing.
    // Retry the same atomic operation; never delete the destination first or
    // fall back to MoveFileExW's weaker replacement semantics.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(1);
    loop {
        if unsafe {
            SetFileInformationByHandle(
                file.as_raw_handle(),
                FileRenameInfoEx,
                information.cast(),
                size_u32,
            )
        } != 0
        {
            return file.sync_all();
        }
        let error = std::io::Error::last_os_error();
        if !matches!(error.raw_os_error(), Some(5 | 32 | 33))
            || std::time::Instant::now() >= deadline
        {
            return Err(error);
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn generated_device_names_fit_the_settings_catalog_without_splitting_utf8() {
        for (input, expected) in [
            ("runner".repeat(20), "runner".repeat(10) + "run"),
            ("界".repeat(30), "界".repeat(21)),
            ("x".repeat(62) + "界", "x".repeat(62)),
            ("  Office Mac  ".into(), "Office Mac".into()),
            ("\r\n\t".into(), "Mac".into()),
        ] {
            let name = normalized_default_device_name(&input);
            assert_eq!(name, expected);
            assert_eq!(
                control::find("device_name").unwrap().parse(&name).unwrap(),
                name
            );
        }
    }

    #[test]
    fn concurrent_setting_edits_preserve_service_switch() {
        let dir = tempdir().unwrap();
        let paths = DataPaths {
            root: dir.path().to_owned(),
        };
        Settings::default().save(&paths).unwrap();
        let barrier = std::sync::Barrier::new(2);
        std::thread::scope(|scope| {
            scope.spawn(|| {
                barrier.wait();
                Settings::update(&paths, |s| s.host_enabled = false).unwrap();
            });
            scope.spawn(|| {
                barrier.wait();
                Settings::update(&paths, |s| s.device_name = "Edited in main window".into())
                    .unwrap();
            });
        });
        let result = Settings::load(&paths).unwrap();
        assert!(!result.host_enabled);
        assert_eq!(result.device_name, "Edited in main window");
    }

    #[test]
    fn concurrent_writers_publish_complete_private_files() {
        #[cfg(unix)]
        use std::os::unix::fs::PermissionsExt;
        use std::sync::{Arc, Barrier};
        let dir = tempdir().unwrap();
        let path = dir.path().join("settings.toml");
        let barrier = Arc::new(Barrier::new(8));
        std::thread::scope(|scope| {
            for byte in b'a'..=b'h' {
                let path = &path;
                let barrier = barrier.clone();
                scope.spawn(move || {
                    let payload = vec![byte; 64 * 1024];
                    barrier.wait();
                    for _ in 0..50 {
                        atomic_write(path, &payload).unwrap();
                        let visible = std::fs::read(path).unwrap();
                        assert_eq!(visible.len(), payload.len());
                        assert!(visible.iter().all(|b| *b == visible[0]));
                    }
                });
            }
        });
        #[cfg(unix)]
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn held_reader_keeps_old_snapshot_during_atomic_replace() {
        use std::io::Read;
        let dir = tempdir().unwrap();
        let parent = dir.path().join("配置目录");
        std::fs::create_dir(&parent).unwrap();
        let path = parent.join("设置🪟.toml");
        atomic_write(&path, b"old snapshot").unwrap();
        let mut old_reader = std::fs::File::open(&path).unwrap();
        atomic_write(&path, b"new snapshot").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"new snapshot");
        let mut retained = Vec::new();
        old_reader.read_to_end(&mut retained).unwrap();
        assert_eq!(retained, b"old snapshot");
    }

    #[test]
    fn failed_atomic_save_cleans_its_temporary_file() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("settings.toml");
        std::fs::create_dir(&path).unwrap();
        assert!(atomic_write(&path, b"secret").is_err());
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn read_error_and_failed_corrupt_backup_are_reported() {
        let dir = tempdir().unwrap();
        let paths = DataPaths {
            root: dir.path().to_owned(),
        };
        paths.ensure_layout().unwrap();
        std::fs::create_dir(paths.settings_file()).unwrap();
        assert!(Settings::load(&paths).is_err());
        std::fs::remove_dir(paths.settings_file()).unwrap();
        std::fs::write(paths.settings_file(), "[[[ invalid").unwrap();
        std::fs::create_dir(paths.settings_file().with_extension("toml.bak")).unwrap();
        assert!(Settings::load(&paths).is_err());
        assert_eq!(
            std::fs::read_to_string(paths.settings_file()).unwrap(),
            "[[[ invalid"
        );
    }

    #[test]
    fn defaults_roundtrip_preserve_semantics() {
        let dir = tempdir().unwrap();
        let p = DataPaths {
            root: dir.path().to_path_buf(),
        };

        let s = Settings::load(&p).unwrap();
        assert_eq!(s.admission, AdmissionMode::AlwaysAsk);
        assert_eq!(s.host_port, removent_proto::DEFAULT_PORT);
        assert!(!s.vnc_enabled);
        assert_eq!(s.update_channel, UpdateChannel::Stable);
        assert_eq!(
            s.discovery,
            DiscoverySettings {
                removent: true,
                vnc: false,
                rdp: false
            }
        );
        assert_eq!(s.vnc_port, 5900);
        assert!(s.vnc_password.is_empty());

        let mut modified = s.clone();
        modified.device_name = "Living Room Mac".into();
        modified.admission = AdmissionMode::TrustedAuto;
        modified.video_quality = QualityPreset::HighQuality;
        modified.update_channel = UpdateChannel::Beta;
        modified.vnc_enabled = true;
        modified.vnc_password = "test-password".into();
        modified.discovery = DiscoverySettings {
            removent: false,
            vnc: true,
            rdp: true,
        };
        modified.save(&p).unwrap();

        let reloaded = Settings::load(&p).unwrap();
        assert_eq!(reloaded, modified);
    }

    #[test]
    fn partial_discovery_settings_keep_opt_in_defaults() {
        let defaults: Settings = toml::from_str("vnc_enabled = true").unwrap();
        assert_eq!(defaults.update_channel, UpdateChannel::Stable);
        assert_eq!(defaults.discovery, DiscoverySettings::default());
        let partial: Settings = toml::from_str("[discovery]\nvnc = true").unwrap();
        assert!(partial.discovery.removent);
        assert!(partial.discovery.vnc);
        assert!(!partial.discovery.rdp);
        assert!(!partial.vnc_enabled);
    }

    #[test]
    fn unknown_fields_tolerated() {
        let dir = tempdir().unwrap();
        let p = DataPaths {
            root: dir.path().to_path_buf(),
        };
        p.ensure_layout().unwrap();
        std::fs::write(
            p.settings_file(),
            "device_name = \"x\"\nsome_future_field = 42\n",
        )
        .unwrap();
        let s = Settings::load(&p).unwrap();
        assert_eq!(s.device_name, "x");
    }

    #[test]
    fn corrupt_file_is_backed_up_not_silently_reset() {
        let dir = tempdir().unwrap();
        let p = DataPaths {
            root: dir.path().to_path_buf(),
        };
        p.ensure_layout().unwrap();
        let bad = "device_name = \"broken\"\n[[[ not toml";
        std::fs::write(p.settings_file(), bad).unwrap();

        // Load succeeds with defaults; the corrupt file is renamed to
        // settings.toml.bak instead of being silently discarded.
        let s = Settings::load(&p).unwrap();
        assert_eq!(s.admission, AdmissionMode::AlwaysAsk);
        assert!(!p.settings_file().exists());
        let bak = p.settings_file().with_extension("toml.bak");
        assert_eq!(std::fs::read_to_string(&bak).unwrap(), bad);

        // The next save recreates settings.toml without clobbering the backup.
        s.save(&p).unwrap();
        assert_eq!(std::fs::read_to_string(&bak).unwrap(), bad);
        let reloaded = Settings::load(&p).unwrap();
        assert_eq!(reloaded, s);

        // A second corruption replaces the older backup.
        std::fs::write(p.settings_file(), "not toml either {{{").unwrap();
        Settings::load(&p).unwrap();
        assert_eq!(
            std::fs::read_to_string(&bak).unwrap(),
            "not toml either {{{"
        );
    }
}
