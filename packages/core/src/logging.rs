//! Local diagnostics: filtered console + bounded, process-safe rolling files.

mod rolling;
#[cfg(test)]
mod tests;

use crate::paths::DataPaths;
use rolling::{
    MAX_EVENT_BYTES, RollingLog, append_suffix, compact_file_in_place, lock_file,
    maintain_component_files, private_dir, private_file,
};
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use tracing::field::{Field, Visit};
use tracing_subscriber::field::{RecordFields, VisitOutput};
use tracing_subscriber::fmt::format::{DefaultVisitor, FormatFields, Writer};
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;
use tracing_subscriber::{EnvFilter, Layer};

const MAX_LOG_BYTES: u64 = 64 * 1024 * 1024;
const MIN_LOG_BYTES: u64 = MAX_EVENT_BYTES as u64;
const HARD_MAX_LOG_BYTES: u64 = 512 * 1024 * 1024;
const LOG_BACKUPS: usize = 3;
const HARD_MAX_LOG_BACKUPS: usize = 10;
const DEFAULT_STDIO_MAX_BYTES: u64 = 2 * 1024 * 1024;
const MAX_PANIC_REPORTS: usize = 10;
const KNOWN_COMPONENTS: &[&str] = &[
    "removent",
    "removentd",
    "removent-cli",
    "removent-update",
    "removent-relay",
    "removent-mcp",
    "removent-tray",
];

/// High-chatter third-party crates stay clamped at `warn` even under broad
/// `RUST_LOG=debug` or `RUST_LOG=trace`, unless explicitly named in the filter.
const NOISY_DEPENDENCY_TARGETS: &[&str] = &[
    "quinn",
    "quinn_proto",
    "quinn_udp",
    "rustls",
    "mdns_sd",
    "mio",
    "gpui",
    "gpui_component",
    "gpui_wgpu",
    "gpui_apple",
    "wgpu",
    "wgpu_core",
    "wgpu_hal",
    "wgpu_types",
    "naga",
    "polling",
    "calloop",
    "hyper",
    "hyper_util",
    "h2",
    "reqwest",
    "tungstenite",
    "tokio_tungstenite",
];

/// Initialize global tracing. Only the first subscriber takes effect.
/// App and daemon have separate files; multiple instances serialize each append
/// and rotation through flock, then reopen the active file (never a stale inode).
pub fn init_logging(paths: &DataPaths) {
    init_component_logging(paths, component_name(), true);
}

/// Select a stable component name, including when running a staged update.
/// Managed background services disable the duplicate, non-rotating stderr stream.
pub fn init_component_logging(paths: &DataPaths, component: &'static str, console: bool) {
    let path = paths.logs_dir().join(format!("{component}.log"));
    let (max_bytes, backups, file_spec) = resolve_file_policy();
    let file = if max_bytes == 0 {
        None
    } else {
        let opened = match RollingLog::new(path.clone(), max_bytes, backups) {
            Ok(file) => Some(file),
            Err(error) => {
                eprintln!(
                    "Removent: cannot write local logs at {}: {error}",
                    path.display()
                );
                None
            }
        };
        sweep_sibling_logs(paths, component, max_bytes, backups);
        opened
    };
    let file_enabled = file.is_some();
    let rust_log = std::env::var("RUST_LOG").ok();
    let console_filter = build_filter(rust_log.as_deref());
    let file_filter = build_filter(file_spec.as_deref().or(rust_log.as_deref()));

    let console = console.then(|| {
        tracing_subscriber::fmt::layer()
            .fmt_fields(SafeFields)
            .with_ansi(false)
            .with_writer(std::io::stderr)
            .with_filter(console_filter)
    });
    let file = file.map(|writer| {
        tracing_subscriber::fmt::layer()
            .fmt_fields(SafeFields)
            .with_ansi(false)
            .with_thread_ids(true)
            .with_writer(writer)
            .with_filter(file_filter)
    });
    if tracing_subscriber::registry()
        .with(console)
        .with(file)
        .try_init()
        .is_ok()
    {
        tracing::info!(
            component,
            version = env!("CARGO_PKG_VERSION"),
            pid = std::process::id(),
            os = std::env::consts::OS,
            arch = std::env::consts::ARCH,
            file_enabled,
            log_path = %path.display(),
            "local diagnostics initialized"
        );
    }
}

/// Bound and secure auxiliary service stdout/stderr capture files in place
/// (e.g. launchd StandardOutPath/StandardErrorPath), preserving open inodes.
pub fn bound_stdio_logs(paths: &DataPaths, names: &[&str]) {
    bound_stdio_logs_in(&paths.logs_dir(), names);
}

/// Bound and secure auxiliary stdout/stderr capture files in an explicit log directory.
pub fn bound_stdio_logs_in(dir: &Path, names: &[&str]) {
    if !dir.exists() {
        return;
    }
    let _ = private_dir(dir);
    for name in names {
        let path = dir.join(name);
        if !path.exists() && !append_suffix(&path, ".1").exists() {
            continue;
        }
        if let Ok(_lock) = lock_file(&append_suffix(&path, ".lock")) {
            let _ = compact_file_in_place(&path, DEFAULT_STDIO_MAX_BYTES);
            let _ = compact_file_in_place(&append_suffix(&path, ".1"), DEFAULT_STDIO_MAX_BYTES);
        }
    }
}

fn sweep_sibling_logs(paths: &DataPaths, active_component: &str, max_bytes: u64, backups: usize) {
    let dir = paths.logs_dir();
    let Ok(entries) = fs::read_dir(&dir) else {
        return;
    };
    let existing_names: Vec<String> = entries
        .flatten()
        .filter_map(|e| e.file_name().into_string().ok())
        .collect();
    for &sibling in KNOWN_COMPONENTS {
        if sibling == active_component {
            continue;
        }
        let exact = format!("{sibling}.log");
        let numbered = format!("{sibling}.log.");
        let present = existing_names.iter().any(|name| {
            name == &exact
                || name
                    .strip_prefix(&numbered)
                    .is_some_and(|s| s.parse::<usize>().is_ok())
        });
        if !present {
            continue;
        }
        let base = dir.join(&exact);
        if let Ok(_lock) = lock_file(&append_suffix(&base, ".lock")) {
            let _ = maintain_component_files(&base, max_bytes, backups);
        }
    }
    bound_stdio_logs_in(&dir, &["removentd.out.log", "removentd.err.log"]);
}

fn resolve_file_policy() -> (u64, usize, Option<String>) {
    let file_env = std::env::var("REMOVENT_FILE_LOG")
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
    if file_env.as_deref().is_some_and(|v| {
        matches!(
            v.to_ascii_lowercase().as_str(),
            "0" | "off" | "false" | "none"
        )
    }) {
        return (0, 0, None);
    }
    let max_bytes = match std::env::var("REMOVENT_LOG_MAX_BYTES")
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
    {
        Some(0) => 0,
        Some(bytes) => bytes.clamp(MIN_LOG_BYTES, HARD_MAX_LOG_BYTES),
        None => MAX_LOG_BYTES,
    };
    let backups = std::env::var("REMOVENT_LOG_BACKUPS")
        .ok()
        .and_then(|v| v.trim().parse::<usize>().ok())
        .map_or(LOG_BACKUPS, |count| count.min(HARD_MAX_LOG_BACKUPS));
    (max_bytes, backups, file_env)
}

fn build_filter(spec: Option<&str>) -> EnvFilter {
    let raw = spec
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("info");
    let mut filter = EnvFilter::try_new(raw).unwrap_or_else(|_| EnvFilter::new("info"));
    if global_level_exceeds_warn(raw) {
        for noisy in NOISY_DEPENDENCY_TARGETS {
            if !explicitly_mentions_target(raw, noisy)
                && let Ok(directive) = format!("{noisy}=warn").parse()
            {
                filter = filter.add_directive(directive);
            }
        }
    }
    filter
}

fn global_level_exceeds_warn(spec: &str) -> bool {
    let mut global = None;
    for part in spec.split(',').map(str::trim).filter(|s| !s.is_empty()) {
        if !part.contains('=') && !part.contains('[') && is_bare_level(part) {
            global = Some(part);
        }
    }
    global.is_some_and(|lvl| {
        matches!(
            lvl.to_ascii_lowercase().as_str(),
            "info" | "debug" | "trace"
        )
    })
}

fn is_bare_level(token: &str) -> bool {
    matches!(
        token.to_ascii_lowercase().as_str(),
        "off" | "error" | "warn" | "info" | "debug" | "trace"
    )
}

fn explicitly_mentions_target(spec: &str, target: &str) -> bool {
    spec.split(',').map(str::trim).any(|part| {
        if part.is_empty() {
            return false;
        }
        let lhs = part.split('=').next().unwrap_or("").trim();
        let prefix = lhs.split('[').next().unwrap_or("").trim();
        if prefix.is_empty() || (!part.contains('=') && is_bare_level(prefix)) {
            return false;
        }
        let root = prefix.split("::").next().unwrap_or("");
        root.replace('-', "_") == target
    })
}

fn component_name() -> &'static str {
    match std::env::current_exe()
        .ok()
        .as_deref()
        .and_then(Path::file_stem)
        .and_then(|s| s.to_str())
    {
        Some("removentd") => "removentd",
        Some("removent-cli") => "removent-cli",
        Some("removent-relay") => "removent-relay",
        Some("removent-update") => "removent-update",
        Some("removent-mcp") => "removent-mcp",
        Some("removent-tray") => "removent-tray",
        _ => "removent",
    }
}

/// Defense in depth for structured fields. Free-form messages must never contain
/// credentials, PINs, clipboard contents, key events, or complete request/config dumps.
#[derive(Clone, Copy)]
struct SafeFields;

impl<'writer> FormatFields<'writer> for SafeFields {
    fn format_fields<R: RecordFields>(
        &self,
        writer: Writer<'writer>,
        fields: R,
    ) -> std::fmt::Result {
        struct Visitor<'a>(DefaultVisitor<'a>);
        impl Visit for Visitor<'_> {
            fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
                let sensitive = field
                    .name()
                    .to_ascii_lowercase()
                    .split(['_', '.'])
                    .any(|part| {
                        matches!(
                            part,
                            "password"
                                | "passwd"
                                | "pin"
                                | "token"
                                | "secret"
                                | "authorization"
                                | "cookie"
                                | "clipboard"
                                | "credentials"
                        )
                    });
                if sensitive {
                    self.0.record_str(field, "[REDACTED]");
                } else {
                    self.0.record_debug(field, value);
                }
            }
        }
        let mut visitor = Visitor(DefaultVisitor::new(writer, true));
        fields.record(&mut visitor);
        visitor.0.finish()
    }
}

/// Save bounded crash reports with location and stack. Panic payloads can embed
/// arbitrary user data, so they are deliberately omitted. The independent writer
/// remains usable if the tracing subscriber itself panics.
pub fn install_panic_hook(paths: &DataPaths) {
    let dir = paths.panics_dir();
    std::panic::set_hook(Box::new(move |info| {
        let location = info
            .location()
            .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()))
            .unwrap_or_default();
        let text = format!(
            "version={}\ncomponent={}\npid={}\nos={}\narch={}\nthread={:?}\nlocation={}\nmessage=[omitted for privacy]\n\n{}\n",
            env!("CARGO_PKG_VERSION"),
            component_name(),
            std::process::id(),
            std::env::consts::OS,
            std::env::consts::ARCH,
            std::thread::current().name(),
            location,
            std::backtrace::Backtrace::force_capture(),
        );
        match write_panic_report(&dir, &text) {
            Ok(path) => eprintln!(
                "Removent panicked at {location}; diagnostic report: {}",
                path.display()
            ),
            Err(error) => {
                eprintln!("Removent panicked at {location}; cannot save crash report: {error}")
            }
        }
    }));
}

fn write_panic_report(dir: &Path, text: &str) -> io::Result<PathBuf> {
    private_dir(dir)?;
    let _lock = lock_file(&dir.join(".lock"))?;
    let mut reports = fs::read_dir(dir)?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("panic-") && n.ends_with(".txt"))
        })
        .collect::<Vec<_>>();
    reports.sort();
    for path in reports
        .iter()
        .take(reports.len().saturating_sub(MAX_PANIC_REPORTS - 1))
    {
        fs::remove_file(path)?;
    }
    static SEQUENCE: AtomicU64 = AtomicU64::new(0);
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    let path = dir.join(format!(
        "panic-{ts}-{}-{:06}.txt",
        std::process::id(),
        SEQUENCE.fetch_add(1, Ordering::Relaxed)
    ));
    let mut end = text.len().min(MAX_EVENT_BYTES);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    private_file(&path)?.write_all(&text.as_bytes()[..end])?;
    Ok(path)
}
