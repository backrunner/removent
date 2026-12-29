use super::*;

#[cfg(test)]
#[path = "handshake_tests.rs"]
mod tests;

mod authentication;
mod system_account;

use super::negotiation::preferred_video_codec;
use authentication::run_authentication;

pub(super) async fn expect_msg(
    source: &mut ControlSource,
    what: &'static str,
    pred: impl Fn(&ControlMsg) -> bool,
) -> Result<ControlMsg, HostError> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        let item = tokio::time::timeout_at(deadline, source.next())
            .await
            .map_err(|_| HostError::Timeout(what))?
            .transpose()
            .map_err(HostError::Net)?
            .ok_or(HostError::Timeout(what))?;
        match item {
            ControlItem::Msg(m) => {
                if pred(&m) {
                    return Ok(*m);
                }
            }
            ControlItem::Skipped => continue,
        }
    }
}

/// Serve one inbound connection through negotiation and return the session handle;
/// the caller then spawns [`spawn_video_loop`] / [`spawn_audio_loop`] / the control-pump task.
type ServedConnection = (
    EstablishedSession,
    mpsc::Receiver<()>,
    tokio::sync::watch::Receiver<QualityState>,
    mpsc::Receiver<ControlMsg>,
    ControlSink,
    ControlSource,
);

pub async fn serve_connection(
    conn: RvpConnection,
    identity: &DeviceIdentity,
    peers: &mut PeersStore,
    cfg: &HostConfig,
    interactions: HostInteractions,
    main_display: removent_proto::DisplayInfo,
) -> Result<ServedConnection, HostError> {
    serve_connection_with_display(
        conn,
        identity,
        peers,
        cfg,
        interactions,
        cfg!(any(target_os = "macos", target_os = "linux", windows)),
        || async { Ok(main_display) },
    )
    .await
}

/// Check whether `hello` presents a valid quick-resume token for `peer_fp`
/// under the current authentication, pairing, and capability-grant policies.
pub(crate) fn evaluate_quick_resume(
    peer_fp: &str,
    hello: &removent_proto::HandshakeClient,
    peers: &PeersStore,
    cfg: &HostConfig,
) -> Option<(NegotiateAck, Caps, bool, bool)> {
    hello
        .hello
        .resume_token
        .as_ref()
        .and_then(|t| validate_resume_state(peer_fp, t))
        .filter(|(_, caps, _, _)| {
            cfg.admission != AdmissionMode::DenyAll
                && (cfg.authentication.mode != removent_core::AuthenticationMode::PairingCode
                    || cfg.authentication.pairing_policy
                        != removent_core::authentication::PairingPolicy::EveryConnection)
                && hello.feature_bits & removent_proto::feature_bits::PAIRING_INVITATION == 0
                && resume_policy_matches(peer_fp, &cfg.authentication)
                && (!(cfg.preapproved_only
                    || cfg.authentication.mode == removent_core::AuthenticationMode::PairingCode)
                    || decide(cfg.admission, peers, peer_fp, cfg.available_caps(*caps))
                        == AdmissionDecision::Allow)
        })
}

/// Resolve the capture display after authentication and admission. Advertise
/// the automation protocol only for a host with a backend. The control pump
/// independently enforces the input capability and per-certificate grant.
/// The provider may wake the display and wait for WindowServer to expose it.
pub async fn serve_connection_with_display<F, Fut>(
    conn: RvpConnection,
    identity: &DeviceIdentity,
    peers: &mut PeersStore,
    cfg: &HostConfig,
    interactions: HostInteractions,
    automation_supported: bool,
    prepare_display: F,
) -> Result<ServedConnection, HostError>
where
    F: FnOnce() -> Fut,
    Fut: Future<Output = Result<removent_proto::DisplayInfo, HostError>>,
{
    serve_connection_with_pre_read(
        conn,
        None,
        identity,
        peers,
        cfg,
        interactions,
        automation_supported,
        prepare_display,
    )
    .await
}

/// Like [`serve_connection_with_display`], optionally consuming an already-read
/// [`removent_net::PreReadHandshake`] (used when preempting a stale session).
#[allow(clippy::too_many_arguments)]
pub async fn serve_connection_with_pre_read<F, Fut>(
    conn: RvpConnection,
    pre_read: Option<removent_net::PreReadHandshake>,
    identity: &DeviceIdentity,
    peers: &mut PeersStore,
    cfg: &HostConfig,
    interactions: HostInteractions,
    automation_supported: bool,
    prepare_display: F,
) -> Result<ServedConnection, HostError>
where
    F: FnOnce() -> Fut,
    Fut: Future<Output = Result<removent_proto::DisplayInfo, HostError>>,
{
    cfg.authentication.validate().map_err(HostError::Rejected)?;
    let peer_fp = conn
        .peer_fingerprint()
        .map(hex::encode)
        .ok_or_else(|| HostError::Rejected("peer fingerprint missing".into()))?;
    if cfg.preapproved_only && !peers.by_fingerprint(&peer_fp).is_some_and(|p| p.trusted) {
        return Err(HostError::Rejected(
            "previously trusted devices only".into(),
        ));
    }

    let removent_net::PreReadHandshake { hello, send, recv } = match pre_read {
        Some(pre) => pre,
        None => conn.read_client_hello().await?,
    };

    let host_features =
        super::negotiation::server_feature_bits(cfg.mobile_host, automation_supported);
    let fast_start =
        (hello.feature_bits & host_features & removent_proto::feature_bits::FAST_START) != 0;

    // Validate the resume token exactly once against a consistent timestamp snapshot.
    let resume_verdict = evaluate_quick_resume(&peer_fp, &hello, peers, cfg);
    let resume_accepted = resume_verdict.is_some();
    let peer_known = cfg.admission == AdmissionMode::DenyAll
        || match cfg.authentication.mode {
            removent_core::AuthenticationMode::PairingCode => {
                cfg.authentication.pairing_policy
                    == removent_core::authentication::PairingPolicy::RememberDevice
                    && hello.feature_bits & removent_proto::feature_bits::PAIRING_INVITATION == 0
                    && peers.by_fingerprint(&peer_fp).is_some_and(|p| p.trusted)
            }
            removent_core::AuthenticationMode::None => true,
            _ => false,
        };
    let hs_ack = HandshakeServer {
        proto_version: PROTO_VERSION,
        feature_bits: host_features,
        device_name: cfg.device_name.clone(),
        resume_accepted: hello.hello.resume_token.as_ref().map(|_| resume_accepted),
        peer_known,
    };

    if cfg.admission == AdmissionMode::DenyAll
        || (hello.feature_bits & removent_proto::feature_bits::PAIRING_INVITATION != 0
            && cfg.authentication.mode != removent_core::AuthenticationMode::PairingCode)
    {
        let _ = removent_net::reply_handshake_with_frames(
            send,
            recv,
            hs_ack,
            &[ControlMsg::SessionReject {
                reason: removent_proto::RejectReason::Denied,
            }],
        )
        .await?;
        return Err(HostError::Rejected(
            "Connections are disabled or invitation authentication is unavailable".into(),
        ));
    }

    let allow_hevc_fallback =
        hello.feature_bits & host_features & removent_proto::feature_bits::HEVC_WITH_FALLBACK != 0;
    let video_datagram =
        hello.feature_bits & host_features & removent_proto::feature_bits::VIDEO_DATAGRAM != 0;
    let dynamic_video = hello.feature_bits & removent_proto::feature_bits::DYNAMIC_VIDEO != 0;

    // On FAST_START, VideoQuality was already encoded inline in HandshakeClient.feature_bits,
    // allowing quick-resume and trusted fast-open to reply in a single 1-RTT flight!
    let inline_video_quality = if !dynamic_video {
        None
    } else if fast_start {
        removent_proto::VideoQuality::from_fast_feature_bits(hello.feature_bits)
    } else {
        None
    };

    // Quick-resume path: skips pairing/admission and reuses/updates the negotiation
    // parameters, rotating the token via two-phase commit (§7.4).
    if let Some(token) = hello.hello.resume_token
        && let Some((prev_ack, peer_caps, matched_prev, was_confirmed)) = resume_verdict
    {
        enum ResumeChannels {
            Fast(removent_net::RvpSendStream, removent_net::RvpRecvStream),
            Legacy(ControlSink, ControlSource),
        }
        let (video_quality, main_display, channels) = if fast_start {
            match prepare_display().await {
                Ok(display) => (
                    inline_video_quality,
                    display,
                    ResumeChannels::Fast(send, recv),
                ),
                Err(error) => {
                    let _ = removent_net::reply_handshake_with_frames(
                        send,
                        recv,
                        hs_ack,
                        &[ControlMsg::Error {
                            code: removent_proto::ErrorCode::DisplayGone,
                        }],
                    )
                    .await?;
                    return Err(error);
                }
            }
        } else {
            let (mut sink, mut source) =
                removent_net::reply_handshake_with_frames(send, recv, hs_ack.clone(), &[]).await?;
            let video_quality = if dynamic_video {
                let msg = expect_msg(&mut source, "VideoPreferences", |m| {
                    matches!(m, ControlMsg::VideoPreferences { .. })
                })
                .await?;
                let ControlMsg::VideoPreferences { quality } = msg else {
                    unreachable!()
                };
                Some(quality)
            } else {
                None
            };
            let display = prepare_session_display(&mut sink, prepare_display).await?;
            (video_quality, display, ResumeChannels::Legacy(sink, source))
        };

        let new_token = new_token();
        let peer_caps = cfg.available_caps(peer_caps);
        let mut ack = prev_ack;
        let (max_fps, max_bitrate) =
            super::negotiation::video_limits(cfg, &main_display, video_quality);
        ack.video.max_fps = ack.video.max_fps.clamp(1, max_fps);
        ack.video.max_bitrate_kbps = ack.video.max_bitrate_kbps.clamp(1, max_bitrate);
        if ack.video.codec == CodecId::Hevc
            && !super::negotiation::accepts_hevc(hello.feature_bits, cfg.mobile_host)
        {
            ack.video.codec = CodecId::H264;
        }
        let (cap_w, cap_h) = video_quality
            .unwrap_or_default()
            .fit_dimensions(main_display.w_px, main_display.h_px);
        ack.video.limit_h264(cap_w, cap_h);
        ack.video.initial_scale = 1.;
        ack.audio.enabled &= peer_caps.audio;
        ack.resume_token = Some(new_token);
        stage_resume_rotation(
            &peer_fp,
            &new_token,
            &ack,
            peer_caps,
            &token,
            matched_prev,
            was_confirmed,
        );
        remember_resume_policy(&peer_fp, &cfg.authentication);
        let (sink, source) = match channels {
            ResumeChannels::Legacy(mut sink, source) => {
                sink.send(ControlMsg::SessionAccept).await?;
                sink.send(ControlMsg::NegotiateReply {
                    ack: Box::new(ack.clone()),
                })
                .await?;
                (sink, source)
            }
            ResumeChannels::Fast(send, recv) => {
                removent_net::reply_handshake_with_frames(
                    send,
                    recv,
                    hs_ack,
                    &[
                        ControlMsg::SessionAccept,
                        ControlMsg::NegotiateReply {
                            ack: Box::new(ack.clone()),
                        },
                    ],
                )
                .await?
            }
        };
        let cancel = CancellationToken::new();
        let (cmd_tx, cmd_rx, controller, kf_tx, kf_rx, quality_tx, quality_rx) =
            build_session_channels(
                ack.video.max_bitrate_kbps,
                ack.video.max_fps,
                cap_w,
                cap_h,
                video_quality,
            );
        let clip_state = cfg
            .local_clip
            .clone()
            .filter(|_| peer_caps.clipboard)
            .map(|clip| spawn_clip_poller(clip, cmd_tx.clone(), &cancel));
        return Ok((
            EstablishedSession {
                allow_hevc_fallback,
                video_datagram,
                video_quality,
                peer_name: hello.hello.device_name.clone(),
                peer_fp_hex: peer_fp,
                ack,
                resume_token: new_token,
                cmd_tx: cmd_tx.clone(),
                controller,
                keyframe_req_tx: kf_tx.clone(),
                quality_tx: quality_tx.clone(),
                peer_caps,
                clip_state,
                cancel,
            },
            kf_rx,
            quality_rx,
            cmd_rx,
            sink,
            source,
        ));
    }

    // 1-RTT Fast Trusted Open: when FAST_START is negotiated and no interactive
    // pairing/authentication is required (`peer_known == true`), evaluate admission
    // directly from `hello.hello.caps` and coalesce the entire response flight.
    let no_interactive_auth = peer_known
        && hello.feature_bits & removent_proto::feature_bits::PAIRING_INVITATION == 0
        && matches!(
            cfg.authentication.mode,
            removent_core::AuthenticationMode::None
                | removent_core::AuthenticationMode::PairingCode
        );
    if fast_start && no_interactive_auth {
        let caps = cfg.available_caps(hello.hello.caps);
        if !caps.video {
            let _ = removent_net::reply_handshake_with_frames(
                send,
                recv,
                hs_ack,
                &[ControlMsg::SessionReject {
                    reason: removent_proto::RejectReason::Denied,
                }],
            )
            .await?;
            return Err(HostError::Rejected("video capability is required".into()));
        }
        let fast_admission = if cfg.authentication.mode
            != removent_core::AuthenticationMode::PairingCode
            && cfg.admission != AdmissionMode::DenyAll
            && !cfg.preapproved_only
        {
            AdmissionDecision::Allow
        } else {
            decide(cfg.admission, peers, &peer_fp, caps)
        };
        match fast_admission {
            AdmissionDecision::Allow => {
                let main_display = match prepare_display().await {
                    Ok(display) => display,
                    Err(error) => {
                        let _ = removent_net::reply_handshake_with_frames(
                            send,
                            recv,
                            hs_ack,
                            &[ControlMsg::Error {
                                code: removent_proto::ErrorCode::DisplayGone,
                            }],
                        )
                        .await?;
                        return Err(error);
                    }
                };
                let video_quality = inline_video_quality;
                let (negotiate, mut ack, token, cap_w, cap_h) = build_fast_negotiation(
                    cfg,
                    hello.feature_bits,
                    video_quality,
                    caps,
                    main_display,
                );
                remember_resume(&peer_fp, &token, &ack, caps, None);
                remember_resume_policy(&peer_fp, &cfg.authentication);
                ack.resume_token = Some(token);
                let (sink, source) = removent_net::reply_handshake_with_frames(
                    send,
                    recv,
                    hs_ack,
                    &[
                        ControlMsg::SessionAccept,
                        ControlMsg::NegotiateOffer {
                            n: Box::new(negotiate),
                        },
                        ControlMsg::NegotiateReply {
                            ack: Box::new(ack.clone()),
                        },
                    ],
                )
                .await?;
                return Ok(finalize_established_session(
                    allow_hevc_fallback,
                    video_datagram,
                    video_quality,
                    hello.hello.device_name,
                    peer_fp,
                    ack,
                    token,
                    caps,
                    cap_w,
                    cap_h,
                    cfg,
                    sink,
                    source,
                ));
            }
            AdmissionDecision::Deny(reason) => {
                let _ = removent_net::reply_handshake_with_frames(
                    send,
                    recv,
                    hs_ack,
                    &[ControlMsg::SessionReject {
                        reason: removent_proto::RejectReason::Denied,
                    }],
                )
                .await?;
                return Err(HostError::Rejected(reason.into()));
            }
            AdmissionDecision::Ask => {
                // Fall through to interactive prompt after sending HandshakeServer.
            }
        }
    }

    let (mut sink, mut source) =
        removent_net::reply_handshake_with_frames(send, recv, hs_ack, &[]).await?;
    let video_quality = if !dynamic_video {
        None
    } else if fast_start {
        inline_video_quality
    } else {
        let msg = expect_msg(&mut source, "VideoPreferences", |m| {
            matches!(m, ControlMsg::VideoPreferences { .. })
        })
        .await?;
        let ControlMsg::VideoPreferences { quality } = msg else {
            unreachable!()
        };
        Some(quality)
    };

    let mut invitation_authorized = false;
    // First connection: an unknown peer completes pairing inline first (the client opens
    // the pairing stream right after the handshake), and only then do we handle
    // SessionRequest (protocol.md §4.3 → §4.4 ordering).
    if cfg.authentication.mode == removent_core::AuthenticationMode::PairingCode
        && (cfg.authentication.pairing_policy
            == removent_core::authentication::PairingPolicy::EveryConnection
            || hello.feature_bits & removent_proto::feature_bits::PAIRING_INVITATION != 0
            || !peers.by_fingerprint(&peer_fp).is_some_and(|p| p.trusted))
    {
        let peer_name = hello.hello.device_name.clone();
        invitation_authorized = run_pairing(
            &conn,
            identity,
            peers,
            &peer_fp,
            peer_name,
            interactions.show_pairing_pin,
            cfg.auth_paths.as_ref(),
        )
        .await?;
    }

    if matches!(
        cfg.authentication.mode,
        removent_core::AuthenticationMode::Password
            | removent_core::AuthenticationMode::Otp
            | removent_core::AuthenticationMode::SystemAccount
    ) {
        if hello.feature_bits & removent_proto::feature_bits::AUTH_METHODS == 0 {
            let _ = sink
                .send(ControlMsg::SessionReject {
                    reason: removent_proto::RejectReason::Denied,
                })
                .await;
            return Err(HostError::Rejected(
                "Update the controller to use this authentication method".into(),
            ));
        }
        if cfg.authentication.mode == removent_core::AuthenticationMode::SystemAccount
            && hello.feature_bits & removent_proto::feature_bits::SYSTEM_ACCOUNT_AUTH == 0
        {
            sink.send(ControlMsg::SessionReject {
                reason: removent_proto::RejectReason::Denied,
            })
            .await?;
            return Err(HostError::Rejected(
                "Update the controller to use system account authentication".into(),
            ));
        }
        if let Err(error) = run_authentication(&conn, identity, &peer_fp, cfg).await {
            let _ = sink
                .send(ControlMsg::SessionReject {
                    reason: removent_proto::RejectReason::Denied,
                })
                .await;
            return Err(error);
        }
    }

    // First connection: on FAST_START, requested capabilities arrived in `hello.hello.caps`;
    // legacy peers send an explicit SessionRequest message.
    let requested_caps = if fast_start {
        hello.hello.caps
    } else {
        let req = expect_msg(&mut source, "SessionRequest", |m| {
            matches!(m, ControlMsg::SessionRequest { .. })
        })
        .await?;
        let ControlMsg::SessionRequest { caps } = req else {
            unreachable!()
        };
        caps
    };
    // Unsupported services must neither expand trust nor block unattended
    // video/input behind a prompt for unavailable audio/clipboard/file access.
    let caps = cfg.available_caps(requested_caps);
    // This session always produces a video stream. A request omitting video
    // must not evade the corresponding stored capability grant.
    if !caps.video {
        sink.send(ControlMsg::SessionReject {
            reason: removent_proto::RejectReason::Denied,
        })
        .await?;
        return Err(HostError::Rejected("video capability is required".into()));
    }

    // Admission ruling.
    let admission = if (cfg.authentication.mode != removent_core::AuthenticationMode::PairingCode
        || invitation_authorized)
        && cfg.admission != AdmissionMode::DenyAll
        && !cfg.preapproved_only
    {
        AdmissionDecision::Allow
    } else {
        decide(cfg.admission, peers, &peer_fp, caps)
    };
    match admission {
        AdmissionDecision::Allow => {}
        AdmissionDecision::Ask => {
            if cfg.preapproved_only {
                sink.send(ControlMsg::SessionReject {
                    reason: removent_proto::RejectReason::Denied,
                })
                .await?;
                return Err(HostError::Rejected(
                    "capabilities require prior approval".into(),
                ));
            }
            let short = peer_fp.chars().take(16).collect::<String>();
            // protocol.md §4.4: an admission prompt with no response within 30s is treated as a rejection.
            let prompt = (interactions.admission_prompt)(hello.hello.device_name.clone(), short);
            let allowed = tokio::select! {
                // Drop the daemon's pending admission immediately, broadcasting
                // resolution to every UI when the controller cancels.
                _ = conn.inner().closed() => return Err(HostError::Rejected("controller disconnected during admission".into())),
                result = tokio::time::timeout(Duration::from_secs(30), prompt) => result.unwrap_or(false),
            };
            if !allowed {
                sink.send(ControlMsg::SessionReject {
                    reason: removent_proto::RejectReason::Denied,
                })
                .await?;
                return Err(HostError::Rejected("user denied or prompt timeout".into()));
            }
            // "This time only": peers records the identity only, without a long-term
            // grant (protocol.md §4.3); an existing record (trusted or
            // grant-expansion flow) is not overwritten.
            if peers.by_fingerprint(&peer_fp).is_none() {
                let _ = peers.upsert(PeerRecord {
                    fingerprint: peer_fp.clone(),
                    name: hello.hello.device_name.clone(),
                    short_fp: peer_fp.chars().take(16).collect(),
                    granted_caps: Caps::none(),
                    trusted: false,
                    added_at_unix: now_unix(),
                    last_connected_unix: now_unix(),
                });
            }
        }
        AdmissionDecision::Deny(reason) => {
            sink.send(ControlMsg::SessionReject {
                reason: removent_proto::RejectReason::Denied,
            })
            .await?;
            return Err(HostError::Rejected(reason.into()));
        }
    }

    // Never advertise a fabricated display while the physical display sleeps.
    let main_display = prepare_session_display(&mut sink, prepare_display).await?;
    if fast_start {
        let (negotiate, mut ack, token, cap_w, cap_h) =
            build_fast_negotiation(cfg, hello.feature_bits, video_quality, caps, main_display);
        remember_resume(&peer_fp, &token, &ack, caps, None);
        remember_resume_policy(&peer_fp, &cfg.authentication);
        ack.resume_token = Some(token);
        sink.feed(ControlMsg::SessionAccept).await?;
        sink.feed(ControlMsg::NegotiateOffer {
            n: Box::new(negotiate),
        })
        .await?;
        sink.feed(ControlMsg::NegotiateReply {
            ack: Box::new(ack.clone()),
        })
        .await?;
        sink.flush().await?;
        return Ok(finalize_established_session(
            allow_hevc_fallback,
            video_datagram,
            video_quality,
            hello.hello.device_name,
            peer_fp,
            ack,
            token,
            caps,
            cap_w,
            cap_h,
            cfg,
            sink,
            source,
        ));
    }

    // Legacy negotiation path (client without FAST_START).
    sink.send(ControlMsg::SessionAccept).await?;
    let display_w = main_display.w_px;
    let display_h = main_display.h_px;
    let (capture_w, capture_h) = video_quality
        .unwrap_or_default()
        .fit_dimensions(display_w, display_h);
    let (max_fps, max_bitrate) =
        super::negotiation::video_limits(cfg, &main_display, video_quality);
    let displays = vec![main_display];
    let selected = displays[0].id;
    let codec = preferred_video_codec(
        hello.feature_bits,
        cfg.mobile_host,
        capture_w,
        capture_h,
        max_bitrate,
        max_fps,
    );
    let mut negotiate = Negotiate {
        displays,
        selected_display: selected,
        video: VideoParams {
            codec,
            max_fps,
            max_bitrate_kbps: max_bitrate,
            initial_scale: 1.0,
        },
        audio: removent_proto::AudioParams {
            enabled: caps.audio,
            ..Default::default()
        },
    };
    negotiate.video.limit_h264(capture_w, capture_h);
    sink.send(ControlMsg::NegotiateOffer {
        n: Box::new(negotiate.clone()),
    })
    .await?;

    let reply = expect_msg(&mut source, "NegotiateReply", |m| {
        matches!(m, ControlMsg::NegotiateReply { .. })
    })
    .await?;
    let ControlMsg::NegotiateReply { ack } = reply else {
        unreachable!()
    };

    // Issue a resume token and send it back.
    let mut ack = *ack;
    if ack.video.codec != negotiate.video.codec || !ack.video.initial_scale.is_finite() {
        return Err(HostError::Rejected(
            "invalid video negotiation reply".into(),
        ));
    }
    ack.video.max_fps = ack.video.max_fps.clamp(1, negotiate.video.max_fps);
    ack.video.max_bitrate_kbps = ack
        .video
        .max_bitrate_kbps
        .clamp(1, negotiate.video.max_bitrate_kbps);
    ack.video.initial_scale = 1.;
    ack.audio.enabled &= caps.audio;
    let token = new_token();
    remember_resume(&peer_fp, &token, &ack, caps, None);
    remember_resume_policy(&peer_fp, &cfg.authentication);
    ack.resume_token = Some(token);
    sink.send(ControlMsg::NegotiateReply {
        ack: Box::new(ack.clone()),
    })
    .await?;

    Ok(finalize_established_session(
        allow_hevc_fallback,
        video_datagram,
        video_quality,
        hello.hello.device_name,
        peer_fp,
        ack,
        token,
        caps,
        capture_w,
        capture_h,
        cfg,
        sink,
        source,
    ))
}

fn build_fast_negotiation(
    cfg: &HostConfig,
    peer_features: u64,
    video_quality: Option<removent_proto::VideoQuality>,
    caps: Caps,
    main_display: removent_proto::DisplayInfo,
) -> (Negotiate, NegotiateAck, [u8; 16], u32, u32) {
    let (capture_w, capture_h) = video_quality
        .unwrap_or_default()
        .fit_dimensions(main_display.w_px, main_display.h_px);
    let (max_fps, max_bitrate) =
        super::negotiation::video_limits(cfg, &main_display, video_quality);
    let selected = main_display.id;
    let codec = preferred_video_codec(
        peer_features,
        cfg.mobile_host,
        capture_w,
        capture_h,
        max_bitrate,
        max_fps,
    );
    let mut negotiate = Negotiate {
        displays: vec![main_display],
        selected_display: selected,
        video: VideoParams {
            codec,
            max_fps,
            max_bitrate_kbps: max_bitrate,
            initial_scale: 1.0,
        },
        audio: removent_proto::AudioParams {
            enabled: caps.audio,
            ..Default::default()
        },
    };
    negotiate.video.limit_h264(capture_w, capture_h);
    let token = new_token();
    let ack = NegotiateAck {
        video: negotiate.video,
        audio: negotiate.audio,
        resume_token: Some(token),
    };
    (negotiate, ack, token, capture_w, capture_h)
}

#[allow(clippy::too_many_arguments)]
fn finalize_established_session(
    allow_hevc_fallback: bool,
    video_datagram: bool,
    video_quality: Option<removent_proto::VideoQuality>,
    peer_name: String,
    peer_fp: String,
    ack: NegotiateAck,
    token: [u8; 16],
    caps: Caps,
    cap_w: u32,
    cap_h: u32,
    cfg: &HostConfig,
    sink: ControlSink,
    source: ControlSource,
) -> ServedConnection {
    let cancel = CancellationToken::new();
    let (cmd_tx, cmd_rx, controller, kf_tx, kf_rx, quality_tx, quality_rx) = build_session_channels(
        ack.video.max_bitrate_kbps,
        ack.video.max_fps,
        cap_w,
        cap_h,
        video_quality,
    );
    let clip_state = cfg
        .local_clip
        .clone()
        .filter(|_| caps.clipboard)
        .map(|clip| spawn_clip_poller(clip, cmd_tx.clone(), &cancel));
    (
        EstablishedSession {
            allow_hevc_fallback,
            video_datagram,
            video_quality,
            peer_name,
            peer_fp_hex: peer_fp,
            ack,
            resume_token: token,
            cmd_tx,
            controller,
            keyframe_req_tx: kf_tx,
            quality_tx,
            peer_caps: caps,
            clip_state,
            cancel,
        },
        kf_rx,
        quality_rx,
        cmd_rx,
        sink,
        source,
    )
}

async fn prepare_session_display<F, Fut>(
    sink: &mut ControlSink,
    prepare: F,
) -> Result<removent_proto::DisplayInfo, HostError>
where
    F: FnOnce() -> Fut,
    Fut: Future<Output = Result<removent_proto::DisplayInfo, HostError>>,
{
    match prepare().await {
        Ok(display) => Ok(display),
        Err(error) => {
            sink.send(ControlMsg::Error {
                code: removent_proto::ErrorCode::DisplayGone,
            })
            .await?;
            Err(error)
        }
    }
}

pub(super) async fn run_pairing(
    conn: &RvpConnection,
    identity: &DeviceIdentity,
    peers: &mut PeersStore,
    peer_fp: &str,
    peer_name: String,
    show_pin: Box<dyn FnOnce(String) + Send>,
    paths: Option<&removent_core::DataPaths>,
) -> Result<bool, HostError> {
    // The pairing stream is opened by the admitting side (host): the client accepts
    // while waiting. Bound the wait for the peer to open the stream: without a
    // deadline an unknown peer that stalls after the handshake would hold the
    // single session slot forever (the QUIC keepalive defeats the idle timeout).
    let (mut psink, mut psource) =
        tokio::time::timeout(Duration::from_secs(15), conn.accept_pairing())
            .await
            .map_err(|_| HostError::Timeout("pairing stream"))??;
    // Bound the Begin read the same way (15s stream-arrival budget); the PIN entry
    // window itself stays 300s (protocol.md §4.3).
    let begin = tokio::time::timeout(Duration::from_secs(15), psource.next())
        .await
        .map_err(|_| HostError::Timeout("pairing begin"))?
        .transpose()
        .map_err(HostError::Net)?
        .ok_or(HostError::Timeout("pairing begin"))?;
    // Rate limit per peer BEFORE generating/showing the PIN: an over-limit
    // Begin is rejected without producing a popup.
    if !pairing_begin_limiter()
        .lock()
        .unwrap()
        .allow(peer_fp, std::time::Instant::now())
    {
        tracing::warn!("pairing Begin rate limited, PIN not shown");
        return Err(HostError::Rejected("pairing begin too frequent".into()));
    }
    let invitation = if let removent_net::PairingMsg::BeginInvitation { locator, .. } = &begin {
        // Global bucket prevents attempts using newly generated device identities.
        if !pairing_begin_limiter().lock().unwrap().allow(
            &format!("invite:{}", identity.fingerprint_hex()),
            std::time::Instant::now(),
        ) {
            return Err(HostError::Rejected(
                "Too many invitation attempts; retry in five seconds".into(),
            ));
        }
        let paths =
            paths.ok_or_else(|| HostError::Rejected("Invitation storage unavailable".into()))?;
        Some(
            removent_core::pairing_invitation::Invitation::load(paths)
                .map_err(|e| HostError::Rejected(e.to_string()))?
                .filter(|active| active.code().locator() == locator)
                .ok_or_else(|| HostError::Rejected("Invitation expired or already used".into()))?,
        )
    } else {
        None
    };
    let hs = if let Some(invite) = &invitation {
        removent_net::host_on_begin_with_secret(&begin, invite.code().secret())?
    } else {
        removent_net::host_on_begin(&begin)?
    };
    if invitation.is_none() {
        show_pin(hs.pin.clone());
    }
    psink.send(hs.reply.clone()).await.map_err(HostError::Net)?;

    let verify = tokio::time::timeout(Duration::from_secs(300), psource.next())
        .await
        .map_err(|_| HostError::Timeout("pairing verify"))?
        .transpose()
        .map_err(HostError::Net)?
        .ok_or(HostError::Timeout("pairing verify"))?;
    let (confirm, shared) = removent_net::host_verify(hs, &verify, identity, peer_fp)?;
    let invitation_authorized = invitation.is_some();
    if shared.is_some()
        && let Some(invitation) = invitation
    {
        invitation
            .consume(paths.unwrap())
            .map_err(|e| HostError::Rejected(e.to_string()))?;
    }
    // Deliver the Confirm (including ok=false) to the client before terminating, so the
    // client can attribute the failure to a wrong PIN.
    psink.send(confirm).await.map_err(HostError::Net)?;
    if shared.is_none() {
        return Err(HostError::Rejected("pin mismatch".into()));
    }

    // Reauthentication proves identity without expanding an existing grant.
    // This also preserves capability restrictions in the LoginWindow service.
    let existing = peers.by_fingerprint(peer_fp).filter(|p| p.trusted);
    let granted_caps = existing.map(|p| p.granted_caps).unwrap_or_else(Caps::all);
    let added_at_unix = existing.map(|p| p.added_at_unix).unwrap_or_else(now_unix);
    peers
        .upsert(PeerRecord {
            fingerprint: peer_fp.to_string(),
            name: peer_name,
            short_fp: peer_fp.chars().take(16).collect(),
            granted_caps,
            trusted: true,
            added_at_unix,
            last_connected_unix: now_unix(),
        })
        .map_err(|e| HostError::Rejected(e.to_string()))?;
    Ok(invitation_authorized)
}

pub(super) fn new_token() -> [u8; 16] {
    let mut t = [0u8; 16];
    rand::rng().fill_bytes(&mut t);
    t
}
