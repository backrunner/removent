//! macOS Chromium process verification and private-profile cleanup.
use super::BrowserProcess;
use std::ffi::OsStr;
use std::mem::{MaybeUninit, size_of};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

// Darwin sys/proc_info.h, not exported by libc.
const PROC_UID_ONLY: u32 = 4;

pub(super) fn read(pid: u64) -> Option<BrowserProcess> {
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
        BrowserProcess {
            pid,
            group: info.pbi_pgid,
            uid: info.pbi_uid,
            started_at: (info.pbi_start_tvsec, info.pbi_start_tvusec),
        },
    )
}

pub(super) fn user_data_root(process: BrowserProcess, allow_default: bool) -> Option<PathBuf> {
    if read(process.pid) != Some(process) {
        return None;
    }
    let mut buffer = vec![0; 256 * 1024];
    let mut args = process_arguments(process.pid as i32, &mut buffer)?;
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
            process.pid as i32,
            executable.as_mut_ptr().cast(),
            executable.len() as u32,
        )
    };
    let path = executable.get(..usize::try_from(count).ok()?)?;
    let path = Path::new(OsStr::from_bytes(path.strip_suffix(&[0]).unwrap_or(path)));
    let relative = default_relative_profile(path)?;
    PathBuf::from(std::env::var_os("HOME")?)
        .join(relative)
        .canonicalize()
        .ok()
}

fn default_relative_profile(executable: &Path) -> Option<&'static str> {
    if executable.ends_with("Google Chrome.app/Contents/MacOS/Google Chrome") {
        Some("Library/Application Support/Google/Chrome")
    } else if executable.ends_with("Google Chrome Canary.app/Contents/MacOS/Google Chrome Canary") {
        Some("Library/Application Support/Google/Chrome Canary")
    } else if executable.ends_with("Microsoft Edge.app/Contents/MacOS/Microsoft Edge") {
        Some("Library/Application Support/Microsoft Edge")
    } else if executable.ends_with("Chromium.app/Contents/MacOS/Chromium") {
        Some("Library/Application Support/Chromium")
    } else if executable.ends_with("Brave Browser.app/Contents/MacOS/Brave Browser") {
        Some("Library/Application Support/BraveSoftware/Brave-Browser")
    } else if executable.ends_with("Arc.app/Contents/MacOS/Arc") {
        Some("Library/Application Support/Arc/User Data")
    } else if executable.ends_with("Vivaldi.app/Contents/MacOS/Vivaldi") {
        Some("Library/Application Support/Vivaldi")
    } else {
        None
    }
}

pub(super) async fn owns_devtools_port(process: BrowserProcess, port: u16) -> bool {
    let listen = format!("127.0.0.1:{port}");
    let Ok(output) = tokio::process::Command::new("/usr/sbin/lsof")
        .args([
            "-nP",
            "-a",
            "-p",
            &process.pid.to_string(),
            &format!("-iTCP:{port}"),
            "-sTCP:LISTEN",
            "-Fn",
        ])
        .kill_on_drop(true)
        .output()
        .await
    else {
        return false;
    };
    output.status.success()
        && read(process.pid) == Some(process)
        && String::from_utf8_lossy(&output.stdout)
            .lines()
            .any(|line| line.strip_prefix('n') == Some(&listen))
}

fn signal(process: BrowserProcess, signal: libc::c_int) {
    // Refuse a reused PID, or a browser which moved to an unrelated group.
    if read(process.pid) == Some(process) {
        let pid = process.pid as i32;
        let target = if u64::from(process.group) == process.pid {
            -pid
        } else {
            pid
        };
        unsafe { libc::kill(target, signal) };
    }
}

pub(super) async fn stop_profile(root: &Path, prepared: Option<BrowserProcess>) {
    let processes =
        if let Some(process) = prepared.filter(|process| read(process.pid) == Some(*process)) {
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
        signal(*process, libc::SIGTERM);
    }
    tokio::time::sleep(Duration::from_millis(120)).await;
    for process in processes {
        signal(process, libc::SIGKILL);
    }
}

pub(super) fn find_profile_processes(root: &Path) -> Vec<BrowserProcess> {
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
            let process = read(u64::try_from(pid).ok()?)?;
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
