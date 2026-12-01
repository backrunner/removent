//! One opt-in, host-owned Cua runtime per authorized RVP session.
use crate::Outcome;
use removent_proto::automation::{DriverTool, Failure};
use serde_json::{Map, Value, json};
use std::path::PathBuf;
use std::sync::{
    Arc,
    atomic::{AtomicU32, Ordering},
};
use std::time::Duration;
use tokio_util::sync::CancellationToken;

mod process;
use process::Process;
#[cfg(test)]
mod tests;

const MAX_REPLY: usize = removent_proto::automation::MAX_RESPONSE_BYTES - 4096;
const START_TIMEOUT: Duration = Duration::from_secs(7);
const CALL_TIMEOUT: Duration = Duration::from_secs(15);
const STOP_TIMEOUT: Duration = Duration::from_millis(1250);

pub(crate) struct Driver {
    path: PathBuf,
    browser_enabled: bool,
    existing_profiles: bool,
    runtime: Option<tokio::runtime::Runtime>,
    process: Option<Process>,
    active_pid: Arc<AtomicU32>,
}

impl Driver {
    pub fn is_started(&self) -> bool {
        self.process.is_some()
    }

    pub fn active_pid_handle(&self) -> Arc<AtomicU32> {
        self.active_pid.clone()
    }

    pub fn new(path: PathBuf, browser_enabled: bool, existing_profiles: bool) -> Self {
        let name = if cfg!(windows) {
            "cua-driver.exe"
        } else {
            "cua-driver"
        };
        let path = if path.as_os_str() == "bundled" {
            std::env::current_exe()
                .ok()
                .and_then(|path| path.canonicalize().ok())
                .map(|path| path.with_file_name(name))
                .unwrap_or(path)
        } else {
            path
        };
        Self {
            path,
            browser_enabled,
            existing_profiles: browser_enabled && existing_profiles,
            runtime: None,
            process: None,
            active_pid: Arc::new(AtomicU32::new(0)),
        }
    }

    fn executable_status(&self) -> &'static str {
        if self.path.as_os_str().is_empty() {
            return "disabled";
        }
        if !self.path.is_absolute() || !is_runnable_file(&self.path) {
            return "executable_unavailable";
        }
        "configured"
    }

    pub fn refresh(&mut self) {
        if self.process.as_ref().is_some_and(Process::exited) {
            self.reset();
        }
        if let Some(process) = &mut self.process {
            process.refresh_browser();
        }
    }

    pub fn status(&self) -> Value {
        if let Some(process) = &self.process {
            json!({"state":"ready","version":process.version})
        } else {
            json!({"state":self.executable_status()})
        }
    }

    pub fn browser_status(&self) -> Value {
        let state = match (&self.process, self.browser_enabled) {
            (_, false) => "disabled",
            (None, true) => self.executable_status(),
            (Some(process), true) if !process.browser_available() => "driver_contract_unavailable",
            (Some(process), true) if process.prepared_pid().is_some() => "prepared",
            (Some(_), true) => "setup_required",
        };
        let profile = match &self.process {
            Some(process) if process.existing_window().is_some() => "existing_profile",
            _ => "isolated_new",
        };
        json!({"ready":state == "prepared","state":state,"provider":"cua_driver","profile":profile,
            "existing_profile_enabled":self.existing_profiles})
    }

    pub fn tools(&mut self, cancel: &CancellationToken) -> Outcome {
        crate::check_cancel(cancel)?;
        self.refresh();
        if self.process.is_none() {
            match self.executable_status() {
                "configured" => {}
                "disabled" => {
                    return Err(Failure::new(
                        "driver_disabled",
                        "Configure automation_cua_driver on the host",
                    ));
                }
                _ => {
                    return Err(Failure::new(
                        "driver_unavailable",
                        "The configured Cua Driver executable is unavailable",
                    ));
                }
            }
            let path = &self.path;
            let existing_profiles = self.existing_profiles;
            // The native worker can outlive the host's async runtime during
            // shutdown. Own the child I/O and timers on the worker itself.
            if self.runtime.is_none() {
                self.runtime = Some(
                    tokio::runtime::Builder::new_current_thread()
                        .enable_all()
                        .build()
                        .map_err(|_| unavailable("Cannot create Cua Driver I/O runtime"))?,
                );
            }
            self.process = Some(self.runtime.as_ref().unwrap().block_on(async {
                let mut process = Process::spawn(path, existing_profiles)?;
                let result = tokio::select! { biased;
                    _ = cancel.cancelled() => Err(Failure::new("cancelled", "Driver startup cancelled")),
                    result = tokio::time::timeout(START_TIMEOUT, process.initialize()) => {
                        result.unwrap_or_else(|_| Err(unavailable("Cua Driver handshake timed out")))
                    }
                };
                if let Err(error) = result {
                    process.stop().await;
                    return Err(error);
                }
                Ok(process)
            })?);
            self.active_pid.store(
                self.process.as_ref().map_or(0, Process::pid),
                Ordering::Release,
            );
        }
        let process = self.process.as_ref().unwrap();
        let tools: Vec<_> = DriverTool::ALL.iter().filter_map(|&tool| {
            if tool.browser() && (!self.browser_enabled || !process.browser_available()) {
                return None;
            }
            if tool.manages_tabs() && !process.tab_tools_available() {
                return None;
            }
            let schema = process.tools.get(tool.name())?;
            let properties: Map<_, _> = tool.arguments().iter()
                .filter(|_| tool != DriverTool::BrowserPrepare || self.existing_profiles)
                .map(|&key| (key.to_owned(), if key == "capture_id" {
                    json!({"type":"string","description":"Required with pixel coordinates. Use capture_id from the latest get_window_state image for this exact window."})
                } else if key == "allow_foreground" {
                    json!({"type":"boolean","default":false,"description":"For existing profile attachment only. Set true if the host user allows the browser to come forward for Chrome's debugging prompt."})
                } else {
                    schema["properties"][key].clone()
                }))
                .collect();
            let mut required: Vec<&str> = schema["required"].as_array().into_iter().flatten()
                .filter_map(Value::as_str)
                .filter(|key| properties.contains_key(*key))
                .collect();
            for key in ["pid", "window_id"] {
                if tool.requires_window_id() && !required.contains(&key) {
                    required.push(key);
                }
            }
            if tool == DriverTool::BringToFront && !required.contains(&"pid") {
                required.push("pid");
            }
            if tool == DriverTool::BrowserClick {
                required.push("ref");
            }
            if tool == DriverTool::LaunchApp {
                required.push("bundle_id");
            }
            if tool == DriverTool::SetValue {
                required.push("element_token");
            }
            required.sort_unstable();
            required.dedup();
            Some(json!({"name":tool.name(),"mutates":tool.mutates(),
                "input_schema":{"type":"object","properties":properties,"required":required,"additionalProperties":false}}))
        }).collect();
        Ok(
            json!({"generation":process.generation,"version":process.version,"tools":tools,"browser":self.browser_status()}),
        )
    }

    pub fn execute(
        &mut self,
        generation: &str,
        tool: DriverTool,
        args: &Map<String, Value>,
        cancel: &CancellationToken,
    ) -> Outcome {
        crate::check_cancel(cancel)?;
        self.refresh();
        let process = self
            .process
            .as_mut()
            .filter(|process| process.generation == generation)
            .ok_or_else(stale)?;
        if !process.tools.contains_key(tool.name())
            || (tool.browser() && (!self.browser_enabled || !process.browser_available()))
        {
            return Err(Failure::new(
                "unsupported",
                "Tool is unavailable on this host; inspect driver_tools",
            ));
        }
        let attach_window = if tool == DriverTool::BrowserPrepare {
            args.get("window_id").and_then(Value::as_u64)
        } else {
            None
        };
        let args_pid = args.get("pid").and_then(Value::as_u64);
        let args_window = args.get("window_id").and_then(Value::as_u64);
        if attach_window.is_some() && !self.existing_profiles {
            return Err(Failure::new(
                "permission_denied",
                "The host has not granted this controller access to existing Chromium profiles",
            ));
        }
        if tool == DriverTool::BrowserPrepare
            && process.prepared_pid().is_some()
            && !(attach_window.is_some()
                && attach_window == process.existing_window()
                && args.get("pid").and_then(Value::as_u64) == process.prepared_pid())
        {
            return Err(Failure::new(
                "browser_already_prepared",
                "Use the prepared browser or call driver_close before switching profiles",
            ));
        }
        if tool == DriverTool::GetBrowserState
            && (args.contains_key("pid") || args.contains_key("window_id"))
        {
            // Starting a rebind retires the previous target even if the new
            // identity is refused locally before reaching Cua Driver.
            process.forget_target();
        }
        if tool.browser() && tool != DriverTool::BrowserPrepare {
            process.check_browser_target(tool, args)?;
        }
        let geometry = if tool == DriverTool::Click {
            None
        } else {
            process.capture_geometry(args)?
        };
        let args = process.arguments(tool, args)?;
        if tool.browser() || tool.mutates() {
            // A browser mutation can rerender or navigate before its response.
            // A new browser observation also replaces the prior reference set.
            process.forget_page();
        }
        if tool.mutates() || tool == DriverTool::GetWindowState {
            process.forget_window();
        }
        let result = self.runtime.as_ref().unwrap().block_on(async {
            tokio::select! { biased;
                _ = cancel.cancelled() => Err(Failure::new("cancelled", "Driver operation interrupted; observe state before continuing")),
                reply = tokio::time::timeout(CALL_TIMEOUT, process.invoke(tool, args, geometry)) => {
                    reply.unwrap_or_else(|_| Err(unavailable("Cua Driver call timed out")))
                }
            }
        });
        let result = match result {
            Ok(result) => result,
            Err(error)
                if matches!(
                    error.code.as_str(),
                    "invalid_argument" | "stale_observation"
                ) || (tool.manages_tabs() && error.code.starts_with("browser_")) =>
            {
                return Err(error);
            }
            Err(error) => {
                self.reset();
                return if tool.mutates() && error.code != "cancelled" {
                    Err(Failure::new(
                        "outcome_unknown",
                        "Cua Driver response was lost; observe state before trying another mutation",
                    ))
                } else {
                    Err(error)
                };
            }
        };
        let state = &result["structuredContent"];
        if tool == DriverTool::BrowserPrepare
            && state["prepared"] == true
            && state["status"] == "ok"
        {
            let Some(pid) = state["prepared_pid"].as_u64() else {
                self.reset();
                return Err(Failure::new(
                    "browser_target_unbound",
                    "Driver did not identify the prepared browser",
                ));
            };
            if state["endpoint_ownership"]["owner_pid"] != pid
                || (attach_window.is_none()
                    && state["endpoint_ownership"]["method"] != "spawned_by_driver")
                || (attach_window.is_some()
                    && (state["attachment"]["kind"] != "existing_profile" || args_pid != Some(pid)))
            {
                self.reset();
                return Err(Failure::new(
                    "browser_target_unbound",
                    "Driver did not prove ownership of the prepared browser endpoint",
                ));
            }
            if !process.remember_browser(
                pid,
                attach_window,
                state["endpoint_ownership"]["method"] == "devtools_active_ports_file",
            ) {
                self.reset();
                return Err(Failure::new(
                    "browser_target_unbound",
                    "Cannot verify the prepared Chromium process and its profile",
                ));
            }
        }
        let mut bridge_result = tool_result(result, tool, generation)?;
        if tool == DriverTool::GetBrowserState {
            let state = &bridge_result["result"];
            if bridge_result["driver_error"] != true
                && state["mode"] == "bind"
                && state["status"] == "ok"
                && state["binding_quality"] == "exact"
                && state["endpoint_access_class"] == process.profile_class()
                && state["mutation_allowed"] == true
                && let Some(target) = state["target_id"].as_str()
                && let Some(window) = args_window
            {
                process.bind_target(target, window);
            }
            if bridge_result["driver_error"] != true
                && state["mode"] == "snapshot"
                && state["status"] == "ok"
            {
                process.remember_page(state);
            }
        }
        if tool == DriverTool::GetWindowState && bridge_result["driver_error"] != true {
            process.remember_window(
                &bridge_result["result"],
                bridge_result["images"]
                    .as_array()
                    .is_some_and(|images| !images.is_empty()),
            );
        }
        if let Some(pid) = process.prepared_pid()
            && tool == DriverTool::BrowserPrepare
        {
            bridge_result["prepared_pid"] = json!(pid);
        }
        Ok(bridge_result)
    }

    pub fn close(&mut self, generation: &str) -> Outcome {
        if self
            .process
            .as_ref()
            .is_none_or(|process| process.generation != generation)
        {
            return Err(stale());
        }
        self.reset();
        Ok(json!({"status":"closed"}))
    }

    pub fn reset(&mut self) {
        self.active_pid.store(0, Ordering::Release);
        if let Some(process) = self.process.take() {
            self.runtime.as_ref().unwrap().block_on(process.stop());
        }
    }

    pub fn invalidate_action_references(&mut self) {
        if let Some(process) = &mut self.process {
            process.forget_window();
            process.forget_page();
        }
    }
}

impl Drop for Driver {
    fn drop(&mut self) {
        self.reset();
    }
}

fn tool_result(result: Value, tool: DriverTool, generation: &str) -> Outcome {
    let is_error = result["isError"] == true || result["structuredContent"]["status"] == "refused";
    let mut data = result["structuredContent"].clone();
    let mut images = Vec::new();
    if let Some(blocks) = result["content"].as_array() {
        if data.is_null() || (is_error && data.is_object() && data.get("message").is_none()) {
            let message = blocks
                .iter()
                .find(|block| block["type"] == "text")
                .and_then(|block| block["text"].as_str())
                .unwrap_or_default();
            if data.is_null() {
                data = json!({});
            }
            data["message"] = json!(message.chars().take(2048).collect::<String>());
        }
        if !tool.mutates() {
            images = blocks
                .iter()
                .filter_map(|block| {
                    let mime = block["mimeType"].as_str()?;
                    let data = block["data"].as_str()?;
                    (block["type"] == "image"
                        && matches!(mime, "image/png" | "image/jpeg" | "image/webp"))
                    .then(|| json!({"mime_type":mime,"data":data}))
                })
                .collect();
        }
    }
    let reply = json!({"generation":generation,"tool":tool.name(),"result":data,"driver_error":is_error,"images":images});
    let limit = if tool.mutates() { 64 * 1024 } else { MAX_REPLY };
    if serde_json::to_vec(&reply).is_ok_and(|bytes| bytes.len() <= limit) {
        Ok(reply)
    } else if tool.mutates() {
        Err(Failure::new(
            "outcome_unknown",
            "Cua Driver action response exceeded the limit; observe state",
        ))
    } else {
        Err(Failure::new(
            "response_too_large",
            "Limit the tree query or omit the screenshot",
        ))
    }
}

fn unavailable(message: &str) -> Failure {
    Failure::new("driver_unavailable", message)
}

fn stale() -> Failure {
    Failure::new(
        "stale_driver_generation",
        "Call driver_tools and obtain fresh window or browser observations",
    )
}

fn is_runnable_file(path: &std::path::Path) -> bool {
    let Ok(info) = path.metadata() else {
        return false;
    };
    if !info.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        info.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}
