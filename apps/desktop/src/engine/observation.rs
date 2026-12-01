use super::*;
use removent_client::{automation::broker::Attachment, host_pins};
use std::time::Duration;

/// Join an authenticated local automation session for viewing. A viewer has no
/// control sender, and its lifetime cannot end or reconnect the owner's RVP session.
pub(super) async fn watch_existing(
    request: &ConnectionRequest,
    paths: &DataPaths,
    attempt: &ClientAttempt,
) -> Result<bool> {
    if request.protocol != ConnectionProtocol::Removent || request.pairing_code.is_some() {
        return Ok(false);
    }
    let pin = if let Some(route) = &request.relay {
        let Ok(route) = route.validated(false) else {
            return Ok(false);
        };
        let destination = format!("relay:{}:{}", route.endpoint, request.address.host);
        let trust =
            host_pins::for_connection(paths, &destination, route.optional_host_pin(), false)?;
        if trust.needs_confirmation {
            None
        } else {
            trust.expected
        }
    } else {
        let addresses = tokio::time::timeout(
            Duration::from_secs(2),
            tokio::net::lookup_host((request.address.host.as_str(), request.address.port)),
        )
        .await;
        match addresses {
            Ok(Ok(mut addresses)) => match addresses.next() {
                Some(addr) => host_pins::lookup(paths, &addr.to_string())?,
                None => None,
            },
            _ => None,
        }
    };
    let Some(pin) = pin else { return Ok(false) };
    let attachment = match Attachment::find(paths, pin).await {
        Ok(Some(attachment)) => attachment,
        Ok(None) => return Ok(false),
        Err(error) => {
            tracing::debug!(%error, "could not discover a local preview");
            return Ok(false);
        }
    };
    let Some(codec) = attachment.info.preview_codec.clone() else {
        return Ok(false);
    };
    attempt.claim_fingerprint(pin)?;
    let mut preview = attachment.subscribe_preview().await?;
    let frames = attempt.publish_frames(None, codec)?;
    while let Some(frame) = preview.next_frame().await? {
        if frames.send(frame).is_err() {
            break;
        }
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use removent_client::automation::broker::Publisher;
    use removent_net::{RvpConnection, make_server_endpoint};

    #[test]
    fn desktop_opens_a_pinned_read_only_viewer_and_ends_it_with_the_owner() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths {
            root: dir.path().join("controller"),
        };
        let host_paths = DataPaths {
            root: dir.path().join("host"),
        };
        let engine = Engine::with_state(
            tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()
                .unwrap(),
            paths.clone(),
            Settings::default(),
        );
        let events = engine.events_rx.lock().unwrap().take().unwrap();
        let local = engine.identity().unwrap();
        let remote = removent_core::identity::load_or_create(&host_paths, "Preview host").unwrap();
        let (server, host_conn, address, owner, source) = engine.rt.block_on(async {
            let (server, _) = make_server_endpoint(
                "127.0.0.1:0".parse().unwrap(),
                &remote,
                PinState::new([local.fingerprint], false),
            )
            .unwrap();
            let (client, _) = make_client_endpoint(
                "127.0.0.1:0".parse().unwrap(),
                &local,
                PinState::new([remote.fingerprint], false),
            )
            .unwrap();
            let address = server.local_addr().unwrap();
            host_pins::remember(&paths, &address.to_string(), remote.fingerprint, false).unwrap();
            let (local_conn, host_conn) = tokio::time::timeout(Duration::from_secs(3), async {
                tokio::join!(client.connect(address, "removent").unwrap(), async {
                    server.accept().await.unwrap().await
                })
            })
            .await
            .unwrap();
            let (tx, rx) = removent_core::latest::channel();
            let local_conn = RvpConnection::new(local_conn.unwrap());
            let owner = Publisher::start_preview(&paths, local_conn.clone(), 0, "H264".into(), rx)
                .await
                .unwrap();
            assert!(Publisher::start(&paths, local_conn, 0).await.is_err());
            tx.send(VideoFrame {
                width: 2,
                height: 2,
                surface: None,
                data: vec![80; 16],
                pts_us: 1,
            })
            .unwrap();
            (server, host_conn.unwrap(), address, owner, tx)
        });
        let viewer = engine.connect_to(address).unwrap();
        let generation = viewer.client_generation();
        let next_event = || events.recv_timeout(Duration::from_secs(3)).unwrap();
        loop {
            match next_event() {
                UiEvent::SessionReady { codec, .. } => {
                    assert_eq!(codec, "H264");
                    break;
                }
                UiEvent::ClientRecovery { .. } => continue,
                event => panic!("Unexpected event before preview: {event:?}"),
            }
        }
        assert!(viewer.client_is_observing());
        assert!(!viewer.client_input_ready(generation));
        let mut frames = viewer.take_client_frames().unwrap();
        let first = engine.rt.block_on(async {
            tokio::time::timeout(Duration::from_secs(3), frames.recv())
                .await
                .unwrap()
                .unwrap()
        });
        assert_eq!(first.data, vec![80; 16]);
        host_conn.close(0u32.into(), b"automation ended");
        loop {
            match next_event() {
                UiEvent::SessionClosed {
                    generation: seen, ..
                } => {
                    assert_eq!(seen, generation);
                    break;
                }
                UiEvent::ClientRecovery { .. } => continue,
                event => panic!("Unexpected event after preview: {event:?}"),
            }
        }
        drop((server, owner, source));
    }
}
