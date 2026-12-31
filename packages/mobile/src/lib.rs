//! Controller-only, poll-based C ABI for the Swift iOS application.
//!
//! All calls for a handle are serialized by Swift's MainActor. No Rust task calls
//! Swift. Returned buffers have explicit ownership and survive session teardown.
//! The caller must free each result once and must not use a destroyed handle.

mod credential_store;
mod engine;
mod request;

#[cfg(target_os = "android")]
mod android_audio;
#[cfg(target_os = "android")]
mod android_automation;
#[cfg(target_os = "android")]
mod android_host;
#[cfg(target_os = "android")]
pub mod jni;

use engine::Engine;
use removent_proto::{ControlMsg, GamepadState};
use serde_json::json;
use std::ffi::{CStr, CString, c_char};

/// Fixed-size gamepad reports bypass JSON. A null input detaches the device.
/// # Safety
/// Serialized live engine. A non-null state points to one initialized report.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rm_gamepad_send(
    engine: *mut Engine,
    generation: u64,
    state: *const GamepadState,
) -> bool {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe {
        engine
            .as_mut()
            .is_some_and(|e| e.send_pad(generation, ControlMsg::Gamepad(state.as_ref().copied())))
    }))
    .unwrap_or(false)
}
/// # Safety
/// Serialized live engine.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rm_gamepad_watch(
    engine: *mut Engine,
    generation: u64,
    enabled: bool,
) -> bool {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe {
        engine
            .as_mut()
            .is_some_and(|e| e.send_pad(generation, ControlMsg::WatchGamepad { enabled }))
    }))
    .unwrap_or(false)
}
/// # Safety
/// Serialized live engine. Output points to writable report storage.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rm_gamepad_read(
    engine: *const Engine,
    generation: u64,
    out: *mut GamepadState,
) -> i32 {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe {
        match engine.as_ref().and_then(|e| e.local_pad(generation)) {
            None => 0,
            Some(None) => -1,
            Some(Some(report)) if !out.is_null() => {
                out.write(report);
                1
            }
            _ => 0,
        }
    }))
    .unwrap_or(0)
}

fn string(value: impl ToString) -> *mut c_char {
    CString::new(value.to_string().replace('\0', "�"))
        .unwrap()
        .into_raw()
}

unsafe fn input<'a>(value: *const c_char) -> anyhow::Result<&'a str> {
    anyhow::ensure!(!value.is_null(), "Missing argument");
    // SAFETY: the C ABI requires a live NUL-terminated UTF-8 string for the call.
    Ok(unsafe { CStr::from_ptr(value) }.to_str()?)
}

/// Select a remote Bonjour address using desktop's local-interface policy.
/// No engine, identity, DNS lookup or connection is created.
/// # Safety
/// `addresses` is a valid NUL-terminated JSON array of numeric host strings.
/// Free a non-null result with rm_string_free.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rm_discovery_host(addresses: *const c_char) -> *mut c_char {
    std::panic::catch_unwind(|| {
        let input = unsafe { input(addresses) }.ok()?;
        if input.len() > 16 * 1024 {
            return None;
        }
        let hosts: Vec<String> = serde_json::from_str(input).ok()?;
        if hosts.len() > 64 {
            return None;
        }
        removent_net::LocalDiscoveryAddresses::load()
            .ok()?
            .remote_host(&hosts)
    })
    .ok()
    .flatten()
    .map(string)
    .unwrap_or(std::ptr::null_mut())
}

/// Handle-independent storage call; safe to run on a background queue. Rust's
/// data-directory lock serializes it with mobile saves and other sync calls.
/// # Safety
/// Both inputs must be valid NUL-terminated strings for this call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rm_sync(path: *const c_char, command: *const c_char) -> *mut c_char {
    let result = std::panic::catch_unwind(|| -> anyhow::Result<_> {
        let path = unsafe { input(path)? };
        let command = unsafe { input(command)? };
        anyhow::ensure!(command.len() <= 8 * 1024 * 1024, "Command too large");
        Ok(removent_client::cloud_sync::dispatch(
            &removent_core::DataPaths { root: path.into() },
            serde_json::from_str(command)?,
        )?)
    });
    string(match result {
        Ok(Ok(value)) => json!({"ok":true,"value":value}),
        Ok(Err(error)) => json!({"ok":false,"error":error.to_string()}),
        Err(_) => json!({"ok":false,"error":"Sync storage failed"}),
    })
}

/// Handle-independent credential storage; call on a background queue. Secrets
/// are returned only to the transient editor, never to sync or bookmark data.
/// # Safety
/// Both arguments are valid NUL-terminated strings for the duration of this call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rm_native_credentials(
    path: *const c_char,
    command: *const c_char,
) -> *mut c_char {
    let result = std::panic::catch_unwind(|| -> anyhow::Result<_> {
        let path = unsafe { input(path)? };
        let command = unsafe { input(command)? };
        anyhow::ensure!(command.len() <= 32 * 1024, "Command too large");
        credential_store::dispatch(
            &removent_core::DataPaths { root: path.into() },
            serde_json::from_str(command)?,
        )
    });
    string(match result {
        Ok(Ok(value)) => json!({"ok":true,"value":value}),
        Ok(Err(error)) => json!({"ok":false,"error":error.to_string()}),
        Err(_) => json!({"ok":false,"error":"Credential storage failed"}),
    })
}

/// # Safety
/// `path`/`name` are NUL-terminated strings. `error` points to writable storage.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rm_create(
    path: *const c_char,
    name: *const c_char,
    error: *mut *mut c_char,
) -> *mut Engine {
    if error.is_null() {
        return std::ptr::null_mut();
    }
    unsafe {
        *error = std::ptr::null_mut();
    }
    let result = std::panic::catch_unwind(|| -> anyhow::Result<Engine> {
        Engine::new(unsafe { input(path)? }, unsafe { input(name)? })
    });
    match result {
        Ok(Ok(engine)) => Box::into_raw(Box::new(engine)),
        Ok(Err(e)) => {
            unsafe {
                *error = string(format!("{e:#}"));
            }
            std::ptr::null_mut()
        }
        Err(_) => {
            unsafe {
                *error = string("Rust engine initialization failed");
            }
            std::ptr::null_mut()
        }
    }
}

/// # Safety
/// `engine` is a live, exclusively accessed handle; `command` is a valid C string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rm_call(engine: *mut Engine, command: *const c_char) -> *mut c_char {
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| -> anyhow::Result<_> {
        let engine =
            unsafe { engine.as_mut() }.ok_or_else(|| anyhow::anyhow!("Engine unavailable"))?;
        let command = unsafe { input(command)? };
        anyhow::ensure!(command.len() <= 8 * 1024 * 1024, "Command too large");
        engine.command(serde_json::from_str(command)?)
    }));
    string(match result {
        Ok(Ok(value)) => json!({"ok":true, "value":value}),
        Ok(Err(e)) => json!({"ok":false, "error":format!("{e:#}")}),
        Err(_) => json!({"ok":false, "error":"Rust engine failed"}),
    })
}

/// # Safety
/// `engine` is a live, exclusively accessed handle. Free results with rm_string_free.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rm_poll_event(engine: *mut Engine) -> *mut c_char {
    let Some(engine) = (unsafe { engine.as_ref() }) else {
        return std::ptr::null_mut();
    };
    let mut state = engine
        .shared
        .state
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if let Some(event) = state.events.pop_front() {
        return string(event);
    }
    // Both mobile clients poll even when no video frames arrive. Sample the
    // current demand after ready/recovery events, so suspension cannot queue
    // obsolete starts and a silent host need not send a final packet.
    let active = state.audio.output_remaining().is_some();
    if active == state.reported_audio_active {
        return std::ptr::null_mut();
    }
    state.reported_audio_active = active;
    string(json!({"type":"audio_activity", "generation":state.generation, "active":active}))
}

#[repr(C)]
pub struct Frame {
    pub data: *mut u8,
    pub len: usize,
    pub width: u32,
    pub height: u32,
    pub generation: u64,
    pub surface: *mut std::ffi::c_void,
    pub pts_us: i64,
}

/// # Safety
/// `engine` is a live handle. The owned BGRA result must be freed with rm_frame_free.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rm_take_frame(engine: *mut Engine) -> *mut Frame {
    let Some(engine) = (unsafe { engine.as_ref() }) else {
        return std::ptr::null_mut();
    };
    let mut state = engine
        .shared
        .state
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let Some(frame) = state.frame.take() else {
        return std::ptr::null_mut();
    };
    if frame.width == 0
        || frame.height == 0
        || (frame.surface.is_none()
            && u64::from(frame.width) * u64::from(frame.height) * 4 != frame.data.len() as u64)
    {
        return std::ptr::null_mut();
    }
    let len = frame.data.len();
    let data = Box::into_raw(frame.data.into_boxed_slice()) as *mut u8;
    #[cfg(target_vendor = "apple")]
    let surface = frame.surface.map_or(std::ptr::null_mut(), |buffer| {
        let raw = buffer.as_ptr();
        std::mem::forget(buffer); // ownership transfers to rm_frame_free
        raw
    });
    #[cfg(not(target_vendor = "apple"))]
    let surface = {
        if let Some(buffer) = frame.surface {
            match buffer {}
        }
        std::ptr::null_mut()
    };
    Box::into_raw(Box::new(Frame {
        data,
        len,
        width: frame.width,
        height: frame.height,
        generation: state.generation,
        surface,
        pts_us: frame.pts_us,
    }))
}

/// An independent renderer owns the queue, never a borrowed Engine pointer.
/// Destroying/reconnecting the engine cannot invalidate a device callback.
/// # Safety
/// Engine must be live for this call. Use the renderer on only one audio thread.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rm_audio_renderer_create(
    engine: *mut Engine,
    generation: u64,
) -> *mut removent_client::audio::AudioRenderer {
    let Some(engine) = (unsafe { engine.as_ref() }) else {
        return std::ptr::null_mut();
    };
    let state = engine
        .shared
        .state
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if state.generation != generation {
        return std::ptr::null_mut();
    }
    Box::into_raw(Box::new(removent_client::audio::AudioRenderer::new(
        state.audio.clone(),
    )))
}

/// # Safety
/// Renderer is live and exclusively borrowed for the callback; left/right are
/// distinct writable arrays of `frames` f32 elements. No engine lock is acquired.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rm_audio_render(
    renderer: *mut removent_client::audio::AudioRenderer,
    left: *mut f32,
    right: *mut f32,
    frames: usize,
    rate: u32,
) {
    if left.is_null() || right.is_null() || frames > 65_536 {
        return;
    }
    let Some(renderer) = (unsafe { renderer.as_mut() }) else {
        return;
    };
    let left = unsafe { std::slice::from_raw_parts_mut(left, frames) };
    let right = unsafe { std::slice::from_raw_parts_mut(right, frames) };
    renderer.render(frames, rate, std::time::Instant::now(), |i, pair| {
        left[i] = pair[0];
        right[i] = pair[1];
    });
}

/// # Safety
/// Drop once, only after the audio callback can no longer access the renderer.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rm_audio_renderer_free(
    renderer: *mut removent_client::audio::AudioRenderer,
) {
    if !renderer.is_null() {
        drop(unsafe { Box::from_raw(renderer) });
    }
}

#[repr(C)]
pub struct Cursor {
    /// 0 = default OS cursor, 1 = RGBA8888 bitmap, 2 = hidden
    pub kind: u8,
    pub width: u16,
    pub height: u16,
    pub hotspot_x: u16,
    pub hotspot_y: u16,
    pub data: *mut u8,
    pub len: usize,
    pub generation: u64,
}

/// # Safety
/// `engine` is a live handle. Free a non-null result with `rm_cursor_free`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rm_take_cursor(engine: *mut Engine) -> *mut Cursor {
    let Some(engine) = (unsafe { engine.as_ref() }) else {
        return std::ptr::null_mut();
    };
    let mut state = engine
        .shared
        .state
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let Some(cursor) = state.cursor.take() else {
        return std::ptr::null_mut();
    };
    let generation = state.generation;
    let out = match cursor {
        removent_client::CursorUpdate::Default => Cursor {
            kind: 0,
            width: 0,
            height: 0,
            hotspot_x: 0,
            hotspot_y: 0,
            data: std::ptr::null_mut(),
            len: 0,
            generation,
        },
        removent_client::CursorUpdate::Hidden => Cursor {
            kind: 2,
            width: 0,
            height: 0,
            hotspot_x: 0,
            hotspot_y: 0,
            data: std::ptr::null_mut(),
            len: 0,
            generation,
        },
        removent_client::CursorUpdate::Bitmap {
            width,
            height,
            hotspot_x,
            hotspot_y,
            rgba,
        } => {
            if width == 0
                || height == 0
                || rgba.len() != usize::from(width) * usize::from(height) * 4
            {
                return std::ptr::null_mut();
            }
            let len = rgba.len();
            let data = Box::into_raw(rgba.into_boxed_slice()) as *mut u8;
            Cursor {
                kind: 1,
                width,
                height,
                hotspot_x,
                hotspot_y,
                data,
                len,
                generation,
            }
        }
    };
    Box::into_raw(Box::new(out))
}

/// # Safety
/// Pass only an unmodified `rm_take_cursor` result, at most once. Null is allowed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rm_cursor_free(cursor: *mut Cursor) {
    if !cursor.is_null() {
        let cursor = unsafe { Box::from_raw(cursor) };
        if !cursor.data.is_null() {
            drop(unsafe {
                Box::from_raw(std::ptr::slice_from_raw_parts_mut(cursor.data, cursor.len))
            });
        }
    }
}

/// # Safety
/// Pass only an unmodified rm_take_frame result, at most once. Null is allowed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rm_frame_free(frame: *mut Frame) {
    if !frame.is_null() {
        let frame = unsafe { Box::from_raw(frame) };
        #[cfg(target_vendor = "apple")]
        if !frame.surface.is_null() {
            drop(unsafe { removent_client::NativePixelBuffer::from_raw(frame.surface) });
        }
        drop(unsafe { Box::from_raw(std::ptr::slice_from_raw_parts_mut(frame.data, frame.len)) });
    }
}

/// # Safety
/// Pass only a string returned by this ABI, at most once. Null is allowed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rm_string_free(value: *mut c_char) {
    if !value.is_null() {
        drop(unsafe { CString::from_raw(value) });
    }
}

/// # Safety
/// Destroy a live handle once; no further calls may use it.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rm_destroy(engine: *mut Engine) {
    if !engine.is_null() {
        drop(unsafe { Box::from_raw(engine) });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn audio_activity_uses_current_demand_without_video_or_trailing_packets() {
        use removent_client::audio::{BLOCK_SAMPLES, DecodedAudio};
        let dir = tempfile::tempdir().unwrap();
        let mut engine = Engine::new(dir.path().to_str().unwrap(), "audio-test").unwrap();
        let queue = engine.shared.state.lock().unwrap().audio.clone();
        let poll = |engine: &mut Engine| unsafe {
            let event = rm_poll_event(engine);
            if event.is_null() {
                return None;
            }
            let value = serde_json::from_str::<serde_json::Value>(input(event).unwrap()).unwrap();
            rm_string_free(event);
            Some(value)
        };
        let push = |sample| {
            queue.push(DecodedAudio {
                samples: vec![sample; BLOCK_SAMPLES],
                pts_us: 0,
                source_at: std::time::Instant::now(),
                discontinuity: false,
            })
        };
        let activity =
            |active: bool| Some(json!({"generation":0,"type":"audio_activity","active":active}));
        push(0);
        assert_eq!(poll(&mut engine), None);
        push(512);
        assert_eq!(poll(&mut engine), activity(true));
        push(512);
        assert_eq!(poll(&mut engine), None);
        std::thread::sleep(queue.output_remaining().unwrap());
        assert_eq!(poll(&mut engine), activity(false));
        push(0);
        assert_eq!(poll(&mut engine), None);
        push(512);
        assert_eq!(poll(&mut engine), activity(true));
        queue.clear();
        assert_eq!(poll(&mut engine), activity(false));
    }

    #[test]
    fn audio_callback_is_independent_of_engine_lock_and_lifetime() {
        unsafe {
            let dir = tempfile::tempdir().unwrap();
            let path = CString::new(dir.path().to_str().unwrap()).unwrap();
            let mut error = std::ptr::null_mut();
            let engine = rm_create(path.as_ptr(), c"audio-test".as_ptr(), &mut error);
            assert!(!engine.is_null());
            let shared = &(*engine).shared;
            let generation = shared.state.lock().unwrap().generation;
            assert!(rm_audio_renderer_create(engine, generation + 1).is_null());
            let renderer = rm_audio_renderer_create(engine, generation);
            assert!(!renderer.is_null());
            let mut left = [f32::NAN; 240];
            let mut right = [f32::NAN; 240];
            {
                let state = shared.state.lock().unwrap();
                for i in 0..2 {
                    state.audio.push(removent_client::audio::DecodedAudio {
                        samples: vec![12_000; 960],
                        pts_us: i * 10_000,
                        source_at: std::time::Instant::now(),
                        discontinuity: false,
                    });
                }
                rm_audio_render(renderer, left.as_mut_ptr(), right.as_mut_ptr(), 240, 48_000);
                assert!(left.iter().all(|v| v.is_finite()));
                assert_eq!(left, right);
            }
            rm_destroy(engine);
            rm_audio_render(renderer, left.as_mut_ptr(), right.as_mut_ptr(), 240, 48_000);
            assert!(left.iter().all(|v| v.is_finite()));
            rm_audio_renderer_free(renderer);
        }
    }

    #[test]
    fn abi_reports_bad_commands_and_buffers_outlive_the_engine() {
        unsafe {
            let dir = tempfile::tempdir().unwrap();
            let path = CString::new(dir.path().to_str().unwrap()).unwrap();
            let mut error = std::ptr::null_mut();
            let engine = rm_create(path.as_ptr(), c"mobile-test".as_ptr(), &mut error);
            assert!(!engine.is_null());
            assert!(error.is_null());
            let response = rm_call(engine, c"{invalid".as_ptr());
            let json: serde_json::Value =
                serde_json::from_str(CStr::from_ptr(response).to_str().unwrap()).unwrap();
            assert_eq!(json["ok"], false);
            rm_string_free(response);
            let shared = &(*engine).shared;
            shared.state.lock().unwrap().frame = Some(removent_client::DecodedFrame {
                surface: None,
                data: vec![1, 2, 3, 255],
                width: 1,
                height: 1,
                pts_us: 0,
            });
            let frame = rm_take_frame(engine);
            rm_destroy(engine);
            assert_eq!(
                std::slice::from_raw_parts((*frame).data, (*frame).len),
                &[1, 2, 3, 255]
            );
            rm_frame_free(frame);
        }
    }

    #[test]
    fn cursor_abi_transfers_bitmap_default_and_hidden_safely() {
        unsafe {
            let dir = tempfile::tempdir().unwrap();
            let path = CString::new(dir.path().to_str().unwrap()).unwrap();
            let mut error = std::ptr::null_mut();
            let engine = rm_create(path.as_ptr(), c"cursor-test".as_ptr(), &mut error);
            assert!(!engine.is_null());
            assert!(rm_take_cursor(engine).is_null());

            let shared = &(*engine).shared;
            shared.state.lock().unwrap().cursor = Some(removent_client::CursorUpdate::Default);
            let default_cur = rm_take_cursor(engine);
            assert!(!default_cur.is_null());
            assert_eq!((*default_cur).kind, 0);
            rm_cursor_free(default_cur);

            shared.state.lock().unwrap().cursor = Some(removent_client::CursorUpdate::Hidden);
            let hidden_cur = rm_take_cursor(engine);
            assert!(!hidden_cur.is_null());
            assert_eq!((*hidden_cur).kind, 2);
            rm_cursor_free(hidden_cur);

            shared.state.lock().unwrap().cursor = Some(removent_client::CursorUpdate::Bitmap {
                width: 2,
                height: 1,
                hotspot_x: 1,
                hotspot_y: 0,
                rgba: vec![10, 20, 30, 255, 0, 0, 0, 0],
            });
            let bitmap_cur = rm_take_cursor(engine);
            rm_destroy(engine);
            assert!(!bitmap_cur.is_null());
            assert_eq!((*bitmap_cur).kind, 1);
            assert_eq!((*bitmap_cur).width, 2);
            assert_eq!((*bitmap_cur).height, 1);
            assert_eq!((*bitmap_cur).hotspot_x, 1);
            assert_eq!(
                std::slice::from_raw_parts((*bitmap_cur).data, (*bitmap_cur).len),
                &[10, 20, 30, 255, 0, 0, 0, 0]
            );
            rm_cursor_free(bitmap_cur);
        }
    }
}
