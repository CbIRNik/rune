#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
DIST_DIR="$ROOT_DIR/dist"
VERSION="${RUNE_VERSION:-0.1.29}"
ARCH="$(uname -m)"
case "$ARCH" in
  x86_64) DEB_ARCH="amd64" ;;
  aarch64|arm64) DEB_ARCH="arm64" ;;
  *) DEB_ARCH="$ARCH" ;;
esac

mkdir -p "$DIST_DIR"

if [[ "${SKIP_WEB_BUILD:-0}" != "1" ]]; then
  echo "==> [1/4] Building production web UI..."
  npm --prefix "$ROOT_DIR/apps/web" run build
fi

echo "==> [2/4] Building release binaries (rune desktop + rune-node)..."
cargo build --release -p rune-desktop -p rune-node --manifest-path "$ROOT_DIR/Cargo.toml"

BIN_DESKTOP="$ROOT_DIR/target/release/rune"
BIN_NODE="$ROOT_DIR/target/release/rune-node"
strip "$BIN_DESKTOP" "$BIN_NODE" 2>/dev/null || true

echo "==> [3/4] Packaging portable Linux tarballs..."
PORTABLE_DIR="$DIST_DIR/Rune-${VERSION}-linux-${ARCH}"
rm -rf "$PORTABLE_DIR"
mkdir -p "$PORTABLE_DIR/web"
cp "$BIN_DESKTOP" "$PORTABLE_DIR/rune"
cp -R "$ROOT_DIR/apps/web/dist/"* "$PORTABLE_DIR/web/"
cp "$ROOT_DIR/packaging/linux/rune.png" "$PORTABLE_DIR/rune.png"
cp "$ROOT_DIR/packaging/linux/rune.desktop" "$PORTABLE_DIR/rune.desktop"
cat > "$PORTABLE_DIR/run.sh" << 'EOF'
#!/usr/bin/env bash
DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
exec "$DIR/rune" "$@"
EOF
chmod +x "$PORTABLE_DIR/rune" "$PORTABLE_DIR/run.sh"

tar -C "$DIST_DIR" -czf "$DIST_DIR/Rune-${VERSION}-linux-${ARCH}.tar.gz" "Rune-${VERSION}-linux-${ARCH}"
rm -rf "$PORTABLE_DIR"

# Standalone headless self-hosted node archive
NODE_DIR="$DIST_DIR/rune-node-${VERSION}-linux-${ARCH}"
rm -rf "$NODE_DIR"
mkdir -p "$NODE_DIR"
cp "$BIN_NODE" "$NODE_DIR/rune-node"
chmod +x "$NODE_DIR/rune-node"
tar -C "$DIST_DIR" -czf "$DIST_DIR/rune-node-${VERSION}-linux-${ARCH}.tar.gz" "rune-node-${VERSION}-linux-${ARCH}"
rm -rf "$NODE_DIR"

echo "==> [4/4] Packaging Debian/Ubuntu .deb..."
if command -v dpkg-deb >/dev/null 2>&1; then
  DEB_ROOT="$DIST_DIR/deb-staging"
  rm -rf "$DEB_ROOT"
  mkdir -p \
    "$DEB_ROOT/DEBIAN" \
    "$DEB_ROOT/usr/bin" \
    "$DEB_ROOT/usr/share/rune/web" \
    "$DEB_ROOT/usr/share/applications" \
    "$DEB_ROOT/usr/share/icons/hicolor/512x512/apps"

  cp "$BIN_DESKTOP" "$DEB_ROOT/usr/bin/rune"
  chmod 0755 "$DEB_ROOT/usr/bin/rune"
  cp -R "$ROOT_DIR/apps/web/dist/"* "$DEB_ROOT/usr/share/rune/web/"
  cp "$ROOT_DIR/packaging/linux/rune.desktop" "$DEB_ROOT/usr/share/applications/rune.desktop"
  cp "$ROOT_DIR/packaging/linux/rune.png" "$DEB_ROOT/usr/share/icons/hicolor/512x512/apps/rune.png"

  INSTALLED_KB="$(du -sk "$DEB_ROOT/usr" | awk '{print $1}')"
  cat > "$DEB_ROOT/DEBIAN/control" << EOF
Package: rune
Version: ${VERSION}
Section: net
Priority: optional
Architecture: ${DEB_ARCH}
Installed-Size: ${INSTALLED_KB}
Depends: libgtk-3-0, libwebkit2gtk-4.1-0 | libwebkit2gtk-4.0-37
Recommends: gstreamer1.0-plugins-good, gstreamer1.0-plugins-bad, gstreamer1.0-pipewire | gstreamer1.0-pulseaudio
Maintainer: Rune Contributors <noreply@github.com>
Homepage: https://github.com/CbIRNik/rune
Description: Decentralized E2EE peer-to-peer messenger
 Rune is a zero-knowledge, end-to-end encrypted Discord analog built in Rust
 with OpenMLS, iroh QUIC P2P, local Argon2id device locking, and self-hosted nodes.
EOF

  dpkg-deb --build --root-owner-group "$DEB_ROOT" "$DIST_DIR/Rune-${VERSION}-linux-${ARCH}.deb"
  rm -rf "$DEB_ROOT"
fi

ls -lh "$DIST_DIR"
