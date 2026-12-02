# Removent for Android

Direct-distributed Android APK supporting full Controller and Controlled Host roles over Removent (`RVP/1`), plus VNC/ARD and RDP controller connections.

## Capabilities

- **Controller**:
  - Protocols: Removent (direct QUIC, WebSocket/QUIC Relay, 12-digit one-time invitation codes, `removent://` links), VNC/ARD, and RDP (TLS via `rustls` + CredSSP/NLA).
  - Authentication & Security: Mutual Ed25519 TLS with sequential TOFU relay/host certificate verification, System Account, Access Password, TOTP, 6-digit Pairing PIN, and Android Keystore-encrypted credential storage (`NativeCredentials` editor + post-connect saving).
  - Passive multi-protocol LAN discovery (`NsdManager` + `MulticastLock`) with saved-bookmark deduplication, per-connection quality ceilings (`Low` / `Standard` / `High (2K)` / `Ultra (4K)`), Wake-on-LAN (`wake_send` / `wake_configure`), hardware `AMediaCodec` H.264/HEVC decode, low-latency `AAudio` stereo playback, Direct Touch / Trackpad / 10-finger `Touch screen` / hardware mouse & keyboard input, clipboard sheet, performance HUD, and connectivity-aware recovery.
- **Controlled Host (`MOBILE_HOST`)**:
  - Screen & audio sharing via persistent `MediaProjection` + `AudioPlaybackCapture` (`AMediaCodec` H.264/HEVC encoding) with Quick Settings tile (`RemoventQuickSettingsService`) and notification controls.
  - 10-point continuous multi-touch (`TouchEvent`), smooth scroll gestures, OS navigation shortcuts (`SystemAction`), text input via `RemoventImeService` / `AccessibilityNodeInfo` fallback / optional Shizuku, and `AUT1` Computer Use for explicitly authorized peers.
  - Authentication & remote access: Reactive 6-digit PIN, proactive 12-digit single-use invitation codes (`5 min` TTL with share/copy), Access Password, Authenticator TOTP (QR matrix + Base32 setup), Host Relay tunnel (`relay-host.toml`), and 30s Admission control.

## Build

Install Android SDK Platform 35, NDK r27c, JDK 21 and the Rust `stable` targets `aarch64-linux-android` and `x86_64-linux-android`. The Gradle wrapper supplies Gradle 8.11.1.

```sh
./scripts/build/build_android.sh --all-abis --apk
```

Run this command from the repository root to compile `libremovent_mobile.so` for both `arm64-v8a` and `x86_64` and build `apps/android/app/build/outputs/apk/debug/app-debug.apk`. After editing Rust code, rerun `./scripts/build/build_android.sh` to refresh the JNI libraries before launching from Android Studio.
