//! A running desktop holds an activity lease. Stage without disturbing it,
//! then let the desktop voluntarily yield when its UI is idle.
use super::*;
use removent_core::update_gate::{BundleMaintenanceLease, MaintenanceLease};

pub(super) struct Prepared {
    pub staged: PathBuf,
    pub policy: UpdatePolicy,
    pub version: String,
    pub created: u64,
}

pub(super) fn idle(paths: &DataPaths, bundle: &Path) -> Result<bool> {
    // Probes only. The transaction takes both locks again before replacement.
    match BundleMaintenanceLease::acquire(bundle)
        .and_then(|_bundle| MaintenanceLease::acquire(paths))
    {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => Ok(false),
        Err(e) => Err(e.into()),
    }
}

pub(super) fn resume_path(paths: &DataPaths) -> PathBuf {
    registration::directory(paths).join("resume-desktop.json")
}

impl Prepared {
    pub(super) fn try_install(
        self,
        paths: &DataPaths,
        bundle: &Path,
        pending: &mut Option<Self>,
    ) -> Result<()> {
        let latest = Settings::load_strict(paths)?;
        ensure!(
            latest.update_check_enabled
                && latest.update_auto_install
                && UpdatePolicy::from_settings(&latest) == self.policy,
            "Automatic update preferences changed"
        );
        if !idle(paths, bundle)? {
            status(
                paths,
                "staged",
                Some(&self.version),
                "Verified update waiting for idle desktop and connections",
            )?;
            *pending = Some(self);
            return Ok(());
        }
        let resume = resume_path(paths);
        let reopen = io::load::<String>(&resume).ok().as_ref() == Some(&self.version);
        status(
            paths,
            "verifying",
            Some(&self.version),
            "Checking startup before installation",
        )?;
        let result = transaction::install(
            paths,
            bundle,
            &self.staged,
            &self.version,
            false,
            &self.policy,
        );
        // A session can start between the idle probe and exclusive admission.
        if let Err(err) = &result
            && err
                .downcast_ref::<std::io::Error>()
                .is_some_and(|e| e.kind() == std::io::ErrorKind::WouldBlock)
            && !paths.run_dir().join("update-maintenance").exists()
        {
            *pending = Some(self);
            return Ok(());
        }
        if reopen {
            io::remove(&resume)?;
            if !paths.run_dir().join("update-maintenance").exists() {
                open_desktop(paths, bundle, true)?;
            }
        }
        result
    }
}

/// Only the desktop belonging to this active installation may volunteer.
/// A resume request is not consent to install: the agent still checks opt-out.
pub fn yield_for_update(paths: &DataPaths, observed: &AgentStatus) -> Result<()> {
    let bundle = crate::install::current_bundle().context("Not a packaged desktop")?;
    record_resume(paths, &bundle, observed, now())
}

fn record_resume(
    paths: &DataPaths,
    bundle: &Path,
    observed: &AgentStatus,
    timestamp: u64,
) -> Result<()> {
    let registered: PathBuf = io::load(&registration::directory(paths).join("installation.json"))?;
    ensure!(
        registered == bundle.canonicalize()?,
        "Different installation"
    );
    let state = read_status(paths)?;
    let version = state.version.as_deref().context("No staged update")?;
    let settings = Settings::load_strict(paths)?;
    ensure!(
        state.version == observed.version
            && observed.state == "staged"
            && state.state == "staged"
            && timestamp
                .checked_sub(state.updated_at)
                .is_some_and(|age| age <= 60)
            && settings.update_check_enabled
            && settings.update_auto_install
            && crate::eligible_upgrade(settings.update_channel, version, env!("CARGO_PKG_VERSION")),
        "Automatic update no longer ready"
    );
    io::save(&resume_path(paths), &version)
}

#[test]
fn only_a_fresh_staged_update_for_this_installation_can_close_the_desktop() {
    let dir = tempfile::tempdir().unwrap();
    let paths = DataPaths {
        root: dir.path().join("profile"),
    };
    paths.ensure_layout().unwrap();
    let agent = registration::directory(&paths);
    io::private_dir(&agent).unwrap();
    let bundle = dir.path().join("Removent.app");
    std::fs::create_dir(&bundle).unwrap();
    io::save(
        &agent.join("installation.json"),
        &bundle.canonicalize().unwrap(),
    )
    .unwrap();
    status(&paths, "staged", Some("99.0.0"), "test").unwrap();
    let observed = read_status(&paths).unwrap();
    let time = observed.updated_at;
    assert!(record_resume(&paths, dir.path(), &observed, time).is_err());
    assert!(record_resume(&paths, &bundle, &observed, time + 61).is_err());
    status(&paths, "staged", Some("100.0.0"), "test").unwrap();
    assert!(record_resume(&paths, &bundle, &observed, time).is_err());
    let observed = read_status(&paths).unwrap();
    Settings::update(&paths, |s| s.update_check_enabled = false).unwrap();
    assert!(record_resume(&paths, &bundle, &observed, observed.updated_at).is_err());
    assert!(!resume_path(&paths).exists());
    Settings::update(&paths, |s| s.update_check_enabled = true).unwrap();
    record_resume(&paths, &bundle, &observed, observed.updated_at).unwrap();
    assert_eq!(io::load::<String>(&resume_path(&paths)).unwrap(), "100.0.0");
    assert!(!agent.join("request.json").exists());
}
