//! Fixed tab-lifecycle commands for a verified Chromium endpoint.
//! Browser page operations still use the Cua Driver binding.
use super::{BrowserProcess, DriverTool, Failure, Outcome, Process, Value, json};
use futures::{SinkExt, StreamExt};
use std::path::Path;
use std::time::Duration;
use tokio::io::AsyncReadExt;
use tokio::net::TcpStream;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, tungstenite::Message};

pub(super) struct OwnedTab {
    target: String,
    window: u64,
}

struct TabSocket {
    wire: WebSocketStream<MaybeTlsStream<TcpStream>>,
    id: u64,
}

struct Page {
    id: String,
    url: String,
}

impl Process {
    pub(super) async fn change_tabs(&mut self, tool: DriverTool, args: &Value) -> Outcome {
        if !self.tab_tools_available() {
            return Err(failure(
                "The current profile has no proven Chromium tab endpoint",
            ));
        }
        let browser = self
            .prepared_browser
            .ok_or_else(|| failure("Prepare a Chromium browser first"))?;
        let native_window = self
            .bound_target
            .as_ref()
            .ok_or_else(|| failure("Bind an exact browser window first"))?
            .1;
        let id = args["managed_tab_id"].as_str().unwrap_or_default();
        if tool == DriverTool::BrowserCloseTab && !self.managed_tabs.contains_key(id) {
            return Err(failure(
                "Use the managed_tab_id returned by browser_open_tab",
            ));
        }
        let existing = self.existing_window.is_some();
        self.verify_tab_window(browser.pid, native_window, existing)
            .await?;
        let profile = if existing {
            browser.user_data_root(true)
        } else {
            browser.owned_profile(&self._directory.path().join("profiles"))
        }
        .ok_or_else(|| failure("Cannot prove the prepared Chromium profile"))?;
        let mut socket = TabSocket::connect(browser, &profile).await?;
        // On an existing profile Chrome may ask for consent for this separate
        // connection. Wait for a read-only response before sending a mutation.
        let pages = tokio::time::timeout(Duration::from_secs(6), socket.pages())
            .await
            .map_err(|_| {
                failure(
                    "Chromium did not approve the tab connection; check its local debugging prompt",
                )
            })??;
        // Consent can take time. Recheck the selected window against the
        // observed endpoint inventory before sending any CDP mutation.
        let state = self
            .verify_tab_window(browser.pid, native_window, existing)
            .await?;
        let mut visible = state["tabs"]
            .as_array()
            .and_then(|tabs| {
                tabs.iter()
                    .map(|tab| tab["url"].as_str())
                    .collect::<Option<Vec<_>>>()
            })
            .ok_or_else(|| failure("Cua Driver did not return the exact window's tab URLs"))?;
        let mut raw: Vec<_> = pages.iter().map(|page| page.url.as_str()).collect();
        raw.sort_unstable();
        visible.sort_unstable();
        if raw != visible {
            return Err(failure(
                "The endpoint's tabs differ from those in the selected window",
            ));
        }
        let window = socket.single_window(&pages).await?;
        match tool {
            DriverTool::BrowserOpenTab => {
                self.open_tab(socket, browser.pid, native_window, window, &pages)
                    .await
            }
            DriverTool::BrowserCloseTab => {
                let tab = &self.managed_tabs[id];
                if window != tab.window || !pages.iter().any(|page| page.id == tab.target) {
                    return Err(failure("The managed tab moved to another window"));
                }
                if pages.len() <= 1 {
                    return Err(failure(
                        "Closing the final tab would close the browser window",
                    ));
                }
                socket.close(&tab.target).await?;
                self.managed_tabs.remove(id);
                // Refresh after the close. The driver can issue new tab IDs
                // when the active tab or the window inventory changes.
                let refreshed = self
                    .verify_tab_window(browser.pid, native_window, existing)
                    .await
                    .ok();
                Ok(reply(json!({"status":"ok","managed_tab_id":id,
                        "target_id":refreshed.as_ref().and_then(|state| state["target_id"].as_str()),
                        "tabs":refreshed.as_ref().and_then(|state| state["tabs"].as_array())})))
            }
            _ => unreachable!("only the tab lifecycle tools use this route"),
        }
    }

    async fn verify_tab_window(&mut self, pid: u64, window: u64, existing: bool) -> Outcome {
        self.forget_target();
        let state = self.exact_window_state(pid, window).await?;
        if existing && state["endpoint_transport"] != "dev_tools_active_port" {
            return Err(Failure::new(
                "stale_observation",
                "Refresh the exact existing Chromium window before changing tabs",
            ));
        }
        self.bind_target(state["target_id"].as_str().unwrap(), window);
        Ok(state)
    }

    async fn open_tab(
        &mut self,
        mut socket: TabSocket,
        pid: u64,
        native_window: u64,
        window: u64,
        pages: &[Page],
    ) -> Outcome {
        self.managed_tabs
            .retain(|_, tab| pages.iter().any(|page| page.id == tab.target));
        if self.managed_tabs.len() >= 32 {
            return Err(failure("Close a managed tab before opening another"));
        }
        let managed = format!("{:032x}", rand::random::<u128>());
        let marker = format!("about:blank#removent-{managed}");
        let target = socket
            .rpc(
                "Target.createTarget",
                json!({"url":marker,"background":true}),
            )
            .await?["targetId"]
            .as_str()
            .filter(|id| !id.is_empty())
            .ok_or_else(|| outcome_unknown("Chromium did not identify the created tab"))?
            .to_owned();
        let ready = async {
            if socket.window(&target).await? != window {
                return Err(failure("Chromium created the tab in another window"));
            }
            self.bind_opened_tab(pid, native_window, &marker).await
        }
        .await;
        let (binding_id, tab_id) = match ready {
            Ok(binding) => binding,
            Err(error) => {
                socket.close(&target).await.map_err(|_| {
                    outcome_unknown("The created tab could not be bound or rolled back")
                })?;
                return Err(error);
            }
        };
        self.bind_target(&binding_id, native_window);
        self.managed_tabs
            .insert(managed.clone(), OwnedTab { target, window });
        Ok(reply(
            json!({"status":"ok","target_id":binding_id,"tab_id":tab_id,"managed_tab_id":managed}),
        ))
    }

    async fn bind_opened_tab(
        &mut self,
        pid: u64,
        window: u64,
        marker: &str,
    ) -> Result<(String, String), Failure> {
        for _ in 0..8 {
            let state = match self.exact_window_state(pid, window).await {
                Ok(state) => state,
                Err(error) if error.code == "browser_tab_unavailable" => {
                    tokio::time::sleep(Duration::from_millis(50)).await;
                    continue;
                }
                Err(error) => return Err(error),
            };
            if let Some(target_id) = state["target_id"].as_str() {
                let mut tabs = state["tabs"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|tab| tab["url"] == marker);
                if let Some(tab_id) = tabs.next().and_then(|tab| tab["tab_id"].as_str())
                    && tabs.next().is_none()
                {
                    return Ok((target_id.to_owned(), tab_id.to_owned()));
                }
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        Err(failure(
            "Cua Driver could not bind the new tab to the selected window",
        ))
    }

    async fn exact_window_state(&mut self, pid: u64, window: u64) -> Outcome {
        let answer = self.rpc("tools/call", json!({"name":"get_browser_state","arguments":{
            "session":self.generation,"pid":pid,"window_id":window,"snapshot_format":"semantic_v2"
        }})).await?;
        let state = &answer["structuredContent"];
        if answer["isError"] != true
            && state["status"] == "ok"
            && state["mode"] == "bind"
            && state["target_id"].is_string()
            && state["binding_quality"] == "exact"
            && state["endpoint_access_class"] == self.profile_class()
            && state["mutation_allowed"] == true
        {
            Ok(state.clone())
        } else {
            Err(failure(
                "Cua Driver could not verify the exact approved browser window",
            ))
        }
    }
}

impl TabSocket {
    async fn connect(browser: BrowserProcess, profile: &Path) -> Result<Self, Failure> {
        let file = profile.join("DevToolsActivePort");
        let metadata = tokio::fs::symlink_metadata(&file)
            .await
            .map_err(|_| failure("DevTools endpoint is not available"))?;
        if !metadata.is_file() || metadata.len() > 1024 {
            return Err(failure("Invalid Chromium tab endpoint"));
        }
        let mut endpoint = String::new();
        tokio::fs::File::open(file)
            .await
            .map_err(|_| failure("Cannot open the Chromium tab endpoint"))?
            .take(1025)
            .read_to_string(&mut endpoint)
            .await
            .map_err(|_| failure("Cannot read the Chromium tab endpoint"))?;
        if endpoint.len() > 1024 {
            return Err(failure("Invalid Chromium tab endpoint"));
        }
        let mut lines = endpoint.lines();
        let port = lines
            .next()
            .and_then(|line| line.parse::<u16>().ok())
            .filter(|port| *port > 0)
            .ok_or_else(|| failure("Invalid DevTools port"))?;
        let path = lines
            .next()
            .and_then(|line| line.strip_prefix("/devtools/browser/"))
            .filter(|id| {
                !id.is_empty()
                    && id.len() < 128
                    && id
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
            })
            .ok_or_else(|| failure("Invalid Chromium WebSocket path"))?;
        let listen = format!("127.0.0.1:{port}");
        let output = tokio::process::Command::new("/usr/sbin/lsof")
            .args([
                "-nP",
                "-a",
                "-p",
                &browser.pid.to_string(),
                &format!("-iTCP:{port}"),
                "-sTCP:LISTEN",
                "-Fn",
            ])
            .kill_on_drop(true)
            .output()
            .await
            .map_err(|_| failure("Cannot verify the DevTools socket owner"))?;
        if !output.status.success()
            || BrowserProcess::read(browser.pid) != Some(browser)
            || !String::from_utf8_lossy(&output.stdout)
                .lines()
                .any(|line| line.strip_prefix('n') == Some(&listen))
        {
            return Err(failure(
                "Cannot prove DevTools belongs to the prepared Chromium process",
            ));
        }
        let url = format!("ws://{listen}/devtools/browser/{path}");
        let config = tokio_tungstenite::tungstenite::protocol::WebSocketConfig::default()
            .max_message_size(Some(1024 * 1024))
            .max_frame_size(Some(1024 * 1024));
        let (wire, _) = tokio_tungstenite::connect_async_with_config(url, Some(config), false)
            .await
            .map_err(|_| failure("Cannot connect to the prepared Chromium tab service"))?;
        Ok(Self { wire, id: 0 })
    }

    async fn rpc(&mut self, method: &'static str, params: Value) -> Outcome {
        let interrupted = match method {
            "Target.createTarget" | "Target.closeTarget" => outcome_unknown,
            _ => failure,
        };
        self.id += 1;
        let request = json!({"id":self.id,"method":method,"params":params});
        self.wire
            .send(Message::Text(request.to_string().into()))
            .await
            .map_err(|_| interrupted("Chromium tab command could not be sent"))?;
        while let Some(message) = self.wire.next().await {
            let message =
                message.map_err(|_| interrupted("Chromium tab response was interrupted"))?;
            if let Message::Text(data) = message {
                let response: Value = serde_json::from_str(&data)
                    .map_err(|_| interrupted("Invalid Chromium tab response"))?;
                if response["id"] == self.id {
                    return match response.get("result") {
                        Some(result) => Ok(result.clone()),
                        None if response["error"].is_object() => {
                            Err(failure("Chromium refused the tab command"))
                        }
                        None => Err(interrupted("Chromium did not return a tab result")),
                    };
                }
            }
        }
        Err(interrupted("Chromium tab service closed"))
    }

    async fn pages(&mut self) -> Result<Vec<Page>, Failure> {
        let answer = self.rpc("Target.getTargets", json!({})).await?;
        let infos = answer["targetInfos"]
            .as_array()
            .ok_or_else(|| failure("Chromium did not return the tab inventory"))?;
        let pages: Option<Vec<_>> = infos
            .iter()
            .filter(|target| target["type"] == "page")
            .map(|target| {
                Some(Page {
                    id: target["targetId"].as_str()?.to_owned(),
                    url: target["url"].as_str()?.to_owned(),
                })
            })
            .collect();
        let pages =
            pages.ok_or_else(|| failure("Chromium returned an incomplete tab inventory"))?;
        if pages.len() > 64 {
            return Err(failure(
                "The isolated browser has too many tabs to verify its window",
            ));
        }
        Ok(pages)
    }

    async fn single_window(&mut self, pages: &[Page]) -> Result<u64, Failure> {
        let first = pages
            .first()
            .ok_or_else(|| failure("The browser window has no live page"))?;
        let window = self.window(&first.id).await?;
        for page in &pages[1..] {
            if self.window(&page.id).await? != window {
                return Err(failure("Tab lifecycle requires a single Chromium window"));
            }
        }
        Ok(window)
    }

    async fn window(&mut self, target: &str) -> Result<u64, Failure> {
        self.rpc("Browser.getWindowForTarget", json!({"targetId":target}))
            .await?["windowId"]
            .as_u64()
            .ok_or_else(|| failure("Chromium did not identify the tab's window"))
    }

    async fn close(&mut self, target: &str) -> Result<(), Failure> {
        if self
            .rpc("Target.closeTarget", json!({"targetId":target}))
            .await?["success"]
            .as_bool()
            .ok_or_else(|| outcome_unknown("Chromium returned no close confirmation"))?
        {
            return Ok(());
        }
        Err(failure("Chromium did not confirm closing the tab"))
    }
}

fn failure(message: &str) -> Failure {
    Failure::new("browser_tab_unavailable", message)
}

fn outcome_unknown(message: &str) -> Failure {
    Failure::new("outcome_unknown", message)
}

fn reply(value: Value) -> Value {
    json!({"structuredContent":value})
}
