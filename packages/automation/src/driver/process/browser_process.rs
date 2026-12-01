//! Cross-platform Chromium browser identity, profile, and DevTools ownership verification.
use std::path::{Path, PathBuf};

#[cfg_attr(target_os = "macos", path = "browser_process/macos.rs")]
#[cfg_attr(target_os = "linux", path = "browser_process/linux.rs")]
#[cfg_attr(windows, path = "browser_process/windows.rs")]
mod os;
#[cfg(test)]
mod tests;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct BrowserProcess {
    pub(super) pid: u64,
    pub(super) group: u32,
    pub(super) uid: u32,
    pub(super) started_at: (u64, u64),
}

impl BrowserProcess {
    pub(super) fn owned_profile(self, root: &Path) -> Option<PathBuf> {
        let root = root.canonicalize().ok()?;
        let profile = self.user_data_root(false)?;
        (profile.parent() == Some(root.as_path())).then_some(profile)
    }

    pub(super) fn user_data_root(self, allow_default: bool) -> Option<PathBuf> {
        os::user_data_root(self, allow_default)
    }

    pub(super) fn read(pid: u64) -> Option<Self> {
        os::read(pid)
    }

    pub(super) async fn owns_devtools_port(self, port: u16) -> bool {
        os::owns_devtools_port(self, port).await
    }
}

pub(super) async fn stop_profile(root: &Path, prepared: Option<BrowserProcess>) {
    os::stop_profile(root, prepared).await
}

#[cfg(any(windows, test))]
pub(super) fn parse_user_data_dir_args<'a>(
    mut args: impl Iterator<Item = &'a str>,
) -> Option<PathBuf> {
    let mut profile = None;
    while let Some(arg) = args.next() {
        let value = if arg == "--user-data-dir" {
            args.next()?
        } else if let Some(value) = arg.strip_prefix("--user-data-dir=") {
            value
        } else {
            continue;
        };
        let path = Path::new(value);
        if profile.is_some() || !path.is_absolute() {
            return None;
        }
        profile = Some(path);
    }
    profile.and_then(|path| path.canonicalize().ok())
}
