#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "$0")/../.." && pwd)"
cd "$ROOT_DIR"

VER="${RUNE_VERSION:-0.1.11}"
SKIP_WEB_BUILD="${SKIP_WEB_BUILD:-0}"
OUT_DIR="${ROOT_DIR}/dist"
ANDROID_DIR="${ROOT_DIR}/apps/android"
WEB_ASSETS_DIR="${ANDROID_DIR}/app/src/main/assets/web"
JNILIBS_DIR="${ANDROID_DIR}/app/src/main/jniLibs"

if [[ "$SKIP_WEB_BUILD" != "1" ]]; then
  echo "==> Building production Web UI..."
  npm --prefix "${ROOT_DIR}/apps/web" run build
fi

if [[ ! -f "${ROOT_DIR}/apps/web/dist/index.html" ]]; then
  echo "ERROR: apps/web/dist/index.html missing" >&2
  exit 1
fi

echo "==> Staging Web UI assets into Android APK..."
rm -rf "$WEB_ASSETS_DIR"
mkdir -p "$WEB_ASSETS_DIR"
cp -R "${ROOT_DIR}/apps/web/dist/." "$WEB_ASSETS_DIR/"

if [[ -z "${ANDROID_NDK_HOME:-}" ]]; then
  for base in "${ANDROID_HOME:-}" "${ANDROID_SDK_ROOT:-}" "/usr/local/lib/android/sdk" "$HOME/Android/Sdk" "$HOME/Library/Android/sdk"; do
    if [[ -n "$base" && -d "$base/ndk" ]]; then
      LATEST_NDK="$(ls -1 "$base/ndk" | sort -V | tail -n 1 || true)"
      if [[ -n "$LATEST_NDK" ]]; then
        export ANDROID_NDK_HOME="$base/ndk/$LATEST_NDK"
        break
      fi
    fi
  done
fi

echo "==> Building Rust librune_android.so (arm64-v8a, API 26+)..."
rm -rf "$JNILIBS_DIR"
mkdir -p "$JNILIBS_DIR"
cargo ndk -t arm64-v8a --platform 26 -o "$JNILIBS_DIR" build --release -p rune_android

echo "==> Building Android Release APK via Gradle..."
mkdir -p "$OUT_DIR"
(
  cd "$ANDROID_DIR"
  RUNE_VERSION="$VER" gradle --no-daemon assembleRelease
)

APK_SRC="${ANDROID_DIR}/app/build/outputs/apk/release/app-release.apk"
if [[ ! -f "$APK_SRC" ]]; then
  APK_SRC="${ANDROID_DIR}/app/build/outputs/apk/release/app-release-unsigned.apk"
fi
if [[ ! -f "$APK_SRC" ]]; then
  echo "ERROR: built APK not found in ${ANDROID_DIR}/app/build/outputs/apk/release/" >&2
  ls -la "${ANDROID_DIR}/app/build/outputs/apk/release/" || true
  exit 1
fi

APK_OUT="${OUT_DIR}/Rune-${VER}-android-arm64.apk"
cp "$APK_SRC" "$APK_OUT"
ls -lh "$APK_OUT"
echo "==> Done: $APK_OUT"
