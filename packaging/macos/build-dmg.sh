#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
PKG_DIR="$ROOT_DIR/packaging/macos"
DIST_DIR="$ROOT_DIR/dist"
APP_NAME="Rune"
VERSION="0.1.0"
ARCH="$(uname -m)"
APP_BUNDLE="$DIST_DIR/${APP_NAME}.app"
DMG_STAGING="$DIST_DIR/dmg-staging"
DMG_OUT="$DIST_DIR/${APP_NAME}-${VERSION}-${ARCH}.dmg"

echo "==> [1/5] Building production web UI (apps/web/dist)..."
npm --prefix "$ROOT_DIR/apps/web" run build

echo "==> [2/5] Generating macOS app icon (Rune.icns)..."
if [[ ! -f "$PKG_DIR/Rune.icns" ]]; then
  node "$PKG_DIR/generate-icon.mjs"
fi

echo "==> [3/5] Compiling release binary (rune-desktop)..."
if cargo build --release --offline -p rune-desktop --manifest-path "$ROOT_DIR/Cargo.toml" 2>/dev/null; then
  true
else
  cargo build --release -p rune-desktop --manifest-path "$ROOT_DIR/Cargo.toml"
fi

BIN_PATH="$ROOT_DIR/target/release/rune"
if [[ ! -x "$BIN_PATH" ]]; then
  echo "ERROR: release binary not found at $BIN_PATH" >&2
  exit 1
fi

echo "==> [4/5] Assembling ${APP_NAME}.app bundle..."
rm -rf "$APP_BUNDLE" "$DMG_STAGING" "$DMG_OUT"
mkdir -p "$APP_BUNDLE/Contents/MacOS" "$APP_BUNDLE/Contents/Resources/web"

cp "$PKG_DIR/Info.plist" "$APP_BUNDLE/Contents/Info.plist"
cp "$PKG_DIR/Rune.icns" "$APP_BUNDLE/Contents/Resources/Rune.icns"
cp "$BIN_PATH" "$APP_BUNDLE/Contents/MacOS/rune"
chmod +x "$APP_BUNDLE/Contents/MacOS/rune"
strip -x "$APP_BUNDLE/Contents/MacOS/rune" 2>/dev/null || true
cp -R "$ROOT_DIR/apps/web/dist/"* "$APP_BUNDLE/Contents/Resources/web/"

# Ad-hoc sign so macOS Gatekeeper / Apple Silicon allows launching cleanly
codesign --force --deep --sign - "$APP_BUNDLE"
codesign --verify --deep --strict "$APP_BUNDLE"

echo "==> [5/5] Creating compressed macOS .dmg (${DMG_OUT})..."
mkdir -p "$DMG_STAGING"
cp -R "$APP_BUNDLE" "$DMG_STAGING/${APP_NAME}.app"
ln -s /Applications "$DMG_STAGING/Applications"

hdiutil create \
  -volname "$APP_NAME" \
  -srcfolder "$DMG_STAGING" \
  -ov \
  -format UDZO \
  "$DMG_OUT"

rm -rf "$DMG_STAGING"
hdiutil verify "$DMG_OUT"

echo ""
echo "✅ Ready: $DMG_OUT"
ls -lh "$DMG_OUT"
