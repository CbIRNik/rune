use std::{
    collections::HashMap,
    sync::{Arc, Mutex as StdMutex},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use async_trait::async_trait;
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use reqwest::{Client, StatusCode, header::HeaderMap, redirect};
use rune_core::{CoreError, keys::IdentityKeyPair, traits::Transport};
use rune_proto::{
    AccountTombstone, BlobId, CallSignalPacket, Envelope, EnvelopeDelete, ExploreGuildEntry,
    GuildConfig, GuildId, Hash32, IceServerCredential, KnockRequest, MessageId, NodeAccessTicket,
    NodeEndpoint, NodeId, ProfileVaultBlob, PublicKeyBytes, RuneId, UserProfileCard, VoiceState,
};
use serde::{Deserialize, Serialize};

use crate::error::DaemonError;

const DOMAIN_NODE_AUTH: &[u8] = b"rune:v1:node-auth:";
const DOMAIN_NODE_AUTH_V2: &[u8] = b"rune:v2:node-auth:";
const HEADER_PUBKEY: &str = "x-rune-pubkey";
const HEADER_TIMESTAMP: &str = "x-rune-timestamp";
const HEADER_SIGNATURE: &str = "x-rune-signature";
const HEADER_NONCE: &str = "x-rune-nonce";
const HEADER_SIGNATURE_V2: &str = "x-rune-signature-v2";
const HEADER_ACCESS_TICKET: &str = "x-rune-access-ticket";
const HEADER_DEVICE_ID: &str = "x-rune-device-id";
const MAX_DOWNLOAD_BLOB_BYTES: usize = 256 * 1024 * 1024; // 256 MiB OOM guard
const MAX_BACKOFF_ENTRIES: usize = 512;

/// Subset of `GET /v1/info` returned by a `rune-node`.
#[derive(Clone, Debug, Deserialize)]
pub struct RemoteNodeInfo {
    #[serde(default)]
    pub node_id: Option<NodeId>,
    pub max_stored_blob_bytes: u64,
    pub max_inline_event_kb: u32,
    pub allow_public_vaults: bool,
    pub accepting_new_guilds: bool,
    #[serde(default)]
    pub relay_mode: String,
    #[serde(default)]
    pub storage_mode: String,
    #[serde(default)]
    pub current_guilds: u32,
    #[serde(default)]
    pub max_guilds: u32,
    #[serde(default)]
    pub mirror_releases: bool,
    #[serde(default)]
    pub turn_enabled: bool,
    #[serde(default)]
    pub turn_port: Option<u16>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct RemoteEphemeralRelayPacket {
    pub sender: RuneId,
    pub payload: Vec<u8>,
    pub created_at: i64,
}

#[derive(Clone, Debug, Deserialize)]
pub struct RemoteMailboxItem {
    pub seq: u64,
    pub msg_id: MessageId,
    pub sender_pubkey: RuneId,
    pub ciphertext: Vec<u8>,
    pub created_at: i64,
}

#[derive(Deserialize)]
struct ErrorPayload {
    #[serde(default)]
    error: String,
    tombstone: Option<AccountTombstone>,
}

#[derive(Serialize, Deserialize)]
struct GroupInfoDto {
    epoch: u64,
    raw_group_info: Vec<u8>,
}

#[derive(Deserialize)]
struct ClaimKeyPackageDto {
    raw_key_package: Vec<u8>,
}

#[derive(Clone, Copy, Debug)]
struct NodeBackoffState {
    failures: u32,
    until: Instant,
}

/// Signed HTTP/2-capable client for talking to any `rune-node` (`api_url`).
#[derive(Clone)]
pub struct NodeHttpClient {
    http: Client,
    /// Shared per-`base_url` exponential circuit breaker (`2s -> 4s -> 8s -> 15s -> 30s`)
    /// so an offline/blackholed node does not stall background sync loops.
    unreachable_until: Arc<StdMutex<HashMap<String, NodeBackoffState>>>,
}

impl Default for NodeHttpClient {
    fn default() -> Self {
        Self::new()
    }
}

impl NodeHttpClient {
    pub fn new() -> Self {
        let http = Client::builder()
            .connect_timeout(Duration::from_millis(1500))
            .timeout(Duration::from_secs(6))
            .pool_max_idle_per_host(8)
            .tcp_keepalive(Duration::from_secs(30))
            .tcp_nodelay(true)
            .http2_keep_alive_interval(Duration::from_secs(30))
            .http2_keep_alive_while_idle(true)
            // Signed node API requests must NEVER silently follow HTTP redirects (prevents SSRF / credential forwarding).
            .redirect(redirect::Policy::none())
            .build()
            .expect("reqwest client build");
        Self {
            http,
            unreachable_until: Arc::new(StdMutex::new(HashMap::new())),
        }
    }

    pub fn reset_backoff_all(&self) {
        if let Ok(mut map) = self.unreachable_until.lock() {
            map.clear();
        }
    }

    /// Returns `true` if `node`'s base URL is currently in exponential cooldown after a recent
    /// connect failure or timeout (lets hot-path callers skip dead/blackholed IPs in 0 ms).
    pub fn is_in_backoff(&self, node: &NodeEndpoint) -> bool {
        let Ok(base) = Self::base_url(node) else {
            return true;
        };
        let now = Instant::now();
        self.unreachable_until
            .lock()
            .ok()
            .and_then(|map| map.get(&base).copied())
            .is_some_and(|st| now < st.until)
    }

    /// Records an external caller timeout (`tokio::time::timeout`) against `node` so an
    /// unreachable IP (e.g. a private Tailnet node when VPN is off) immediately enters cooldown.
    pub fn note_timeout_for_node(&self, node: &NodeEndpoint) {
        let Ok(base) = Self::base_url(node) else {
            return;
        };
        self.record_failure(&base);
    }

    fn record_failure(&self, base: &str) {
        if let Ok(mut map) = self.unreachable_until.lock() {
            if map.len() >= MAX_BACKOFF_ENTRIES && !map.contains_key(base) {
                let now = Instant::now();
                map.retain(|_, s| s.until > now);
                if map.len() >= MAX_BACKOFF_ENTRIES
                    && let Some(evict) = map.keys().next().cloned()
                {
                    map.remove(&evict);
                }
            }
            let prev_failures = map.get(base).map(|s| s.failures).unwrap_or(0);
            let failures = prev_failures.saturating_add(1);
            let secs = match failures {
                1 => 2,
                2 => 4,
                3 => 8,
                4 => 15,
                _ => 30,
            };
            map.insert(
                base.to_string(),
                NodeBackoffState {
                    failures,
                    until: Instant::now() + Duration::from_secs(secs),
                },
            );
        }
    }

    fn check_backoff(&self, base: &str) -> Result<(), DaemonError> {
        let now = Instant::now();
        // Keep failure count so the next immediate failure continues escalating; cleared on success.
        if let Ok(map) = self.unreachable_until.lock()
            && let Some(&st) = map.get(base)
            && now < st.until
        {
            return Err(DaemonError::Network(
                "node temporarily unreachable (cooldown)".into(),
            ));
        }
        Ok(())
    }

    fn note_reachable(&self, base: &str) {
        if let Ok(mut map) = self.unreachable_until.lock() {
            map.remove(base);
        }
    }

    fn note_transport_err(&self, base: &str, err: &reqwest::Error) -> DaemonError {
        if err.is_connect() || err.is_timeout() {
            self.record_failure(base);
        }
        DaemonError::Network(err.to_string())
    }

    fn base_url(node: &NodeEndpoint) -> Result<String, DaemonError> {
        let raw = node
            .api_url
            .as_deref()
            .ok_or_else(|| DaemonError::Network("node endpoint has no api_url".into()))?;
        Ok(raw.trim_end_matches('/').to_string())
    }

    fn signed_headers(
        identity: &IdentityKeyPair,
        method: &str,
        path: &str,
        body: &[u8],
        ticket: Option<&NodeAccessTicket>,
    ) -> Result<HeaderMap, DaemonError> {
        Self::signed_headers_with_query(identity, method, path, path, body, ticket, true)
    }

    fn signed_headers_with_query(
        identity: &IdentityKeyPair,
        method: &str,
        path_v1: &str,
        path_and_query_v2: &str,
        body: &[u8],
        ticket: Option<&NodeAccessTicket>,
        include_v2_nonce: bool,
    ) -> Result<HeaderMap, DaemonError> {
        let ts = unix_now();
        let body_hash = Hash32::blake3(body);
        let mut msg = Vec::with_capacity(DOMAIN_NODE_AUTH.len() + method.len() + path_v1.len() + 44);
        msg.extend_from_slice(DOMAIN_NODE_AUTH);
        msg.extend_from_slice(method.as_bytes());
        msg.push(b'\n');
        msg.extend_from_slice(path_v1.as_bytes());
        msg.push(b'\n');
        msg.extend_from_slice(&ts.to_le_bytes());
        msg.push(b'\n');
        msg.extend_from_slice(body_hash.as_bytes());

        let sig = identity.sign(&msg);
        let mut map = HeaderMap::new();
        map.insert(
            HEADER_PUBKEY,
            identity
                .public_key()
                .to_hex()
                .parse()
                .map_err(|_| DaemonError::InvalidState("header encode".into()))?,
        );
        map.insert(
            HEADER_TIMESTAMP,
            ts.to_string()
                .parse()
                .map_err(|_| DaemonError::InvalidState("header encode".into()))?,
        );
        map.insert(
            HEADER_SIGNATURE,
            sig.to_hex()
                .parse()
                .map_err(|_| DaemonError::InvalidState("header encode".into()))?,
        );
        // Attach v2 query-bound anti-replay signature alongside v1 for zero-downtime rolling compatibility.
        if include_v2_nonce {
            let nonce = uuid::Uuid::new_v4().simple().to_string();
            let mut msg_v2 = Vec::with_capacity(
                DOMAIN_NODE_AUTH_V2.len() + method.len() + path_and_query_v2.len() + nonce.len() + 48,
            );
            msg_v2.extend_from_slice(DOMAIN_NODE_AUTH_V2);
            msg_v2.extend_from_slice(method.as_bytes());
            msg_v2.push(b'\n');
            msg_v2.extend_from_slice(path_and_query_v2.as_bytes());
            msg_v2.push(b'\n');
            msg_v2.extend_from_slice(&ts.to_le_bytes());
            msg_v2.push(b'\n');
            msg_v2.extend_from_slice(nonce.as_bytes());
            msg_v2.push(b'\n');
            msg_v2.extend_from_slice(body_hash.as_bytes());
            let sig_v2 = identity.sign(&msg_v2);
            map.insert(
                HEADER_NONCE,
                nonce
                    .parse()
                    .map_err(|_| DaemonError::InvalidState("nonce header encode".into()))?,
            );
            map.insert(
                HEADER_SIGNATURE_V2,
                sig_v2
                    .to_hex()
                    .parse()
                    .map_err(|_| DaemonError::InvalidState("v2 sig header encode".into()))?,
            );
        }
        if let Some(t) = ticket {
            let raw = postcard::to_allocvec(t)
                .map_err(|e| DaemonError::Proto(rune_proto::ProtoError::Serialization(e.to_string())))?;
            map.insert(
                HEADER_ACCESS_TICKET,
                URL_SAFE_NO_PAD
                    .encode(raw)
                    .parse()
                    .map_err(|_| DaemonError::InvalidState("ticket header encode".into()))?,
            );
        }
        Ok(map)
    }

    async fn check_status(resp: reqwest::Response) -> Result<reqwest::Response, DaemonError> {
        let status = resp.status();
        if status.is_success() {
            return Ok(resp);
        }
        let body = resp.bytes().await.unwrap_or_default();
        if status == StatusCode::GONE {
            let parsed = serde_json::from_slice::<ErrorPayload>(&body).ok();
            let ts = parsed.and_then(|p| p.tombstone).map(Box::new);
            return Err(DaemonError::RemoteAccountDeleted(ts));
        }
        let message = serde_json::from_slice::<ErrorPayload>(&body)
            .map(|p| p.error)
            .unwrap_or_else(|_| String::from_utf8_lossy(&body).into_owned());
        Err(DaemonError::RemoteNode {
            status: status.as_u16(),
            message,
        })
    }

    pub async fn get_info(&self, node: &NodeEndpoint) -> Result<RemoteNodeInfo, DaemonError> {
        let base = Self::base_url(node)?;
        self.get_info_by_url(&base).await
    }

    pub async fn get_info_by_url(&self, base_url: &str) -> Result<RemoteNodeInfo, DaemonError> {
        let base = base_url.trim_end_matches('/');
        let url = format!("{base}/v1/info");
        let resp = self
            .http
            .get(&url)
            .send()
            .await
            .map_err(|e| self.note_transport_err(base, &e))?;
        self.note_reachable(base);
        let resp = Self::check_status(resp).await?;
        resp.json()
            .await
            .map_err(|e| DaemonError::Network(e.to_string()))
    }

    pub async fn push_ephemeral_relay(
        &self,
        node: &NodeEndpoint,
        identity: &IdentityKeyPair,
        recipient: &RuneId,
        payload: Vec<u8>,
        require_online: bool,
        ticket: Option<&NodeAccessTicket>,
    ) -> Result<(), DaemonError> {
        let base = Self::base_url(node)?;
        self.check_backoff(&base)?;
        let path = format!("/v1/relay/{}", recipient.to_hex());
        let body = serde_json::to_vec(&serde_json::json!({
            "payload": payload,
            "require_online": require_online,
        }))
        .map_err(|e| DaemonError::InvalidState(e.to_string()))?;
        let headers = Self::signed_headers(identity, "POST", &path, &body, ticket)?;
        let resp = self
            .http
            .post(format!("{base}{path}"))
            .headers(headers)
            .body(body)
            .send()
            .await
            .map_err(|e| self.note_transport_err(&base, &e))?;
        self.note_reachable(&base);
        let _ = Self::check_status(resp).await?;
        Ok(())
    }

    pub async fn poll_ephemeral_relay(
        &self,
        node: &NodeEndpoint,
        identity: &IdentityKeyPair,
        recipient: &RuneId,
    ) -> Result<Vec<RemoteEphemeralRelayPacket>, DaemonError> {
        self.poll_ephemeral_relay_with_presence(node, identity, recipient, true)
            .await
    }

    pub async fn poll_ephemeral_relay_with_presence(
        &self,
        node: &NodeEndpoint,
        identity: &IdentityKeyPair,
        recipient: &RuneId,
        announce_self: bool,
    ) -> Result<Vec<RemoteEphemeralRelayPacket>, DaemonError> {
        self.poll_ephemeral_relay_with_device(node, identity, recipient, None, announce_self)
            .await
    }

    pub async fn poll_ephemeral_relay_with_device(
        &self,
        node: &NodeEndpoint,
        identity: &IdentityKeyPair,
        recipient: &RuneId,
        device_id: Option<&str>,
        announce_self: bool,
    ) -> Result<Vec<RemoteEphemeralRelayPacket>, DaemonError> {
        let base = Self::base_url(node)?;
        self.check_backoff(&base)?;
        let path = format!("/v1/relay/{}/poll", recipient.to_hex());
        let mut headers = Self::signed_headers(identity, "GET", &path, &[], None)?;
        if !announce_self {
            headers.insert("x-rune-presence", "invisible".parse().unwrap());
        }
        if let Some(did) = device_id
            && let Ok(val) = did.parse()
        {
            headers.insert(HEADER_DEVICE_ID, val);
        }
        let resp = self
            .http
            .get(format!("{base}{path}"))
            .headers(headers)
            .send()
            .await
            .map_err(|e| self.note_transport_err(&base, &e))?;
        self.note_reachable(&base);
        let resp = Self::check_status(resp).await?;
        resp.json()
            .await
            .map_err(|e| DaemonError::Network(e.to_string()))
    }

    pub fn prepare_presence_query(
        identity: &IdentityKeyPair,
        peers: &[RuneId],
        announce_self: bool,
    ) -> Result<(HeaderMap, Vec<u8>), DaemonError> {
        Self::prepare_presence_query_with_device(identity, None, peers, announce_self)
    }

    pub fn prepare_presence_query_with_device(
        identity: &IdentityKeyPair,
        device_id: Option<&str>,
        peers: &[RuneId],
        announce_self: bool,
    ) -> Result<(HeaderMap, Vec<u8>), DaemonError> {
        let path = "/v1/presence/query";
        let body = serde_json::to_vec(&serde_json::json!({
            "rune_ids": peers,
            "announce_self": announce_self
        }))
        .map_err(|e| DaemonError::InvalidState(e.to_string()))?;
        let mut headers = Self::signed_headers(identity, "POST", path, &body, None)?;
        if let Some(did) = device_id
            && let Ok(val) = did.parse()
        {
            headers.insert(HEADER_DEVICE_ID, val);
        }
        Ok((headers, body))
    }

    pub async fn query_presence_presigned(
        &self,
        node: &NodeEndpoint,
        headers: HeaderMap,
        body: Vec<u8>,
    ) -> Result<Vec<RuneId>, DaemonError> {
        #[derive(Deserialize)]
        struct Resp {
            online: Vec<RuneId>,
        }
        let base = Self::base_url(node)?;
        self.check_backoff(&base)?;
        let resp = self
            .http
            .post(format!("{base}/v1/presence/query"))
            .timeout(std::time::Duration::from_secs(3))
            .headers(headers)
            .header("content-type", "application/json")
            .body(body)
            .send()
            .await
            .map_err(|e| self.note_transport_err(&base, &e))?;
        self.note_reachable(&base);
        if matches!(
            resp.status(),
            StatusCode::NOT_FOUND | StatusCode::METHOD_NOT_ALLOWED | StatusCode::NOT_IMPLEMENTED
        ) {
            return Ok(Vec::new());
        }
        let resp = Self::check_status(resp).await?;
        let parsed: Resp = resp
            .json()
            .await
            .map_err(|e| DaemonError::Network(e.to_string()))?;
        Ok(parsed.online)
    }

    pub fn prepare_clear_presence(
        identity: &IdentityKeyPair,
        recipient: &RuneId,
    ) -> Result<(String, HeaderMap), DaemonError> {
        Self::prepare_clear_presence_with_device(identity, recipient, None)
    }

    pub fn prepare_clear_presence_with_device(
        identity: &IdentityKeyPair,
        recipient: &RuneId,
        device_id: Option<&str>,
    ) -> Result<(String, HeaderMap), DaemonError> {
        let path = format!("/v1/relay/{}/presence", recipient.to_hex());
        let mut headers = Self::signed_headers(identity, "DELETE", &path, &[], None)?;
        if let Some(did) = device_id
            && let Ok(val) = did.parse()
        {
            headers.insert(HEADER_DEVICE_ID, val);
        }
        Ok((path, headers))
    }

    pub async fn clear_presence_presigned(
        &self,
        node: &NodeEndpoint,
        path: &str,
        headers: HeaderMap,
    ) -> Result<(), DaemonError> {
        let base = Self::base_url(node)?;
        let _ = self
            .http
            .delete(format!("{base}{path}"))
            .timeout(std::time::Duration::from_millis(1200))
            .headers(headers)
            .send()
            .await;
        Ok(())
    }

    pub async fn submit_guild_config(
        &self,
        node: &NodeEndpoint,
        config: &GuildConfig,
        ticket: Option<&NodeAccessTicket>,
    ) -> Result<GuildConfig, DaemonError> {
        let base = Self::base_url(node)?;
        let path = format!("/v1/guilds/{}/config", config.guild_id.0.to_hex());
        let mut req = self.http.put(format!("{base}{path}")).json(config);
        if let Some(t) = ticket {
            let raw = postcard::to_allocvec(t)
                .map_err(|e| DaemonError::Proto(rune_proto::ProtoError::Serialization(e.to_string())))?;
            req = req.header(HEADER_ACCESS_TICKET, URL_SAFE_NO_PAD.encode(raw));
        }
        let resp = req
            .send()
            .await
            .map_err(|e| DaemonError::Network(e.to_string()))?;
        let resp = Self::check_status(resp).await?;
        resp.json()
            .await
            .map_err(|e| DaemonError::Network(e.to_string()))
    }

    pub async fn get_guild_config(
        &self,
        node: &NodeEndpoint,
        guild_id: &GuildId,
        identity: Option<&IdentityKeyPair>,
        ticket: Option<&NodeAccessTicket>,
    ) -> Result<GuildConfig, DaemonError> {
        let base = Self::base_url(node)?;
        let path = format!("/v1/guilds/{}/config", guild_id.0.to_hex());
        let mut req = self.http.get(format!("{base}{path}"));
        if let Some(id) = identity {
            req = req.headers(Self::signed_headers(id, "GET", &path, &[], ticket)?);
        }
        let resp = req
            .send()
            .await
            .map_err(|e| DaemonError::Network(e.to_string()))?;
        let resp = Self::check_status(resp).await?;
        resp.json()
            .await
            .map_err(|e| DaemonError::Network(e.to_string()))
    }

    pub async fn get_guild_config_history(
        &self,
        node: &NodeEndpoint,
        guild_id: &GuildId,
        after_version: u64,
        identity: Option<&IdentityKeyPair>,
        ticket: Option<&NodeAccessTicket>,
    ) -> Result<Vec<GuildConfig>, DaemonError> {
        let base = Self::base_url(node)?;
        self.check_backoff(&base)?;
        let path = format!("/v1/guilds/{}/config/history", guild_id.0.to_hex());
        let path_and_query = format!("{path}?after_version={after_version}");
        let mut req = self.http.get(format!("{base}{path_and_query}"));
        if let Some(id) = identity {
            req = req.headers(Self::signed_headers_with_query(
                id,
                "GET",
                &path,
                &path_and_query,
                &[],
                ticket,
                true,
            )?);
        }
        let resp = req
            .send()
            .await
            .map_err(|e| self.note_transport_err(&base, &e))?;
        self.note_reachable(&base);
        let resp = Self::check_status(resp).await?;
        resp.json()
            .await
            .map_err(|e| DaemonError::Network(e.to_string()))
    }

    pub async fn post_voice_state(
        &self,
        node: &NodeEndpoint,
        identity: &IdentityKeyPair,
        state: &VoiceState,
        ticket: Option<&NodeAccessTicket>,
    ) -> Result<(), DaemonError> {
        let base = Self::base_url(node)?;
        self.check_backoff(&base)?;
        let path = "/v1/voice/state";
        let body = serde_json::to_vec(state)
            .map_err(|e| DaemonError::InvalidState(e.to_string()))?;
        let headers = Self::signed_headers(identity, "POST", path, &body, ticket)?;
        let resp = self
            .http
            .post(format!("{base}{path}"))
            .headers(headers)
            .body(body)
            .send()
            .await
            .map_err(|e| self.note_transport_err(&base, &e))?;
        self.note_reachable(&base);
        let _ = Self::check_status(resp).await?;
        Ok(())
    }

    pub async fn get_room_voice_states(
        &self,
        node: &NodeEndpoint,
        identity: &IdentityKeyPair,
        room_id: &str,
    ) -> Result<Vec<VoiceState>, DaemonError> {
        let base = Self::base_url(node)?;
        self.check_backoff(&base)?;
        let path = "/v1/voice/peers";
        let mut url = reqwest::Url::parse(&format!("{base}{path}"))
            .map_err(|e| DaemonError::InvalidState(e.to_string()))?;
        url.query_pairs_mut().append_pair("room_id", room_id);
        let path_and_query = match url.query() {
            Some(q) => format!("{path}?{q}"),
            None => path.to_string(),
        };
        let headers = Self::signed_headers_with_query(
            identity,
            "GET",
            path,
            &path_and_query,
            &[],
            None,
            true,
        )?;
        let resp = self
            .http
            .get(url)
            .headers(headers)
            .send()
            .await
            .map_err(|e| self.note_transport_err(&base, &e))?;
        self.note_reachable(&base);
        let resp = Self::check_status(resp).await?;
        resp.json()
            .await
            .map_err(|e| DaemonError::Network(e.to_string()))
    }

    pub async fn get_guild_voice_states(
        &self,
        node: &NodeEndpoint,
        identity: &IdentityKeyPair,
        guild_id: &GuildId,
    ) -> Result<Vec<VoiceState>, DaemonError> {
        let base = Self::base_url(node)?;
        self.check_backoff(&base)?;
        let path = format!("/v1/guilds/{}/voice-states", guild_id.0.to_hex());
        let headers = Self::signed_headers(identity, "GET", &path, &[], None)?;
        let resp = self
            .http
            .get(format!("{base}{path}"))
            .headers(headers)
            .send()
            .await
            .map_err(|e| self.note_transport_err(&base, &e))?;
        self.note_reachable(&base);
        let resp = Self::check_status(resp).await?;
        resp.json()
            .await
            .map_err(|e| DaemonError::Network(e.to_string()))
    }

    pub async fn post_call_signal(
        &self,
        node: &NodeEndpoint,
        identity: &IdentityKeyPair,
        room_id: &str,
        target: &RuneId,
        signal_json: &str,
    ) -> Result<(), DaemonError> {
        let base = Self::base_url(node)?;
        self.check_backoff(&base)?;
        let path = "/v1/voice/signal";
        let body = serde_json::to_vec(&serde_json::json!({
            "room_id": room_id,
            "target": target,
            "signal_json": signal_json,
        }))
        .map_err(|e| DaemonError::InvalidState(e.to_string()))?;
        let headers = Self::signed_headers(identity, "POST", path, &body, None)?;
        let resp = self
            .http
            .post(format!("{base}{path}"))
            .headers(headers)
            .body(body)
            .send()
            .await
            .map_err(|e| self.note_transport_err(&base, &e))?;
        self.note_reachable(&base);
        let _ = Self::check_status(resp).await?;
        Ok(())
    }

    pub async fn poll_call_signals(
        &self,
        node: &NodeEndpoint,
        identity: &IdentityKeyPair,
        room_id: Option<&str>,
    ) -> Result<Vec<CallSignalPacket>, DaemonError> {
        let base = Self::base_url(node)?;
        self.check_backoff(&base)?;
        let path = "/v1/voice/signal/poll";
        let mut url = reqwest::Url::parse(&format!("{base}{path}"))
            .map_err(|e| DaemonError::InvalidState(e.to_string()))?;
        if let Some(rid) = room_id {
            url.query_pairs_mut().append_pair("room_id", rid);
        }
        let path_and_query = match url.query() {
            Some(q) => format!("{path}?{q}"),
            None => path.to_string(),
        };
        let headers = Self::signed_headers_with_query(
            identity,
            "GET",
            path,
            &path_and_query,
            &[],
            None,
            true,
        )?;
        let resp = self
            .http
            .get(url)
            .headers(headers)
            .send()
            .await
            .map_err(|e| self.note_transport_err(&base, &e))?;
        self.note_reachable(&base);
        let resp = Self::check_status(resp).await?;
        resp.json()
            .await
            .map_err(|e| DaemonError::Network(e.to_string()))
    }

    /// Fetches short-lived STUN/TURN ICE server credentials from a `rune-node`'s embedded TURN server.
    pub async fn get_voice_ice_servers(
        &self,
        node: &NodeEndpoint,
        identity: &IdentityKeyPair,
        room_id: Option<&str>,
        ticket: Option<&NodeAccessTicket>,
    ) -> Result<Vec<IceServerCredential>, DaemonError> {
        let base = Self::base_url(node)?;
        self.check_backoff(&base)?;
        let path = "/v1/voice/ice";
        let mut url = reqwest::Url::parse(&format!("{base}{path}"))
            .map_err(|e| DaemonError::InvalidState(e.to_string()))?;
        if let Some(rid) = room_id {
            url.query_pairs_mut().append_pair("room_id", rid);
        }
        let path_and_query = match url.query() {
            Some(q) => format!("{path}?{q}"),
            None => path.to_string(),
        };
        let headers = Self::signed_headers_with_query(
            identity,
            "GET",
            path,
            &path_and_query,
            &[],
            ticket,
            true,
        )?;
        let resp = self
            .http
            .get(url)
            .headers(headers)
            .send()
            .await
            .map_err(|e| self.note_transport_err(&base, &e))?;
        self.note_reachable(&base);
        let resp = Self::check_status(resp).await?;
        resp.json()
            .await
            .map_err(|e| DaemonError::Network(e.to_string()))
    }

    pub async fn submit_envelope(
        &self,
        node: &NodeEndpoint,
        identity: &IdentityKeyPair,
        envelope: &Envelope,
    ) -> Result<Envelope, DaemonError> {
        let base = Self::base_url(node)?;
        self.check_backoff(&base)?;
        let path = format!("/v1/guilds/{}/envelopes", envelope.guild_id.0.to_hex());
        let body = serde_json::to_vec(envelope)
            .map_err(|e| DaemonError::InvalidState(e.to_string()))?;
        let headers = Self::signed_headers(identity, "POST", &path, &body, None)?;
        let resp = self
            .http
            .post(format!("{base}{path}"))
            .headers(headers)
            .body(body)
            .send()
            .await
            .map_err(|e| self.note_transport_err(&base, &e))?;
        self.note_reachable(&base);
        let resp = Self::check_status(resp).await?;
        resp.json()
            .await
            .map_err(|e| DaemonError::Network(e.to_string()))
    }

    pub async fn fetch_envelopes(
        &self,
        node: &NodeEndpoint,
        identity: &IdentityKeyPair,
        guild_id: &GuildId,
        after_seq: u64,
        limit: u32,
    ) -> Result<Vec<Envelope>, DaemonError> {
        let base = Self::base_url(node)?;
        self.check_backoff(&base)?;
        let path = format!("/v1/guilds/{}/envelopes", guild_id.0.to_hex());
        let path_and_query = format!("{path}?after_seq={after_seq}&limit={limit}");
        let headers = Self::signed_headers_with_query(
            identity,
            "GET",
            &path,
            &path_and_query,
            &[],
            None,
            true,
        )?;
        let resp = self
            .http
            .get(format!("{base}{path_and_query}"))
            .headers(headers)
            .send()
            .await
            .map_err(|e| self.note_transport_err(&base, &e))?;
        self.note_reachable(&base);
        let resp = Self::check_status(resp).await?;
        resp.json()
            .await
            .map_err(|e| DaemonError::Network(e.to_string()))
    }

    pub async fn delete_envelope(
        &self,
        node: &NodeEndpoint,
        del: &EnvelopeDelete,
    ) -> Result<(), DaemonError> {
        let base = Self::base_url(node)?;
        let path = format!("/v1/guilds/{}/envelopes/delete", del.guild_id.0.to_hex());
        let resp = self
            .http
            .post(format!("{base}{path}"))
            .json(del)
            .send()
            .await
            .map_err(|e| DaemonError::Network(e.to_string()))?;
        let _ = Self::check_status(resp).await?;
        Ok(())
    }

    pub async fn put_mls_group_info(
        &self,
        node: &NodeEndpoint,
        identity: &IdentityKeyPair,
        guild_id: &GuildId,
        epoch: u64,
        raw_group_info: Vec<u8>,
    ) -> Result<(), DaemonError> {
        let base = Self::base_url(node)?;
        let path = format!("/v1/guilds/{}/group-info", guild_id.0.to_hex());
        let body = serde_json::to_vec(&GroupInfoDto {
            epoch,
            raw_group_info,
        })
        .map_err(|e| DaemonError::InvalidState(e.to_string()))?;
        let headers = Self::signed_headers(identity, "PUT", &path, &body, None)?;
        let resp = self
            .http
            .put(format!("{base}{path}"))
            .headers(headers)
            .body(body)
            .send()
            .await
            .map_err(|e| DaemonError::Network(e.to_string()))?;
        let _ = Self::check_status(resp).await?;
        Ok(())
    }

    pub async fn get_mls_group_info(
        &self,
        node: &NodeEndpoint,
        guild_id: &GuildId,
        identity: Option<&IdentityKeyPair>,
    ) -> Result<(u64, Vec<u8>), DaemonError> {
        let base = Self::base_url(node)?;
        let path = format!("/v1/guilds/{}/group-info", guild_id.0.to_hex());
        let mut req = self.http.get(format!("{base}{path}"));
        if let Some(id) = identity {
            req = req.headers(Self::signed_headers(id, "GET", &path, &[], None)?);
        }
        let resp = req
            .send()
            .await
            .map_err(|e| DaemonError::Network(e.to_string()))?;
        let resp = Self::check_status(resp).await?;
        let dto: GroupInfoDto = resp
            .json()
            .await
            .map_err(|e| DaemonError::Network(e.to_string()))?;
        Ok((dto.epoch, dto.raw_group_info))
    }

    pub async fn upload_key_package(
        &self,
        node: &NodeEndpoint,
        identity: &IdentityKeyPair,
        device_id: PublicKeyBytes,
        raw_key_package: Vec<u8>,
        ticket: Option<&NodeAccessTicket>,
    ) -> Result<(), DaemonError> {
        let base = Self::base_url(node)?;
        let path = "/v1/key-packages";
        let body = serde_json::to_vec(&serde_json::json!({
            "device_id": device_id,
            "raw_key_package": raw_key_package,
        }))
        .map_err(|e| DaemonError::InvalidState(e.to_string()))?;
        let headers = Self::signed_headers(identity, "POST", path, &body, ticket)?;
        let resp = self
            .http
            .post(format!("{base}{path}"))
            .headers(headers)
            .body(body)
            .send()
            .await
            .map_err(|e| DaemonError::Network(e.to_string()))?;
        let _ = Self::check_status(resp).await?;
        Ok(())
    }

    pub async fn claim_key_package(
        &self,
        node: &NodeEndpoint,
        identity: &IdentityKeyPair,
        target: &RuneId,
        ticket: Option<&NodeAccessTicket>,
    ) -> Result<Vec<u8>, DaemonError> {
        let base = Self::base_url(node)?;
        self.check_backoff(&base)?;
        let path = format!("/v1/key-packages/{}/claim", target.to_hex());
        let headers = Self::signed_headers(identity, "POST", &path, &[], ticket)?;
        let resp = self
            .http
            .post(format!("{base}{path}"))
            .headers(headers)
            .send()
            .await
            .map_err(|e| self.note_transport_err(&base, &e))?;
        self.note_reachable(&base);
        let resp = Self::check_status(resp).await?;
        let dto: ClaimKeyPackageDto = resp
            .json()
            .await
            .map_err(|e| DaemonError::Network(e.to_string()))?;
        Ok(dto.raw_key_package)
    }

    pub async fn upload_blob(
        &self,
        node: &NodeEndpoint,
        identity: &IdentityKeyPair,
        guild_id: &GuildId,
        blob_id: &BlobId,
        ciphertext: Vec<u8>,
        ticket: Option<&NodeAccessTicket>,
    ) -> Result<(), DaemonError> {
        let base = Self::base_url(node)?;
        let path = format!(
            "/v1/guilds/{}/blobs/{}",
            guild_id.0.to_hex(),
            blob_id.0.to_hex()
        );
        let headers = Self::signed_headers_with_query(
            identity,
            "PUT",
            &path,
            &path,
            &ciphertext,
            ticket,
            false,
        )?;
        let resp = self
            .http
            .put(format!("{base}{path}"))
            .headers(headers)
            .body(ciphertext)
            .send()
            .await
            .map_err(|e| DaemonError::Network(e.to_string()))?;
        let _ = Self::check_status(resp).await?;
        Ok(())
    }

    pub async fn download_blob(
        &self,
        node: &NodeEndpoint,
        identity: Option<&IdentityKeyPair>,
        blob_id: &BlobId,
        ticket: Option<&NodeAccessTicket>,
    ) -> Result<Vec<u8>, DaemonError> {
        let base = Self::base_url(node)?;
        let path = format!("/v1/blobs/{}", blob_id.0.to_hex());
        let mut req = self.http.get(format!("{base}{path}"));
        if let Some(id) = identity {
            req = req.headers(Self::signed_headers(id, "GET", &path, &[], ticket)?);
        }
        let resp = req
            .send()
            .await
            .map_err(|e| DaemonError::Network(e.to_string()))?;
        let mut resp = Self::check_status(resp).await?;
        if let Some(len) = resp.content_length()
            && len > MAX_DOWNLOAD_BLOB_BYTES as u64
        {
            return Err(DaemonError::Core(CoreError::PayloadTooLarge {
                size: len,
                max_allowed: MAX_DOWNLOAD_BLOB_BYTES as u64,
            }));
        }
        let mut out = Vec::new();
        while let Some(chunk) = resp
            .chunk()
            .await
            .map_err(|e| DaemonError::Network(e.to_string()))?
        {
            if out.len().saturating_add(chunk.len()) > MAX_DOWNLOAD_BLOB_BYTES {
                return Err(DaemonError::Core(CoreError::PayloadTooLarge {
                    size: out.len().saturating_add(chunk.len()) as u64,
                    max_allowed: MAX_DOWNLOAD_BLOB_BYTES as u64,
                }));
            }
            out.extend_from_slice(&chunk);
        }
        Ok(out)
    }

    pub async fn push_mailbox(
        &self,
        node: &NodeEndpoint,
        identity: &IdentityKeyPair,
        recipient: &RuneId,
        msg_id: MessageId,
        ciphertext: Vec<u8>,
        ticket: Option<&NodeAccessTicket>,
    ) -> Result<u64, DaemonError> {
        let base = Self::base_url(node)?;
        self.check_backoff(&base)?;
        let path = format!("/v1/mailboxes/{}", recipient.to_hex());
        let body = serde_json::to_vec(&serde_json::json!({
            "msg_id": msg_id,
            "ciphertext": ciphertext,
        }))
        .map_err(|e| DaemonError::InvalidState(e.to_string()))?;
        let headers = Self::signed_headers(identity, "POST", &path, &body, ticket)?;
        let resp = self
            .http
            .post(format!("{base}{path}"))
            .headers(headers)
            .body(body)
            .send()
            .await
            .map_err(|e| self.note_transport_err(&base, &e))?;
        self.note_reachable(&base);
        let resp = Self::check_status(resp).await?;
        let val: serde_json::Value = resp
            .json()
            .await
            .map_err(|e| DaemonError::Network(e.to_string()))?;
        Ok(val["seq"].as_u64().unwrap_or(0))
    }

    pub async fn fetch_mailbox(
        &self,
        node: &NodeEndpoint,
        identity: &IdentityKeyPair,
        recipient: &RuneId,
        after_seq: u64,
        limit: u32,
    ) -> Result<Vec<RemoteMailboxItem>, DaemonError> {
        let base = Self::base_url(node)?;
        self.check_backoff(&base)?;
        let path = format!("/v1/mailboxes/{}", recipient.to_hex());
        let path_and_query = format!("{path}?after_seq={after_seq}&limit={limit}");
        let headers = Self::signed_headers_with_query(
            identity,
            "GET",
            &path,
            &path_and_query,
            &[],
            None,
            true,
        )?;
        let resp = self
            .http
            .get(format!("{base}{path_and_query}"))
            .headers(headers)
            .send()
            .await
            .map_err(|e| self.note_transport_err(&base, &e))?;
        self.note_reachable(&base);
        let resp = Self::check_status(resp).await?;
        resp.json()
            .await
            .map_err(|e| DaemonError::Network(e.to_string()))
    }

    pub async fn put_vault(
        &self,
        node: &NodeEndpoint,
        blob: &ProfileVaultBlob,
        ticket: Option<&NodeAccessTicket>,
    ) -> Result<(), DaemonError> {
        let base = Self::base_url(node)?;
        let mut req = self.http.put(format!("{base}/v1/vaults")).json(blob);
        if let Some(t) = ticket {
            let raw = postcard::to_allocvec(t)
                .map_err(|e| DaemonError::Proto(rune_proto::ProtoError::Serialization(e.to_string())))?;
            req = req.header(HEADER_ACCESS_TICKET, URL_SAFE_NO_PAD.encode(raw));
        }
        let resp = req
            .send()
            .await
            .map_err(|e| DaemonError::Network(e.to_string()))?;
        let _ = Self::check_status(resp).await?;
        Ok(())
    }

    pub async fn get_vault(
        &self,
        node: &NodeEndpoint,
        owner: &RuneId,
        identity: Option<&IdentityKeyPair>,
        ticket: Option<&NodeAccessTicket>,
    ) -> Result<Option<ProfileVaultBlob>, DaemonError> {
        let base = Self::base_url(node)?;
        let path = format!("/v1/vaults/{}", owner.to_hex());
        let mut req = self.http.get(format!("{base}{path}"));
        if let Some(id) = identity {
            req = req.headers(Self::signed_headers(id, "GET", &path, &[], ticket)?);
        }
        let resp = req
            .send()
            .await
            .map_err(|e| DaemonError::Network(e.to_string()))?;
        if resp.status() == StatusCode::NOT_FOUND {
            return Ok(None);
        }
        let resp = Self::check_status(resp).await?;
        let blob: ProfileVaultBlob = resp
            .json()
            .await
            .map_err(|e| DaemonError::Network(e.to_string()))?;
        Ok(Some(blob))
    }

    pub async fn submit_tombstone(
        &self,
        node: &NodeEndpoint,
        tombstone: &AccountTombstone,
    ) -> Result<(), DaemonError> {
        let base = Self::base_url(node)?;
        let resp = self
            .http
            .post(format!("{base}/v1/tombstones"))
            .json(tombstone)
            .send()
            .await
            .map_err(|e| DaemonError::Network(e.to_string()))?;
        let _ = Self::check_status(resp).await?;
        Ok(())
    }

    pub async fn put_user_profile(
        &self,
        node: &NodeEndpoint,
        card: &UserProfileCard,
        ticket: Option<&NodeAccessTicket>,
    ) -> Result<(), DaemonError> {
        let base = Self::base_url(node)?;
        let mut req = self.http.put(format!("{base}/v1/profiles")).json(card);
        if let Some(t) = ticket {
            let raw = postcard::to_allocvec(t)
                .map_err(|e| DaemonError::Proto(rune_proto::ProtoError::Serialization(e.to_string())))?;
            req = req.header(HEADER_ACCESS_TICKET, URL_SAFE_NO_PAD.encode(raw));
        }
        let resp = req
            .send()
            .await
            .map_err(|e| DaemonError::Network(e.to_string()))?;
        let _ = Self::check_status(resp).await?;
        Ok(())
    }

    pub async fn get_user_profile(
        &self,
        node: &NodeEndpoint,
        target: &RuneId,
        identity: Option<&IdentityKeyPair>,
        ticket: Option<&NodeAccessTicket>,
    ) -> Result<Option<UserProfileCard>, DaemonError> {
        let base = Self::base_url(node)?;
        let path = format!("/v1/profiles/{}", target.to_hex());
        let mut req = self.http.get(format!("{base}{path}"));
        if let Some(id) = identity {
            req = req.headers(Self::signed_headers(id, "GET", &path, &[], ticket)?);
        }
        let resp = req
            .send()
            .await
            .map_err(|e| DaemonError::Network(e.to_string()))?;
        if resp.status() == StatusCode::NOT_FOUND {
            return Ok(None);
        }
        let resp = Self::check_status(resp).await?;
        let card: UserProfileCard = resp
            .json()
            .await
            .map_err(|e| DaemonError::Network(e.to_string()))?;
        Ok(Some(card))
    }

    pub async fn submit_knock_request(
        &self,
        node: &NodeEndpoint,
        knock: &KnockRequest,
        ticket: Option<&NodeAccessTicket>,
    ) -> Result<(), DaemonError> {
        let base = Self::base_url(node)?;
        let path = format!("/v1/guilds/{}/knock", knock.guild_id.0.to_hex());
        let mut req = self.http.post(format!("{base}{path}")).json(knock);
        if let Some(t) = ticket {
            let raw = postcard::to_allocvec(t)
                .map_err(|e| DaemonError::Proto(rune_proto::ProtoError::Serialization(e.to_string())))?;
            req = req.header(HEADER_ACCESS_TICKET, URL_SAFE_NO_PAD.encode(raw));
        }
        let resp = req
            .send()
            .await
            .map_err(|e| DaemonError::Network(e.to_string()))?;
        let _ = Self::check_status(resp).await?;
        Ok(())
    }

    pub async fn list_knock_requests(
        &self,
        node: &NodeEndpoint,
        identity: &IdentityKeyPair,
        guild_id: &GuildId,
    ) -> Result<Vec<KnockRequest>, DaemonError> {
        let base = Self::base_url(node)?;
        let path = format!("/v1/guilds/{}/knock", guild_id.0.to_hex());
        let headers = Self::signed_headers(identity, "GET", &path, &[], None)?;
        let resp = self
            .http
            .get(format!("{base}{path}"))
            .headers(headers)
            .send()
            .await
            .map_err(|e| DaemonError::Network(e.to_string()))?;
        let resp = Self::check_status(resp).await?;
        resp.json()
            .await
            .map_err(|e| DaemonError::Network(e.to_string()))
    }

    pub async fn delete_knock_request(
        &self,
        node: &NodeEndpoint,
        identity: &IdentityKeyPair,
        guild_id: &GuildId,
        applicant: &RuneId,
    ) -> Result<(), DaemonError> {
        let base = Self::base_url(node)?;
        let path = format!(
            "/v1/guilds/{}/knock/{}",
            guild_id.0.to_hex(),
            applicant.to_hex()
        );
        let headers = Self::signed_headers(identity, "DELETE", &path, &[], None)?;
        let resp = self
            .http
            .delete(format!("{base}{path}"))
            .headers(headers)
            .send()
            .await
            .map_err(|e| DaemonError::Network(e.to_string()))?;
        let _ = Self::check_status(resp).await?;
        Ok(())
    }

    pub async fn explore_guilds(
        &self,
        node: &NodeEndpoint,
        query: Option<&str>,
        tag: Option<&str>,
        limit: u32,
        identity: Option<&IdentityKeyPair>,
        ticket: Option<&NodeAccessTicket>,
    ) -> Result<Vec<ExploreGuildEntry>, DaemonError> {
        let base = Self::base_url(node)?;
        self.check_backoff(&base)?;
        let path = "/v1/explore";
        let mut url = reqwest::Url::parse(&format!("{base}{path}"))
            .map_err(|e| DaemonError::InvalidState(e.to_string()))?;
        {
            let mut qp = url.query_pairs_mut();
            qp.append_pair("limit", &limit.to_string());
            if let Some(q) = query {
                qp.append_pair("q", q);
            }
            if let Some(t) = tag {
                qp.append_pair("tag", t);
            }
        }
        let path_and_query = match url.query() {
            Some(q) => format!("{path}?{q}"),
            None => path.to_string(),
        };
        let mut req = self.http.get(url);
        if let Some(id) = identity {
            req = req.headers(Self::signed_headers_with_query(
                id,
                "GET",
                path,
                &path_and_query,
                &[],
                ticket,
                true,
            )?);
        }
        let resp = req
            .send()
            .await
            .map_err(|e| self.note_transport_err(&base, &e))?;
        self.note_reachable(&base);
        let resp = Self::check_status(resp).await?;
        resp.json()
            .await
            .map_err(|e| DaemonError::Network(e.to_string()))
    }
}

fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Identity-bound adapter implementing `rune_core::traits::Transport` over `NodeHttpClient`.
pub struct SignedNodeTransport {
    client: NodeHttpClient,
    identity: IdentityKeyPair,
    default_blob_guild_id: GuildId,
}

impl SignedNodeTransport {
    pub fn new(
        client: NodeHttpClient,
        identity: IdentityKeyPair,
        default_blob_guild_id: GuildId,
    ) -> Self {
        Self {
            client,
            identity,
            default_blob_guild_id,
        }
    }
}

#[async_trait]
impl Transport for SignedNodeTransport {
    async fn push_envelope(
        &self,
        node: &NodeEndpoint,
        envelope: &Envelope,
    ) -> Result<u64, CoreError> {
        let saved = self
            .client
            .submit_envelope(node, &self.identity, envelope)
            .await
            .map_err(|e| CoreError::Transport(e.to_string()))?;
        Ok(saved.seq)
    }

    async fn fetch_envelopes(
        &self,
        node: &NodeEndpoint,
        guild_id: &GuildId,
        after_seq: u64,
        limit: u32,
    ) -> Result<Vec<Envelope>, CoreError> {
        self.client
            .fetch_envelopes(node, &self.identity, guild_id, after_seq, limit)
            .await
            .map_err(|e| CoreError::Transport(e.to_string()))
    }

    async fn upload_blob(
        &self,
        node: &NodeEndpoint,
        blob_id: &BlobId,
        ciphertext: &[u8],
    ) -> Result<(), CoreError> {
        self.client
            .upload_blob(
                node,
                &self.identity,
                &self.default_blob_guild_id,
                blob_id,
                ciphertext.to_vec(),
                None,
            )
            .await
            .map_err(|e| CoreError::Transport(e.to_string()))
    }

    async fn download_blob(
        &self,
        node: &NodeEndpoint,
        blob_id: &BlobId,
    ) -> Result<Vec<u8>, CoreError> {
        self.client
            .download_blob(node, Some(&self.identity), blob_id, None)
            .await
            .map_err(|e| CoreError::Transport(e.to_string()))
    }

    async fn upload_vault(
        &self,
        node: &NodeEndpoint,
        blob: &ProfileVaultBlob,
    ) -> Result<(), CoreError> {
        self.client
            .put_vault(node, blob, None)
            .await
            .map_err(|e| CoreError::Transport(e.to_string()))
    }

    async fn fetch_vault(
        &self,
        node: &NodeEndpoint,
        owner: &RuneId,
    ) -> Result<Option<ProfileVaultBlob>, CoreError> {
        self.client
            .get_vault(node, owner, Some(&self.identity), None)
            .await
            .map_err(|e| CoreError::Transport(e.to_string()))
    }

    async fn publish_account_tombstone(
        &self,
        node: &NodeEndpoint,
        tombstone: &AccountTombstone,
    ) -> Result<(), CoreError> {
        self.client
            .submit_tombstone(node, tombstone)
            .await
            .map_err(|e| CoreError::Transport(e.to_string()))
    }
}

impl NodeHttpClient {
    /// Fetches a node's cached Ed25519-signed `latest.json` release manifest (`GET /v1/updates/latest`).
    pub async fn fetch_release_manifest(
        &self,
        node: &NodeEndpoint,
        trusted_keys: &[rune_updater::manifest::TrustedReleaseKey],
    ) -> Result<rune_updater::manifest::ReleaseManifest, DaemonError> {
        let base = Self::base_url(node)?;
        let resp = self
            .http
            .get(format!("{base}/v1/updates/latest"))
            .timeout(std::time::Duration::from_secs(4))
            .send()
            .await
            .map_err(|e| DaemonError::Network(e.to_string()))?;
        if !resp.status().is_success() {
            return Err(DaemonError::Network(format!(
                "node release manifest HTTP {}",
                resp.status()
            )));
        }
        let manifest: rune_updater::manifest::ReleaseManifest = resp
            .json()
            .await
            .map_err(|e| DaemonError::Network(format!("invalid release manifest JSON: {e}")))?;
        manifest
            .verify_signature(trusted_keys)
            .map_err(|e| DaemonError::InvalidState(e.to_string()))?;
        Ok(manifest)
    }

    /// Pushes a verified signed `latest.json` release manifest to a `mirror_releases = true` node.
    pub async fn push_release_manifest(
        &self,
        node: &NodeEndpoint,
        manifest: &rune_updater::manifest::ReleaseManifest,
    ) -> Result<(), DaemonError> {
        let base = Self::base_url(node)?;
        let resp = self
            .http
            .put(format!("{base}/v1/updates/latest"))
            .timeout(std::time::Duration::from_secs(5))
            .json(manifest)
            .send()
            .await
            .map_err(|e| DaemonError::Network(e.to_string()))?;
        if !resp.status().is_success() {
            return Err(DaemonError::Network(format!(
                "push_release_manifest HTTP {}",
                resp.status()
            )));
        }
        Ok(())
    }

    /// Pushes a verified release artifact binary to a `mirror_releases = true` node for P2P mirroring.
    pub async fn push_release_artifact(
        &self,
        node: &NodeEndpoint,
        blake3_hex: &str,
        bytes: Vec<u8>,
    ) -> Result<(), DaemonError> {
        let base = Self::base_url(node)?;
        let resp = self
            .http
            .put(format!("{base}/v1/updates/artifacts/{blake3_hex}"))
            .timeout(std::time::Duration::from_secs(180))
            .body(bytes)
            .send()
            .await
            .map_err(|e| DaemonError::Network(e.to_string()))?;
        if !resp.status().is_success() {
            return Err(DaemonError::Network(format!(
                "push_release_artifact HTTP {}",
                resp.status()
            )));
        }
        Ok(())
    }

    /// Downloads a bounded chunk of a mirrored release artifact from a `rune-node`.
    pub async fn fetch_release_chunk(
        &self,
        node: &NodeEndpoint,
        blake3_hex: &str,
        offset: u64,
        len: u32,
    ) -> Result<(u64, Vec<u8>), DaemonError> {
        let base = Self::base_url(node)?;
        let resp = self
            .http
            .get(format!(
                "{base}/v1/updates/artifacts/{blake3_hex}?offset={offset}&len={len}"
            ))
            .timeout(std::time::Duration::from_secs(15))
            .send()
            .await
            .map_err(|e| DaemonError::Network(e.to_string()))?;
        if !resp.status().is_success() {
            return Err(DaemonError::Network(format!(
                "fetch_release_chunk HTTP {}",
                resp.status()
            )));
        }
        let total = resp
            .headers()
            .get("x-rune-total-size")
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.parse::<u64>().ok())
            .unwrap_or(0);
        let data = resp
            .bytes()
            .await
            .map_err(|e| DaemonError::Network(e.to_string()))?
            .to_vec();
        Ok((total, data))
    }
}
