//! User-session launchd management, shared by the app and packaged CLI/tray.
//! Installations default to login startup; explicit user choices survive updates.

use crate::{DataDirLock, DataPaths};
use anyhow::{Context, Result, bail, ensure};
use serde::Serialize;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::{Duration, Instant};

pub const LABEL: &str = "com.alkinum.removent.daemon";

pub struct Service {
    pub paths: DataPaths,
    executable: PathBuf,
    login_file: PathBuf,
    label: String,
}

#[derive(Serialize)]
pub struct ServiceStatus {
    pub launch_at_login: bool,
    pub managed: bool,
    pub reachable: bool,
    pub stopped_by_user: bool,
}

impl Service {
    pub fn new(paths: DataPaths, executable: PathBuf) -> Result<Self> {
        // Canonicalize only after creating the root: /tmp is a symlink on
        // macOS, and a not-yet-existing custom root must get the same job label
        // on its first start and all subsequent management commands.
        paths.ensure_layout()?;
        let home = std::env::var_os("HOME").context("HOME is unavailable")?;
        let home = PathBuf::from(home);
        let default_data = home.join("Library/Application Support/removent/userdata");
        let normalize = |p: &Path| p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
        let label = if normalize(&paths.root) == normalize(&default_data) {
            LABEL.into()
        } else {
            // Development/custom data directories must never control the
            // installed application's job or replace its login registration.
            use sha2::{Digest, Sha256};
            let digest = hex::encode(Sha256::digest(
                normalize(&paths.root).as_os_str().as_encoded_bytes(),
            ));
            format!("{LABEL}.{}", &digest[..12])
        };
        Ok(Self {
            paths,
            executable,
            login_file: home.join(format!("Library/LaunchAgents/{label}.plist")),
            label,
        })
    }

    fn domain(&self) -> String {
        format!("gui/{}", unsafe { libc::getuid() })
    }

    fn target(&self) -> String {
        format!("{}/{}", self.domain(), self.label)
    }

    fn launchctl(&self, args: &[&str]) -> Result<Output> {
        crate::process::run_bounded(
            Command::new("/bin/launchctl").args(args),
            Duration::from_secs(15),
        )
        .context("Could not run launchctl")
    }

    fn checked(&self, args: &[&str]) -> Result<()> {
        let out = self.launchctl(args)?;
        ensure!(
            out.status.success(),
            "launchctl {}: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        );
        Ok(())
    }

    pub fn status(&self) -> Result<ServiceStatus> {
        Ok(ServiceStatus {
            // Persistence and runtime state are separate: deleting the login
            // registration must not terminate an active remote session.
            launch_at_login: self.login_file.is_file(),
            managed: self.launchctl(&["print", &self.target()])?.status.success(),
            reachable: self.reachable(),
            stopped_by_user: crate::service_intent::is_stopped(&self.paths)?,
        })
    }

    fn reachable(&self) -> bool {
        std::os::unix::net::UnixStream::connect(self.paths.daemon_socket()).is_ok()
    }

    fn lock(&self) -> Result<DataDirLock> {
        self.paths.ensure_layout()?;
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            match DataDirLock::acquire_at(&self.paths.run_dir().join("service.lock")) {
                Ok(lock) => return Ok(lock),
                Err(crate::CoreError::AlreadyRunning) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(50))
                }
                Err(error) => {
                    return Err(
                        anyhow::Error::new(error).context("Could not lock service management")
                    );
                }
            }
        }
    }

    fn plist(&self) -> Result<String> {
        let exe = self
            .executable
            .canonicalize()
            .context("removentd was not found")?;
        let data = self.paths.root.canonicalize()?;
        Ok(render_plist(&self.label, &exe, &data))
    }

    /// Start independently of both UI processes. Never launch a competing
    /// instance against a live daemon using the same data directory.
    pub fn start(&self) -> Result<()> {
        let _lock = self.lock()?;
        let _activity = crate::update_gate::ActivityLease::acquire(&self.paths)?;
        crate::service_intent::set_stopped(&self.paths, false)?;
        self.start_locked()
    }

    /// Automatic startup/watchdog: never override an explicit stop. Check the
    /// intent under the same lock as start/stop so a stale poll cannot restart it.
    pub fn ensure_running(&self) -> Result<()> {
        let _lock = self.lock()?;
        let Ok(_activity) = crate::update_gate::ActivityLease::acquire(&self.paths) else {
            return Ok(());
        };
        if !crate::service_intent::is_stopped(&self.paths)? {
            self.start_locked()?;
        }
        Ok(())
    }

    fn start_locked(&self) -> Result<()> {
        self.launch_locked()?;
        self.wait_for_ipc(Duration::from_secs(10))
    }

    fn launch_locked(&self) -> Result<()> {
        let status = self.status()?;
        if status.reachable {
            return Ok(());
        }
        crate::logging::bound_stdio_logs(&self.paths, &["removentd.out.log", "removentd.err.log"]);
        if status.managed {
            self.checked(&["kickstart", &self.target()])?;
        } else {
            let plist = self.plist()?;
            let transient = self.paths.run_dir().join(format!("{}.plist", self.label));
            if std::fs::read(&transient).ok().as_deref() != Some(plist.as_bytes()) {
                crate::settings::atomic_write(&transient, plist.as_bytes())?;
            }
            self.checked(&["enable", &self.target()])?;
            self.checked(&[
                "bootstrap",
                &self.domain(),
                transient.to_str().context("Invalid plist path")?,
            ])?;
        }
        Ok(())
    }

    fn wait_for_ipc(&self, timeout: Duration) -> Result<()> {
        let deadline = Instant::now() + timeout;
        loop {
            if self.reachable() || crate::service_intent::is_stopped(&self.paths)? {
                return Ok(());
            }
            if Instant::now() >= deadline {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        bail!(
            "removentd did not become ready; check {}/logs and System Settings > General > Login Items",
            self.paths.root.display()
        )
    }

    /// Register future logins without restarting a running service. Existing
    /// unmanaged instances are adopted on the next login or explicit restart.
    pub fn set_launch_at_login(&self, on: bool) -> Result<()> {
        let _activity = crate::update_gate::ActivityLease::acquire(&self.paths)?;
        let _lock = self.lock()?;
        self.set_launch_at_login_locked(on)
    }

    fn login_choice_file(&self) -> PathBuf {
        self.paths.run_dir().join("login-startup-configured")
    }

    /// Used by installers and the installed bundle launcher. Never undo a later
    /// explicit login-off or a manual stop, and refresh retained bundle paths.
    pub fn install_defaults(&self) -> Result<()> {
        let _activity = crate::update_gate::ActivityLease::acquire(&self.paths)?;
        let _lock = self.lock()?;
        if self.login_file.is_file() {
            crate::settings::atomic_write(&self.login_file, self.plist()?.as_bytes())?;
        }
        if self.login_choice_file().try_exists()? || crate::service_intent::is_stopped(&self.paths)?
        {
            return Ok(());
        }
        self.set_launch_at_login_locked(true)
    }

    fn set_launch_at_login_locked(&self, on: bool) -> Result<()> {
        // Persist the explicit choice before changing launchd registration. If
        // setup fails, restore the marker so a later install can retry safely.
        let choice = self.login_choice_file();
        let previous_choice = std::fs::read(&choice).ok();
        crate::settings::atomic_write(&choice, b"1\n")?;
        let result = self.apply_launch_at_login_locked(on);
        if result.is_err() {
            if let Some(previous) = previous_choice {
                crate::settings::atomic_write(&choice, &previous)?;
            } else {
                std::fs::remove_file(&choice)?;
            }
        }
        result
    }

    fn apply_launch_at_login_locked(&self, on: bool) -> Result<()> {
        if on {
            let plist = self.plist()?;
            std::fs::create_dir_all(self.login_file.parent().unwrap())?;
            let previous = std::fs::read(&self.login_file).ok();
            crate::settings::atomic_write(&self.login_file, plist.as_bytes())?;
            crate::service_intent::set_stopped(&self.paths, false)?;
            if let Err(error) = self
                .checked(&["enable", &self.target()])
                .and_then(|_| self.start_locked())
            {
                if let Some(previous) = previous {
                    crate::settings::atomic_write(&self.login_file, &previous)?;
                } else {
                    std::fs::remove_file(&self.login_file)?;
                }
                return Err(error);
            }
        } else {
            match std::fs::remove_file(&self.login_file) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(e.into()),
            }
        }
        Ok(())
    }

    /// Explicit process stop/restart. bootout removes KeepAlive before waiting
    /// for graceful shutdown, so launchd cannot race the replacement process.
    pub fn stop(&self) -> Result<()> {
        let _lock = self.lock()?;
        crate::service_intent::set_stopped(&self.paths, true)?;
        self.stop_locked()
    }

    pub fn restart(&self) -> Result<()> {
        let _lock = self.lock()?;
        let _activity = crate::update_gate::ActivityLease::acquire(&self.paths)?;
        crate::service_intent::set_stopped(&self.paths, true)?;
        self.stop_locked()?;
        crate::service_intent::set_stopped(&self.paths, false)?;
        self.start_locked()
    }

    /// Update-only lifecycle; never manufacture a user stop or clear a stop
    /// recorded while the update was in progress. The caller holds admission.
    pub fn quiesce_for_update(&self, _lease: &crate::update_gate::MaintenanceLease) -> Result<()> {
        let _lock = self.lock()?;
        let status = self.status()?;
        ensure!(
            status.managed || !status.reachable,
            "Unmanaged host requires a manual update"
        );
        self.stop_locked()
    }

    pub fn resume_after_update(&self, _lease: &crate::update_gate::MaintenanceLease) -> Result<()> {
        let lock = self.lock()?;
        if crate::service_intent::is_stopped(&self.paths)? {
            return Ok(());
        }
        self.launch_locked()?;
        // Maintenance excludes competing starts. Leave explicit stop available
        // while waiting through launchd's ten-second throttle and a full retry.
        drop(lock);
        self.wait_for_ipc(Duration::from_secs(25))
            .context("Resuming the host after application replacement")
    }

    fn stop_locked(&self) -> Result<()> {
        let status = self.status()?;
        if status.managed {
            self.checked(&["bootout", &self.target()])?;
        } else if status.reachable {
            // Foreground development/test daemons are not launchd-managed. Target the
            // authenticated per-user socket, never a name-wide pkill.
            use std::io::{BufRead, BufReader, Read, Write};
            let mut socket = std::os::unix::net::UnixStream::connect(self.paths.daemon_socket())?;
            socket.set_read_timeout(Some(Duration::from_secs(3)))?;
            socket.set_write_timeout(Some(Duration::from_secs(3)))?;
            socket.write_all(b"{\"type\":\"shutdown\"}\n")?;
            let mut reply = String::new();
            BufReader::new(socket).take(1 << 20).read_line(&mut reply)?;
        }
        // bootout can return before launchd has retired the job. A new
        // bootstrap must not see the old label and kickstart the outgoing job.
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            match DataDirLock::acquire_at(&self.paths.daemon_lock_file()) {
                Ok(lock) => {
                    drop(lock);
                    if !self.reachable()
                        && (!status.managed
                            || !self.launchctl(&["print", &self.target()])?.status.success())
                    {
                        return Ok(());
                    }
                }
                Err(crate::CoreError::AlreadyRunning) => {}
                Err(error) => return Err(error.into()),
            }
            ensure!(
                Instant::now() < deadline,
                "removentd is still shutting down"
            );
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

fn render_plist(label: &str, executable: &Path, data: &Path) -> String {
    fn xml(value: &str) -> String {
        value
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
    }
    include_str!("../../../infra/macos/com.alkinum.removent.daemon.plist")
        .replace("com.alkinum.removent.daemon", &xml(label))
        .replace("@EXE@", &xml(&executable.to_string_lossy()))
        .replace("@DATA@", &xml(&data.to_string_lossy()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_custom_directory_keeps_its_job_label() {
        let tmp = tempfile::tempdir_in("/tmp").unwrap();
        let paths = DataPaths {
            root: tmp.path().join("not-created-yet"),
        };
        let first = Service::new(paths.clone(), "/bin/true".into()).unwrap();
        let next = Service::new(paths, "/bin/true".into()).unwrap();
        assert_eq!(first.label, next.label);
        assert_eq!(first.login_file, next.login_file);
        assert_ne!(first.label, LABEL);
    }

    #[test]
    fn installation_defaults_preserve_explicit_login_off_and_manual_stop() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = DataPaths {
            root: tmp.path().join("data"),
        };
        let mut service = Service::new(paths.clone(), tmp.path().join("missing-daemon")).unwrap();
        service.login_file = tmp.path().join("LaunchAgents/test.plist");
        service.set_launch_at_login(false).unwrap();
        assert!(service.login_choice_file().is_file());
        service.install_defaults().unwrap();
        assert!(!service.login_file.exists());
        std::fs::remove_file(service.login_choice_file()).unwrap();
        crate::service_intent::set_stopped(&paths, true).unwrap();
        service.install_defaults().unwrap();
        assert!(!service.login_file.exists());
        assert!(crate::service_intent::is_stopped(&paths).unwrap());
        crate::service_intent::set_stopped(&paths, false).unwrap();
        assert!(service.install_defaults().is_err());
        assert!(
            !service.login_choice_file().exists(),
            "failed setup must remain retryable"
        );
    }

    #[test]
    fn plist_handles_spaces_and_xml_in_paths() {
        let text = render_plist(
            LABEL,
            Path::new("/Applications/Test & <New>.app/removentd"),
            Path::new("/Users/a b/data"),
        );
        assert!(text.contains("Test &amp; &lt;New&gt;.app/removentd"));
        assert!(text.contains("/Users/a b/data/logs/removentd.err.log"));
        assert!(text.contains("<key>Umask</key>"));
        assert!(!text.contains("@EXE@"));
        assert!(!text.contains("@DATA@"));
    }

    /// Uses a private label, fake server, data directory and login directory.
    /// No personal Removent process or login registration is touched.
    #[test]
    #[ignore = "requires a macOS GUI launchd session"]
    fn launchd_lifecycle() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::Builder::new()
            .prefix("removent-svc-")
            .tempdir_in("/tmp")
            .unwrap();
        let paths = DataPaths {
            root: tmp.path().join("data"),
        };
        let exe = tmp.path().join("fake-server");
        std::fs::write(
            &exe,
            r#"#!/usr/bin/python3
import fcntl, os, pathlib, signal, socket, sys, time
root = pathlib.Path(os.environ['REMOVENT_DATA_DIR'])
lock = (root / '.daemon.lock').open('w')
fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
if (root / 'delay-start').exists():
    (root / 'delay-start').unlink()
    time.sleep(11)
path = root / 'run/removentd.sock'
path.unlink(missing_ok=True)
server = socket.socket(socket.AF_UNIX)
server.bind(str(path))
server.listen()
(root / 'pid').write_text(str(os.getpid()))
def stop(*args):
    path.unlink(missing_ok=True)
    sys.exit(0)
signal.signal(signal.SIGTERM, stop)
while True:
    client, _ = server.accept()
    client.close()
"#,
        )
        .unwrap();
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut service = Service::new(paths.clone(), exe).unwrap();
        service.login_file = tmp.path().join("LaunchAgents/test.plist");
        struct Cleanup<'a>(&'a Service);
        impl Drop for Cleanup<'_> {
            fn drop(&mut self) {
                let _ = self.0.launchctl(&["bootout", &self.0.target()]);
            }
        }
        let _cleanup = Cleanup(&service);
        service.start().unwrap();
        assert!(service.status().unwrap().managed);
        assert!(service.status().unwrap().reachable);
        assert!(!service.status().unwrap().launch_at_login);
        let pid = || std::fs::read_to_string(paths.root.join("pid")).unwrap();
        let original_pid = pid();
        service.start().unwrap();
        service.install_defaults().unwrap();
        assert!(service.status().unwrap().launch_at_login);
        assert!(service.login_choice_file().is_file());
        service.set_launch_at_login(false).unwrap();
        service.install_defaults().unwrap();
        assert!(!service.status().unwrap().launch_at_login);
        assert_eq!(
            pid(),
            original_pid,
            "login switches must not interrupt a session"
        );
        let parsed: i32 = original_pid.parse().unwrap();
        assert_eq!(unsafe { libc::kill(parsed, libc::SIGKILL) }, 0);
        let deadline = Instant::now() + Duration::from_secs(25);
        while pid() == original_pid || !service.status().unwrap().reachable {
            assert!(
                Instant::now() < deadline,
                "launchd did not recover the crashed server"
            );
            std::thread::sleep(Duration::from_millis(100));
        }
        service.restart().unwrap();
        assert!(service.status().unwrap().reachable);
        service.stop().unwrap();
        assert!(!service.status().unwrap().reachable);
        assert!(!service.status().unwrap().managed);
        assert!(service.status().unwrap().stopped_by_user);
        // A disconnected tray and a reopened desktop must both respect stop.
        std::thread::scope(|scope| {
            for _ in 0..4 {
                scope.spawn(|| service.ensure_running().unwrap());
            }
        });
        assert!(!service.status().unwrap().managed);
        // Concurrent explicit starts serialize and retain a single process.
        std::thread::scope(|scope| {
            for _ in 0..4 {
                scope.spawn(|| service.start().unwrap());
            }
        });
        assert!(!service.status().unwrap().stopped_by_user);
        let restarted_pid = pid();
        service.ensure_running().unwrap();
        assert_eq!(pid(), restarted_pid);
        // A launchd throttle plus IPC initialization exceeds the old ten
        // second deadline. Only the update/rollback path gets the extra time.
        let lease = crate::update_gate::MaintenanceLease::acquire(&paths).unwrap();
        service.quiesce_for_update(&lease).unwrap();
        assert!(!service.status().unwrap().managed);
        std::fs::write(paths.root.join("delay-start"), "").unwrap();
        service.resume_after_update(&lease).unwrap();
        assert!(!paths.root.join("delay-start").exists());
        assert_ne!(pid(), restarted_pid);
        assert!(service.status().unwrap().reachable);
        service.stop().unwrap();
        service.resume_after_update(&lease).unwrap();
        assert!(!service.status().unwrap().managed);
        assert!(service.status().unwrap().stopped_by_user);
    }
}
