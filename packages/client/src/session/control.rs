use super::*;

/// Build the session: media loops + control pump + clipboard poller.
pub(super) fn build_session(
    conn: RvpConnection,
    sink: ControlSink,
    mut source: ControlSource,
    ack: NegotiateAck,
    cfg: ClientConfig,
    host_features: u64,
) -> Result<ClientSession, ConnectError> {
    let mut cfg = cfg;
    if !cfg.caps.clipboard {
        cfg.local_clip = None;
    }
    let (cmd_tx, mut cmd_rx) = mpsc::channel::<ControlMsg>(64);
    let (input_tx, mut input_rx) = crate::input_queue::channel();
    let (decoded_bgra_tx, decoded_bgra_rx) = removent_core::latest::channel();
    let (cursor_tx, cursor_rx) = removent_core::latest::channel();
    let (decoded_pcm_tx, decoded_pcm_rx) = mpsc::channel(6);

    let resume_token = Arc::new(Mutex::new(ack.resume_token));
    let last_kf = Arc::new(Mutex::new(None));
    let last_pong_us = Arc::new(std::sync::atomic::AtomicU64::new(0));
    let network_state = Arc::new(Mutex::new(crate::video_feedback::ClientNetworkState {
        hevc_fallback: cfg!(windows)
            && host_features & removent_proto::feature_bits::HEVC_WITH_FALLBACK != 0,
        supports_network_hint: host_features & removent_proto::feature_bits::NETWORK_HINT != 0,
        ..Default::default()
    }));

    // Media receive: stream count follows the negotiation result (when audio.enabled is
    // off there is only a video stream).
    let dispatch = spawn_media_loops(
        conn.clone(),
        decoded_bgra_tx,
        decoded_pcm_tx,
        ack.audio.enabled,
        cfg.native_video,
        cmd_tx.clone(),
        last_kf.clone(),
        network_state.clone(),
    );

    // Session-level clipboard state: the pump and poller share the suppress singleton
    // to prevent echo loops.
    let clip_state = cfg
        .local_clip
        .as_ref()
        .map(|clip| Arc::new(ClipSyncState::new(clip.as_ref())));
    let local_clip = cfg.local_clip.clone();
    let last_quality = Arc::new(Mutex::new(None));

    let quality = last_quality.clone();
    let pump_clip_state = clip_state.clone();
    let pump_resume_token = resume_token.clone();
    // Local clipboard changes → send to the peer (shares suppress state with the pump).
    let poller = cfg.local_clip.clone().map(|clip| {
        removent_core::spawn_clipboard_poller(
            clip,
            clip_state.clone().expect("clip_state with clip"),
            cmd_tx.clone(),
            250,
        )
    });

    let (mut clipboard, clipboard_tx) = removent_net::clipboard::ClipboardReader::new(conn.clone());
    let paste_ack = Arc::new(Mutex::new(None::<(u32, oneshot::Sender<()>)>));
    let input_commands = cmd_tx.clone();
    let input_clip = cfg.local_clip.clone();
    let input_state = clip_state.clone();
    let input_clipboard = clipboard_tx.clone();
    let input_paste_ack = paste_ack.clone();
    let input_conn = conn.clone();
    let input_forwarder = tokio::spawn(async move {
        while let Some(event) = input_rx.recv().await {
            if is_paste_for_host(&event.message, host_features)
                && let (Some(clip), Some(state)) = (&input_clip, &input_state)
                && clip.should_force_paste_snapshot(state.acked_change_count())
            {
                let snapshot = match state.snapshot(clip.as_ref(), true) {
                    Ok(Some(snapshot)) => snapshot,
                    // Unsupported/oversized content must not paste stale remote text.
                    _ => {
                        tracing::warn!("paste skipped: local text clipboard unavailable");
                        input_rx.record_sent(event.queued_at, false);
                        continue;
                    }
                };
                let ControlMsg::ClipboardSync { seq, .. } = &snapshot else {
                    unreachable!()
                };
                let (tx, rx) = oneshot::channel();
                *input_paste_ack.lock().unwrap() = Some((*seq, tx));
                let delivered = tokio::time::timeout(Duration::from_secs(5), async {
                    input_clipboard.send_reliable(snapshot).await.ok()?;
                    rx.await.ok()
                })
                .await;
                if !matches!(delivered, Ok(Some(()))) {
                    // Closing triggers the host's held-input cleanup. Never send
                    // a paste after a failed/expired clipboard transfer.
                    input_conn
                        .inner()
                        .close(0u32.into(), b"clipboard paste timed out");
                    break;
                }
            }
            if input_commands.send(event.message).await.is_err() {
                break;
            }
            input_rx.record_sent(event.queued_at, true);
        }
    });

    let (closed_tx, closed) = oneshot::channel();
    let cleanup = PumpCleanup {
        conn: conn.clone(),
        media: dispatch.abort_handle(),
        input: input_forwarder.abort_handle(),
        clipboard: poller.as_ref().map(|task| task.abort_handle()),
        closed: Some(closed_tx),
    };
    let clean_end = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let pump_clean_end = clean_end.clone();
    let pump_pong = last_pong_us.clone();
    let pump = tokio::spawn(async move {
        let _cleanup = cleanup;
        let mut writer =
            removent_net::control_writer::ControlWriter::with_clipboard(sink, clipboard_tx);
        let fallback_clip_state = ClipSyncState::new(&removent_core::MemoryClipboard::default());
        loop {
            tokio::select! {
                result = writer.progress(), if writer.has_pending() => {
                    if !matches!(result, Ok(false)) { break; }
                }
                item = clipboard.next(&mut source) => {
                    let Some(item) = item else { break };
                    let Ok(item) = item else { break };
                    match item {
                        ControlItem::Msg(m) => match *m {
                            ControlMsg::ClipboardSync { seq, format, data } => {
                                if format == removent_proto::ClipFormat::TextUtf8
                                    && let Some(clip) = local_clip.as_ref() {
                                    let state = pump_clip_state
                                        .as_ref()
                                        .map(Arc::as_ref)
                                        .unwrap_or(&fallback_clip_state);
                                    if let Err(e) = removent_core::apply_incoming_clip(
                                        clip.as_ref(),
                                        state,
                                        &data,
                                    ) {
                                        tracing::warn!(err=%e, "clipboard apply failed");
                                    }
                                }
                                // An Ack confirms receipt, not that this endpoint had a
                                // local pasteboard bridge. Always acknowledge the message
                                // so a sender cannot remain blocked when clipboard support
                                // is disabled or unavailable on this side.
                                if writer.enqueue(ControlMsg::ClipboardAck { seq }).is_err() {
                                    break;
                                }
                            }
                            ControlMsg::ClipboardAck { seq } => {
                                if let Some(state) = pump_clip_state.as_ref() {
                                    state.note_ack(seq);
                                }
                                let mut pending = paste_ack.lock().unwrap();
                                if pending.as_ref().is_some_and(|(expected, _)| *expected == seq)
                                    && let Some((_, tx)) = pending.take()
                                {
                                    let _ = tx.send(());
                                }
                            }
                            ControlMsg::Ping { ts_us } => {
                                if writer.enqueue(ControlMsg::Pong { ts_us }).is_err() {
                                    break;
                                }
                            }
                            ControlMsg::Pong { ts_us } => {
                                pump_pong.store(ts_us, std::sync::atomic::Ordering::Relaxed);
                            }
                            ControlMsg::CursorShape {
                                w,
                                h,
                                hotspot_x,
                                hotspot_y,
                                rgba,
                                ..
                            } => {
                                if w == 0 || h == 0 {
                                    let _ = cursor_tx.send(crate::CursorUpdate::Hidden);
                                } else if w <= 256
                                    && h <= 256
                                    && rgba.len() == usize::from(w) * usize::from(h) * 4
                                {
                                    let _ = cursor_tx.send(crate::CursorUpdate::Bitmap {
                                        width: w,
                                        height: h,
                                        hotspot_x: hotspot_x.min(w - 1),
                                        hotspot_y: hotspot_y.min(h - 1),
                                        rgba,
                                    });
                                }
                            }
                            ControlMsg::QualityControl {
                                bitrate_kbps,
                                fps,
                                scale,
                                ..
                            } => {
                                let next = Some((bitrate_kbps, fps, scale));
                                let mut slot = quality.lock().unwrap();
                                if *slot != next {
                                    *slot = next;
                                    tracing::debug!(
                                        bitrate_kbps,
                                        fps,
                                        scale,
                                        "host quality control"
                                    );
                                }
                            }
                            // resume rotation (§7.4): the host sends back an ack with the new token after resume.
                            ControlMsg::NegotiateReply { ack } => {
                                if let Some(t) = ack.resume_token {
                                    *pump_resume_token.lock().unwrap() = Some(t);
                                }
                            }
                            ControlMsg::SessionEnd { reason } => {
                                tracing::warn!(?reason, "host ended the session");
                                pump_clean_end.store(true, std::sync::atomic::Ordering::SeqCst);
                                break;
                            },
                            _ => {}
                        },
                        ControlItem::Skipped => continue,
                    }
                }
                maybe_cmd = cmd_rx.recv(), if writer.accepts_commands() => {
                    match maybe_cmd {
                        Some(msg @ ControlMsg::SessionEnd { .. }) => {
                            pump_clean_end.store(true, std::sync::atomic::Ordering::SeqCst);
                            // Outbound SessionEnd must actually reach the peer before we exit.
                            if writer.enqueue(msg).is_err() { break; }
                        }
                        None => break,
                        Some(msg) => {
                            if writer.enqueue(msg).is_err() {
                                break;
                            }
                        }
                    }
                }
            }
        }
    });

    let mut tasks = vec![dispatch, pump, input_forwarder];
    if let Some(p) = poller {
        tasks.push(p);
    }

    Ok(ClientSession {
        host_features,
        conn,
        cmd_tx,
        input_tx,
        resume_token,
        negotiated: ack,
        decoded_bgra_rx,
        cursor_rx,
        decoded_pcm_rx,
        last_quality,
        last_pong_us,
        network_state,
        clip_state,
        last_kf,
        tasks,
        closed,
        clean_end,
    })
}

/// Teardown runs on EOF, SessionEnd, a send failure, panic or cancellation.
pub(super) struct PumpCleanup {
    pub(super) conn: RvpConnection,
    pub(super) media: tokio::task::AbortHandle,
    pub(super) input: tokio::task::AbortHandle,
    pub(super) clipboard: Option<tokio::task::AbortHandle>,
    pub(super) closed: Option<oneshot::Sender<()>>,
}

impl Drop for PumpCleanup {
    fn drop(&mut self) {
        self.media.abort();
        self.input.abort();
        if let Some(task) = &self.clipboard {
            task.abort();
        }
        self.conn
            .inner()
            .close(removent_net::quinn::VarInt::from_u32(0), b"session ended");
        if let Some(tx) = self.closed.take() {
            let _ = tx.send(());
        }
    }
}

/// Native hosts use macOS virtual keys. Include Paste and Match Style (Cmd+Opt+Shift+V),
/// but preserve Ctrl+Cmd+V and other application-specific shortcuts.
#[cfg(test)]
pub(super) fn is_paste(message: &ControlMsg) -> bool {
    is_paste_for_host(message, 0)
}

/// Host-OS-aware paste detection:
/// - macOS hosts (or legacy hosts without OS bits) paste with Cmd+V (and Cmd+Opt+Shift+V).
/// - Windows, Linux, and Android hosts paste with Ctrl+V (and Ctrl+Shift+V).
pub(super) fn is_paste_for_host(message: &ControlMsg, host_features: u64) -> bool {
    let ControlMsg::KeyEvent {
        vk_code: 9,
        modifiers,
        kind: removent_proto::KeyKind::Down,
        ..
    } = message
    else {
        return false;
    };
    let is_non_macos = host_features
        & (removent_proto::feature_bits::HOST_OS_WINDOWS
            | removent_proto::feature_bits::HOST_OS_LINUX
            | removent_proto::feature_bits::MOBILE_HOST)
        != 0;
    if is_non_macos {
        modifiers.contains(removent_proto::KeyModifiers::CONTROL)
            && !modifiers.intersects(
                removent_proto::KeyModifiers::COMMAND
                    | removent_proto::KeyModifiers::OPTION
                    | removent_proto::KeyModifiers::FUNCTION,
            )
    } else {
        modifiers.contains(removent_proto::KeyModifiers::COMMAND)
            && !modifiers.intersects(
                removent_proto::KeyModifiers::CONTROL | removent_proto::KeyModifiers::FUNCTION,
            )
    }
}
