//! Windows Chromium process verification, DevTools ownership, and profile cleanup.
use super::BrowserProcess;
use std::ffi::c_void;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use windows_sys::Win32::Foundation::{
    CloseHandle, FILETIME, INVALID_HANDLE_VALUE, MAX_PATH, WAIT_TIMEOUT,
};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::Threading::{
    CREATE_NO_WINDOW, GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    PROCESS_SYNCHRONIZE, QueryFullProcessImageNameW, WaitForSingleObject,
};

const PROCESS_COMMAND_LINE_INFORMATION: u32 = 60;
const STATUS_INFO_LENGTH_MISMATCH: i32 = -1073741820; // 0xC0000004
const STATUS_BUFFER_TOO_SMALL: i32 = -1073741789; // 0xC0000023

#[repr(C)]
struct UnicodeString {
    length: u16,
    maximum_length: u16,
    buffer: *mut u16,
}

#[link(name = "ntdll")]
unsafe extern "system" {
    fn NtQueryInformationProcess(
        process_handle: *mut c_void,
        process_information_class: u32,
        process_information: *mut c_void,
        process_information_length: u32,
        return_length: *mut u32,
    ) -> i32;
}

pub(super) fn read(pid: u64) -> Option<BrowserProcess> {
    let pid32 = u32::try_from(pid).ok().filter(|&pid| pid > 0)?;
    let handle = unsafe {
        OpenProcess(
            PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
            0,
            pid32,
        )
    };
    if handle.is_null() {
        return None;
    }
    let alive = unsafe { WaitForSingleObject(handle, 0) } == WAIT_TIMEOUT;
    let mut created = FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    };
    let mut unused = FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    };
    let got_times = alive
        && unsafe { GetProcessTimes(handle, &mut created, &mut unused, &mut unused, &mut unused) }
            != 0;
    unsafe { CloseHandle(handle) };
    got_times.then_some(BrowserProcess {
        pid,
        group: 0,
        uid: 0,
        started_at: (created.dwLowDateTime.into(), created.dwHighDateTime.into()),
    })
}

pub(super) fn user_data_root(process: BrowserProcess, allow_default: bool) -> Option<PathBuf> {
    if read(process.pid) != Some(process) {
        return None;
    }
    let pid32 = u32::try_from(process.pid).ok()?;
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid32) };
    if handle.is_null() {
        return None;
    }
    let cmdline = query_command_line(handle);
    let exe = query_executable(handle);
    unsafe { CloseHandle(handle) };
    if let Some(cmdline) = cmdline {
        let args = split_windows_cmdline(&cmdline);
        if let Some(path) = super::parse_user_data_dir_args(args.iter().map(String::as_str)) {
            return Some(path);
        }
    }
    if !allow_default {
        return None;
    }
    let exe = exe?;
    let name = Path::new(&exe).file_name()?.to_str()?;
    let relative = default_relative_profile(name)?;
    let local_app_data = std::env::var_os("LOCALAPPDATA")?;
    PathBuf::from(local_app_data)
        .join(relative)
        .canonicalize()
        .ok()
}

fn default_relative_profile(exe_name: &str) -> Option<&'static str> {
    if exe_name.eq_ignore_ascii_case("chrome.exe") {
        Some(r"Google\Chrome\User Data")
    } else if exe_name.eq_ignore_ascii_case("msedge.exe") {
        Some(r"Microsoft\Edge\User Data")
    } else if exe_name.eq_ignore_ascii_case("brave.exe") {
        Some(r"BraveSoftware\Brave-Browser\User Data")
    } else if exe_name.eq_ignore_ascii_case("vivaldi.exe") {
        Some(r"Vivaldi\User Data")
    } else {
        None
    }
}

pub(super) async fn owns_devtools_port(process: BrowserProcess, port: u16) -> bool {
    let expected_addr = format!("127.0.0.1:{port}");
    let expected_pid = process.pid.to_string();
    let Ok(output) = tokio::process::Command::new("netstat")
        .args(["-ano", "-p", "TCP"])
        .creation_flags(CREATE_NO_WINDOW)
        .kill_on_drop(true)
        .output()
        .await
    else {
        return false;
    };
    if !output.status.success() || read(process.pid) != Some(process) {
        return false;
    }
    String::from_utf8_lossy(&output.stdout).lines().any(|line| {
        let mut cols = line.split_whitespace();
        matches!(
            (cols.next(), cols.next(), cols.next(), cols.next(), cols.next()),
            (Some("TCP"), Some(local), Some(_), Some("LISTENING"), Some(pid))
                if local == expected_addr && pid == expected_pid
        )
    })
}

pub(super) async fn stop_profile(root: &Path, prepared: Option<BrowserProcess>) {
    let processes =
        if let Some(process) = prepared.filter(|process| read(process.pid) == Some(*process)) {
            vec![process]
        } else {
            find_profile_processes(root)
        };
    for process in processes {
        if read(process.pid) == Some(process) {
            let _ = std::process::Command::new("taskkill")
                .args(["/PID", &process.pid.to_string(), "/T", "/F"])
                .creation_flags(CREATE_NO_WINDOW)
                .status();
        }
    }
}

fn find_profile_processes(root: &Path) -> Vec<BrowserProcess> {
    let Ok(root) = root.canonicalize() else {
        return Vec::new();
    };
    if std::fs::read_dir(&root).is_ok_and(|mut children| children.next().is_none()) {
        return Vec::new();
    }
    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if snapshot == INVALID_HANDLE_VALUE {
        return Vec::new();
    }
    let mut entry: PROCESSENTRY32W = unsafe { std::mem::zeroed() };
    entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
    let mut found = Vec::new();
    if unsafe { Process32FirstW(snapshot, &mut entry) } != 0 {
        loop {
            let pid = u64::from(entry.th32ProcessID);
            if let Some(process) = read(pid)
                && let Some(profile) = process.user_data_root(false)
                && profile.parent() == Some(root.as_path())
            {
                found.push(process);
            }
            if unsafe { Process32NextW(snapshot, &mut entry) } == 0 {
                break;
            }
        }
    }
    unsafe { CloseHandle(snapshot) };
    found
}

fn query_executable(handle: *mut c_void) -> Option<String> {
    let mut buf = vec![0u16; MAX_PATH as usize * 4];
    let mut len = buf.len() as u32;
    let ok = unsafe { QueryFullProcessImageNameW(handle, 0, buf.as_mut_ptr(), &mut len) };
    (ok != 0).then(|| String::from_utf16_lossy(&buf[..len as usize]))
}

fn query_command_line(handle: *mut c_void) -> Option<String> {
    let mut size: u32 = 4096;
    for _ in 0..3 {
        let mut buffer = vec![0u8; size as usize];
        let mut needed: u32 = 0;
        let status = unsafe {
            NtQueryInformationProcess(
                handle,
                PROCESS_COMMAND_LINE_INFORMATION,
                buffer.as_mut_ptr().cast(),
                size,
                &mut needed,
            )
        };
        if status == STATUS_INFO_LENGTH_MISMATCH || status == STATUS_BUFFER_TOO_SMALL {
            size = needed.max(size.saturating_mul(2)).min(2 * 1024 * 1024);
            continue;
        }
        if status < 0 || buffer.len() < std::mem::size_of::<UnicodeString>() {
            return None;
        }
        // SAFETY: buffer is aligned enough for read_unaligned and >= size_of::<UnicodeString>().
        let header = unsafe { std::ptr::read_unaligned(buffer.as_ptr().cast::<UnicodeString>()) };
        let byte_len = usize::from(header.length);
        let ptr = header.buffer as usize;
        let base = buffer.as_ptr() as usize;
        let offset = ptr.checked_sub(base)?;
        let bytes = buffer.get(offset..offset.checked_add(byte_len)?)?;
        let utf16: Vec<u16> = bytes
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        return Some(String::from_utf16_lossy(&utf16));
    }
    None
}

pub(super) fn split_windows_cmdline(cmdline: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut chars = cmdline.chars().peekable();
    while let Some(&c) = chars.peek() {
        if c.is_whitespace() {
            chars.next();
            continue;
        }
        let mut current = String::new();
        let mut in_quotes = false;
        while let Some(&ch) = chars.peek() {
            if ch.is_whitespace() && !in_quotes {
                break;
            }
            chars.next();
            if ch == '\\' {
                let mut slashes = 1;
                while chars.peek() == Some(&'\\') {
                    chars.next();
                    slashes += 1;
                }
                if chars.peek() == Some(&'"') {
                    for _ in 0..(slashes / 2) {
                        current.push('\\');
                    }
                    if slashes % 2 == 1 {
                        chars.next();
                        current.push('"');
                    } else {
                        in_quotes = !in_quotes;
                        chars.next();
                    }
                } else {
                    for _ in 0..slashes {
                        current.push('\\');
                    }
                }
            } else if ch == '"' {
                in_quotes = !in_quotes;
            } else {
                current.push(ch);
            }
        }
        out.push(current);
    }
    out
}
