use super::Failure;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

macro_rules! driver_tools {
    ($($variant:ident => ($wire:literal, $changes:literal, $browser:literal, [$($arg:literal),* $(,)?])),+ $(,)?) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
        pub enum DriverTool {
            $(#[serde(rename = $wire)] $variant),+
        }

        impl DriverTool {
            pub const ALL: &[Self] = &[$(Self::$variant),+];
            pub fn name(self) -> &'static str {
                match self { $(Self::$variant => $wire),+ }
            }
            pub fn mutates(self) -> bool {
                match self { $(Self::$variant => $changes),+ }
            }
            pub fn browser(self) -> bool {
                match self { $(Self::$variant => $browser),+ }
            }
            pub fn arguments(self) -> &'static [&'static str] {
                match self { $(Self::$variant => &[$($arg),*]),+ }
            }
        }
    };
}

// The wire contract deliberately admits a subset of each upstream schema.
// Target routing, launch arguments, paths, profile settings and session identity
// are owned by the host. Unknown arguments must never reach the driver.
driver_tools! {
    CheckPermissions => ("check_permissions", false, false, []),
    ListApps => ("list_apps", false, false, []),
    ListWindows => ("list_windows", false, false, ["pid", "app", "on_screen_only"]),
    GetWindowState => ("get_window_state", false, false, [
        "pid", "window_id", "include_accessibility_tree", "include_screenshot",
        "max_depth", "max_elements", "query", "since", "tree_format", "full_output",
    ]),
    VerifyState => ("verify_state", false, false, [
        "pid", "window_id", "expect", "include_screenshot", "stable_samples", "timeout_ms",
    ]),
    LaunchApp => ("launch_app", true, false, ["bundle_id"]),
    BringToFront => ("bring_to_front", true, false, ["pid", "window_id"]),
    InvokeMenu => ("invoke_menu", true, false, ["pid", "window_id", "path"]),
    Click => ("click", true, false, [
        "pid", "window_id", "element_token", "x", "y", "button", "count", "capture_id",
    ]),
    DoubleClick => ("double_click", true, false, [
        "pid", "window_id", "element_token", "x", "y", "capture_id",
    ]),
    RightClick => ("right_click", true, false, [
        "pid", "window_id", "element_token", "x", "y", "modifier", "capture_id",
    ]),
    PressKey => ("press_key", true, false, ["pid", "window_id", "key", "modifiers"]),
    Hotkey => ("hotkey", true, false, [
        "pid", "window_id", "keys", "element_token", "x", "y", "capture_id",
    ]),
    TypeText => ("type_text", true, false, ["pid", "window_id", "element_token", "x", "y", "text", "capture_id"]),
    SetValue => ("set_value", true, false, ["pid", "window_id", "element_token", "value"]),
    Scroll => ("scroll", true, false, [
        "pid", "window_id", "element_token", "x", "y", "direction", "amount", "by", "capture_id",
    ]),
    Drag => ("drag", true, false, [
        "pid", "window_id", "from_x", "from_y", "to_x", "to_y", "duration_ms", "capture_id",
    ]),
    BrowserPrepare => ("browser_prepare", true, true, ["pid", "window_id", "allow_foreground"]),
    GetBrowserState => ("get_browser_state", false, true, [
        "pid", "window_id", "target_id", "tab_id", "query", "include_screenshot",
        "continuation", "scope_ref",
    ]),
    BrowserNavigate => ("browser_navigate", true, true, ["target_id", "tab_id", "url"]),
    BrowserOpenTab => ("browser_open_tab", true, true, ["target_id"]),
    BrowserCloseTab => ("browser_close_tab", true, true, ["target_id", "managed_tab_id"]),
    BrowserClick => ("browser_click", true, true, ["target_id", "tab_id", "ref", "input_route"]),
    BrowserType => ("browser_type", true, true, ["target_id", "tab_id", "ref", "text", "replace"]),
    BrowserSelect => ("browser_select", true, true, ["target_id", "tab_id", "ref", "label", "value"]),
    BrowserPointer => ("browser_pointer", true, true, [
        "target_id", "tab_id", "ref", "action", "input_route", "destination_ref", "delta_x", "delta_y",
    ]),
    BrowserDialog => ("browser_dialog", true, true, [
        "target_id", "tab_id", "action", "dialog_id", "prompt_text",
    ]),
}

impl DriverTool {
    pub fn manages_tabs(self) -> bool {
        matches!(self, Self::BrowserOpenTab | Self::BrowserCloseTab)
    }
    pub fn window_coordinate_fields(self) -> &'static [&'static str] {
        match self {
            Self::Click
            | Self::DoubleClick
            | Self::RightClick
            | Self::Hotkey
            | Self::TypeText
            | Self::Scroll => &["x", "y"],
            Self::Drag => &["from_x", "from_y", "to_x", "to_y"],
            _ => &[],
        }
    }
    pub fn has_window_target(self) -> bool {
        matches!(
            self,
            Self::Click
                | Self::PressKey
                | Self::Hotkey
                | Self::TypeText
                | Self::Scroll
                | Self::Drag
        )
    }

    pub fn requires_window_id(self) -> bool {
        self.has_window_target()
            || matches!(
                self,
                Self::GetWindowState
                    | Self::VerifyState
                    | Self::InvokeMenu
                    | Self::DoubleClick
                    | Self::RightClick
                    | Self::SetValue
            )
    }

    pub(super) fn validate_arguments(self, args: &Map<String, Value>) -> Result<(), Failure> {
        let invalid = |message| Failure::new("invalid_argument", message);
        let serialized_len = serde_json::to_vec(args).map_or(usize::MAX, |bytes| bytes.len());
        if serialized_len > 32 * 1024
            || args
                .keys()
                .any(|key| !self.arguments().contains(&key.as_str()))
            || args.values().any(|value| match value {
                Value::Bool(_) | Value::Number(_) => false,
                Value::String(text) => text.len() > 16 * 1024,
                Value::Array(list) if matches!(self, Self::PressKey | Self::RightClick) => {
                    list.len() > 4
                        || list
                            .iter()
                            .any(|value| value.as_str().is_none_or(|text| text.len() > 24))
                }
                Value::Array(list) if self == Self::Hotkey => {
                    !(2..=5).contains(&list.len())
                        || list.iter().any(|value| {
                            value
                                .as_str()
                                .is_none_or(|text| text.is_empty() || text.len() > 24)
                        })
                }
                Value::Array(list) if self == Self::InvokeMenu => {
                    !(1..=16).contains(&list.len())
                        || list.iter().any(|value| {
                            value
                                .as_str()
                                .is_none_or(|text| text.is_empty() || text.len() > 200)
                        })
                }
                Value::Array(list) if self == Self::VerifyState => {
                    !(1..=8).contains(&list.len()) || list.iter().any(|item| !item.is_object())
                }
                _ => true,
            })
        {
            return Err(invalid(
                "Arguments exceed the allowed Cua Driver tool contract",
            ));
        }
        if self == Self::BringToFront {
            if args
                .get("pid")
                .and_then(Value::as_u64)
                .is_none_or(|n| n == 0 || n > i32::MAX as u64)
                || args
                    .get("window_id")
                    .is_some_and(|v| v.as_u64().is_none_or(|n| n == 0 || n > i32::MAX as u64))
            {
                return Err(invalid("Supply a valid pid from list_windows"));
            }
        } else if self.requires_window_id()
            || (self == Self::BrowserPrepare
                && (args.contains_key("pid") || args.contains_key("window_id")))
        {
            for field in ["pid", "window_id"] {
                if args
                    .get(field)
                    .and_then(Value::as_u64)
                    .is_none_or(|n| n == 0 || n > i32::MAX as u64)
                {
                    return Err(invalid(
                        "Supply the exact pid and window_id from list_windows",
                    ));
                }
            }
        }
        if self == Self::BrowserPrepare
            && args
                .get("allow_foreground")
                .is_some_and(|value| !value.is_boolean() || !args.contains_key("pid"))
        {
            return Err(invalid(
                "allow_foreground is available when attaching an exact existing browser window",
            ));
        }
        if self == Self::VerifyState
            && (args
                .get("expect")
                .and_then(Value::as_array)
                .is_none_or(Vec::is_empty)
                || args
                    .get("stable_samples")
                    .is_some_and(|v| v.as_u64().is_none_or(|n| !(1..=5).contains(&n)))
                || args
                    .get("timeout_ms")
                    .is_some_and(|v| v.as_u64().is_none_or(|n| n > 10_000)))
        {
            return Err(invalid(
                "verify_state requires expect predicates with valid stable_samples and timeout_ms",
            ));
        }
        if (args.contains_key("element_token") || self == Self::SetValue)
            && args
                .get("element_token")
                .and_then(Value::as_str)
                .is_none_or(|token| {
                    token.split_once(':').is_none_or(|(snapshot, row)| {
                        snapshot.is_empty() || row.parse::<u32>().is_err()
                    })
                })
        {
            return Err(invalid(
                "Use a snapshot-bound element_token from the exact window",
            ));
        }
        if self == Self::LaunchApp {
            super::Command::OpenApp {
                bundle_id: args
                    .get("bundle_id")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .into(),
            }
            .validate()?;
        }
        if self == Self::Drag
            && args
                .get("duration_ms")
                .is_some_and(|value| value.as_u64().is_none_or(|ms| ms > 1000))
        {
            return Err(invalid("Drag duration exceeds 1000ms"));
        }
        if args.get("max_elements").is_some_and(|value| {
            value
                .as_u64()
                .is_none_or(|limit| !(1..=1000).contains(&limit))
        }) || args.get("max_depth").is_some_and(|value| {
            value
                .as_u64()
                .is_none_or(|limit| !(1..=40).contains(&limit))
        }) {
            return Err(invalid(
                "Window observations accept 1 to 1000 elements and a depth of 1 to 40",
            ));
        }
        if args
            .get("count")
            .is_some_and(|value| value.as_u64().is_none_or(|count| !(1..=3).contains(&count)))
        {
            return Err(invalid("Click count must be between 1 and 3"));
        }
        let coordinates = self.window_coordinate_fields();
        if self == Self::Drag
            || coordinates.iter().any(|field| args.contains_key(*field))
            || args.contains_key("capture_id")
        {
            if args.contains_key("element_token")
                || args
                    .get("capture_id")
                    .and_then(Value::as_str)
                    .is_none_or(|id| id.is_empty() || id.len() > 128)
                || coordinates.iter().any(|field| {
                    args.get(*field)
                        .and_then(Value::as_f64)
                        .is_none_or(|value| value < 0.0)
                })
            {
                return Err(invalid(
                    "Supply capture_id and a complete set of window screenshot coordinates",
                ));
            }
        } else if matches!(self, Self::Click | Self::DoubleClick | Self::RightClick)
            && !args.contains_key("element_token")
        {
            return Err(invalid(
                "Supply a snapshot-bound token or a pair of window screenshot coordinates",
            ));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn driver_requests_cannot_override_host_owned_routing_or_launch_options() {
        for (tool, args) in [
            (
                DriverTool::BrowserPrepare,
                json!({"strategy":{"kind":"existing_profile"}}),
            ),
            (
                DriverTool::Click,
                json!({"pid":1,"window_id":2,"element_token":"s1:0","delivery_mode":"foreground"}),
            ),
            (
                DriverTool::LaunchApp,
                json!({"bundle_id":"com.example","additional_arguments":["--unsafe"]}),
            ),
            (
                DriverTool::GetWindowState,
                json!({"pid":1,"window_id":2,"screenshot_out_file":"/tmp/output"}),
            ),
            (DriverTool::ListWindows, json!({"session":"foreign"})),
            (
                DriverTool::Click,
                json!({"pid":1,"window_id":2,"element_token":"0"}),
            ),
        ] {
            assert!(
                tool.validate_arguments(args.as_object().unwrap()).is_err(),
                "{}",
                tool.name()
            );
        }
        let arguments = json!({"pid":1,"window_id":2,"element_token":"s1:0"});
        assert!(
            DriverTool::Click
                .validate_arguments(arguments.as_object().unwrap())
                .is_ok()
        );
        assert!(!DriverTool::GetBrowserState.mutates());
        assert!(DriverTool::BrowserPrepare.mutates());
    }
}
