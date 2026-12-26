#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
DIST_DIR="$ROOT_DIR/dist"
VERSION="${RUNE_VERSION:-0.1.10}"
STAGE_NAME="Rune-${VERSION}-universal"
STAGE_DIR="$DIST_DIR/${STAGE_NAME}"

mkdir -p "$DIST_DIR"

if [[ "${SKIP_WEB_BUILD:-0}" != "1" ]]; then
  echo "==> [1/3] Building production Web UI..."
  npm --prefix "$ROOT_DIR/apps/web" run build
fi

echo "==> [2/3] Staging universal cross-platform Web UI bundle..."
rm -rf "$STAGE_DIR"
mkdir -p "$STAGE_DIR/web"
cp -R "$ROOT_DIR/apps/web/dist/"* "$STAGE_DIR/web/"
cp "$ROOT_DIR/README.md" "$STAGE_DIR/README.md" 2>/dev/null || true

cat > "$STAGE_DIR/serve-web.mjs" << 'EOF'
#!/usr/bin/env node
/**
 * Zero-dependency loopback static server for the Rune Universal Web Client.
 * Serves ./web on http://127.0.0.1:5174 so any local `rune-daemon` accepts it cleanly.
 */
import http from 'node:http';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const WEB_ROOT = path.resolve(__dirname, 'web');
const PORT = Number(process.env.PORT || 5174);
const MIME = {
  '.html': 'text/html; charset=utf-8',
  '.js': 'application/javascript; charset=utf-8',
  '.mjs': 'application/javascript; charset=utf-8',
  '.css': 'text/css; charset=utf-8',
  '.svg': 'image/svg+xml',
  '.png': 'image/png',
  '.ico': 'image/x-icon',
  '.json': 'application/json; charset=utf-8',
  '.wasm': 'application/wasm',
};

const server = http.createServer((req, res) => {
  const urlPath = (req.url || '/').split('?')[0].replace(/^\/+/, '') || 'index.html';
  if (urlPath.includes('..') || urlPath.includes('\\')) {
    res.writeHead(400);
    res.end('Bad Request');
    return;
  }
  let target = path.resolve(WEB_ROOT, urlPath);
  if (!target.startsWith(WEB_ROOT) || !fs.existsSync(target) || fs.statSync(target).isDirectory()) {
    target = path.join(WEB_ROOT, 'index.html');
  }
  const ext = path.extname(target).toLowerCase();
  res.writeHead(200, {
    'Content-Type': MIME[ext] || 'application/octet-stream',
    'Cache-Control': 'no-cache',
  });
  fs.createReadStream(target).pipe(res);
});

server.listen(PORT, '127.0.0.1', () => {
  console.log(`Rune Universal Web UI running at http://127.0.0.1:${PORT}`);
  console.log('Connect to your local rune-daemon (default http://127.0.0.1:17890) using ipc.token.');
});
EOF
chmod +x "$STAGE_DIR/serve-web.mjs"

cat > "$STAGE_DIR/START_HERE.txt" << EOF
Rune v${VERSION} — Universal Cross-Platform Web Bundle
=====================================================

Works on any OS and CPU architecture (macOS, Linux, Windows, BSD, ARM, x86_64)
together with a local \`rune-daemon\` or \`rune daemon\` instance.

Quick Start:
1. Start your local daemon:
     rune daemon --ipc-port 17890
   (Reads/generates Bearer token in ./rune-daemon-data/ipc.token)
2. Start the universal web UI:
     node serve-web.mjs
3. Open http://127.0.0.1:5174 in any modern browser with WebGL2 support
   and connect with your local ipc.token.
EOF

echo "==> [3/3] Creating universal .tar.gz and .zip archives..."
tar -C "$DIST_DIR" -czf "$DIST_DIR/${STAGE_NAME}.tar.gz" "$STAGE_NAME"
if command -v zip >/dev/null 2>&1; then
  (cd "$DIST_DIR" && rm -f "${STAGE_NAME}.zip" && zip -rq "${STAGE_NAME}.zip" "$STAGE_NAME")
fi
rm -rf "$STAGE_DIR"

ls -lh "$DIST_DIR/${STAGE_NAME}".*
