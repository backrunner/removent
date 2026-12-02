//! Host peer, OTP, invitation, and relay configuration helpers for Android.

use anyhow::{Result, ensure};
use removent_core::authentication::AuthenticationSettings;
use removent_core::pairing_invitation::{Invitation, now as unix_now};
use removent_core::removent_uri::RelayTransport;
use removent_core::settings::atomic_write;
use removent_core::{DataPaths, PeersStore, Settings};
use removent_relay::config::TunnelConfig;
use serde::Deserialize;
use serde_json::json;

pub fn paired_peers_json(data_dir: &str) -> Result<String> {
    let paths = DataPaths {
        root: data_dir.into(),
    };
    let settings = Settings::load(&paths).unwrap_or_default();
    let peers = PeersStore::load(&paths)?;
    let list: Vec<serde_json::Value> = peers
        .all()
        .iter()
        .map(|p| {
            let automation_allowed = settings
                .automation_allowed_peers
                .split(',')
                .any(|fp| fp.trim() == p.fingerprint);
            json!({
                "fingerprint": p.fingerprint,
                "name": p.name,
                "short_fp": p.short_fp,
                "trusted": p.trusted,
                "automation_allowed": automation_allowed,
            })
        })
        .collect();
    Ok(serde_json::Value::Array(list).to_string())
}

pub fn set_peer_automation(data_dir: &str, fp_hex: &str, allowed: bool) -> Result<()> {
    let paths = DataPaths {
        root: data_dir.into(),
    };
    let mut settings = Settings::load(&paths).unwrap_or_default();
    let mut current: Vec<String> = settings
        .automation_allowed_peers
        .split(',')
        .map(str::trim)
        .filter(|s| s.len() == 64 && *s != fp_hex)
        .map(str::to_string)
        .collect();
    if allowed && fp_hex.len() == 64 {
        current.push(fp_hex.to_string());
    }
    settings.automation_allowed_peers = current.join(",");
    settings.save(&paths)?;
    Ok(())
}

pub fn remove_paired_peer(data_dir: &str, fp_hex: &str) -> Result<bool> {
    let paths = DataPaths {
        root: data_dir.into(),
    };
    set_peer_automation(data_dir, fp_hex, false)?;
    let mut peers = PeersStore::load(&paths)?;
    peers.remove(fp_hex).map_err(Into::into)
}

pub fn host_otp_setup_json(data_dir: &str, device_name: &str, regenerate: bool) -> Result<String> {
    ensure!(!data_dir.is_empty(), "data_dir is required");
    let paths = DataPaths {
        root: data_dir.into(),
    };
    let mut settings = Settings::load(&paths).unwrap_or_default();
    if !device_name.trim().is_empty() {
        settings.device_name = device_name.trim().to_string();
    }
    if regenerate || settings.authentication.totp().is_err() {
        settings.authentication.otp_secret = AuthenticationSettings::generate_otp_secret();
        settings.save(&paths)?;
    }
    let account = if settings.device_name.trim().is_empty() {
        "Android"
    } else {
        settings.device_name.trim()
    };
    let uri = settings
        .authentication
        .otp_provisioning_uri(account)
        .map_err(anyhow::Error::msg)?;
    let qr = qrcode::QrCode::new(uri.as_bytes())?;
    let qr_width = qr.width();
    let mut modules = String::with_capacity(qr_width * qr_width);
    for y in 0..qr_width {
        for x in 0..qr_width {
            modules.push(if qr[(x, y)] == qrcode::Color::Dark {
                '1'
            } else {
                '0'
            });
        }
    }
    Ok(json!({
        "secret": settings.authentication.otp_secret,
        "uri": uri,
        "qr_width": qr_width,
        "qr_modules": modules,
    })
    .to_string())
}

fn format_invitation(inv: Option<Invitation>) -> String {
    match inv {
        Some(inv) => {
            let code = inv.code();
            let now = unix_now();
            let remaining = inv.expires_at_unix.saturating_sub(now);
            json!({
                "active": true,
                "code": code.expose(),
                "locator": code.locator(),
                "expires_at_unix": inv.expires_at_unix,
                "remaining_secs": remaining,
            })
            .to_string()
        }
        None => json!({"active": false}).to_string(),
    }
}

pub fn host_invitation_status_json(data_dir: &str) -> Result<String> {
    ensure!(!data_dir.is_empty(), "data_dir is required");
    let paths = DataPaths {
        root: data_dir.into(),
    };
    Ok(format_invitation(Invitation::load(&paths)?))
}

pub fn host_invitation_generate_json(data_dir: &str) -> Result<String> {
    ensure!(!data_dir.is_empty(), "data_dir is required");
    let paths = DataPaths {
        root: data_dir.into(),
    };
    let inv = Invitation::generate(&paths)?;
    Ok(format_invitation(Some(inv)))
}

pub fn host_invitation_revoke(data_dir: &str) -> Result<()> {
    ensure!(!data_dir.is_empty(), "data_dir is required");
    let paths = DataPaths {
        root: data_dir.into(),
    };
    Invitation::revoke(&paths)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct HostRelayInput {
    enabled: bool,
    #[serde(default)]
    server: String,
    #[serde(default)]
    transport: RelayTransport,
    #[serde(default)]
    room: String,
    #[serde(default)]
    token: String,
    #[serde(default)]
    replace_token: bool,
    #[serde(default)]
    server_name: String,
    #[serde(default)]
    accept_invalid_certificate: bool,
    #[serde(default)]
    server_fingerprint: String,
}

pub fn host_relay_load_json(data_dir: &str) -> Result<String> {
    ensure!(!data_dir.is_empty(), "data_dir is required");
    let path = DataPaths {
        root: data_dir.into(),
    }
    .root
    .join("relay-host.toml");
    if !path.exists() {
        return Ok(json!({
            "enabled": false,
            "server": "",
            "transport": "websocket",
            "room": "",
            "has_token": false,
            "server_name": "",
            "accept_invalid_certificate": false,
            "server_fingerprint": "",
        })
        .to_string());
    }
    let cfg = TunnelConfig::load(&path)?;
    Ok(json!({
        "enabled": true,
        "server": cfg.server,
        "transport": cfg.transport,
        "room": cfg.room,
        "has_token": !cfg.token.is_empty(),
        "server_name": cfg.server_name,
        "accept_invalid_certificate": cfg.accept_invalid_certificate,
        "server_fingerprint": cfg.server_fingerprint,
    })
    .to_string())
}

pub fn host_relay_save(data_dir: &str, config_json: &str) -> Result<()> {
    ensure!(!data_dir.is_empty(), "data_dir is required");
    let paths = DataPaths {
        root: data_dir.into(),
    };
    paths.ensure_layout()?;
    let path = paths.root.join("relay-host.toml");
    let input: HostRelayInput = serde_json::from_str(config_json)?;
    if !input.enabled {
        match std::fs::remove_file(&path) {
            Ok(()) => return Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e.into()),
        }
    }
    let existing = path
        .exists()
        .then(|| TunnelConfig::load(&path))
        .transpose()?;
    let token = if input.replace_token || existing.is_none() {
        input.token.trim().to_string()
    } else {
        existing.map(|c| c.token).unwrap_or_default()
    };
    let cfg = TunnelConfig {
        server: input.server.trim().to_string(),
        transport: input.transport,
        insecure_loopback: false,
        server_fingerprint: input.server_fingerprint.trim().to_string(),
        server_name: input.server_name.trim().to_string(),
        accept_invalid_certificate: input.accept_invalid_certificate,
        host_fingerprint: String::new(),
        room: input.room.trim().to_string(),
        token,
    };
    cfg.validate()?;
    let body = toml::to_string_pretty(&cfg)?;
    atomic_write(&path, body.as_bytes())?;
    Ok(())
}
