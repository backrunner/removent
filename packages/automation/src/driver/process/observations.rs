use super::*;
use std::time::Instant;

pub(super) struct WindowObservation {
    pid: u64,
    window_id: u64,
    snapshot: Option<String>,
    capture: Option<WindowCapture>,
    captured_at: Instant,
    bounds: Option<[f64; 4]>,
}

struct WindowCapture {
    id: String,
    width: u64,
    height: u64,
}

pub(super) struct PageReferences {
    pub(super) tab: String,
    pub(super) refs: HashSet<String>,
    pub(super) continuation: Option<String>,
}

impl Process {
    pub(in super::super) fn remember_window(&mut self, state: &Value, has_image: bool) {
        self.window = (|| {
            let capture = (|| {
                if !has_image || state["screenshot_frame_valid"] != true {
                    return None;
                }
                Some(WindowCapture {
                    id: state["capture_id"].as_str()?.to_owned(),
                    width: state["screenshot_width"].as_u64()?,
                    height: state["screenshot_height"].as_u64()?,
                })
            })();
            Some(WindowObservation {
                pid: state["pid"].as_u64()?,
                window_id: state["window_id"].as_u64()?,
                snapshot: state["snapshot_id"].as_str().map(str::to_owned),
                capture,
                captured_at: Instant::now(),
                bounds: bounds(&state["window_bounds"]),
            })
        })();
    }

    pub(in super::super) fn forget_window(&mut self) {
        self.window = None;
    }

    fn window_observation(&self, args: &Map<String, Value>) -> Option<&WindowObservation> {
        self.window.as_ref().filter(|window| {
            args.get("pid").and_then(Value::as_u64) == Some(window.pid)
                && args.get("window_id").and_then(Value::as_u64) == Some(window.window_id)
                && window.captured_at.elapsed() < Duration::from_secs(60)
        })
    }

    pub(super) fn matches_element_token(&self, args: &Map<String, Value>, token: &str) -> bool {
        token.split_once(':').is_some_and(|(snapshot, _)| {
            self.window_observation(args)
                .and_then(|window| window.snapshot.as_deref())
                == Some(snapshot)
        })
    }

    pub(in super::super) fn capture_geometry(
        &self,
        args: &Map<String, Value>,
    ) -> Result<Option<WindowGeometry>, Failure> {
        if !args.contains_key("capture_id") {
            return Ok(None);
        }
        let geometry = self
            .window_observation(args)
            .and_then(|window| {
                Some(WindowGeometry {
                    pid: window.pid,
                    window_id: window.window_id,
                    bounds: window.bounds?,
                })
            })
            .ok_or_else(|| {
                Failure::new(
                    "stale_observation",
                    "Read the window again to establish screenshot geometry",
                )
            })?;
        Ok(Some(geometry))
    }

    pub(super) fn check_window_capture(
        &self,
        tool: DriverTool,
        args: &Map<String, Value>,
        id: &str,
    ) -> Result<(), Failure> {
        let capture = self
            .window_observation(args)
            .and_then(|window| window.capture.as_ref())
            .filter(|capture| capture.id == id)
            .ok_or_else(|| {
                Failure::new(
                    "stale_observation",
                    "Capture the exact window again before sending coordinates",
                )
            })?;
        for pair in tool.window_coordinate_fields().as_chunks::<2>().0 {
            if args[pair[0]].as_f64().unwrap_or(f64::INFINITY) >= capture.width as f64
                || args[pair[1]].as_f64().unwrap_or(f64::INFINITY) >= capture.height as f64
            {
                return Err(Failure::new(
                    "invalid_argument",
                    "Point is outside the window screenshot",
                ));
            }
        }
        Ok(())
    }

    pub(in super::super) fn forget_page(&mut self) {
        self.page = None;
    }

    pub(in super::super) fn remember_page(&mut self, state: &Value) {
        let Some(tab) = state["tab_id"].as_str() else {
            return;
        };
        let refs = ["refs", "content_refs"]
            .into_iter()
            .flat_map(|key| state[key].as_array().into_iter().flatten())
            .filter_map(|node| node["ref"].as_str().map(str::to_owned))
            .collect();
        self.page = Some(PageReferences {
            tab: tab.to_owned(),
            refs,
            continuation: state["snapshot"]["continuation"]
                .as_str()
                .map(str::to_owned),
        });
    }
}

pub(super) fn bounds(value: &Value) -> Option<[f64; 4]> {
    Some([
        value["x"].as_f64()?,
        value["y"].as_f64()?,
        value["width"].as_f64()?,
        value["height"].as_f64()?,
    ])
}
