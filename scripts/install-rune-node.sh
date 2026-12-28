#!/usr/bin/env bash
# One-command installer & updater for Rune self-hosted / public node (`rune-node`) on Linux.
#
# Installs:
#   - Verified `rune-node` binary (SHA-256 checked against GitHub Releases)
#   - `/etc/rune-node/node.toml` + `/var/lib/rune-node` (owned by unprivileged `rune` user)
#   - Built-in STUN/TURN WebRTC media relay (no external coturn required)
#   - Host firewall rules (`ufw` / `firewalld` / restrictive `iptables`) for HTTP/WS, QUIC, STUN/TURN
#   - Hardened `systemd` service (`rune-node.service`) + 6h auto-update timer (`rune-node-update.timer`)
#
# Usage:
#   curl -fsSL https://raw.githubusercontent.com/CbIRNik/rune/main/scripts/install-rune-node.sh | sudo bash
#   curl -fsSL https://raw.githubusercontent.com/CbIRNik/rune/main/scripts/install-rune-node.sh | sudo bash -s -- --private --owner <RUNE_ID_HEX>
#   curl -fsSL https://raw.githubusercontent.com/CbIRNik/rune/main/scripts/install-rune-node.sh | sudo bash -s -- --public --port 8445 --channel canary

set -euo pipefail

REPO="${RUNE_REPO:-CbIRNik/rune}"
MODE="public"
OWNER=""
HTTP_PORT="8445"
QUIC_PORT="3340"
TURN_PORT="3478"
TURN_MIN_PORT="49152"
TURN_MAX_PORT="50151"
TURN_ENABLED="true"
API_URL=""
PUBLIC_IP=""
CHANNEL="stable"
VERSION=""
OPEN_FIREWALL="true"
ENABLE_AUTO_UPDATE="true"
MIRROR_RELEASES="true"
CONFIG_PATH="/etc/rune-node/node.toml"
DATA_DIR="/var/lib/rune-node"
BIN_PATH="/usr/local/bin/rune-node"
SERVICE_USER="rune"

usage() {
  cat <<'EOF'
Rune Node Installer (`rune-node` + built-in STUN/TURN)

Options:
  --public                 Configure a public relay/storage node (default)
  --private                Configure a private personal/Tailscale node
  --owner <HEX>            Owner RuneId hex (optional for public, recommended for private)
  --port <PORT>            HTTP/WS API port (default: 8445)
  --quic-port <PORT>       iroh QUIC UDP port (default: 3340)
  --turn-port <PORT>       Embedded STUN/TURN UDP port (default: 3478)
  --turn-range <MIN:MAX>   Embedded TURN media UDP port range (default: 49152:50151)
  --no-turn                Disable embedded STUN/TURN server
  --public-ip <IP>         Explicit public/Tailscale IP (auto-detected if omitted)
  --api-url <URL>          Explicit public API URL (e.g. https://node.example.com)
  --channel <stable|canary> Release channel to install & follow (default: stable)
  --version <vX.Y.Z>       Install a specific release tag (overrides --channel)
  --no-firewall            Do not modify ufw / firewalld / iptables rules
  --no-auto-update         Do not install the 6h systemd auto-update timer
  -h, --help               Show this help
EOF
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --public) MODE="public"; shift ;;
    --private) MODE="private"; shift ;;
    --owner) OWNER="${2:?missing value for --owner}"; shift 2 ;;
    --port) HTTP_PORT="${2:?missing value for --port}"; shift 2 ;;
    --quic-port) QUIC_PORT="${2:?missing value for --quic-port}"; shift 2 ;;
    --turn-port) TURN_PORT="${2:?missing value for --turn-port}"; shift 2 ;;
    --turn-range)
      RANGE="${2:?missing value for --turn-range}"
      TURN_MIN_PORT="${RANGE%%:*}"
      TURN_MAX_PORT="${RANGE##*:}"
      shift 2
      ;;
    --no-turn) TURN_ENABLED="false"; shift ;;
    --public-ip) PUBLIC_IP="${2:?missing value for --public-ip}"; shift 2 ;;
    --api-url) API_URL="${2:?missing value for --api-url}"; shift 2 ;;
    --channel) CHANNEL="${2:?missing value for --channel}"; shift 2 ;;
    --version) VERSION="${2:?missing value for --version}"; shift 2 ;;
    --no-firewall) OPEN_FIREWALL="false"; shift ;;
    --no-auto-update) ENABLE_AUTO_UPDATE="false"; shift ;;
    -h|--help) usage; exit 0 ;;
    *) echo "Unknown option: $1" >&2; usage >&2; exit 1 ;;
  esac
done

log() { echo "[rune-node-install] $*"; }
warn() { echo "[rune-node-install] WARNING: $*" >&2; }
die() { echo "[rune-node-install] ERROR: $*" >&2; exit 1; }

[[ "$(uname -s)" == "Linux" ]] || die "This installer supports Linux servers only."
[[ "$(id -u)" -eq 0 ]] || die "Please run as root (e.g. via sudo)."

command -v curl >/dev/null 2>&1 || die "curl is required."
command -v tar >/dev/null 2>&1 || die "tar is required."

ARCH_RAW="$(uname -m)"
case "$ARCH_RAW" in
  x86_64|amd64) ARCH="linux-x86_64" ;;
  aarch64|arm64) ARCH="linux-aarch64" ;;
  *) die "Unsupported CPU architecture: $ARCH_RAW" ;;
esac

TMP_DIR="$(mktemp -d)"
trap 'rm -rf "$TMP_DIR"' EXIT

# 1. Resolve target release tag without hitting GitHub API rate limits.
if [[ -n "$VERSION" ]]; then
  TAG="${VERSION}"
  [[ "$TAG" == v* ]] || TAG="v${TAG}"
elif [[ "$CHANNEL" == "canary" ]]; then
  CANARY_JSON="$(curl -fsSL "https://github.com/${REPO}/releases/download/canary/canary.json")" \
    || die "Failed to fetch canary.json (has a Canary release been published yet?)"
  VER_FOUND="$(printf '%s' "$CANARY_JSON" | sed -n 's/.*"version"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p' | head -n 1)"
  [[ -n "$VER_FOUND" ]] || die "Could not parse version from canary.json"
  TAG="v${VER_FOUND#v}"
else
  FINAL_URL="$(curl -fsSLI -o /dev/null -w '%{url_effective}' "https://github.com/${REPO}/releases/latest")" \
    || die "Failed to resolve latest GitHub release for ${REPO}"
  TAG="${FINAL_URL##*/}"
  [[ "$TAG" == v* ]] || die "Unexpected latest release tag '${TAG}' from ${FINAL_URL}"
fi
VER="${TAG#v}"
ASSET="rune-node-${VER}-${ARCH}.tar.gz"
BASE_URL="https://github.com/${REPO}/releases/download/${TAG}"

log "Installing rune-node ${TAG} (${ARCH})..."
curl -fsSL "${BASE_URL}/${ASSET}" -o "${TMP_DIR}/${ASSET}" \
  || die "Failed to download ${BASE_URL}/${ASSET}"

if curl -fsSL "${BASE_URL}/SHA256SUMS.txt" -o "${TMP_DIR}/SHA256SUMS.txt"; then
  EXPECTED_SUM="$(grep -E "[[:space:]]${ASSET}$" "${TMP_DIR}/SHA256SUMS.txt" | awk '{print $1}' | head -n 1 || true)"
  if [[ -n "$EXPECTED_SUM" ]]; then
    ACTUAL_SUM="$(sha256sum "${TMP_DIR}/${ASSET}" | awk '{print $1}')"
    [[ "$ACTUAL_SUM" == "$EXPECTED_SUM" ]] || die "SHA-256 mismatch for ${ASSET} (expected ${EXPECTED_SUM}, got ${ACTUAL_SUM})"
    log "Verified SHA-256 checksum for ${ASSET}."
  else
    warn "${ASSET} not listed in SHA256SUMS.txt; skipping checksum check."
  fi
else
  warn "SHA256SUMS.txt unavailable for ${TAG}; skipping checksum check."
fi

tar -xzf "${TMP_DIR}/${ASSET}" -C "${TMP_DIR}"
EXTRACTED_BIN="$(find "${TMP_DIR}" -maxdepth 3 -type f -name rune-node | head -n 1)"
[[ -n "$EXTRACTED_BIN" ]] || die "rune-node binary not found inside ${ASSET}"

# Stop running service before atomic binary swap if already installed.
if command -v systemctl >/dev/null 2>&1 && systemctl is-active --quiet rune-node.service 2>/dev/null; then
  log "Stopping existing rune-node.service for clean upgrade..."
  systemctl stop rune-node.service
fi

install -m 0755 "${EXTRACTED_BIN}" "${BIN_PATH}"
log "Installed binary to ${BIN_PATH}."

# 2. Ensure unprivileged system user and directories exist.
if ! id -u "${SERVICE_USER}" >/dev/null 2>&1; then
  useradd --system --home-dir "${DATA_DIR}" --shell /usr/sbin/nologin --comment "Rune decentralized node" "${SERVICE_USER}"
fi
install -d -m 0750 -o "${SERVICE_USER}" -g "${SERVICE_USER}" /etc/rune-node "${DATA_DIR}"

# 3. Initialize /etc/rune-node/node.toml only if absent (never clobbers existing node keys/config).
if [[ ! -f "${CONFIG_PATH}" ]]; then
  if [[ -z "${PUBLIC_IP}" ]]; then
    if [[ "${MODE}" == "private" ]] && command -v tailscale >/dev/null 2>&1; then
      PUBLIC_IP="$(tailscale ip -4 2>/dev/null | head -n 1 || true)"
    fi
    if [[ -z "${PUBLIC_IP}" ]]; then
      PUBLIC_IP="$(curl -fsSL4 --max-time 5 https://api.ipify.org 2>/dev/null || curl -fsSL4 --max-time 5 https://ifconfig.me/ip 2>/dev/null || true)"
    fi
  fi

  if [[ -z "${API_URL}" && -n "${PUBLIC_IP}" ]]; then
    API_URL="http://${PUBLIC_IP}:${HTTP_PORT}"
  fi

  INIT_ARGS=(
    init --non-interactive
    --config "${CONFIG_PATH}"
    --data-dir "${DATA_DIR}"
    --mode "${MODE}"
  )
  [[ -n "${OWNER}" ]] && INIT_ARGS+=(--owner "${OWNER}")
  [[ -n "${API_URL}" ]] && INIT_ARGS+=(--api-url "${API_URL}")

  log "Initializing ${MODE} node configuration at ${CONFIG_PATH}..."
  "${BIN_PATH}" "${INIT_ARGS[@]}"

  # Patch listen ports, auto-update, release mirror, and [turn] settings cleanly.
  sed -i -E "s|^listen_http = .*|listen_http = \"0.0.0.0:${HTTP_PORT}\"|" "${CONFIG_PATH}"
  sed -i -E "s|^listen_quic = .*|listen_quic = \"0.0.0.0:${QUIC_PORT}\"|" "${CONFIG_PATH}"
  if [[ "${MIRROR_RELEASES}" == "true" ]]; then
    sed -i -E "s|^mirror_releases = .*|mirror_releases = true|" "${CONFIG_PATH}"
  fi
  if [[ "${ENABLE_AUTO_UPDATE}" == "true" ]]; then
    sed -i -E "s|^auto_update = .*|auto_update = true|" "${CONFIG_PATH}"
  fi
  if [[ "${CHANNEL}" == "canary" ]]; then
    if grep -q '^update_manifest_url' "${CONFIG_PATH}"; then
      sed -i -E "s|^update_manifest_url = .*|update_manifest_url = \"https://github.com/${REPO}/releases/download/canary/canary.json\"|" "${CONFIG_PATH}"
    else
      sed -i "/^\[node\]/a update_manifest_url = \"https://github.com/${REPO}/releases/download/canary/canary.json\"" "${CONFIG_PATH}"
    fi
  fi

  # Configure [turn] section if user customized TURN parameters.
  if grep -q '^\[turn\]' "${CONFIG_PATH}"; then
    sed -i -E "/^\[turn\]/,/^\[/ s|^enabled = .*|enabled = ${TURN_ENABLED}|" "${CONFIG_PATH}"
    sed -i -E "/^\[turn\]/,/^\[/ s|^listen_udp = .*|listen_udp = \"0.0.0.0:${TURN_PORT}\"|" "${CONFIG_PATH}"
    sed -i -E "/^\[turn\]/,/^\[/ s|^min_port = .*|min_port = ${TURN_MIN_PORT}|" "${CONFIG_PATH}"
    sed -i -E "/^\[turn\]/,/^\[/ s|^max_port = .*|max_port = ${TURN_MAX_PORT}|" "${CONFIG_PATH}"
    if [[ -n "${PUBLIC_IP}" ]] && ! grep -q '^public_ip = ' "${CONFIG_PATH}"; then
      sed -i "/^\[turn\]/a public_ip = \"${PUBLIC_IP}\"" "${CONFIG_PATH}"
    fi
  else
    {
      echo ""
      echo "[turn]"
      echo "enabled = ${TURN_ENABLED}"
      echo "listen_udp = \"0.0.0.0:${TURN_PORT}\""
      [[ -n "${PUBLIC_IP}" ]] && echo "public_ip = \"${PUBLIC_IP}\""
      echo "min_port = ${TURN_MIN_PORT}"
      echo "max_port = ${TURN_MAX_PORT}"
    } >> "${CONFIG_PATH}"
  fi

  chown -R "${SERVICE_USER}:${SERVICE_USER}" /etc/rune-node "${DATA_DIR}"
  [[ -f "${DATA_DIR}/node.key" ]] && chmod 0600 "${DATA_DIR}/node.key"
else
  log "Keeping existing ${CONFIG_PATH} intact."
  # Read actual configured data_dir & ports so ownership and firewall rules match existing node.toml.
  CFG_DATA_DIR="$(sed -n -E 's/^data_dir[[:space:]]*=[[:space:]]*"([^"]+)"/\1/p' "${CONFIG_PATH}" | head -n 1 || true)"
  CFG_HTTP="$(sed -n -E 's/^listen_http[[:space:]]*=[[:space:]]*".*:([0-9]+)"/\1/p' "${CONFIG_PATH}" | head -n 1 || true)"
  CFG_QUIC="$(sed -n -E 's/^listen_quic[[:space:]]*=[[:space:]]*".*:([0-9]+)"/\1/p' "${CONFIG_PATH}" | head -n 1 || true)"
  CFG_TURN_EN="$(sed -n -E '/^\[turn\]/,/^\[/ s/^enabled[[:space:]]*=[[:space:]]*(true|false)/\1/p' "${CONFIG_PATH}" | head -n 1 || true)"
  CFG_TURN_PORT="$(sed -n -E '/^\[turn\]/,/^\[/ s/^listen_udp[[:space:]]*=[[:space:]]*".*:([0-9]+)"/\1/p' "${CONFIG_PATH}" | head -n 1 || true)"
  CFG_TURN_MIN="$(sed -n -E '/^\[turn\]/,/^\[/ s/^min_port[[:space:]]*=[[:space:]]*([0-9]+)/\1/p' "${CONFIG_PATH}" | head -n 1 || true)"
  CFG_TURN_MAX="$(sed -n -E '/^\[turn\]/,/^\[/ s/^max_port[[:space:]]*=[[:space:]]*([0-9]+)/\1/p' "${CONFIG_PATH}" | head -n 1 || true)"
  [[ -n "${CFG_DATA_DIR}" ]] && DATA_DIR="${CFG_DATA_DIR}"
  [[ -n "${CFG_HTTP}" ]] && HTTP_PORT="${CFG_HTTP}"
  [[ -n "${CFG_QUIC}" ]] && QUIC_PORT="${CFG_QUIC}"
  [[ -n "${CFG_TURN_EN}" ]] && TURN_ENABLED="${CFG_TURN_EN}"
  [[ -n "${CFG_TURN_PORT}" ]] && TURN_PORT="${CFG_TURN_PORT}"
  [[ -n "${CFG_TURN_MIN}" ]] && TURN_MIN_PORT="${CFG_TURN_MIN}"
  [[ -n "${CFG_TURN_MAX}" ]] && TURN_MAX_PORT="${CFG_TURN_MAX}"
  install -d -m 0750 -o "${SERVICE_USER}" -g "${SERVICE_USER}" "${DATA_DIR}"
  chown -R "${SERVICE_USER}:${SERVICE_USER}" /etc/rune-node "${DATA_DIR}"
  [[ -f "${DATA_DIR}/node.key" ]] && chmod 0600 "${DATA_DIR}/node.key"
fi

# 4. Open ONLY the required rune-node ports on the host firewall (never touches existing rules).
open_firewall_ports() {
  if [[ "${OPEN_FIREWALL}" != "true" ]]; then
    log "Skipping firewall changes (--no-firewall)."
    return 0
  fi

  if command -v ufw >/dev/null 2>&1 && ufw status 2>/dev/null | grep -qi "Status: active"; then
    log "Detected active UFW — opening rune-node ports..."
    ufw allow "${HTTP_PORT}/tcp" comment "rune-node HTTP/WS" >/dev/null
    ufw allow "${QUIC_PORT}/udp" comment "rune-node iroh QUIC" >/dev/null
    if [[ "${TURN_ENABLED}" == "true" ]]; then
      ufw allow "${TURN_PORT}/udp" comment "rune-node STUN/TURN" >/dev/null
      ufw allow "${TURN_MIN_PORT}:${TURN_MAX_PORT}/udp" comment "rune-node TURN media" >/dev/null
    fi
    log "UFW rules applied cleanly."
    return 0
  fi

  if command -v firewall-cmd >/dev/null 2>&1 && systemctl is-active --quiet firewalld 2>/dev/null; then
    log "Detected active firewalld — opening rune-node ports..."
    firewall-cmd --permanent --add-port="${HTTP_PORT}/tcp" >/dev/null
    firewall-cmd --permanent --add-port="${QUIC_PORT}/udp" >/dev/null
    if [[ "${TURN_ENABLED}" == "true" ]]; then
      firewall-cmd --permanent --add-port="${TURN_PORT}/udp" >/dev/null
      firewall-cmd --permanent --add-port="${TURN_MIN_PORT}-${TURN_MAX_PORT}/udp" >/dev/null
    fi
    firewall-cmd --reload >/dev/null
    log "firewalld rules applied cleanly."
    return 0
  fi

  if command -v iptables >/dev/null 2>&1; then
    INPUT_POLICY="$(iptables -S INPUT 2>/dev/null | awk 'NR==1 && $1=="-P" && $2=="INPUT" {print $3}' || true)"
    if [[ "${INPUT_POLICY}" == "DROP" || "${INPUT_POLICY}" == "REJECT" ]]; then
      log "Detected restrictive iptables INPUT policy (${INPUT_POLICY}) — appending rune-node ACCEPT rules..."
      iptables -C INPUT -p tcp --dport "${HTTP_PORT}" -j ACCEPT 2>/dev/null || iptables -A INPUT -p tcp --dport "${HTTP_PORT}" -j ACCEPT
      iptables -C INPUT -p udp --dport "${QUIC_PORT}" -j ACCEPT 2>/dev/null || iptables -A INPUT -p udp --dport "${QUIC_PORT}" -j ACCEPT
      if [[ "${TURN_ENABLED}" == "true" ]]; then
        iptables -C INPUT -p udp --dport "${TURN_PORT}" -j ACCEPT 2>/dev/null || iptables -A INPUT -p udp --dport "${TURN_PORT}" -j ACCEPT
        iptables -C INPUT -p udp --dport "${TURN_MIN_PORT}:${TURN_MAX_PORT}" -j ACCEPT 2>/dev/null || iptables -A INPUT -p udp --dport "${TURN_MIN_PORT}:${TURN_MAX_PORT}" -j ACCEPT
      fi
      log "iptables rules applied (save with netfilter-persistent if needed)."
      return 0
    fi
  fi

  log "No restrictive local firewall detected (if your cloud provider uses Security Groups, allow ${HTTP_PORT}/tcp, ${QUIC_PORT}/udp, ${TURN_PORT}/udp, ${TURN_MIN_PORT}-${TURN_MAX_PORT}/udp)."
}

open_firewall_ports

# 5. Install hardened systemd service (+ optional 6h signed auto-update timer).
if command -v systemctl >/dev/null 2>&1; then
  cat > /etc/systemd/system/rune-node.service <<EOF
[Unit]
Description=Rune Decentralized Blind Relay & STUN/TURN Node
After=network-online.target
Wants=network-online.target

[Service]
Type=simple
User=${SERVICE_USER}
Group=${SERVICE_USER}
ExecStart=${BIN_PATH} run --config ${CONFIG_PATH}
Restart=always
RestartSec=3
LimitNOFILE=65536
NoNewPrivileges=true
PrivateTmp=true
ProtectSystem=strict
ProtectHome=true
ReadWritePaths=${DATA_DIR} /etc/rune-node

[Install]
WantedBy=multi-user.target
EOF

  if [[ "${ENABLE_AUTO_UPDATE}" == "true" ]]; then
    cat > /etc/systemd/system/rune-node-update.service <<EOF
[Unit]
Description=Rune Node Signed Auto-Updater (Ed25519 + BLAKE3)
After=network-online.target
Wants=network-online.target

[Service]
Type=oneshot
ExecStart=${BIN_PATH} update --config ${CONFIG_PATH} --restart-service rune-node.service
EOF

    cat > /etc/systemd/system/rune-node-update.timer <<EOF
[Unit]
Description=Check for signed rune-node updates every 6 hours

[Timer]
OnBootSec=10m
OnUnitActiveSec=6h
RandomizedDelaySec=15m
Persistent=true

[Install]
WantedBy=timers.target
EOF
  fi

  systemctl daemon-reload
  systemctl enable --now rune-node.service
  if [[ "${ENABLE_AUTO_UPDATE}" == "true" ]]; then
    systemctl enable --now rune-node-update.timer
  fi

  # Wait briefly for HTTP /v1/info to become ready.
  for _ in $(seq 1 20); do
    if curl -fsS "http://127.0.0.1:${HTTP_PORT}/v1/info" >/dev/null 2>&1; then
      break
    fi
    sleep 0.5
  done
fi

echo ""
log "rune-node ${TAG} is installed and running!"
echo "----------------------------------------------------------------"
"${BIN_PATH}" info --config "${CONFIG_PATH}" || true
echo "----------------------------------------------------------------"
echo "Required ports:"
echo "  - HTTP/WS:   ${HTTP_PORT}/tcp"
echo "  - iroh QUIC: ${QUIC_PORT}/udp"
if [[ "${TURN_ENABLED}" == "true" ]]; then
  echo "  - STUN/TURN: ${TURN_PORT}/udp + ${TURN_MIN_PORT}-${TURN_MAX_PORT}/udp"
fi
echo ""
echo "Useful commands:"
echo "  sudo systemctl status rune-node"
echo "  sudo journalctl -u rune-node -f"
echo "  sudo rune-node update"
