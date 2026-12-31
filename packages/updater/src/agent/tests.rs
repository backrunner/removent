use super::*;

#[test]
fn defaults_enable_installation_but_preserve_an_existing_check_opt_out() {
    let dir = tempfile::tempdir().unwrap();
    let paths = DataPaths {
        root: dir.path().into(),
    };
    assert!(Settings::load_strict(&paths).unwrap().update_auto_install);
    std::fs::write(paths.settings_file(), "update_check_enabled = false\n").unwrap();
    let old = Settings::load_strict(&paths).unwrap();
    assert!(!old.update_check_enabled);
    assert!(old.update_auto_install);
    Settings::update(&paths, |s| s.update_auto_install = false).unwrap();
    assert!(!Settings::load_strict(&paths).unwrap().update_auto_install);
}

#[test]
fn a_bad_release_does_not_block_a_higher_repair_release_or_erase_opt_out() {
    let dir = tempfile::tempdir().unwrap();
    let paths = DataPaths {
        root: dir.path().into(),
    };
    io::private_dir(&registration::directory(&paths)).unwrap();
    reject_version(&paths, "1.2.0").unwrap();
    reject_version(&paths, "1.2.0").unwrap();
    assert!(rejected(&paths, "1.2.0").unwrap());
    assert!(!rejected(&paths, "1.2.1").unwrap());
    assert!(crate::manifest::eligible_upgrade(
        removent_core::UpdateChannel::Stable,
        "1.2.1",
        "1.1.0"
    ));
}

#[test]
fn unsafe_or_corrupt_state_is_never_treated_as_permission_to_install() {
    let dir = tempfile::tempdir().unwrap();
    let paths = DataPaths {
        root: dir.path().into(),
    };
    std::fs::write(paths.settings_file(), "update_auto_install = [broken").unwrap();
    assert!(Settings::load_strict(&paths).is_err());
    assert!(paths.settings_file().exists());
    let target = dir.path().join("real.json");
    io::save(&target, &true).unwrap();
    let link = dir.path().join("link.json");
    std::os::unix::fs::symlink(&target, &link).unwrap();
    assert!(io::load::<bool>(&link).is_err());
    std::fs::write(&target, b"partial").unwrap();
    assert!(io::load::<bool>(&target).is_err());
}

#[test]
fn staged_upgrade_waits_for_all_activity_and_respects_late_opt_out() {
    let root = tempfile::tempdir().unwrap();
    let paths = DataPaths {
        root: root.path().join("data"),
    };
    paths.ensure_layout().unwrap();
    let dir = registration::directory(&paths);
    io::private_dir(&dir).unwrap();
    let bundle = root.path().join("Removent.app");
    let activity = removent_core::update_gate::ActivityLease::acquire(&paths).unwrap();
    let other = removent_core::update_gate::ActivityLease::acquire(&paths).unwrap();
    let mut pending = Some(Prepared {
        policy: UpdatePolicy::from_settings(&Settings::default()),
        created: now(),
        staged: dir.join("stage"),
        version: "5.0.0".into(),
    });
    io::save(&dir.join("last-check.json"), &now()).unwrap();
    check(&paths, &bundle, &mut pending).unwrap();
    let state = read_status(&paths).unwrap();
    assert_eq!(state.state, "staged");
    assert_eq!(state.version.as_deref(), Some("5.0.0"));
    drop(activity);
    check(&paths, &bundle, &mut pending).unwrap();
    assert!(pending.is_some());
    assert!(!unattended::idle(&paths, &bundle).unwrap());
    drop(other);
    assert!(unattended::idle(&paths, &bundle).unwrap());
    Settings::update(&paths, |s| s.update_auto_install = false).unwrap();
    check(&paths, &bundle, &mut pending).unwrap();
    assert_eq!(read_status(&paths).unwrap().state, "disabled");
    assert!(pending.is_none());
    assert!(!dir.join("journal.json").exists());
    assert!(!dir.join("last-check.json").exists());

    // A worker restart forgets the in-memory candidate. Disabling installation
    // must still revoke the old permission to reopen the desktop.
    let resume = unattended::resume_path(&paths);
    io::save(&resume, &"5.0.0").unwrap();
    check(&paths, &bundle, &mut pending).unwrap();
    assert!(!resume.exists());
}

#[test]
fn invalid_manual_request_cannot_launch_or_replace_the_desktop() {
    let root = tempfile::tempdir().unwrap();
    let paths = DataPaths {
        root: root.path().join("data"),
    };
    paths.ensure_layout().unwrap();
    let dir = registration::directory(&paths);
    io::private_dir(&dir).unwrap();
    let bundle = root.path().join("Removent.app");
    let policy = UpdatePolicy::from_settings(&Settings::default());
    let mut manifest = crate::tests::manifest();
    manifest.version = "5.0.0".into();
    let request = dir.join("request.json");
    assert!(request_install(&paths, &bundle, &manifest, &bundle, &policy).is_err());
    assert!(!request.exists());
    io::save(&request, &Request { manifest, policy }).unwrap();
    let lease = removent_core::update_gate::ActivityLease::acquire(&paths).unwrap();
    check(&paths, &bundle, &mut None).unwrap();
    assert!(request.exists());
    drop(lease);
    let error = check(&paths, &bundle, &mut None).unwrap_err();
    assert!(error.to_string().contains("Invalid update signature"));
    assert!(!request.exists() && !dir.join("journal.json").exists());
}

#[test]
fn pending_recovery_preserves_relaunch_intent_and_avoids_a_second_launch() {
    let root = tempfile::tempdir().unwrap();
    let paths = DataPaths {
        root: root.path().join("data"),
    };
    paths.ensure_layout().unwrap();
    io::private_dir(&registration::directory(&paths)).unwrap();
    let bundle = root.path().join("Removent.app");
    let resume = unattended::resume_path(&paths);
    io::save(&resume, &"2.0.0").unwrap();
    io::write(&paths.run_dir().join("update-maintenance"), b"recover").unwrap();
    for manual in [false, true] {
        let failure = Err(anyhow::anyhow!("recovery pending"));
        let error =
            unattended::finish_relaunch(&paths, &bundle, "2.0.0", manual, failure).unwrap_err();
        assert_eq!(error.to_string(), "recovery pending");
        assert!(resume.exists());
    }
    io::remove(&paths.run_dir().join("update-maintenance")).unwrap();
    unattended::finish_relaunch(&paths, &bundle, "3.0.0", false, Ok(())).unwrap();
    assert!(resume.exists());
}

#[test]
fn cached_archive_must_match_both_digest_and_release_signature() {
    let root = tempfile::tempdir().unwrap();
    let paths = DataPaths {
        root: root.path().join("data"),
    };
    let cache = DataPaths {
        root: root.path().join("cache"),
    };
    paths.ensure_layout().unwrap();
    cache.ensure_layout().unwrap();
    let archive = paths.update_cache().join("update.zip");
    let mut m = crate::tests::manifest();
    let stage =
        |manifest: &UpdateManifest| crate::download::stage_cached_archive(&paths, &cache, manifest);
    assert!(stage(&m).unwrap().is_none());
    std::fs::write(&archive, b"wrong version").unwrap();
    assert!(stage(&m).unwrap().is_none());
    m.sha256 = crate::sha256_file(&archive).unwrap();
    assert!(stage(&m).is_err());
    assert_eq!(std::fs::read(&archive).unwrap(), b"wrong version");
    std::fs::remove_file(&archive).unwrap();
    std::os::unix::fs::symlink("/dev/null", &archive).unwrap();
    assert!(stage(&m).is_err());
    assert!(!cache.update_cache().join("stage").exists());
}

#[test]
#[ignore = "requires a published release zip and latest.json in REMOVENT_TEST_RELEASE_DIR"]
fn manual_install_reverifies_real_cached_archive_offline() {
    let release = PathBuf::from(std::env::var_os("REMOVENT_TEST_RELEASE_DIR").unwrap());
    let manifest: UpdateManifest =
        serde_json::from_slice(&std::fs::read(release.join("latest.json")).unwrap()).unwrap();
    verify_request_signature(&manifest).unwrap();
    let root = tempfile::tempdir().unwrap();
    let paths = DataPaths {
        root: root.path().join("data"),
    };
    let cache = DataPaths {
        root: root.path().join("cache"),
    };
    paths.ensure_layout().unwrap();
    cache.ensure_layout().unwrap();
    let archive = release.join(format!("Removent-{}-macos-arm64.zip", manifest.version));
    std::fs::copy(archive, paths.update_cache().join("update.zip")).unwrap();
    let app = crate::download::stage_cached_archive(&paths, &cache, &manifest)
        .unwrap()
        .unwrap();
    assert!(app.starts_with(cache.update_cache()));
    preflight::verify(&app).unwrap();
    assert_eq!(crate::bundle_version(&app).unwrap(), manifest.version);
}

#[test]
#[ignore = "requires two signed releases, REMOVENT_TEST_PREVIOUS_BUNDLE and REMOVENT_UPDATE_TEST_BUNDLE, and a GUI launchd session"]
fn upgrade_from_previous_signed_release_preserves_device_and_sharing() {
    use removent_core::service::Service;
    let previous = PathBuf::from(std::env::var_os("REMOVENT_TEST_PREVIOUS_BUNDLE").unwrap());
    let candidate = PathBuf::from(std::env::var_os("REMOVENT_UPDATE_TEST_BUNDLE").unwrap());
    let version = crate::bundle_version(&candidate).unwrap();
    let old = crate::bundle_version(&previous).unwrap();
    assert!(crate::is_newer(&version, &old));
    let root = tempfile::Builder::new()
        .prefix("rv-upgrade-")
        .tempdir_in("/tmp")
        .unwrap();
    let paths = DataPaths {
        root: root.path().join("data"),
    };
    paths.ensure_layout().unwrap();
    let settings = Settings {
        host_enabled: false,
        ..Default::default()
    };
    settings.save(&paths).unwrap();
    io::private_dir(&registration::directory(&paths)).unwrap();
    let bundle = root.path().join("Removent.app");
    io::checked(
        Command::new("/usr/bin/ditto").arg(previous).arg(&bundle),
        Duration::from_secs(90),
    )
    .unwrap();
    preflight::verify(&bundle).unwrap();
    struct Cleanup(Service, PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = self.0.stop();
            let _ = io::remove(&self.1);
        }
    }
    let job = Cleanup(
        Service::new(paths.clone(), bundle.join("Contents/MacOS/removentd")).unwrap(),
        removent_core::update_gate::bundle_marker(&bundle).unwrap(),
    );
    job.0.start().unwrap();
    let before = health::read(&paths).unwrap();
    assert_eq!(before.version, old);
    transaction::install(
        &paths,
        &bundle,
        &candidate,
        &version,
        false,
        &UpdatePolicy::from_settings(&settings),
    )
    .unwrap();
    let after = health::read(&paths).unwrap();
    health::validate(&after, &version, Some(&before)).unwrap();
    assert_ne!(before.pid, after.pid);
    assert!(!after.status.running);
    assert_eq!(
        crate::bundle_version(&bundle.with_extension("app.update-backup")).unwrap(),
        old
    );
    assert!(!bundle.with_extension("app.update-incoming").exists());
    println!("Signed upgrade {old} to {version} preserved device identity and disabled sharing");
}
