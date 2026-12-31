//! Synthetic loopback host for iOS simulator acceptance. Never captures a screen
//! or injects real input. The PIN/status endpoint is bound to loopback only.
use removent_core::{DataPaths, MemoryClipboard, PeersStore, TextClipboard};
use removent_host::{HostConfig, HostInteractions, RecorderInputSink};
use removent_net::{PinState, RvpConnection};
use removent_proto::{KeyKind, MouseKind, TextInputFocus};
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let paths = DataPaths {
        root: dir.path().into(),
    };
    let identity = removent_core::identity::load_or_create(&paths, "Mobile Test Computer")?;
    let invitation_mode = std::env::var("REMOVENT_FIXTURE_INVITATION").unwrap_or_default();
    let proactive = invitation_mode == "1";
    let local_invitation = invitation_mode == "loopback";
    let mobile_host = std::env::var("REMOVENT_FIXTURE_MOBILE_HOST").as_deref() == Ok("1");
    // Optional isolated review content goes through the normal encoder/transport.
    let width: usize = std::env::var("REMOVENT_FIXTURE_WIDTH")
        .unwrap_or_else(|_| "640".into())
        .parse()?;
    let height: usize = std::env::var("REMOVENT_FIXTURE_HEIGHT")
        .unwrap_or_else(|_| "360".into())
        .parse()?;
    anyhow::ensure!(
        (64..=3840).contains(&width) && (64..=2160).contains(&height),
        "invalid fixture dimensions"
    );
    let review_frame = std::env::var("REMOVENT_FIXTURE_BGRA")
        .ok()
        .map(std::fs::read)
        .transpose()?;
    if let Some(frame) = &review_frame {
        anyhow::ensure!(
            frame.len() == width * height * 4,
            "invalid fixture BGRA size"
        );
    }

    let invitation = if proactive || local_invitation {
        Some(removent_core::pairing_invitation::Invitation::generate(
            &paths,
        )?)
    } else {
        None
    };
    let advertisement = if proactive {
        let ad = removent_net::Advertiser::start(
            "Mobile Test Computer",
            &identity.short_fingerprint_hex(),
            48689,
            removent_proto::Caps::all(),
        )?;
        ad.set_pairing(invitation.as_ref().map(|i| i.advertisement()))?;
        Some(ad)
    } else {
        None
    };
    let _keep_advertisement = advertisement;
    let (endpoint, _) = removent_net::make_server_endpoint(
        if proactive {
            "0.0.0.0:48689"
        } else {
            "127.0.0.1:48689"
        }
        .parse()?,
        &identity,
        PinState::new([], true),
    )?;
    // Optional local QUIC relay verifies the two consecutive mobile trust prompts.
    if std::env::var("REMOVENT_FIXTURE_RELAY").as_deref() == Ok("1") {
        use removent_relay::config::{Room, ServerConfig, TunnelConfig, token_hash};
        let relay_paths = DataPaths {
            root: paths.root.join("relay"),
        };
        let relay = removent_core::identity::load_or_create(&relay_paths, "Mobile Test Relay")?;
        let address = "127.0.0.1:48691".parse()?;
        let relay_endpoint = removent_relay::server_endpoint(address, &relay)?;
        let host_token = "11".repeat(32);
        let config = ServerConfig {
            updates: Default::default(),
            listen: address,
            allowed_cidrs: vec![],
            identity_dir: relay_paths.root,
            max_connections: 16,
            max_clients_per_room: 4,
            max_bytes_per_second: 1_000_000_000,
            rooms: vec![Room {
                name: "office".into(),
                host_token_sha256: hex::encode(token_hash(&host_token)?),
                client_token_sha256: hex::encode(token_hash(&"22".repeat(32))?),
                host_public_keys: vec![],
                client_public_keys: vec![],
            }],
        };
        tokio::spawn(removent_relay::server::serve(
            relay_endpoint,
            config,
            tokio_util::sync::CancellationToken::new(),
        ));
        let tunnel = TunnelConfig {
            server: format!("removent://{address}"),
            transport: removent_core::removent_uri::RelayTransport::Quic,
            insecure_loopback: false,
            server_name: String::new(),
            accept_invalid_certificate: false,
            server_fingerprint: relay.fingerprint_hex(),
            host_fingerprint: identity.fingerprint_hex(),
            room: "office".into(),
            token: host_token,
        };
        let target = endpoint.local_addr()?;
        let host_identity = identity.clone();
        tokio::spawn(async move {
            loop {
                if let Ok(tunnel) =
                    removent_relay::client::connect_host(&tunnel, &host_identity).await
                {
                    let _ = tunnel.run(target).await;
                }
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
        });
    }
    let pin = Arc::new(Mutex::new(String::new()));
    let pin_generation = Arc::new(std::sync::atomic::AtomicU64::new(0));
    let gamepad = std::env::var("REMOVENT_FIXTURE_GAMEPAD").as_deref() == Ok("1");
    let recorder = Arc::new(RecorderInputSink {
        gamepad: gamepad.then(|| {
            Arc::new(Mutex::new(removent_host::input_sink::RecordedGamepad {
                local: Some(removent_proto::GamepadState {
                    buttons: 0x2000,
                    ly: 18000,
                    ..Default::default()
                }),
                ..Default::default()
            }))
        }),
        ..Default::default()
    });
    let text_focus = std::env::var("REMOVENT_FIXTURE_TEXT_FOCUS").as_deref() == Ok("1");
    if text_focus {
        *recorder.text_focus.lock().unwrap() = Some(TextInputFocus::Inactive);
    }
    let clipboard = MemoryClipboard::new();
    clipboard
        .write("Removent mobile clipboard fixture")
        .map_err(anyhow::Error::msg)?;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:48690").await?;
    let status_pin = pin.clone();
    let status_generation = pin_generation.clone();
    let status_input = recorder.clone();
    let status_clip = clipboard.clone();
    let status_paths = paths.clone();
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let mut request = [0; 1024];
            let _ = stream.read(&mut request).await;
            let auth_mode =
                std::env::var("REMOVENT_FIXTURE_AUTH").unwrap_or_else(|_| "pairing_code".into());
            let auth = removent_core::AuthenticationSettings {
                mode: removent_core::AuthenticationMode::Otp,
                otp_secret: "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ".into(),
                ..Default::default()
            };
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_secs();
            let typed_text: String = status_input
                .events
                .lock()
                .unwrap()
                .iter()
                .filter_map(|event| match event {
                    removent_host::RecordedInput::Key {
                        kind: removent_proto::KeyKind::Down,
                        unicode: Some(ch),
                        ..
                    } => Some(*ch),
                    _ => None,
                })
                .collect();
            let keys: Vec<_> = status_input.events.lock().unwrap().iter().filter_map(|event| {
                match event {
                    removent_host::RecordedInput::Key { vk, mods, kind, unicode: None } => Some(serde_json::json!({
                        "code":vk, "modifiers":mods.bits(), "down":*kind == removent_proto::KeyKind::Down
                    })),
                    _ => None,
                }
            }).collect();
            let (touches, system_actions) = {
                let events = status_input.events.lock().unwrap();
                let mut touches = Vec::new();
                let mut actions = Vec::new();
                for event in events.iter() {
                    match event {
                        removent_host::RecordedInput::Touch { phase, points } => {
                            touches.push(serde_json::json!({"phase": phase, "points": points}));
                        }
                        removent_host::RecordedInput::SystemAction(action) => actions.push(*action),
                        _ => {}
                    }
                }
                (touches, actions)
            };
            let (reports, watching) = status_input
                .gamepad
                .as_ref()
                .map(|p| {
                    let pad = p.lock().unwrap();
                    (pad.reports.clone(), pad.watching)
                })
                .unwrap_or_default();
            let invitation = removent_core::pairing_invitation::Invitation::load(&status_paths)
                .ok()
                .flatten();
            let body = serde_json::json!({"relay":std::env::var("REMOVENT_FIXTURE_RELAY").as_deref() == Ok("1"), "auth_mode":auth_mode, "otp":auth.totp().unwrap().generate(now).to_string(), "pin":*status_pin.lock().unwrap(),
                "mobile_host":mobile_host, "text_focus":text_focus, "touches":touches, "system_actions":system_actions,
                "gamepad":gamepad, "gamepad_reports":reports, "gamepad_watching":watching,
                "focus_queries":status_input.focus_queries.load(std::sync::atomic::Ordering::Relaxed),
                "pin_generation":status_generation.load(std::sync::atomic::Ordering::SeqCst),
                "inputs":status_input.events.lock().unwrap().len(),
                "typed_text":typed_text,
                "keys":keys,
                "clipboard":status_clip.read().unwrap_or_default(),
                "local_advertisement":invitation.as_ref().filter(|_| local_invitation).map(|i| i.advertisement()),
                "invitation":invitation.map(|i| i.code().expose().to_owned())})
            .to_string();
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = stream.write_all(response.as_bytes()).await;
        }
    });
    println!("Synthetic RVP host: 127.0.0.1:48689; status: http://127.0.0.1:48690");
    let mut peers = PeersStore::in_memory();
    while let Some(incoming) = endpoint.accept().await {
        let conn = match incoming.await {
            Ok(c) => RvpConnection::new(c),
            Err(e) => {
                eprintln!("{e}");
                continue;
            }
        };
        let pin = pin.clone();
        let pin_generation = pin_generation.clone();
        let cfg = HostConfig {
            authentication: match std::env::var("REMOVENT_FIXTURE_AUTH").as_deref() {
                Ok("password") => removent_core::AuthenticationSettings {
                    mode: removent_core::AuthenticationMode::Password,
                    password: "fixture-password".into(),
                    ..Default::default()
                },
                Ok("otp") => removent_core::AuthenticationSettings {
                    mode: removent_core::AuthenticationMode::Otp,
                    otp_secret: "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ".into(),
                    ..Default::default()
                },
                Ok("none") => removent_core::AuthenticationSettings {
                    mode: removent_core::AuthenticationMode::None,
                    ..Default::default()
                },
                Ok("system_account") => Default::default(),
                _ => removent_core::AuthenticationSettings {
                    mode: removent_core::AuthenticationMode::PairingCode,
                    ..Default::default()
                },
            },
            auth_paths: Some(paths.clone()),
            device_name: "Mobile Test Computer".into(),
            audio_available: std::env::var("REMOVENT_FIXTURE_NO_AUDIO").as_deref() != Ok("1"),
            preapproved_only: false,
            admission: removent_core::AdmissionMode::AlwaysAsk,
            video_bitrate_kbps: 3000,
            video_fps: 30,
            input_sink: Some(recorder.clone()),
            local_clip: Some(clipboard.clone()),
            mobile_host,
        };
        let result = removent_host::serve_connection(
            conn.clone(),
            &identity,
            &mut peers,
            &cfg,
            HostInteractions {
                show_pairing_pin: Box::new(move |value| {
                    *pin.lock().unwrap() = value;
                    pin_generation.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                }),
                admission_prompt: Box::new(|_, _| Box::pin(async { true })),
            },
            removent_proto::DisplayInfo {
                id: 1,
                w_px: width as u32,
                h_px: height as u32,
                scale: 1.,
                dpi: 96,
                is_main: true,
            },
        )
        .await;
        let (session, kf, quality, commands, sink, source) = match result {
            Ok(s) => s,
            Err(e) => {
                eprintln!("{e}");
                continue;
            }
        };
        let mut delivery = removent_host::delivery::DeliveryHealth::new(conn.clone());
        delivery.configure_media(
            session.media_features & !removent_proto::feature_bits::VIDEO_TRANSPORT,
        );
        let deps = removent_host::ControlPumpDeps {
            automation: None,
            conn: conn.clone(),
            kf_tx: None,
            controller: None,
            window_ms: 250,
            input: Some(recorder.clone()),
            local_clip: Some(clipboard.clone()),
            quality_tx: None,
            caps: session.peer_caps,
            clip_state: session.clip_state.clone(),
            cancel: session.cancel.clone(),
            peer_fp: Some(session.peer_fp_hex.clone()),
            delivery: Some(Arc::new(delivery)),
        };
        let pump = removent_host::spawn_control_pump(source, sink, deps, commands);
        let (tx, rx) = removent_core::latest::channel();
        let video = removent_host::spawn_video_loop(
            conn.open_media_stream().await?,
            rx,
            kf,
            quality,
            session.ack.video.codec,
            width,
            height,
            3000,
            30,
            session.cancel.clone(),
            None,
            0,
            None,
            None,
        );
        let (atx, arx) = tokio::sync::mpsc::channel(8);
        let audio = if session.ack.audio.enabled {
            Some(removent_host::spawn_audio_loop(
                conn.open_media_stream().await?,
                arx,
                64,
                session.cancel.clone(),
            ))
        } else {
            None
        };
        let mut tick = tokio::time::interval(Duration::from_millis(10));
        let mut index = 0u64;
        let mut processed = recorder.events.lock().unwrap().len();
        let mut active = TextInputFocus::Inactive;
        if text_focus {
            *recorder.text_focus.lock().unwrap() = Some(active);
        }
        loop {
            tokio::select! { _ = conn.inner().closed() => break, _ = tick.tick() => {} }
            if index.is_multiple_of(3) {
                let mut frame = review_frame
                    .clone()
                    .unwrap_or_else(|| vec![0u8; width * height * 4]);
                if review_frame.is_none() {
                    for y in 0..height {
                        for x in 0..width {
                            let offset = (y * width + x) * 4;
                            frame[offset] = (x * 255 / width) as u8;
                            frame[offset + 1] = (y * 255 / height) as u8;
                            frame[offset + 2] = if x / 40 % 2 == y / 40 % 2 { 220 } else { 40 };
                            frame[offset + 3] = 255;
                        }
                    }
                    let x = (index as usize * 3) % (width - 20);
                    for y in (height / 2)..(height / 2 + 20) {
                        for xx in x..x + 20 {
                            frame[(y * width + xx) * 4..(y * width + xx) * 4 + 4]
                                .copy_from_slice(&[255, 255, 255, 255]);
                        }
                    }
                    if text_focus {
                        let events = recorder.events.lock().unwrap();
                        for event in &events[processed..] {
                            active = field_after(event, active, width, height);
                        }
                        processed = events.len();
                        drop(events);
                        *recorder.text_focus.lock().unwrap() = Some(active);
                        for field in FIELDS {
                            let [left, top, right, bottom] = field.map(usize::from);
                            let color = if active == TextInputFocus::Active(field) {
                                [255, 221, 130, 255]
                            } else {
                                [245, 245, 245, 255]
                            };
                            for y in top * height / 65535..bottom * height / 65535 {
                                for x in left * width / 65535..right * width / 65535 {
                                    let offset = (y * width + x) * 4;
                                    frame[offset..offset + 4].copy_from_slice(&color);
                                }
                            }
                        }
                    }
                }
                if tx
                    .send(removent_media_capture::CapturedVideoFrame::new(
                        frame,
                        width,
                        height,
                        (index * 10000) as i64,
                    ))
                    .is_err()
                {
                    break;
                }
            }
            if audio.is_some() {
                let samples = (0..480)
                    .flat_map(|n| {
                        let phase =
                            (index * 480 + n) as f64 * 440. * std::f64::consts::TAU / 48000.;
                        let value = (phase.sin() * 800.) as i16;
                        [value, value]
                    })
                    .collect();
                let _ = atx.try_send(removent_media_capture::AudioFrame {
                    samples,
                    pts_micros: (index * 10000) as i64,
                });
            }
            index += 1;
        }
        video.abort();
        pump.abort();
        if let Some(audio) = audio {
            audio.abort();
        }
    }
    Ok(())
}

const FIELDS: [[u16; 4]; 2] = [[22000, 10500, 43535, 15500], [22000, 50035, 43535, 55035]];

fn field_after(
    event: &removent_host::RecordedInput,
    active: TextInputFocus,
    width: usize,
    height: usize,
) -> TextInputFocus {
    use removent_host::RecordedInput::*;
    match event {
        Mouse {
            kind: MouseKind::LeftUp,
            x,
            y,
            ..
        } => {
            let (x, y) = (
                (*x * 65535. / width as f32) as u16,
                (*y * 65535. / height as f32) as u16,
            );
            FIELDS
                .into_iter()
                .find(|[l, t, r, b]| *l <= x && x <= *r && *t <= y && y <= *b)
                .map_or(TextInputFocus::Inactive, TextInputFocus::Active)
        }
        Key {
            kind: KeyKind::Down,
            vk: 48,
            ..
        } => {
            let next = usize::from(active == TextInputFocus::Active(FIELDS[0]));
            TextInputFocus::Active(FIELDS[next])
        }
        Key {
            kind: KeyKind::Down,
            vk: 53,
            ..
        } => TextInputFocus::Inactive,
        _ => active,
    }
}
