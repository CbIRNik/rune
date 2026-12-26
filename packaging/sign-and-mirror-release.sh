#!/usr/bin/env bash
set -euo pipefail

# Offline Ed25519 release manifest signer & optional P2P rune-node mirror seeder (ARCHITECTURE.md §11.2).
# Keeps the private release signing key strictly offline (~/.config/rune/release-signing.key).
#
# Usage:
#   ./packaging/sign-and-mirror-release.sh v0.1.2 [http://100.115.1.93:8445]

TAG="${1:?Usage: $0 <vX.Y.Z> [mirror-node-url]}"
MIRROR_NODE_URL="${2:-}"
VER="${TAG#v}"
REPO="${RUNE_GH_REPO:-CbIRNik/rune}"
KEY_FILE="${RUNE_RELEASE_KEY_FILE:-$HOME/.config/rune/release-signing.key}"
WORKDIR="$(mktemp -d)"
trap 'rm -rf "$WORKDIR"' EXIT

if [[ ! -f "$KEY_FILE" ]]; then
  echo "ERROR: Offline signing key not found at $KEY_FILE" >&2
  exit 1
fi

echo "==> Downloading release assets for $TAG from $REPO..."
gh release download "$TAG" --repo "$REPO" --dir "$WORKDIR/assets" \
  --pattern "*.dmg" --pattern "*.deb" --pattern "*.tar.gz" --pattern "*.zip" --pattern "*.apk"

echo "==> Building/running local 'rune sign-release'..."
RUNE_BIN="${RUNE_BIN:-}"
if [[ -z "$RUNE_BIN" ]]; then
  cargo build --release -p rune-desktop
  RUNE_BIN="$(pwd)/target/release/rune"
fi

"$RUNE_BIN" sign-release \
  --key "$KEY_FILE" \
  --version "$VER" \
  --base-url "https://github.com/${REPO}/releases/download/${TAG}" \
  --artifacts-dir "$WORKDIR/assets" \
  --changelog "Rune ${TAG}" \
  --out "$WORKDIR/latest.json"

echo "==> Uploading Ed25519-signed latest.json to GitHub Release $TAG..."
gh release upload "$TAG" "$WORKDIR/latest.json" --repo "$REPO" --clobber

if [[ -n "$MIRROR_NODE_URL" ]]; then
  BASE="${MIRROR_NODE_URL%/}"
  echo "==> Pushing verified latest.json to rune-node P2P mirror ($BASE)..."
  curl -fsSL -X PUT -H "Content-Type: application/json" \
    --data-binary "@$WORKDIR/latest.json" \
    "${BASE}/v1/updates/latest"
  echo ""

  echo "==> Pushing verified release artifacts to rune-node P2P mirror..."
  python3 - "$WORKDIR/latest.json" "$WORKDIR/assets" "$BASE" <<'PY'
import json, os, sys, urllib.request
manifest_path, assets_dir, base = sys.argv[1], sys.argv[2], sys.argv[3]
with open(manifest_path) as f:
    m = json.load(f)
for plat, art in m["artifacts"].items():
    fname = art["url"].rsplit("/", 1)[-1]
    fpath = os.path.join(assets_dir, fname)
    if not os.path.isfile(fpath):
        continue
    b3 = art["blake3"]
    print(f"   -> Seeding {plat} ({fname}, {art['size_bytes']} bytes, blake3:{b3[:12]}...)")
    with open(fpath, "rb") as af:
        data = af.read()
    req = urllib.request.Request(f"{base}/v1/updates/artifacts/{b3}", data=data, method="PUT")
    with urllib.request.urlopen(req, timeout=180) as resp:
        print("     ", resp.read().decode())
PY
fi

echo "==> Done! Signed latest.json published for $TAG."
