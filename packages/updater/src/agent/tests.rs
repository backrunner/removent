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
}
