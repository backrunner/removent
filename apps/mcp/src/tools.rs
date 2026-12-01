use removent_proto::automation::Command;
use rmcp::model::{Tool, ToolAnnotations};
use schemars::JsonSchema;
use serde::Deserialize;
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Empty {}
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Connect {
    pub saved_id: String,
}
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Session {
    pub session_id: String,
}
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Cancel {
    pub session_id: String,
    pub operation_id: String,
}
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Observe {
    pub session_id: String,
    /// Unique per read-only observation in this session.
    pub operation_id: String,
    pub command: Command,
}
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Computer {
    pub session_id: String,
    /// Unique per operation in this session. Reuse the same ID only to recover the same operation's result.
    pub operation_id: String,
    /// Optional explicit host control revision; normally updated by resume_control.
    #[serde(default)]
    pub control_revision: Option<u64>,
    pub command: Command,
}
fn tool<T: JsonSchema>(name: &'static str, description: &'static str, read_only: bool) -> Tool {
    tool_with_world::<T>(name, description, read_only, true)
}
fn tool_with_world<T: JsonSchema>(
    name: &'static str,
    description: &'static str,
    read_only: bool,
    open_world: bool,
) -> Tool {
    let schema = serde_json::to_value(schemars::schema_for!(T))
        .unwrap()
        .as_object()
        .unwrap()
        .clone();
    let mut tool = Tool::new(name, description, schema);
    tool.annotations = Some(
        ToolAnnotations::new()
            .read_only(read_only)
            .destructive(!read_only)
            .idempotent(read_only)
            .open_world(open_world),
    );
    tool
}
pub fn all() -> Vec<Tool> {
    vec![
        tool::<Empty>(
            "removent_hosts",
            "List saved native Removent destinations and this controller's certificate fingerprint. Pair and save credentials in Removent before first MCP use.",
            true,
        ),
        tool::<Connect>(
            "removent_connect",
            "Initiate an authenticated connection to a saved destination. Returns immediately with a session ID. Inspect removent_status until connected or failed. Existing connections are reused.",
            false,
        ),
        tool::<Session>(
            "removent_status",
            "Inspect connection progress, failure and pending operation IDs. A disconnected session never reconnects automatically.",
            true,
        ),
        tool::<Session>(
            "removent_disconnect",
            "Cancel pending work and disconnect this MCP session.",
            false,
        ),
        tool::<Cancel>(
            "removent_cancel",
            "Cancel a pending computer operation. Earlier input may already have been applied; observe the remote state before continuing.",
            false,
        ),
        tool_with_world::<Observe>(
            "removent_observe",
            "Read-only observation of a connected remote computer (capabilities, control_status, state, screenshot, snapshot, driver_tools, check_permissions, list_apps, list_windows, get_window_state, get_browser_state, verify_state). Never mutates remote state or triggers human-takeover revision checks; use computer for any mutation.",
            true,
            false,
        ),
        tool::<Computer>(
            "computer",
            "Operate the remote computer. Start with capabilities and control_status. Human input pauses mutations; wait for manual input to end, use resume_control with the latest revision, and take fresh observations. With the optional Cua Driver configured, driver_tools returns the host's available tools, argument schemas, and generation. Pass that generation with driver calls. Use list_windows and get_window_state for exact window snapshots, or browser_prepare and get_browser_state for the isolated Chromium profile when enabled. Close the driver with driver_close when finished. For built-in display input use state, snapshot, and screenshot. Coordinates are pixels in the referenced screenshot; element references come from snapshot. Verify the resulting UI after mutations and observe state before deciding whether to retry an interrupted action.",
            false,
        ),
    ]
}
