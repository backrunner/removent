use super::framebuffer::write_framebuffer_request;
use super::{FrameSignal, FrameSize};
use removent_proto::{ControlMsg, GestureKind, GesturePhase, KeyKind, KeyModifiers};
use std::collections::HashMap;
use std::io;
use std::sync::Arc;
use tokio::io::AsyncWriteExt;
use tokio::sync::{RwLock, mpsc};

pub(super) async fn write_commands(
    mut stream: tokio::net::tcp::OwnedWriteHalf,
    mut cmd_rx: super::queue::InputReceiver,
    mut signal_rx: mpsc::Receiver<FrameSignal>,
    dimensions: Arc<RwLock<FrameSize>>,
) -> io::Result<()> {
    let mut input = InputState::default();
    let mut burst = 0;
    let mut paused = false;
    loop {
        tokio::select! {
            biased;
            cmd = cmd_rx.recv(), if burst < 32 => {
                let Some(cmd) = cmd else { break };
                if let ControlMsg::MediaPause { paused: next } = cmd.message {
                    let was_paused = paused;
                    paused = next;
                    if was_paused && !paused {
                        let size = *dimensions.read().await;
                        let (width, height) = if size.width == 0 || size.height == 0 {
                            (u16::MAX.into(), u16::MAX.into())
                        } else { (size.width, size.height) };
                        write_with_timeout(write_framebuffer_request(&mut stream, false, width, height)).await?;
                    }
                    continue;
                }
                let is_input = matches!(
                    cmd.message,
                    ControlMsg::MouseEvent { .. }
                        | ControlMsg::KeyEvent { .. }
                        | ControlMsg::ScrollEvent { .. }
                        | ControlMsg::TrackpadGesture { .. }
                );
                write_with_timeout(write_command(&mut stream, cmd.message, &mut input)).await?;
                cmd_rx.record_sent(cmd.queued_at, is_input);
                burst += 1;
            }
            signal = signal_rx.recv() => match signal {
                Some(FrameSignal::Updated { incremental }) => {
                    burst = 0;
                    if paused {
                        continue;
                    }
                    let size = *dimensions.read().await;
                    let (width, height) = if size.width == 0 || size.height == 0 {
                        (u16::MAX.into(), u16::MAX.into())
                    } else { (size.width, size.height) };
                    write_with_timeout(write_framebuffer_request(&mut stream, incremental, width, height)).await?;
                }
                Some(FrameSignal::Closed) | None => break,
            },
            // Give frame requests and the runtime a turn during sustained input,
            // without waiting for a frame to arrive before sending more keys.
            _ = tokio::task::yield_now(), if burst >= 32 => { burst = 0; }
        }
    }
    Ok(())
}

async fn write_with_timeout(
    future: impl std::future::Future<Output = io::Result<()>>,
) -> io::Result<()> {
    tokio::time::timeout(std::time::Duration::from_secs(10), future)
        .await
        .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "VNC input write timed out"))?
}

const MAGNIFY_STEP_THRESHOLD: f32 = 0.08;
const DOCK_PROGRESS_THRESHOLD: f32 = 0.35;
const DOCK_VELOCITY_THRESHOLD: f32 = 0.5;

#[derive(Default)]
struct InputState {
    last_x: u16,
    last_y: u16,
    buttons: u8,
    pressed_keys: HashMap<u16, u32>,
    magnify_residual: f32,
    dock_kind: Option<GestureKind>,
    dock_accum: f32,
    dock_fired: bool,
}

impl InputState {
    fn has_keysym(&self, keysym: u32) -> bool {
        self.pressed_keys.values().any(|&k| k == keysym)
    }

    fn reset_dock(&mut self) {
        self.dock_kind = None;
        self.dock_accum = 0.0;
        self.dock_fired = false;
    }
}

async fn write_rfb_key(
    stream: &mut (impl tokio::io::AsyncWrite + Unpin),
    keysym: u32,
    down: bool,
) -> io::Result<()> {
    let mut msg = [0u8; 8];
    msg[0] = 4;
    msg[1] = u8::from(down);
    msg[4..8].copy_from_slice(&keysym.to_be_bytes());
    stream.write_all(&msg).await
}

async fn write_rfb_wheel(
    stream: &mut (impl tokio::io::AsyncWrite + Unpin),
    input: &InputState,
    button: u8,
) -> io::Result<()> {
    let mut down = [0u8; 6];
    down[0] = 5;
    down[1] = input.buttons | button;
    down[2..4].copy_from_slice(&input.last_x.to_be_bytes());
    down[4..6].copy_from_slice(&input.last_y.to_be_bytes());
    let mut up = down;
    up[1] = input.buttons;
    stream.write_all(&down).await?;
    stream.write_all(&up).await
}

async fn write_rfb_combo(
    stream: &mut (impl tokio::io::AsyncWrite + Unpin),
    input: &InputState,
    mods: &[u32],
    key: u32,
) -> io::Result<()> {
    let mut held = Vec::with_capacity(mods.len());
    for &m in mods {
        if !input.has_keysym(m) {
            write_rfb_key(stream, m, true).await?;
            held.push(m);
        }
    }
    write_rfb_key(stream, key, true).await?;
    write_rfb_key(stream, key, false).await?;
    for m in held.into_iter().rev() {
        write_rfb_key(stream, m, false).await?;
    }
    Ok(())
}

async fn write_command(
    stream: &mut (impl tokio::io::AsyncWrite + Unpin),
    cmd: ControlMsg,
    input: &mut InputState,
) -> io::Result<()> {
    match cmd {
        ControlMsg::MouseEvent {
            x_px,
            y_px,
            buttons,
            ..
        } => {
            // This is an ordinary RFB PointerEvent, including after Apple
            // authentication. Convert the internal order on every connection.
            let mask = rfb_button_mask(buttons);
            input.buttons = mask;
            input.last_x = x_px.clamp(0.0, u16::MAX as f32) as u16;
            input.last_y = y_px.clamp(0.0, u16::MAX as f32) as u16;
            let mut msg = [0u8; 6];
            msg[0] = 5;
            msg[1] = mask;
            msg[2..4].copy_from_slice(&input.last_x.to_be_bytes());
            msg[4..6].copy_from_slice(&input.last_y.to_be_bytes());
            stream.write_all(&msg).await
        }
        ControlMsg::ScrollEvent { dx_mm, dy_mm, .. } => {
            for (delta, negative, positive) in [(dy_mm, 8, 16), (dx_mm, 32, 64)] {
                if !delta.is_finite() || delta == 0.0 {
                    continue;
                }
                let button = if delta < 0.0 { negative } else { positive };
                write_rfb_wheel(stream, input, button).await?;
            }
            Ok(())
        }
        ControlMsg::KeyEvent {
            vk_code,
            modifiers,
            kind,
            unicode,
        } => {
            let mut msg = [0u8; 8];
            msg[0] = 4;
            let down = match kind {
                KeyKind::Down => true,
                KeyKind::Up => false,
                KeyKind::FlagsChanged => {
                    modifier_for_vk(vk_code).is_some_and(|bit| modifiers.contains(bit))
                }
            };
            // A release must use the exact keysym sent on key-down, even if
            // modifiers changed or focus loss supplied no character.
            let keysym = if down {
                *input
                    .pressed_keys
                    .entry(vk_code)
                    .or_insert_with(|| keysym_for_key(vk_code, modifiers, unicode))
            } else {
                input
                    .pressed_keys
                    .remove(&vk_code)
                    .unwrap_or_else(|| keysym_for_key(vk_code, modifiers, unicode))
            };
            if keysym == 0 {
                input.pressed_keys.remove(&vk_code);
                return Ok(());
            }
            msg[1] = u8::from(down);
            msg[4..8].copy_from_slice(&keysym.to_be_bytes());
            // ARD type-30 encrypts only the credential exchange. Subsequent
            // input uses ordinary RFB key events (as implemented by
            // noVNC/gtk-vnc); do not send the unrelated private 0x10 event.
            stream.write_all(&msg).await?;
            if down && vk_code == u16::MAX {
                // Unicode-only input identifies text, not a held physical key.
                input.pressed_keys.remove(&vk_code);
                msg[1] = 0;
                stream.write_all(&msg).await?;
            }
            Ok(())
        }
        ControlMsg::TrackpadGesture {
            kind,
            phase,
            delta,
            velocity,
            ..
        } => {
            if !delta.is_finite() || !velocity.is_finite() {
                return Ok(());
            }
            match kind {
                GestureKind::Magnify => match phase {
                    GesturePhase::Began => {
                        input.magnify_residual = delta;
                        Ok(())
                    }
                    GesturePhase::Changed => {
                        input.magnify_residual += delta;
                        let notches =
                            (input.magnify_residual / MAGNIFY_STEP_THRESHOLD).trunc() as i32;
                        if notches == 0 {
                            return Ok(());
                        }
                        input.magnify_residual -= (notches as f32) * MAGNIFY_STEP_THRESHOLD;
                        let ctrl = 0xffe3;
                        let had_ctrl = input.has_keysym(ctrl);
                        if !had_ctrl {
                            write_rfb_key(stream, ctrl, true).await?;
                        }
                        let button = if notches > 0 { 8 } else { 16 };
                        for _ in 0..notches.unsigned_abs().min(16) {
                            write_rfb_wheel(stream, input, button).await?;
                        }
                        if !had_ctrl {
                            write_rfb_key(stream, ctrl, false).await?;
                        }
                        Ok(())
                    }
                    GesturePhase::Ended | GesturePhase::Cancelled => {
                        input.magnify_residual = 0.0;
                        Ok(())
                    }
                },
                GestureKind::NavigateHorizontal if phase == GesturePhase::Ended && delta != 0.0 => {
                    let arrow = if delta < 0.0 { 0xff51 } else { 0xff53 };
                    write_rfb_combo(stream, input, &[0xffe9], arrow).await
                }
                GestureKind::DockHorizontal | GestureKind::DockVertical => {
                    if input.dock_kind.is_some_and(|prev| prev != kind) {
                        input.reset_dock();
                    }
                    let dir = match phase {
                        GesturePhase::Began => {
                            input.dock_kind = Some(kind);
                            input.dock_accum = delta;
                            input.dock_fired = false;
                            return Ok(());
                        }
                        GesturePhase::Changed => {
                            if input.dock_kind.is_none() {
                                input.dock_kind = Some(kind);
                            }
                            input.dock_accum += delta;
                            if input.dock_fired || input.dock_accum.abs() < DOCK_PROGRESS_THRESHOLD
                            {
                                return Ok(());
                            }
                            input.dock_fired = true;
                            input.dock_accum
                        }
                        GesturePhase::Ended => {
                            input.dock_accum += delta;
                            let fired = input.dock_fired;
                            let accum = input.dock_accum;
                            input.reset_dock();
                            if fired {
                                return Ok(());
                            }
                            if accum.abs() >= 0.05 {
                                accum
                            } else if velocity.abs() >= DOCK_VELOCITY_THRESHOLD {
                                velocity
                            } else {
                                return Ok(());
                            }
                        }
                        GesturePhase::Cancelled => {
                            input.reset_dock();
                            return Ok(());
                        }
                    };
                    let key = match (kind, dir > 0.0) {
                        (GestureKind::DockHorizontal, true) if dir != 0.0 => 0xff53,
                        (GestureKind::DockHorizontal, false) if dir != 0.0 => 0xff51,
                        (GestureKind::DockVertical, true) if dir != 0.0 => 0xff52,
                        (GestureKind::DockVertical, false) if dir != 0.0 => 0xff54,
                        _ => return Ok(()),
                    };
                    write_rfb_combo(stream, input, &[0xffe3], key).await
                }
                _ => Ok(()),
            }
        }
        _ => Ok(()),
    }
}

pub(super) fn rfb_button_mask(buttons: u8) -> u8 {
    // RFC 6143 section 7.5.5 uses left/middle/right (1/2/4), whereas
    // ControlMsg uses left/right/middle (1/2/4). The Apple server banner and
    // authentication method do not change the ordinary type-5 packet format.
    (buttons & 1) | ((buttons & 2) << 1) | ((buttons & 4) >> 1)
}

pub(super) fn keysym_for_key(vk: u16, modifiers: KeyModifiers, unicode: Option<char>) -> u32 {
    // Named keys keep their X11 keysyms even when key_char contains a
    // control character or a macOS private-use function-key character.
    match vk {
        0x38 | 0x3c => 0xffe1,
        0x3b | 0x3e => 0xffe3,
        0x3a | 0x3d => 0xffe9,
        0x37 | 0x36 => 0xffeb,
        0x39 => 0xffe5,
        0x33 => 0xff08,
        0x30 => 0xff09,
        0x24 => 0xff0d,
        0x35 => 0xff1b,
        0x75 => 0xffff,
        0x7b => 0xff51,
        0x7e => 0xff52,
        0x7c => 0xff53,
        0x7d => 0xff54,
        0x73 => 0xff50,
        0x77 => 0xff57,
        0x74 => 0xff55,
        0x79 => 0xff56,
        0x7a => 0xffbe,
        0x78 => 0xffbf,
        0x63 => 0xffc0,
        0x76 => 0xffc1,
        0x60 => 0xffc2,
        0x61 => 0xffc3,
        0x62 => 0xffc4,
        0x64 => 0xffc5,
        0x65 => 0xffc6,
        0x6d => 0xffc7,
        0x67 => 0xffc8,
        0x6f => 0xffc9,
        _ => text_keysym(vk, modifiers, unicode),
    }
}

fn text_keysym(vk: u16, modifiers: KeyModifiers, unicode: Option<char>) -> u32 {
    if let Some(c) = unicode.filter(|c| !c.is_control()) {
        let code = c as u32;
        return if code <= 0xff {
            code
        } else {
            0x0100_0000 | code
        };
    }
    match vk {
        0x00 => letter_keysym(b'a', modifiers),
        0x0b => letter_keysym(b'b', modifiers),
        0x08 => letter_keysym(b'c', modifiers),
        0x02 => letter_keysym(b'd', modifiers),
        0x0e => letter_keysym(b'e', modifiers),
        0x03 => letter_keysym(b'f', modifiers),
        0x05 => letter_keysym(b'g', modifiers),
        0x04 => letter_keysym(b'h', modifiers),
        0x22 => letter_keysym(b'i', modifiers),
        0x26 => letter_keysym(b'j', modifiers),
        0x28 => letter_keysym(b'k', modifiers),
        0x25 => letter_keysym(b'l', modifiers),
        0x2e => letter_keysym(b'm', modifiers),
        0x2d => letter_keysym(b'n', modifiers),
        0x1f => letter_keysym(b'o', modifiers),
        0x23 => letter_keysym(b'p', modifiers),
        0x0c => letter_keysym(b'q', modifiers),
        0x0f => letter_keysym(b'r', modifiers),
        0x01 => letter_keysym(b's', modifiers),
        0x11 => letter_keysym(b't', modifiers),
        0x20 => letter_keysym(b'u', modifiers),
        0x09 => letter_keysym(b'v', modifiers),
        0x0d => letter_keysym(b'w', modifiers),
        0x07 => letter_keysym(b'x', modifiers),
        0x10 => letter_keysym(b'y', modifiers),
        0x06 => letter_keysym(b'z', modifiers),
        0x12 => b'1' as u32,
        0x13 => b'2' as u32,
        0x14 => b'3' as u32,
        0x15 => b'4' as u32,
        0x17 => b'5' as u32,
        0x16 => b'6' as u32,
        0x1a => b'7' as u32,
        0x1c => b'8' as u32,
        0x19 => b'9' as u32,
        0x1d => b'0' as u32,
        0x1b => b'-' as u32,
        0x18 => b'=' as u32,
        0x21 => b'[' as u32,
        0x1e => b']' as u32,
        0x2a => b'\\' as u32,
        0x29 => b';' as u32,
        0x27 => b'\'' as u32,
        0x2b => b',' as u32,
        0x2f => b'.' as u32,
        0x2c => b'/' as u32,
        0x32 => b'`' as u32,
        0x31 => b' ' as u32,
        _ => 0,
    }
}

fn letter_keysym(base: u8, modifiers: KeyModifiers) -> u32 {
    if modifiers.contains(KeyModifiers::SHIFT) ^ modifiers.contains(KeyModifiers::CAPS_LOCK) {
        (base as char).to_ascii_uppercase() as u32
    } else {
        base as u32
    }
}

fn modifier_for_vk(vk: u16) -> Option<KeyModifiers> {
    match vk {
        0x38 | 0x3c => Some(KeyModifiers::SHIFT),
        0x3b | 0x3e => Some(KeyModifiers::CONTROL),
        0x3a | 0x3d => Some(KeyModifiers::OPTION),
        0x37 | 0x36 => Some(KeyModifiers::COMMAND),
        0x39 => Some(KeyModifiers::CAPS_LOCK),
        0x3f => Some(KeyModifiers::FUNCTION),
        _ => None,
    }
}

#[cfg(test)]
mod tests;
