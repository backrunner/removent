use super::rolling::{MAX_EVENT_BYTES, RollingLog};
use super::*;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::sync::Arc;
use tracing_subscriber::fmt::MakeWriter;

#[test]
fn rotation_happens_during_writes_and_retention_is_bounded() {
    let dir = tempfile::tempdir().unwrap();
    let log = RollingLog::new(dir.path().join("removent.log"), 10, 2).unwrap();
    for record in ["first\n", "second\n", "third\n", "fourth\n"] {
        log.make_writer().write_all(record.as_bytes()).unwrap();
    }
    assert_eq!(fs::read_to_string(&log.path).unwrap(), "fourth\n");
    assert_eq!(fs::read_to_string(log.backup(1)).unwrap(), "third\n");
    assert_eq!(fs::read_to_string(log.backup(2)).unwrap(), "second\n");
    assert!(!log.backup(3).exists());
}

#[test]
fn zero_backups_truncates_active_file_instead_of_growing_unbounded() {
    let dir = tempfile::tempdir().unwrap();
    let log = RollingLog::new(dir.path().join("removent.log"), 10, 0).unwrap();
    for record in ["first\n", "second\n", "third\n"] {
        log.make_writer().write_all(record.as_bytes()).unwrap();
    }
    assert_eq!(fs::read_to_string(&log.path).unwrap(), "third\n");
    assert!(!log.backup(1).exists());
}

#[test]
fn startup_compacts_oversized_legacy_logs_and_prunes_excess_backups() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("removent.log");
    let big = (0..200)
        .map(|i| format!("line-{i:04}-payload\n"))
        .collect::<String>();
    fs::write(&path, &big).unwrap();
    fs::write(dir.path().join("removent.log.1"), &big).unwrap();
    fs::write(dir.path().join("removent.log.2"), "small-backup\n").unwrap();
    fs::write(dir.path().join("removent.log.4"), "stale-excess-backup\n").unwrap();
    #[cfg(unix)]
    fs::set_permissions(
        dir.path().join("removent.log.1"),
        fs::Permissions::from_mode(0o644),
    )
    .unwrap();

    let log = RollingLog::new(path.clone(), 120, 2).unwrap();
    assert!(!dir.path().join("removent.log.4").exists());
    for candidate in [&path, &log.backup(1), &log.backup(2)] {
        let meta = fs::metadata(candidate).unwrap();
        assert!(
            meta.len() <= 120,
            "{} len={}",
            candidate.display(),
            meta.len()
        );
        #[cfg(unix)]
        assert_eq!(meta.permissions().mode() & 0o777, 0o600);
    }
    let active_text = fs::read_to_string(&path).unwrap();
    assert!(active_text.starts_with("line-"), "{active_text:?}");
    assert!(active_text.ends_with("line-0199-payload\n"));
}

#[test]
fn sibling_sweep_compacts_existing_component_logs_without_creating_missing_ones() {
    let dir = tempfile::tempdir().unwrap();
    let paths = DataPaths {
        root: dir.path().to_path_buf(),
    };
    paths.ensure_layout().unwrap();
    let logs = paths.logs_dir();
    let big = (0..200)
        .map(|i| format!("legacy-{i:04}-record\n"))
        .collect::<String>();
    fs::write(logs.join("removent.log.1"), &big).unwrap();
    fs::write(logs.join("removent.log.5"), "excess\n").unwrap();
    fs::write(logs.join("notes.txt"), &big).unwrap();

    sweep_sibling_logs(&paths, "removentd", 120, 3);

    assert!(fs::metadata(logs.join("removent.log.1")).unwrap().len() <= 120);
    assert!(!logs.join("removent.log.5").exists());
    assert!(!logs.join("removent.log").exists());
    assert!(!logs.join("removent-cli.log").exists());
    assert!(!logs.join("removentd.err.log.lock").exists());
    assert_eq!(
        fs::metadata(logs.join("notes.txt")).unwrap().len(),
        big.len() as u64
    );
}

#[test]
fn bound_stdio_logs_trims_in_place_preserving_inode_and_permissions() {
    let dir = tempfile::tempdir().unwrap();
    let paths = DataPaths {
        root: dir.path().to_path_buf(),
    };
    paths.ensure_layout().unwrap();
    let err_log = paths.logs_dir().join("removentd.err.log");
    let payload = (0..70_000)
        .map(|i| format!("stderr-line-{i:05}-diagnostic-message\n"))
        .collect::<String>();
    let original_len = payload.len() as u64;
    assert!(original_len > DEFAULT_STDIO_MAX_BYTES);
    fs::write(&err_log, payload).unwrap();
    #[cfg(unix)]
    let inode_before = {
        use std::os::unix::fs::MetadataExt;
        fs::set_permissions(&err_log, fs::Permissions::from_mode(0o644)).unwrap();
        fs::metadata(&err_log).unwrap().ino()
    };

    bound_stdio_logs(&paths, &["removentd.out.log", "removentd.err.log"]);

    let meta = fs::metadata(&err_log).unwrap();
    assert!(meta.len() < original_len);
    assert!(meta.len() <= DEFAULT_STDIO_MAX_BYTES);
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        assert_eq!(meta.ino(), inode_before);
        assert_eq!(meta.permissions().mode() & 0o777, 0o600);
    }
    let text = fs::read_to_string(&err_log).unwrap();
    assert!(text.starts_with("stderr-line-"));
    assert!(text.ends_with("stderr-line-69999-diagnostic-message\n"));
}

#[test]
fn consecutive_duplicate_events_are_coalesced_across_timestamps_and_threads() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("removent.log");
    {
        let log = RollingLog::new(path.clone(), MAX_LOG_BYTES, 3).unwrap();
        for tid in 1..=50 {
            let line = format!(
                "2026-12-28T00:56:{tid:02}.123456Z  WARN ThreadId({tid:02}) removent_client::media: opus decode error=corrupt\n"
            );
            log.make_writer().write_all(line.as_bytes()).unwrap();
        }
        log.make_writer()
            .write_all(
                b"2026-12-28T00:56:59.000000Z  INFO ThreadId(01) removent_client: session ended\n",
            )
            .unwrap();
    }
    let text = fs::read_to_string(&path).unwrap();
    let lines: Vec<_> = text.lines().collect();
    assert_eq!(lines.len(), 3, "{text}");
    assert!(lines[0].contains("opus decode error=corrupt"));
    assert_eq!(lines[1], "[previous log entry repeated 49 times]");
    assert!(lines[2].contains("session ended"));
}

#[test]
fn independent_writers_reopen_after_rotation_without_losing_records() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("removent.log");
    let first = Arc::new(RollingLog::new(path.clone(), 1024, 30).unwrap());
    let second = Arc::new(RollingLog::new(path, 1024, 30).unwrap());
    std::thread::scope(|scope| {
        for (id, log) in [(0, &first), (1, &second)] {
            scope.spawn(move || {
                for n in 0..500 {
                    writeln!(log.make_writer(), "{id}-{n}").unwrap();
                }
            });
        }
    });
    let mut records = String::new();
    for path in std::iter::once(first.path.clone()).chain((1..=30).map(|i| first.backup(i))) {
        if path.exists() {
            records.push_str(&fs::read_to_string(path).unwrap());
        }
    }
    let records = records.lines().collect::<std::collections::HashSet<_>>();
    assert_eq!(records.len(), 1000);
    for id in 0..2 {
        for n in 0..500 {
            assert!(records.contains(format!("{id}-{n}").as_str()));
        }
    }
}

#[test]
fn noisy_third_party_targets_stay_clamped_unless_explicitly_requested() {
    let broad_trace = build_filter(Some("trace"));
    let subscriber = tracing_subscriber::registry().with(
        tracing_subscriber::fmt::layer()
            .with_ansi(false)
            .with_writer(std::io::sink)
            .with_filter(broad_trace),
    );
    tracing::subscriber::with_default(subscriber, || {
        assert!(tracing::level_enabled!(tracing::Level::TRACE));
        assert!(!tracing::enabled!(target: "mdns_sd::dns_parser", tracing::Level::DEBUG));
        assert!(!tracing::enabled!(target: "mio::poll", tracing::Level::TRACE));
        assert!(tracing::enabled!(target: "mdns_sd::dns_parser", tracing::Level::WARN));
        assert!(tracing::enabled!(target: "removent_client::session", tracing::Level::TRACE));
    });

    let explicit_mdns = build_filter(Some("info,mdns_sd=trace"));
    let subscriber = tracing_subscriber::registry().with(
        tracing_subscriber::fmt::layer()
            .with_ansi(false)
            .with_writer(std::io::sink)
            .with_filter(explicit_mdns),
    );
    tracing::subscriber::with_default(subscriber, || {
        assert!(tracing::enabled!(target: "mdns_sd::dns_parser", tracing::Level::TRACE));
        assert!(!tracing::enabled!(target: "mio::poll", tracing::Level::INFO));
    });

    let errors_only = build_filter(Some("error"));
    let subscriber = tracing_subscriber::registry().with(
        tracing_subscriber::fmt::layer()
            .with_ansi(false)
            .with_writer(std::io::sink)
            .with_filter(errors_only),
    );
    tracing::subscriber::with_default(subscriber, || {
        assert!(!tracing::enabled!(target: "quinn", tracing::Level::WARN));
        assert!(tracing::enabled!(target: "quinn", tracing::Level::ERROR));
    });
}

#[test]
fn file_filter_and_secret_fields_apply_to_events_and_spans() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("removent.log");
    let subscriber = tracing_subscriber::registry().with(
        tracing_subscriber::fmt::layer()
            .with_ansi(false)
            .fmt_fields(SafeFields)
            .with_writer(RollingLog::new(path.clone(), MAX_LOG_BYTES, 3).unwrap())
            .with_filter(build_filter(Some("info"))),
    );
    tracing::subscriber::with_default(subscriber, || {
        let span = tracing::info_span!("connection", auth_token = "span-secret");
        let _entered = span.enter();
        tracing::debug!("hidden debug detail");
        tracing::info!(
            password = "password-secret",
            pin = 812941,
            clipboard_text = "clipboard-secret",
            port = 5900,
            "connecting"
        );
        tracing::warn!("connection timed out");
        let paths = DataPaths {
            root: dir.path().to_path_buf(),
        };
        fs::write(
            paths.settings_file(),
            "vnc_password = \"settings-secret-without-closing-quote",
        )
        .unwrap();
        crate::Settings::load(&paths).unwrap();
    });
    let text = fs::read_to_string(path).unwrap();
    for secret in [
        "span-secret",
        "password-secret",
        "812941",
        "clipboard-secret",
        "hidden debug detail",
        "settings-secret-without-closing-quote",
    ] {
        assert!(!text.contains(secret), "leaked {secret}");
    }
    assert!(text.contains("[REDACTED]"));
    assert!(text.contains("5900"));
    assert!(text.contains("connection timed out"));
    assert!(text.contains("byte_offset="));
    assert!(!text.contains('\u{1b}'));
}

#[test]
fn oversized_events_are_bounded_valid_text() {
    let dir = tempfile::tempdir().unwrap();
    let log = RollingLog::new(dir.path().join("removent.log"), MAX_LOG_BYTES, 3).unwrap();
    log.make_writer()
        .write_all("中文".repeat(MAX_EVENT_BYTES).as_bytes())
        .unwrap();
    let text = fs::read_to_string(&log.path).unwrap();
    assert!(text.len() <= MAX_EVENT_BYTES);
    assert!(text.ends_with(" [truncated]\n"));
}

#[test]
fn crash_reports_have_private_permissions_and_bounded_retention() {
    let dir = tempfile::tempdir().unwrap();
    let panics = dir.path().join("panics");
    fs::create_dir(&panics).unwrap();
    fs::write(panics.join("unrelated.txt"), "keep").unwrap();
    for _ in 0..15 {
        write_panic_report(&panics, "location=test\nstack\n").unwrap();
    }
    let reports = fs::read_dir(&panics)
        .unwrap()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with("panic-"))
        .collect::<Vec<_>>();
    assert_eq!(reports.len(), MAX_PANIC_REPORTS);
    #[cfg(unix)]
    assert_eq!(
        fs::metadata(&panics).unwrap().permissions().mode() & 0o777,
        0o700
    );
    #[cfg(unix)]
    for report in reports {
        assert_eq!(
            report.metadata().unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
    assert!(panics.join("unrelated.txt").exists());
}

#[test]
fn panic_hook_child() {
    let Some(root) = std::env::var_os("REMOVENT_PANIC_TEST_DIR") else {
        return;
    };
    let paths = DataPaths { root: root.into() };
    install_panic_hook(&paths);
    panic!("panic-payload-secret-must-not-be-saved");
}

#[test]
fn panic_hook_saves_stack_without_payload_in_an_isolated_process() {
    let dir = tempfile::tempdir().unwrap();
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "logging::tests::panic_hook_child", "--nocapture"])
        .env("REMOVENT_PANIC_TEST_DIR", dir.path())
        .output()
        .unwrap();
    assert!(!output.status.success());
    let report = fs::read_dir(dir.path().join("logs/panics"))
        .unwrap()
        .flatten()
        .find(|entry| entry.file_name().to_string_lossy().starts_with("panic-"))
        .unwrap();
    let text = fs::read_to_string(report.path()).unwrap();
    assert!(text.contains("location="));
    assert!(text.contains("logging::tests::panic_hook_child"));
    assert!(!text.contains("panic-payload-secret"));
    assert!(!String::from_utf8_lossy(&output.stderr).contains("panic-payload-secret"));
}

#[test]
fn unavailable_log_directory_is_reported() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("file");
    fs::write(&file, "occupied").unwrap();
    assert!(RollingLog::new(file.join("removent.log"), MAX_LOG_BYTES, 3).is_err());
}
