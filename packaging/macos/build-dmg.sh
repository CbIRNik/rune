#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
PKG_DIR="$ROOT_DIR/packaging/macos"
DIST_DIR="$ROOT_DIR/dist"
APP_NAME="Rune"
VERSION="${RUNE_VERSION:-0.1.22}"
ARCH="${RUNE_ARCH:-$(uname -m)}"
APP_BUNDLE="$DIST_DIR/${APP_NAME}.app"
DMG_STAGING="$DIST_DIR/dmg-staging"
DMG_OUT="$DIST_DIR/${APP_NAME}-${VERSION}-macos-${ARCH}.dmg"

if [[ "${SKIP_WEB_BUILD:-0}" != "1" ]]; then
  echo "==> [1/5] Building production web UI (apps/web/dist)..."
  npm --prefix "$ROOT_DIR/apps/web" run build
fi

echo "==> [2/5] Ensuring macOS app icon (Rune.icns)..."
if [[ ! -f "$PKG_DIR/Rune.icns" ]]; then
  node "$PKG_DIR/generate-icon.mjs"
fi

BIN_PATH="${RUNE_BIN_PATH:-$ROOT_DIR/target/release/rune}"
if [[ "${SKIP_CARGO_BUILD:-0}" != "1" ]]; then
  echo "==> [3/5] Compiling release binary (rune-desktop)..."
  if [[ -n "${CARGO_TARGET:-}" ]]; then
    cargo build --release --target "$CARGO_TARGET" -p rune-desktop --manifest-path "$ROOT_DIR/Cargo.toml"
    BIN_PATH="$ROOT_DIR/target/${CARGO_TARGET}/release/rune"
  elif cargo build --release --offline -p rune-desktop --manifest-path "$ROOT_DIR/Cargo.toml" 2>/dev/null; then
    true
  else
    cargo build --release -p rune-desktop --manifest-path "$ROOT_DIR/Cargo.toml"
  fi
fi

if [[ ! -x "$BIN_PATH" ]]; then
  echo "ERROR: release binary not found at $BIN_PATH" >&2
  exit 1
fi

echo "==> [4/5] Assembling ${APP_NAME}.app bundle (${ARCH})..."
rm -rf "$APP_BUNDLE" "$DMG_STAGING" "$DMG_OUT"
mkdir -p "$APP_BUNDLE/Contents/MacOS" "$APP_BUNDLE/Contents/Resources/web"

cp "$PKG_DIR/Info.plist" "$APP_BUNDLE/Contents/Info.plist"
cp "$PKG_DIR/Rune.icns" "$APP_BUNDLE/Contents/Resources/Rune.icns"
cp "$BIN_PATH" "$APP_BUNDLE/Contents/MacOS/rune"
chmod +x "$APP_BUNDLE/Contents/MacOS/rune"
strip -x "$APP_BUNDLE/Contents/MacOS/rune" 2>/dev/null || true
cp -R "$ROOT_DIR/apps/web/dist/"* "$APP_BUNDLE/Contents/Resources/web/"

codesign --force --deep --sign - "$APP_BUNDLE"
codesign --verify --deep --strict "$APP_BUNDLE"

echo "==> [5/5] Creating compressed macOS .dmg (${DMG_OUT})..."
mkdir -p "$DMG_STAGING"
cp -R "$APP_BUNDLE" "$DMG_STAGING/${APP_NAME}.app"
ln -s /Applications "$DMG_STAGING/Applications"

STAGING_KB=$(du -sk "$DMG_STAGING" | awk '{print $1}')
DMG_SIZE_MB=$(( (STAGING_KB / 1024) + 64 ))

for attempt in 1 2 3; do
  if hdiutil create \
    -volname "$APP_NAME" \
    -srcfolder "$DMG_STAGING" \
    -fs HFS+ \
    -size "${DMG_SIZE_MB}m" \
    -ov \
    -format UDZO \
    "$DMG_OUT"; then
    break
  fi
  if [[ "$attempt" -eq 3 ]]; then
    echo "ERROR: hdiutil create failed after 3 attempts" >&2
    exit 1
  fi
  echo "hdiutil create transient failure (attempt $attempt), retrying in 4s..."
  rm -f "$DMG_OUT"
  sleep 4
done

rm -rf "$DMG_STAGING"
hdiutil verify "$DMG_OUT"
if [[ "${KEEP_APP:-0}" != "1" ]]; then
  rm -rf "$APP_BUNDLE"
fi

echo ""
echo "✅ Ready: $DMG_OUT"
ls -lh "$DMG_OUT"
