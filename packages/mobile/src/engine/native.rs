use super::*;

pub(super) async fn run_native(
    request: ConnectionRequest,
    audio: bool,
    clipboard: bool,
    attempt: Attempt,
) -> Result<()> {
    let identity = &attempt.shared.identity;
    let mut bridge = None;
    let mut expected = request.relay.as_ref().and_then(|r| r.optional_host_pin());
    let candidate_addrs = if let Some(route) = &request.relay {
        attempt.progress("Connecting");
        let mut config = removent_relay::config::TunnelConfig {
            server: route.endpoint.clone(),
            transport: route.transport,
            insecure_loopback: false,
            server_fingerprint: route.server_fingerprint.clone(),
            server_name: route.server_name.clone(),
            accept_invalid_certificate: route.accept_invalid_certificate,
            room: request.address.host.clone(),
            token: request.password.clone(),
            host_fingerprint: route.host_fingerprint.clone(),
        };
        let relay_key = format!(
            "relay-server:{}:{}",
            config.server,
            config.tls_server_name()?
        );
        let relay_trust = removent_client::host_pins::for_relay_connection(
            &attempt.shared.paths,
            &relay_key,
            if config.server_fingerprint.is_empty() {
                None
            } else {
                Some(removent_relay::config::decode_secret(
                    &config.server_fingerprint,
                )?)
            },
            !config.is_websocket() && !config.accept_invalid_certificate,
        )?;
        if !config.is_websocket() {
            config.server_fingerprint = relay_trust.expected.map(hex::encode).unwrap_or_default();
        }
        let confirmation = (!config.is_websocket()
            && relay_trust.needs_confirmation
            && !config.accept_invalid_certificate)
            .then(|| attempt.certificate_confirmation(config.server.clone(), true));
        bridge = Some(
            removent_relay::client::ClientBridge::start_with_options(
                &config,
                identity,
                confirmation,
                attempt.recovery.prefers_tcp(),
            )
            .await?,
        );
        if !config.accept_invalid_certificate
            && let Some(pin) = bridge.as_ref().unwrap().relay_fingerprint
        {
            removent_client::host_pins::remember(&attempt.shared.paths, &relay_key, pin, false)?;
        }
        vec![bridge.as_ref().unwrap().address]
    } else {
        if let Some(code) = &request.pairing_code {
            #[cfg(any(target_os = "ios", target_os = "android"))]
            {
                let (tx, rx) = oneshot::channel();
                attempt.update(|s| { s.pairing_address = Some(tx); s.event(json!({"type":"resolve_pairing", "locator":code.locator(), "generation":attempt.generation})); });
                let address = tokio::time::timeout(Duration::from_secs(15), rx)
                    .await
                    .context("Pairing lookup timed out")?
                    .context("Pairing lookup cancelled")?
                    .map_err(anyhow::Error::msg)?;
                match address.to_string().parse::<SocketAddr>() {
                    Ok(address) => vec![address],
                    Err(_) => {
                        let resolved: Vec<_> = tokio::time::timeout(
                            Duration::from_secs(5),
                            tokio::net::lookup_host((address.host.as_str(), address.port)),
                        )
                        .await
                        .context("Pairing destination lookup timed out")??
                        .collect();
                        let ordered = removent_net::interleave_happy_eyeballs(resolved);
                        ensure!(!ordered.is_empty(), "Pairing destination unavailable");
                        ordered
                    }
                }
            }
            #[cfg(not(any(target_os = "ios", target_os = "android")))]
            {
                vec![removent_net::discovery::resolve_pairing_locator(code.locator()).await?]
            }
        } else {
            removent_net::interleave_happy_eyeballs(addresses(&request).await?)
        }
    };
    let mut address = candidate_addrs[0];
    let pin_key = if let Some(route) = &request.relay {
        format!(
            "relay:{}:{}",
            route.endpoint,
            bridge
                .as_ref()
                .and_then(|b| b.resolved_room.as_deref())
                .unwrap_or(&request.address.host)
        )
    } else if request.pairing_code.is_some() {
        address.to_string()
    } else {
        request.address.to_string()
    };
    let trust = removent_client::host_pins::for_connection(
        &attempt.shared.paths,
        &pin_key,
        expected,
        request.pairing_code.is_some(),
    )?;
    expected = trust.expected;
    let clip = clipboard::MobileClipboard::new(attempt.clone());
    let config = || removent_client::ClientConfig {
        native_video: true,
        video_quality: request.video_quality,
        host_identity_verified: expected.is_some() || trust.needs_confirmation,
        pairing_code: request.pairing_code.clone(),
        device_name: identity.device_name.clone(),
        caps: Caps {
            video: true,
            input: true,
            audio,
            clipboard,
            file: false,
        },
        local_clip: if clipboard { Some(clip.clone()) } else { None },
    };
    let pending: credentials::Pending = Default::default();
    attempt.progress("Negotiating");
    let destination = if let Some(route) = &request.relay {
        format!(
            "{} ({})",
            bridge
                .as_ref()
                .and_then(|b| b.resolved_room.as_deref())
                .unwrap_or(&request.address.host),
            route.endpoint
        )
    } else if request.pairing_code.is_some() {
        address.to_string()
    } else {
        request.address.to_string()
    };
    let confirmation = trust
        .needs_confirmation
        .then(|| attempt.certificate_confirmation(destination, false));
    let direct = request.relay.is_none();
    let prefer_tcp = attempt.recovery.prefers_tcp();
    let resume = attempt.recovery.native.lock().unwrap().clone();
    let mut session = if let Some(resume) = resume {
        let pin_request = attempt.allow_auth_on_resume.then(|| {
            credentials::prompt(attempt.clone(), Some(resume.fingerprint), pending.clone())
        });
        resume
            .reconnect_addrs_dual_path(
                &candidate_addrs,
                identity,
                config(),
                pin_request,
                direct,
                prefer_tcp,
            )
            .await
            .map_err(|error| {
                error
                    .downcast::<removent_client::ConnectError>()
                    .map(|ce| {
                        anyhow::Error::from(credentials::authentication_failure(ce, &pending))
                    })
                    .unwrap_or_else(|other| other)
            })?
    } else {
        let (session, chosen) = removent_client::connect_session_dual_path(
            &candidate_addrs,
            removent_net::PinState::new(expected, expected.is_none()),
            identity,
            config(),
            None,
            None,
            Some(credentials::prompt(
                attempt.clone(),
                expected.filter(|_| !trust.needs_confirmation && request.pairing_code.is_none()),
                pending.clone(),
            )),
            confirmation,
            direct,
            prefer_tcp,
        )
        .await
        .map_err(|error| credentials::authentication_failure(error, &pending))?;
        address = chosen;
        session
    };
    let peer_pin = session
        .conn
        .peer_fingerprint()
        .context("Host certificate missing")?;
    let authentication = pending.lock().unwrap().take();
    if let Some(authentication) = authentication {
        let notice = attempt.clone();
        let local = identity.fingerprint_hex();
        // Keychain latency must not delay decoded frames or audio.
        tokio::spawn(async move {
            if authentication.commit(local, peer_pin).await.is_err() {
                notice.event(json!({"type":"notice", "code":"keychain_write_failed"}));
            }
        });
    }
    *attempt.recovery.native.lock().unwrap() = Some(removent_client::recovery::NativeResume {
        token: session.resume_token.clone(),
        negotiated: session.negotiated.clone(),
        fingerprint: peer_pin,
    });
    {
        removent_client::host_pins::remember(
            &attempt.shared.paths,
            &pin_key,
            peer_pin,
            request.pairing_code.is_some(),
        )?;
    }
    let resolved = request.pairing_code.as_ref().map(|_| {
        let mut route = request.relay.clone();
        if let Some(route) = &mut route {
            route.host_fingerprint = hex::encode(peer_pin);
        }
        let host = bridge
            .as_ref()
            .and_then(|b| b.resolved_room.clone())
            .unwrap_or_else(|| {
                removent_client::connection::ConnectionAddress::from_socket(address).host
            });
        json!({"host":host, "port":if route.is_some() { 0 } else { address.port() }, "relay":route})
    });
    if request.pairing_code.is_some() {
        let mut destination = request.clone();
        destination.pairing_code = None;
        if let Some(route) = &mut destination.relay {
            route.host_fingerprint = hex::encode(peer_pin);
            destination.address.host = bridge
                .as_ref()
                .and_then(|b| b.resolved_room.clone())
                .context("Relay did not resolve invitation")?;
        } else {
            destination.address =
                removent_client::connection::ConnectionAddress::from_socket(address);
        }
        *attempt.recovery.destination.lock().unwrap() = Some(destination);
    }
    {
        let params = session.negotiated.audio;
        let (probe_tx, mut probe_rx) = mpsc::channel::<()>(2);
        let (pause_tx, mut pause_rx) = mpsc::channel::<bool>(4);
        let (profile_tx, mut profile_rx) =
            mpsc::channel::<(removent_proto::NetworkProfile, u32)>(4);
        let mut initial_profile = (removent_proto::NetworkProfile::Normal, 0);
        let mut carried_local_clipboard = None;
        attempt.update(|s| {
            s.input = Some(InputChannel::Ordered(session.input_tx.clone()));
            s.gamepad = session.gamepad_tx.clone().map(|tx| GamepadLink {
                features: session.host_features,
                tx,
                local: session.local_gamepad.clone(),
                watching: false,
            });
            s.control = Some(session.cmd_tx.clone());
            s.text_focus_watch = session.text_focus_watch.clone();
            s.probe = Some(probe_tx);
            s.media_pause = Some(pause_tx);
            s.network_profile_tx = Some(profile_tx);
            initial_profile = s.network_profile;
            s.pin = None;
            s.clipboard = clipboard.then(|| clip.clone());
            carried_local_clipboard = clipboard
                .then(|| s.pending_local_clipboard.take())
                .flatten();
            s.audio = Arc::new(removent_client::audio::AudioQueue::default());
            s.reported_audio_active = false;
            s.audio_rate = params.sample_rate;
            s.audio_channels = params.channels;
        });
        if let Some(text) = carried_local_clipboard {
            clip.set_local(&text);
        }
        if initial_profile.0 != removent_proto::NetworkProfile::Normal || initial_profile.1 > 0 {
            session.set_network_profile(initial_profile.0, initial_profile.1);
        }
        attempt.recovery.connected();
        attempt.event(
            json!({"type":"ready", "codec":format!("{:?}", session.negotiated.video.codec),
            "audio":params.enabled, "sample_rate":params.sample_rate, "channels":params.channels,
            "clipboard":clipboard, "refresh":true, "mobile_host":session.is_mobile_host(),
            "host_os":session.host_os(),
            "supports_media_pause":session.supports_media_pause(),
            "supports_text_focus":session.text_focus_watch.is_some(),
            "gamepad":session.gamepad_tx.is_some() && session.host_features & removent_proto::feature_bits::GAMEPAD != 0,
            "local_gamepad":session.gamepad_tx.is_some() && session.host_features & removent_proto::feature_bits::LOCAL_GAMEPAD != 0,
            "supports_network_hint":session.supports_network_hint(),
            "fingerprint":hex::encode(peer_pin), "resolved":resolved}),
        );
        let mut pcm_open = params.enabled;
        let mut cursor_open = true;
        let mut probe_nonce: u64 = 1;
        let mut probe_deadline: Option<tokio::time::Instant> = None;
        let mut probe_expected_pong: u64 = 0;
        let mut probe_check = tokio::time::interval(Duration::from_millis(150));
        probe_check.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            tokio::select! {
                frame = session.decoded_bgra_rx.recv() => {
                    match frame {
                        Some(f) => {
                            probe_deadline = None;
                            attempt.frame(f);
                        }
                        None => break,
                    }
                }
                Some(()) = session.gamepad_failure.recv(), if session.gamepad_tx.is_some() => {
                    attempt.event(json!({"type":"gamepad_unavailable"}));
                }
                Some(focus) = session.text_focus_rx.recv(), if session.text_focus_watch.is_some() => {
                    let bounds = match focus {
                        removent_proto::TextInputFocus::Inactive => None,
                        removent_proto::TextInputFocus::Active(bounds) => Some(bounds),
                    };
                    attempt.event(json!({"type":"text_input_focus", "bounds":bounds}));
                }
                cursor = session.cursor_rx.recv(), if cursor_open => {
                    match cursor {
                        Some(c) => attempt.cursor(c),
                        None => cursor_open = false,
                    }
                }
                pcm = session.decoded_pcm_rx.recv(), if pcm_open => {
                    match pcm {
                        Some(pcm) => attempt.update(|s| {
                            s.audio.push(pcm);
                        }),
                        None => pcm_open = false,
                    }
                }
                paused = pause_rx.recv() => {
                    if let Some(paused) = paused {
                        session.set_media_paused(paused);
                    }
                }
                profile = profile_rx.recv() => {
                    if let Some((profile, max_bitrate_kbps)) = profile {
                        session.set_network_profile(profile, max_bitrate_kbps);
                    }
                }
                probe = probe_rx.recv() => {
                    if probe.is_some() {
                        session.set_media_paused(false);
                        probe_nonce = probe_nonce.wrapping_add(1).max(1);
                        probe_expected_pong = probe_nonce;
                        let _ = session.cmd_tx.try_send(ControlMsg::KeyframeRequest);
                        let _ = session.cmd_tx.try_send(ControlMsg::Ping { ts_us: probe_nonce });
                        probe_deadline = Some(tokio::time::Instant::now() + Duration::from_millis(1500));
                    }
                }
                _ = probe_check.tick(), if probe_deadline.is_some() => {
                    if session.last_pong_us() == probe_expected_pong {
                        probe_deadline = None;
                    } else if probe_deadline.is_some_and(|d| tokio::time::Instant::now() >= d) {
                        session.interrupt_for_recovery();
                        break;
                    }
                }
            }
        }
        attempt.recovery.observe_session_outcome(&session);
        let interrupted = session.was_interrupted();
        let unacked_local = if interrupted && clipboard {
            clip.unacked_local_text(session.acked_clipboard_change_count())
        } else {
            None
        };
        attempt.update(|s| {
            s.input = None;
            s.gamepad = None;
            s.control = None;
            s.text_focus_watch = None;
            s.probe = None;
            s.media_pause = None;
            s.network_profile_tx = None;
            s.audio.clear();
            s.clipboard = None;
            s.remote_clipboard = None;
            if let Some(text) = unacked_local {
                s.pending_local_clipboard = Some(text);
            }
        });
        if !interrupted {
            return Ok(());
        }
        anyhow::bail!("Connection interrupted")
    }
}
