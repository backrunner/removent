use crate::request::{Input, Request};
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Command {
    Validate {
        request: Request,
        credential_id: Option<String>,
    },
    Connect {
        request: Request,
        credential_id: Option<String>,
    },
    ConnectSaved {
        id: String,
        audio: bool,
        clipboard: bool,
    },
    Disconnect,
    Suspend,
    Resume,
    ForegroundProbe {
        generation: u64,
    },
    SetMediaPaused {
        generation: u64,
        paused: bool,
    },
    SetNetworkProfile {
        profile: removent_proto::NetworkProfile,
        #[serde(default)]
        max_bitrate_kbps: u32,
    },
    PairingAddress {
        generation: u64,
        host: String,
        port: u16,
        error: Option<String>,
    },
    ConfirmCertificate {
        generation: u64,
        accept: bool,
    },
    Pin {
        generation: u64,
        pin: String,
        #[serde(default)]
        remember: bool,
    },
    Input {
        generation: u64,
        event: Input,
    },
    Clipboard {
        generation: u64,
        text: String,
    },
    ReadClipboard {
        generation: u64,
    },
    TakeRemoteClipboard {
        generation: u64,
    },
    Keyframe {
        generation: u64,
    },
    WatchTextInput {
        generation: u64,
        enabled: bool,
    },
    Sync {
        command: removent_client::cloud_sync::Command,
    },
    List,
    Save {
        request: Request,
        name: String,
        id: Option<String>,
        credential_id: Option<String>,
        #[serde(default)]
        insert_only: bool,
    },
    Delete {
        id: String,
    },
    DeleteConfirmed {
        bookmark: Box<removent_client::saved::SavedConnection>,
    },
    WakeSend {
        id: Option<String>,
        mac_address: Option<String>,
        destination: Option<String>,
        port: Option<String>,
    },
    WakeConfigure {
        id: Option<String>,
        request: Option<Request>,
        name: Option<String>,
        mac_address: Option<String>,
        destination: Option<String>,
        port: Option<String>,
    },
}
