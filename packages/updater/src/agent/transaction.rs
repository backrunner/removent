use super::{
    health, io,
    journal::{Journal, Phase},
    preflight, registration,
};
use anyhow::{Context, Result, ensure};
use removent_core::{
    DataPaths,
    service::Service,
    update_gate::{BundleMaintenanceLease, MaintenanceLease, bundle_marker},
};
use std::{fs, path::Path, time::Duration};

fn service(paths: &DataPaths, bundle: &Path) -> Result<Service> {
    Service::new(paths.clone(), bundle.join("Contents/MacOS/removentd"))
}
fn marker(paths: &DataPaths) -> std::path::PathBuf {
    paths.run_dir().join("update-maintenance")
}

fn owned_marker(paths: &DataPaths, bundle: &Path) -> Result<Option<std::path::PathBuf>> {
    let global = bundle_marker(bundle)?;
    if !global.try_exists()? {
        return Ok(None);
    }
    let owner: std::path::PathBuf = io::load(&global)?;
    ensure!(
        owner == paths.root.canonicalize()?,
        "Another data directory owns the recovery marker"
    );
    Ok(Some(global))
}

fn clear_markers(paths: &DataPaths, bundle: &Path) -> Result<()> {
    if let Some(global) = owned_marker(paths, bundle)? {
        io::remove(&global)?;
    }
    io::remove(&marker(paths))
}

fn verify_version(bundle: &Path, expected: &str) -> Result<()> {
    preflight::verify(bundle)?;
    ensure!(
        crate::bundle_version(bundle).map_err(anyhow::Error::msg)? == expected,
        "Unexpected application version at {}",
        bundle.display()
    );
    Ok(())
}

pub(super) fn rollback(
    paths: &DataPaths,
    tx: &mut Journal,
    log: &Path,
    lease: &MaintenanceLease,
) -> Result<()> {
    // Validate the recovery copy BEFORE deleting or stopping anything. A disk
    // error affecting the backup must never destroy a still-usable installation.
    tx.validate(&tx.bundle)?;
    let has_backup = tx.backup.try_exists()?;
    let restore_from = if has_backup { &tx.backup } else { &tx.bundle };
    verify_version(restore_from, &tx.previous)
        .context("Known-good rollback copy is unavailable; installation left untouched")?;
    let service = service(paths, &tx.bundle)?;
    if has_backup {
        if tx.bundle.try_exists()? {
            // A renamed copy keeps its inode even if it no longer launches.
            // For older workers without a receipt, verify the signed candidate.
            if preflight::Incoming::owns_copy(&tx.bundle, &registration::directory(paths))? {
                if let Ok(installed) = crate::bundle_version(&tx.bundle) {
                    ensure!(
                        installed == tx.version,
                        "Another version was installed during recovery"
                    );
                }
            } else {
                verify_version(&tx.bundle, &tx.version)
                    .context("Unrecognized installation at the recovery target")?;
            }
        }
        service.quiesce_for_update(lease)?;
        // Stop only our own tray. Its known launch path is unchanged after rename.
        crate::tray::stop_tray(paths, &tx.bundle)?;
    }
    let restored_journal = tx.restore(log);
    // Restoration must verify the prior known-good copy before running it.
    verify_version(&tx.bundle, &tx.previous)?;
    if tx.resume_host {
        service.resume_after_update(lease)?;
    }
    if let Err(error) =
        preflight::Incoming::discard_orphan(&tx.bundle, &registration::directory(paths))
    {
        tracing::warn!(%error, "could not clean up rolled-back update");
    }
    clear_markers(paths, &tx.bundle)?;
    if tx.resume_tray && crate::tray::tray_process(paths, &tx.bundle)?.is_none() {
        crate::tray::start_tray(paths, &tx.bundle)?;
    }
    if let Err(error) = restored_journal {
        // The old program is already back and verified. A full disk must not
        // prevent restarting it merely because the final journal write failed.
        tracing::warn!(%error, "rollback restored service; journal repair pending");
    }
    Ok(())
}

/// Recovery precedes settings, feed access and opt-out: a disabled updater must
/// still finish restoring a transaction that already stopped the host.
pub fn recover(paths: &DataPaths, bundle: &Path) -> Result<()> {
    let log = registration::directory(paths).join("journal.json");
    if !log.try_exists()? {
        ensure!(
            !marker(paths).try_exists()?,
            "Update marker has no recovery journal"
        );
        return cleanup_if_idle(paths, bundle);
    }
    let mut tx: Journal = io::load(&log)?;
    tx.validate(bundle)?;
    if matches!(tx.phase, Phase::Committed | Phase::RolledBack)
        && !marker(paths).try_exists()?
        && !bundle_marker(bundle)?.try_exists()?
    {
        return cleanup_if_idle(paths, bundle);
    }
    let bundle_lock = BundleMaintenanceLease::acquire(bundle)?;
    let global = owned_marker(paths, bundle)?;
    if tx.phase == Phase::Committed {
        verify_version(bundle, &tx.version)?;
        let result = finish_commit(paths, &tx, bundle_lock);
        return super::unattended::finish_relaunch(paths, bundle, &tx.version, tx.reopen, result);
    }
    if !tx.backup.try_exists()?
        && !marker(paths).try_exists()?
        && global.is_none()
        && crate::bundle_version(bundle).ok().as_deref() == Some(tx.previous.as_str())
    {
        preflight::verify(bundle)?;
        preflight::Incoming::discard_orphan(bundle, &registration::directory(paths))?;
        if tx.phase == Phase::Verifying {
            let _ = super::reject_version(paths, &tx.version);
        }
        tx.phase = Phase::RolledBack;
        tx.save(&log)?;
        drop(bundle_lock);
        return super::unattended::finish_relaunch(paths, bundle, &tx.version, tx.reopen, Ok(()));
    }
    let lease = MaintenanceLease::acquire(paths)?;
    let replacing = tx.phase == Phase::Verifying
        || (tx.phase == Phase::Installing && tx.backup.try_exists()?);
    rollback(paths, &mut tx, &log, &lease)?;
    drop(lease);
    drop(bundle_lock);
    if replacing {
        super::reject_version(paths, &tx.version)?;
    }
    let result = super::status(
        paths,
        "rolled_back",
        Some(&tx.version),
        "The previous version was restored. A newer repair update can still be installed.",
    );
    super::unattended::finish_relaunch(paths, bundle, &tx.version, tx.reopen, result)
}

fn cleanup_if_idle(paths: &DataPaths, bundle: &Path) -> Result<()> {
    let incoming = bundle.with_extension("app.update-incoming");
    let dir = registration::directory(paths);
    if !incoming.try_exists()? && !dir.join("incoming-copy.json").try_exists()? {
        return Ok(());
    }
    let _lock = match BundleMaintenanceLease::acquire(bundle) {
        Ok(lock) => lock,
        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => return Ok(()),
        Err(e) => return Err(e.into()),
    };
    if !bundle_marker(bundle)?.try_exists()? {
        preflight::Incoming::discard_orphan(bundle, &dir)?;
    }
    Ok(())
}

pub fn install(
    paths: &DataPaths,
    bundle: &Path,
    staged: &Path,
    version: &str,
    reopen: bool,
    policy: &crate::UpdatePolicy,
) -> Result<()> {
    // Serialize the baseline and permission comparison across data profiles.
    let bundle_lock = BundleMaintenanceLease::acquire(bundle)?;
    ensure!(
        !bundle_marker(bundle)?.try_exists()? && !marker(paths).try_exists()?,
        "Unfinished installation recovery"
    );
    preflight::installation(bundle, staged)?;
    let current = crate::bundle_version(bundle).map_err(anyhow::Error::msg)?;
    ensure!(
        crate::is_newer(version, &current),
        "The installed app is already newer"
    );
    let dir = registration::directory(paths);
    let log = dir.join("journal.json");
    let mut tx = Journal::new(bundle, version, &current);
    tx.validate(bundle)?;
    preflight::Incoming::discard_orphan(bundle, &dir)?;
    // Launch only the verified .app in the download cache. Launch Services
    // must never register the transient rename target as an application.
    ensure!(
        staged.extension().is_some_and(|ext| ext == "app")
            && crate::bundle_version(staged).map_err(anyhow::Error::msg)? == version,
        "Unexpected staged application or version"
    );
    health::desktop_smoke(staged, version)?;
    let incoming = preflight::copy(staged, &tx.incoming, &dir)?;
    ensure!(
        crate::bundle_version(&tx.incoming).map_err(anyhow::Error::msg)? == version,
        "Copied candidate version changed"
    );
    let lease = MaintenanceLease::acquire(paths)?;
    let latest = removent_core::Settings::load_strict(paths)?;
    ensure!(
        crate::UpdatePolicy::from_settings(&latest) == *policy
            && (reopen || (latest.update_check_enabled && latest.update_auto_install)),
        "Update preferences changed; installation cancelled"
    );
    let svc = service(paths, bundle)?;
    let before = svc.status()?;
    ensure!(
        before.managed || !before.reachable,
        "Stop the unmanaged development host before updating"
    );
    if before.reachable {
        let aware = match removent_core::DataDirLock::acquire_at(
            &paths.run_dir().join("update-aware-daemon.lock"),
        ) {
            Err(removent_core::CoreError::AlreadyRunning) => true,
            Ok(_) => false,
            Err(error) => return Err(error.into()),
        };
        ensure!(
            aware,
            "The running host predates safe idle updates; restart the host from General settings before automatic installation"
        );
    }
    tx.resume_host = !before.stopped_by_user && (before.managed || before.reachable);
    if before.reachable {
        tx.baseline = Some(
            health::read(paths).context("Cannot verify the running host before installation")?,
        );
    }
    if let Some(baseline) = &tx.baseline {
        ensure!(
            baseline.status.sessions.is_empty(),
            "A host session is still active"
        );
        ensure!(
            !baseline.status.running
                || (baseline.status.screen_recording_granted
                    && baseline.status.accessibility_granted),
            "Grant Screen Recording and Accessibility before unattended installation"
        );
    }
    if tx.baseline.is_none() && paths.device_cert().exists() {
        // Only the public certificate is read; credentials never leave storage.
        let fingerprint = crate::sha256_file(&paths.device_cert()).map_err(anyhow::Error::msg)?;
        tx.baseline = Some(health::Health {
            version: current.clone(),
            pid: 0,
            status: removent_core::ipc::StatusReport {
                fp_short: fingerprint[..16].into(),
                ..Default::default()
            },
        });
    }
    tx.resume_tray = crate::tray::tray_process(paths, bundle)?.is_some();
    tx.reopen = reopen;
    if let Some(baseline) = tx.baseline.as_mut() {
        // Health history needs identity/grants, never an invitation secret.
        baseline.status.pending_pin = None;
    }
    // Retire only a backup belonging to an already completed transaction.
    if tx.backup.try_exists()? {
        let previous: Journal = io::load(&log)?;
        previous.validate(bundle)?;
        ensure!(
            previous.phase == Phase::Committed,
            "Previous recovery is unfinished"
        );
        verify_version(&tx.backup, &previous.previous).context("Unrecognized update backup")?;
        fs::remove_dir_all(&tx.backup)?;
    }
    tx.save(&log)?;
    io::save(&bundle_marker(bundle)?, &paths.root.canonicalize()?)?;
    io::write(&marker(paths), b"Recovery agent owns this installation\n")?;
    let attempt = (|| -> Result<()> {
        svc.quiesce_for_update(&lease)?;
        crate::tray::stop_tray(paths, bundle)?;
        // Last verification after all application processes have quiesced.
        tx.validate(bundle)?;
        verify_version(bundle, &current)?;
        verify_version(&tx.incoming, version)?;
        tx.publish(&log)?;
        verify_host(paths, &svc, &lease, &tx)?;
        tx.phase = Phase::Committed;
        tx.save(&log)
    })();
    if let Err(error) = attempt {
        // Failure to persist the rejection must not strand a stopped host.
        let rejection = if tx.phase == Phase::Verifying
            || (tx.phase == Phase::Installing && tx.backup.exists())
        {
            super::reject_version(paths, version)
        } else {
            Ok(())
        };
        rollback(paths, &mut tx, &log, &lease)
            .with_context(|| format!("Update failed ({error:#}); recovery still pending"))?;
        rejection.context("Previous version restored but could not record failed update")?;
        return Err(error.context("Update failed; previous version restored"));
    }
    drop(incoming);
    drop(lease);
    finish_commit(paths, &tx, bundle_lock)
}

fn verify_host(
    paths: &DataPaths,
    svc: &Service,
    lease: &MaintenanceLease,
    tx: &Journal,
) -> Result<()> {
    if tx.resume_host && !removent_core::service_intent::is_stopped(paths)? {
        let result = svc.resume_after_update(lease).and_then(|()| {
            health::probation(
                paths,
                &tx.version,
                tx.baseline.as_ref(),
                Duration::from_secs(60),
            )
        });
        if !removent_core::service_intent::is_stopped(paths)? {
            return result;
        }
    }
    // A stop can arrive during launch or probation. Keep the user host stopped
    // and require the same disposable probe as a host stopped before install.
    health::daemon_smoke(&tx.bundle, &tx.version)
}

// After the durable commit, an error must never roll back a healthy host.
fn finish_commit(
    paths: &DataPaths,
    tx: &Journal,
    bundle_lock: BundleMaintenanceLease,
) -> Result<()> {
    let bundle = &tx.bundle;
    let version = &tx.version;
    let staged = super::supervisor::stage(paths, bundle);
    clear_markers(paths, bundle)?;
    drop(bundle_lock);
    if tx.resume_tray && crate::tray::tray_process(paths, bundle)?.is_none() {
        crate::tray::start_tray(paths, bundle)?;
    }
    staged?;
    let system = removent_core::system_service::status()?;
    if system.installed && system.version != *version {
        super::status(
            paths,
            "needs_admin",
            Some(version),
            "The user-session host was updated. The login-window host keeps its working version; open General settings to update it with administrator approval.",
        )?;
    } else {
        super::status(
            paths,
            "installed",
            Some(version),
            "Update installed and startup checks passed",
        )?;
    }
    Ok(())
}
