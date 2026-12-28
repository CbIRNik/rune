//! Embedded pure-Rust RFC 5389 / 5766 / 8489 STUN + TURN media relay server for `rune-node`.
//!
//! Eliminates external `coturn` deployment: any `rune-node` with a reachable public/Tailscale IP
//! automatically serves:
//! - STUN `Binding` requests on `turn.listen_udp` (default `0.0.0.0:3478`)
//! - Ephemeral HMAC-authenticated TURN UDP media relay allocations (`turn:<host>:<port>?transport=udp`)
//! - Strict anti-SSRF destination peer IP filtering (loopback, link-local, multicast, and—on public
//!   nodes—RFC1918 / CGNAT / ULA ranges are blocked at the relay socket layer)
//! - Bounded concurrent allocation quota (`turn.max_allocations`) preventing port exhaustion.

use std::{
    any::Any,
    io,
    net::{IpAddr, SocketAddr},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use async_trait::async_trait;
use rand::RngCore;
use rune_proto::IceServerCredential;
use tokio::net::UdpSocket;
use turn::{
    auth::{LongTermAuthHandler, generate_long_term_credentials},
    relay::{RelayAddressGenerator, relay_range::RelayAddressGeneratorRanges},
    server::{Server, config::{ConnConfig, ServerConfig}},
};
use webrtc_util::{Conn, vnet::net::Net};

use crate::{
    config::{NodeConfig, RelayMode, extract_host_from_url},
    error::NodeError,
};

/// Runtime metadata kept inside `NodeService` to mint short-lived HMAC TURN credentials
/// for authenticated `/v1/voice/ice` callers.
#[derive(Clone, Debug)]
pub struct TurnRuntimeInfo {
    shared_secret: String,
    pub public_host: String,
    pub public_port: u16,
    pub realm: String,
    pub credential_ttl_secs: u64,
}

impl TurnRuntimeInfo {
    /// Generates fresh time-limited RFC 5389/5766/8489 STUN + TURN `IceServerCredential` entries.
    pub fn issue_ice_servers(
        &self,
        node_id_hex: String,
    ) -> Result<Vec<IceServerCredential>, NodeError> {
        let ttl = Duration::from_secs(self.credential_ttl_secs.max(60));
        let (username, credential) = generate_long_term_credentials(&self.shared_secret, ttl)
            .map_err(|e| {
                NodeError::ServiceUnavailable(format!("failed to mint TURN credentials: {e}"))
            })?;

        let host_fmt = if self.public_host.contains(':') {
            format!("[{}]", self.public_host)
        } else {
            self.public_host.clone()
        };

        Ok(vec![
            IceServerCredential {
                urls: vec![format!("stun:{host_fmt}:{}", self.public_port)],
                username: None,
                credential: None,
                ttl_secs: 0,
                node_id: Some(node_id_hex.clone()),
            },
            IceServerCredential {
                urls: vec![format!(
                    "turn:{host_fmt}:{}?transport=udp",
                    self.public_port
                )],
                username: Some(username),
                credential: Some(credential),
                ttl_secs: self.credential_ttl_secs.max(60),
                node_id: Some(node_id_hex),
            },
        ])
    }
}

/// Checks whether a TURN relay socket is permitted to forward UDP packets to `ip`.
///
/// Anti-SSRF invariant:
/// - Always blocks unspecified, loopback (except explicit unit/integration test harness),
///   link-local (`169.254.0.0/16`, `fe80::/10`), multicast, broadcast, documentation, and reserved ranges.
/// - When `allow_private_peers == false` (public nodes), also blocks RFC1918 (`10/8`, `172.16/12`,
///   `192.168/16`), CGNAT/Tailscale (`100.64.0.0/10`), and IPv6 ULA (`fc00::/7`) so nobody can pivot
///   into the VPS's internal or Tailscale services through TURN.
pub fn is_turn_peer_ip_allowed(
    ip: IpAddr,
    allow_private_peers: bool,
    allow_loopback: bool,
) -> bool {
    match ip.to_canonical() {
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
            let seg0 = v6.segments()[0];
            let seg1 = v6.segments()[1];
            let is_link_local = (seg0 & 0xffc0) == 0xfe80;
            let is_ula = (seg0 & 0xfe00) == 0xfc00;
            let is_documentation = seg0 == 0x2001 && seg1 == 0x0db8;
            if v6.is_unspecified() || v6.is_multicast() || is_link_local || is_documentation {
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

struct AllocationGuard {
    counter: Arc<AtomicUsize>,
}

impl Drop for AllocationGuard {
    fn drop(&mut self) {
        self.counter.fetch_sub(1, Ordering::AcqRel);
    }
}

struct FilteredRelayConn {
    inner: Arc<dyn Conn + Send + Sync>,
    allow_private_peers: bool,
    allow_loopback: bool,
    _guard: AllocationGuard,
}

impl FilteredRelayConn {
    fn check_target(&self, target: SocketAddr) -> webrtc_util::Result<()> {
        if is_turn_peer_ip_allowed(target.ip(), self.allow_private_peers, self.allow_loopback) {
            Ok(())
        } else {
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
        self.inner.recv_from(buf).await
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
    max_allocations: usize,
    allow_private_peers: bool,
    allow_loopback: bool,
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
        let guard = AllocationGuard {
            counter: Arc::clone(&self.active_allocations),
        };

        let (conn, relay_addr) = self.inner.allocate_conn(use_ipv4, requested_port).await?;
        let wrapped: Arc<dyn Conn + Send + Sync> = Arc::new(FilteredRelayConn {
            inner: conn,
            allow_private_peers: self.allow_private_peers,
            allow_loopback: self.allow_loopback,
            _guard: guard,
        });
        Ok((wrapped, relay_addr))
    }
}

/// Running embedded STUN/TURN server managed by `rune-node`.
pub struct EmbeddedTurnServer {
    server: Server,
    runtime: TurnRuntimeInfo,
    bound_addr: SocketAddr,
    active_allocations: Arc<AtomicUsize>,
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
    ) -> Result<Self, NodeError> {
        let udp = UdpSocket::bind(listen_udp).await.map_err(|e| {
            NodeError::ServiceUnavailable(format!(
                "failed to bind TURN UDP socket '{listen_udp}': {e}"
            ))
        })?;
        let bound_addr = udp.local_addr().map_err(NodeError::Io)?;
        let public_port = public_port_override.unwrap_or(bound_addr.port());

        // Ephemeral 256-bit shared secret regenerated per process boot (never reuses Ed25519 node key).
        let mut secret_bytes = [0u8; 32];
        rand::rngs::OsRng.fill_bytes(&mut secret_bytes);
        let shared_secret = hex::encode(secret_bytes);

        let relay_bind_ip = match bound_addr.ip() {
            IpAddr::V4(v4) => v4.to_string(),
            IpAddr::V6(v6) => v6.to_string(),
        };
        let active_allocations = Arc::new(AtomicUsize::new(0));
        let relay_gen = SafeRelayAddressGenerator {
            inner: RelayAddressGeneratorRanges {
                relay_address: public_ip.to_canonical(),
                min_port,
                max_port,
                max_retries: 20,
                address: relay_bind_ip,
                net: Arc::new(Net::new(None)),
            },
            active_allocations: Arc::clone(&active_allocations),
            max_allocations: max_allocations.max(1),
            allow_private_peers,
            allow_loopback,
        };

        let conn: Arc<dyn Conn + Send + Sync> = Arc::new(udp);
        let server = Server::new(ServerConfig {
            conn_configs: vec![ConnConfig {
                conn,
                relay_addr_generator: Box::new(relay_gen),
            }],
            realm: realm.clone(),
            auth_handler: Arc::new(LongTermAuthHandler::new(shared_secret.clone())),
            channel_bind_timeout: Duration::from_secs(600),
            alloc_close_notify: None,
        })
        .await
        .map_err(|e| {
            NodeError::ServiceUnavailable(format!("failed to start embedded TURN server: {e}"))
        })?;

        let runtime = TurnRuntimeInfo {
            shared_secret,
            public_host,
            public_port,
            realm,
            credential_ttl_secs,
        };

        Ok(Self {
            server,
            runtime,
            bound_addr,
            active_allocations,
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

        // Public node (`allow_private_peers = false`)
        assert!(is_turn_peer_ip_allowed(public_ip, false, false));
        assert!(!is_turn_peer_ip_allowed(loopback_v4, false, false));
        assert!(!is_turn_peer_ip_allowed(loopback_v6, false, false));
        assert!(!is_turn_peer_ip_allowed(mapped_loopback, false, false));
        assert!(!is_turn_peer_ip_allowed(rfc1918, false, false));
        assert!(!is_turn_peer_ip_allowed(tailscale, false, false));
        assert!(!is_turn_peer_ip_allowed(link_local, false, false));

        // Private node (`allow_private_peers = true`): LAN/Tailscale allowed, loopback & cloud metadata STILL blocked!
        assert!(is_turn_peer_ip_allowed(public_ip, true, false));
        assert!(is_turn_peer_ip_allowed(rfc1918, true, false));
        assert!(is_turn_peer_ip_allowed(tailscale, true, false));
        assert!(!is_turn_peer_ip_allowed(loopback_v4, true, false));
        assert!(!is_turn_peer_ip_allowed(mapped_loopback, true, false));
        assert!(!is_turn_peer_ip_allowed(link_local, true, false));
    }
}
