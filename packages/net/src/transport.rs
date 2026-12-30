//! QUIC endpoint construction (quinn + the TLS config above) and transport parameters.

use crate::error::{NetError, Result};
use crate::tls::{PinState, client_config, server_config};
use removent_core::DeviceIdentity;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

pub(crate) const DATAGRAM_SEND_CAPACITY: usize = 256 * 1024;

/// QUIC parameters (protocol.md §7.2): idle 10s / keep-alive 2s.
fn transport_config() -> Result<quinn::TransportConfig> {
    let mut tc = quinn::TransportConfig::default();
    let idle = quinn::IdleTimeout::try_from(Duration::from_secs(10))
        .map_err(|e| NetError::Endpoint(e.to_string()))?;
    tc.max_idle_timeout(Some(idle));
    tc.keep_alive_interval(Some(Duration::from_millis(1500)));
    // Reduce Quinn's default 333ms initial RTT estimate (1000ms initial PTO) to
    // 100ms (300ms initial PTO) so a dropped Initial/Handshake UDP packet on an
    // unstable network recovers 3.3x faster; updates on the first measured ACK.
    tc.initial_rtt(Duration::from_millis(100));
    // Default Quinn permits ~10 MB of unacknowledged application data. On a
    // 2 Mbps uplink that can hide tens of seconds of stale video from adaptation.
    tc.send_window(512 * 1024);
    // Bounded RFC 9221 QUIC DATAGRAM buffers for real-time FEC video delta frames.
    tc.datagram_receive_buffer_size(Some(512 * 1024));
    tc.datagram_send_buffer_size(DATAGRAM_SEND_CAPACITY);
    // Loss-based congestion control compounds badly inside a lossy relay
    // tunnel. Estimate delivery rate/RTT while retaining QUIC pacing and bounds.
    tc.congestion_controller_factory(Arc::new(crate::ack_rate::Factory));
    // Bound inner QUIC MTU below typical 1400-1500B WAN outer QUIC DATAGRAM
    // capacity (leaving room for the 16-byte relay tunnel header) so inner
    // packets traverse QUIC relays unfragmented instead of splitting in two.
    let mut mtud = quinn::MtuDiscoveryConfig::default();
    mtud.upper_bound(1320);
    tc.mtu_discovery_config(Some(mtud));
    Ok(tc)
}

pub fn make_client_endpoint(
    bind_addr: SocketAddr,
    identity: &DeviceIdentity,
    pin: PinState,
) -> Result<(quinn::Endpoint, PinState)> {
    let mut ep =
        quinn::Endpoint::client(bind_addr).map_err(|e| NetError::Endpoint(e.to_string()))?;
    let qcc =
        quinn::crypto::rustls::QuicClientConfig::try_from(client_config(identity, pin.clone())?)
            .map_err(|e| NetError::Tls(e.to_string()))?;
    let mut cfg = quinn::ClientConfig::new(Arc::new(qcc));
    cfg.transport_config(Arc::new(transport_config()?));
    ep.set_default_client_config(cfg);
    Ok((ep, pin))
}

pub fn make_server_endpoint(
    listen_addr: SocketAddr,
    identity: &DeviceIdentity,
    pin: PinState,
) -> Result<(quinn::Endpoint, PinState)> {
    let mut sc = quinn::ServerConfig::with_crypto(Arc::new(
        quinn::crypto::rustls::QuicServerConfig::try_from(server_config(identity, pin.clone())?)
            .map_err(|e| NetError::Tls(e.to_string()))?,
    ));
    sc.transport_config(Arc::new(transport_config()?));
    let ep =
        quinn::Endpoint::server(sc, listen_addr).map_err(|e| NetError::Endpoint(e.to_string()))?;
    Ok((ep, pin))
}

/// Bind a same-port mutual-TLS 1.3 TCP listener for native RVP-over-TCP fallback
/// when UDP/QUIC is blocked or throttled by ISP QoS.
pub async fn make_tcp_server_listener(
    listen_addr: SocketAddr,
    identity: &DeviceIdentity,
    pin: PinState,
) -> Result<(tokio::net::TcpListener, tokio_rustls::TlsAcceptor, PinState)> {
    let tls_cfg = server_config(identity, pin.clone())?;
    let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(tls_cfg));
    let listener = tokio::net::TcpListener::bind(listen_addr)
        .await
        .map_err(NetError::Io)?;
    Ok((listener, acceptor, pin))
}

/// Accept an inbound TCP connection, enable `TCP_NODELAY`, complete mutual-TLS 1.3
/// (`ALPN_RVP1`), and wrap it in a priority-multiplexed [`crate::RvpConnection`].
pub async fn accept_tcp_connection(
    tcp: tokio::net::TcpStream,
    acceptor: &tokio_rustls::TlsAcceptor,
) -> Result<crate::RvpConnection> {
    configure_tcp(&tcp);
    let tls_stream = tokio::time::timeout(Duration::from_secs(10), acceptor.accept(tcp))
        .await
        .map_err(|_| NetError::Timeout)?
        .map_err(|e| NetError::Tls(e.to_string()))?;
    let (_, server_conn) = tls_stream.get_ref();
    if server_conn.alpn_protocol() != Some(crate::tls::ALPN_RVP1) {
        return Err(NetError::Tls(
            "unexpected ALPN on RVP TCP connection".into(),
        ));
    }
    let certs = server_conn
        .peer_certificates()
        .map(|c| c.to_vec())
        .unwrap_or_default();
    let mux = crate::tcp_mux::TcpMuxConnection::new(tls_stream, true, certs);
    Ok(crate::RvpConnection::from_tcp(mux))
}

/// Dial an outbound RVP connection over native mutual-TLS 1.3 TCP using RFC 8305
/// Happy Eyeballs dual-stack racing and `TCP_NODELAY`.
pub async fn connect_tcp_rvp(
    addrs: &[SocketAddr],
    server_name: &str,
    identity: &DeviceIdentity,
    pin: PinState,
    timeout: Duration,
) -> Result<(crate::RvpConnection, SocketAddr)> {
    let deadline = tokio::time::Instant::now() + timeout;
    let (tcp, chosen_addr) = crate::happy_eyeballs::dial_tcp_happy_eyeballs(addrs, timeout)
        .await
        .map_err(NetError::Io)?;
    configure_tcp(&tcp);
    let tls_cfg = client_config(identity, pin)?;
    let connector = tokio_rustls::TlsConnector::from(Arc::new(tls_cfg));
    let sni = rustls::pki_types::ServerName::try_from(server_name.to_owned())
        .map_err(|e| NetError::Tls(e.to_string()))?;
    let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
    if remaining.is_zero() {
        return Err(NetError::Timeout);
    }
    let tls_stream = tokio::time::timeout(remaining, connector.connect(sni, tcp))
        .await
        .map_err(|_| NetError::Timeout)?
        .map_err(|e| NetError::Tls(e.to_string()))?;
    let (_, client_conn) = tls_stream.get_ref();
    let certs = client_conn
        .peer_certificates()
        .map(|c| c.to_vec())
        .unwrap_or_default();
    let mux = crate::tcp_mux::TcpMuxConnection::new(tls_stream, false, certs);
    Ok((crate::RvpConnection::from_tcp(mux), chosen_addr))
}

/// Limit unsent bytes without capping TCP's congestion window or receive window.
/// This is only a wakeup hint on some platforms. The portable application budget
/// remains authoritative for media admission.
fn configure_tcp(tcp: &tokio::net::TcpStream) {
    let _ = tcp.set_nodelay(true);
    #[cfg(any(target_vendor = "apple", target_os = "linux", target_os = "android"))]
    {
        use std::os::fd::AsRawFd;
        #[cfg(target_vendor = "apple")]
        const LOWAT: libc::c_int = 0x201; // XNU <netinet/tcp.h> TCP_NOTSENT_LOWAT
        #[cfg(not(target_vendor = "apple"))]
        const LOWAT: libc::c_int = libc::TCP_NOTSENT_LOWAT;
        let bytes: u32 = 16 * 1024;
        // SAFETY: the socket and the four-byte option live through setsockopt.
        let result = unsafe {
            libc::setsockopt(
                tcp.as_raw_fd(),
                libc::IPPROTO_TCP,
                LOWAT,
                std::ptr::from_ref(&bytes).cast(),
                std::mem::size_of_val(&bytes) as libc::socklen_t,
            )
        };
        if result != 0 {
            tracing::debug!(error = %std::io::Error::last_os_error(), "TCP unsent low water mark unavailable");
        }
    }
}
