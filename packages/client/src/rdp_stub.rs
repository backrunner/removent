//! Android stub for RDP (unsupported on Android; mobile controls Android hosts via RVP).

use anyhow::Result;
use removent_proto::ControlMsg;
use tokio::sync::{mpsc, oneshot};

use crate::DecodedFrame;
use crate::connection::{ConnectionProgress, ConnectionRequest};

pub struct RdpSession {
    pub cmd_tx: mpsc::Sender<ControlMsg>,
    pub decoded_bgra_rx: removent_core::latest::Receiver<DecodedFrame>,
    pub completion: oneshot::Receiver<Result<()>>,
}

pub async fn connect_rdp(_request: ConnectionRequest) -> Result<RdpSession> {
    anyhow::bail!("RDP is not supported on Android")
}

pub async fn connect_rdp_with_progress(
    _request: ConnectionRequest,
    _progress: Option<ConnectionProgress>,
) -> Result<RdpSession> {
    anyhow::bail!("RDP is not supported on Android")
}
