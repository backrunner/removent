use super::*;

#[cfg(test)]
#[path = "handshake_tests.rs"]
mod tests;

mod authentication;
mod flows;
mod system_account;

use super::negotiation::preferred_video_codec;
use authentication::run_authentication;
pub(crate) use flows::evaluate_quick_resume;
use flows::{
    build_fast_negotiation, complete_quick_resume, finalize_established_session,
    prepare_session_display,
};
pub(super) use flows::{new_token, run_pairing};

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
pub(super) type ServedConnection = (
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

    let mut host_features =
        super::negotiation::server_feature_bits(cfg.mobile_host, automation_supported);
    let pad_bits =
        removent_proto::feature_bits::GAMEPAD | removent_proto::feature_bits::LOCAL_GAMEPAD;
    if hello.feature_bits & pad_bits != 0
        && let Some(sink) = &cfg.input_sink
    {
        host_features |= sink.gamepad_features() & hello.feature_bits & pad_bits;
    }
    if cfg
        .input_sink
        .as_ref()
        .is_some_and(|sink| sink.supports_text_focus())
    {
        host_features |= removent_proto::feature_bits::TEXT_INPUT_FOCUS;
    }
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
    let media_features = hello.feature_bits
        & host_features
        & (removent_proto::feature_bits::INTERACTIVE_TRANSPORT | pad_bits);
    let dynamic_video = hello.feature_bits & removent_proto::feature_bits::DYNAMIC_VIDEO != 0;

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
        && let Some(resume_state) = resume_verdict
    {
        return complete_quick_resume(
            send,
            recv,
            hs_ack,
            hello,
            peer_fp,
            token,
            resume_state,
            fast_start,
            dynamic_video,
            inline_video_quality,
            allow_hevc_fallback,
            media_features,
            cfg,
            prepare_display,
        )
        .await;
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
                    media_features,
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
            AdmissionDecision::Ask => {}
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
    let caps = cfg.available_caps(requested_caps);
    if !caps.video {
        sink.send(ControlMsg::SessionReject {
            reason: removent_proto::RejectReason::Denied,
        })
        .await?;
        return Err(HostError::Rejected("video capability is required".into()));
    }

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
            let prompt = (interactions.admission_prompt)(hello.hello.device_name.clone(), short);
            let allowed = tokio::select! {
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
            media_features,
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
    let (capture_w, capture_h) = video_quality
        .unwrap_or_default()
        .fit_dimensions(main_display.w_px, main_display.h_px);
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
        media_features,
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
