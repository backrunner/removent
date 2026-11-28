//! Chromium may start its own process group. Clean up only the process
//! identity returned by preparation or a process with this private profile.
use std::ffi::OsStr;
use std::mem::{MaybeUninit, size_of};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

// Darwin sys/proc_info.h, not exported by libc.
const PROC_UID_ONLY: u32 = 4;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct BrowserProcess {
    pub(super) pid: u64,
    group: u32,
    uid: libc::uid_t,
    started_at: (u64, u64),
}

impl BrowserProcess {
    pub(super) fn owned_profile(self, root: &Path) -> Option<std::path::PathBuf> {
        let root = root.canonicalize().ok()?;
        let profile = self.user_data_root(false)?;
        (profile.parent() == Some(root.as_path())).then_some(profile)
    }

    pub(super) fn user_data_root(self, allow_default: bool) -> Option<PathBuf> {
        if Self::read(self.pid) != Some(self) {
            return None;
        }
        let mut buffer = vec![0; 256 * 1024];
        let mut args = process_arguments(self.pid as i32, &mut buffer)?;
        let mut profile = None;
        while let Some(arg) = args.next() {
            let value = if arg == b"--user-data-dir" {
                args.next()?
            } else if let Some(value) = arg.strip_prefix(b"--user-data-dir=") {
                value
            } else {
                continue;
            };
            let path = Path::new(OsStr::from_bytes(value));
            if profile.is_some() || !path.is_absolute() {
                return None;
            }
            profile = Some(path);
        }
        if let Some(path) = profile {
            return path.canonicalize().ok();
        }
        if !allow_default {
            return None;
        }
        let mut executable = [0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
        // SAFETY: the output buffer is valid for the declared byte count.
        let count = unsafe {
            libc::proc_pidpath(
                self.pid as i32,
                executable.as_mut_ptr().cast(),
                executable.len() as u32,
            )
        };
        let path = executable.get(..usize::try_from(count).ok()?)?;
        let path = Path::new(OsStr::from_bytes(path.strip_suffix(&[0]).unwrap_or(path)));
        let relative = if path.ends_with("Google Chrome.app/Contents/MacOS/Google Chrome") {
            "Library/Application Support/Google/Chrome"
        } else if path.ends_with("Microsoft Edge.app/Contents/MacOS/Microsoft Edge") {
            "Library/Application Support/Microsoft Edge"
        } else if path.ends_with("Chromium.app/Contents/MacOS/Chromium") {
            "Library/Application Support/Chromium"
        } else {
            return None;
        };
        PathBuf::from(std::env::var_os("HOME")?)
            .join(relative)
            .canonicalize()
            .ok()
    }
    pub(super) fn read(pid: u64) -> Option<Self> {
        let pid32 = i32::try_from(pid).ok().filter(|&pid| pid > 0)?;
        let mut info = MaybeUninit::<libc::proc_bsdinfo>::zeroed();
        let size = size_of::<libc::proc_bsdinfo>() as i32;
        // SAFETY: the buffer is writable for the requested BSD process record.
        let read = unsafe {
            libc::proc_pidinfo(
                pid32,
                libc::PROC_PIDTBSDINFO,
                0,
                info.as_mut_ptr().cast(),
                size,
            )
        };
        if read != size {
            return None;
        }
        let info = unsafe { info.assume_init() };
        (info.pbi_status != libc::SZOMB && info.pbi_uid == unsafe { libc::geteuid() }).then_some(
            Self {
                pid,
                group: info.pbi_pgid,
                uid: info.pbi_uid,
                started_at: (info.pbi_start_tvsec, info.pbi_start_tvusec),
            },
        )
    }

    fn signal(self, signal: libc::c_int) {
        // Refuse a reused PID, or a browser which moved to an unrelated group.
        if Self::read(self.pid) == Some(self) {
            let pid = self.pid as i32;
            let target = if u64::from(self.group) == self.pid {
                -pid
            } else {
                pid
            };
            unsafe { libc::kill(target, signal) };
        }
    }
}

pub(super) async fn stop_profile(root: &Path, prepared: Option<BrowserProcess>) {
    let processes = if let Some(process) =
        prepared.filter(|process| BrowserProcess::read(process.pid) == Some(*process))
    {
        vec![process]
    } else {
        // Preparation can crash after Chromium has started but before its PID
        // appears in a reply. Recover only processes using this private root.
        find_profile_processes(root)
    };
    if processes.is_empty() {
        return;
    }
    for process in &processes {
        process.signal(libc::SIGTERM);
    }
    tokio::time::sleep(Duration::from_millis(120)).await;
    for process in processes {
        process.signal(libc::SIGKILL);
    }
}

fn find_profile_processes(root: &Path) -> Vec<BrowserProcess> {
    let Ok(root) = root.canonicalize() else {
        return Vec::new();
    };
    if std::fs::read_dir(&root).is_ok_and(|mut children| children.next().is_none()) {
        return Vec::new();
    }
    // libproc size and return value are byte counts for proc_listpids().
    let uid = unsafe { libc::geteuid() };
    let initial = unsafe { libc::proc_listpids(PROC_UID_ONLY, uid, std::ptr::null_mut(), 0) };
    if initial <= 0 {
        return Vec::new();
    }
    let capacity = (initial as usize / size_of::<i32>() + 64).min(32768);
    let mut pids = vec![0_i32; capacity];
    let used = unsafe {
        libc::proc_listpids(
            PROC_UID_ONLY,
            uid,
            pids.as_mut_ptr().cast(),
            (capacity * size_of::<i32>()) as i32,
        )
    };
    let count = (used.max(0) as usize / size_of::<i32>()).min(capacity);
    let mut buffer = vec![0u8; 256 * 1024];
    pids[..count]
        .iter()
        .filter_map(|&pid| {
            let process = BrowserProcess::read(u64::try_from(pid).ok()?)?;
            if u64::from(process.group) != process.pid {
                return None;
            }
            let argv = process_arguments(pid, &mut buffer)?;
            let profile = argv
                .filter_map(|arg| arg.strip_prefix(b"--user-data-dir="))
                .find(|arg| {
                    let path = Path::new(OsStr::from_bytes(arg));
                    path.parent()
                        .and_then(|parent| parent.canonicalize().ok())
                        .as_ref()
                        == Some(&root)
                });
            profile.map(|_| process)
        })
        .collect()
}

fn process_arguments(pid: i32, buffer: &mut [u8]) -> Option<impl Iterator<Item = &[u8]>> {
    let mut mib = [libc::CTL_KERN, libc::KERN_PROCARGS2, pid];
    let mut length = buffer.len();
    // SAFETY: length describes this writable byte buffer and sysctl bounds its writes.
    let result = unsafe {
        libc::sysctl(
            mib.as_mut_ptr(),
            mib.len() as u32,
            buffer.as_mut_ptr().cast(),
            &mut length,
            std::ptr::null_mut(),
            0,
        )
    };
    if result != 0 {
        return None;
    }
    let (argc, body) = buffer.get(..length)?.split_at_checked(size_of::<i32>())?;
    let count = usize::try_from(i32::from_ne_bytes(argc.try_into().ok()?)).ok()?;
    let after_executable = &body[body.iter().position(|&byte| byte == 0)?..];
    let first_arg = after_executable.iter().position(|&byte| byte != 0)?;
    Some(
        after_executable[first_arg..]
            .split(|&byte| byte == 0)
            .take(count),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn finds_and_stops_only_processes_for_the_private_profile() {
        let root = tempfile::tempdir().unwrap();
        let profile = root.path().join("isolated");
        std::fs::create_dir(&profile).unwrap();
        let mut browser = tokio::process::Command::new("/bin/sh");
        let mut child = browser
            .args(["-c", "while :; do /bin/sleep 0.1; done", "test-browser"])
            .arg(format!("--user-data-dir={}", profile.display()))
            .process_group(0)
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let pid = u64::from(child.id().unwrap());
        // Process arguments may not have been installed by exec at the first probe.
        tokio::time::timeout(Duration::from_secs(2), async {
            while !find_profile_processes(root.path())
                .iter()
                .any(|process| process.pid == pid)
            {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("private profile process was not discoverable");
        stop_profile(root.path(), None).await;
        tokio::time::timeout(Duration::from_secs(2), child.wait())
            .await
            .unwrap()
            .unwrap();
        assert!(BrowserProcess::read(pid).is_none());
    }
}
