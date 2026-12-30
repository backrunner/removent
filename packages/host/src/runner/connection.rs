//! Per-connection negotiation, media tasks and session cleanup.

use super::*;
use crate::session::{
    ControlPumpDeps, HostConfig, HostInteractions, serve_connection_with_pre_read,
    spawn_audio_loop_with_pause, spawn_control_pump_with_pause, spawn_video_loop_with_pause,
};

/// Resets the mDNS busy bit when the session task exits (any path).
struct BusyGuard(Arc<Advertiser>);

impl Drop for BusyGuard {
    fn drop(&mut self) {
        if let Err(e) = self.0.set_busy(false) {
            tracing::warn!(err=%e, "mDNS busy-bit reset failed");
        }
    }
}

/// Dropping a JoinHandle detaches it; session children must instead be aborted.
#[derive(Default)]
struct SessionTasks(Vec<tokio::task::JoinHandle<()>>);

impl Drop for SessionTasks {
    fn drop(&mut self) {
        for task in &self.0 {
            task.abort();
        }
    }
}

struct SessionExit {
    id: u64,
    cancel: CancellationToken,
    active: Arc<std::sync::Mutex<Option<super::ActiveSession>>>,
}

impl Drop for SessionExit {
    fn drop(&mut self) {
        self.cancel.cancel();
        let mut guard = self.active.lock().unwrap();
        if guard.as_ref().is_some_and(|a| a.id == self.id) {
            guard.take();
        }
    }
}

struct PairingDisplayGuard {
    shown: Arc<AtomicBool>,
    cbs: Arc<HostCallbacks>,
}

impl Drop for PairingDisplayGuard {
    fn drop(&mut self) {
        if self.shown.swap(false, Ordering::SeqCst) {
            (self.cbs.on_event)(HostEvent::PairingCleared);
        }
    }
}

pub(super) fn build_host_config(ctx: &ConnectionCtx) -> HostConfig {
    HostConfig {
        authentication: ctx.settings.authentication.clone(),
        auth_paths: Some(ctx.paths.clone()),
        audio_available: cfg!(any(target_os = "macos", target_os = "android"))
            && !ctx.settings.window_server_capture,
        preapproved_only: ctx.settings.paired_only,
        device_name: ctx.settings.device_name.clone(),
        admission: ctx.settings.admission,
        video_bitrate_kbps: removent_proto::MAX_VIDEO_BITRATE_KBPS,
        video_fps: removent_proto::MAX_VIDEO_FPS,
        input_sink: ctx.input_sink.clone(),
        local_clip: if ctx.settings.window_server_capture {
            None
        } else {
            ctx.local_clip.clone()
        },
        mobile_host: cfg!(target_os = "android"),
    }
}

/// Serves one accepted connection: negotiation/pairing, then the media session.
/// Holds the session semaphore permit until the session ends.
pub(super) async fn run_connection(
    ctx: ConnectionCtx,
    conn: RvpConnection,
    _permit: tokio::sync::OwnedSemaphorePermit,
    pre_read: Option<removent_net::PreReadHandshake>,
) {
    let Ok(_activity) = removent_core::update_gate::ActivityLease::acquire(&ctx.paths) else {
        if let Some(pre) = pre_read {
            super::reject_busy_pre_read(&conn, pre.send, pre.recv, ctx.settings.device_name).await;
        } else {
            reject_busy_inner(conn, ctx.settings.device_name, ctx.paths).await;
        }
        return;
    };
    // Reload peers per connection: pairing/grant changes take effect immediately.
    let mut peers = match PeersStore::load(&ctx.paths) {
        Ok(p) => p,
        Err(e) => {
            tracing::warn!(err=%e, "peers store load failed");
            return;
        }
    };
    let peer_fp = conn.peer_fingerprint().map(hex::encode).unwrap_or_default();
    if ctx.settings.paired_only && !peers.by_fingerprint(&peer_fp).is_some_and(|p| p.trusted) {
        conn.inner().close(1u32.into(), b"paired devices only");
        return;
    }

    let pairing_shown = Arc::new(AtomicBool::new(false));
    let _pairing_display = PairingDisplayGuard {
        shown: pairing_shown.clone(),
        cbs: ctx.cbs.clone(),
    };
    let shown_pin = pairing_shown.clone();
    let cb_pin = ctx.cbs.clone();
    let cb_adm = ctx.cbs.clone();
    let interactions = HostInteractions {
        show_pairing_pin: Box::new(move |pin| {
            shown_pin.store(true, Ordering::SeqCst);
            (cb_pin.show_pairing_pin)(pin);
        }),
        admission_prompt: Box::new(move |peer_name, fp16| {
            (cb_adm.admission_prompt)(peer_name, fp16)
        }),
    };

    let host_cfg = build_host_config(&ctx);

    let mut display_awake = None;
    let mut capture_display = None;
    let served = serve_connection_with_pre_read(
        conn.clone(),
        pre_read,
        &ctx.identity,
        &mut peers,
        &host_cfg,
        interactions,
        cfg!(any(
            target_os = "macos",
            target_os = "linux",
            windows,
            target_os = "android"
        )) && !ctx.settings.window_server_capture,
        || async {
            // Authentication and admission precede this callback, including
            // quick resume. Unapproved peers cannot wake the physical screen.
            display_awake = Some(super::display::DisplayAwake::new());
            let display = super::display::wait_for_display().await?;
            capture_display = Some(display.clone());
            Ok(display)
        },
    )
    .await;

    let (established, kf_rx, quality_rx, cmd_rx, sink, source) = match served {
        Ok(v) => v,
        Err(e) => {
            tracing::warn!(err=%e, "connection closed before session established");
            // Give a terminal protocol error time to reach the client before
            // the owning task closes QUIC (which otherwise races the error).
            let _ = tokio::time::timeout(Duration::from_secs(1), conn.inner().closed()).await;
            return;
        }
    };
    let display = capture_display.expect("established session has a prepared display");

    pairing_shown.store(false, Ordering::SeqCst);
    let peer_name = peers
        .by_fingerprint(&established.peer_fp_hex)
        .map(|p| p.name.clone())
        .unwrap_or_else(|| established.peer_name.clone());
    if host_cfg.authentication.mode == removent_core::AuthenticationMode::PairingCode {
        (ctx.cbs.on_event)(HostEvent::PairingDone {
            peer_name: peer_name.clone(),
        });
    }
    let session_events = SessionEventGuard::new(
        ctx.cbs.clone(),
        peer_name,
        established.peer_fp_hex.chars().take(16).collect(),
        format!("{:?}", established.ack.video.codec),
    );
    let session_id = session_events.id;

    // Advertise the busy bit while the session lives (reset on any exit path).
    if let Err(e) = ctx.advertiser.set_busy(true) {
        tracing::warn!(err=%e, "mDNS busy-bit set failed");
    }
    let _busy_guard = BusyGuard(ctx.advertiser.clone());
    // Expose the session metadata and stop token for shutdown and zombie preemption.
    *ctx.active_session.lock().unwrap() = Some(super::ActiveSession {
        id: session_id,
        peer_fp_hex: established.peer_fp_hex.clone(),
        cancel: established.cancel.clone(),
    });
    let _exit = SessionExit {
        id: session_id,
        cancel: established.cancel.clone(),
        active: ctx.active_session.clone(),
    };
    let mut tasks = SessionTasks::default();

    // Warn once if input injection would silently fail (Accessibility TCC).
    if host_cfg.input_sink.is_some() && !removent_input::accessibility_trusted() {
        tracing::warn!(
            "accessibility permission not granted; input injection will fail (System Settings > Privacy & Security > Accessibility)"
        );
    }

    // The control pump samples actual delivery and owns the complete quality state.
    let mut delivery = crate::delivery::DeliveryHealth::new(conn.clone());
    delivery.allow_fallback = established.allow_hevc_fallback
        && established.ack.video.codec == removent_proto::CodecId::Hevc;
    delivery.configure_media(established.media_features);
    let delivery = Arc::new(delivery);

    // Control pump: input injection / clipboard application / adaptive delivery
    // (trimmed by the peer's capabilities).
    let deps = ControlPumpDeps {
        automation: if !ctx.settings.window_server_capture
            && established.peer_caps.input
            && ctx
                .settings
                .automation_allowed_peers
                .split(',')
                .any(|fp| fp.len() == 64 && fp == established.peer_fp_hex)
        {
            match removent_automation::Executor::native_with_settings(
                established.cancel.clone(),
                &ctx.settings,
                ctx.settings
                    .automation_existing_browser_peers
                    .split(',')
                    .any(|fp| fp.len() == 64 && fp == established.peer_fp_hex),
            )
            .await
            {
                Ok(executor) => Some(executor),
                Err(error) => {
                    tracing::warn!(code=%error.code, "automation unavailable");
                    None
                }
            }
        } else {
            None
        },
        conn: conn.clone(),
        kf_tx: Some(established.keyframe_req_tx.clone()),
        controller: Some(established.controller.clone()),
        window_ms: 250,
        input: host_cfg.input_sink.clone(),
        local_clip: host_cfg.local_clip.clone(),
        quality_tx: Some(established.quality_tx.clone()),
        caps: established.peer_caps,
        clip_state: established.clip_state.clone(),
        cancel: established.cancel.clone(),
        peer_fp: Some(established.peer_fp_hex.clone()),
        delivery: Some(delivery.clone()),
    };
    let (media_paused_tx, media_paused_rx) = tokio::sync::watch::channel(false);
    tasks.0.push(spawn_control_pump_with_pause(
        source,
        sink,
        deps,
        cmd_rx,
        Some(media_paused_tx),
    ));

    // Capture at the connection ceiling; adaptation scales encoded frames within its range.
    let (video_tx, video_rx) =
        removent_core::latest::channel::<removent_media_capture::CapturedVideoFrame>();
    let (audio_tx, audio_rx) = tokio::sync::mpsc::channel::<removent_media_capture::AudioFrame>(32);
    let (cap_w, cap_h) = established
        .video_quality
        .unwrap_or_default()
        .fit_dimensions(display.w_px, display.h_px);
    let (w, h) = (cap_w as usize, cap_h as usize);
    // Tell the input sink which frame dimensions the peer's coordinates refer
    // to, so it can rescale capture px → display physical px before injection.
    if let Some(sink) = host_cfg.input_sink.as_ref() {
        sink.set_capture_dims(cap_w, cap_h);
    }
    let vstream = match conn.open_media_stream().await {
        Ok(s) => s,
        Err(e) => {
            tracing::warn!(err=%e, "open video stream failed");
            established.cancel.cancel();
            return;
        }
    };
    tasks.0.push(spawn_video_loop_with_pause(
        vstream,
        video_rx,
        kf_rx,
        quality_rx,
        established.ack.video.codec,
        w,
        h,
        established.ack.video.max_bitrate_kbps,
        established.ack.video.max_fps,
        established.cancel.clone(),
        // Fatal encoder errors end the session explicitly (client is notified).
        Some(established.cmd_tx.clone()),
        display.id,
        Some(delivery),
        host_cfg.input_sink.clone(),
        media_paused_rx.clone(),
    ));
    // Audio follows the negotiation result: a peer that declined audio gets no
    // audio stream, no encode loop, and no audio capture (§5.2).
    let audio_enabled = established.ack.audio.enabled;
    if audio_enabled {
        let astream = match conn.open_media_stream().await {
            Ok(s) => s,
            Err(e) => {
                tracing::warn!(err=%e, "open audio stream failed");
                established.cancel.cancel();
                return;
            }
        };
        tasks.0.push(spawn_audio_loop_with_pause(
            astream,
            audio_rx,
            established.ack.audio.bitrate_kbps,
            established.cancel.clone(),
            media_paused_rx,
        ));
    }

    if let Err(error) = super::capture::run(
        display,
        display_awake
            .as_mut()
            .expect("admitted session has a display guard"),
        ctx.settings.window_server_capture,
        established.video_quality.unwrap_or_default(),
        established.ack.video.max_fps,
        // Retain the producers until an explicit failure reaches the peer;
        // otherwise media EOF can cancel control before SessionEnd is sent.
        video_tx.clone(),
        audio_enabled.then_some(audio_tx.clone()),
        host_cfg.input_sink.clone(),
        established.cancel.clone(),
    )
    .await
    {
        tracing::error!(%error, "capture recovery exhausted");
        let _ = established
            .cmd_tx
            .send(ControlMsg::SessionEnd {
                reason: removent_proto::EndReason::InternalError,
            })
            .await;
        let _ = tokio::time::timeout(Duration::from_secs(1), established.cancel.cancelled()).await;
        established.cancel.cancel();
    }
    // Release input before returning the session permit. Drop handles safely
    // on early return or cancellation as well.
    tasks.0[0].abort();
    let _ = (&mut tasks.0[0]).await;
}
#[cfg(test)]
mod tests;
