use anyhow::{Context, Result, ensure};
use removent_client::{
    saved::{SavedConnection, SavedConnections},
    wake_on_lan::WakeOnLan,
};
use removent_core::DataPaths;
use serde_json::Value;

use crate::request::Request;

pub(super) fn send_wake(
    paths: &DataPaths,
    runtime: &tokio::runtime::Runtime,
    id: Option<&str>,
    mac_address: Option<&str>,
    destination: Option<&str>,
    port: Option<&str>,
) -> Result<Value> {
    let wol = if let Some(id) = id.filter(|s| !s.trim().is_empty()) {
        let saved = SavedConnections::load(paths)?;
        let entry = saved
            .all()
            .iter()
            .find(|e| e.id == id)
            .context("Saved connection was removed")?;
        entry
            .wake_on_lan
            .clone()
            .context("Wake-on-LAN is not configured for this computer")?
    } else {
        let mac = mac_address.unwrap_or_default();
        let dest = destination
            .filter(|s| !s.trim().is_empty())
            .unwrap_or("255.255.255.255");
        let port = port.filter(|s| !s.trim().is_empty()).unwrap_or("9");
        WakeOnLan::parse(mac, dest, port)?
    };
    runtime
        .block_on(tokio::task::spawn_blocking(move || wol.send()))
        .context("Wake-on-LAN task cancelled")??;
    Ok(Value::Null)
}

pub(super) fn configure_wake(
    paths: &DataPaths,
    id: Option<&str>,
    request: Option<&Request>,
    name: Option<&str>,
    mac_address: Option<&str>,
    destination: Option<&str>,
    port: Option<&str>,
) -> Result<Value> {
    let mac = mac_address.unwrap_or_default().trim();
    let config = if mac.is_empty() {
        None
    } else {
        let dest = destination
            .filter(|s| !s.trim().is_empty())
            .unwrap_or("255.255.255.255");
        let port = port.filter(|s| !s.trim().is_empty()).unwrap_or("9");
        Some(WakeOnLan::parse(mac, dest, port)?)
    };

    let mut saved = SavedConnections::load(paths)?;
    let entry = if let Some(id) = id.filter(|s| !s.trim().is_empty()) {
        saved.set_wake_on_lan(id, config)?
    } else {
        let wol = config.context("Enter a MAC address to configure Wake-on-LAN")?;
        let req = request.context("Select a saved or nearby computer")?;
        let conn_req = req.connection()?;
        ensure!(
            conn_req.relay.is_none(),
            "Wake-on-LAN requires a direct local network address"
        );
        let target = SavedConnection::from_request(&conn_req, name.unwrap_or_default());
        saved.configure_discovered_wake(target, wol)?
    };
    Ok(serde_json::to_value(entry)?)
}
