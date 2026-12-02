//! JNI bindings bridging Android Kotlin UI/services to the Rust engine & host.

mod host;

use crate::android_audio::AndroidAudioPlayer;
use crate::android_automation::{AccessibilityBridge, register_accessibility_bridge};
use crate::{
    Engine, rm_call, rm_create, rm_destroy, rm_discovery_host, rm_native_credentials,
    rm_poll_event, rm_string_free,
};
use jni::JNIEnv;
use jni::objects::{GlobalRef, JClass, JObject, JString, JValue};
use jni::sys::{JNI_VERSION_1_6, jboolean, jint, jlong, jstring};
use removent_client::keychain::{AndroidKeychain, set_android_keychain};
use removent_input::clipboard::{AndroidClipboard, set_android_clipboard};
use std::ffi::{CStr, CString, c_char, c_void};
use std::sync::{Arc, Mutex, OnceLock};

static JVM: OnceLock<jni::JavaVM> = OnceLock::new();
static AUDIO_PLAYER: Mutex<Option<AndroidAudioPlayer>> = Mutex::new(None);
static KEYSTORE_REF: OnceLock<GlobalRef> = OnceLock::new();
static CLIPBOARD_REF: OnceLock<GlobalRef> = OnceLock::new();
static ACCESSIBILITY_REF: OnceLock<GlobalRef> = OnceLock::new();

#[unsafe(no_mangle)]
pub extern "system" fn JNI_OnLoad(vm: jni::JavaVM, _reserved: *mut c_void) -> jint {
    let _ = JVM.set(vm);
    JNI_VERSION_1_6
}

pub(super) fn with_jni<T>(
    f: impl FnOnce(&mut JNIEnv<'_>) -> Result<T, String>,
) -> Result<T, String> {
    let vm = JVM
        .get()
        .ok_or_else(|| "JavaVM not initialized".to_string())?;
    let mut env = vm
        .attach_current_thread()
        .map_err(|e| format!("JNI attach failed: {e}"))?;
    env.with_local_frame(32, |env| jni::errors::Result::Ok(f(env)))
        .map_err(|e| format!("JNI local frame failed: {e}"))?
}

pub(super) fn call_string_method(
    obj: &GlobalRef,
    method: &str,
    sig: &str,
    args: &[&str],
) -> Result<Option<String>, String> {
    with_jni(|env| {
        let j_strings: Vec<JString<'_>> = args
            .iter()
            .map(|s| env.new_string(s).map_err(|e| e.to_string()))
            .collect::<Result<_, _>>()?;
        let j_vals: Vec<JValue<'_, '_>> = j_strings.iter().map(|s| JValue::Object(s)).collect();
        let ret = env
            .call_method(obj.as_obj(), method, sig, &j_vals)
            .map_err(|e| format!("JNI call {method} failed: {e}"))?
            .l()
            .map_err(|e| format!("JNI return {method} invalid: {e}"))?;
        if ret.is_null() {
            return Ok(None);
        }
        let jstr = JString::from(ret);
        Ok(Some(
            env.get_string(&jstr).map_err(|e| e.to_string())?.into(),
        ))
    })
}

pub(super) fn jstring_to_rust(env: &mut JNIEnv<'_>, s: JString<'_>) -> Option<String> {
    if s.is_null() {
        return None;
    }
    env.get_string(&s).ok().map(String::from)
}

pub(super) fn rust_to_jstring(env: &mut JNIEnv<'_>, s: &str) -> jstring {
    env.new_string(s)
        .map(JString::into_raw)
        .unwrap_or(std::ptr::null_mut())
}

fn take_c_string(env: &mut JNIEnv<'_>, ptr: *mut c_char) -> jstring {
    if ptr.is_null() {
        return std::ptr::null_mut();
    }
    let text = unsafe { CStr::from_ptr(ptr) }
        .to_string_lossy()
        .into_owned();
    unsafe { rm_string_free(ptr) };
    rust_to_jstring(env, &text)
}

struct JniKeychain;
impl AndroidKeychain for JniKeychain {
    fn store(&self, account: &str, password: &str) -> Result<(), String> {
        let Some(r) = KEYSTORE_REF.get() else {
            return Err("Keystore bridge not set".into());
        };
        call_string_method(
            r,
            "store",
            "(Ljava/lang/String;Ljava/lang/String;)Ljava/lang/String;",
            &[account, password],
        )
        .map(|_| ())
    }
    fn load(&self, account: &str) -> Result<Option<String>, String> {
        let Some(r) = KEYSTORE_REF.get() else {
            return Err("Keystore bridge not set".into());
        };
        call_string_method(
            r,
            "load",
            "(Ljava/lang/String;)Ljava/lang/String;",
            &[account],
        )
    }
    fn delete(&self, account: &str) -> Result<(), String> {
        let Some(r) = KEYSTORE_REF.get() else {
            return Err("Keystore bridge not set".into());
        };
        call_string_method(
            r,
            "delete",
            "(Ljava/lang/String;)Ljava/lang/String;",
            &[account],
        )
        .map(|_| ())
    }
}

struct JniClipboard;
impl AndroidClipboard for JniClipboard {
    fn change_count(&self) -> Result<u64, String> {
        let Some(r) = CLIPBOARD_REF.get() else {
            return Err("Clipboard bridge not set".into());
        };
        with_jni(|env| {
            let count = env
                .call_method(r.as_obj(), "changeCount", "()J", &[])
                .map_err(|e| format!("JNI call changeCount failed: {e}"))?
                .j()
                .map_err(|e| format!("JNI return changeCount invalid: {e}"))?;
            Ok(count.max(0) as u64)
        })
    }
    fn read_text(&self) -> Result<Option<String>, String> {
        let Some(r) = CLIPBOARD_REF.get() else {
            return Err("Clipboard bridge not set".into());
        };
        call_string_method(r, "readText", "()Ljava/lang/String;", &[])
    }
    fn write_text(&self, text: &str) -> Result<(), String> {
        let Some(r) = CLIPBOARD_REF.get() else {
            return Err("Clipboard bridge not set".into());
        };
        call_string_method(
            r,
            "writeText",
            "(Ljava/lang/String;)Ljava/lang/String;",
            &[text],
        )
        .map(|_| ())
    }
}

struct JniAccessibilityBridge;
impl AccessibilityBridge for JniAccessibilityBridge {
    fn screenshot(&self, display_id: u64, max_width: u32) -> Result<serde_json::Value, String> {
        let Some(r) = ACCESSIBILITY_REF.get() else {
            return Err("Accessibility bridge unavailable".into());
        };
        let req = serde_json::json!({"display_id": display_id, "max_width": max_width}).to_string();
        let raw = call_string_method(
            r,
            "screenshotJson",
            "(Ljava/lang/String;)Ljava/lang/String;",
            &[&req],
        )?
        .ok_or_else(|| "Screenshot returned empty".to_string())?;
        let val: serde_json::Value = serde_json::from_str(&raw).map_err(|e| e.to_string())?;
        if let Some(err) = val["error"].as_str() {
            return Err(err.to_string());
        }
        Ok(val)
    }

    fn state(&self) -> Result<serde_json::Value, String> {
        let Some(r) = ACCESSIBILITY_REF.get() else {
            return Err("Accessibility bridge unavailable".into());
        };
        let raw = call_string_method(r, "stateJson", "()Ljava/lang/String;", &[])?
            .ok_or_else(|| "Empty state".to_string())?;
        serde_json::from_str(&raw).map_err(|e| e.to_string())
    }

    fn execute_action(&self, action_json: &str) -> Result<serde_json::Value, String> {
        let Some(r) = ACCESSIBILITY_REF.get() else {
            return Err("Accessibility bridge unavailable".into());
        };
        let raw = call_string_method(
            r,
            "executeAction",
            "(Ljava/lang/String;)Ljava/lang/String;",
            &[action_json],
        )?
        .ok_or_else(|| "Action failed".to_string())?;
        let val: serde_json::Value = serde_json::from_str(&raw).map_err(|e| e.to_string())?;
        if let Some(err) = val["error"].as_str() {
            return Err(err.to_string());
        }
        Ok(val)
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_alkinum_removent_bridge_NativeBridge_nativeRegisterBridges<
    'local,
>(
    env: JNIEnv<'local>,
    _cls: JClass<'local>,
    keystore: JObject<'local>,
    clipboard: JObject<'local>,
    accessibility: JObject<'local>,
) {
    if !keystore.is_null()
        && let Ok(g) = env.new_global_ref(keystore)
    {
        let _ = KEYSTORE_REF.set(g);
        set_android_keychain(Arc::new(JniKeychain));
    }
    if !clipboard.is_null()
        && let Ok(g) = env.new_global_ref(clipboard)
    {
        let _ = CLIPBOARD_REF.set(g);
        set_android_clipboard(Arc::new(JniClipboard));
    }
    if !accessibility.is_null()
        && let Ok(g) = env.new_global_ref(accessibility)
    {
        let _ = ACCESSIBILITY_REF.set(g);
        register_accessibility_bridge(Arc::new(JniAccessibilityBridge));
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_alkinum_removent_bridge_NativeBridge_nativeCreate<'local>(
    mut env: JNIEnv<'local>,
    _cls: JClass<'local>,
    path: JString<'local>,
    name: JString<'local>,
) -> jlong {
    let Some(path) = jstring_to_rust(&mut env, path) else {
        return 0;
    };
    let Some(name) = jstring_to_rust(&mut env, name) else {
        return 0;
    };
    let Ok(cp) = CString::new(path) else {
        return 0;
    };
    let Ok(cn) = CString::new(name) else {
        return 0;
    };
    let mut err = std::ptr::null_mut();
    let ptr = unsafe { rm_create(cp.as_ptr(), cn.as_ptr(), &mut err) };
    if !err.is_null() {
        unsafe { rm_string_free(err) };
    }
    ptr as jlong
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_alkinum_removent_bridge_NativeBridge_nativeDestroy<'local>(
    _env: JNIEnv<'local>,
    _cls: JClass<'local>,
    engine: jlong,
) {
    *AUDIO_PLAYER.lock().unwrap() = None;
    unsafe { rm_destroy(engine as *mut Engine) };
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_alkinum_removent_bridge_NativeBridge_nativeCall<'local>(
    mut env: JNIEnv<'local>,
    _cls: JClass<'local>,
    engine: jlong,
    command: JString<'local>,
) -> jstring {
    let Some(cmd) = jstring_to_rust(&mut env, command) else {
        return std::ptr::null_mut();
    };
    let Ok(cs) = CString::new(cmd) else {
        return std::ptr::null_mut();
    };
    let out = unsafe { rm_call(engine as *mut Engine, cs.as_ptr()) };
    take_c_string(&mut env, out)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_alkinum_removent_bridge_NativeBridge_nativePollEvent<'local>(
    mut env: JNIEnv<'local>,
    _cls: JClass<'local>,
    engine: jlong,
) -> jstring {
    let out = unsafe { rm_poll_event(engine as *mut Engine) };
    take_c_string(&mut env, out)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_alkinum_removent_bridge_NativeBridge_nativeNativeCredentials<
    'local,
>(
    mut env: JNIEnv<'local>,
    _cls: JClass<'local>,
    path: JString<'local>,
    command: JString<'local>,
) -> jstring {
    let Some(path) = jstring_to_rust(&mut env, path) else {
        return std::ptr::null_mut();
    };
    let Some(cmd) = jstring_to_rust(&mut env, command) else {
        return std::ptr::null_mut();
    };
    let (Ok(cp), Ok(cc)) = (CString::new(path), CString::new(cmd)) else {
        return std::ptr::null_mut();
    };
    let out = unsafe { rm_native_credentials(cp.as_ptr(), cc.as_ptr()) };
    take_c_string(&mut env, out)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_alkinum_removent_bridge_NativeBridge_nativeDiscoveryHost<'local>(
    mut env: JNIEnv<'local>,
    _cls: JClass<'local>,
    addresses_json: JString<'local>,
) -> jstring {
    let Some(addrs) = jstring_to_rust(&mut env, addresses_json) else {
        return std::ptr::null_mut();
    };
    let Ok(ca) = CString::new(addrs) else {
        return std::ptr::null_mut();
    };
    let out = unsafe { rm_discovery_host(ca.as_ptr()) };
    take_c_string(&mut env, out)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_alkinum_removent_bridge_NativeBridge_nativeSetNetworkOnline<
    'local,
>(
    _env: JNIEnv<'local>,
    _cls: JClass<'local>,
    online: jboolean,
) {
    removent_client::recovery::set_android_network_online(online != 0);
}

/// Blits the latest pending BGRA frame into an `RGBA_8888` Android `Bitmap`.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_alkinum_removent_bridge_NativeBridge_nativeBlitFrame<'local>(
    env: JNIEnv<'local>,
    _cls: JClass<'local>,
    engine_ptr: jlong,
    expected_gen: jlong,
    bitmap: JObject<'local>,
) -> jlong {
    let Some(engine) = (unsafe { (engine_ptr as *mut Engine).as_ref() }) else {
        return -1;
    };
    let mut state = engine
        .shared
        .state
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let Some(peek) = state.frame.as_ref() else {
        return 0;
    };
    if state.generation as i64 != expected_gen || peek.width == 0 || peek.height == 0 {
        state.frame = None;
        return 0;
    }
    let mut info = ndk_sys::AndroidBitmapInfo {
        width: 0,
        height: 0,
        stride: 0,
        format: 0,
        flags: 0,
    };
    let rc = unsafe {
        ndk_sys::AndroidBitmap_getInfo(env.get_raw().cast(), bitmap.as_raw().cast(), &mut info)
    };
    if rc != 0
        || info.format != ndk_sys::AndroidBitmapFormat::ANDROID_BITMAP_FORMAT_RGBA_8888.0 as i32
        || info.width != peek.width
        || info.height != peek.height
    {
        return (i64::from(peek.width) << 32) | i64::from(peek.height);
    }
    let frame = state.frame.take().unwrap();
    drop(state);
    let mut addr: *mut c_void = std::ptr::null_mut();
    if unsafe {
        ndk_sys::AndroidBitmap_lockPixels(env.get_raw().cast(), bitmap.as_raw().cast(), &mut addr)
    } != 0
        || addr.is_null()
    {
        return -1;
    }
    let w = frame.width as usize;
    let h = frame.height as usize;
    let dst_stride = info.stride as usize;
    let src_stride = w * 4;
    if frame.data.len() >= src_stride * h && dst_stride >= src_stride {
        for y in 0..h {
            let src_row = &frame.data[y * src_stride..(y + 1) * src_stride];
            let dst_row = unsafe {
                std::slice::from_raw_parts_mut((addr as *mut u8).add(y * dst_stride), src_stride)
            };
            for x in (0..src_stride).step_by(4) {
                dst_row[x] = src_row[x + 2];
                dst_row[x + 1] = src_row[x + 1];
                dst_row[x + 2] = src_row[x];
                dst_row[x + 3] = 255;
            }
        }
    }
    unsafe {
        let _ = ndk_sys::AndroidBitmap_unlockPixels(env.get_raw().cast(), bitmap.as_raw().cast());
    }
    (i64::from(frame.width) << 32) | i64::from(frame.height)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_alkinum_removent_bridge_NativeBridge_nativeAudioStart<'local>(
    _env: JNIEnv<'local>,
    _cls: JClass<'local>,
    engine_ptr: jlong,
    generation: jlong,
    rate: jint,
) -> jboolean {
    let Some(engine) = (unsafe { (engine_ptr as *mut Engine).as_ref() }) else {
        return 0;
    };
    let state = engine
        .shared
        .state
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if state.generation as i64 != generation {
        return 0;
    }
    let queue = state.audio.clone();
    drop(state);
    match AndroidAudioPlayer::start(queue, rate.max(8_000) as u32) {
        Ok(player) => {
            *AUDIO_PLAYER.lock().unwrap() = Some(player);
            1
        }
        Err(_) => 0,
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_alkinum_removent_bridge_NativeBridge_nativeAudioStop<'local>(
    _env: JNIEnv<'local>,
    _cls: JClass<'local>,
) {
    *AUDIO_PLAYER.lock().unwrap() = None;
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_alkinum_removent_bridge_NativeBridge_nativeAudioIsDisconnected<
    'local,
>(
    _env: JNIEnv<'local>,
    _cls: JClass<'local>,
) -> jboolean {
    AUDIO_PLAYER
        .lock()
        .unwrap()
        .as_ref()
        .is_some_and(AndroidAudioPlayer::is_disconnected) as jboolean
}
