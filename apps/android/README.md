# Removent for Android

Direct-distributed Android APK supporting both Controller and Controlled Host roles over RVP (`removent` QUIC protocol).

## Capabilities

- **Controller**: Connect to macOS, Windows, Linux, or Android devices via LAN discovery (`NsdManager`), saved bookmarks, pairing codes, or `removent://` links, with hardware `AMediaCodec` video decode, low-latency `AAudio` stereo playback, keyboard/clipboard forwarding, and multi-touch control (`Touch screen` mode when controlling `MOBILE_HOST`).
- **Controlled Host (`MOBILE_HOST`)**: Share device screen and audio over RVP using persistent `MediaProjection` + `AudioPlaybackCapture` (`AMediaCodec` H.264/HEVC encoding), receive 10-point continuous multi-touch (`TouchEvent`) and OS navigation shortcuts (`SystemAction`) through `AccessibilityService`, accept text via `RemoventImeService` (or optional Shizuku fallback), and serve `AUT1` Computer Use commands for explicitly authorized paired peers (no Browser Use / CDP bridge on Android).

## Build

Requires Android SDK (API 35), NDK r27+, Rust `stable` with `aarch64-linux-android` (and optionally `x86_64-linux-android`), JDK 21, and Gradle 8.11+.

```sh
./scripts/build/build_android.sh --release --apk
```

Output native libraries are placed under `app/src/main/jniLibs/<abi>/libremovent_mobile.so`.
