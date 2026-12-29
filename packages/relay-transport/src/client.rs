use crate::{
    AUTH_TIMEOUT, client_endpoint,
    config::{Role, TunnelConfig},
    server::Hello,
    wire,
};
use anyhow::{Context, Result, ensure};
use removent_core::DeviceIdentity;
use std::{
    collections::HashMap,
    net::SocketAddr,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::net::UdpSocket;

const RELAY_TCP_FALLBACK_STAGGER: Duration = Duration::from_millis(400);

pub struct Tunnel {
    pub endpoint: quinn::Endpoint,
    pub connection: quinn::Connection,
    pub route: u64,
    pub resolved_room: Option<String>,
}
impl Drop for Tunnel {
    fn drop(&mut self) {
        self.endpoint.close(0u32.into(), b"tunnel closed");
    }
}

pub async fn connect(cfg: &TunnelConfig, role: Role, identity: &DeviceIdentity) -> Result<Tunnel> {
    connect_with_invitation(cfg, role, identity, None, None).await
}

fn is_definitive_quic_rejection(err: &removent_net::NetError) -> bool {
    match err {
        removent_net::NetError::Quinn(quinn::ConnectionError::TransportError(te)) => {
            u64::from(te.code) & 0xff00 == 0x0100
        }
        removent_net::NetError::Quinn(quinn::ConnectionError::ConnectionClosed(cc)) => {
            cc.error_code == quinn::TransportErrorCode::CONNECTION_REFUSED
        }
        _ => false,
    }
}

async fn authenticate_quic_tunnel(
    cfg: &TunnelConfig,
    role: Role,
    identity: &DeviceIdentity,
    pairing: Option<removent_core::pairing_invitation::Advertisement>,
    endpoint: quinn::Endpoint,
    connection: quinn::Connection,
) -> Result<Tunnel> {
    tokio::time::timeout(AUTH_TIMEOUT, async {
        let (mut send, mut recv) = connection.open_bi().await?;
        let auth = serde_json::to_vec(&Hello {
            room: cfg.room.clone(),
            token: cfg.token.clone(),
            role,
            public_key: hex::encode(identity.verifying_key().as_bytes()),
            pairing,
        })?;
        send.write_all(&(auth.len() as u16).to_be_bytes()).await?;
        send.write_all(&auth).await?;
        let mut nonce = [0; 32];
        recv.read_exact(&mut nonce).await?;
        send.write_all(&crate::auth::sign_challenge(
            identity, &cfg.room, role, &nonce,
        ))
        .await?;
        send.finish()?;
        let mut ack = [0; 8];
        recv.read_exact(&mut ack)
            .await
            .context("Relay authentication failed or host unavailable")?;
        let resolved_room = if role == Role::Client && cfg.room.starts_with("pair-") {
            let mut size = [0; 1];
            recv.read_exact(&mut size).await?;
            ensure!((1..=64).contains(&size[0]), "Invalid resolved room");
            let mut room = vec![0; size[0] as usize];
            recv.read_exact(&mut room).await?;
            let room = String::from_utf8(room)?;
            ensure!(
                crate::config::valid_room(&room) && !room.starts_with("pair-"),
                "Invalid resolved room"
            );
            Some(room)
        } else {
            None
        };
        Ok::<_, anyhow::Error>(Tunnel {
            resolved_room,
            endpoint,
            connection,
            route: u64::from_be_bytes(ack),
        })
    })
    .await
    .context("Relay connection timed out")?
}

async fn dial_quic_relay(
    cfg: &TunnelConfig,
    identity: &DeviceIdentity,
) -> std::result::Result<(quinn::Endpoint, quinn::Connection), removent_net::NetError> {
    let addrs: Vec<_> = tokio::time::timeout(
        AUTH_TIMEOUT,
        tokio::net::lookup_host(
            cfg.endpoint()
                .map_err(|e| removent_net::NetError::Endpoint(e.to_string()))?
                .authority(),
        ),
    )
    .await
    .map_err(|_| removent_net::NetError::Timeout)?
    .map_err(removent_net::NetError::Io)?
    .collect();
    if addrs.is_empty() {
        return Err(removent_net::NetError::Endpoint(
            "Relay address not found".into(),
        ));
    }
    let sni = cfg
        .tls_server_name()
        .map_err(|e| removent_net::NetError::Endpoint(e.to_string()))?;
    let (endpoint, connection, _) =
        removent_net::dial_quic_happy_eyeballs(&addrs, &sni, AUTH_TIMEOUT, |addr| {
            client_endpoint(addr, identity, cfg)
                .map_err(|e| removent_net::NetError::Endpoint(e.to_string()))
        })
        .await?;
    Ok((endpoint, connection))
}

enum DualCarrierOutcome {
    Quic(Tunnel),
    WebSocket(crate::websocket::Tunnel, Option<[u8; 32]>),
}

async fn probe_relay_certificate_dual(
    cfg: &TunnelConfig,
    identity: &DeviceIdentity,
    prefer_tcp: bool,
) -> Result<([u8; 32], bool)> {
    let mut probe_cfg = cfg.clone();
    probe_cfg.accept_invalid_certificate = cfg.server_fingerprint.is_empty();
    let quic_probe = async {
        if prefer_tcp {
            tokio::time::sleep(RELAY_TCP_FALLBACK_STAGGER).await;
        }
        let (ep, conn) = dial_quic_relay(&probe_cfg, identity)
            .await
            .map_err(|e| anyhow::anyhow!("{e}"))?;
        let fp = removent_net::RvpConnection::new(conn.clone())
            .peer_fingerprint()
            .ok_or_else(|| anyhow::anyhow!("Peer certificate missing"))?;
        conn.close(0u32.into(), b"certificate probe complete");
        ep.close(0u32.into(), b"certificate probe complete");
        Ok::<_, anyhow::Error>((fp, false))
    };
    let ws_probe = async {
        if !prefer_tcp {
            tokio::time::sleep(RELAY_TCP_FALLBACK_STAGGER).await;
        }
        let fp = crate::websocket::probe_tls_fingerprint(&probe_cfg).await?;
        Ok::<_, anyhow::Error>((fp, true))
    };
    tokio::pin!(quic_probe);
    tokio::pin!(ws_probe);
    let mut quic_done = false;
    let mut ws_done = false;
    let mut first_err: Option<anyhow::Error> = None;
    loop {
        tokio::select! {
            biased;
            res = &mut quic_probe, if !quic_done => {
                quic_done = true;
                match res {
                    Ok(v) => return Ok(v),
                    Err(e) => {
                        if ws_done { return Err(first_err.unwrap_or(e)); }
                        first_err = Some(e);
                    }
                }
            }
            res = &mut ws_probe, if !ws_done => {
                ws_done = true;
                match res {
                    Ok(v) => return Ok(v),
                    Err(e) => {
                        if quic_done { return Err(first_err.unwrap_or(e)); }
                        first_err = Some(e);
                    }
                }
            }
        }
    }
}

async fn connect_dual_carrier(
    cfg: &TunnelConfig,
    role: Role,
    identity: &DeviceIdentity,
    pairing: Option<removent_core::pairing_invitation::Advertisement>,
    confirmation: Option<removent_net::CertificateConfirmation>,
    prefer_tcp: bool,
) -> Result<DualCarrierOutcome> {
    cfg.validate()?;
    let mut effective_cfg = cfg.clone();
    let mut prefer_ws = prefer_tcp;

    if let Some(confirmation) = confirmation {
        let (probed_fp, won_via_ws) =
            probe_relay_certificate_dual(cfg, identity, prefer_tcp).await?;
        let (tx, rx) = tokio::sync::oneshot::channel();
        confirmation(probed_fp, tx);
        let accepted = tokio::time::timeout(Duration::from_secs(120), rx)
            .await
            .map_err(|_| anyhow::anyhow!("Certificate confirmation expired"))?
            .map_err(|_| anyhow::anyhow!("Certificate confirmation cancelled"))?;
        ensure!(accepted, "Certificate was not trusted");
        effective_cfg.server_fingerprint = hex::encode(probed_fp);
        prefer_ws = prefer_ws || won_via_ws;
    }

    if prefer_ws {
        match crate::websocket::connect_quic_fallback(
            &effective_cfg,
            role,
            identity,
            pairing.clone(),
        )
        .await
        {
            Ok((ws, fp)) => return Ok(DualCarrierOutcome::WebSocket(ws, fp)),
            Err(ws_err) => {
                // Only fall back to QUIC if TCP/WS failed before completing auth or if server is QUIC-only.
                if let Ok((ep, conn)) = dial_quic_relay(&effective_cfg, identity).await {
                    return authenticate_quic_tunnel(
                        &effective_cfg,
                        role,
                        identity,
                        pairing,
                        ep,
                        conn,
                    )
                    .await
                    .map(DualCarrierOutcome::Quic);
                }
                return Err(ws_err);
            }
        }
    }

    // Default staggered Happy Eyeballs: start QUIC immediately at t=0ms; launch
    // TLS-1.3 WebSocket on TCP :port only if QUIC has not completed its UDP/TLS
    // handshake within 400ms (or fails with a non-certificate UDP transport error).
    let quic_dial = dial_quic_relay(&effective_cfg, identity);
    tokio::pin!(quic_dial);

    match tokio::time::timeout(RELAY_TCP_FALLBACK_STAGGER, &mut quic_dial).await {
        Ok(Ok((ep, conn))) => {
            return authenticate_quic_tunnel(&effective_cfg, role, identity, pairing, ep, conn)
                .await
                .map(DualCarrierOutcome::Quic);
        }
        Ok(Err(e)) if is_definitive_quic_rejection(&e) => {
            return Err(anyhow::Error::from(e));
        }
        Ok(Err(quic_err)) => {
            // QUIC UDP dial failed quickly with a transport error; attempt TLS-1.3 WebSocket immediately.
            return crate::websocket::connect_quic_fallback(
                &effective_cfg,
                role,
                identity,
                pairing,
            )
            .await
            .map(|(ws, fp)| DualCarrierOutcome::WebSocket(ws, fp))
            .map_err(|_| anyhow::Error::from(quic_err).context("Relay connection timed out"));
        }
        Err(_stagger_elapsed) => {}
    }

    // 400ms elapsed and QUIC UDP handshake is still stalled: race QUIC and TLS-1.3 WebSocket concurrently!
    let ws_fut =
        crate::websocket::connect_quic_fallback(&effective_cfg, role, identity, pairing.clone());
    tokio::pin!(ws_fut);
    let mut quic_done = false;
    let mut ws_done = false;
    let mut quic_err_saved: Option<anyhow::Error> = None;

    loop {
        tokio::select! {
            biased;
            q_res = &mut quic_dial, if !quic_done => {
                quic_done = true;
                match q_res {
                    Ok((ep, conn)) => {
                        // QUIC transport connected; authenticate directly on QUIC.
                        return authenticate_quic_tunnel(&effective_cfg, role, identity, pairing, ep, conn)
                            .await
                            .map(DualCarrierOutcome::Quic);
                    }
                    Err(e) if is_definitive_quic_rejection(&e) => {
                        return Err(anyhow::Error::from(e));
                    }
                    Err(e) => {
                        let ae = anyhow::Error::from(e).context("Relay connection timed out");
                        if ws_done {
                            return Err(ae);
                        }
                        quic_err_saved = Some(ae);
                    }
                }
            }
            ws_res = &mut ws_fut, if !ws_done => {
                ws_done = true;
                match ws_res {
                    Ok((ws, fp)) => {
                        tracing::info!("QUIC relay UDP stalled; connected via TLS 1.3 WebSocket TCP fallback");
                        return Ok(DualCarrierOutcome::WebSocket(ws, fp));
                    }
                    Err(ws_err) => {
                        if quic_done {
                            return Err(quic_err_saved.unwrap_or(ws_err));
                        }
                    }
                }
            }
        }
    }
}

async fn connect_with_invitation(
    cfg: &TunnelConfig,
    role: Role,
    identity: &DeviceIdentity,
    pairing: Option<removent_core::pairing_invitation::Advertisement>,
    confirmation: Option<removent_net::CertificateConfirmation>,
) -> Result<Tunnel> {
    cfg.validate()?;
    let (endpoint, connection) = if let Some(confirmation) = confirmation {
        let mut probe_config = cfg.clone();
        probe_config.accept_invalid_certificate = cfg.server_fingerprint.is_empty();
        let addrs: Vec<_> = tokio::time::timeout(
            AUTH_TIMEOUT,
            tokio::net::lookup_host(cfg.endpoint()?.authority()),
        )
        .await
        .context("Relay lookup timed out")??
        .collect();
        let addrs = removent_net::interleave_happy_eyeballs(addrs);
        let addr = *addrs.first().context("Relay address not found")?;
        let endpoint = client_endpoint(addr, identity, &probe_config)?;
        let connection =
            removent_net::confirm_quic_peer(&endpoint, addr, &cfg.tls_server_name()?, confirmation)
                .await?;
        (endpoint, connection)
    } else {
        let (endpoint, connection) = dial_quic_relay(cfg, identity)
            .await
            .context("Relay connection timed out")?;
        (endpoint, connection)
    };
    authenticate_quic_tunnel(cfg, role, identity, pairing, endpoint, connection).await
}

/// Holds the local tunnel for a native desktop connection. Dropping the viewer
/// cancels the task and closes the outer connection, including failed pairing.
pub struct ClientBridge {
    pub address: SocketAddr,
    pub resolved_room: Option<String>,
    pub relay_fingerprint: Option<[u8; 32]>,
    pub used_websocket: bool,
    task: tokio::task::JoinHandle<Result<()>>,
}
impl Drop for ClientBridge {
    fn drop(&mut self) {
        self.task.abort();
    }
}
impl ClientBridge {
    pub async fn start(cfg: &TunnelConfig, identity: &DeviceIdentity) -> Result<Self> {
        Self::start_with_confirmation(cfg, identity, None).await
    }
    pub async fn start_with_confirmation(
        cfg: &TunnelConfig,
        identity: &DeviceIdentity,
        confirmation: Option<removent_net::CertificateConfirmation>,
    ) -> Result<Self> {
        Self::start_with_options(cfg, identity, confirmation, false).await
    }
    pub async fn start_with_options(
        cfg: &TunnelConfig,
        identity: &DeviceIdentity,
        confirmation: Option<removent_net::CertificateConfirmation>,
        prefer_tcp: bool,
    ) -> Result<Self> {
        if cfg.is_websocket() {
            let (address, task, resolved_room) =
                crate::websocket::start_client(cfg, identity).await?;
            return Ok(Self {
                address,
                task,
                resolved_room,
                relay_fingerprint: None,
                used_websocket: true,
            });
        }
        match connect_dual_carrier(cfg, Role::Client, identity, None, confirmation, prefer_tcp)
            .await?
        {
            DualCarrierOutcome::Quic(tunnel) => {
                let relay_fingerprint =
                    removent_net::RvpConnection::new(tunnel.connection.clone()).peer_fingerprint();
                let socket = UdpSocket::bind("127.0.0.1:0").await?;
                let address = socket.local_addr()?;
                let resolved_room = tunnel.resolved_room.clone();
                let task = tokio::spawn(client_loop(tunnel, socket));
                Ok(Self {
                    address,
                    task,
                    resolved_room,
                    relay_fingerprint,
                    used_websocket: false,
                })
            }
            DualCarrierOutcome::WebSocket(ws_tunnel, relay_fingerprint) => {
                let (address, task, resolved_room) =
                    crate::websocket::bridge_client_tunnel(ws_tunnel).await?;
                Ok(Self {
                    address,
                    task,
                    resolved_room,
                    relay_fingerprint,
                    used_websocket: true,
                })
            }
        }
    }
}

pub enum HostTunnel {
    Quic(Tunnel),
    WebSocket(crate::websocket::Tunnel),
}
impl HostTunnel {
    pub fn is_websocket(&self) -> bool {
        matches!(self, Self::WebSocket(_))
    }
    pub async fn run(self, target: SocketAddr) -> Result<()> {
        match self {
            Self::Quic(tunnel) => host_loop(tunnel, target).await,
            Self::WebSocket(tunnel) => crate::websocket::host_loop(tunnel, target).await,
        }
    }
}
pub async fn connect_host(cfg: &TunnelConfig, identity: &DeviceIdentity) -> Result<HostTunnel> {
    connect_host_with_invitation(cfg, identity, None).await
}
pub async fn connect_host_with_invitation(
    cfg: &TunnelConfig,
    identity: &DeviceIdentity,
    pairing: Option<removent_core::pairing_invitation::Advertisement>,
) -> Result<HostTunnel> {
    connect_host_with_options(cfg, identity, pairing, false).await
}
pub async fn connect_host_with_options(
    cfg: &TunnelConfig,
    identity: &DeviceIdentity,
    pairing: Option<removent_core::pairing_invitation::Advertisement>,
    prefer_tcp: bool,
) -> Result<HostTunnel> {
    if cfg.is_websocket() {
        Ok(HostTunnel::WebSocket(
            crate::websocket::connect_with_invitation(cfg, Role::Host, identity, pairing).await?,
        ))
    } else {
        match connect_dual_carrier(cfg, Role::Host, identity, pairing, None, prefer_tcp).await? {
            DualCarrierOutcome::Quic(t) => Ok(HostTunnel::Quic(t)),
            DualCarrierOutcome::WebSocket(ws, _) => Ok(HostTunnel::WebSocket(ws)),
        }
    }
}

async fn client_loop(tunnel: Tunnel, socket: UdpSocket) -> Result<()> {
    let mut peer = None;
    let mut buffer = [0u8; wire::MAX_PACKET + 1];
    let mut assembler = wire::Assembler::default();
    let mut sequence = 0;
    loop {
        tokio::select! {
            packet = socket.recv_from(&mut buffer) => {
                let (n, addr) = packet?;
                if peer.is_some_and(|p| p != addr) || n > wire::MAX_PACKET { continue; }
                peer = Some(addr);
                wire::send(&tunnel.connection, tunnel.route, &mut sequence, &buffer[..n]).await?;
            }
            packet = tunnel.connection.read_datagram() => {
                if let Some((route, packet)) = assembler.receive(packet?)
                    && route == tunnel.route && let Some(peer) = peer {
                    socket.send_to(&packet, peer).await?;
                }
            }
        }
    }
}

struct HostRoute {
    socket: Arc<UdpSocket>,
    last: Instant,
    reader: tokio::task::JoinHandle<()>,
}
impl Drop for HostRoute {
    fn drop(&mut self) {
        self.reader.abort();
    }
}

/// Only forwards to the fixed local RVP listener, never to a client-supplied
/// address. Each controller gets its own source port for QUIC peer separation.
pub async fn host_loop(tunnel: Tunnel, target: SocketAddr) -> Result<()> {
    ensure!(
        target.ip().is_loopback() && target.port() != 0,
        "Host target must be local RVP"
    );
    let mut routes: HashMap<u64, HostRoute> = HashMap::new();
    let mut assembler = wire::Assembler::default();
    let mut reap = tokio::time::interval(Duration::from_secs(5));
    loop {
        tokio::select! {
            _ = reap.tick() => { routes.retain(|_, r| r.last.elapsed() < Duration::from_secs(30)); }
            packet = tunnel.connection.read_datagram() => {
                let Some((route, packet)) = assembler.receive(packet?) else { continue; };
                if route == 0 { continue; }
                if !routes.contains_key(&route) {
                    if routes.len() >= 64 { continue; }
                    let socket = Arc::new(UdpSocket::bind(if target.is_ipv4() { "127.0.0.1:0" } else { "[::1]:0" }).await?);
                    socket.connect(target).await?;
                    let reply = socket.clone();
                    let conn = tunnel.connection.clone();
                    let reader = tokio::spawn(async move {
                        let mut buffer = [0; wire::MAX_PACKET + 1];
                        let mut sequence = 0;
                        while let Ok(n) = reply.recv(&mut buffer).await {
                            if n <= wire::MAX_PACKET && wire::send(&conn, route, &mut sequence, &buffer[..n]).await.is_err() { break; }
                        }
                    });
                    routes.insert(route, HostRoute { socket, last: Instant::now(), reader });
                }
                let local = routes.get_mut(&route).unwrap();
                local.last = Instant::now();
                // An ICMP error while the RVP listener is restarting is transient.
                let _ = local.socket.send(&packet).await;
            }
        }
    }
}
