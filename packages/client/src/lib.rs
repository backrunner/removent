//! removent-client: controller-side session engine.

pub mod audio;
pub mod cloud_sync;
pub mod connection;
pub mod host_pins;
mod input_queue;
pub mod presentation;
pub use input_queue::{InputSender, InputSnapshot};
pub mod jitter;
pub mod keychain;
pub mod rdp;
pub mod recovery;
pub mod saved;
pub mod session;
mod video_feedback;
pub use video_feedback::{VideoDiagnostics, VideoSnapshot};
pub mod vnc;
pub mod wake_on_lan;

pub use jitter::{AudioPacketIn, JitterBuffer, PopOutcome};
pub use removent_media_codec::NativePixelBuffer;
pub use session::{
    ClientConfig, ClientSession, ConnectError, DecodedFrame, PinRequest, connect_session,
    connect_session_dual_path, connect_session_happy_eyeballs, connect_session_with_confirmation,
    quick_resume,
};
pub use vnc::{VncError, VncSession, connect_vnc, connect_vnc_with_credentials};

/// Remote cursor shape update delivered by RVP, RDP, or VNC sessions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CursorUpdate {
    /// Explicit RGBA8888 bitmap (non-premultiplied alpha) with hotspot in bitmap pixels.
    Bitmap {
        width: u16,
        height: u16,
        hotspot_x: u16,
        hotspot_y: u16,
        rgba: Vec<u8>,
    },
    /// Revert to the remote OS's default pointer arrow.
    Default,
    /// Hide the remote cursor.
    Hidden,
}

pub mod automation;
