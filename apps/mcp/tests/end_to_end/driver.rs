//! Verifies the installed driver contract and UI effects over the real RVP/MCP path.
use super::*;
use tokio::io::AsyncReadExt;

type Output = tokio::io::Lines<BufReader<tokio::process::ChildStdout>>;

struct Session<'a> {
    input: &'a mut tokio::process::ChildStdin,
    output: &'a mut Output,
    id: &'a str,
    sequence: u64,
    generation: Value,
}

impl Session<'_> {
    async fn command(&mut self, command: Value) -> Value {
        self.sequence += 1;
        call(self.input, self.output, self.sequence, "computer", json!({
            "session_id": self.id, "operation_id": format!("cua-{}", self.sequence), "command": command
        })).await
    }

    async fn observe(&mut self, command: Value) -> Value {
        self.sequence += 1;
        call(self.input, self.output, self.sequence, "removent_observe", json!({
            "session_id": self.id, "operation_id": format!("obs-{}", self.sequence), "command": command
        })).await
    }

    async fn driver(&mut self, tool: &str, arguments: Value) -> Value {
        self.command(json!({"action":"driver","generation":self.generation,"tool":tool,"arguments":arguments})).await
    }
}

fn success(reply: &Value) -> &Value {
    assert_ne!(reply["isError"], true, "{}", reply["structuredContent"]);
    &reply["structuredContent"]
}

pub(super) async fn exercise_existing(
    input: &mut tokio::process::ChildStdin,
    output: &mut Output,
    id: &str,
    pid: u64,
    window: u64,
) {
    let mut session = Session {
        input,
        output,
        id,
        sequence: 350,
        generation: Value::Null,
    };
    for _ in 0..100 {
        let status = session.command(json!({"action":"control_status"})).await;
        let status = success(&status);
        assert_ne!(
            status["local_input_monitor"]["state"], "unavailable",
            "{status}"
        );
        assert_eq!(status["mode"], "automation", "{status}");
        if status["local_input_monitor"]["state"] == "ready" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let discover = session.command(json!({"action":"driver_tools"})).await;
    let tools = success(&discover);
    assert_eq!(tools["browser"]["existing_profile_enabled"], true);
    session.generation = tools["generation"].clone();
    let prep = session
        .driver(
            "browser_prepare",
            json!({"pid":pid,"window_id":window,"allow_foreground":true}),
        )
        .await;
    let prep = &success(&prep)["result"];
    assert_eq!(prep["attachment"]["kind"], "existing_profile");
    assert_eq!(prep["prepared_pid"], pid);
    let wrong = session
        .driver("get_browser_state", json!({"pid":pid,"window_id":window+1}))
        .await;
    assert_eq!(
        wrong["structuredContent"]["error"]["code"],
        "browser_target_unbound"
    );
    let bound = session
        .driver("get_browser_state", json!({"pid":pid,"window_id":window}))
        .await;
    let state = &success(&bound)["result"];
    assert_eq!(state["endpoint_access_class"], "existing_profile_approved");
    assert_eq!(state["mutation_allowed"], true);
    let tab_urls = |state: &Value| {
        state["tabs"]
            .as_array()
            .unwrap()
            .iter()
            .map(|tab| tab["url"].clone())
            .collect::<Vec<_>>()
    };
    let original_tabs = tab_urls(state);
    assert!(!original_tabs.is_empty());
    let opened = session
        .driver("browser_open_tab", json!({"target_id":state["target_id"]}))
        .await;
    let opened = &success(&opened)["result"];
    let closed = session
        .driver(
            "browser_close_tab",
            json!({"target_id":opened["target_id"],"managed_tab_id":opened["managed_tab_id"]}),
        )
        .await;
    assert_eq!(success(&closed)["result"]["status"], "ok");
    let after = session
        .driver("get_browser_state", json!({"pid":pid,"window_id":window}))
        .await;
    assert_eq!(tab_urls(&success(&after)["result"]), original_tabs);
    let closed = session
        .command(json!({"action":"driver_close","generation":session.generation}))
        .await;
    assert_eq!(success(&closed)["status"], "closed");
    assert!(
        std::process::Command::new("ps")
            .args(["-p", &pid.to_string()])
            .output()
            .unwrap()
            .status
            .success()
    );
}

pub(super) async fn exercise(
    input: &mut tokio::process::ChildStdin,
    output: &mut Output,
    id: &str,
    executor: Executor,
) {
    let receiver = native::Receiver::start().await;
    let mut session = Session {
        input,
        output,
        id,
        sequence: 200,
        generation: Value::Null,
    };
    for _ in 0..100 {
        let status = session.command(json!({"action":"control_status"})).await;
        let status = success(&status);
        assert_ne!(
            status["local_input_monitor"]["state"], "unavailable",
            "{status}"
        );
        assert_eq!(status["mode"], "automation", "{status}");
        if status["local_input_monitor"]["state"] == "ready" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    let started = std::time::Instant::now();
    let discovery = session.command(json!({"action":"driver_tools"})).await;
    let discovery = success(&discovery);
    let start_elapsed = started.elapsed();
    session.generation = discovery["generation"].clone();
    let denied = session
        .driver("browser_prepare", json!({"pid":1,"window_id":1}))
        .await;
    assert_eq!(
        denied["structuredContent"]["error"]["code"],
        "permission_denied"
    );
    let tools = discovery["tools"].as_array().unwrap();
    for name in [
        "list_windows",
        "get_window_state",
        "set_value",
        "click",
        "browser_prepare",
        "browser_navigate",
    ] {
        assert!(
            tools.iter().any(|tool| tool["name"] == name),
            "{name} missing"
        );
    }

    let window_elapsed = {
        let pid = receiver.pid();
        let windows = session.driver("list_windows", json!({"pid":pid})).await;
        let window_id = receiver.window_id();
        let windows = success(&windows)["result"]["windows"].as_array().unwrap();
        assert!(
            windows
                .iter()
                .any(|window| window["window_id"] == window_id),
            "Fixture window unavailable"
        );
        let state_args = json!({
            "pid":pid,"window_id":window_id,"include_screenshot":true,"tree_format":"elements"
        });
        let started = std::time::Instant::now();
        let snapshot = loop {
            let observation = session.driver("get_window_state", state_args.clone()).await;
            let elements = success(&observation)["result"]["elements"]
                .as_array()
                .unwrap();
            if elements.iter().any(|node| node["value"] == "fixture") {
                break observation;
            }
            assert!(
                started.elapsed() < Duration::from_secs(3),
                "The fixture AX tree has no field: {elements:?}"
            );
            tokio::time::sleep(Duration::from_millis(80)).await;
        };
        let window_elapsed = started.elapsed();
        assert!(
            snapshot["content"]
                .as_array()
                .unwrap()
                .iter()
                .any(|content| {
                    content["type"] == "image" && content["mimeType"] == "image/png"
                }),
            "Window screenshot missing"
        );
        let elements = success(&snapshot)["result"]["elements"].as_array().unwrap();
        assert!(
            !success(&snapshot)["result"]
                .to_string()
                .contains("qa-native-protected-value")
        );
        let field = elements
            .iter()
            .find(|node| node["value"] == "fixture")
            .expect("Fixture field");
        let token = &field["element_token"];
        let value = session
            .driver(
                "set_value",
                json!({
                    "pid":pid,"window_id":window_id,"element_token":token,"value":"Cua Driver 中文"
                }),
            )
            .await;
        success(&value);
        receiver.expect_ui("text", json!("Cua Driver 中文")).await;
        let tree = session
        .driver(
            "get_window_state",
            json!({
                "pid":pid,"window_id":window_id,"include_screenshot":false,"tree_format":"elements"
            }),
        )
        .await;
        let button = success(&tree)["result"]["elements"]
            .as_array()
            .unwrap()
            .iter()
            .find(|node| node["role"] == "AXButton" && node["label"] == "Apply")
            .expect("Fixture button")["element_token"]
            .clone();
        let click = session
            .driver(
                "click",
                json!({"pid":pid,"window_id":window_id,"element_token":button}),
            )
            .await;
        success(&click);
        receiver.expect_ui("count", json!(1)).await;

        let capture = &success(&snapshot)["result"]["capture_id"];
        let stale = session
            .driver(
                "click",
                json!({
                    "pid":pid,"window_id":window_id,"capture_id":capture,"x":30,"y":120
                }),
            )
            .await;
        assert_eq!(
            stale["structuredContent"]["error"]["code"],
            "stale_observation"
        );
        let fresh = session.driver("get_window_state", state_args).await;
        let window_state = &success(&fresh)["result"];
        let frame = &window_state["elements"]
            .as_array()
            .unwrap()
            .iter()
            .find(|node| node["role"] == "AXButton" && node["label"] == "Apply")
            .unwrap()["screenshot_frame"];
        let x = frame["x"].as_f64().unwrap() + frame["w"].as_f64().unwrap() / 2.0;
        let y = frame["y"].as_f64().unwrap() + frame["h"].as_f64().unwrap() / 2.0;
        let click = session
        .driver(
            "click",
            json!({
                "pid":pid,"window_id":window_id,"capture_id":window_state["capture_id"],"x":x,"y":y
            }),
        )
        .await;
        success(&click);
        receiver.expect_ui("count", json!(2)).await;
        let key = session
            .driver(
                "press_key",
                json!({"pid":pid,"window_id":window_id,"key":"End"}),
            )
            .await;
        success(&key);
        receiver.expect_key_up(119).await;
        let fresh = session
            .driver(
                "get_window_state",
                json!({"pid":pid,"window_id":window_id,"include_screenshot":true}),
            )
            .await;
        let capture = &success(&fresh)["result"]["capture_id"];
        receiver.resize_window().await;
        let stale = session.driver("scroll", json!({
        "pid":pid,"window_id":window_id,"capture_id":capture,"x":30,"y":120,"direction":"down"
    })).await;
        assert_eq!(
            stale["structuredContent"]["error"]["code"],
            "stale_observation"
        );
        window_elapsed
    };

    let web = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/", web.local_addr().unwrap());
    let server = tokio::spawn(async move {
        loop {
            let (mut connection, _) = web.accept().await.unwrap();
            let mut request = [0; 4096];
            let n = connection.read(&mut request).await.unwrap();
            let uri = std::str::from_utf8(&request[..n]).unwrap_or_default();
            let body = if uri.starts_with("GET /done?value=removent ") {
                "<title>Saved</title><h1>Saved by Removent</h1>"
            } else {
                "<title>Removent fixture</title><form action='/done'><label for='entry'>Name</label><input id='entry' name='value'><button>Continue</button></form><label for='secret'>Protected</label><input id='secret' type='password' value='qa-browser-protected-value'>"
            };
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = connection.write_all(response.as_bytes()).await;
        }
    });
    let started = std::time::Instant::now();
    let prepare = session.driver("browser_prepare", json!({})).await;
    let prepare_elapsed = started.elapsed();
    let pid = success(&prepare)["prepared_pid"]
        .as_u64()
        .expect("isolated browser PID");
    let windows = session.driver("list_windows", json!({"pid":pid})).await;
    let windows = success(&windows)["result"]["windows"].as_array().unwrap();
    let mut binding = Value::Null;
    for window in windows {
        let reply = session
            .driver(
                "get_browser_state",
                json!({"pid":pid,"window_id":window["window_id"]}),
            )
            .await;
        let state = &reply["structuredContent"]["result"];
        if state["binding_quality"] == "exact" {
            binding = state.clone();
            break;
        }
    }
    assert_eq!(
        binding["mutation_allowed"], true,
        "Exact browser bind failed"
    );
    let target = &binding["target_id"];
    let tab = &binding["tabs"][0]["tab_id"];
    let navigate = session
        .driver(
            "browser_navigate",
            json!({"target_id":target,"tab_id":tab,"url":url}),
        )
        .await;
    success(&navigate);
    let started = std::time::Instant::now();
    let page = session
        .driver(
            "get_browser_state",
            json!({"target_id":target,"tab_id":tab,"include_screenshot":true}),
        )
        .await;
    let page_elapsed = started.elapsed();
    let state = &success(&page)["result"];
    assert!(!state.to_string().contains("qa-browser-protected-value"));
    assert!(
        page["content"]
            .as_array()
            .unwrap()
            .iter()
            .any(|content| content["type"] == "image")
    );
    let field = find_ref(state, "textbox", "Name")
        .unwrap_or_else(|| panic!("Fixture input absent: {state}"));
    let invalid = session
        .driver(
            "browser_type",
            json!({"target_id":target,"tab_id":tab,"ref":field,"text":true}),
        )
        .await;
    assert_eq!(
        invalid["structuredContent"]["error"]["code"],
        "invalid_argument"
    );
    let typed = session
        .driver(
            "browser_type",
            json!({"target_id":target,"tab_id":tab,"ref":field,"text":"removent"}),
        )
        .await;
    success(&typed);
    let page = session
        .driver(
            "get_browser_state",
            json!({"target_id":target,"tab_id":tab}),
        )
        .await;
    let state = &success(&page)["result"];
    let button = find_ref(state, "button", "Continue")
        .unwrap_or_else(|| panic!("Fixture button absent: {state}"));
    let clicked = session
        .driver(
            "browser_click",
            json!({"target_id":target,"tab_id":tab,"ref":button,"input_route":"dom_event"}),
        )
        .await;
    success(&clicked);
    let mut saved = false;
    for _ in 0..20 {
        let observed = session
            .driver(
                "get_browser_state",
                json!({"target_id":target,"tab_id":tab}),
            )
            .await;
        if success(&observed)["result"]
            .to_string()
            .contains("Saved by Removent")
        {
            saved = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(
        saved,
        "Fixture did not receive the expected form submission"
    );
    let stale = session
        .driver(
            "browser_click",
            json!({"target_id":target,"tab_id":tab,"ref":button,"input_route":"dom_event"}),
        )
        .await;
    assert_eq!(
        stale["structuredContent"]["error"]["code"], "stale_reference",
        "Old document ref was accepted"
    );
    let opened = session
        .driver("browser_open_tab", json!({"target_id":target}))
        .await;
    let opened = &success(&opened)["result"];
    let new_target = &opened["target_id"];
    let new_tab = &opened["tab_id"];
    assert_ne!(new_tab, tab);
    let new_page = session
        .driver(
            "browser_navigate",
            json!({"target_id":new_target,"tab_id":new_tab,"url":url}),
        )
        .await;
    success(&new_page);
    let new_page = session
        .driver(
            "get_browser_state",
            json!({"target_id":new_target,"tab_id":new_tab}),
        )
        .await;
    assert!(find_ref(&success(&new_page)["result"], "textbox", "Name").is_some());
    let closed = session
        .driver(
            "browser_close_tab",
            json!({"target_id":new_target,"managed_tab_id":opened["managed_tab_id"]}),
        )
        .await;
    let closed = &success(&closed)["result"];
    assert_eq!(closed["status"], "ok");
    let closed = session
        .driver(
            "browser_close_tab",
            json!({"target_id":closed["target_id"],"managed_tab_id":opened["managed_tab_id"]}),
        )
        .await;
    assert_eq!(
        closed["structuredContent"]["error"]["code"],
        "browser_tab_unavailable"
    );
    server.abort();

    // Restart a browser that exited on its own, using the same driver session.
    assert!(
        std::process::Command::new("kill")
            .args(["-TERM", &pid.to_string()])
            .status()
            .unwrap()
            .success()
    );
    wait_until_process_exits(pid, "external termination").await;
    let caps = success(&session.observe(json!({"action":"capabilities"})).await).clone();
    assert_eq!(caps["browser"]["state"], "setup_required");
    let rejected_mutation = session
        .observe(json!({"action":"type_text","text":"nope"}))
        .await;
    assert_eq!(rejected_mutation["isError"], true);
    let reopened = session.driver("browser_prepare", json!({})).await;
    let pid = success(&reopened)["prepared_pid"].as_u64().unwrap();
    drop(executor.manual_input(false).await.unwrap());
    // Human takeover pauses automation and invalidates observation tokens,
    // without terminating Cua Driver or the user-observable browser.
    tokio::time::sleep(Duration::from_millis(120)).await;
    let status = session.observe(json!({"action":"control_status"})).await;
    let revision = &success(&status)["revision"];
    tokio::time::sleep(Duration::from_millis(520)).await;
    success(
        &session
            .command(json!({"action":"resume_control","revision":revision}))
            .await,
    );
    let survived = session.observe(json!({"action":"driver","generation":session.generation,"tool":"list_windows","arguments":{}})).await;
    assert_ne!(
        survived["isError"], true,
        "Cua Driver should survive takeover: {survived}"
    );
    let prepared = session.driver("browser_prepare", json!({})).await;
    assert_eq!(
        prepared["structuredContent"]["error"]["code"],
        "browser_already_prepared"
    );
    let win_list = session.driver("list_windows", json!({"pid":pid})).await;
    let first_win = success(&win_list)
        .get("result")
        .and_then(|r| r["windows"].as_array())
        .and_then(|w| w.first())
        .and_then(|w| w["window_id"].as_u64())
        .unwrap_or(1);
    let verified = session
        .observe(json!({
            "action":"driver",
            "generation":session.generation,
            "tool":"verify_state",
            "arguments":{
                "pid":pid,
                "window_id":first_win,
                "timeout_ms":500,
                "stable_samples":1,
                "expect":[{"window":{"exists":true}}]
            }
        }))
        .await;
    assert_ne!(verified["isError"], true, "{verified}");
    let permissions = session.driver("check_permissions", json!({})).await;
    let sidecar = success(&permissions)["result"]["source"]["pid"]
        .as_u64()
        .unwrap();
    assert!(
        std::process::Command::new("kill")
            .args(["-KILL", &sidecar.to_string()])
            .status()
            .unwrap()
            .success()
    );
    // The real Chromium process has a separate group. The host must clean
    // it up on the idle path without relying on a later client command.
    wait_until_process_exits(pid, "idle driver crash").await;
    let refreshed = session.command(json!({"action":"driver_tools"})).await;
    assert_ne!(success(&refreshed)["generation"], session.generation);
    eprintln!(
        "Cua Driver MCP timings (one loopback run): discovery {start_elapsed:?}, window tree+image {window_elapsed:?}, isolated launch {prepare_elapsed:?}, browser state+image {page_elapsed:?}"
    );
}

async fn wait_until_process_exits(pid: u64, path: &str) {
    tokio::time::timeout(Duration::from_secs(4), async {
        loop {
            let state = std::process::Command::new("ps")
                .args(["-o", "stat=", "-p", &pid.to_string()])
                .output()
                .unwrap();
            if !state.status.success()
                || String::from_utf8_lossy(&state.stdout)
                    .trim_start()
                    .starts_with('Z')
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("Isolated Chromium remained alive after {path}"));
}

fn find_ref<'a>(value: &'a Value, role: &str, name: &str) -> Option<&'a str> {
    if value["role"] == role && value["name"] == name {
        return value["ref"].as_str();
    }
    match value {
        Value::Object(object) => object
            .values()
            .find_map(|value| find_ref(value, role, name)),
        Value::Array(array) => array.iter().find_map(|value| find_ref(value, role, name)),
        _ => None,
    }
}
