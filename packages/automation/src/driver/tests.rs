use super::*;
use std::io::{Read, Write};

struct Harness {
    driver: Driver,
    generation: String,
    cancel: CancellationToken,
}

impl Harness {
    fn new(existing: bool) -> Self {
        let path = std::env::var_os("REMOVENT_TEST_CUA_DRIVER").expect("temporary Cua Driver path");
        let cancel = CancellationToken::new();
        let mut driver = Driver::new(path.into(), true, existing);
        let tools = driver.tools(&cancel).unwrap();
        let set_value = tools["tools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|tool| tool["name"] == "set_value")
            .unwrap();
        for field in ["pid", "window_id", "element_token", "value"] {
            assert!(
                set_value["input_schema"]["required"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|key| key == field),
                "set_value schema omitted {field}"
            );
        }
        Self {
            driver,
            generation: tools["generation"].as_str().unwrap().into(),
            cancel,
        }
    }

    fn call(&mut self, tool: DriverTool, args: Value) -> Value {
        let result = self
            .driver
            .execute(
                &self.generation,
                tool,
                args.as_object().unwrap(),
                &self.cancel,
            )
            .unwrap();
        assert_ne!(result["driver_error"], true, "{}", result["result"]);
        result["result"].clone()
    }

    fn bind_isolated(&mut self, pid: u64) -> (u64, Value) {
        let windows = self.call(DriverTool::ListWindows, json!({"pid":pid}));
        for window in windows["windows"].as_array().unwrap() {
            let id = window["window_id"].as_u64().unwrap();
            let state = self
                .driver
                .execute(
                    &self.generation,
                    DriverTool::GetBrowserState,
                    json!({"pid":pid,"window_id":id}).as_object().unwrap(),
                    &self.cancel,
                )
                .unwrap();
            if state["result"]["binding_quality"] == "exact" {
                return (id, state["result"].clone());
            }
        }
        panic!("No exact Chromium window for the owned profile");
    }
}

#[test]
#[ignore = "launches a temporary isolated Chromium profile using REMOVENT_TEST_CUA_DRIVER"]
fn isolated_chromium_tabs_are_opened_bound_and_closed() {
    let mut h = Harness::new(false);
    let prepared = h.call(DriverTool::BrowserPrepare, json!({}));
    let pid = prepared["prepared_pid"].as_u64().unwrap();
    let (window, binding) = h.bind_isolated(pid);
    let wrong_window = json!({"pid":pid,"window_id":i32::MAX});
    let invalid = h.driver.execute(
        &h.generation,
        DriverTool::GetBrowserState,
        wrong_window.as_object().unwrap(),
        &h.cancel,
    );
    assert!(!invalid.is_ok_and(|reply| reply["result"]["binding_quality"] == "exact"));
    let old_target = json!({"target_id":binding["target_id"]});
    assert_eq!(
        h.driver
            .execute(
                &h.generation,
                DriverTool::BrowserOpenTab,
                old_target.as_object().unwrap(),
                &h.cancel
            )
            .unwrap_err()
            .code,
        "browser_target_unbound"
    );
    let (_, binding) = h.bind_isolated(pid);
    let wrong_pid = json!({"pid":pid + 1,"window_id":window});
    assert_eq!(
        h.driver
            .execute(
                &h.generation,
                DriverTool::GetBrowserState,
                wrong_pid.as_object().unwrap(),
                &h.cancel
            )
            .unwrap_err()
            .code,
        "browser_target_unbound"
    );
    assert_eq!(
        h.driver
            .execute(
                &h.generation,
                DriverTool::GetBrowserState,
                json!({"target_id":binding["target_id"],"tab_id":binding["tabs"][0]["tab_id"]})
                    .as_object()
                    .unwrap(),
                &h.cancel
            )
            .unwrap_err()
            .code,
        "browser_target_unbound"
    );
    let (_, binding) = h.bind_isolated(pid);
    let original_tabs = binding["tabs"].as_array().unwrap().len();
    let opened = h.call(
        DriverTool::BrowserOpenTab,
        json!({"target_id":binding["target_id"]}),
    );
    assert_ne!(opened["tab_id"], binding["tabs"][0]["tab_id"]);
    let page = h.call(
        DriverTool::GetBrowserState,
        json!({"target_id":opened["target_id"],"tab_id":opened["tab_id"]}),
    );
    assert_eq!(page["mode"], "snapshot");
    exercise_browser_form(&mut h, &opened["target_id"], &opened["tab_id"]);
    let close = h.call(
        DriverTool::BrowserCloseTab,
        json!({
            "target_id":opened["target_id"],"managed_tab_id":opened["managed_tab_id"]
        }),
    );
    assert_eq!(close["status"], "ok");
    assert_eq!(close["tabs"].as_array().unwrap().len(), original_tabs);
    assert_ne!(close["tabs"][0]["tab_id"], opened["tab_id"]);
    let rebound = h.call(
        DriverTool::GetBrowserState,
        json!({"pid":pid,"window_id":window}),
    );
    assert_eq!(rebound["tabs"].as_array().unwrap().len(), original_tabs);
}

fn exercise_browser_form(harness: &mut Harness, target: &Value, tab: &Value) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let url = format!("http://{}/", listener.local_addr().unwrap());
    let stop = CancellationToken::new();
    let _stop_on_drop = stop.clone().drop_guard();
    let server = std::thread::spawn(move || {
        while !stop.is_cancelled() {
            let mut stream = match listener.accept() {
                Ok((stream, _)) => stream,
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(5));
                    continue;
                }
                Err(error) => panic!("fixture accept failed: {error}"),
            };
            stream.set_nonblocking(false).unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            let mut request = [0; 4096];
            let Ok(length) = stream.read(&mut request) else {
                continue;
            };
            let submitted = request[..length].starts_with(b"GET /saved?name=removent ");
            let body = if submitted {
                "<title>Saved</title><h1>Removent confirmed</h1>"
            } else {
                "<title>Form</title><form action='/saved'><label>Name <input name='name'></label><button>Continue</button></form>"
            };
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            if submitted {
                return;
            }
        }
    });
    let observe = |harness: &mut Harness| {
        harness.call(
            DriverTool::GetBrowserState,
            json!({"target_id":target,"tab_id":tab}),
        )
    };
    let reference = |page: &Value, role: &str| {
        page["refs"]
            .as_array()
            .unwrap()
            .iter()
            .find(|node| node["role"] == role)
            .unwrap()["ref"]
            .clone()
    };
    harness.call(
        DriverTool::BrowserNavigate,
        json!({"target_id":target,"tab_id":tab,"url":url}),
    );
    let field = reference(&observe(harness), "textbox");
    harness.call(
        DriverTool::BrowserType,
        json!({"target_id":target,"tab_id":tab,"ref":field,"text":"removent"}),
    );
    let button = reference(&observe(harness), "button");
    harness.call(
        DriverTool::BrowserClick,
        json!({"target_id":target,"tab_id":tab,"ref":button,"input_route":"dom_event"}),
    );
    let start = std::time::Instant::now();
    loop {
        if observe(harness).to_string().contains("Removent confirmed") {
            break;
        }
        assert!(
            start.elapsed() < Duration::from_secs(3),
            "form did not submit"
        );
        std::thread::sleep(Duration::from_millis(30));
    }
    server.join().unwrap();
}

#[test]
#[ignore = "requires a separately launched temporary Chromium profile and its PID/window"]
fn existing_profile_binding_keeps_the_original_browser_running() {
    let number = |key| std::env::var(key).unwrap().parse::<u64>().unwrap();
    let pid = number("REMOVENT_TEST_BROWSER_PID");
    let window = number("REMOVENT_TEST_BROWSER_WINDOW");
    let mut denied = Harness::new(false);
    let args = json!({"pid":pid,"window_id":window,"allow_foreground":true});
    assert_eq!(
        denied
            .driver
            .execute(
                &denied.generation,
                DriverTool::BrowserPrepare,
                args.as_object().unwrap(),
                &denied.cancel,
            )
            .unwrap_err()
            .code,
        "permission_denied"
    );
    let mut h = Harness::new(true);
    let attached = h.call(DriverTool::BrowserPrepare, args);
    assert_eq!(attached["attachment"]["kind"], "existing_profile");
    let wrong_window = json!({"pid":pid,"window_id":window+1});
    assert_eq!(
        h.driver
            .execute(
                &h.generation,
                DriverTool::GetBrowserState,
                wrong_window.as_object().unwrap(),
                &h.cancel,
            )
            .unwrap_err()
            .code,
        "browser_target_unbound"
    );
    let bound = h.call(
        DriverTool::GetBrowserState,
        json!({"pid":pid,"window_id":window}),
    );
    assert_eq!(bound["binding_quality"], "exact");
    assert_eq!(bound["endpoint_access_class"], "existing_profile_approved");
    let tab = bound["tabs"][0]["tab_id"].as_str().unwrap();
    let page = h.call(
        DriverTool::GetBrowserState,
        json!({"target_id":bound["target_id"],"tab_id":tab}),
    );
    assert_eq!(page["mode"], "snapshot");
    let opened = h.call(
        DriverTool::BrowserOpenTab,
        json!({"target_id":bound["target_id"]}),
    );
    assert_ne!(opened["tab_id"], tab);
    // Rechecking preparation for the same approved window preserves the
    // ownership of tabs opened earlier in this driver generation.
    h.call(
        DriverTool::BrowserPrepare,
        json!({"pid":pid,"window_id":window,"allow_foreground":true}),
    );
    let rebound = h.call(
        DriverTool::GetBrowserState,
        json!({"pid":pid,"window_id":window}),
    );
    let unmanaged = json!({"target_id":rebound["target_id"],"managed_tab_id":tab});
    assert_eq!(
        h.driver
            .execute(
                &h.generation,
                DriverTool::BrowserCloseTab,
                unmanaged.as_object().unwrap(),
                &h.cancel,
            )
            .unwrap_err()
            .code,
        "browser_tab_unavailable"
    );
    let closed = h.call(
        DriverTool::BrowserCloseTab,
        json!({"target_id":rebound["target_id"],"managed_tab_id":opened["managed_tab_id"]}),
    );
    assert_eq!(closed["status"], "ok");
    let after = h.call(
        DriverTool::GetBrowserState,
        json!({"pid":pid,"window_id":window}),
    );
    let tab_urls = |state: &Value| {
        state["tabs"]
            .as_array()
            .unwrap()
            .iter()
            .map(|tab| tab["url"].clone())
            .collect::<Vec<_>>()
    };
    assert_eq!(tab_urls(&after), tab_urls(&bound));
    h.driver.close(&h.generation).unwrap();
    assert!(
        std::process::Command::new("/bin/ps")
            .args(["-p", &pid.to_string()])
            .output()
            .unwrap()
            .status
            .success()
    );
}
