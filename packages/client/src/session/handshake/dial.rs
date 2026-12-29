use super::*;

/// Stagger delay before launching native TLS 1.3 TCP concurrently when QUIC UDP
/// has not completed its handshake (cross-protocol Happy Eyeballs).
const DIRECT_TCP_FALLBACK_STAGGER: Duration = Duration::from_millis(350);

fn is_definitive_tls_reject(err: &removent_net::NetError) -> bool {
    match err {
        removent_net::NetError::Tls(msg) => {
            msg != "timed out" && msg != "Certificate connection timed out"
        }
        removent_net::NetError::Quinn(removent_net::quinn::ConnectionError::TransportError(te)) => {
            u64::from(te.code) & 0xff00 == 0x0100
        }
        _ => false,
    }
}

pub(super) async fn dial_rvp_dual_path(
    candidates: &[SocketAddr],
    identity: &DeviceIdentity,
    pin: removent_net::PinState,
    allow_tcp_fallback: bool,
    prefer_tcp: bool,
) -> Result<(RvpConnection, SocketAddr), removent_net::NetError> {
    let mk_ep = |target: SocketAddr, pin_override: removent_net::PinState| {
        let bind: SocketAddr = if target.is_ipv6() {
            "[::]:0".parse().unwrap()
        } else {
            "0.0.0.0:0".parse().unwrap()
        };
        removent_net::make_client_endpoint(bind, identity, pin_override).map(|(ep, _)| ep)
    };

    if !allow_tcp_fallback {
        let (_ep, qconn, addr) = removent_net::dial_quic_happy_eyeballs(
            candidates,
            "removent",
            Duration::from_secs(10),
            |target| mk_ep(target, pin.clone()),
        )
        .await?;
        return Ok((RvpConnection::new(qconn), addr));
    }

    if prefer_tcp {
        let tcp_fut = removent_net::connect_tcp_rvp(
            candidates,
            "removent",
            identity,
            pin.clone(),
            Duration::from_secs(10),
        );
        tokio::pin!(tcp_fut);
        match tokio::time::timeout(DIRECT_TCP_FALLBACK_STAGGER, &mut tcp_fut).await {
            Ok(Ok(winner)) => return Ok(winner),
            Ok(Err(e)) if is_definitive_tls_reject(&e) => return Err(e),
            Ok(Err(tcp_err)) => {
                return removent_net::dial_quic_happy_eyeballs(
                    candidates,
                    "removent",
                    Duration::from_secs(10),
                    |target| mk_ep(target, pin.clone()),
                )
                .await
                .map(|(_ep, q, addr)| (RvpConnection::new(q), addr))
                .map_err(|_| tcp_err);
            }
            Err(_stagger) => {
                let quic_fut = async {
                    let (_ep, q, addr) = removent_net::dial_quic_happy_eyeballs(
                        candidates,
                        "removent",
                        Duration::from_secs(10),
                        |target| mk_ep(target, pin.clone()),
                    )
                    .await?;
                    Ok::<_, removent_net::NetError>((RvpConnection::new(q), addr))
                };
                tokio::pin!(quic_fut);
                let mut tcp_done = false;
                let mut quic_done = false;
                let mut saved_err: Option<removent_net::NetError> = None;
                loop {
                    tokio::select! {
                        biased;
                        res = &mut tcp_fut, if !tcp_done => {
                            tcp_done = true;
                            match res {
                                Ok(w) => return Ok(w),
                                Err(e) if is_definitive_tls_reject(&e) => return Err(e),
                                Err(e) => {
                                    if quic_done { return Err(saved_err.unwrap_or(e)); }
                                    saved_err = Some(e);
                                }
                            }
                        }
                        res = &mut quic_fut, if !quic_done => {
                            quic_done = true;
                            match res {
                                Ok(w) => return Ok(w),
                                Err(e) if is_definitive_tls_reject(&e) => return Err(e),
                                Err(e) => {
                                    if tcp_done { return Err(saved_err.unwrap_or(e)); }
                                    saved_err = Some(e);
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    // Default staggered race: launch QUIC at t=0ms; only start native TLS-1.3 TCP
    // if QUIC has not completed handshake within 350ms or fails at the UDP transport layer.
    let quic_fut = async {
        let (_ep, q, addr) = removent_net::dial_quic_happy_eyeballs(
            candidates,
            "removent",
            Duration::from_secs(10),
            |target| mk_ep(target, pin.clone()),
        )
        .await?;
        Ok::<_, removent_net::NetError>((RvpConnection::new(q), addr))
    };
    tokio::pin!(quic_fut);

    match tokio::time::timeout(DIRECT_TCP_FALLBACK_STAGGER, &mut quic_fut).await {
        Ok(Ok(winner)) => return Ok(winner),
        Ok(Err(e)) if is_definitive_tls_reject(&e) => return Err(e),
        Ok(Err(quic_err)) => {
            return removent_net::connect_tcp_rvp(
                candidates,
                "removent",
                identity,
                pin.clone(),
                Duration::from_secs(10),
            )
            .await
            .map_err(|_| quic_err);
        }
        Err(_stagger) => {}
    }

    let tcp_fut = removent_net::connect_tcp_rvp(
        candidates,
        "removent",
        identity,
        pin.clone(),
        Duration::from_secs(10),
    );
    tokio::pin!(tcp_fut);
    let mut quic_done = false;
    let mut tcp_done = false;
    let mut quic_err_saved: Option<removent_net::NetError> = None;

    loop {
        tokio::select! {
            biased;
            q_res = &mut quic_fut, if !quic_done => {
                quic_done = true;
                match q_res {
                    Ok(winner) => return Ok(winner),
                    Err(e) if is_definitive_tls_reject(&e) => return Err(e),
                    Err(e) => {
                        if tcp_done {
                            return Err(e);
                        }
                        quic_err_saved = Some(e);
                    }
                }
            }
            t_res = &mut tcp_fut, if !tcp_done => {
                tcp_done = true;
                match t_res {
                    Ok(winner) => {
                        tracing::info!(
                            addr = %winner.1,
                            "QUIC UDP stalled past 350ms; established session over native TLS 1.3 TCP fallback"
                        );
                        return Ok(winner);
                    }
                    Err(e) if is_definitive_tls_reject(&e) => return Err(e),
                    Err(tcp_err) => {
                        if quic_done {
                            return Err(quic_err_saved.unwrap_or(tcp_err));
                        }
                    }
                }
            }
        }
    }
}

pub(super) fn is_transient_handshake_error(err: &ConnectError) -> bool {
    match err {
        ConnectError::Net(net_err) => match net_err {
            removent_net::NetError::Timeout | removent_net::NetError::Io(_) => true,
            removent_net::NetError::Quinn(qe) => match qe {
                removent_net::quinn::ConnectionError::TimedOut
                | removent_net::quinn::ConnectionError::Reset
                | removent_net::quinn::ConnectionError::LocallyClosed
                | removent_net::quinn::ConnectionError::CidsExhausted => true,
                // TLS crypto alerts occupy QUIC transport error codes 0x0100..=0x01ff:
                // never retry a certificate/TLS rejection.
                removent_net::quinn::ConnectionError::TransportError(te) => {
                    u64::from(te.code) & 0xff00 != 0x0100
                }
                removent_net::quinn::ConnectionError::ApplicationClosed(_)
                | removent_net::quinn::ConnectionError::VersionMismatch
                | removent_net::quinn::ConnectionError::ConnectionClosed(_) => false,
            },
            removent_net::NetError::Tls(_)
            | removent_net::NetError::Handshake(_)
            | removent_net::NetError::Framing(_)
            | removent_net::NetError::VersionMismatch { .. }
            | removent_net::NetError::Discovery(_)
            | removent_net::NetError::Pairing(_)
            | removent_net::NetError::Rejected(_)
            | removent_net::NetError::Endpoint(_) => false,
        },
        ConnectError::Timeout("NegotiateOffer" | "final NegotiateReply") => true,
        ConnectError::Timeout(_) | ConnectError::Rejected(_) | ConnectError::Pairing(_) => false,
    }
}

pub(crate) async fn expect_msg(
    source: &mut ControlSource,
    what: &'static str,
    timeout: Duration,
    pred: impl Fn(&ControlMsg) -> bool + Copy,
) -> Result<ControlMsg, ConnectError> {
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        let item = tokio::time::timeout_at(deadline, source.next())
            .await
            .map_err(|_| ConnectError::Timeout(what))?
            .transpose()
            .map_err(ConnectError::Net)?
            .ok_or(ConnectError::Timeout(what))?;
        if let ControlItem::Msg(m) = item {
            if let ControlMsg::Error { code, .. } = *m {
                return Err(ConnectError::Rejected(code.message().into()));
            }
            if pred(&m) {
                return Ok(*m);
            }
        }
    }
}

pub(super) async fn probe_local_codec_features() -> u64 {
    #[cfg(windows)]
    {
        use removent_proto::feature_bits::{H264_ONLY, HEVC_WITH_FALLBACK};
        let hevc_probe =
            tokio::task::spawn_blocking(|| removent_media_codec::hevc_hardware_support().0);
        let hevc = matches!(
            tokio::time::timeout(Duration::from_secs(2), hevc_probe).await,
            Ok(Ok(true))
        );
        H264_ONLY | if hevc { HEVC_WITH_FALLBACK } else { 0 }
    }
    #[cfg(not(windows))]
    {
        if cfg!(target_vendor = "apple") || removent_media_codec::hevc_hardware_support().0 {
            0
        } else {
            removent_proto::feature_bits::H264_ONLY
        }
    }
}

pub(super) async fn dial_single_quic(
    ep: &removent_net::quinn::Endpoint,
    addr: SocketAddr,
) -> Result<RvpConnection, ConnectError> {
    let mut attempt = 0;
    loop {
        match ep.connect(addr, "removent") {
            Ok(connecting) => {
                let qconn = connecting
                    .await
                    .map_err(|e| ConnectError::Rejected(format!("quinn: {e}")))?;
                return Ok(removent_net::RvpConnection::new(qconn));
            }
            Err(e) => {
                attempt += 1;
                if attempt > 50 {
                    return Err(ConnectError::Rejected(format!("connect: {e}")));
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        }
    }
}
