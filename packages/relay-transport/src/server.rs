use crate::{
    AUTH_TIMEOUT,
    auth::{self, Policy},
    config::{Role, ServerConfig, decode_secret},
    wire,
};
use anyhow::{Result, bail, ensure};
use bytes::{BufMut, Bytes, BytesMut};
use quinn::{Connection, Endpoint};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU32, AtomicUsize, Ordering},
    },
    time::Instant,
};
use tokio::{net::TcpListener, sync::Semaphore};
use tokio_util::sync::CancellationToken;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Hello {
    pub room: String,
    pub token: String,
    pub role: Role,
    pub public_key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pairing: Option<removent_core::pairing_invitation::Advertisement>,
}

#[derive(Clone)]
pub(crate) enum PeerLink {
    Quic {
        conn: Connection,
        seq: Arc<AtomicU32>,
    },
    WebSocket(crate::websocket::Sender),
}

impl PeerLink {
    pub(crate) fn quic(conn: Connection) -> Self {
        Self::Quic {
            conn,
            seq: Arc::new(AtomicU32::new(0)),
        }
    }

    pub(crate) fn close(&self, reason: &'static [u8]) {
        match self {
            Self::Quic { conn, .. } => conn.close(0u32.into(), reason),
            Self::WebSocket(sender) => sender.stop.cancel(),
        }
    }
}

pub(crate) struct RoomState {
    pub(crate) name: String,
    pub(crate) host_auth: Policy,
    pub(crate) client_auth: Policy,
    pub(crate) routes: Mutex<Routes>,
}
#[derive(Default)]
pub(crate) struct Routes {
    pub(crate) host: Option<PeerLink>,
    pub(crate) pairing: Option<removent_core::pairing_invitation::Advertisement>,
    pub(crate) clients: HashMap<u64, PeerLink>,
}

/// Per-connection token bucket; no unbounded IP/credential rate-limit tables.
pub(crate) struct Budget {
    rate: f64,
    available: f64,
    last: Instant,
}
impl Budget {
    pub(crate) fn new(rate: u64) -> Self {
        Self {
            rate: rate as f64,
            available: rate as f64,
            last: Instant::now(),
        }
    }
    pub(crate) fn allow(&mut self, bytes: usize) -> bool {
        let now = Instant::now();
        self.available = (self.available + now.duration_since(self.last).as_secs_f64() * self.rate)
            .min(self.rate);
        self.last = now;
        if self.available < bytes as f64 {
            return false;
        }
        self.available -= bytes as f64;
        true
    }
}

pub(crate) struct Registration {
    pub(crate) room: Arc<RoomState>,
    pub(crate) role: Role,
    pub(crate) id: u64,
    pub(crate) link: PeerLink,
}
impl Drop for Registration {
    fn drop(&mut self) {
        self.link.close(b"relay session ended");
        let mut routes = self.room.routes.lock().unwrap();
        match self.role {
            Role::Host => {
                routes.host = None;
                routes.pairing = None;
                for (_, peer) in routes.clients.drain() {
                    peer.close(b"host offline");
                }
            }
            Role::Client => {
                routes.clients.remove(&self.id);
            }
        }
    }
}

pub(crate) fn build_rooms(config: &ServerConfig) -> Result<Arc<HashMap<String, Arc<RoomState>>>> {
    Ok(Arc::new(
        config
            .rooms
            .iter()
            .map(|r| {
                Ok((
                    r.name.clone(),
                    Arc::new(RoomState {
                        name: r.name.clone(),
                        host_auth: Policy::new(&r.host_token_sha256, &r.host_public_keys)?,
                        client_auth: Policy::new(&r.client_token_sha256, &r.client_public_keys)?,
                        routes: Mutex::new(Routes::default()),
                    }),
                ))
            })
            .collect::<Result<HashMap<_, _>>>()?,
    ))
}

pub async fn serve(
    endpoint: Endpoint,
    config: ServerConfig,
    stop: CancellationToken,
) -> Result<()> {
    serve_inner(endpoint, None, config, stop).await
}

/// Serve both QUIC (UDP) and TLS 1.3 WebSocket (TCP) on the same room router so
/// hosts and clients whose ISP blocks or QoS-throttles UDP seamlessly fall back
/// to TCP without losing cross-carrier reachability.
pub async fn serve_dual(
    endpoint: Endpoint,
    tcp_listener: TcpListener,
    identity: removent_core::DeviceIdentity,
    config: ServerConfig,
    stop: CancellationToken,
) -> Result<()> {
    let mut tls = rustls::ServerConfig::builder_with_provider(Arc::new(
        rustls::crypto::aws_lc_rs::default_provider(),
    ))
    .with_safe_default_protocol_versions()?
    .with_no_client_auth()
    .with_single_cert(
        vec![rustls::pki_types::CertificateDer::from(
            identity.cert_der.clone(),
        )],
        rustls::pki_types::PrivatePkcs8KeyDer::from(identity.private_pkcs8_der()?).into(),
    )?;
    tls.alpn_protocols = vec![b"http/1.1".to_vec()];
    let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(tls));
    serve_inner(endpoint, Some((tcp_listener, acceptor)), config, stop).await
}

async fn serve_inner(
    endpoint: Endpoint,
    mut tcp_dual: Option<(TcpListener, tokio_rustls::TlsAcceptor)>,
    config: ServerConfig,
    stop: CancellationToken,
) -> Result<()> {
    config.validate()?;
    let rooms = build_rooms(&config)?;
    let permits = Arc::new(Semaphore::new(config.max_connections));
    let pending = Arc::new(AtomicUsize::new(0));
    let mut tasks = tokio::task::JoinSet::new();
    loop {
        tokio::select! {
            _ = stop.cancelled() => break,
            _ = tasks.join_next(), if !tasks.is_empty() => {},
            tcp_incoming = async {
                match tcp_dual.as_mut() {
                    Some((listener, _)) => listener.accept().await,
                    None => std::future::pending().await,
                }
            }, if tcp_dual.is_some() => {
                let Ok((socket, peer)) = tcp_incoming else { continue; };
                if !config.allows_ip(peer.ip()) { drop(socket); continue; }
                let Ok(permit) = permits.clone().try_acquire_owned() else { drop(socket); continue; };
                let acceptor = tcp_dual.as_ref().unwrap().1.clone();
                let rooms = rooms.clone();
                let cfg_clone = config.clone();
                let pending = pending.clone();
                tasks.spawn(async move {
                    let _permit = permit;
                    let _ = socket.set_nodelay(true);
                    if let Ok(Ok(tls_stream)) = tokio::time::timeout(AUTH_TIMEOUT, acceptor.accept(socket)).await {
                        let _ = crate::websocket::serve_stream(tls_stream, rooms, &cfg_clone, pending, false).await;
                    }
                });
            }
            incoming = endpoint.accept() => {
                let Some(incoming) = incoming else { break; };
                // Reject before TLS allocation; do not trust any application headers.
                if !config.allows_ip(incoming.remote_address().ip()) { incoming.refuse(); continue; }
                // QUIC Retry validates return routability before allocating TLS state.
                if !incoming.remote_address_validated() { let _ = incoming.retry(); continue; }
                let Ok(permit) = permits.clone().try_acquire_owned() else { incoming.refuse(); continue; };
                let rooms = rooms.clone();
                let limit = config.max_clients_per_room;
                let rate = config.max_bytes_per_second;
                tasks.spawn(async move {
                    let _permit = permit;
                    let work = async {
                        let conn = incoming.await?;
                        let (mut send, mut recv) = conn.accept_bi().await?;
                        let mut size = [0; 2];
                        recv.read_exact(&mut size).await?;
                        let size = u16::from_be_bytes(size) as usize;
                        ensure!(size <= 1024, "Invalid hello");
                        let mut bytes = vec![0; size];
                        recv.read_exact(&mut bytes).await?;
                        let hello: Hello = serde_json::from_slice(&bytes)?;
                        let key = decode_secret(&hello.public_key)?;
                        ensure!(hello.pairing.as_ref().is_none_or(|ad| hello.role == Role::Host && ad.valid()), "Invalid invitation");
                        let room = if hello.role == Role::Client && hello.room.starts_with("pair-") {
                            let matches: Vec<_> = rooms.values().filter(|r| {
                                let routes = r.routes.lock().unwrap();
                                routes.host.is_some() && routes.pairing.as_ref().is_some_and(|ad| ad.matches_room(&hello.room))
                            }).cloned().collect();
                            ensure!(matches.len() == 1, "Invitation unavailable");
                            matches[0].clone()
                        } else { rooms.get(&hello.room).ok_or_else(|| anyhow::anyhow!("Unauthorized"))?.clone() };
                        let policy = match hello.role { Role::Host => &room.host_auth, Role::Client => &room.client_auth };
                        policy.authorize(&hello.token, &key)?;
                        let nonce: [u8; 32] = rand::random();
                        send.write_all(&nonce).await?;
                        let mut proof = [0; 64];
                        recv.read_exact(&mut proof).await?;
                        auth::verify(&key, &auth::challenge_message(&hello.room, hello.role, &nonce), &proof)?;
                        let link = PeerLink::quic(conn.clone());
                        let id = {
                            let mut routes = room.routes.lock().unwrap();
                            match hello.role {
                                Role::Host => {
                                    ensure!(routes.host.is_none(), "Host already online");
                                    routes.host = Some(link.clone());
                                    routes.pairing = hello.pairing;
                                    0
                                }
                                Role::Client => {
                                    ensure!(routes.host.is_some(), "Host offline");
                                    ensure!(!hello.room.starts_with("pair-") || routes.pairing.as_ref().is_some_and(|ad| ad.matches_room(&hello.room)), "Invitation expired");
                                    ensure!(routes.clients.len() < limit, "Room full");
                                    let mut id = rand::random::<u64>();
                                    while id == 0 || routes.clients.contains_key(&id) { id = rand::random(); }
                                    routes.clients.insert(id, link.clone());
                                    id
                                }
                            }
                        };
                        let registration = Registration { room, role: hello.role, id, link };
                        send.write_all(&id.to_be_bytes()).await?;
                        if hello.role == Role::Client && hello.room.starts_with("pair-") {
                            let room = registration.room.name.as_bytes();
                            send.write_all(&[room.len() as u8]).await?;
                            send.write_all(room).await?;
                        }
                        send.finish()?;
                        Ok::<_, anyhow::Error>((registration, conn))
                    };
                    // Includes TLS, reading auth, and acknowledging registration.
                    if let Ok(Ok((registration, conn))) = tokio::time::timeout(AUTH_TIMEOUT, work).await {
                        let _ = forward(&registration, &conn, rate).await;
                    }
                    // Never log submitted tokens or deserialization errors.
                });
            }
        }
    }
    drop(tcp_dual);
    endpoint.close(0u32.into(), b"relay shutdown");
    tasks.abort_all();
    while tasks.join_next().await.is_some() {}
    Ok(())
}

pub(crate) async fn forward_from_ws_to_peer(
    target: &PeerLink,
    route: u64,
    payload: Bytes,
    raw_ws_frame: Bytes,
    multiplexed: bool,
) {
    match target {
        PeerLink::WebSocket(sender) => {
            if multiplexed {
                sender.try_forward(raw_ws_frame);
            } else {
                let _ = sender.raw(raw_ws_frame).await;
            }
        }
        PeerLink::Quic { conn, seq } => {
            if payload.is_empty() || payload.len() > wire::MAX_PACKET {
                return;
            }
            let chunk = conn
                .max_datagram_size()
                .unwrap_or(1200)
                .min(wire::MAX_PACKET + wire::HEADER)
                .saturating_sub(wire::HEADER);
            if chunk < 64 {
                return;
            }
            let s = seq.fetch_add(1, Ordering::Relaxed);
            for (i, part) in payload.chunks(chunk).enumerate() {
                let mut wire_pkt = BytesMut::with_capacity(wire::HEADER + part.len());
                wire_pkt.put_u64(route);
                wire_pkt.put_u32(s);
                wire_pkt.put_u16((i * chunk) as u16);
                wire_pkt.put_u16(payload.len() as u16);
                wire_pkt.extend_from_slice(part);
                let frozen = wire_pkt.freeze();
                if multiplexed {
                    if conn.send_datagram(frozen).is_err() {
                        break;
                    }
                } else if wire::forward(conn, frozen).await.is_err() {
                    break;
                }
            }
        }
    }
}

async fn forward(reg: &Registration, conn: &Connection, rate: u64) -> Result<()> {
    let mut budget = Budget::new(rate);
    let mut assembler = wire::Assembler::default();
    // The host link is stable for this controller's lifetime.
    let host = reg.room.routes.lock().unwrap().host.clone();
    loop {
        let packet = conn.read_datagram().await?;
        tokio::task::consume_budget().await;
        if packet.len() > wire::MAX_PACKET + wire::HEADER || !budget.allow(packet.len()) {
            continue;
        }
        let Some(id) = wire::route(&packet) else {
            continue;
        };
        let (target, multiplexed) = match reg.role {
            Role::Client => {
                if id != reg.id {
                    bail!("Invalid route");
                }
                (host.clone(), false)
            }
            Role::Host => {
                let routes = reg.room.routes.lock().unwrap();
                (routes.clients.get(&id).cloned(), routes.clients.len() > 1)
            }
        };
        match target {
            Some(PeerLink::Quic { conn: dst, .. }) => {
                // Fast QUIC->QUIC path: zero reassembly; re-fragment only if egress MTU is smaller.
                wire::forward_or_refragment(&dst, packet);
            }
            Some(PeerLink::WebSocket(sender)) => {
                // Cross-carrier QUIC->WebSocket bridge: reassemble wire fragments into full inner packet.
                if let Some((route, full_payload)) = assembler.receive(packet) {
                    let mut ws_frame = BytesMut::with_capacity(8 + full_payload.len());
                    ws_frame.put_u64(route);
                    ws_frame.extend_from_slice(&full_payload);
                    let frozen = ws_frame.freeze();
                    if multiplexed {
                        sender.try_forward(frozen);
                    } else {
                        let _ = sender.raw(frozen).await;
                    }
                }
            }
            None => {}
        }
    }
}
