use super::*;
use crate::gamepad::{Request as PadRequest, Worker as PadWorker};
use removent_proto::feature_bits as features;

mod types;

use types::{AbortTask, begin_manual, valid_capture_geometry};
pub(crate) use types::{
    ControlCleanup, INPUT_RATE_LIMIT_PER_SEC, KEYFRAME_MIN_INTERVAL, sample_elapsed_ms,
};
pub use types::{ControlPumpDeps, TokenBucket};

/// Control pump: inbound handling (Pong/keyframe/stats adaptation/input
/// injection/clipboard application) plus outbound command forwarding. The only task
/// holding the sink for the duration of the session.
pub fn spawn_control_pump(
    source: ControlSource,
    sink: ControlSink,
    deps: ControlPumpDeps,
    cmd_rx: mpsc::Receiver<ControlMsg>,
) -> tokio::task::JoinHandle<()> {
    spawn_control_pump_with_pause(source, sink, deps, cmd_rx, None)
}

pub fn spawn_control_pump_with_pause(
    mut source: ControlSource,
    sink: ControlSink,
    deps: ControlPumpDeps,
    mut cmd_rx: mpsc::Receiver<ControlMsg>,
    media_paused: Option<tokio::sync::watch::Sender<bool>>,
) -> tokio::task::JoinHandle<()> {
    let mut cleanup = ControlCleanup {
        tracker: Default::default(),
        input: deps.input.clone(),
        cancel: deps.cancel.clone(),
        peer_fp: deps.peer_fp.clone(),
    };
    tokio::spawn(async move {
        let cancel = deps.cancel.clone();
        let (automation_tx, automation_rx) = mpsc::channel(4);
        let automation_task =
            crate::automation::serve(automation_rx, deps.automation.clone(), cancel.clone());
        let _automation_guard = AbortTask(automation_task);
        let (mut clipboard, clipboard_tx) =
            removent_net::clipboard::ClipboardReader::with_automation(
                deps.conn.clone(),
                Some(automation_tx),
            );
        if deps.caps.input && deps.delivery.as_ref().is_some_and(|d| d.input_copy) {
            clipboard.enable_input_copies(deps.conn.clone());
        }
        let mut writer =
            removent_net::control_writer::ControlWriter::with_clipboard(sink, clipboard_tx);
        let (probe_tx, mut probe_rx) = mpsc::channel(1);
        if let Some(health) = &deps.delivery {
            let _ = health.probes.set(probe_tx);
        }
        let mut last_profile = None;
        let work = async {
            let mut last_kf: Option<std::time::Instant> = None;
            let mut input_bucket = TokenBucket::new(INPUT_RATE_LIMIT_PER_SEC);
            // Motion must not consume the budget needed for clicks/typing.
            // Excess transitions terminate explicitly rather than losing a down.
            let mut transition_bucket = TokenBucket::new(INPUT_RATE_LIMIT_PER_SEC);
            let mut remote_sample: Option<(std::time::Instant, Sample)> = None;
            let mut input_geometry: Option<(u32, u32)> = None;
            let mut sample_tick = tokio::time::interval(Duration::from_millis(250));
            sample_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            let mut watch_focus = false;
            let mut focus_revision = 0u64;
            let mut last_focus = None;
            let mut focus_queries = tokio::task::JoinSet::new();
            let pad_features = deps.gamepad_features();
            let mut gamepad: Option<PadWorker> = None;
            let mut watch_pad = false;
            let mut pad_paused = false;
            // Injection failures (e.g. Accessibility permission revoked mid-session)
            // are logged at most once per 5s to avoid flooding at 600 events/s.
            let mut last_inject_warn: Option<std::time::Instant> = None;
            let mut note_inject_err = |what: &str, e: String| {
                if last_inject_warn.is_none_or(|t| t.elapsed() >= Duration::from_secs(5)) {
                    tracing::warn!(%what, err=%e, "input injection failed (accessibility permission revoked?)");
                    last_inject_warn = Some(std::time::Instant::now());
                }
            };
            // Both network reports and local write-pressure samples share one
            // monotonic clock. Event-only samples must advance hysteresis too.
            let mut last_sample_at = std::time::Instant::now();
            let mut resume_confirmed = false;
            // Fallback suppress when there is no shared clip_state (does not prevent echo
            // loops, only makes writes possible).
            let fallback_clip_state =
                ClipSyncState::new(&removent_core::MemoryClipboard::default());
            loop {
                tokio::select! {
                    _ = cancel.cancelled() => break,
                    reply = async { gamepad.as_mut().unwrap().replies.recv().await },
                        if gamepad.is_some() && writer.accepts_commands() => {
                        let Some(reply) = reply else {break};
                        if matches!(reply,ControlMsg::GamepadUnavailable) {
                            cleanup.tracker.gamepad_held = false;
                            if begin_manual(&deps.automation, cleanup.tracker.has_held_input()).await.is_err() {break;}
                        } else if !watch_pad { continue; }
                        if writer.enqueue(reply).is_err() { break; }
                    }
                    Some(result) = focus_queries.join_next(), if !focus_queries.is_empty() => {
                        if let Ok((revision, Some(focus))) = result
                            && watch_focus && revision == focus_revision && last_focus != Some(focus)
                            && writer.accepts_commands()
                            && !media_paused.as_ref().is_some_and(|tx| *tx.borrow())
                        {
                            last_focus = Some(focus);
                            if writer.enqueue(ControlMsg::TextInputFocus(focus)).is_err() { break; }
                        }
                    }
                    Some(train) = probe_rx.recv(), if !writer.has_pending() && deps.delivery.is_some() => {
                        if let Some(ts_us) = deps.delivery.as_ref().and_then(|d| d.probe_ping(train))
                            && writer.enqueue(ControlMsg::Ping { ts_us }).is_err() { break; }
                    }
                    result = writer.progress(), if writer.has_pending() => {
                        if !matches!(result, Ok(false)) { break; }
                    }
                    item = clipboard.next(&mut source) => {
                        let Some(item) = item else { break };
                        let Ok(item) = item else { break };
                        match item {
                            ControlItem::Msg(m) => {
                                if !resume_confirmed
                                    && !matches!(
                                        *m,
                                        ControlMsg::SessionRequest { .. }
                                            | ControlMsg::VideoPreferences { .. }
                                            | ControlMsg::SessionEnd { .. }
                                    )
                                {
                                    resume_confirmed = true;
                                    if let Some(fp) = &cleanup.peer_fp {
                                        confirm_resume(fp);
                                    }
                                }
                                match *m {
                                ControlMsg::Gamepad(_) | ControlMsg::WatchGamepad { .. } => {
                                    if pad_features == 0 || pad_paused {continue;}
                                    let (request, _manual) = match *m {
                                        ControlMsg::Gamepad(state) if pad_features & features::GAMEPAD != 0 => {
                                            if state.is_some_and(|s| !s.valid()) {continue;}
                                            if !transition_bucket.try_take() {break;}
                                            cleanup.tracker.gamepad_held = state.is_some_and(|s| s != Default::default());
                                            let Ok(manual) = begin_manual(&deps.automation, cleanup.tracker.has_held_input()).await else { break; };
                                            if let Some(d) = &deps.delivery { d.note_continuous_input(); }
                                            (PadRequest::Write(state), manual)
                                        }
                                        ControlMsg::WatchGamepad {enabled} if pad_features & features::LOCAL_GAMEPAD != 0 => {
                                            if enabled == watch_pad {continue;}
                                            if !transition_bucket.try_take() {break;}
                                            watch_pad = enabled;
                                            (PadRequest::Watch(enabled), None)
                                        }
                                        _ => continue,
                                    };
                                    if gamepad.is_none() {
                                        let Some(sink) = deps.input.clone() else { continue; };
                                        let Ok(worker) = PadWorker::start(sink) else {break};
                                        gamepad = Some(worker);
                                    }
                                    if !gamepad.as_ref().unwrap().send(request) {break;}
                                }
                                ControlMsg::WatchTextInput { enabled } => {
                                    watch_focus = enabled && deps.caps.input
                                        && deps.input.as_ref().is_some_and(|sink| sink.supports_text_focus());
                                    focus_revision = focus_revision.wrapping_add(1);
                                    last_focus = None;
                                }
                                ControlMsg::VideoDelivery(report) => {
                                    if let Some(d) = &deps.delivery { d.observe_delivery(report); }
                                }
                                ControlMsg::VideoRepair { frame_id, missing, remaining_ms } => {
                                    if let Some(d) = &deps.delivery {
                                        d.repair(frame_id, missing, remaining_ms);
                                    }
                                }
                                ControlMsg::Pong { ts_us } => {
                                    if let Some(health) = &deps.delivery { health.observe_pong(ts_us); }
                                }
                                ControlMsg::Ping { ts_us } => {
                                    if writer.enqueue(ControlMsg::Pong { ts_us }).is_err() {
                                        break;
                                    }
                                }
                                ControlMsg::RequestH264 => {
                                    if deps.delivery.as_ref().is_some_and(|d| d.request_h264())
                                        && let Some(kf) = &deps.kf_tx {
                                        // Wake the video loop even for a completely static desktop.
                                        let _ = kf.try_send(());
                                    }
                                }
                                ControlMsg::KeyframeRequest => {
                                    // Rate limit: 500ms on reliable streams, 200ms when recovering
                                    // an unrecovered QUIC datagram reference gap.
                                    let min_interval = if deps
                                        .delivery
                                        .as_ref()
                                        .is_some_and(|d| d.video_datagram)
                                    {
                                        Duration::from_millis(200)
                                    } else {
                                        KEYFRAME_MIN_INTERVAL
                                    };
                                    let now = std::time::Instant::now();
                                    if last_kf.is_none_or(|t| now.duration_since(t) >= min_interval) {
                                        last_kf = Some(now);
                                        if let Some(kf) = deps.kf_tx.as_ref() {
                                            let _ = kf.try_send(());
                                        }
                                    }
                                }
                                ControlMsg::StatsReport {
                                    rtt_ms,
                                    loss_pct,
                                    recv_kbps,
                                    jitter_ms,
                                    decode_ms,
                                    ..
                                } => {
                                    let sample = Sample { rtt_ms, loss_pct, recv_kbps, jitter_ms, decode_ms };
                                    if sample.is_valid() {
                                        remote_sample = Some((std::time::Instant::now(), sample));
                                    }
                                }
                                ControlMsg::FrameGeometry { width, height } => {
                                    if valid_capture_geometry(width, height) {
                                        if let Some(old) = input_geometry.replace((width, height)) {
                                            cleanup.tracker.rescale_position(old, (width, height));
                                        }
                                        if let Some(input) = &deps.input { input.set_capture_dims(width, height); }
                                    }
                                }
                                ControlMsg::MouseEvent { display_id, x_px, y_px, buttons, kind } => {
                                    if !deps.caps.input {
                                        tracing::warn!("mouse event from client without input cap, ignored");
                                        continue;
                                    }
                                    let bypass = matches!(
                                        kind,
                                        MouseKind::LeftUp | MouseKind::RightUp | MouseKind::MiddleUp
                                    );
                                    if !bypass {
                                        if matches!(kind, MouseKind::LeftDown | MouseKind::RightDown | MouseKind::MiddleDown) {
                                            if !transition_bucket.try_take() {
                                                tracing::warn!("input transition rate limit exceeded, closing session");
                                                break;
                                            }
                                        } else if !input_bucket.try_take() {
                                            continue;
                                        }
                                    }
                                    let mut next_input = cleanup.tracker.clone();
                                    next_input.note_mouse(display_id, x_px, y_px, kind);
                                    let Ok(_manual) = begin_manual(&deps.automation, next_input.has_held_input() || buttons != 0).await else { break; };
                                    cleanup.tracker = next_input;
                                    if let Some(delivery) = &deps.delivery {
                                        if matches!(kind, MouseKind::Moved | MouseKind::LeftDragged | MouseKind::RightDragged | MouseKind::MiddleDragged) {
                                            delivery.note_continuous_input();
                                        } else {
                                            delivery.note_discrete_input();
                                        }
                                    }
                                    if let Some(input) = deps.input.as_ref()
                                        && let Err(e) = input.mouse(display_id, x_px, y_px, buttons, kind)
                                    {
                                        note_inject_err("mouse", e);
                                    }
                                    // Tapping the same field again after dismissing the keyboard
                                    // needs a fresh confirmation, even if its bounds didn't change.
                                    if watch_focus && kind == MouseKind::LeftUp {
                                        focus_revision = focus_revision.wrapping_add(1);
                                        last_focus = None;
                                    }
                                }
                                ControlMsg::KeyEvent { vk_code, modifiers, kind, unicode } => {
                                    if !deps.caps.input {
                                        tracing::warn!("key event from client without input cap, ignored");
                                        continue;
                                    }
                                    let bypass = matches!(kind, KeyKind::Up | KeyKind::FlagsChanged);
                                    if !bypass && !transition_bucket.try_take() {
                                        tracing::warn!("input transition rate limit exceeded, closing session");
                                        break;
                                    }
                                    let mut next_input = cleanup.tracker.clone();
                                    next_input.note_key(vk_code, modifiers, kind);
                                    let Ok(_manual) = begin_manual(&deps.automation, next_input.has_held_input() || modifiers.intersects(removent_proto::KeyModifiers::SHIFT | removent_proto::KeyModifiers::CONTROL | removent_proto::KeyModifiers::OPTION | removent_proto::KeyModifiers::COMMAND | removent_proto::KeyModifiers::FUNCTION)).await else { break; };
                                    cleanup.tracker = next_input;
                                    if let Some(delivery) = &deps.delivery {
                                        delivery.note_discrete_input();
                                    }
                                    if let Some(input) = deps.input.as_ref()
                                        && let Err(e) = input.key(vk_code, modifiers, kind, unicode)
                                    {
                                        note_inject_err("key", e);
                                    }
                                }
                                ControlMsg::ScrollEvent { display_id, dx_mm, dy_mm, phase } => {
                                    if !deps.caps.input {
                                        tracing::warn!("scroll event from client without input cap, ignored");
                                        continue;
                                    }
                                    if phase != ScrollPhase::Ended && !input_bucket.try_take() {
                                        tracing::warn!("input rate limit exceeded, dropping scroll event");
                                        continue;
                                    }
                                    let mut next_input = cleanup.tracker.clone();
                                    next_input.note_scroll(display_id, phase);
                                    let Ok(_manual) = begin_manual(&deps.automation, next_input.has_held_input()).await else { break; };
                                    cleanup.tracker = next_input;
                                    if let Some(delivery) = &deps.delivery {
                                        delivery.note_continuous_input();
                                    }
                                    if let Some(input) = deps.input.as_ref()
                                        && let Err(e) = input.scroll(display_id, dx_mm, dy_mm, phase)
                                    {
                                        note_inject_err("scroll", e);
                                    }
                                }
                                ControlMsg::TouchEvent { phase, points } => {
                                    if !deps.caps.input {
                                        tracing::warn!("touch event from client without input cap, ignored");
                                        continue;
                                    }
                                    if points.len() > removent_proto::MAX_TOUCH_POINTS
                                        || (points.is_empty() && phase != removent_proto::TouchPhase::Cancel)
                                    {
                                        continue;
                                    }
                                    let bypass = matches!(
                                        phase,
                                        removent_proto::TouchPhase::Up | removent_proto::TouchPhase::Cancel
                                    );
                                    if !bypass {
                                        if phase == removent_proto::TouchPhase::Down {
                                            if !transition_bucket.try_take() {
                                                tracing::warn!("input transition rate limit exceeded, closing session");
                                                break;
                                            }
                                        } else if !input_bucket.try_take() {
                                            continue;
                                        }
                                    }
                                    let mut next_input = cleanup.tracker.clone();
                                    next_input.note_touch(phase, &points);
                                    let Ok(_manual) = begin_manual(&deps.automation, next_input.has_held_input()).await else { break; };
                                    cleanup.tracker = next_input;
                                    if let Some(delivery) = &deps.delivery {
                                        if phase == removent_proto::TouchPhase::Move {
                                            delivery.note_continuous_input();
                                        } else {
                                            delivery.note_discrete_input();
                                        }
                                    }
                                    if let Some(input) = deps.input.as_ref()
                                        && let Err(e) = input.touch(phase, &points)
                                    {
                                        note_inject_err("touch", e);
                                    }
                                }
                                ControlMsg::SystemAction { action } => {
                                    if !deps.caps.input {
                                        tracing::warn!("system action from client without input cap, ignored");
                                        continue;
                                    }
                                    if !transition_bucket.try_take() {
                                        tracing::warn!("input transition rate limit exceeded, closing session");
                                        break;
                                    }
                                    let Ok(_manual) = begin_manual(&deps.automation, cleanup.tracker.has_held_input()).await else { break; };
                                    if let Some(delivery) = &deps.delivery {
                                        delivery.note_discrete_input();
                                    }
                                    if let Some(input) = deps.input.as_ref()
                                        && let Err(e) = input.system_action(action)
                                    {
                                        note_inject_err("system_action", e);
                                    }
                                }
                                ControlMsg::TrackpadGesture {
                                    display_id,
                                    kind,
                                    phase,
                                    delta,
                                    velocity,
                                } => {
                                    if !deps.caps.input {
                                        tracing::warn!("trackpad gesture from client without input cap, ignored");
                                        continue;
                                    }
                                    if !delta.is_finite() || !velocity.is_finite() {
                                        continue;
                                    }
                                    let is_discrete = matches!(
                                        kind,
                                        removent_proto::GestureKind::SmartZoom
                                            | removent_proto::GestureKind::NavigateHorizontal
                                    );
                                    if is_discrete {
                                        if !transition_bucket.try_take() {
                                            tracing::warn!("input transition rate limit exceeded, closing session");
                                            break;
                                        }
                                    } else if !matches!(
                                        phase,
                                        removent_proto::GesturePhase::Ended
                                            | removent_proto::GesturePhase::Cancelled
                                    ) && !input_bucket.try_take()
                                    {
                                        tracing::warn!("input rate limit exceeded, dropping gesture event");
                                        continue;
                                    }
                                    let mut next_input = cleanup.tracker.clone();
                                    next_input.note_gesture(display_id, kind, phase);
                                    let Ok(_manual) = begin_manual(&deps.automation, next_input.has_held_input()).await else { break; };
                                    cleanup.tracker = next_input;
                                    if let Some(delivery) = &deps.delivery {
                                        delivery.note_continuous_input();
                                    }
                                    if let Some(input) = deps.input.as_ref()
                                        && let Err(e) = input.gesture(display_id, kind, phase, delta, velocity)
                                    {
                                        note_inject_err("gesture", e);
                                    }
                                }
                                ControlMsg::ClipboardSync { seq, format, data } => {
                                    if !deps.caps.clipboard {
                                        tracing::warn!("clipboard sync from client without clipboard cap, ignored");
                                        if writer.enqueue(ControlMsg::ClipboardAck { seq }).is_err() {
                                            break;
                                        }
                                        continue;
                                    }
                                    if format == removent_proto::ClipFormat::TextUtf8
                                        && let Some(clip) = deps.local_clip.as_ref() {
                                        let state = deps
                                            .clip_state
                                            .as_ref()
                                            .map(Arc::as_ref)
                                            .unwrap_or(&fallback_clip_state);
                                        if let Err(e) = removent_core::apply_incoming_clip(
                                            clip.as_ref(),
                                            state,
                                            &data,
                                        ) {
                                            tracing::warn!(err=%e, "clipboard apply failed");
                                            break;
                                        }
                                    }
                                    if writer.enqueue(ControlMsg::ClipboardAck { seq }).is_err() {
                                        break;
                                    }
                                }
                                ControlMsg::MediaPause { paused } => {
                                    pad_paused = paused;
                                    if paused {
                                        gamepad = None;
                                        watch_pad = false;
                                        if std::mem::take(&mut cleanup.tracker.gamepad_held)
                                            && begin_manual(&deps.automation, cleanup.tracker.has_held_input()).await.is_err() {break;}
                                    }
                                    if let Some(d) = &deps.delivery { d.reset_path(); }
                                    remote_sample = None;
                                    tracing::info!(paused, "client media pause updated");
                                    if let Some(tx) = &media_paused {
                                        tx.send_replace(paused);
                                    }
                                    if let Some(controller) = &deps.controller {
                                        controller.lock().unwrap().pause_recovery();
                                    }
                                }
                                ControlMsg::NetworkHint {
                                    profile,
                                    max_bitrate_kbps,
                                    congested,
                                } => {
                                    let decision = deps.controller.as_ref().and_then(|controller| {
                                        let mut controller = controller.lock().unwrap();
                                        if last_profile.replace(profile).is_some_and(|old| old != profile)
                                            && let Some(d) = &deps.delivery
                                        {
                                            d.reset_path();
                                            remote_sample = None;
                                        }
                                        let updated = controller.set_network_hint(
                                            profile,
                                            max_bitrate_kbps,
                                            congested,
                                        );
                                        if let Some(delivery) = &deps.delivery {
                                            delivery.update_send_budget(controller.state().bitrate_kbps);
                                        }
                                        updated
                                    });
                                    if let Some(st) = decision {
                                        tracing::info!(
                                            ?profile,
                                            max_bitrate_kbps,
                                            congested,
                                            bitrate_kbps = st.bitrate_kbps,
                                            fps = st.fps,
                                            scale = st.scale,
                                            "video quality negotiated from client network hint"
                                        );
                                        if let Some(tx) = &deps.quality_tx {
                                            tx.send_replace(st);
                                        }
                                        if writer
                                            .enqueue(ControlMsg::QualityControl {
                                                bitrate_kbps: st.bitrate_kbps,
                                                fps: st.fps,
                                                scale: st.scale,
                                            })
                                            .is_err()
                                        {
                                            break;
                                        }
                                    }
                                }
                                ControlMsg::SessionEnd { .. } => break,
                                _ => {}
                                }
                            }
                            ControlItem::Skipped => continue,
                        }
                    }
                    maybe_cmd = cmd_rx.recv(), if writer.accepts_commands() => {
                        match maybe_cmd {
                            Some(msg @ ControlMsg::SessionEnd { .. }) => {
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
                    _ = sample_tick.tick() => {
                        if media_paused.as_ref().is_some_and(|tx| *tx.borrow()) {
                            let _ = sample_elapsed_ms(&mut last_sample_at);
                            if let Some(controller) = &deps.controller {
                                controller.lock().unwrap().pause_recovery();
                            }
                            continue;
                        }
                        // Never block input or accumulate OS calls behind an unresponsive app.
                        if watch_focus && focus_queries.is_empty() && writer.accepts_commands()
                            && let Some(input) = deps.input.clone()
                        {
                            focus_queries.spawn_blocking(move || (focus_revision, input.text_input_focus()));
                        }
                        let elapsed = sample_elapsed_ms(&mut last_sample_at);
                        let snap = deps
                            .delivery
                            .as_ref()
                            .map_or_else(crate::delivery::DeliverySnapshot::default, |health| {
                                health.sample_delivery()
                            });
                        let local = snap.healthy;
                        let write_backpressure = snap.write_backpressure;
                        let active_interaction = deps.delivery.as_ref().is_some_and(|d| {
                            d.input_activity()
                                .continuous_age
                                .is_some_and(|age| age <= Duration::from_millis(500))
                        });
                        let remote = remote_sample.as_ref().filter(|(at, _)| at.elapsed() <= Duration::from_millis(1000)).map(|(_, sample)| *sample);
                        let sample = remote.or_else(|| local.map(|_| Sample {
                            rtt_ms: 0., loss_pct: 0., recv_kbps: 0, jitter_ms: 0., decode_ms: 0.
                        })).map(|mut s| {
                            // StatsReport.loss_pct is the opposite direction.
                            s.loss_pct = if snap.measured_downstream { snap.downstream_loss_pct }
                                else { s.loss_pct.max(snap.downstream_loss_pct) };
                            s
                        });
                        let decision = deps.controller.as_ref().and_then(|controller| {
                            let mut controller = controller.lock().unwrap();
                            let before = controller.state();
                            if let Some((width, height)) = deps.delivery.as_ref().and_then(|d| d.capture_dims()) {
                                controller.set_dimensions(width, height);
                            }
                            if let Some(min_rtt_ms) = snap.min_rtt_ms {
                                controller.observe_path_rtt_ms(min_rtt_ms);
                            }
                            if elapsed > 1000 || sample.is_none() { controller.pause_recovery(); }
                            if let Some(sample) = sample {
                                controller.on_delivery_context(
                                    &sample,
                                    elapsed.min(1000),
                                    removent_core::DeliveryContext {
                                        write_backpressure,
                                        queue_congested: snap.queue_congested,
                                        measured_downstream: snap.measured_downstream,
                                        ack_deficit: snap.ack_deficit,
                                        residual_gaps: snap.residual_gaps,
                                        encoder_pressure: snap.encoder_pressure,
                                        transport_kbps: snap.transport_kbps,
                                        cwnd_kbps: snap.cwnd_kbps,
                                        recovery_kbps: snap.recovery_kbps,
                                        queue_delay_ms: snap.queue_delay_ms,
                                        active_interaction,
                                    },
                                );
                            }
                            if let Some(delivery) = &deps.delivery {
                                delivery.update_send_budget(controller.state().bitrate_kbps);
                            }
                            (before != controller.state()).then(|| controller.state())
                        });
                        if let Some(st) = decision {
                            tracing::debug!(
                                bitrate_kbps = st.bitrate_kbps, fps = st.fps, scale = st.scale,
                                local_healthy = ?local, sample = ?sample,
                                write_backpressure, encoder_pressure = snap.encoder_pressure,
                                min_rtt_ms = ?snap.min_rtt_ms,
                                queue_delay_ms = snap.queue_delay_ms,
                                transport_kbps = snap.transport_kbps,
                                frame_work_load = ?deps.delivery.as_ref().map(|d| d.frame_work_load()),
                                "video quality adapted"
                            );
                            if let Some(tx) = &deps.quality_tx { tx.send_replace(st); }
                            if writer.enqueue(ControlMsg::QualityControl {
                                bitrate_kbps: st.bitrate_kbps, fps: st.fps, scale: st.scale,
                            }).is_err() { break; }
                        }
                    }
                }
            }
        };
        tokio::select! {
            biased;
            _ = cancel.cancelled() => {},
            _ = work => {},
        }
        drop(cleanup);
    })
}
