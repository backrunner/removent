use super::{MAX_REPLY, Outcome, STOP_TIMEOUT, unavailable};
use removent_proto::automation::{DriverTool, Failure};
use serde_json::{Map, Value, json};
use std::collections::HashSet;
use std::io;
use std::mem::MaybeUninit;
use std::process::Stdio;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};

mod browser_process;
mod observations;
mod tabs;
use browser_process::BrowserProcess;
use observations::{PageReferences, WindowObservation, bounds};

pub(super) struct Process {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    _directory: tempfile::TempDir,
    id: u64,
    pub(super) generation: String,
    pub(super) version: String,
    pub(super) tools: Map<String, Value>,
    prepared_browser: Option<BrowserProcess>,
    existing_window: Option<u64>,
    existing_tab_endpoint: bool,
    bound_target: Option<(String, u64)>,
    managed_tabs: std::collections::HashMap<String, tabs::OwnedTab>,
    page: Option<PageReferences>,
    window: Option<WindowObservation>,
}

pub(super) struct WindowGeometry {
    pid: u64,
    window_id: u64,
    bounds: [f64; 4],
}

impl Process {
    pub(super) fn spawn(path: &std::path::Path, existing_profiles: bool) -> Result<Self, Failure> {
        let directory = tempfile::Builder::new()
            .prefix("removent-cua-")
            .tempdir()
            .map_err(|_| unavailable("Cannot create a private Cua Driver directory"))?;
        let mut command = Command::new(path);
        command
            .args(["mcp", "--direct"])
            .env_clear()
            .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
            .env("CUA_DRIVER_EMBEDDED", "1")
            .env("CUA_DRIVER_HOST_BUNDLE_ID", "com.alkinum.removent.host")
            .env("CUA_DRIVER_PERMISSION_MODE", "standard")
            .env(
                "CUA_DRIVER_BROWSER_PROFILE_ROOT",
                directory.path().join("profiles"),
            )
            .env("CUA_HOME", directory.path())
            .env("DO_NOT_TRACK", "1")
            .env("CUA_DRIVER_RS_UPDATE_CHECK", "false")
            .current_dir(directory.path())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .process_group(0)
            .kill_on_drop(true);
        if existing_profiles {
            command.args(["--grant", "existing-profile"]);
        }
        for key in ["HOME", "USER", "LOGNAME", "TMPDIR"] {
            if let Some(value) = std::env::var_os(key) {
                command.env(key, value);
            }
        }
        let mut child = command
            .spawn()
            .map_err(|_| unavailable("Cannot start Cua Driver"))?;
        Ok(Self {
            stdin: child.stdin.take().expect("piped stdin"),
            stdout: BufReader::new(child.stdout.take().expect("piped stdout")),
            child,
            _directory: directory,
            id: 0,
            generation: format!("{:032x}", rand::random::<u128>()),
            version: String::new(),
            tools: Map::new(),
            prepared_browser: None,
            existing_window: None,
            existing_tab_endpoint: false,
            bound_target: None,
            managed_tabs: Default::default(),
            page: None,
            window: None,
        })
    }

    pub(super) async fn initialize(&mut self) -> Result<(), Failure> {
        let welcome = self.rpc("initialize", json!({"protocolVersion":"2025-06-18",
            "capabilities":{},"clientInfo":{"name":"removent-host","version":env!("CARGO_PKG_VERSION")}})).await?;
        let version = welcome["serverInfo"]["version"]
            .as_str()
            .filter(|version| version.len() < 80);
        if welcome["serverInfo"]["name"] != "cua-driver" || version.is_none() {
            return Err(unavailable(
                "The executable did not identify itself as Cua Driver",
            ));
        }
        self.version = version.unwrap().to_owned();
        self.write(json!({"jsonrpc":"2.0","method":"notifications/initialized"}))
            .await?;
        let discovery = self.rpc("tools/list", json!({})).await?;
        let available = discovery["tools"]
            .as_array()
            .ok_or_else(|| unavailable("Cua Driver did not return a tool list"))?;
        for tool in DriverTool::ALL {
            let Some(entry) = available.iter().find(|entry| entry["name"] == tool.name()) else {
                continue;
            };
            let schema = &entry["inputSchema"];
            let Some(properties) = schema["properties"].as_object() else {
                continue;
            };
            let host_arguments: &[&str] = match tool {
                DriverTool::BrowserPrepare => {
                    &["allow_launch", "profile", "strategy", "delivery_mode"]
                }
                DriverTool::GetBrowserState => &["snapshot_format"],
                DriverTool::GetWindowState => &["max_dimension"],
                DriverTool::CheckPermissions => &["prompt"],
                tool if tool.has_window_target() => &["target", "delivery_mode"],
                DriverTool::BrowserClick
                | DriverTool::BrowserPointer
                | DriverTool::BrowserDialog => &["delivery_mode"],
                _ => &[],
            };
            if properties.contains_key("session")
                && tool.arguments().iter().chain(host_arguments).all(|key| {
                    (*key == "capture_id" && *tool != DriverTool::Click)
                        || (*key == "allow_foreground" && *tool == DriverTool::BrowserPrepare)
                        || properties.contains_key(*key)
                })
                && schema["required"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .all(|value| {
                        value.as_str().is_some_and(|key| {
                            key == "session"
                                || tool.arguments().contains(&key)
                                || host_arguments.contains(&key)
                        })
                    })
            {
                self.tools.insert(tool.name().into(), schema.clone());
            }
        }
        if !["list_windows", "get_window_state", "check_permissions"]
            .iter()
            .all(|key| self.tools.contains_key(*key))
        {
            return Err(unavailable(
                "Cua Driver does not support the required window automation contract",
            ));
        }
        if self.browser_available() {
            for tool in [DriverTool::BrowserOpenTab, DriverTool::BrowserCloseTab] {
                let properties: Map<_, _> = tool
                    .arguments()
                    .iter()
                    .map(|key| ((*key).to_owned(), json!({"type":"string"})))
                    .collect();
                self.tools.insert(
                    tool.name().into(),
                    json!({"properties":properties, "required":tool.arguments()}),
                );
            }
        }
        Ok(())
    }

    pub(super) fn browser_available(&self) -> bool {
        [
            "browser_prepare",
            "get_browser_state",
            "browser_navigate",
            "browser_click",
            "browser_type",
        ]
        .into_iter()
        .all(|key| self.tools.contains_key(key))
    }

    pub(super) fn check_browser_target(
        &self,
        tool: DriverTool,
        args: &Map<String, Value>,
    ) -> Result<(), Failure> {
        let pid = self.prepared_pid().ok_or_else(|| {
            Failure::new(
                "browser_setup_required",
                "Call browser_prepare to launch an isolated browser",
            )
        })?;
        if tool == DriverTool::GetBrowserState && args.contains_key("pid") {
            if args.get("pid").and_then(Value::as_u64) == Some(pid)
                && args
                    .get("window_id")
                    .and_then(Value::as_u64)
                    .is_some_and(|id| id > 0)
                && !args.contains_key("target_id")
                && !args.contains_key("tab_id")
                && self.existing_window.is_none_or(|window| {
                    args.get("window_id").and_then(Value::as_u64) == Some(window)
                })
            {
                return Ok(());
            }
        } else if !args.contains_key("window_id")
            && self.bound_target.as_ref().is_some_and(|(target, _)| {
                args.get("target_id").and_then(Value::as_str) == Some(target.as_str())
            })
        {
            let page = self
                .page
                .as_ref()
                .filter(|page| args.get("tab_id").and_then(Value::as_str) == Some(&page.tab));
            for key in ["ref", "scope_ref", "destination_ref", "continuation"] {
                let Some(value) = args.get(key) else { continue };
                let valid = value.as_str().is_some_and(|value| {
                    page.is_some_and(|page| {
                        if key == "continuation" {
                            page.continuation.as_deref() == Some(value)
                        } else {
                            page.refs.contains(value)
                        }
                    })
                });
                if !valid {
                    return Err(Failure::new(
                        "stale_reference",
                        "Read get_browser_state again for current page references",
                    ));
                }
            }
            return Ok(());
        }
        Err(Failure::new(
            "browser_target_unbound",
            "Bind the exact prepared PID and window ID before using its target",
        ))
    }

    pub(super) fn remember_browser(
        &mut self,
        pid: u64,
        existing_window: Option<u64>,
        existing_tab_endpoint: bool,
    ) -> bool {
        let Some(browser) = BrowserProcess::read(pid) else {
            return false;
        };
        if existing_window.is_none()
            && browser
                .owned_profile(&self._directory.path().join("profiles"))
                .is_none()
        {
            return false;
        }
        self.prepared_browser = Some(browser);
        self.existing_window = existing_window;
        self.existing_tab_endpoint = self.existing_window.is_some() && existing_tab_endpoint;
        self.forget_target();
        self.managed_tabs.clear();
        true
    }

    pub(super) fn bind_target(&mut self, target: &str, window: u64) {
        self.bound_target = Some((target.to_owned(), window));
    }

    pub(super) fn forget_target(&mut self) {
        self.bound_target = None;
        self.forget_page();
    }

    pub(super) fn prepared_pid(&self) -> Option<u64> {
        self.prepared_browser.map(|browser| browser.pid)
    }

    pub(super) fn existing_window(&self) -> Option<u64> {
        self.existing_window
    }

    pub(super) fn tab_tools_available(&self) -> bool {
        self.existing_window.is_none() || self.existing_tab_endpoint
    }

    pub(super) fn profile_class(&self) -> &'static str {
        if self.existing_window.is_some() {
            "existing_profile_approved"
        } else {
            "driver_owned"
        }
    }

    pub(super) fn refresh_browser(&mut self) {
        if self
            .prepared_browser
            .is_some_and(|browser| BrowserProcess::read(browser.pid) != Some(browser))
        {
            self.prepared_browser = None;
            self.existing_window = None;
            self.existing_tab_endpoint = false;
            self.forget_target();
            self.managed_tabs.clear();
        }
    }

    pub(super) fn arguments(
        &self,
        tool: DriverTool,
        args: &Map<String, Value>,
    ) -> Result<Value, Failure> {
        let mut args = args.clone();
        if let Some(token) = args.get("element_token").and_then(Value::as_str)
            && !self.matches_element_token(&args, token)
        {
            return Err(Failure::new(
                "stale_reference",
                "Read the exact window again for current element tokens",
            ));
        }
        if let Some(id) = args.get("capture_id").and_then(Value::as_str) {
            self.check_window_capture(tool, &args, id)?;
            if tool != DriverTool::Click {
                // These tools take the latest image of the session/window.
                // Host serialization keeps that image fixed through dispatch.
                args.remove("capture_id");
            }
        }
        if tool == DriverTool::BrowserNavigate {
            let url = args
                .get("url")
                .and_then(Value::as_str)
                .and_then(|url| url::Url::parse(url).ok());
            if !url.is_some_and(|url| {
                matches!(url.scheme(), "http" | "https")
                    && url.has_host()
                    && url.username().is_empty()
                    && url.password().is_none()
            }) {
                return Err(Failure::new(
                    "invalid_argument",
                    "Use an HTTP or HTTPS URL without credentials",
                ));
            }
        }
        if tool == DriverTool::BrowserClick
            && args
                .get("ref")
                .and_then(Value::as_str)
                .is_none_or(str::is_empty)
        {
            return Err(Failure::new(
                "invalid_argument",
                "Use a ref from get_browser_state",
            ));
        }
        if tool.has_window_target() {
            let pid = args.remove("pid").expect("validated pid");
            let window = args.remove("window_id").expect("validated window");
            args.insert(
                "target".into(),
                json!({"kind":"window","pid":pid,"window_id":window}),
            );
        }
        let mut args = Value::Object(args);
        args["session"] = json!(self.generation);
        if tool.has_window_target()
            || matches!(
                tool,
                DriverTool::BrowserClick | DriverTool::BrowserPointer | DriverTool::BrowserDialog
            )
        {
            args["delivery_mode"] = json!("background");
        }
        match tool {
            DriverTool::CheckPermissions => args["prompt"] = json!(false),
            DriverTool::GetWindowState => args["max_dimension"] = json!(1600),
            DriverTool::GetBrowserState => args["snapshot_format"] = json!("semantic_v2"),
            DriverTool::BrowserPrepare => {
                if args.get("pid").is_some() {
                    let foreground = args.as_object_mut().unwrap().remove("allow_foreground")
                        == Some(Value::Bool(true));
                    args["strategy"] = json!({"kind":"existing_profile"});
                    args["delivery_mode"] = json!(if foreground {
                        "foreground"
                    } else {
                        "background"
                    });
                } else {
                    args["allow_launch"] = json!(true);
                    args["profile"] = json!({"mode":"isolated_new"});
                }
            }
            _ => {}
        }
        self.validate_driver_arguments(tool, &args)?;
        Ok(args)
    }

    fn validate_driver_arguments(&self, tool: DriverTool, args: &Value) -> Result<(), Failure> {
        let schema = &self.tools[tool.name()];
        if let Some(missing) = schema["required"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .find(|key| args.get(*key).is_none())
        {
            return Err(Failure::new(
                "invalid_argument",
                format!("Missing {missing} for {}", tool.name()),
            ));
        }
        for (key, value) in args.as_object().expect("driver arguments are an object") {
            let property = &schema["properties"][key];
            let correct_type = match property["type"].as_str() {
                Some("string") => value.is_string(),
                Some("boolean") => value.is_boolean(),
                Some("integer") => value.is_i64() || value.is_u64(),
                Some("number") => value.is_number(),
                Some("array") => value.is_array(),
                Some("object") => value.is_object(),
                _ => true,
            };
            if !correct_type
                || property["enum"]
                    .as_array()
                    .is_some_and(|choices| !choices.contains(value))
            {
                return Err(Failure::new(
                    "invalid_argument",
                    format!("Invalid {key} for {}", tool.name()),
                ));
            }
        }
        Ok(())
    }

    async fn write(&mut self, message: Value) -> Result<(), Failure> {
        let mut bytes = serde_json::to_vec(&message).expect("JSON value serializes");
        bytes.push(b'\n');
        self.stdin
            .write_all(&bytes)
            .await
            .map_err(|_| unavailable("Cua Driver input closed"))
    }

    pub(super) async fn invoke(
        &mut self,
        tool: DriverTool,
        args: Value,
        geometry: Option<WindowGeometry>,
    ) -> Outcome {
        if tool.manages_tabs() {
            return self.change_tabs(tool, &args).await;
        }
        if let Some(geometry) = geometry {
            // For coordinate tools without upstream capture_id support, match
            // live window bounds before sending the gesture to the driver.
            let result = self
                .rpc(
                    "tools/call",
                    json!({
                        "name":"list_windows",
                        "arguments":{"session":self.generation,"pid":geometry.pid}
                    }),
                )
                .await?;
            let same_bounds = result["structuredContent"]["windows"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|window| {
                    window["pid"] == geometry.pid
                        && window["window_id"] == geometry.window_id
                        && bounds(&window["bounds"]) == Some(geometry.bounds)
                });
            if !same_bounds {
                return Err(Failure::new(
                    "stale_observation",
                    "Window geometry changed; get a new screenshot",
                ));
            }
        }
        self.rpc("tools/call", json!({"name":tool.name(),"arguments":args}))
            .await
    }

    async fn rpc(&mut self, method: &str, params: Value) -> Outcome {
        self.id += 1;
        self.write(json!({"jsonrpc":"2.0","id":self.id,"method":method,"params":params}))
            .await?;
        loop {
            let mut bytes = Vec::new();
            let size = (&mut self.stdout)
                .take(MAX_REPLY as u64 + 1)
                .read_until(b'\n', &mut bytes)
                .await
                .map_err(|_| unavailable("Cua Driver output closed"))?;
            if size == 0 || size > MAX_REPLY || bytes.last() != Some(&b'\n') {
                return Err(unavailable(
                    "Cua Driver returned an incomplete or oversized response",
                ));
            }
            let message: Value = serde_json::from_slice(&bytes)
                .map_err(|_| unavailable("Cua Driver returned invalid JSON-RPC"))?;
            if message["id"].is_null()
                && message["method"]
                    .as_str()
                    .is_some_and(|method| method.starts_with("notifications/"))
            {
                continue;
            }
            if message["jsonrpc"] == "2.0" && message["id"].as_u64() == Some(self.id) {
                if let Some(result) = message.get("result") {
                    return Ok(result.clone());
                }
                if message["error"]["code"] == -32602 {
                    return Err(Failure::new(
                        "invalid_argument",
                        "Cua Driver rejected the tool arguments",
                    ));
                }
            }
            return Err(unavailable(
                "Cua Driver returned an unexpected RPC response",
            ));
        }
    }

    pub(super) async fn stop(self) {
        let Self {
            mut child,
            stdin,
            stdout,
            _directory,
            prepared_browser,
            existing_window,
            ..
        } = self;
        // Cua Driver ties cleanup of its runtime and isolated browser to stdin EOF.
        drop(stdin);
        let drain =
            async move { tokio::io::copy(&mut stdout.into_inner(), &mut tokio::io::sink()).await };
        if let Some(pid) = child.id() {
            let exit = async {
                while matches!(child_exited(pid), Ok(false)) {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            };
            let _ = tokio::time::timeout(STOP_TIMEOUT, async { tokio::join!(exit, drain) }).await;
            // Retain the unreaped leader as proof that the group ID still
            // belongs to this process, even if the driver crashed first.
            if child_exited(pid).is_ok() {
                unsafe { libc::kill(-(pid as i32), libc::SIGKILL) };
            }
        }
        let _ = child.start_kill();
        let _ = tokio::time::timeout(Duration::from_millis(200), child.wait()).await;
        browser_process::stop_profile(
            &_directory.path().join("profiles"),
            prepared_browser.filter(|_| existing_window.is_none()),
        )
        .await;
    }

    pub(super) fn exited(&self) -> bool {
        self.child
            .id()
            .is_none_or(|pid| child_exited(pid).unwrap_or(true))
    }
}

fn child_exited(pid: u32) -> io::Result<bool> {
    let mut status = MaybeUninit::<libc::siginfo_t>::zeroed();
    // SAFETY: status points to initialized, writable storage. WNOWAIT
    // observes our child without making its PID available for reuse.
    let result = unsafe {
        libc::waitid(
            libc::P_PID,
            pid,
            status.as_mut_ptr(),
            libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
        )
    };
    if result < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { status.assume_init().si_pid() } != 0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[tokio::test]
    async fn crash_cleanup_stops_descendants_after_the_driver_exits() {
        let directory = tempfile::tempdir().unwrap();
        let program = directory.path().join("stand-in");
        std::fs::write(&program, "#!/bin/sh\n/bin/sleep 8 </dev/null >/dev/null 2>&1 &\nprintf '%s\\n' \"$!\"\nexit 17\n").unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
        let mut driver = Process::spawn(&program, false).unwrap();
        let mut line = String::new();
        tokio::time::timeout(Duration::from_secs(2), driver.stdout.read_line(&mut line))
            .await
            .unwrap()
            .unwrap();
        let descendant = line.trim().parse().unwrap();
        assert!(BrowserProcess::read(descendant).is_some());
        tokio::time::timeout(Duration::from_secs(2), async {
            while !driver.exited() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        driver.stop().await;
        tokio::time::timeout(Duration::from_secs(2), async {
            while BrowserProcess::read(descendant).is_some() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("driver crash left a live descendant");
    }
}
