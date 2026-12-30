use super::*;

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

#[allow(clippy::too_many_arguments)]
pub(super) async fn complete_quick_resume<F, Fut>(
    send: removent_net::RvpSendStream,
    recv: removent_net::RvpRecvStream,
    hs_ack: HandshakeServer,
    hello: removent_proto::HandshakeClient,
    peer_fp: String,
    token: [u8; 16],
    resume_state: (NegotiateAck, Caps, bool, bool),
    fast_start: bool,
    dynamic_video: bool,
    inline_video_quality: Option<removent_proto::VideoQuality>,
    allow_hevc_fallback: bool,
    media_features: u64,
    cfg: &HostConfig,
    prepare_display: F,
) -> Result<ServedConnection, HostError>
where
    F: FnOnce() -> Fut,
    Fut: Future<Output = Result<removent_proto::DisplayInfo, HostError>>,
{
    let (prev_ack, peer_caps, matched_prev, was_confirmed) = resume_state;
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
        crate::session::negotiation::video_limits(cfg, &main_display, video_quality);
    ack.video.max_fps = ack.video.max_fps.clamp(1, max_fps);
    ack.video.max_bitrate_kbps = ack.video.max_bitrate_kbps.clamp(1, max_bitrate);
    if ack.video.codec == CodecId::Hevc
        && !crate::session::negotiation::accepts_hevc(hello.feature_bits, cfg.mobile_host)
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
    Ok(finalize_established_session(
        allow_hevc_fallback,
        media_features,
        video_quality,
        hello.hello.device_name,
        peer_fp,
        ack,
        new_token,
        peer_caps,
        cap_w,
        cap_h,
        cfg,
        sink,
        source,
    ))
}

pub(super) fn build_fast_negotiation(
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
        crate::session::negotiation::video_limits(cfg, &main_display, video_quality);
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
pub(super) fn finalize_established_session(
    allow_hevc_fallback: bool,
    media_features: u64,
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
            video_datagram: media_features & removent_proto::feature_bits::VIDEO_DATAGRAM != 0,
            media_features,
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

pub(super) async fn prepare_session_display<F, Fut>(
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

pub(crate) async fn run_pairing(
    conn: &RvpConnection,
    identity: &DeviceIdentity,
    peers: &mut PeersStore,
    peer_fp: &str,
    peer_name: String,
    show_pin: Box<dyn FnOnce(String) + Send>,
    paths: Option<&removent_core::DataPaths>,
) -> Result<bool, HostError> {
    let (mut psink, mut psource) =
        tokio::time::timeout(Duration::from_secs(15), conn.accept_pairing())
            .await
            .map_err(|_| HostError::Timeout("pairing stream"))??;
    let begin = tokio::time::timeout(Duration::from_secs(15), psource.next())
        .await
        .map_err(|_| HostError::Timeout("pairing begin"))?
        .transpose()
        .map_err(HostError::Net)?
        .ok_or(HostError::Timeout("pairing begin"))?;
    if !pairing_begin_limiter()
        .lock()
        .unwrap()
        .allow(peer_fp, std::time::Instant::now())
    {
        tracing::warn!("pairing Begin rate limited, PIN not shown");
        return Err(HostError::Rejected("pairing begin too frequent".into()));
    }
    let invitation = if let removent_net::PairingMsg::BeginInvitation { locator, .. } = &begin {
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
    psink.send(confirm).await.map_err(HostError::Net)?;
    if shared.is_none() {
        return Err(HostError::Rejected("pin mismatch".into()));
    }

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

pub(crate) fn new_token() -> [u8; 16] {
    let mut t = [0u8; 16];
    rand::rng().fill_bytes(&mut t);
    t
}
