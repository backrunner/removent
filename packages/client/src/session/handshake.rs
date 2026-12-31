use super::*;

mod dial;

pub(super) use dial::expect_msg;
use dial::{
    dial_rvp_dual_path, dial_single_quic, is_transient_handshake_error, probe_local_codec_features,
};

/// Default negotiation wait timeout.
pub(super) const NEGOTIATE_TIMEOUT: Duration = Duration::from_secs(15);
/// Known-peer admission prompt wait budget (30s host prompt + 15s margin).
const KNOWN_ADMISSION_TIMEOUT: Duration = Duration::from_secs(45);
/// SessionAccept wait timeout when interactive pairing/authentication is active
/// (PIN entry up to 300s + host admission prompt 30s + margin, protocol.md §4.4).
pub(super) const ADMISSION_TIMEOUT: Duration = Duration::from_secs(360);
/// Bounded window for idempotent pre-authentication handshake retries on flaky links.
const TRANSIENT_RETRY_WINDOW: Duration = Duration::from_secs(10);
const TRANSIENT_RETRY_DELAYS_MS: [u64; 2] = [150, 400];

/// Establish a full session. When `resume_token` is Some, takes the quick-resume path
/// (no PIN input needed) — but only if the host explicitly accepted the token;
/// a rejected token falls back to full negotiation.
#[allow(clippy::too_many_arguments)]
pub async fn connect_session(
    ep: removent_net::quinn::Endpoint,
    addr: SocketAddr,
    identity: &DeviceIdentity,
    cfg: ClientConfig,
    resume_token: Option<[u8; 16]>,
    prev_ack: Option<NegotiateAck>,
    pin_request: Option<PinRequest>,
) -> Result<ClientSession, ConnectError> {
    connect_session_with_confirmation(
        ep,
        addr,
        identity,
        cfg,
        resume_token,
        prev_ack,
        pin_request,
        None,
    )
    .await
}

/// Establish a session across one or more resolved candidate addresses using
/// RFC 8305 Happy Eyeballs v2 dual-stack racing + 350ms staggered QUIC-to-TCP
/// fallback, plus idempotent transient-loss handshake retries.
/// Returns `(ClientSession, winning_address)`.
#[allow(clippy::too_many_arguments)]
pub async fn connect_session_happy_eyeballs(
    addrs: &[SocketAddr],
    pin: removent_net::PinState,
    identity: &DeviceIdentity,
    cfg: ClientConfig,
    resume_token: Option<[u8; 16]>,
    prev_ack: Option<NegotiateAck>,
    pin_request: Option<PinRequest>,
    confirmation: Option<removent_net::CertificateConfirmation>,
) -> Result<(ClientSession, SocketAddr), ConnectError> {
    connect_session_dual_path(
        addrs,
        pin,
        identity,
        cfg,
        resume_token,
        prev_ack,
        pin_request,
        confirmation,
        true,
        false,
    )
    .await
}

/// Establish a session with explicit control over direct native TLS-1.3 TCP
/// fallback (`allow_tcp_fallback`) and initial TCP preference (`prefer_tcp`,
/// set when a live QUIC session hot-migrates away from ISP UDP QoS).
#[allow(clippy::too_many_arguments)]
pub async fn connect_session_dual_path(
    addrs: &[SocketAddr],
    pin: removent_net::PinState,
    identity: &DeviceIdentity,
    cfg: ClientConfig,
    resume_token: Option<[u8; 16]>,
    prev_ack: Option<NegotiateAck>,
    pin_request: Option<PinRequest>,
    confirmation: Option<removent_net::CertificateConfirmation>,
    allow_tcp_fallback: bool,
    prefer_tcp: bool,
) -> Result<(ClientSession, SocketAddr), ConnectError> {
    let candidates = removent_net::interleave_happy_eyeballs(addrs.iter().copied());
    let Some(&primary) = candidates.first() else {
        return Err(ConnectError::Rejected(
            "no target addresses resolved".into(),
        ));
    };
    let mk_ep = |target: SocketAddr, pin_override: removent_net::PinState| {
        let bind: SocketAddr = if target.is_ipv6() {
            "[::]:0".parse().unwrap()
        } else {
            "0.0.0.0:0".parse().unwrap()
        };
        removent_net::make_client_endpoint(bind, identity, pin_override).map(|(ep, _)| ep)
    };

    let mut effective_prefer_tcp = prefer_tcp;
    let mut initial_confirmed: Option<(RvpConnection, SocketAddr)> = None;
    let mut confirmed_fp: Option<[u8; 32]> = None;

    if let Some(confirmation) = confirmation {
        let ep = mk_ep(primary, pin.clone())?;
        if allow_tcp_fallback {
            let (conn, chosen) = removent_net::confirm_rvp_peer(
                &ep,
                &candidates,
                "removent",
                identity,
                pin.clone(),
                effective_prefer_tcp,
                confirmation,
            )
            .await?;
            effective_prefer_tcp |= conn.is_tcp();
            confirmed_fp = conn.peer_fingerprint();
            initial_confirmed = Some((conn, chosen));
        } else {
            let qconn =
                removent_net::confirm_quic_peer(&ep, primary, "removent", confirmation).await?;
            let conn = RvpConnection::new(qconn);
            confirmed_fp = conn.peer_fingerprint();
            initial_confirmed = Some((conn, primary));
        }
    }

    let effective_pin = match confirmed_fp {
        Some(fp) => removent_net::PinState::new([fp], false),
        None => pin,
    };

    let codec_features = probe_local_codec_features().await;
    let prompt_invoked = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let shared_pin_req = Arc::new(Mutex::new(pin_request));
    let retry_deadline = Instant::now() + TRANSIENT_RETRY_WINDOW;
    let mut attempt_idx = 0usize;

    loop {
        let attempt_started = Instant::now();
        let (conn, win_addr) = if let Some(pair) = initial_confirmed.take() {
            pair
        } else {
            match dial_rvp_dual_path(
                &candidates,
                identity,
                effective_pin.clone(),
                allow_tcp_fallback,
                effective_prefer_tcp,
            )
            .await
            {
                Ok(v) => v,
                Err(net_err) => {
                    let err = ConnectError::Net(net_err);
                    if attempt_idx < TRANSIENT_RETRY_DELAYS_MS.len()
                        && cfg.pairing_code.is_none()
                        && !prompt_invoked.load(std::sync::atomic::Ordering::Acquire)
                        && is_transient_handshake_error(&err)
                        && attempt_started.elapsed() < Duration::from_secs(8)
                        && Instant::now() < retry_deadline
                    {
                        let delay = Duration::from_millis(TRANSIENT_RETRY_DELAYS_MS[attempt_idx]);
                        attempt_idx += 1;
                        tokio::time::sleep(delay).await;
                        continue;
                    }
                    return Err(err);
                }
            }
        };

        let was_quic = !conn.is_tcp();
        let res = negotiate_on_connection(
            conn,
            identity,
            &cfg,
            codec_features,
            resume_token,
            prev_ack.clone(),
            &shared_pin_req,
            &prompt_invoked,
        )
        .await;
        match res {
            Ok(session) => return Ok((session, win_addr)),
            Err(err) => {
                if attempt_idx < TRANSIENT_RETRY_DELAYS_MS.len()
                    && cfg.pairing_code.is_none()
                    && !prompt_invoked.load(std::sync::atomic::Ordering::Acquire)
                    && is_transient_handshake_error(&err)
                    && attempt_started.elapsed() < Duration::from_secs(8)
                    && Instant::now() < retry_deadline
                {
                    if allow_tcp_fallback && was_quic {
                        effective_prefer_tcp = true;
                    }
                    let delay = Duration::from_millis(TRANSIENT_RETRY_DELAYS_MS[attempt_idx]);
                    attempt_idx += 1;
                    tokio::time::sleep(delay).await;
                    continue;
                }
                return Err(err);
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub async fn connect_session_with_confirmation(
    ep: removent_net::quinn::Endpoint,
    addr: SocketAddr,
    identity: &DeviceIdentity,
    cfg: ClientConfig,
    resume_token: Option<[u8; 16]>,
    prev_ack: Option<NegotiateAck>,
    pin_request: Option<PinRequest>,
    confirmation: Option<removent_net::CertificateConfirmation>,
) -> Result<ClientSession, ConnectError> {
    #[cfg(windows)]
    let hevc_probe =
        tokio::task::spawn_blocking(|| removent_media_codec::hevc_hardware_support().0);

    let mut initial_conn = if let Some(confirmation) = confirmation {
        Some((
            RvpConnection::new(
                removent_net::confirm_quic_peer(&ep, addr, "removent", confirmation).await?,
            ),
            true,
        ))
    } else {
        None
    };
    let confirmed_fp = initial_conn
        .as_ref()
        .and_then(|(c, _)| c.peer_fingerprint());

    #[cfg(windows)]
    let codec_features = {
        use removent_proto::feature_bits::{H264_ONLY, HEVC_WITH_FALLBACK};
        let hevc = matches!(
            tokio::time::timeout(Duration::from_secs(2), hevc_probe).await,
            Ok(Ok(true))
        );
        H264_ONLY | if hevc { HEVC_WITH_FALLBACK } else { 0 }
    };
    #[cfg(not(windows))]
    let codec_features = probe_local_codec_features().await;

    let prompt_invoked = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let shared_pin_req = Arc::new(Mutex::new(pin_request));
    let retry_deadline = Instant::now() + TRANSIENT_RETRY_WINDOW;
    let mut attempt_idx = 0usize;

    loop {
        let attempt_started = Instant::now();
        let conn = if let Some((c, _)) = initial_conn.take() {
            c
        } else {
            let c = dial_single_quic(&ep, addr).await?;
            if let Some(expected_fp) = confirmed_fp
                && c.peer_fingerprint() != Some(expected_fp)
            {
                c.inner().close(0u32.into(), b"certificate changed");
                return Err(ConnectError::Net(removent_net::NetError::Tls(
                    "Certificate changed after confirmation".into(),
                )));
            }
            c
        };

        let res = negotiate_on_connection(
            conn,
            identity,
            &cfg,
            codec_features,
            resume_token,
            prev_ack.clone(),
            &shared_pin_req,
            &prompt_invoked,
        )
        .await;
        match res {
            Ok(session) => return Ok(session),
            Err(err) => {
                if attempt_idx < TRANSIENT_RETRY_DELAYS_MS.len()
                    && cfg.pairing_code.is_none()
                    && !prompt_invoked.load(std::sync::atomic::Ordering::Acquire)
                    && is_transient_handshake_error(&err)
                    && attempt_started.elapsed() < Duration::from_secs(8)
                    && Instant::now() < retry_deadline
                {
                    let delay = Duration::from_millis(TRANSIENT_RETRY_DELAYS_MS[attempt_idx]);
                    attempt_idx += 1;
                    tokio::time::sleep(delay).await;
                    continue;
                }
                return Err(err);
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn negotiate_on_connection(
    conn: RvpConnection,
    identity: &DeviceIdentity,
    cfg: &ClientConfig,
    codec_features: u64,
    resume_token: Option<[u8; 16]>,
    prev_ack: Option<NegotiateAck>,
    shared_pin_req: &Arc<Mutex<Option<PinRequest>>>,
    prompt_invoked: &Arc<std::sync::atomic::AtomicBool>,
) -> Result<ClientSession, ConnectError> {
    let peer_fp_full = conn
        .peer_fingerprint()
        .map(hex_encode)
        .ok_or_else(|| ConnectError::Rejected("peer fingerprint missing".into()))?;

    let (server_ack, mut sink, mut source) = conn
        .connect_handshake(HandshakeClient {
            magic: removent_proto::MAGIC,
            proto_version: removent_proto::PROTO_VERSION,
            feature_bits: codec_features
                | removent_proto::feature_bits::SOFTWARE_AV1
                | removent_proto::feature_bits::AUTH_METHODS
                | removent_proto::feature_bits::SYSTEM_ACCOUNT_AUTH
                | removent_proto::feature_bits::DYNAMIC_VIDEO
                | removent_proto::feature_bits::AUTOMATION_HANDOVER
                | removent_proto::feature_bits::AUTOMATION_DRIVER
                | removent_proto::feature_bits::AUTOMATION
                | removent_proto::feature_bits::MOBILE_HOST
                | removent_proto::feature_bits::TRACKPAD_GESTURES
                | removent_proto::feature_bits::MEDIA_PAUSE
                | removent_proto::feature_bits::NETWORK_HINT
                | removent_proto::feature_bits::GAMEPAD
                | removent_proto::feature_bits::LOCAL_GAMEPAD
                | removent_proto::feature_bits::INTERACTIVE_TRANSPORT
                | cfg.video_quality.to_fast_feature_bits()
                | if cfg.pairing_code.is_some() {
                    removent_proto::feature_bits::PAIRING_INVITATION
                } else {
                    0
                },
            hello: Hello {
                app_version: removent_core::APP_VERSION.to_string(),
                device_name: cfg.device_name.clone(),
                os_version: platform_version(),
                caps: cfg.caps,
                resume_token,
            },
        })
        .await?;

    let fast_start = server_ack.feature_bits & removent_proto::feature_bits::FAST_START != 0;
    let resume_accepted = cfg.pairing_code.is_none()
        && resume_token.is_some()
        && server_ack.resume_accepted == Some(true);
    let needs_pairing = !resume_accepted && (!server_ack.peer_known || cfg.pairing_code.is_some());

    let mut pairing_rx: Option<oneshot::Receiver<Result<(), String>>> = None;
    let mut pairing_task: Option<AbortOnDrop> = None;
    if needs_pairing {
        let user_prompt = shared_pin_req.lock().unwrap().take();
        let flag = prompt_invoked.clone();
        let pin_request: PinRequest = match user_prompt {
            Some(cb) => Box::new(move |mode, tx| {
                flag.store(true, std::sync::atomic::Ordering::Release);
                cb(mode, tx);
            }),
            None if cfg.pairing_code.is_some() => Box::new(|_, _| {}),
            None => {
                return Err(ConnectError::Pairing(
                    "Authentication required; reconnect and enter the host credential".into(),
                ));
            }
        };
        let (handle, rx) = spawn_pairing_initiator(
            conn.clone(),
            identity,
            identity.fingerprint_hex(),
            peer_fp_full,
            pin_request,
            cfg.pairing_code.clone(),
            cfg.host_identity_verified,
        );
        pairing_rx = Some(rx);
        pairing_task = Some(AbortOnDrop(handle));
    }

    if !fast_start {
        if server_ack.feature_bits & removent_proto::feature_bits::DYNAMIC_VIDEO != 0
            && let Err(e) = sink
                .send(ControlMsg::VideoPreferences {
                    quality: cfg.video_quality,
                })
                .await
            && !matches!(e, removent_net::NetError::Io(ref io) if io.kind() == std::io::ErrorKind::BrokenPipe)
        {
            return Err(ConnectError::Net(e));
        }
        if let Err(e) = sink
            .send(ControlMsg::SessionRequest { caps: cfg.caps })
            .await
            && !matches!(e, removent_net::NetError::Io(ref io) if io.kind() == std::io::ErrorKind::BrokenPipe)
        {
            return Err(ConnectError::Net(e));
        }
    }

    async fn take_pairing_error(
        rx: &mut Option<oneshot::Receiver<Result<(), String>>>,
    ) -> Option<String> {
        let rx = rx.take()?;
        match tokio::time::timeout(Duration::from_millis(500), rx).await {
            Ok(Ok(Err(pe))) => Some(pe),
            _ => None,
        }
    }

    let accept_timeout = if resume_accepted {
        NEGOTIATE_TIMEOUT
    } else if needs_pairing {
        ADMISSION_TIMEOUT
    } else {
        KNOWN_ADMISSION_TIMEOUT
    };
    let response = {
        let wait = expect_msg(&mut source, "SessionAccept", accept_timeout, |m| {
            matches!(
                m,
                ControlMsg::SessionAccept | ControlMsg::SessionReject { .. }
            )
        });
        tokio::pin!(wait);
        if let Some(rx) = pairing_rx.as_mut() {
            tokio::select! {
                result = &mut wait => result,
                result = rx => {
                    pairing_rx = None;
                    match result {
                        Ok(Ok(())) => wait.await,
                        Ok(Err(error)) => return Err(ConnectError::Pairing(error)),
                        Err(_) => return Err(ConnectError::Pairing("Authentication was cancelled".into())),
                    }
                }
            }
        } else {
            wait.await
        }
    };
    let resp = match response {
        Ok(m) => m,
        Err(e) => {
            if let Some(pe) = take_pairing_error(&mut pairing_rx).await {
                return Err(ConnectError::Pairing(pe));
            }
            return Err(e);
        }
    };
    match resp {
        ControlMsg::SessionReject { reason } => {
            if !matches!(reason, removent_proto::RejectReason::Busy)
                && let Some(pe) = take_pairing_error(&mut pairing_rx).await
            {
                return Err(ConnectError::Pairing(pe));
            }
            return Err(ConnectError::Rejected(format!("{reason:?}")));
        }
        ControlMsg::SessionAccept if resume_accepted => {
            if fast_start {
                let final_ack = expect_msg(
                    &mut source,
                    "final NegotiateReply",
                    NEGOTIATE_TIMEOUT,
                    |m| matches!(m, ControlMsg::NegotiateReply { .. }),
                )
                .await?;
                let ControlMsg::NegotiateReply { ack } = final_ack else {
                    unreachable!()
                };
                return build_session(
                    conn,
                    sink,
                    source,
                    *ack,
                    ClientConfig {
                        native_video: cfg.native_video,
                        video_quality: cfg.video_quality,
                        host_identity_verified: cfg.host_identity_verified,
                        pairing_code: cfg.pairing_code.clone(),
                        device_name: cfg.device_name.clone(),
                        caps: cfg.caps,
                        local_clip: cfg.local_clip.clone(),
                    },
                    server_ack.feature_bits,
                );
            } else if let Some(prev_ack) = prev_ack {
                return build_session(
                    conn,
                    sink,
                    source,
                    prev_ack,
                    ClientConfig {
                        native_video: cfg.native_video,
                        video_quality: cfg.video_quality,
                        host_identity_verified: cfg.host_identity_verified,
                        pairing_code: cfg.pairing_code.clone(),
                        device_name: cfg.device_name.clone(),
                        caps: cfg.caps,
                        local_clip: cfg.local_clip.clone(),
                    },
                    server_ack.feature_bits,
                );
            }
        }
        ControlMsg::SessionAccept => {}
        _ => unreachable!(),
    }

    if let Some(rx) = pairing_rx.take() {
        tokio::time::timeout(Duration::from_secs(15), rx)
            .await
            .map_err(|_| ConnectError::Timeout("authentication confirmation"))?
            .map_err(|_| ConnectError::Pairing("Authentication was cancelled".into()))?
            .map_err(ConnectError::Pairing)?;
    }
    drop(pairing_task.take());

    let offer = expect_msg(&mut source, "NegotiateOffer", NEGOTIATE_TIMEOUT, |m| {
        matches!(m, ControlMsg::NegotiateOffer { .. })
    })
    .await?;
    let ControlMsg::NegotiateOffer { n } = offer else {
        unreachable!()
    };
    let mut n = *n;
    let (w, h) = n
        .displays
        .iter()
        .find(|d| d.id == n.selected_display)
        .map(|d| cfg.video_quality.fit_dimensions(d.w_px, d.h_px))
        .unwrap_or_else(|| cfg.video_quality.max_dimensions());
    n.video.limit_h264(w, h);

    if !fast_start {
        sink.send(ControlMsg::NegotiateReply {
            ack: Box::new(NegotiateAck {
                video: n.video,
                audio: removent_proto::AudioParams {
                    enabled: cfg.caps.audio && n.audio.enabled,
                    ..n.audio
                },
                resume_token: None,
            }),
        })
        .await?;
    }

    let final_ack = expect_msg(
        &mut source,
        "final NegotiateReply",
        NEGOTIATE_TIMEOUT,
        |m| matches!(m, ControlMsg::NegotiateReply { .. }),
    )
    .await?;
    let ControlMsg::NegotiateReply { ack } = final_ack else {
        unreachable!()
    };
    let mut ack = *ack;
    ack.video.limit_h264(w, h);
    ack.audio.enabled &= cfg.caps.audio;

    build_session(
        conn,
        sink,
        source,
        ack,
        ClientConfig {
            native_video: cfg.native_video,
            video_quality: cfg.video_quality,
            host_identity_verified: cfg.host_identity_verified,
            pairing_code: cfg.pairing_code.clone(),
            device_name: cfg.device_name.clone(),
            caps: cfg.caps,
            local_clip: cfg.local_clip.clone(),
        },
        server_ack.feature_bits,
    )
}
