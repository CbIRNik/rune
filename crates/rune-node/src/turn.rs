//! Embedded pure-Rust RFC 5389 / 5766 / 8489 STUN + TURN media relay server for `rune-node`.
//!
//! Hardened against:
//! - Unauthenticated UDP reflection/amplification & `nonces` HashMap DoS via per-IP UDP token-bucket rate limiting
//! - Per-user quota exhaustion via `RuneId`-bound ephemeral TURN usernames + bounded per-user auth/allocation quotas
//! - SSRF against loopback, link-local, NAT64 (`64:ff9b::/96`), node's own `public_ip`, and (on public nodes)
//!   RFC1918 / CGNAT / ULA ranges on BOTH outbound (`send_to`/`connect`) AND inbound (`recv_from`) relay paths!

use std::{
    any::Any,
    collections::{HashMap, HashSet},
    fs, io,
    net::{IpAddr, SocketAddr},
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use async_trait::async_trait;
use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64_STANDARD};
use rand::RngCore;
use rune_proto::{IceServerCredential, RuneId};
use tokio::{
    net::{TcpListener, UdpSocket},
    sync::{Notify, Semaphore, watch},
};
use turn::{
    auth::{AuthHandler, generate_auth_key_algorithm},
    relay::{RelayAddressGenerator, relay_range::RelayAddressGeneratorRanges},
    server::{
        Server,
        config::{ConnConfig, ServerConfig},
    },
    stream::stream_conn,
};
use webrtc_util::{Conn, vnet::net::Net};

use crate::{
    config::{NodeConfig, RelayMode, extract_host_from_url},
    error::NodeError,
};

/// Maximum TURN credential lifetime minted by `/v1/voice/ice` (1 hour).
const MAX_TURN_CREDENTIAL_TTL_SECS: u64 = 3600;
/// Maximum tracked source IPs in the UDP token-bucket table (bounded RAM).
const UDP_RATE_LIMIT_MAX_IPS: usize = 8192;
/// Steady UDP packets per second allowed per source IP on the TURN listener
/// (supports 1080p60 screen share + camera + multi-peer audio behind shared Wi-Fi NAT).
const UDP_RATE_LIMIT_REFILL_PER_SEC: f64 = 4000.0;
/// Burst capacity per source IP for active TURN media (`ChannelData` / `SendIndication` / ICE).
const UDP_RATE_LIMIT_BURST: f64 = 6000.0;
/// Strict global rate limit on unauthenticated STUN challenge requests (defends against spoofed-IP
/// 5.5x 401 amplification and `turn` crate `nonces` HashMap OOM).
const UNAUTH_STUN_GLOBAL_BURST: f64 = 400.0;
const UNAUTH_STUN_GLOBAL_REFILL_PER_SEC: f64 = 150.0;
/// Per-IP rate limit on unauthenticated STUN challenge requests (accommodates ICE pools and
/// multiple clients behind the same Wi-Fi NAT while preventing amplification abuse).
const UNAUTH_STUN_PER_IP_BURST: f64 = 64.0;
const UNAUTH_STUN_PER_IP_REFILL_PER_SEC: f64 = 20.0;
/// Idle timeout for TURN-over-TCP client streams without any STUN/ChannelData activity.
const TURN_TCP_IDLE_TIMEOUT: Duration = Duration::from_secs(120);
/// Maximum unauthenticated STUN requests allowed on a single TURN-over-TCP connection.
const TURN_TCP_MAX_UNAUTH_PACKETS: usize = 64;
/// Maximum TURN credential auth transactions allowed per `(src_ip, user_tag)` in a 60s window
/// (accommodates Allocate + N×CreatePermission + N×ChannelBind in multi-peer voice rooms while
/// preventing single-source quota exhaustion and cross-IP lockout DoS).
const MAX_TURN_AUTH_PER_IP_USER_WINDOW: usize = 240;

/// Runtime metadata kept inside `NodeService` to mint short-lived HMAC TURN credentials
/// bound to each authenticated caller's `RuneId`.
#[derive(Clone, Debug)]
pub struct TurnRuntimeInfo {
    secret_key: [u8; 32],
    pub public_host: String,
    pub public_port: u16,
    pub tcp_enabled: bool,
    pub realm: String,
    pub credential_ttl_secs: u64,
}

fn derive_turn_password(secret_key: &[u8; 32], username: &str) -> String {
    let tag = blake3::keyed_hash(secret_key, username.as_bytes());
    BASE64_STANDARD.encode(&tag.as_bytes()[..24])
}

impl TurnRuntimeInfo {
    /// Generates fresh time-limited RFC 5389/5766/8489 STUN + TURN `IceServerCredential` entries
    /// bound to an optional caller `RuneId` (for per-user quota tracking).
    pub fn issue_ice_servers(
        &self,
        node_id_hex: String,
    ) -> Result<Vec<IceServerCredential>, NodeError> {
        self.issue_ice_servers_for_user(node_id_hex, None)
    }

    pub fn issue_ice_servers_for_user(
        &self,
        node_id_hex: String,
        requester: Option<&RuneId>,
    ) -> Result<Vec<IceServerCredential>, NodeError> {
        let ttl_secs = self
            .credential_ttl_secs
            .clamp(60, MAX_TURN_CREDENTIAL_TTL_SECS);
        let now_secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let expiry = now_secs.saturating_add(ttl_secs);
        let user_tag = requester
            .map(|r| {
                let h = r.0.to_hex();
                h[..h.len().min(16)].to_string()
            })
            .unwrap_or_else(|| "node".to_string());
        let username = format!("{expiry}:{user_tag}");
        let credential = derive_turn_password(&self.secret_key, &username);

        let host_fmt = if self.public_host.contains(':') {
            format!("[{}]", self.public_host)
        } else {
            self.public_host.clone()
        };

        let mut turn_urls = vec![format!(
            "turn:{host_fmt}:{}?transport=udp",
            self.public_port
        )];
        if self.tcp_enabled {
            turn_urls.push(format!(
                "turn:{host_fmt}:{}?transport=tcp",
                self.public_port
            ));
        }

        Ok(vec![
            IceServerCredential {
                urls: vec![format!("stun:{host_fmt}:{}", self.public_port)],
                username: None,
                credential: None,
                ttl_secs: 0,
                node_id: Some(node_id_hex.clone()),
            },
            IceServerCredential {
                urls: turn_urls,
                username: Some(username),
                credential: Some(credential),
                ttl_secs,
                node_id: Some(node_id_hex),
            },
        ])
    }
}

/// Custom RFC 8489 AuthHandler enforcing time-windowed `expiry:user_tag` usernames
/// derived via keyed BLAKE3 + per-`(src_ip, user_tag)` rate-limiting against quota exhaustion
/// without permitting unauthenticated cross-IP user lockout DoS.
struct RuneTurnAuthHandler {
    secret_key: [u8; 32],
    per_ip_user_window: Mutex<HashMap<(IpAddr, String), (Instant, usize)>>,
}

impl RuneTurnAuthHandler {
    fn new(secret_key: [u8; 32]) -> Self {
        Self {
            secret_key,
            per_ip_user_window: Mutex::new(HashMap::new()),
        }
    }

    fn verify_and_derive_password(
        &self,
        username: &str,
        src_ip: IpAddr,
    ) -> Result<String, turn::Error> {
        let (expiry_str, user_tag) = username
            .split_once(':')
            .ok_or_else(|| turn::Error::Other("malformed TURN username".into()))?;
        if user_tag.is_empty() || user_tag.len() > 64 {
            return Err(turn::Error::Other("invalid TURN user tag".into()));
        }
        let expiry_secs: u64 = expiry_str
            .parse()
            .map_err(|_| turn::Error::Other("invalid TURN username expiry".into()))?;
        let now_secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        if expiry_secs < now_secs || expiry_secs > now_secs.saturating_add(MAX_TURN_CREDENTIAL_TTL_SECS + 120) {
            return Err(turn::Error::Other(format!(
                "expired or out-of-window TURN credentials ({username})"
            )));
        }

        // Per-(src_ip, user_tag) auth burst guard: bounds allocation storms without letting an
        // unauthenticated attacker from another IP lock out a legitimate victim's `user_tag`!
        let key = (src_ip.to_canonical(), user_tag.to_string());
        if let Ok(mut map) = self.per_ip_user_window.lock() {
            let now_inst = Instant::now();
            if map.len() > 4096 {
                map.retain(|_, (ts, _)| now_inst.duration_since(*ts) < Duration::from_secs(60));
            }
            let entry = map.entry(key).or_insert((now_inst, 0));
            if now_inst.duration_since(entry.0) >= Duration::from_secs(60) {
                *entry = (now_inst, 0);
            }
            if entry.1 >= MAX_TURN_AUTH_PER_IP_USER_WINDOW {
                return Err(turn::Error::Other(
                    "per-user TURN auth rate limit exceeded".into(),
                ));
            }
            entry.1 += 1;
        }

        Ok(derive_turn_password(&self.secret_key, username))
    }
}

impl AuthHandler for RuneTurnAuthHandler {
    fn password_algorithms(&self) -> Vec<u16> {
        vec![2, 1]
    }

    fn auth_handle_algorithm(
        &self,
        username: &str,
        realm: &str,
        src_addr: SocketAddr,
        algorithm: u16,
    ) -> Result<Vec<u8>, turn::Error> {
        let password = self.verify_and_derive_password(username, src_addr.ip())?;
        generate_auth_key_algorithm(username, realm, &password, algorithm)
    }

    fn auth_handle(
        &self,
        username: &str,
        realm: &str,
        src_addr: SocketAddr,
    ) -> Result<Vec<u8>, turn::Error> {
        self.auth_handle_algorithm(username, realm, src_addr, 1)
    }
}

/// Checks whether a TURN relay socket is permitted to forward UDP packets to/from `ip`.
///
/// Anti-SSRF invariant:
/// - Always blocks unspecified, loopback (except explicit unit/integration test harness),
///   link-local (`169.254.0.0/16`, `fe80::/10`), NAT64 (`64:ff9b::/96`), multicast, broadcast,
///   documentation, reserved ranges, and the node's own `blocked_self_ip`.
/// - When `allow_private_peers == false` (public nodes), also blocks RFC1918 (`10/8`, `172.16/12`,
///   `192.168/16`), CGNAT/Tailscale (`100.64.0.0/10`), and IPv6 ULA (`fc00::/7`).
pub fn is_turn_peer_ip_allowed(
    ip: IpAddr,
    allow_private_peers: bool,
    allow_loopback: bool,
) -> bool {
    is_turn_peer_ip_allowed_full(ip, allow_private_peers, allow_loopback, None)
}

pub fn is_turn_peer_ip_allowed_full(
    ip: IpAddr,
    allow_private_peers: bool,
    allow_loopback: bool,
    blocked_self_ip: Option<IpAddr>,
) -> bool {
    let canonical = ip.to_canonical();
    if let Some(self_ip) = blocked_self_ip
        && !allow_loopback
        && canonical == self_ip.to_canonical()
    {
        return false;
    }
    match canonical {
        IpAddr::V4(v4) => {
            let [a, b, _, _] = v4.octets();
            if v4.is_unspecified()
                || v4.is_multicast()
                || v4.is_broadcast()
                || v4.is_link_local()
                || v4.is_documentation()
                || a == 0
                || a >= 240
            {
                return false;
            }
            if v4.is_loopback() {
                return allow_loopback;
            }
            let is_cgnat = a == 100 && (b & 0b1100_0000) == 64;
            if v4.is_private() || is_cgnat {
                return allow_private_peers;
            }
            true
        }
        IpAddr::V6(v6) => {
            let segs = v6.segments();
            let seg0 = segs[0];
            let seg1 = segs[1];
            let is_link_local = (seg0 & 0xffc0) == 0xfe80;
            let is_ula = (seg0 & 0xfe00) == 0xfc00;
            let is_documentation = seg0 == 0x2001 && seg1 == 0x0db8;
            // Block RFC 6052 / RFC 8215 NAT64 well-known prefixes (`64:ff9b::/96`, `64:ff9b:1::/48`)
            // which can tunnel into IPv4 private/loopback/metadata destinations!
            let is_nat64 = seg0 == 0x0064 && seg1 == 0xff9b;
            if v6.is_unspecified()
                || v6.is_multicast()
                || is_link_local
                || is_documentation
                || is_nat64
            {
                return false;
            }
            if v6.is_loopback() {
                return allow_loopback;
            }
            if is_ula {
                return allow_private_peers;
            }
            true
        }
    }
}

/// Returns `true` if `pkt` looks like an unauthenticated STUN request (RFC 5389/8489 header with
/// magic cookie `0x2112A442` and NO `MESSAGE-INTEGRITY` / `MESSAGE-INTEGRITY-SHA256` attribute).
///
/// ChannelData (`0x4000..=0x7FFF`), RFC 5766 `SendIndication` (`0x0016` — which NEVER carries
/// `MESSAGE-INTEGRITY`, generates no 401 amplification, and carries ICE checks + DTLS handshake
/// before `ChannelBind`), and authenticated TURN requests return `false`.
pub(crate) fn is_unauthenticated_stun_request(pkt: &[u8]) -> bool {
    // ChannelData frames (RFC 5766) have a 4-byte header and start with top two bits `01`
    // (`0x40..=0x7F`) — small Opus DTX / RTCP media packets can be < 20 bytes!
    if pkt.len() >= 4 && (pkt[0] & 0b1100_0000) == 0b0100_0000 {
        return false;
    }
    if pkt.len() < 20 {
        return true; // Malformed tiny non-ChannelData UDP packet -> treat as unauth
    }
    // Check RFC 5389 STUN header: top two bits `00` + magic cookie `0x2112A442`
    if (pkt[0] & 0b1100_0000) != 0 || pkt[4..8] != [0x21, 0x12, 0xA4, 0x42] {
        return true;
    }
    // RFC 5766 Send Indication (`0x0016`): never carries MESSAGE-INTEGRITY and produces no response
    // on unknown allocations; treating it as unauth STUN drops WebRTC ICE checks and DTLS packets!
    let msg_type = u16::from_be_bytes([pkt[0], pkt[1]]);
    if msg_type == 0x0016 {
        return false;
    }
    let msg_len = u16::from_be_bytes([pkt[2], pkt[3]]) as usize;
    let end = (20 + msg_len).min(pkt.len());
    let mut off = 20usize;
    while off + 4 <= end {
        let attr_type = u16::from_be_bytes([pkt[off], pkt[off + 1]]);
        let attr_len = u16::from_be_bytes([pkt[off + 2], pkt[off + 3]]) as usize;
        // 0x0008 = MESSAGE-INTEGRITY, 0x001C = MESSAGE-INTEGRITY-SHA256
        if attr_type == 0x0008 || attr_type == 0x001C {
            return false;
        }
        let padded = (attr_len + 3) & !3;
        off = off.saturating_add(4).saturating_add(padded);
    }
    true
}

/// Per-source-IP AND global unauthenticated-STUN token-bucket wrapper around the TURN UDP socket.
/// Drops unauthenticated & spoofed-IP floods BEFORE `turn::server::Server` allocates nonces or emits 5.5x 401 replies.
struct RateLimitedUdpConn {
    inner: UdpSocket,
    buckets: Mutex<HashMap<IpAddr, (f64, f64, Instant)>>,
    global_unauth: Mutex<(f64, Instant)>,
}

impl RateLimitedUdpConn {
    fn new(inner: UdpSocket) -> Self {
        Self {
            inner,
            buckets: Mutex::new(HashMap::new()),
            global_unauth: Mutex::new((UNAUTH_STUN_GLOBAL_BURST, Instant::now())),
        }
    }

    fn allow_packet(&self, ip: IpAddr, unauth_stun: bool) -> bool {
        let now = Instant::now();
        if unauth_stun
            && let Ok(mut g) = self.global_unauth.lock()
        {
            let elapsed = now.duration_since(g.1).as_secs_f64();
            g.0 = (g.0 + elapsed * UNAUTH_STUN_GLOBAL_REFILL_PER_SEC).min(UNAUTH_STUN_GLOBAL_BURST);
            g.1 = now;
            if g.0 < 1.0 {
                return false;
            }
            g.0 -= 1.0;
        }
        let Ok(mut map) = self.buckets.lock() else {
            return true;
        };
        if !map.contains_key(&ip) && map.len() >= UDP_RATE_LIMIT_MAX_IPS {
            map.retain(|_, (_, _, ts)| now.duration_since(*ts) < Duration::from_secs(60));
            if map.len() >= UDP_RATE_LIMIT_MAX_IPS
                && let Some(oldest) = map
                    .iter()
                    .min_by_key(|(_, (_, _, ts))| *ts)
                    .map(|(k, _)| *k)
            {
                map.remove(&oldest);
            }
        }
        let (tokens, unauth_tokens, last) = map
            .entry(ip)
            .or_insert((UDP_RATE_LIMIT_BURST, UNAUTH_STUN_PER_IP_BURST, now));
        let elapsed = now.duration_since(*last).as_secs_f64();
        *tokens = (*tokens + elapsed * UDP_RATE_LIMIT_REFILL_PER_SEC).min(UDP_RATE_LIMIT_BURST);
        *unauth_tokens = (*unauth_tokens + elapsed * UNAUTH_STUN_PER_IP_REFILL_PER_SEC)
            .min(UNAUTH_STUN_PER_IP_BURST);
        *last = now;
        if unauth_stun {
            if *unauth_tokens < 1.0 {
                return false;
            }
            *unauth_tokens -= 1.0;
        }
        if *tokens >= 1.0 {
            *tokens -= 1.0;
            true
        } else {
            false
        }
    }
}

#[allow(clippy::double_must_use)]
#[async_trait]
impl Conn for RateLimitedUdpConn {
    async fn connect(&self, addr: SocketAddr) -> webrtc_util::Result<()> {
        self.inner.connect(addr).await.map_err(Into::into)
    }

    async fn recv(&self, buf: &mut [u8]) -> webrtc_util::Result<usize> {
        self.inner.recv(buf).await.map_err(Into::into)
    }

    async fn recv_from(&self, buf: &mut [u8]) -> webrtc_util::Result<(usize, SocketAddr)> {
        loop {
            let (n, src) = self.inner.recv_from(buf).await?;
            let unauth = is_unauthenticated_stun_request(&buf[..n]);
            if self.allow_packet(src.ip().to_canonical(), unauth) {
                return Ok((n, src));
            }
        }
    }

    async fn send(&self, buf: &[u8]) -> webrtc_util::Result<usize> {
        self.inner.send(buf).await.map_err(Into::into)
    }

    async fn send_to(&self, buf: &[u8], target: SocketAddr) -> webrtc_util::Result<usize> {
        self.inner.send_to(buf, target).await.map_err(Into::into)
    }

    fn local_addr(&self) -> webrtc_util::Result<SocketAddr> {
        self.inner.local_addr().map_err(Into::into)
    }

    fn remote_addr(&self) -> Option<SocketAddr> {
        self.inner.peer_addr().ok()
    }

    async fn close(&self) -> webrtc_util::Result<()> {
        Ok(())
    }

    fn as_any(&self) -> &(dyn Any + Send + Sync) {
        self
    }
}

struct MonitoredStreamConn {
    inner: Arc<dyn Conn + Send + Sync>,
    eof_notify: Arc<Notify>,
    unauth_packets: AtomicUsize,
}

#[allow(clippy::double_must_use)]
#[async_trait]
impl Conn for MonitoredStreamConn {
    async fn connect(&self, addr: SocketAddr) -> webrtc_util::Result<()> {
        self.inner.connect(addr).await
    }

    async fn recv(&self, buf: &mut [u8]) -> webrtc_util::Result<usize> {
        let res = tokio::time::timeout(TURN_TCP_IDLE_TIMEOUT, self.inner.recv(buf)).await;
        match res {
            Ok(Ok(n)) => Ok(n),
            Ok(Err(e)) => {
                self.eof_notify.notify_one();
                Err(e)
            }
            Err(_) => {
                self.eof_notify.notify_one();
                Err(io::Error::new(io::ErrorKind::TimedOut, "TURN TCP connection idle").into())
            }
        }
    }

    async fn recv_from(&self, buf: &mut [u8]) -> webrtc_util::Result<(usize, SocketAddr)> {
        let res = tokio::time::timeout(TURN_TCP_IDLE_TIMEOUT, self.inner.recv_from(buf)).await;
        match res {
            Ok(Ok((n, src))) => {
                if is_unauthenticated_stun_request(&buf[..n])
                    && self.unauth_packets.fetch_add(1, Ordering::Relaxed)
                        >= TURN_TCP_MAX_UNAUTH_PACKETS
                {
                    self.eof_notify.notify_one();
                    return Err(io::Error::new(
                        io::ErrorKind::PermissionDenied,
                        "TURN TCP unauthenticated request limit exceeded",
                    )
                    .into());
                }
                Ok((n, src))
            }
            Ok(Err(e)) => {
                self.eof_notify.notify_one();
                Err(e)
            }
            Err(_) => {
                self.eof_notify.notify_one();
                Err(io::Error::new(io::ErrorKind::TimedOut, "TURN TCP connection idle").into())
            }
        }
    }

    async fn send(&self, buf: &[u8]) -> webrtc_util::Result<usize> {
        self.inner.send(buf).await
    }

    async fn send_to(&self, buf: &[u8], target: SocketAddr) -> webrtc_util::Result<usize> {
        self.inner.send_to(buf, target).await
    }

    fn local_addr(&self) -> webrtc_util::Result<SocketAddr> {
        self.inner.local_addr()
    }

    fn remote_addr(&self) -> Option<SocketAddr> {
        self.inner.remote_addr()
    }

    async fn close(&self) -> webrtc_util::Result<()> {
        self.eof_notify.notify_one();
        self.inner.close().await
    }

    fn as_any(&self) -> &(dyn Any + Send + Sync) {
        self
    }
}

struct AllocationGuard {
    counter: Arc<AtomicUsize>,
    active_relay_ports: Arc<Mutex<HashSet<u16>>>,
    relay_port: Option<u16>,
}

impl Drop for AllocationGuard {
    fn drop(&mut self) {
        if let Some(port) = self.relay_port
            && let Ok(mut ports) = self.active_relay_ports.lock()
        {
            ports.remove(&port);
        }
        self.counter.fetch_sub(1, Ordering::AcqRel);
    }
}

struct FilteredRelayConn {
    inner: Arc<dyn Conn + Send + Sync>,
    self_relay_port: u16,
    active_relay_ports: Arc<Mutex<HashSet<u16>>>,
    allow_private_peers: bool,
    allow_loopback: bool,
    blocked_self_ip: Option<IpAddr>,
    _guard: AllocationGuard,
}

impl FilteredRelayConn {
    fn check_target(&self, target: SocketAddr) -> webrtc_util::Result<()> {
        let canonical = target.ip().to_canonical();
        // Allow relay-to-relay hairpinning ONLY to another currently allocated TURN relay port
        // on this same server (`blocked_self_ip`), while still strictly blocking all host ports
        // (SSH 22, HTTP 8445, QUIC 3340, TURN 3478, unused ports) against SSRF!
        if let Some(self_ip) = self.blocked_self_ip
            && !self.allow_loopback
            && canonical == self_ip.to_canonical()
        {
            let port = target.port();
            let is_peer_relay = port != self.self_relay_port
                && self
                    .active_relay_ports
                    .lock()
                    .is_ok_and(|ports| ports.contains(&port));
            if is_peer_relay {
                return Ok(());
            }
            tracing::warn!(
                target = %target,
                self_relay_port = self.self_relay_port,
                "TURN anti-SSRF blocked self-IP non-relay target"
            );
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!("TURN relay target {target} blocked by anti-SSRF policy"),
            )
            .into());
        }

        if is_turn_peer_ip_allowed_full(
            target.ip(),
            self.allow_private_peers,
            self.allow_loopback,
            None,
        ) {
            Ok(())
        } else {
            tracing::warn!(
                target = %target,
                allow_private_peers = self.allow_private_peers,
                "TURN anti-SSRF blocked peer target"
            );
            Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!("TURN relay target {} blocked by anti-SSRF policy", target.ip()),
            )
            .into())
        }
    }
}

#[allow(clippy::double_must_use)]
#[async_trait]
impl Conn for FilteredRelayConn {
    async fn connect(&self, addr: SocketAddr) -> webrtc_util::Result<()> {
        self.check_target(addr)?;
        self.inner.connect(addr).await
    }

    async fn recv(&self, buf: &mut [u8]) -> webrtc_util::Result<usize> {
        self.inner.recv(buf).await
    }

    async fn recv_from(&self, buf: &mut [u8]) -> webrtc_util::Result<(usize, SocketAddr)> {
        loop {
            let (n, src) = self.inner.recv_from(buf).await?;
            if self.check_target(src).is_ok() {
                return Ok((n, src));
            }
        }
    }

    async fn send(&self, buf: &[u8]) -> webrtc_util::Result<usize> {
        self.inner.send(buf).await
    }

    async fn send_to(&self, buf: &[u8], target: SocketAddr) -> webrtc_util::Result<usize> {
        self.check_target(target)?;
        self.inner.send_to(buf, target).await
    }

    fn local_addr(&self) -> webrtc_util::Result<SocketAddr> {
        self.inner.local_addr()
    }

    fn remote_addr(&self) -> Option<SocketAddr> {
        self.inner.remote_addr()
    }

    async fn close(&self) -> webrtc_util::Result<()> {
        self.inner.close().await
    }

    fn as_any(&self) -> &(dyn Any + Send + Sync) {
        self
    }
}

struct SafeRelayAddressGenerator {
    inner: RelayAddressGeneratorRanges,
    active_allocations: Arc<AtomicUsize>,
    active_relay_ports: Arc<Mutex<HashSet<u16>>>,
    max_allocations: usize,
    allow_private_peers: bool,
    allow_loopback: bool,
    blocked_self_ip: Option<IpAddr>,
}

#[async_trait]
impl RelayAddressGenerator for SafeRelayAddressGenerator {
    fn validate(&self) -> Result<(), turn::Error> {
        self.inner.validate()
    }

    fn supports_family(&self, use_ipv4: bool) -> bool {
        self.inner.supports_family(use_ipv4)
    }

    async fn allocate_conn(
        &self,
        use_ipv4: bool,
        requested_port: u16,
    ) -> Result<(Arc<dyn Conn + Send + Sync>, SocketAddr), turn::Error> {
        // Atomically reserve a slot BEFORE binding a UDP socket to prevent port exhaustion races.
        let mut cur = self.active_allocations.load(Ordering::Acquire);
        loop {
            if cur >= self.max_allocations {
                return Err(turn::Error::Other(
                    "TURN allocation quota exceeded on this node".into(),
                ));
            }
            match self.active_allocations.compare_exchange_weak(
                cur,
                cur + 1,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => break,
                Err(actual) => cur = actual,
            }
        }
        let mut guard = AllocationGuard {
            counter: Arc::clone(&self.active_allocations),
            active_relay_ports: Arc::clone(&self.active_relay_ports),
            relay_port: None,
        };

        let (conn, relay_addr) = self.inner.allocate_conn(use_ipv4, requested_port).await?;
        let self_relay_port = relay_addr.port();
        if let Ok(mut ports) = self.active_relay_ports.lock() {
            ports.insert(self_relay_port);
        }
        guard.relay_port = Some(self_relay_port);

        let wrapped: Arc<dyn Conn + Send + Sync> = Arc::new(FilteredRelayConn {
            inner: conn,
            self_relay_port,
            active_relay_ports: Arc::clone(&self.active_relay_ports),
            allow_private_peers: self.allow_private_peers,
            allow_loopback: self.allow_loopback,
            blocked_self_ip: self.blocked_self_ip,
            _guard: guard,
        });
        Ok((wrapped, relay_addr))
    }
}

/// Loads or generates a dedicated 256-bit TURN HMAC secret file (`0600`, completely isolated
/// from the node's Ed25519 identity key) so 1-hour client credentials survive node restarts.
fn load_or_generate_turn_secret(path: &Path) -> [u8; 32] {
    if let Ok(bytes) = fs::read(path)
        && bytes.len() == 32
    {
        let mut key = [0u8; 32];
        key.copy_from_slice(&bytes);
        return key;
    }
    let mut key = [0u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut key);
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if fs::write(path, key).is_ok() {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
        }
    }
    key
}

/// Running embedded STUN/TURN server managed by `rune-node` (UDP + optional TCP on the same port).
pub struct EmbeddedTurnServer {
    server: Server,
    runtime: TurnRuntimeInfo,
    bound_addr: SocketAddr,
    active_allocations: Arc<AtomicUsize>,
    tcp_shutdown_tx: watch::Sender<bool>,
}

impl Drop for EmbeddedTurnServer {
    fn drop(&mut self) {
        let _ = self.tcp_shutdown_tx.send(true);
    }
}

impl EmbeddedTurnServer {
    /// Starts the embedded STUN/TURN server according to `NodeConfig`.
    ///
    /// Returns `Ok(None)` cleanly when TURN is disabled, `relay.mode == off`, or no public/routable
    /// host/IP is configured (e.g. local desktop nodes without `public_api_url`).
    pub async fn start_from_config(cfg: &NodeConfig) -> Result<Option<Self>, NodeError> {
        if !cfg.turn.enabled || matches!(cfg.relay.mode, RelayMode::Off) {
            return Ok(None);
        }

        let Some((public_host, public_ip)) = resolve_public_turn_target(cfg).await? else {
            return Ok(None);
        };

        let secret_key = load_or_generate_turn_secret(&cfg.node.data_dir.join("turn-secret.key"));
        let srv = Self::bind_internal(
            &cfg.turn.listen_udp,
            public_host,
            public_ip,
            cfg.turn.public_port,
            cfg.turn.realm.clone(),
            cfg.turn.min_port,
            cfg.turn.max_port,
            cfg.turn.max_allocations as usize,
            cfg.turn.credential_ttl_secs,
            cfg.effective_turn_allow_private_peers(),
            false,
            Some(secret_key),
        )
        .await?;

        Ok(Some(srv))
    }

    /// Starts an embedded STUN/TURN server bound to `listen_udp` (supports `"127.0.0.1:0"` for tests).
    #[allow(clippy::too_many_arguments)]
    pub async fn start_custom(
        listen_udp: &str,
        public_host: String,
        public_ip: IpAddr,
        realm: String,
        min_port: u16,
        max_port: u16,
        max_allocations: usize,
        credential_ttl_secs: u64,
        allow_private_peers: bool,
        allow_loopback: bool,
    ) -> Result<Self, NodeError> {
        Self::bind_internal(
            listen_udp,
            public_host,
            public_ip,
            None,
            realm,
            min_port,
            max_port,
            max_allocations,
            credential_ttl_secs,
            allow_private_peers,
            allow_loopback,
            None,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn bind_internal(
        listen_udp: &str,
        public_host: String,
        public_ip: IpAddr,
        public_port_override: Option<u16>,
        realm: String,
        min_port: u16,
        max_port: u16,
        max_allocations: usize,
        credential_ttl_secs: u64,
        allow_private_peers: bool,
        allow_loopback: bool,
        secret_override: Option<[u8; 32]>,
    ) -> Result<Self, NodeError> {
        let ephemeral_port = listen_udp.trim().ends_with(":0");
        let mut chosen_pair: Option<(UdpSocket, SocketAddr, Option<TcpListener>)> = None;
        let attempts = if ephemeral_port { 8 } else { 1 };
        for attempt in 0..attempts {
            let udp = UdpSocket::bind(listen_udp).await.map_err(|e| {
                NodeError::ServiceUnavailable(format!(
                    "failed to bind TURN UDP socket '{listen_udp}': {e}"
                ))
            })?;
            let bound_addr = udp.local_addr().map_err(NodeError::Io)?;
            match TcpListener::bind(bound_addr).await {
                Ok(tcp_listener) => {
                    chosen_pair = Some((udp, bound_addr, Some(tcp_listener)));
                    break;
                }
                Err(err) if ephemeral_port && attempt + 1 < attempts => {
                    tracing::debug!(
                        addr = %bound_addr,
                        error = %err,
                        "ephemeral TURN UDP port collided with existing TCP socket; retrying"
                    );
                    continue;
                }
                Err(err) => {
                    tracing::warn!(
                        addr = %bound_addr,
                        error = %err,
                        "failed to bind optional TURN-over-TCP listener; continuing with UDP TURN only"
                    );
                    chosen_pair = Some((udp, bound_addr, None));
                    break;
                }
            }
        }
        let (udp, bound_addr, tcp_listener_opt) = chosen_pair.ok_or_else(|| {
            NodeError::ServiceUnavailable(format!("failed to bind TURN socket '{listen_udp}'"))
        })?;
        let public_port = public_port_override.unwrap_or(bound_addr.port());

        let secret_key = secret_override.unwrap_or_else(|| {
            let mut k = [0u8; 32];
            rand::rngs::OsRng.fill_bytes(&mut k);
            k
        });

        let relay_bind_ip = match bound_addr.ip() {
            IpAddr::V4(v4) => v4.to_string(),
            IpAddr::V6(v6) => v6.to_string(),
        };
        let active_allocations = Arc::new(AtomicUsize::new(0));
        let active_relay_ports = Arc::new(Mutex::new(HashSet::new()));
        let canonical_pub_ip = public_ip.to_canonical();
        let blocked_self_ip = if allow_loopback {
            None
        } else {
            Some(canonical_pub_ip)
        };
        let max_alloc = max_allocations.max(1);
        let auth_handler: Arc<dyn AuthHandler + Send + Sync> =
            Arc::new(RuneTurnAuthHandler::new(secret_key));

        let relay_gen = SafeRelayAddressGenerator {
            inner: RelayAddressGeneratorRanges {
                relay_address: canonical_pub_ip,
                min_port,
                max_port,
                max_retries: 20,
                address: relay_bind_ip.clone(),
                net: Arc::new(Net::new(None)),
            },
            active_allocations: Arc::clone(&active_allocations),
            active_relay_ports: Arc::clone(&active_relay_ports),
            max_allocations: max_alloc,
            allow_private_peers,
            allow_loopback,
            blocked_self_ip,
        };

        let conn: Arc<dyn Conn + Send + Sync> = Arc::new(RateLimitedUdpConn::new(udp));
        let server = Server::new(ServerConfig {
            conn_configs: vec![ConnConfig {
                conn,
                relay_addr_generator: Box::new(relay_gen),
            }],
            realm: realm.clone(),
            auth_handler: Arc::clone(&auth_handler),
            channel_bind_timeout: Duration::from_secs(600),
            alloc_close_notify: None,
        })
        .await
        .map_err(|e| {
            NodeError::ServiceUnavailable(format!("failed to start embedded TURN server: {e}"))
        })?;

        // Start TURN-over-TCP (RFC 8656 §12.5) on the same port so clients behind strict
        // Wi-Fi / CGNAT / corporate firewalls that block UDP 3478 connect seamlessly over TCP!
        let (tcp_shutdown_tx, mut tcp_shutdown_rx) = watch::channel(false);
        let tcp_enabled = if let Some(tcp_listener) = tcp_listener_opt {
                let tcp_sem = Arc::new(Semaphore::new(max_alloc));
                let tcp_realm = realm.clone();
                let tcp_auth = Arc::clone(&auth_handler);
                let tcp_alloc_cnt = Arc::clone(&active_allocations);
                let tcp_relay_ports = Arc::clone(&active_relay_ports);
                tokio::spawn(async move {
                    loop {
                        let accepted = tokio::select! {
                            res = tcp_listener.accept() => res,
                            _ = tcp_shutdown_rx.changed() => break,
                        };
                        let Ok((tcp_stream, peer_addr)) = accepted else {
                            continue;
                        };
                        let Ok(permit) = Arc::clone(&tcp_sem).try_acquire_owned() else {
                            drop(tcp_stream);
                            continue;
                        };
                        let _ = tcp_stream.set_nodelay(true);
                        let local_addr = tcp_stream.local_addr().unwrap_or(bound_addr);
                        let eof_notify = Arc::new(Notify::new());
                        let framed: Arc<dyn Conn + Send + Sync> = Arc::new(MonitoredStreamConn {
                            inner: stream_conn(tcp_stream, local_addr, peer_addr),
                            eof_notify: Arc::clone(&eof_notify),
                            unauth_packets: AtomicUsize::new(0),
                        });
                        let conn_relay_gen = SafeRelayAddressGenerator {
                            inner: RelayAddressGeneratorRanges {
                                relay_address: canonical_pub_ip,
                                min_port,
                                max_port,
                                max_retries: 20,
                                address: relay_bind_ip.clone(),
                                net: Arc::new(Net::new(None)),
                            },
                            active_allocations: Arc::clone(&tcp_alloc_cnt),
                            active_relay_ports: Arc::clone(&tcp_relay_ports),
                            max_allocations: max_alloc,
                            allow_private_peers,
                            allow_loopback,
                            blocked_self_ip,
                        };
                        let conn_realm = tcp_realm.clone();
                        let conn_auth = Arc::clone(&tcp_auth);
                        let mut conn_shutdown = tcp_shutdown_rx.clone();
                        tokio::spawn(async move {
                            let _permit = permit;
                            let Ok(tcp_srv) = Server::new(ServerConfig {
                                conn_configs: vec![ConnConfig {
                                    conn: framed,
                                    relay_addr_generator: Box::new(conn_relay_gen),
                                }],
                                realm: conn_realm,
                                auth_handler: conn_auth,
                                channel_bind_timeout: Duration::from_secs(600),
                                alloc_close_notify: None,
                            })
                            .await
                            else {
                                return;
                            };
                            tokio::select! {
                                _ = eof_notify.notified() => {}
                                _ = conn_shutdown.changed() => {}
                            }
                            let _ = tcp_srv.close().await;
                        });
                    }
                });
                true
        } else {
            false
        };

        let runtime = TurnRuntimeInfo {
            secret_key,
            public_host,
            public_port,
            tcp_enabled,
            realm,
            credential_ttl_secs: credential_ttl_secs.clamp(60, MAX_TURN_CREDENTIAL_TTL_SECS),
        };

        Ok(Self {
            server,
            runtime,
            bound_addr,
            active_allocations,
            tcp_shutdown_tx,
        })
    }

    pub fn runtime_info(&self) -> TurnRuntimeInfo {
        self.runtime.clone()
    }

    pub fn bound_addr(&self) -> SocketAddr {
        self.bound_addr
    }

    pub fn active_allocations(&self) -> usize {
        self.active_allocations.load(Ordering::Acquire)
    }

    pub async fn close(&self) -> Result<(), NodeError> {
        let _ = self.tcp_shutdown_tx.send(true);
        self.server.close().await.map_err(|e| {
            NodeError::ServiceUnavailable(format!("failed to close embedded TURN server: {e}"))
        })
    }
}

async fn resolve_public_turn_target(
    cfg: &NodeConfig,
) -> Result<Option<(String, IpAddr)>, NodeError> {
    let host_hint = cfg
        .turn
        .public_host
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| {
            cfg.turn
                .public_ip
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        })
        .or_else(|| {
            cfg.node
                .public_api_url
                .as_deref()
                .and_then(extract_host_from_url)
        });

    let ip_hint = cfg
        .turn
        .public_ip
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| host_hint.clone());

    let Some(ip_or_host) = ip_hint else {
        return Ok(None);
    };

    let resolved_ip = if let Ok(ip) = ip_or_host.parse::<IpAddr>() {
        ip.to_canonical()
    } else {
        let mut addrs = tokio::net::lookup_host((ip_or_host.as_str(), 3478))
            .await
            .map_err(|e| {
                NodeError::Config(format!(
                    "failed to resolve TURN public host '{ip_or_host}': {e}"
                ))
            })?;
        // Prefer IPv4 for broad WebRTC NAT compatibility, falling back to first resolved address.
        let all: Vec<IpAddr> = addrs.by_ref().map(|sa| sa.ip().to_canonical()).collect();
        let Some(chosen) = all
            .iter()
            .copied()
            .find(IpAddr::is_ipv4)
            .or_else(|| all.into_iter().next())
        else {
            return Ok(None);
        };
        chosen
    };

    let advertised_host = host_hint.unwrap_or_else(|| resolved_ip.to_string());
    Ok(Some((advertised_host, resolved_ip)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::str::FromStr;

    #[test]
    fn anti_ssrf_blocks_loopback_link_local_and_private_on_public_nodes() {
        let public_ip = IpAddr::from_str("77.239.127.114").unwrap();
        let loopback_v4 = IpAddr::from_str("127.0.0.1").unwrap();
        let loopback_v6 = IpAddr::from_str("::1").unwrap();
        let mapped_loopback = IpAddr::from_str("::ffff:127.0.0.1").unwrap();
        let rfc1918 = IpAddr::from_str("192.168.1.5").unwrap();
        let tailscale = IpAddr::from_str("100.115.1.93").unwrap();
        let link_local = IpAddr::from_str("169.254.169.254").unwrap();
        let nat64 = IpAddr::from_str("64:ff9b::169.254.169.254").unwrap();

        // Public node (`allow_private_peers = false`)
        assert!(is_turn_peer_ip_allowed(public_ip, false, false));
        assert!(!is_turn_peer_ip_allowed(loopback_v4, false, false));
        assert!(!is_turn_peer_ip_allowed(loopback_v6, false, false));
        assert!(!is_turn_peer_ip_allowed(mapped_loopback, false, false));
        assert!(!is_turn_peer_ip_allowed(rfc1918, false, false));
        assert!(!is_turn_peer_ip_allowed(tailscale, false, false));
        assert!(!is_turn_peer_ip_allowed(link_local, false, false));
        assert!(!is_turn_peer_ip_allowed(nat64, false, false));

        // Self-relay to node's own public_ip MUST be blocked!
        assert!(!is_turn_peer_ip_allowed_full(
            public_ip,
            false,
            false,
            Some(public_ip),
        ));

        // Private node (`allow_private_peers = true`): LAN/Tailscale allowed, loopback, NAT64 & cloud metadata STILL blocked!
        assert!(is_turn_peer_ip_allowed(public_ip, true, false));
        assert!(is_turn_peer_ip_allowed(rfc1918, true, false));
        assert!(is_turn_peer_ip_allowed(tailscale, true, false));
        assert!(!is_turn_peer_ip_allowed(loopback_v4, true, false));
        assert!(!is_turn_peer_ip_allowed(mapped_loopback, true, false));
        assert!(!is_turn_peer_ip_allowed(link_local, true, false));
        assert!(!is_turn_peer_ip_allowed(nat64, true, false));
    }

    #[test]
    fn turn_unauth_stun_detection_and_cross_ip_lockout_isolation() {
        // 1. Bare 20-byte STUN Allocate without MESSAGE-INTEGRITY is flagged as unauthenticated!
        let mut unauth_allocate = vec![0x00, 0x03, 0x00, 0x00, 0x21, 0x12, 0xA4, 0x42];
        unauth_allocate.extend_from_slice(&[0u8; 12]);
        assert!(is_unauthenticated_stun_request(&unauth_allocate));

        // 2. STUN Allocate WITH MESSAGE-INTEGRITY (0x0008, 20 bytes) is authenticated!
        let mut auth_allocate = vec![0x00, 0x03, 0x00, 0x18, 0x21, 0x12, 0xA4, 0x42];
        auth_allocate.extend_from_slice(&[0u8; 12]);
        auth_allocate.extend_from_slice(&[0x00, 0x08, 0x00, 0x14]);
        auth_allocate.extend_from_slice(&[0xAB; 20]);
        assert!(!is_unauthenticated_stun_request(&auth_allocate));

        // 3. TURN ChannelData (`0x4000`) and RFC 5766 SendIndication (`0x0016`) are active
        //    media / ICE connectivity packets (NEVER throttled as unauth STUN)!
        let channel_data = vec![0x40, 0x00, 0x00, 0x20, 0x01, 0x02, 0x03, 0x04];
        assert!(!is_unauthenticated_stun_request(&channel_data));
        let mut send_indication = vec![0x00, 0x16, 0x00, 0x00, 0x21, 0x12, 0xA4, 0x42];
        send_indication.extend_from_slice(&[0u8; 12]);
        assert!(!is_unauthenticated_stun_request(&send_indication));

        // 4. Far-future expiry is rejected AND attacker IP flooding a victim's `user_tag`
        //    CANNOT lock out the legitimate victim from a different IP!
        let handler = RuneTurnAuthHandler::new([0x55; 32]);
        let now_secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let attacker_ip = IpAddr::from_str("203.0.113.10").unwrap();
        let victim_ip = IpAddr::from_str("198.51.100.20").unwrap();
        let far_future_user = format!("{}:victimtag", now_secs + 999_999);
        assert!(
            handler
                .verify_and_derive_password(&far_future_user, attacker_ip)
                .is_err()
        );
        let valid_user = format!("{}:victimtag", now_secs + 600);
        for _ in 0..MAX_TURN_AUTH_PER_IP_USER_WINDOW {
            assert!(
                handler
                    .verify_and_derive_password(&valid_user, attacker_ip)
                    .is_ok()
            );
        }
        // Attacker IP is now rate-limited...
        assert!(
            handler
                .verify_and_derive_password(&valid_user, attacker_ip)
                .is_err()
        );
        // ...while Victim from their own IP is STILL completely unaffected!
        assert!(
            handler
                .verify_and_derive_password(&valid_user, victim_ip)
                .is_ok()
        );
    }

    #[tokio::test]
    async fn filtered_relay_allows_active_peer_hairpin_and_blocks_host_ssrf() {
        let self_ip = IpAddr::from_str("77.239.127.114").unwrap();
        let active_ports = Arc::new(Mutex::new(HashSet::from([49154u16, 49155u16])));
        let counter = Arc::new(AtomicUsize::new(1));
        let dummy_sock = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let conn = FilteredRelayConn {
            inner: Arc::new(RateLimitedUdpConn::new(dummy_sock)),
            self_relay_port: 49154,
            active_relay_ports: Arc::clone(&active_ports),
            allow_private_peers: false,
            allow_loopback: false,
            blocked_self_ip: Some(self_ip),
            _guard: AllocationGuard {
                counter: Arc::clone(&counter),
                active_relay_ports: Arc::clone(&active_ports),
                relay_port: Some(49154),
            },
        };

        // Hairpin to another active relay port on the same server MUST succeed!
        assert!(conn.check_target(SocketAddr::new(self_ip, 49155)).is_ok());
        // Public external peer MUST succeed!
        assert!(
            conn.check_target(SocketAddr::new(
                IpAddr::from_str("93.184.216.34").unwrap(),
                50000
            ))
            .is_ok()
        );

        // Self-loop to own relay port, host services, and unallocated ports MUST be blocked!
        assert!(conn.check_target(SocketAddr::new(self_ip, 49154)).is_err());
        assert!(conn.check_target(SocketAddr::new(self_ip, 8445)).is_err());
        assert!(conn.check_target(SocketAddr::new(self_ip, 3478)).is_err());
        assert!(conn.check_target(SocketAddr::new(self_ip, 22)).is_err());
        assert!(conn.check_target(SocketAddr::new(self_ip, 49999)).is_err());

        // Loopback, RFC1918, cloud metadata, and NAT64 MUST remain blocked!
        assert!(
            conn.check_target(SocketAddr::new(
                IpAddr::from_str("127.0.0.1").unwrap(),
                8445
            ))
            .is_err()
        );
        assert!(
            conn.check_target(SocketAddr::new(
                IpAddr::from_str("192.168.1.1").unwrap(),
                5000
            ))
            .is_err()
        );
        assert!(
            conn.check_target(SocketAddr::new(
                IpAddr::from_str("169.254.169.254").unwrap(),
                80
            ))
            .is_err()
        );
        assert!(
            conn.check_target(SocketAddr::new(
                IpAddr::from_str("64:ff9b::169.254.169.254").unwrap(),
                80
            ))
            .is_err()
        );

        // Once peer's relay port is released, hairpinning to that port is blocked again!
        active_ports.lock().unwrap().remove(&49155);
        assert!(conn.check_target(SocketAddr::new(self_ip, 49155)).is_err());
    }

    #[test]
    fn turn_secret_persists_across_restarts_with_owner_only_permissions() {
        let dir = tempfile::TempDir::new().unwrap();
        let path = dir.path().join("turn-secret.key");
        let k1 = load_or_generate_turn_secret(&path);
        assert_ne!(k1, [0u8; 32]);
        let k2 = load_or_generate_turn_secret(&path);
        assert_eq!(k1, k2);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
    }
}
