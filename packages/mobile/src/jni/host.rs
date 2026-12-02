//! Host-mode JNI entrypoints for screen/audio sharing, input injection, and paired peers.

use super::{call_string_method, jstring_to_rust, rust_to_jstring, with_jni};
use crate::android_automation::notify_android_manual_input;
use crate::android_host::config::{
    host_invitation_generate_json, host_invitation_revoke, host_invitation_status_json,
    host_otp_setup_json, host_relay_load_json, host_relay_save, paired_peers_json,
    remove_paired_peer, set_peer_automation,
};
use crate::android_host::{AndroidHostManager, HostBridge, HostStartConfig};
use jni::JNIEnv;
use jni::objects::{GlobalRef, JByteArray, JClass, JObject, JShortArray, JString, JValue};
use jni::sys::{jboolean, jint, jlong, jstring};
use std::sync::{Arc, Mutex, OnceLock};

static HOST_MANAGER: OnceLock<AndroidHostManager> = OnceLock::new();
static HOST_BRIDGE_REF: Mutex<Option<GlobalRef>> = Mutex::new(None);

fn manager() -> &'static AndroidHostManager {
    HOST_MANAGER.get_or_init(AndroidHostManager::new)
}

fn check_host_err(res: Result<Option<String>, String>) -> Result<(), String> {
    match res? {
        Some(e) if !e.is_empty() => Err(e),
        _ => Ok(()),
    }
}

struct JniHostBridge(GlobalRef);
impl HostBridge for JniHostBridge {
    fn on_event(&self, event_json: &str) {
        let _ = call_string_method(
            &self.0,
            "onHostEvent",
            "(Ljava/lang/String;)Ljava/lang/String;",
            &[event_json],
        );
    }
    fn on_pairing_pin(&self, pin: &str) {
        let _ = call_string_method(
            &self.0,
            "onPairingPin",
            "(Ljava/lang/String;)Ljava/lang/String;",
            &[pin],
        );
    }
    fn request_admission(&self, peer_name: &str, fp16: &str) -> bool {
        with_jni(|env| {
            let jn = env.new_string(peer_name).map_err(|e| e.to_string())?;
            let jf = env.new_string(fp16).map_err(|e| e.to_string())?;
            env.call_method(
                self.0.as_obj(),
                "requestAdmission",
                "(Ljava/lang/String;Ljava/lang/String;)Z",
                &[JValue::Object(&jn), JValue::Object(&jf)],
            )
            .map_err(|e| e.to_string())?
            .z()
            .map_err(|e| e.to_string())
        })
        .unwrap_or(false)
    }
    fn inject_touch(&self, phase: &str, points_json: &str) -> Result<(), String> {
        check_host_err(call_string_method(
            &self.0,
            "injectTouch",
            "(Ljava/lang/String;Ljava/lang/String;)Ljava/lang/String;",
            &[phase, points_json],
        ))
    }
    fn inject_system_action(&self, action: &str) -> Result<(), String> {
        check_host_err(call_string_method(
            &self.0,
            "injectSystemAction",
            "(Ljava/lang/String;)Ljava/lang/String;",
            &[action],
        ))
    }
    fn inject_key(&self, payload_json: &str) -> Result<(), String> {
        check_host_err(call_string_method(
            &self.0,
            "injectKey",
            "(Ljava/lang/String;)Ljava/lang/String;",
            &[payload_json],
        ))
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_alkinum_removent_bridge_NativeBridge_nativeHostUpdateDisplay<
    'local,
>(
    _env: JNIEnv<'local>,
    _cls: JClass<'local>,
    w_px: jint,
    h_px: jint,
    dpi: jint,
    fps: jint,
) {
    if w_px > 0 && h_px > 0 {
        removent_input::android::set_android_display(
            1,
            w_px as u32,
            h_px as u32,
            dpi.max(96) as u32,
        );
    }
    if fps > 0 {
        removent_input::android::set_android_refresh_rate(fps.clamp(1, 240) as u8);
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_alkinum_removent_bridge_NativeBridge_nativeHostSetPermissions<
    'local,
>(
    _env: JNIEnv<'local>,
    _cls: JClass<'local>,
    capture_ok: jboolean,
    accessibility_ok: jboolean,
) {
    removent_media_capture::sck::set_android_capture_permission(capture_ok != 0);
    removent_input::android::set_android_accessibility_trusted(accessibility_ok != 0);
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_alkinum_removent_bridge_NativeBridge_nativeHostPushVideoFrame<
    'local,
>(
    env: JNIEnv<'local>,
    _cls: JClass<'local>,
    rgba: JByteArray<'local>,
    width: jint,
    height: jint,
    pts_us: jlong,
) -> jboolean {
    let Ok(bytes) = env.convert_byte_array(&rgba) else {
        return 0;
    };
    removent_media_capture::sck::push_android_rgba_frame(
        &bytes,
        width.max(0) as usize,
        height.max(0) as usize,
        pts_us,
    ) as jboolean
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_alkinum_removent_bridge_NativeBridge_nativeHostPushAudioFrame<
    'local,
>(
    env: JNIEnv<'local>,
    _cls: JClass<'local>,
    pcm: JShortArray<'local>,
    pts_us: jlong,
) -> jboolean {
    let Ok(len) = env.get_array_length(&pcm) else {
        return 0;
    };
    let mut buf = vec![0i16; len.max(0) as usize];
    if env.get_short_array_region(&pcm, 0, &mut buf).is_err() {
        return 0;
    }
    removent_media_capture::sck::push_android_audio_frame(buf, pts_us) as jboolean
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_alkinum_removent_bridge_NativeBridge_nativeHostCaptureStopped<
    'local,
>(
    mut env: JNIEnv<'local>,
    _cls: JClass<'local>,
    reason: JString<'local>,
    unauthorized: jboolean,
) {
    let msg = jstring_to_rust(&mut env, reason).unwrap_or_else(|| "capture stopped".into());
    removent_media_capture::sck::notify_android_capture_stopped(&msg, unauthorized != 0);
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_alkinum_removent_bridge_NativeBridge_nativeHostStart<'local>(
    mut env: JNIEnv<'local>,
    _cls: JClass<'local>,
    config_json: JString<'local>,
    bridge: JObject<'local>,
) -> jstring {
    let Some(raw) = jstring_to_rust(&mut env, config_json) else {
        return rust_to_jstring(&mut env, "Missing host config");
    };
    let Ok(g) = env.new_global_ref(bridge) else {
        return rust_to_jstring(&mut env, "Failed to retain host callback");
    };
    *HOST_BRIDGE_REF.lock().unwrap() = Some(g.clone());
    let parsed: Result<HostStartConfig, _> = serde_json::from_str(&raw);
    let res = match parsed {
        Ok(cfg) => manager().start(cfg, &raw, Arc::new(JniHostBridge(g))),
        Err(e) => Err(e.into()),
    };
    match res {
        Ok(()) => std::ptr::null_mut(),
        Err(e) => rust_to_jstring(&mut env, &format!("{e:#}")),
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_alkinum_removent_bridge_NativeBridge_nativeHostStop<'local>(
    _env: JNIEnv<'local>,
    _cls: JClass<'local>,
) {
    manager().stop();
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_alkinum_removent_bridge_NativeBridge_nativeHostKickController<
    'local,
>(
    mut env: JNIEnv<'local>,
    _cls: JClass<'local>,
) -> jstring {
    let Some(g) = HOST_BRIDGE_REF.lock().unwrap().clone() else {
        return std::ptr::null_mut();
    };
    match manager().kick_controller(Arc::new(JniHostBridge(g))) {
        Ok(()) => std::ptr::null_mut(),
        Err(e) => rust_to_jstring(&mut env, &format!("{e:#}")),
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_alkinum_removent_bridge_NativeBridge_nativeHostStatus<'local>(
    mut env: JNIEnv<'local>,
    _cls: JClass<'local>,
) -> jstring {
    let json = serde_json::to_string(&manager().status()).unwrap_or_else(|_| "{}".into());
    rust_to_jstring(&mut env, &json)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_alkinum_removent_bridge_NativeBridge_nativeHostManualInput<
    'local,
>(
    _env: JNIEnv<'local>,
    _cls: JClass<'local>,
    held: jboolean,
) {
    notify_android_manual_input(held != 0);
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_alkinum_removent_bridge_NativeBridge_nativeHostPairedPeers<
    'local,
>(
    mut env: JNIEnv<'local>,
    _cls: JClass<'local>,
    data_dir: JString<'local>,
) -> jstring {
    let Some(dir) = jstring_to_rust(&mut env, data_dir) else {
        return rust_to_jstring(&mut env, "[]");
    };
    let json = paired_peers_json(&dir).unwrap_or_else(|_| "[]".into());
    rust_to_jstring(&mut env, &json)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_alkinum_removent_bridge_NativeBridge_nativeHostSetPeerAutomation<
    'local,
>(
    mut env: JNIEnv<'local>,
    _cls: JClass<'local>,
    data_dir: JString<'local>,
    fp_hex: JString<'local>,
    allowed: jboolean,
) -> jboolean {
    let (Some(dir), Some(fp)) = (
        jstring_to_rust(&mut env, data_dir),
        jstring_to_rust(&mut env, fp_hex),
    ) else {
        return 0;
    };
    set_peer_automation(&dir, &fp, allowed != 0).is_ok() as jboolean
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_alkinum_removent_bridge_NativeBridge_nativeHostRemovePeer<
    'local,
>(
    mut env: JNIEnv<'local>,
    _cls: JClass<'local>,
    data_dir: JString<'local>,
    fp_hex: JString<'local>,
) -> jboolean {
    let (Some(dir), Some(fp)) = (
        jstring_to_rust(&mut env, data_dir),
        jstring_to_rust(&mut env, fp_hex),
    ) else {
        return 0;
    };
    remove_paired_peer(&dir, &fp).unwrap_or(false) as jboolean
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_alkinum_removent_bridge_NativeBridge_nativeHostIsCaptureActive<
    'local,
>(
    _env: JNIEnv<'local>,
    _cls: JClass<'local>,
) -> jboolean {
    removent_media_capture::sck::is_android_capture_active() as jboolean
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_alkinum_removent_bridge_NativeBridge_nativeHostOtpSetup<'local>(
    mut env: JNIEnv<'local>,
    _cls: JClass<'local>,
    data_dir: JString<'local>,
    device_name: JString<'local>,
    regenerate: jboolean,
) -> jstring {
    let (Some(dir), Some(name)) = (
        jstring_to_rust(&mut env, data_dir),
        jstring_to_rust(&mut env, device_name),
    ) else {
        return rust_to_jstring(&mut env, "{}");
    };
    let json = host_otp_setup_json(&dir, &name, regenerate != 0)
        .unwrap_or_else(|e| serde_json::json!({"error": e.to_string()}).to_string());
    rust_to_jstring(&mut env, &json)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_alkinum_removent_bridge_NativeBridge_nativeHostInvitationStatus<
    'local,
>(
    mut env: JNIEnv<'local>,
    _cls: JClass<'local>,
    data_dir: JString<'local>,
) -> jstring {
    let Some(dir) = jstring_to_rust(&mut env, data_dir) else {
        return rust_to_jstring(&mut env, r#"{"active":false}"#);
    };
    let json = host_invitation_status_json(&dir).unwrap_or_else(|_| r#"{"active":false}"#.into());
    rust_to_jstring(&mut env, &json)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_alkinum_removent_bridge_NativeBridge_nativeHostGenerateInvitation<
    'local,
>(
    mut env: JNIEnv<'local>,
    _cls: JClass<'local>,
    data_dir: JString<'local>,
) -> jstring {
    let Some(dir) = jstring_to_rust(&mut env, data_dir) else {
        return rust_to_jstring(&mut env, r#"{"active":false}"#);
    };
    let json = match host_invitation_generate_json(&dir) {
        Ok(out) => {
            if let Some(g) = HOST_BRIDGE_REF.lock().unwrap().clone() {
                let _ = manager().restart_if_running(Arc::new(JniHostBridge(g)));
            }
            out
        }
        Err(e) => serde_json::json!({"active": false, "error": e.to_string()}).to_string(),
    };
    rust_to_jstring(&mut env, &json)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_alkinum_removent_bridge_NativeBridge_nativeHostRevokeInvitation<
    'local,
>(
    mut env: JNIEnv<'local>,
    _cls: JClass<'local>,
    data_dir: JString<'local>,
) -> jboolean {
    let Some(dir) = jstring_to_rust(&mut env, data_dir) else {
        return 0;
    };
    let ok = host_invitation_revoke(&dir).is_ok();
    if ok && let Some(g) = HOST_BRIDGE_REF.lock().unwrap().clone() {
        let _ = manager().restart_if_running(Arc::new(JniHostBridge(g)));
    }
    ok as jboolean
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_alkinum_removent_bridge_NativeBridge_nativeHostLoadRelay<'local>(
    mut env: JNIEnv<'local>,
    _cls: JClass<'local>,
    data_dir: JString<'local>,
) -> jstring {
    let Some(dir) = jstring_to_rust(&mut env, data_dir) else {
        return rust_to_jstring(&mut env, r#"{"enabled":false}"#);
    };
    let json = host_relay_load_json(&dir).unwrap_or_else(|e| {
        serde_json::json!({"enabled": false, "error": e.to_string()}).to_string()
    });
    rust_to_jstring(&mut env, &json)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_alkinum_removent_bridge_NativeBridge_nativeHostSaveRelay<'local>(
    mut env: JNIEnv<'local>,
    _cls: JClass<'local>,
    data_dir: JString<'local>,
    config_json: JString<'local>,
) -> jstring {
    let (Some(dir), Some(cfg)) = (
        jstring_to_rust(&mut env, data_dir),
        jstring_to_rust(&mut env, config_json),
    ) else {
        return rust_to_jstring(&mut env, "Missing relay config");
    };
    match host_relay_save(&dir, &cfg) {
        Ok(()) => {
            if let Some(g) = HOST_BRIDGE_REF.lock().unwrap().clone() {
                let _ = manager().restart_if_running(Arc::new(JniHostBridge(g)));
            }
            std::ptr::null_mut()
        }
        Err(e) => rust_to_jstring(&mut env, &format!("{e:#}")),
    }
}
