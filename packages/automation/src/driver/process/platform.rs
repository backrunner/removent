//! Cross-platform process lifecycle helpers for `cua-driver`.
use std::io;
use std::path::Path;
use std::process::Stdio;
use tokio::process::{Child, Command};

pub(super) fn configure_command(command: &mut Command, directory: &Path, existing_profiles: bool) {
    command
        .args(["mcp", "--direct"])
        .env_clear()
        .env("CUA_DRIVER_EMBEDDED", "1")
        .env("CUA_DRIVER_HOST_BUNDLE_ID", "com.alkinum.removent.host")
        .env("CUA_DRIVER_PERMISSION_MODE", "standard")
        .env(
            "CUA_DRIVER_BROWSER_PROFILE_ROOT",
            directory.join("profiles"),
        )
        .env("CUA_HOME", directory)
        .env("DO_NOT_TRACK", "1")
        .env("CUA_DRIVER_RS_UPDATE_CHECK", "false")
        .current_dir(directory)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    if existing_profiles {
        command.args(["--grant", "existing-profile"]);
    }
    configure_os(command);
}

#[cfg(unix)]
fn configure_os(command: &mut Command) {
    #[cfg(target_os = "macos")]
    let (path, vars): (&str, &[&str]) = (
        "/usr/bin:/bin:/usr/sbin:/sbin",
        &["HOME", "USER", "LOGNAME", "TMPDIR"],
    );
    #[cfg(not(target_os = "macos"))]
    let (path, vars): (&str, &[&str]) = (
        "/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin:/snap/bin",
        &[
            "HOME",
            "USER",
            "LOGNAME",
            "TMPDIR",
            "XDG_CONFIG_HOME",
            "XDG_RUNTIME_DIR",
            "DISPLAY",
            "WAYLAND_DISPLAY",
            "DBUS_SESSION_BUS_ADDRESS",
            "XAUTHORITY",
        ],
    );
    command.env("PATH", path).process_group(0);
    for key in vars {
        if let Some(value) = std::env::var_os(key) {
            command.env(key, value);
        }
    }
}

#[cfg(windows)]
fn configure_os(command: &mut Command) {
    use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;
    command.creation_flags(CREATE_NO_WINDOW);
    for key in [
        "SystemRoot",
        "WINDIR",
        "USERPROFILE",
        "LOCALAPPDATA",
        "APPDATA",
        "TEMP",
        "TMP",
        "PATH",
        "ComSpec",
        "HOMEDRIVE",
        "HOMEPATH",
        "ProgramFiles",
        "ProgramFiles(x86)",
    ] {
        if let Some(value) = std::env::var_os(key) {
            command.env(key, value);
        }
    }
}

#[cfg(unix)]
pub(super) fn child_exited(pid: u32) -> io::Result<bool> {
    use std::mem::MaybeUninit;
    let mut status = MaybeUninit::<libc::siginfo_t>::zeroed();
    // SAFETY: status points to initialized, writable storage. WNOWAIT
    // observes our child without making its PID available for reuse.
    let result = unsafe {
        libc::waitid(
            libc::P_PID,
            pid,
            status.as_mut_ptr(),
            libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
        )
    };
    if result < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { status.assume_init().si_pid() } != 0)
}

#[cfg(windows)]
pub(super) fn child_exited(pid: u32) -> io::Result<bool> {
    use windows_sys::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
    use windows_sys::Win32::System::Threading::{
        OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject,
    };
    let handle = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, pid) };
    if handle.is_null() {
        return Ok(true);
    }
    let status = unsafe { WaitForSingleObject(handle, 0) };
    unsafe { CloseHandle(handle) };
    Ok(status == WAIT_OBJECT_0)
}

#[cfg(unix)]
pub(super) fn kill_process_tree(pid: u32) {
    // Retain the unreaped leader as proof that the group ID still
    // belongs to this process, even if the driver crashed first.
    if child_exited(pid).is_ok() {
        unsafe { libc::kill(-(pid as i32), libc::SIGKILL) };
    }
}

#[cfg(windows)]
pub(super) fn kill_process_tree(pid: u32) {
    use std::os::windows::process::CommandExt;
    use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;
    let _ = std::process::Command::new("taskkill")
        .args(["/PID", &pid.to_string(), "/T", "/F"])
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

pub(super) async fn reap_child(mut child: Child) {
    let _ = child.start_kill();
    let _ = tokio::time::timeout(std::time::Duration::from_millis(200), child.wait()).await;
}
