//! Removent app entry: GPUI interface + tokio engine bridge.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod assets;
mod audio;
mod cloud_sync;
mod discovery;
mod engine;
mod permissions;
mod theme;
mod ui;
mod updater;

use anyhow::Result;
use gpui::{AppContext, KeyBinding};
use gpui_component::TitleBar;
use removent_core::{Theme as ThemePref, logging, paths::DataPaths};
use ui::connection::{ConnectionTab, ConnectionTabPrev};
use ui::home::{HomeConnect, HomeEscape, HomeSearch, HomeSettings};
use ui::viewer::{ViewerEscape, ViewerToggleFullscreen, ViewerToggleInfo};

rust_i18n::i18n!("locales");

// Launch Services can omit running applications on hosted macOS runners.
// Sample AppKit on the UI thread without changing the policy under test.
#[cfg(target_os = "macos")]
fn probe_activation_policy() -> &'static str {
    use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy as Policy};
    let main = objc2::MainThreadMarker::new().expect("startup probe must run on the main thread");
    match NSApplication::sharedApplication(main).activationPolicy() {
        Policy::Accessory => "accessory",
        Policy::Prohibited => "prohibited",
        Policy::Regular => "regular",
        _ => "unknown",
    }
}

fn main() -> Result<()> {
    let paths = DataPaths::resolve();
    logging::init_logging(&paths);
    logging::install_panic_hook(&paths);
    let result = run(paths);
    if let Err(error) = &result {
        tracing::error!(error = %format!("{error:#}"), "application exited with an error");
    }
    result
}

fn run(paths: DataPaths) -> Result<()> {
    let started = std::time::Instant::now();
    let background = std::env::var_os("REMOVENT_UNATTENDED_RELAUNCH").is_some();
    let visible_smoke = std::env::args().any(|arg| arg == "--desktop-smoke");
    let smoke = visible_smoke || std::env::args().any(|arg| arg == "--update-smoke");
    #[cfg(any(windows, target_os = "linux"))]
    let instance = if smoke {
        None
    } else {
        match removent_core::desktop_instance::DesktopInstance::claim(&paths)? {
            Some(instance) => Some(instance),
            None => return Ok(()),
        }
    };
    // Main-window lifetime is an idle-update boundary. Closing it leaves the
    // host running and releases this lease for the independent installer.
    let _activity = removent_core::update_gate::ActivityLease::acquire(&paths)?;
    let settings = removent_core::Settings::load(&paths).unwrap_or_else(|error| {
        tracing::warn!(%error, "could not load settings; using defaults");
        removent_core::Settings::default()
    });
    rust_i18n::set_locale(removent_core::resolve_locale(settings.language));

    // Engine runtime (separate thread; the UI interacts via channels).
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(4)
        .enable_all()
        .build()?;

    let engine = engine::Engine::new(rt, paths.clone(), settings);
    if !smoke {
        engine.start_background_daemon();
    }
    // Tray process lookup/launch must not delay the first window.
    let tray_paths = paths.clone();
    if !smoke {
        engine.rt.spawn_blocking(move || autostart_tray(tray_paths));
    }

    if !smoke {
        engine.start_discovery();
    }

    let engine_for_window = engine.clone();
    let theme_pref = engine.settings().theme;
    let application = gpui_platform::application();
    // The updater also runs the new executable from older installations that
    // name the candidate *.app.update-incoming. Hiding the window alone still
    // registers that directory in the Dock. Set accessory policy before AppKit
    // starts, keeping the real window and first-frame check intact.
    #[cfg(target_os = "macos")]
    let application = if smoke && !visible_smoke {
        application.with_windowing(gpui::WindowingRequest::Headless)
    } else {
        application
    };
    application
        .with_assets(assets::Assets)
        .run(move |cx: &mut gpui::App| {
            gpui_component::init(cx);

            // Theme: pick light/dark per settings, then overlay the "Quiet Control" tokens.
            {
                use gpui_component::theme::{Theme, ThemeMode};
                let dark = match theme_pref {
                    ThemePref::Dark => true,
                    ThemePref::Light => false,
                    ThemePref::System => matches!(
                        cx.window_appearance(),
                        gpui::WindowAppearance::Dark | gpui::WindowAppearance::VibrantDark
                    ),
                };
                Theme::change(
                    if dark {
                        ThemeMode::Dark
                    } else {
                        ThemeMode::Light
                    },
                    None,
                    cx,
                );
                theme::apply(dark, cx);
            }

            cx.bind_keys([
                KeyBinding::new("tab", ConnectionTab, Some("ConnectionDialog")),
                KeyBinding::new("shift-tab", ConnectionTabPrev, Some("ConnectionDialog")),
                KeyBinding::new(
                    if cfg!(target_os = "macos") {
                        "ctrl-cmd-escape"
                    } else {
                        "ctrl-alt-escape"
                    },
                    ViewerEscape,
                    Some("Viewer"),
                ),
                KeyBinding::new(
                    if cfg!(target_os = "macos") {
                        "ctrl-cmd-f"
                    } else {
                        "ctrl-alt-f"
                    },
                    ViewerToggleFullscreen,
                    Some("Viewer"),
                ),
                KeyBinding::new(
                    if cfg!(target_os = "macos") {
                        "ctrl-cmd-i"
                    } else {
                        "ctrl-alt-i"
                    },
                    ViewerToggleInfo,
                    Some("Viewer"),
                ),
                KeyBinding::new("escape", HomeEscape, Some("Home")),
                KeyBinding::new(
                    if cfg!(target_os = "macos") {
                        "cmd-,"
                    } else {
                        "ctrl-,"
                    },
                    HomeSettings,
                    Some("Home"),
                ),
                KeyBinding::new(
                    if cfg!(target_os = "macos") {
                        "cmd-l"
                    } else {
                        "ctrl-l"
                    },
                    HomeConnect,
                    Some("Home"),
                ),
                KeyBinding::new(
                    if cfg!(target_os = "macos") {
                        "cmd-f"
                    } else {
                        "ctrl-f"
                    },
                    HomeSearch,
                    Some("Home"),
                ),
            ]);

            // Keep caption controls and the footer on small desktop displays.
            let window_size = cx.primary_display().map_or(
                gpui::size(gpui::px(1040.), gpui::px(700.)),
                |display| {
                    let screen = display.bounds().size;
                    gpui::size(
                        (screen.width - gpui::px(48.)).clamp(gpui::px(860.), gpui::px(1040.)),
                        (screen.height - gpui::px(112.)).clamp(gpui::px(600.), gpui::px(700.)),
                    )
                },
            );
            let home_window = cx
                .open_window(
                    gpui::WindowOptions {
                        focus: (!smoke || visible_smoke) && !background,
                        show: !smoke || visible_smoke,
                        window_bounds: Some(gpui::WindowBounds::Windowed(gpui::Bounds::centered(
                            None,
                            window_size,
                            cx,
                        ))),
                        titlebar: Some(gpui::TitlebarOptions {
                            title: Some("Removent".into()),
                            ..TitleBar::title_bar_options()
                        }),
                        window_min_size: Some(gpui::size(gpui::px(860.), gpui::px(600.))),
                        window_background: gpui::WindowBackgroundAppearance::Opaque,
                        ..Default::default()
                    },
                    move |window, cx| {
                        let _ = paths.ensure_layout();
                        // Two-machine debugging aid: REMOVENT_AUTOSTART_HOST=1 auto-enables
                        // the host service.
                        if !smoke && std::env::var("REMOVENT_AUTOSTART_HOST").as_deref() == Ok("1")
                        {
                            // Enable the host service via the daemon (spawning it when offline).
                            engine_for_window.set_host_enabled(true);
                            tracing::info!("host service autostart requested (env)");
                        }
                        // Note: the engine itself must be moved (events_rx can only be taken
                        // once; a clone holds an empty one).
                        let view = cx.new(|cx| ui::HomeView::new(engine_for_window, window, cx));
                        window.on_next_frame(move |_, cx| {
                            if smoke {
                                let receipt = paths.run_dir().join("update-smoke-ok");
                                #[cfg(target_os = "macos")]
                                let initial_policy = (!visible_smoke).then(probe_activation_policy);
                                cx.spawn(async move |cx| {
                                    cx.background_executor()
                                        .timer(std::time::Duration::from_secs(10))
                                        .await;
                                    #[cfg(target_os = "macos")]
                                    if let Some(initial) = initial_policy {
                                        let final_policy = probe_activation_policy();
                                        let _ = std::fs::write(
                                            receipt.with_file_name("update-smoke-policy"),
                                            format!("{initial} {final_policy}"),
                                        );
                                    }
                                    let _ = std::fs::write(receipt, env!("CARGO_PKG_VERSION"));
                                    cx.update(|cx| cx.quit());
                                })
                                .detach();
                            }
                            tracing::info!(
                                elapsed_ms = started.elapsed().as_millis(),
                                "home first frame"
                            );
                        });
                        // gpui-component's Input/Dialog etc. require the window root to be Root.
                        cx.new(|cx| {
                            gpui_component::Root::new(gpui::AnyView::from(view), window, cx)
                        })
                    },
                )
                .expect("open home window");
            #[cfg(any(windows, target_os = "linux"))]
            if let Some(instance) = instance {
                cx.spawn(async move |cx| {
                    loop {
                        cx.background_executor()
                            .timer(std::time::Duration::from_millis(150))
                            .await;
                        if instance.take_activation()
                            && home_window
                                .update(cx, |_, window, cx| {
                                    window.activate_window();
                                    cx.activate(true);
                                })
                                .is_err()
                        {
                            break;
                        }
                    }
                })
                .detach();
            }
            // The menu bar app and hosting daemon are independent processes.
            // Leaving this process alive without its home window makes Dock/tray
            // activation a no-op, because the event receiver belongs to that view.
            cx.on_window_closed(move |cx, _| {
                if !cx
                    .windows()
                    .iter()
                    .any(|window| window.window_id() == home_window.window_id())
                {
                    tracing::info!(
                        "home window closed; quitting desktop (tray and daemon remain running)"
                    );
                    cx.quit();
                }
            })
            .detach();
            if !smoke && !background {
                cx.activate(true);
            }
        });
    Ok(())
}

/// Launch the tray (RemoventTray) at startup.
///
/// The tray is an independent process: the main app exiting does not take it down; only the
/// user can quit it explicitly from the tray menu. Not launched again when already running.
/// `REMOVENT_NO_TRAY=1` disables this (escape hatch for automated tests).
#[cfg(target_os = "macos")]
fn autostart_tray(paths: DataPaths) {
    if std::env::var("REMOVENT_NO_TRAY").as_deref() == Ok("1") {
        return;
    }
    let data_root = if paths.root.is_absolute() {
        paths.root
    } else {
        std::env::current_dir().unwrap_or_default().join(paths.root)
    };
    // The tray owns a per-data-directory flock. Process-name lookup would let
    // an unrelated development tray suppress the installed tray and is racy.
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let Some(exe_dir) = exe.parent() else { return };
    #[cfg(target_os = "macos")]
    if let Err(error) = updater::refresh_stale_tray(&DataPaths {
        root: data_root.clone(),
    }) {
        tracing::warn!(%error, "could not refresh tray left by an earlier updater");
        return;
    }

    // .app candidates: Helpers inside the main app bundle (release form), then the
    // bundle's sibling directory (running from dist/ directly).
    let mut app_candidates: Vec<std::path::PathBuf> = Vec::new();
    if let Some(contents) = exe_dir.parent() {
        app_candidates.push(contents.join("Helpers/RemoventTray.app"));
        if let Some(bundle) = contents.parent()
            && let Some(dist) = bundle.parent()
        {
            app_candidates.push(dist.join("RemoventTray.app"));
        }
    }
    for app in app_candidates {
        if !app.exists() {
            continue;
        }
        match std::process::Command::new("open")
            .arg("-g")
            .arg("-n")
            .arg("--env")
            .arg(format!("REMOVENT_DATA_DIR={}", data_root.display()))
            .arg(&app)
            .status()
        {
            Ok(status) if status.success() => {
                tracing::info!(path=%app.display(), "RemoventTray launched");
                return;
            }
            Ok(status) => tracing::warn!(%status, path=%app.display(), "open RemoventTray failed"),
            Err(e) => tracing::warn!(err=%e, path=%app.display(), "open RemoventTray failed"),
        }
    }

    // Use the source root, not target/../..: CARGO_TARGET_DIR may be elsewhere.
    // Match the running profile so an old release tray cannot shadow debug UI.
    if let Some(ws) = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(|p| p.parent())
    {
        let profiles = if cfg!(debug_assertions) {
            ["debug", "release"]
        } else {
            ["release", "debug"]
        };
        for profile in profiles {
            let bin = ws.join(format!("apps/tray/.build/{profile}/RemoventTray"));
            if !bin.is_file() {
                continue;
            }
            match std::process::Command::new(&bin)
                .env("REMOVENT_DATA_DIR", &data_root)
                .env("REMOVENT_SERVICE_CLI", exe_dir.join("removent-cli"))
                .env("REMOVENT_DEV_APP", &exe)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
            {
                Ok(mut child) => {
                    std::thread::spawn(move || {
                        if let Ok(status) = child.wait()
                            && !status.success()
                        {
                            tracing::warn!(%status, "RemoventTray exited unexpectedly");
                        }
                    });
                    tracing::info!(path=%bin.display(), "RemoventTray spawned (dev)");
                    return;
                }
                Err(e) => tracing::warn!(err=%e, path=%bin.display(), "spawn RemoventTray failed"),
            }
        }
    }
    tracing::warn!("RemoventTray not found; tray not started");
}

#[cfg(not(target_os = "macos"))]
fn autostart_tray(paths: DataPaths) {
    if std::env::var("REMOVENT_NO_TRAY").as_deref() == Ok("1") {
        return;
    }
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let Some(dir) = exe.parent() else { return };
    let result = std::process::Command::new(
        dir.join(format!("removent-tray{}", std::env::consts::EXE_SUFFIX)),
    )
    .env("REMOVENT_DATA_DIR", paths.root)
    .spawn();
    match result {
        Ok(mut child) => {
            std::thread::spawn(move || {
                let _ = child.wait();
            });
        }
        Err(error) => tracing::warn!(%error,"Could not launch tray"),
    }
}
