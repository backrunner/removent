#!/bin/bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
abi="arm64-v8a"
profile="debug"
cargo_flags=()
build_apk=0

while [ "$#" -gt 0 ]; do
  case "$1" in
    --abi) abi="$2"; shift 2 ;;
    --all-abis) abi="all"; shift ;;
    --release) profile="release"; cargo_flags+=(--release); shift ;;
    --apk) build_apk=1; shift ;;
    *)
      echo "Usage: $0 [--abi arm64-v8a|x86_64|all] [--release] [--apk]" >&2
      exit 2
      ;;
  esac
done

resolve_ndk() {
  for candidate in "${ANDROID_NDK_HOME:-}" "${ANDROID_NDK_ROOT:-}" "${ANDROID_NDK:-}"; do
    if [ -n "$candidate" ] && [ -d "$candidate/toolchains/llvm/prebuilt" ]; then
      echo "$candidate"
      return 0
    fi
  done
  local sdk_dir="${ANDROID_HOME:-${ANDROID_SDK_ROOT:-$HOME/Library/Android/sdk}}"
  if [ -d "$sdk_dir/ndk" ]; then
    local latest
    latest="$(ls -1 "$sdk_dir/ndk" 2>/dev/null | sort -V | tail -n 1 || true)"
    if [ -n "$latest" ] && [ -d "$sdk_dir/ndk/$latest/toolchains/llvm/prebuilt" ]; then
      echo "$sdk_dir/ndk/$latest"
      return 0
    fi
  fi
  return 1
}

NDK_DIR="$(resolve_ndk || true)"
if [ -z "$NDK_DIR" ]; then
  echo "Android NDK not found. Set ANDROID_NDK_HOME or install NDK under ANDROID_HOME/ndk." >&2
  exit 1
fi

HOST_TAG=""
for candidate in darwin-arm64 darwin-x86_64 linux-x86_64; do
  if [ -d "$NDK_DIR/toolchains/llvm/prebuilt/$candidate" ]; then
    HOST_TAG="$candidate"
    break
  fi
done
if [ -z "$HOST_TAG" ]; then
  echo "No NDK LLVM prebuilt toolchain found under $NDK_DIR/toolchains/llvm/prebuilt" >&2
  exit 1
fi

TOOLCHAIN="$NDK_DIR/toolchains/llvm/prebuilt/$HOST_TAG"
API_LEVEL=28
export ANDROID_NDK_HOME="$NDK_DIR"
export PATH="/opt/homebrew/bin:$HOME/.cargo/bin:$TOOLCHAIN/bin:/usr/bin:/bin:$PATH"
if command -v rustup >/dev/null 2>&1; then
  export RUSTC="$(rustup which --toolchain stable rustc)"
  export RUSTDOC="$(rustup which --toolchain stable rustdoc)"
fi
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$ROOT/target/android}"
export OPUS_NO_PKG_CONFIG=1
export CMAKE_TOOLCHAIN_FILE="$NDK_DIR/build/cmake/android.toolchain.cmake"
export CMAKE_POLICY_VERSION_MINIMUM=3.5
export ANDROID_PLATFORM="android-$API_LEVEL"
export AR="$TOOLCHAIN/bin/llvm-ar"
export RANLIB="$TOOLCHAIN/bin/llvm-ranlib"

build_one() {
  local target_abi="$1"
  local triple=""
  local clang_prefix=""
  local env_upper=""
  local abi_cmake=""
  case "$target_abi" in
    arm64-v8a)
      triple="aarch64-linux-android"
      clang_prefix="aarch64-linux-android${API_LEVEL}"
      env_upper="AARCH64_LINUX_ANDROID"
      abi_cmake="arm64-v8a"
      ;;
    x86_64)
      triple="x86_64-linux-android"
      clang_prefix="x86_64-linux-android${API_LEVEL}"
      env_upper="X86_64_LINUX_ANDROID"
      abi_cmake="x86_64"
      ;;
    *)
      echo "Unsupported ABI: $target_abi" >&2
      exit 2
      ;;
  esac

  export CC="${TOOLCHAIN}/bin/${clang_prefix}-clang"
  export CXX="${TOOLCHAIN}/bin/${clang_prefix}-clang++"
  export "CC_${triple//-/_}=$CC"
  export "CXX_${triple//-/_}=$CXX"
  export "AR_${triple//-/_}=$AR"
  export "CARGO_TARGET_${env_upper}_LINKER=$CC"
  export ANDROID_ABI="$abi_cmake"

  cd "$ROOT"
  cargo rustc --locked -p removent-mobile --lib --crate-type cdylib --target "$triple" ${cargo_flags[@]+"${cargo_flags[@]}"}

  local out_dir="$ROOT/apps/android/app/src/main/jniLibs/$target_abi"
  mkdir -p "$out_dir"
  cp "$CARGO_TARGET_DIR/$triple/$profile/libremovent_mobile.so" "$out_dir/libremovent_mobile.so"
  cp "$TOOLCHAIN/sysroot/usr/lib/$triple/libc++_shared.so" "$out_dir/libc++_shared.so"
}

if [ "$abi" = "all" ]; then
  build_one arm64-v8a
  build_one x86_64
else
  build_one "$abi"
fi

if [ "$build_apk" -eq 1 ]; then
  cd "$ROOT/apps/android"
  local_task="assembleDebug"
  if [ "$profile" = "release" ]; then
    local_task="assembleRelease"
  fi
  if [ -x "$ROOT/apps/android/gradlew" ]; then
    ./gradlew "$local_task"
  else
    gradle "$local_task"
  fi
fi
