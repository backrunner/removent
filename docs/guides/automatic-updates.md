# Automatic host updates

From 0.1.12, automatic installation defaults to **on**, and can be disabled in Settings → System → Software Update or with `removent-cli settings set update_auto_install false`. An existing `update_check_enabled = false` choice is respected. Switching installation off leaves manual updates and interrupted-install recovery available.

Installed applications register a user LaunchAgent backed by an independent signed recovery executable in `userdata/update-agent`. The host and main window may both be closed or broken: the recovery agent continues to read the installed version and check the selected signed release feed. Automatic checks run at most every six hours; the foreground app retains its existing manual check and 24-hour check schedule. The installed launcher and packaged CLI service-start flow bootstrap the agent. Development and staging copies do not register it automatically.

## When installation happens

On macOS the agent compares both combined (`v*`) and desktop-only (`desktop-v*`) releases by semantic version. Stable follows final releases. Beta also accepts `beta.N` releases. Both channels check the signed manifest against the selected tag. If the GitHub release index request fails, Stable can use the signed GitHub Latest manifest, which can lag behind a desktop-only release. Signature or version mismatches stop the check. A configured mirror still overrides discovery.

Signed updates can download and pass preflight while the desktop is open or connected. The installer accepts any higher compatible version on the selected channel, including jumps across minor and major versions. Manual installation checks the candidate before quitting and waits for any connection started during preparation. The agent makes a private copy of the downloaded archive and checks its digest, signature and version again. It can fetch the archive if the cache is missing or stale. If installation fails, the agent reopens the verified application after recovery.

The agent installs after connections finish. A closed desktop stays closed. An open desktop can exit for installation after five minutes in the background or five minutes without system input. It checks for active sessions, prompts and unsaved settings first. After installation it reopens in the background without requesting an administrator password. Closing the window yourself lets installation proceed sooner. Versions through 0.2.3 require the main window to close before the background agent checks for updates.

Native connections, TLS handshakes, VNC, outgoing desktop connections and local sync operations participate in an admission gate. A second gate covers the same application opened with different data directories. The installer takes exclusive ownership before replacement; new connections are refused until installation or recovery finishes. Persistent markers keep admission closed if the installer dies.

The agent checks the download against the signed manifest, SHA-256, release version, channel and every component's Developer ID identity. It also verifies ownership, writable installation space, permission declarations, entitlements and protocol metadata.

Before stopping the host, the agent runs the verified desktop from the download cache with disposable data. The startup probe runs as a macOS accessory so it stays out of the Dock. It must render a frame, remain alive for ten seconds and exit cleanly. It does not start discovery, CloudKit, hosting, the tray or permission prompts.

The agent then copies the app to the destination volume, verifies it again and flushes it to disk. The temporary `Removent.app.update-incoming` directory is only used for replacement. If copying is interrupted, the agent checks the directory's device and inode against its private receipt before removing the partial copy. Older copies without a matching receipt must pass signature verification before cleanup.

Changed permissions, protocol compatibility, a read-only installation, a different owner, a legacy host without admission support, or an unmanaged development host defer the installation. Fix the reported issue or use an interactive installation. Settings corruption fails closed; it never silently enables automatic installation.

## Restart and recovery

A durable journal is written before quiescing the host and tray. The agent waits for the old launchd job and its IPC listener to exit before replacement. Same-volume renames retain `Removent.app.update-backup`. During replacement and rollback the host has 25 seconds to open its IPC socket, allowing for launchd's ten-second throttle. The replacement host must answer versioned IPC, retain its identity, sharing state and existing screen/input grants, report its listener ready when sharing is enabled, and keep the same process ID throughout 60 seconds of observation. An explicitly stopped host stays stopped, including when the user stops it during startup or observation. Its executable is checked using disposable data. No unattended TCC or administrator prompt is requested.

An incomplete transaction or failed startup restores the verified previous bundle and restarts the user-session host according to the existing stop intent. The backup is verified before restoration, and remains available after success until a later healthy replacement. A failed release is recorded in `userdata/update-agent/rejected.json`; higher repair releases remain eligible. Settings writes are blocked during maintenance, and the daemon reads settings strictly. Recovery commands have deadlines and do not require temporary output files on a full disk. Failure to record the final rollback journal does not prevent restarting an already restored, verified host.

The pinned supervisor lives outside the replaceable application. It runs signed, immutable updater workers, observes their startup and heartbeat, and falls back when a worker crashes or stalls. After the application passes its health checks the agent commits the installation and stages the new worker. If interrupted with a committed journal and maintenance markers, the agent verifies the installed version and resumes the handoff. Worker promotion retains the prior worker and retires obsolete files. The pinned executable remains the final recovery fallback. Future releases must preserve the journal, worker protocol, startup receipt and health-response compatibility or provide an explicitly reviewed migration.

## macOS permission boundaries

The administrator-managed **login-window host has its own root-owned application copy**. Unattended user-session updates leave that working copy intact. General settings and the background update status report when it needs an administrator-approved update. A change to the application protocol is deferred, so this split does not silently create incompatible login-window access.

The updater never runs as root, exports Keychain credentials, edits TCC databases or accepts an administrator password. Developer ID, component bundle IDs and existing permission declarations are retained. A missing permission or macOS background-item restriction is reported; it is not bypassed. Initial migration from 0.1.11 uses that version's existing installer, so install 0.1.12 before relying on the new independent recovery mechanism.

Inspect independent status, even when the desktop is unavailable:

```sh
/Applications/Removent.app/Contents/MacOS/removent-update --status
# If the application is temporarily absent, use the pinned copy:
"$HOME/Library/Application Support/removent/userdata/update-agent/removent-update" --status
```

Custom server installations outside `/Applications` or `~/Applications` can explicitly register the signed helper with `removent-update --install /path/to/Removent.app`, retaining the same `REMOVENT_DATA_DIR` used by that host. The updater's LaunchAgent belongs to the logged-in user, and macOS must allow its background execution.

## Verifying a release on macOS

Run the [signed recovery and startup checks](../validation/automatic-update-2026-11-07.md). The startup check reads the app's actual AppKit activation policy at the first frame and again before exit. It also checks any process roles reported by Launch Services during rendering. Both AppKit samples are required even on a hosted runner where Launch Services returns no process information. A foreground sample fails the check.

For a cross-version test, point the first variable at a signed older application and the second at the signed candidate. The test starts a copy of the older host with disposable data and sharing disabled. It checks the replacement host, device identity, sharing state and backup after the observation period.

```sh
REMOVENT_TEST_PREVIOUS_BUNDLE="$PWD/previous/Removent.app" \
REMOVENT_UPDATE_TEST_BUNDLE="$PWD/dist/Removent.app" \
cargo test --locked -p removent-updater --lib upgrade_from_previous_signed_release -- --ignored --nocapture
```

To verify the manual handoff offline, put a published `latest.json` and its matching `Removent-<version>-macos-arm64.zip` in the same directory. The separate feed test makes read-only HTTPS requests to GitHub.

```sh
REMOVENT_TEST_RELEASE_DIR="$PWD/dist" \
cargo test --locked -p removent-updater --lib manual_install_reverifies_real_cached_archive -- --ignored
cargo test --locked -p removent-updater --lib live_feeds_have_signed_upgrade -- --ignored --nocapture
```

Older Stable clients that read GitHub Latest exclusively need a combined stable release or a manual install to pick up desktop-only release discovery.
