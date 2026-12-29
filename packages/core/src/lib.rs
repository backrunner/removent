//! removent-core: settings, identity, storage, and logging (no UI, no protocol details).

pub mod authentication;
pub use authentication::{AuthenticationMode, AuthenticationSettings};
pub mod adapt;
pub mod clip;
pub mod desktop_instance;
pub mod error;
pub mod flock;
pub mod i18n;
pub mod identity;
pub mod ipc;
pub mod logging;
pub mod paths;
pub mod peers;
pub mod removent_uri;
#[cfg(target_os = "macos")]
pub mod service;
pub mod service_intent;
pub mod settings;
#[cfg(target_os = "macos")]
pub mod system_service;
pub mod update_gate;
#[cfg(windows)]
pub mod windows_power;

pub use adapt::{AdaptationController, DeliveryContext, PathClass, QualityState, Sample};
pub use clip::{
    ClipSyncState, MemoryClipboard, TextClipboard, apply_incoming as apply_incoming_clip,
    spawn_clipboard_poller,
};
pub use error::{CoreError, Result};
pub use flock::DataDirLock;
pub use i18n::resolve_locale;
pub use identity::DeviceIdentity;
pub use paths::DataPaths;
pub use peers::{PeerRecord, PeersStore};
pub use settings::{
    AdmissionMode, DiscoverySettings, Language, QualityPreset, Settings, Theme, UpdateChannel,
};

/// Application metadata.
pub const APP_NAME: &str = "Removent";
pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");
pub mod latest;

pub mod pairing_invitation;

pub mod process;
