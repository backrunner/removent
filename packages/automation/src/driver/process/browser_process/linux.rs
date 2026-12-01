//! Linux Chromium process verification via /proc and private-profile cleanup.
use super::BrowserProcess;
use std::ffi::OsStr;
use std::net::Ipv4Addr;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

pub(super) fn read(pid: u64) -> Option<BrowserProcess> {
    let pid32 = i32::try_from(pid).ok().filter(|&pid| pid > 0)?;
    let stat = std::fs::read_to_string(format!("/proc/{pid32}/stat")).ok()?;
    let rparen = stat.rfind(')')?;
    let fields: Vec<&str> = stat.get(rparen + 2..)?.split_whitespace().collect();
    let state = *fields.first()?;
    if state == "Z" {
        return None;
    }
    let group = fields.get(2)?.parse::<u32>().ok()?;
    let starttime = fields.get(19)?.parse::<u64>().ok()?;
    let status = std::fs::read_to_string(format!("/proc/{pid32}/status")).ok()?;
    let euid = status.lines().find_map(|line| {
        let rest = line.strip_prefix("Uid:")?;
        rest.split_whitespace().nth(1)?.parse::<u32>().ok()
    })?;
    if euid != unsafe { libc::geteuid() } {
        return None;
    }
    Some(BrowserProcess {
        pid,
        group,
        uid: euid,
        started_at: (starttime, 0),
    })
}

pub(super) fn user_data_root(process: BrowserProcess, allow_default: bool) -> Option<PathBuf> {
    if read(process.pid) != Some(process) {
        return None;
    }
    let cmdline = std::fs::read(format!("/proc/{}/cmdline", process.pid)).ok()?;
    let mut args = cmdline
        .split(|&byte| byte == 0)
        .filter(|arg| !arg.is_empty());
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
    let exe = std::fs::read_link(format!("/proc/{}/exe", process.pid)).ok()?;
    let name = exe.file_name()?.to_str()?;
    let relative = default_relative_profile(name)?;
    let config_root = std::env::var_os("XDG_CONFIG_HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))?;
    config_root.join(relative).canonicalize().ok()
}

fn default_relative_profile(exe_name: &str) -> Option<&'static str> {
    match exe_name {
        "chrome" | "google-chrome" => Some("google-chrome"),
        "google-chrome-beta" => Some("google-chrome-beta"),
        "google-chrome-unstable" => Some("google-chrome-unstable"),
        "chromium" | "chromium-browser" => Some("chromium"),
        "msedge" | "microsoft-edge" => Some("microsoft-edge"),
        "brave" | "brave-browser" => Some("BraveSoftware/Brave-Browser"),
        "vivaldi" | "vivaldi-bin" => Some("vivaldi"),
        _ => None,
    }
}

pub(super) async fn owns_devtools_port(process: BrowserProcess, port: u16) -> bool {
    let mut inodes = Vec::new();
    if let Ok(tcp) = std::fs::read_to_string("/proc/net/tcp") {
        collect_loopback_listen_inodes(&tcp, port, false, &mut inodes);
    }
    if let Ok(tcp6) = std::fs::read_to_string("/proc/net/tcp6") {
        collect_loopback_listen_inodes(&tcp6, port, true, &mut inodes);
    }
    if inodes.is_empty() {
        return false;
    }
    let Ok(fds) = std::fs::read_dir(format!("/proc/{}/fd", process.pid)) else {
        return false;
    };
    let owns_socket = fds.flatten().any(|entry| {
        std::fs::read_link(entry.path())
            .ok()
            .and_then(|target| {
                target
                    .to_str()
                    .map(|s| inodes.iter().any(|inode| inode == s))
            })
            .unwrap_or(false)
    });
    owns_socket && read(process.pid) == Some(process)
}

fn collect_loopback_listen_inodes(table: &str, port: u16, ipv6: bool, out: &mut Vec<String>) {
    for line in table.lines().skip(1) {
        let mut fields = line.split_whitespace();
        let Some(local) = fields.nth(1) else {
            continue;
        };
        let Some(state) = fields.nth(1) else {
            continue;
        };
        if state != "0A" {
            continue;
        }
        let Some((ip_hex, port_hex)) = local.split_once(':') else {
            continue;
        };
        if u16::from_str_radix(port_hex, 16) != Ok(port) {
            continue;
        }
        let is_loopback = if ipv6 {
            ip_hex.eq_ignore_ascii_case("0000000000000000FFFF00000100007F")
                || ip_hex.eq_ignore_ascii_case("0000000000000000000000000100007F")
                || ip_hex.eq_ignore_ascii_case("00000000000000000000000000000001")
        } else {
            u32::from_str_radix(ip_hex, 16)
                .map(|raw| Ipv4Addr::from(raw.to_ne_bytes()) == Ipv4Addr::LOCALHOST)
                .unwrap_or(false)
        };
        if !is_loopback {
            continue;
        }
        // Field 9 is inode (already consumed indices 0..=3 -> nth(5) from remaining).
        if let Some(inode) = fields.nth(5)
            && inode.chars().all(|c| c.is_ascii_digit())
        {
            out.push(format!("socket:[{inode}]"));
        }
    }
}

fn signal(process: BrowserProcess, signal: libc::c_int) {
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
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter_map(|entry| {
            let pid: u64 = entry.file_name().to_str()?.parse().ok()?;
            let process = read(pid)?;
            if u64::from(process.group) != process.pid {
                return None;
            }
            let cmdline = std::fs::read(format!("/proc/{pid}/cmdline")).ok()?;
            let matches = cmdline
                .split(|&byte| byte == 0)
                .filter_map(|arg| arg.strip_prefix(b"--user-data-dir="))
                .any(|arg| {
                    let path = Path::new(OsStr::from_bytes(arg));
                    path.parent()
                        .and_then(|parent| parent.canonicalize().ok())
                        .as_ref()
                        == Some(&root)
                });
            matches.then_some(process)
        })
        .collect()
}
