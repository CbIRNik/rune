use std::{
    collections::{HashMap, VecDeque},
    sync::Arc,
};

use rune_core::{
    guild::{
        verify_envelope_delete, verify_genesis_guild_config, verify_guild_config_transition,
        verify_knock_request,
    },
    identity::{
        verify_account_tombstone, verify_node_access_ticket, verify_user_profile_card,
    },
    keys::verify_ed25519,
    mls::{validate_group_info_bytes, validate_key_package_bytes},
    voice::verify_voice_state,
};
use rune_proto::{
    AccountTombstone, BlobId, CallSignalPacket, ChannelId, Envelope, EnvelopeDelete, EnvelopeKind,
    ExploreGuildEntry, GuildConfig, GuildId, Hash32, IceServerCredential, JoinPolicy, KnockRequest,
    MessageId, NodeAccessTicket, NodeId, ProfileVaultBlob, PublicKeyBytes, RolePermissions, RuneId,
    SignatureBytes, UserProfileCard, VoiceState,
};
use rune_updater::{
    cache::ReleaseCache,
    manifest::{ReleaseManifest, TrustedReleaseKey, builtin_trusted_keys},
};
use serde::{Deserialize, Serialize};

use crate::{
    config::{NodeConfig, RelayMode, StorageMode},
    error::NodeError,
    keys::NodeKeyPair,
    storage::{MailboxEntry, NodeStorage, StorageStats},
    turn::TurnRuntimeInfo,
    ws::{EventHub, NodePushEvent},
};

/// Maximum acceptable clock skew for signed HTTP/WS requests (5 minutes).
pub const AUTH_MAX_SKEW_SECS: i64 = 300;
/// Domain separation prefix for signed HTTP/WS requests to `rune-node`.
pub const DOMAIN_NODE_AUTH: &[u8] = b"rune:v1:node-auth:";
/// MLS framing overhead allowance above `max_inline_event_kb` for envelope submissions.
const MLS_ENVELOPE_FRAMING_OVERHEAD: usize = 16 * 1024;
/// Strictly RAM-only ephemeral relay limits (ZERO disk/SQLite writes for Shadow/Secret/SuperSecret!).
const EPHEMERAL_RELAY_TTL_SECS: i64 = 60;
const EPHEMERAL_RELAY_ONLINE_WINDOW_SECS: i64 = 65;
const MAX_PRESENCE_QUERY_PEERS: usize = 256;
const EPHEMERAL_RELAY_MAX_PACKET_BYTES: usize = 1024 * 1024; // 1 MiB
const EPHEMERAL_RELAY_MAX_PER_USER: usize = 64;
const EPHEMERAL_RELAY_MAX_USERS: usize = 4096;
const EPHEMERAL_RELAY_MAX_POLL_ENTRIES: usize = 16_384;
const EPHEMERAL_RELAY_MAX_TOTAL_BYTES: usize = 32 * 1024 * 1024; // 32 MiB hard RAM cap
/// Strictly RAM-only live voice room & WebRTC signaling limits (ZERO disk/SQLite writes!).
const VOICE_STATE_TTL_SECS: i64 = 35;
const VOICE_MAX_ROOMS: usize = 4096;
const VOICE_MAX_PEERS_PER_ROOM: usize = 128;
const CALL_SIGNAL_TTL_SECS: i64 = 30;
const CALL_SIGNAL_MAX_BYTES: usize = 64 * 1024;
const CALL_SIGNAL_MAX_PER_USER: usize = 256;
const CALL_SIGNAL_MAX_PER_SENDER: usize = 128;
const CALL_SIGNAL_MAX_USERS: usize = 4096;
const CALL_SIGNAL_MAX_TOTAL_BYTES: usize = 16 * 1024 * 1024; // 16 MiB hard RAM cap
const MAX_HTTP_REPLAY_ENTRIES: usize = 32_768;

#[derive(Default)]
struct LiveVoiceState {
    rooms: HashMap<String, HashMap<RuneId, (VoiceState, i64)>>,
    /// Reverse index for O(1) presence checks instead of scanning all rooms × peers.
    active_users: HashMap<RuneId, usize>,
    signals: HashMap<RuneId, VecDeque<CallSignalPacket>>,
    total_signal_bytes: usize,
}

impl LiveVoiceState {
    fn rebuild_active_users(&mut self) {
        self.active_users.clear();
        for peers in self.rooms.values() {
            for (uid, (st, _)) in peers {
                if st.active {
                    *self.active_users.entry(*uid).or_insert(0) += 1;
                }
            }
        }
    }

    fn prune(&mut self, now: i64) {
        let mut rooms_changed = false;
        self.rooms.retain(|_, peers| {
            let before = peers.len();
            peers.retain(|_, (_, ts)| now.saturating_sub(*ts) <= VOICE_STATE_TTL_SECS);
            if peers.len() != before {
                rooms_changed = true;
            }
            !peers.is_empty()
        });
        if rooms_changed {
            self.rebuild_active_users();
        }
        let total = &mut self.total_signal_bytes;
        self.signals.retain(|_, q| {
            while let Some(front) = q.front() {
                if now.saturating_sub(front.created_at) > CALL_SIGNAL_TTL_SECS {
                    if let Some(dropped) = q.pop_front() {
                        *total = total.saturating_sub(dropped.signal_json.len());
                    }
                } else {
                    break;
                }
            }
            !q.is_empty()
        });
    }
}

/// Single sealed P2P wire packet held strictly in RAM while relaying between online peers behind NAT.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EphemeralRelayPacket {
    pub sender: RuneId,
    pub payload: Vec<u8>,
    pub created_at: i64,
}

#[derive(Default)]
struct EphemeralRelayState {
    /// Per-user sequenced queue `(seq, packet)` so multi-device polling uses per-device cursors
    /// instead of having Device A erase RAM packets before Device B polls them!
    queues: HashMap<RuneId, VecDeque<(u64, EphemeralRelayPacket)>>,
    next_seq: u64,
    device_cursors: HashMap<(RuneId, String), u64>,
    total_bytes: usize,
    /// Multi-device RAM-only presence map: `RuneId -> { device_key -> last_seen_ts }`.
    /// Prevents a secondary/invisible device from clobbering an active online device.
    last_poll: HashMap<RuneId, HashMap<String, i64>>,
    /// Users whose active devices explicitly requested Invisible status (also suppresses voice_active).
    invisible_until: HashMap<RuneId, i64>,
}

impl EphemeralRelayState {
    fn prune(&mut self, now: i64) {
        let total = &mut self.total_bytes;
        self.queues.retain(|_, q| {
            while let Some((_, front)) = q.front() {
                if now.saturating_sub(front.created_at) > EPHEMERAL_RELAY_TTL_SECS {
                    if let Some((_, dropped)) = q.pop_front() {
                        *total = total.saturating_sub(dropped.payload.len());
                    }
                } else {
                    break;
                }
            }
            !q.is_empty()
        });
        let window = EPHEMERAL_RELAY_TTL_SECS * 2;
        self.last_poll.retain(|_, devs| {
            devs.retain(|_, ts| now.saturating_sub(*ts) <= window);
            !devs.is_empty()
        });
        self.invisible_until
            .retain(|_, ts| now.saturating_sub(*ts) <= window);
        // Prune stale device cursors for users with no active presence and no queued packets.
        let active_poll = &self.last_poll;
        let active_queues = &self.queues;
        self.device_cursors
            .retain(|(uid, _), _| active_poll.contains_key(uid) || active_queues.contains_key(uid));
    }

    fn purge_user(&mut self, user: &RuneId) {
        if let Some(q) = self.queues.remove(user) {
            let bytes: usize = q.iter().map(|(_, p)| p.payload.len()).sum();
            self.total_bytes = self.total_bytes.saturating_sub(bytes);
        }
        self.last_poll.remove(user);
        self.invisible_until.remove(user);
        self.device_cursors.retain(|(uid, _), _| uid != user);
    }

    fn set_device_online(&mut self, user: RuneId, device_key: &str, now: i64) {
        self.invisible_until.remove(&user);
        if !self.last_poll.contains_key(&user)
            && self.last_poll.len() >= EPHEMERAL_RELAY_MAX_POLL_ENTRIES
        {
            // Evict oldest user entry to keep RAM strictly bounded.
            if let Some(oldest_user) = self
                .last_poll
                .iter()
                .map(|(u, devs)| (*u, devs.values().copied().max().unwrap_or(0)))
                .min_by_key(|(_, ts)| *ts)
                .map(|(u, _)| u)
            {
                self.last_poll.remove(&oldest_user);
            }
        }
        let devs = self.last_poll.entry(user).or_default();
        if devs.len() >= 16
            && !devs.contains_key(device_key)
            && let Some(old_dev) = devs
                .iter()
                .min_by_key(|(_, ts)| **ts)
                .map(|(k, _)| k.clone())
        {
            devs.remove(&old_dev);
        }
        devs.insert(device_key.to_string(), now);
    }

    fn clear_device_presence(&mut self, user: &RuneId, device_key: Option<&str>, mark_invisible: Option<i64>) {
        match device_key {
            Some(dk) => {
                if let Some(devs) = self.last_poll.get_mut(user) {
                    devs.remove(dk);
                    if devs.is_empty() {
                        self.last_poll.remove(user);
                    }
                }
            }
            None => {
                self.last_poll.remove(user);
            }
        }
        if let Some(now) = mark_invisible {
            // Only suppress voice_active if no other device of this user is actively online!
            if !self.last_poll.contains_key(user) {
                self.invisible_until.insert(*user, now);
            }
        }
    }

    fn is_user_online(&self, user: &RuneId, now: i64) -> bool {
        self.last_poll.get(user).is_some_and(|devs| {
            devs.values()
                .any(|&ts| now.saturating_sub(ts) <= EPHEMERAL_RELAY_ONLINE_WINDOW_SECS)
        })
    }

    fn is_user_invisible(&self, user: &RuneId, now: i64) -> bool {
        !self.is_user_online(user, now)
            && self
                .invisible_until
                .get(user)
                .is_some_and(|&ts| now.saturating_sub(ts) <= EPHEMERAL_RELAY_ONLINE_WINDOW_SECS * 2)
    }
}

/// Public capability & quota summary returned by `GET /v1/info`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NodeInfoResponse {
    pub node_id: NodeId,
    pub relay_mode: RelayMode,
    pub storage_mode: StorageMode,
    pub allow_public_vaults: bool,
    pub accepting_new_guilds: bool,
    pub current_guilds: u64,
    pub max_guilds: u32,
    pub max_inline_event_kb: u32,
    pub max_stored_blob_bytes: u64,
    pub max_vault_size_kb: u64,
    pub blob_ttl_days: u32,
    pub pow_difficulty: u8,
    pub envelope_count: u64,
    pub blob_count: u64,
    pub total_blob_bytes: u64,
    pub vault_count: u64,
    #[serde(default)]
    pub mirror_releases: bool,
    #[serde(default)]
    pub turn_enabled: bool,
    #[serde(default)]
    pub turn_port: Option<u16>,
}

/// Builds canonical signing bytes for authenticating any HTTP or WebSocket request to `rune-node`.
pub fn canonical_auth_bytes(
    method: &str,
    path: &str,
    timestamp: i64,
    body: &[u8],
) -> Vec<u8> {
    let body_hash = Hash32::blake3(body);
    let mut out = Vec::with_capacity(DOMAIN_NODE_AUTH.len() + method.len() + path.len() + 44);
    out.extend_from_slice(DOMAIN_NODE_AUTH);
    out.extend_from_slice(method.as_bytes());
    out.push(b'\n');
    out.extend_from_slice(path.as_bytes());
    out.push(b'\n');
    out.extend_from_slice(&timestamp.to_le_bytes());
    out.push(b'\n');
    out.extend_from_slice(body_hash.as_bytes());
    out
}

/// Verifies a signed client request (clock window + strict Ed25519 signature).
pub fn verify_signed_request(
    pubkey: &PublicKeyBytes,
    timestamp: i64,
    signature: &SignatureBytes,
    method: &str,
    path: &str,
    body: &[u8],
    now: i64,
) -> Result<RuneId, NodeError> {
    if (now - timestamp).abs() > AUTH_MAX_SKEW_SECS {
        return Err(NodeError::Unauthorized(
            "request timestamp outside acceptable clock window".into(),
        ));
    }
    let msg = canonical_auth_bytes(method, path, timestamp, body);
    verify_ed25519(pubkey, &msg, signature)
        .map_err(|_| NodeError::Unauthorized("invalid request signature".into()))?;
    Ok(RuneId(*pubkey))
}

/// Domain separation prefix for v2 signed HTTP requests (binds full path + query + replay nonce).
pub const DOMAIN_NODE_AUTH_V2: &[u8] = b"rune:v2:node-auth:";

/// Builds canonical v2 signing bytes binding method, path+query, timestamp, nonce, and body hash.
pub fn canonical_auth_v2_bytes(
    method: &str,
    path_and_query: &str,
    timestamp: i64,
    nonce: &str,
    body: &[u8],
) -> Vec<u8> {
    let body_hash = Hash32::blake3(body);
    let mut out = Vec::with_capacity(
        DOMAIN_NODE_AUTH_V2.len() + method.len() + path_and_query.len() + nonce.len() + 48,
    );
    out.extend_from_slice(DOMAIN_NODE_AUTH_V2);
    out.extend_from_slice(method.as_bytes());
    out.push(b'\n');
    out.extend_from_slice(path_and_query.as_bytes());
    out.push(b'\n');
    out.extend_from_slice(&timestamp.to_le_bytes());
    out.push(b'\n');
    out.extend_from_slice(nonce.as_bytes());
    out.push(b'\n');
    out.extend_from_slice(body_hash.as_bytes());
    out
}

/// Verifies a v2 signed client request (query-bound + anti-replay nonce).
#[allow(clippy::too_many_arguments)]
pub fn verify_signed_request_v2(
    pubkey: &PublicKeyBytes,
    timestamp: i64,
    nonce: &str,
    signature: &SignatureBytes,
    method: &str,
    path_and_query: &str,
    body: &[u8],
    now: i64,
) -> Result<RuneId, NodeError> {
    if (now - timestamp).abs() > AUTH_MAX_SKEW_SECS {
        return Err(NodeError::Unauthorized(
            "request timestamp outside acceptable clock window".into(),
        ));
    }
    if nonce.is_empty() || nonce.len() > 128 {
        return Err(NodeError::Unauthorized("invalid auth nonce".into()));
    }
    let msg = canonical_auth_v2_bytes(method, path_and_query, timestamp, nonce, body);
    verify_ed25519(pubkey, &msg, signature)
        .map_err(|_| NodeError::Unauthorized("invalid v2 request signature".into()))?;
    Ok(RuneId(*pubkey))
}

/// Lightweight write-through cache for small immutable/versioned `GuildConfig`s only.
///
/// Envelopes and mailboxes are served directly from indexed SQLite WAL + OS page cache (`mmap_size`),
/// eliminating the entire class of RAM hot-cache poisoning and purge-invalidation races.
#[derive(Default)]
struct NodeHotCache {
    guild_configs: HashMap<GuildId, GuildConfig>,
    /// Last Unix timestamp when expired TTL envelopes were shredded on read (throttled to 30s).
    last_ttl_purge_at: i64,
}

const MAX_HOT_GUILDS: usize = 128;
const TTL_PURGE_READ_THROTTLE_SECS: i64 = 30;

/// Transport-agnostic blind Delivery Service + Storage domain layer for `rune-node`.
///
/// Reused by both the `axum` HTTP/WS API (Step 2) and the `iroh` QUIC handler (Step 3).
#[derive(Clone)]
pub struct NodeService {
    config: Arc<NodeConfig>,
    keys: Arc<NodeKeyPair>,
    storage: NodeStorage,
    hub: EventHub,
    ephemeral_relay: Arc<tokio::sync::Mutex<EphemeralRelayState>>,
    live_voice: Arc<tokio::sync::Mutex<LiveVoiceState>>,
    hot_cache: Arc<tokio::sync::Mutex<NodeHotCache>>,
    http_replay_cache: Arc<tokio::sync::Mutex<HashMap<Hash32, i64>>>,
    release_cache: Option<Arc<ReleaseCache>>,
    trusted_release_keys: Arc<Vec<TrustedReleaseKey>>,
    turn_runtime: Arc<std::sync::RwLock<Option<TurnRuntimeInfo>>>,
}

impl NodeService {
    pub fn new(config: NodeConfig, keys: NodeKeyPair, storage: NodeStorage) -> Self {
        let release_cache = if config.node.mirror_releases {
            ReleaseCache::open(config.releases_dir()).ok().map(Arc::new)
        } else {
            None
        };
        Self {
            config: Arc::new(config),
            keys: Arc::new(keys),
            storage,
            hub: EventHub::new(),
            ephemeral_relay: Arc::new(tokio::sync::Mutex::new(EphemeralRelayState::default())),
            live_voice: Arc::new(tokio::sync::Mutex::new(LiveVoiceState::default())),
            hot_cache: Arc::new(tokio::sync::Mutex::new(NodeHotCache::default())),
            http_replay_cache: Arc::new(tokio::sync::Mutex::new(HashMap::new())),
            release_cache,
            trusted_release_keys: Arc::new(builtin_trusted_keys()),
            turn_runtime: Arc::new(std::sync::RwLock::new(None)),
        }
    }

    /// Attaches (or clears) the active embedded STUN/TURN runtime metadata for `/v1/voice/ice`.
    pub fn set_turn_runtime(&self, runtime: Option<TurnRuntimeInfo>) {
        if let Ok(mut guard) = self.turn_runtime.write() {
            *guard = runtime;
        }
    }

    pub fn with_turn_runtime(self, runtime: TurnRuntimeInfo) -> Self {
        self.set_turn_runtime(Some(runtime));
        self
    }

    /// Enforces bounded anti-replay protection for v2 signed HTTP requests carrying `x-rune-nonce`.
    pub async fn record_http_replay_nonce(
        &self,
        pubkey: &PublicKeyBytes,
        nonce: &str,
        timestamp: i64,
        now: i64,
    ) -> Result<(), NodeError> {
        let mut key_in = Vec::with_capacity(32 + nonce.len());
        key_in.extend_from_slice(pubkey.as_bytes());
        key_in.extend_from_slice(nonce.as_bytes());
        let key = Hash32::blake3(&key_in);

        let mut cache = self.http_replay_cache.lock().await;
        let cutoff = now - AUTH_MAX_SKEW_SECS - 1;
        if cache.len() >= MAX_HTTP_REPLAY_ENTRIES {
            cache.retain(|_, ts| *ts >= cutoff);
        }
        if cache.contains_key(&key) {
            return Err(NodeError::Unauthorized("replayed request nonce rejected".into()));
        }
        if cache.len() >= MAX_HTTP_REPLAY_ENTRIES {
            let mut by_ts: Vec<(Hash32, i64)> = cache.iter().map(|(k, v)| (*k, *v)).collect();
            by_ts.sort_by_key(|(_, ts)| *ts);
            for (old_k, _) in by_ts.into_iter().take(MAX_HTTP_REPLAY_ENTRIES / 4) {
                cache.remove(&old_k);
            }
        }
        cache.insert(key, timestamp);
        Ok(())
    }

    /// Overrides the trusted Ed25519 release signing keys (primarily for tests & private forks).
    pub fn with_trusted_release_keys(mut self, keys: Vec<TrustedReleaseKey>) -> Self {
        self.trusted_release_keys = Arc::new(keys);
        self
    }

    pub fn config(&self) -> &NodeConfig {
        &self.config
    }

    pub fn node_id(&self) -> NodeId {
        self.keys.node_id()
    }

    pub fn storage(&self) -> &NodeStorage {
        &self.storage
    }

    pub fn hub(&self) -> &EventHub {
        &self.hub
    }

    fn ensure_storage_enabled(&self) -> Result<(), NodeError> {
        if matches!(self.config.storage.mode, StorageMode::Off) {
            return Err(NodeError::ServiceUnavailable(
                "storage role is disabled on this node".into(),
            ));
        }
        Ok(())
    }

    async fn ensure_not_tombstoned(&self, user: &RuneId) -> Result<(), NodeError> {
        if self.storage.get_account_tombstone(user).await?.is_some() {
            return Err(NodeError::AccountDeleted);
        }
        Ok(())
    }

    /// Checks whether `requester` is permitted to perform write/host operations according to `storage.mode`.
    fn check_node_admission(
        &self,
        requester: &RuneId,
        ticket: Option<&NodeAccessTicket>,
        now: i64,
    ) -> Result<(), NodeError> {
        self.ensure_storage_enabled()?;
        if self.config.is_owner(requester) {
            return Ok(());
        }
        match self.config.storage.mode {
            StorageMode::Public => Ok(()),
            StorageMode::Off => Err(NodeError::ServiceUnavailable(
                "storage role is disabled".into(),
            )),
            StorageMode::Private | StorageMode::InviteOnly => {
                let Some(t) = ticket else {
                    return Err(NodeError::Forbidden(
                        "private/invite-only node requires owner identity or valid NodeAccessTicket"
                            .into(),
                    ));
                };
                verify_node_access_ticket(
                    t,
                    &self.node_id(),
                    &self.config.node.owners,
                    requester,
                    now,
                )
                .map_err(|e| NodeError::Forbidden(e.to_string()))
            }
        }
    }

    /// Publicly exposed admission guard for WebSocket authentication (`Private`/`InviteOnly` nodes).
    pub fn check_ws_admission(
        &self,
        requester: &RuneId,
        ticket: Option<&NodeAccessTicket>,
        now: i64,
    ) -> Result<(), NodeError> {
        if self.config.is_owner(requester) {
            return Ok(());
        }
        if matches!(self.config.relay.mode, RelayMode::Public)
            || matches!(self.config.storage.mode, StorageMode::Public)
        {
            return Ok(());
        }
        if matches!(
            self.config.storage.mode,
            StorageMode::Private | StorageMode::InviteOnly
        ) || matches!(self.config.relay.mode, RelayMode::Private)
        {
            let Some(t) = ticket else {
                return Err(NodeError::Forbidden(
                    "private/invite-only node requires owner identity or valid NodeAccessTicket"
                        .into(),
                ));
            };
            verify_node_access_ticket(
                t,
                &self.node_id(),
                &self.config.node.owners,
                requester,
                now,
            )
            .map_err(|e| NodeError::Forbidden(e.to_string()))?;
        }
        Ok(())
    }

    pub async fn info(&self) -> Result<NodeInfoResponse, NodeError> {
        let stats: StorageStats = self.storage.stats().await?;
        let accepting_new_guilds = !matches!(self.config.storage.mode, StorageMode::Off)
            && stats.guild_count < u64::from(self.config.storage.max_guilds);
        let (turn_enabled, turn_port) = self
            .turn_runtime
            .read()
            .ok()
            .and_then(|g| g.as_ref().map(|r| (true, Some(r.public_port))))
            .unwrap_or((false, None));
        Ok(NodeInfoResponse {
            node_id: self.node_id(),
            relay_mode: self.config.relay.mode,
            storage_mode: self.config.storage.mode,
            allow_public_vaults: self.config.storage.allow_public_vaults,
            accepting_new_guilds,
            current_guilds: stats.guild_count,
            max_guilds: self.config.storage.max_guilds,
            max_inline_event_kb: self.config.storage.max_inline_event_kb,
            max_stored_blob_bytes: self.config.storage.max_stored_blob_bytes.as_bytes(),
            max_vault_size_kb: self.config.storage.max_vault_size_kb,
            blob_ttl_days: self.config.storage.blob_ttl_days,
            pow_difficulty: self.config.storage.pow_difficulty,
            envelope_count: stats.envelope_count,
            blob_count: stats.blob_count,
            total_blob_bytes: stats.total_blob_bytes,
            vault_count: stats.vault_count,
            mirror_releases: self.config.node.mirror_releases,
            turn_enabled,
            turn_port,
        })
    }

    // -------------------------------------------------------------------------
    // GuildConfig (two-sided validation: genesis & transition chain)
    // -------------------------------------------------------------------------

    pub async fn submit_guild_config(
        &self,
        config: GuildConfig,
        ticket: Option<&NodeAccessTicket>,
        now: i64,
    ) -> Result<GuildConfig, NodeError> {
        self.ensure_storage_enabled()?;
        self.ensure_not_tombstoned(&config.signed_by).await?;

        let existing = self.storage.get_latest_guild_config(&config.guild_id).await?;
        let enforce_max_guilds = match existing {
            None => {
                // Verify cryptographic genesis signature FIRST before admission or quota checks.
                verify_genesis_guild_config(&config)?;
                // New guild genesis: check node admission & atomic max_guilds quota.
                self.check_node_admission(&config.owner_pubkey, ticket, now)?;
                if self.config.is_owner(&config.owner_pubkey) {
                    None
                } else {
                    Some(self.config.storage.max_guilds)
                }
            }
            Some(prev) => {
                verify_guild_config_transition(&prev, &config)?;
                None
            }
        };

        self.storage
            .put_guild_config_checked(&config, enforce_max_guilds)
            .await?;
        {
            let mut cache = self.hot_cache.lock().await;
            if cache.guild_configs.len() >= MAX_HOT_GUILDS
                && !cache.guild_configs.contains_key(&config.guild_id)
                && let Some(evict_id) = cache.guild_configs.keys().next().copied()
            {
                cache.guild_configs.remove(&evict_id);
            }
            let should_insert = cache
                .guild_configs
                .get(&config.guild_id)
                .is_none_or(|existing| config.version >= existing.version);
            if should_insert {
                cache.guild_configs.insert(config.guild_id, config.clone());
            }
        }
        self.hub
            .publish_guild(
                &config.guild_id,
                NodePushEvent::GuildConfigUpdated {
                    guild_id: config.guild_id,
                    version: config.version,
                },
            )
            .await;
        Ok(config)
    }

    async fn load_guild_config_cached(&self, guild_id: &GuildId) -> Result<Option<GuildConfig>, NodeError> {
        if let Some(hit) = self.hot_cache.lock().await.guild_configs.get(guild_id).cloned() {
            return Ok(Some(hit));
        }
        let loaded = self.storage.get_latest_guild_config(guild_id).await?;
        if let Some(ref cfg) = loaded {
            let mut cache = self.hot_cache.lock().await;
            if cache.guild_configs.len() >= MAX_HOT_GUILDS
                && !cache.guild_configs.contains_key(guild_id)
                && let Some(evict_id) = cache.guild_configs.keys().next().copied()
            {
                cache.guild_configs.remove(&evict_id);
            }
            // Monotonic version guard: never overwrite a newer cached config with an older read snapshot.
            let should_insert = cache
                .guild_configs
                .get(guild_id)
                .is_none_or(|existing| cfg.version >= existing.version);
            if should_insert {
                cache.guild_configs.insert(*guild_id, cfg.clone());
            }
        }
        Ok(loaded)
    }

    pub async fn get_latest_guild_config(
        &self,
        guild_id: &GuildId,
        requester: Option<&RuneId>,
        ticket: Option<&NodeAccessTicket>,
        now: i64,
    ) -> Result<GuildConfig, NodeError> {
        self.ensure_storage_enabled()?;
        if let Some(u) = requester {
            self.ensure_not_tombstoned(u).await?;
        }
        let cfg = self
            .load_guild_config_cached(guild_id)
            .await?
            .ok_or_else(|| NodeError::NotFound("guild config not found".into()))?;

        // Public guilds expose their config (needed for External Commit);
        // Private guilds strictly require guild membership (or node owner) even on Public nodes!
        match cfg.join_policy {
            JoinPolicy::Public => {}
            JoinPolicy::Private => {
                let user = requester.ok_or_else(|| {
                    NodeError::Unauthorized("authentication required for private guild".into())
                })?;
                if cfg.is_banned(user) {
                    return Err(NodeError::Forbidden("user is banned from guild".into()));
                }
                if !cfg.is_member(user) && !self.config.is_owner(user) {
                    return Err(NodeError::Forbidden(
                        "not a member of private guild".into(),
                    ));
                }
            }
            JoinPolicy::Knock => {
                let user = requester.ok_or_else(|| {
                    NodeError::Unauthorized("authentication required for knock guild".into())
                })?;
                if cfg.is_banned(user) {
                    return Err(NodeError::Forbidden("user is banned from guild".into()));
                }
                if !cfg.is_member(user) && !self.config.is_owner(user) {
                    self.check_node_admission(user, ticket, now)?;
                }
            }
        }

        Ok(cfg)
    }

    /// Returns all signed `GuildConfig` versions strictly newer than `after_version` in ascending order
    /// so clients catching up across multiple admin edits can cryptographically verify the entire chain!
    pub async fn get_guild_config_history(
        &self,
        guild_id: &GuildId,
        after_version: u64,
        requester: Option<&RuneId>,
        ticket: Option<&NodeAccessTicket>,
        now: i64,
    ) -> Result<Vec<GuildConfig>, NodeError> {
        let _latest = self
            .get_latest_guild_config(guild_id, requester, ticket, now)
            .await?;
        self.storage
            .get_guild_config_history(guild_id, after_version)
            .await
    }

    // -------------------------------------------------------------------------
    // Strictly RAM-Only Live Voice Rooms & WebRTC Signaling (ZERO disk writes!)
    // -------------------------------------------------------------------------

    /// Mints short-lived HMAC-authenticated STUN/TURN ICE server credentials from this node's
    /// embedded TURN server for authenticated WebRTC callers.
    pub async fn issue_voice_ice_servers(
        &self,
        requester: &RuneId,
        room_id: Option<&str>,
        ticket: Option<&NodeAccessTicket>,
        now: i64,
    ) -> Result<Vec<IceServerCredential>, NodeError> {
        if matches!(self.config.relay.mode, RelayMode::Off) {
            return Ok(Vec::new());
        }
        self.ensure_not_tombstoned(requester).await?;

        if !matches!(self.config.relay.mode, RelayMode::Public) && !self.config.is_owner(requester)
        {
            let mut authorized_via_guild = false;
            if let Some(rid) = room_id
                && let Some(rest) = rid.strip_prefix("voice:guild:")
                && let Some((guild_hex, _)) = rest.split_once(':')
                && let Ok(pk) = PublicKeyBytes::from_hex(guild_hex)
                && let Some(cfg) = self.load_guild_config_cached(&GuildId(pk)).await?
            {
                if cfg.is_banned(requester) {
                    return Err(NodeError::Forbidden("user is banned from guild".into()));
                }
                // On private nodes (which may allow private/Tailscale peers), NEVER grant TURN
                // access to strangers solely via `JoinPolicy::Public` — require explicit membership!
                if cfg.is_member(requester) {
                    authorized_via_guild = true;
                }
            }
            if !authorized_via_guild {
                self.check_node_admission(requester, ticket, now)?;
            }
        }

        let runtime = self
            .turn_runtime
            .read()
            .ok()
            .and_then(|g| g.clone());
        match runtime {
            Some(info) => info.issue_ice_servers_for_user(self.node_id().0.to_hex(), Some(requester)),
            None => Ok(Vec::new()),
        }
    }

    pub async fn update_voice_room_state(
        &self,
        requester: &RuneId,
        state: VoiceState,
        ticket: Option<&NodeAccessTicket>,
        now: i64,
    ) -> Result<(), NodeError> {
        if matches!(self.config.relay.mode, RelayMode::Off)
            && matches!(self.config.storage.mode, StorageMode::Off)
        {
            return Err(NodeError::ServiceUnavailable(
                "voice signaling is disabled on this node".into(),
            ));
        }
        self.ensure_not_tombstoned(requester).await?;
        if state.rune_id != *requester {
            return Err(NodeError::Forbidden(
                "VoiceState rune_id must match authenticated requester".into(),
            ));
        }
        if state.room_id.is_empty() || state.room_id.len() > 256 {
            return Err(NodeError::BadRequest(
                "room_id must be 1..=256 bytes".into(),
            ));
        }
        verify_voice_state(&state)?;

        // If this is a guild voice room (`voice:guild:<guild_hex>:<channel_id>`), enforce guild
        // membership, ban, `SPEAK`, and channel-level role access (`can_access_channel`)!
        if let Some(rest) = state.room_id.strip_prefix("voice:guild:")
            && let Some((guild_hex, chan_part)) = rest.split_once(':')
            && let Ok(pk) = PublicKeyBytes::from_hex(guild_hex)
            && let Some(cfg) = self.load_guild_config_cached(&GuildId(pk)).await?
        {
            if cfg.is_banned(requester) {
                return Err(NodeError::Forbidden("user is banned from guild".into()));
            }
            if !matches!(cfg.join_policy, JoinPolicy::Public)
                && !cfg.is_member(requester)
                && !self.config.is_owner(requester)
            {
                return Err(NodeError::Forbidden("not a member of private guild".into()));
            }
            if state.active {
                if !cfg.has_permission(requester, RolePermissions::SPEAK)
                    && !self.config.is_owner(requester)
                {
                    return Err(NodeError::Forbidden(
                        "member lacks SPEAK permission in guild".into(),
                    ));
                }
                if let Ok(chan_uuid) = uuid::Uuid::parse_str(chan_part) {
                    let chan_id = ChannelId(chan_uuid);
                    if cfg.channels.contains_key(&chan_id)
                        && !matches!(cfg.join_policy, JoinPolicy::Public)
                        && !cfg.can_access_channel(requester, &chan_id)
                        && !self.config.is_owner(requester)
                    {
                        return Err(NodeError::Forbidden(
                            "member lacks access to this restricted voice channel".into(),
                        ));
                    }
                }
            }
        } else if matches!(
            self.config.storage.mode,
            StorageMode::Private | StorageMode::InviteOnly
        ) && !matches!(self.config.relay.mode, RelayMode::Public)
            && !self.config.is_owner(requester)
        {
            self.check_node_admission(requester, ticket, now)?;
        }

        let push_state = state.clone();
        let guild_id_for_push = state
            .room_id
            .strip_prefix("voice:guild:")
            .and_then(|rest| rest.split_once(':'))
            .and_then(|(guild_hex, _)| PublicKeyBytes::from_hex(guild_hex).ok())
            .map(GuildId);

        let mut departed_rooms: Vec<(String, rune_proto::DeviceId)> = Vec::new();
        let mut applied = true;

        let mut live = self.live_voice.lock().await;
        live.prune(now);

        if state.active {
            // Single-room presence per user: remove from any previous room on this node and
            // publish an authoritative `VoicePeerDisconnected` to subscribers of the previous room
            // (never mutating a signed `VoiceState` with an invalid signature!).
            for (rid, peers) in live.rooms.iter_mut() {
                if rid != &state.room_id
                    && let Some((prev_st, _)) = peers.remove(requester)
                {
                    departed_rooms.push((rid.clone(), prev_st.device_id));
                }
            }
            live.rooms.retain(|_, peers| !peers.is_empty());
            if !live.rooms.contains_key(&state.room_id) && live.rooms.len() >= VOICE_MAX_ROOMS {
                return Err(NodeError::QuotaExceeded(
                    "node voice room capacity reached".into(),
                ));
            }
            let room = live.rooms.entry(state.room_id.clone()).or_default();
            if !room.contains_key(requester) && room.len() >= VOICE_MAX_PEERS_PER_ROOM {
                return Err(NodeError::QuotaExceeded(
                    "voice room peer capacity reached".into(),
                ));
            }
            if let Some((existing, existing_ts)) = room.get(requester)
                && state.session_seq <= existing.session_seq
                && now.saturating_sub(*existing_ts) <= VOICE_STATE_TTL_SECS
            {
                applied = false;
            } else {
                room.insert(*requester, (state, now));
            }
        } else {
            // Only remove the active voice slot if the leaving device owns it (or session_seq
            // is strictly newer from the same device) — prevents an old device's disconnect after
            // multi-device transfer from kicking the newly active device!
            if let Some(room) = live.rooms.get_mut(&state.room_id)
                && let Some((existing, _)) = room.get(requester)
            {
                if existing.device_id == state.device_id
                    && state.session_seq >= existing.session_seq
                {
                    room.remove(requester);
                } else {
                    applied = false;
                }
            }
            live.rooms.retain(|_, peers| !peers.is_empty());
        }
        live.rebuild_active_users();
        drop(live);

        for (old_rid, dep_dev_id) in departed_rooms {
            let dep_ev = NodePushEvent::VoicePeerDisconnected {
                room_id: old_rid.clone(),
                rune_id: *requester,
                device_id: dep_dev_id,
                timestamp: now,
            };
            self.hub.publish_voice_room(&old_rid, dep_ev.clone()).await;
            if let Some(old_gid) = old_rid
                .strip_prefix("voice:guild:")
                .and_then(|rest| rest.split_once(':'))
                .and_then(|(ghex, _)| PublicKeyBytes::from_hex(ghex).ok())
                .map(GuildId)
            {
                self.hub.publish_guild(&old_gid, dep_ev).await;
            }
        }

        if applied {
            let ev = NodePushEvent::VoiceStateUpdated {
                state: push_state.clone(),
            };
            self.hub.publish_voice_room(&push_state.room_id, ev.clone()).await;
            if let Some(gid) = guild_id_for_push {
                self.hub.publish_guild(&gid, ev).await;
            }
        }
        Ok(())
    }

    /// Removes any active voice room slot held by `(user, device_hex)` when their WebSocket drops,
    /// publishing an authoritative `VoicePeerDisconnected` so abruptly disconnected tabs/apps never
    /// leave ghost peers (and never emit invalidly-mutated signed `VoiceState` packets!).
    pub async fn clear_ws_device_voice(&self, user: &RuneId, device_key: &str, now: i64) {
        let mut departed: Vec<(String, rune_proto::DeviceId)> = Vec::new();
        {
            let mut live = self.live_voice.lock().await;
            for (rid, peers) in live.rooms.iter_mut() {
                let matches_device = peers.get(user).is_some_and(|(st, _)| {
                    st.device_id.0.to_hex().eq_ignore_ascii_case(device_key)
                });
                if matches_device
                    && let Some((st, _)) = peers.remove(user)
                {
                    departed.push((rid.clone(), st.device_id));
                }
            }
            if !departed.is_empty() {
                live.rooms.retain(|_, peers| !peers.is_empty());
                live.rebuild_active_users();
            }
        }
        for (rid, dev_id) in departed {
            let ev = NodePushEvent::VoicePeerDisconnected {
                room_id: rid.clone(),
                rune_id: *user,
                device_id: dev_id,
                timestamp: now,
            };
            self.hub.publish_voice_room(&rid, ev.clone()).await;
            if let Some(gid) = rid
                .strip_prefix("voice:guild:")
                .and_then(|rest| rest.split_once(':'))
                .and_then(|(ghex, _)| PublicKeyBytes::from_hex(ghex).ok())
                .map(GuildId)
            {
                self.hub.publish_guild(&gid, ev).await;
            }
        }
    }

    pub async fn get_room_voice_states(
        &self,
        requester: &RuneId,
        room_id: &str,
        now: i64,
    ) -> Result<Vec<VoiceState>, NodeError> {
        self.get_room_voice_states_with_ticket(requester, room_id, None, now)
            .await
    }

    pub async fn get_room_voice_states_with_ticket(
        &self,
        requester: &RuneId,
        room_id: &str,
        ticket: Option<&NodeAccessTicket>,
        now: i64,
    ) -> Result<Vec<VoiceState>, NodeError> {
        self.ensure_not_tombstoned(requester).await?;
        if let Some(rest) = room_id.strip_prefix("voice:guild:")
            && let Some((guild_hex, _)) = rest.split_once(':')
            && let Ok(pk) = PublicKeyBytes::from_hex(guild_hex)
            && let Some(cfg) = self.load_guild_config_cached(&GuildId(pk)).await?
        {
            if cfg.is_banned(requester) {
                return Err(NodeError::Forbidden("user is banned from guild".into()));
            }
            if !matches!(cfg.join_policy, JoinPolicy::Public)
                && !cfg.is_member(requester)
                && !self.config.is_owner(requester)
            {
                return Err(NodeError::Forbidden("not a member of private guild".into()));
            }
        } else if matches!(
            self.config.storage.mode,
            StorageMode::Private | StorageMode::InviteOnly
        ) && !matches!(self.config.relay.mode, RelayMode::Public)
            && !self.config.is_owner(requester)
        {
            self.check_node_admission(requester, ticket, now)?;
        }
        let mut live = self.live_voice.lock().await;
        live.prune(now);
        let states = live
            .rooms
            .get(room_id)
            .map(|peers| peers.values().map(|(s, _)| s.clone()).collect())
            .unwrap_or_default();
        Ok(states)
    }

    pub async fn get_guild_voice_states(
        &self,
        requester: &RuneId,
        guild_id: &GuildId,
        now: i64,
    ) -> Result<Vec<VoiceState>, NodeError> {
        self.ensure_not_tombstoned(requester).await?;
        let cfg = self
            .storage
            .get_latest_guild_config(guild_id)
            .await?
            .ok_or_else(|| NodeError::NotFound("guild not found".into()))?;
        if cfg.is_banned(requester) {
            return Err(NodeError::Forbidden("user is banned from guild".into()));
        }
        if !matches!(cfg.join_policy, JoinPolicy::Public)
            && !cfg.is_member(requester)
            && !self.config.is_owner(requester)
        {
            return Err(NodeError::Forbidden("not a member of private guild".into()));
        }

        let prefix = format!("voice:guild:{}:", guild_id.0.to_hex());
        let chan_ids: std::collections::HashSet<String> =
            cfg.channels.keys().map(|c| c.0.to_string()).collect();

        let mut live = self.live_voice.lock().await;
        live.prune(now);
        let mut out = Vec::new();
        for (rid, peers) in &live.rooms {
            if rid.starts_with(&prefix) || chan_ids.contains(rid) {
                for (st, _) in peers.values() {
                    if st.active {
                        out.push(st.clone());
                    }
                }
            }
        }
        Ok(out)
    }

    pub async fn push_call_signal(
        &self,
        requester: &RuneId,
        room_id: String,
        target: RuneId,
        signal_json: String,
        now: i64,
    ) -> Result<(), NodeError> {
        self.push_call_signal_with_ticket(requester, room_id, target, signal_json, None, now)
            .await
    }

    pub async fn push_call_signal_with_ticket(
        &self,
        requester: &RuneId,
        room_id: String,
        target: RuneId,
        signal_json: String,
        ticket: Option<&NodeAccessTicket>,
        now: i64,
    ) -> Result<(), NodeError> {
        self.ensure_not_tombstoned(requester).await?;
        self.ensure_not_tombstoned(&target).await?;
        if room_id.is_empty() || room_id.len() > 256 {
            return Err(NodeError::BadRequest(
                "room_id must be 1..=256 bytes".into(),
            ));
        }
        if signal_json.len() > CALL_SIGNAL_MAX_BYTES {
            return Err(NodeError::BlobTooLarge {
                size: signal_json.len() as u64,
                max_allowed: CALL_SIGNAL_MAX_BYTES as u64,
            });
        }
        if let Some(rest) = room_id.strip_prefix("voice:guild:")
            && let Some((guild_hex, _)) = rest.split_once(':')
            && let Ok(pk) = PublicKeyBytes::from_hex(guild_hex)
            && let Some(cfg) = self.load_guild_config_cached(&GuildId(pk)).await?
        {
            if cfg.is_banned(requester) {
                return Err(NodeError::Forbidden("user is banned from guild".into()));
            }
            if !matches!(cfg.join_policy, JoinPolicy::Public)
                && !cfg.is_member(requester)
                && !self.config.is_owner(requester)
            {
                return Err(NodeError::Forbidden("not a member of private guild".into()));
            }
        } else if matches!(self.config.relay.mode, RelayMode::Private)
            && !self.config.is_owner(requester)
            && !self.config.node.owners.is_empty()
        {
            let Some(t) = ticket else {
                return Err(NodeError::Forbidden(
                    "private relay requires owner identity or valid NodeAccessTicket".into(),
                ));
            };
            verify_node_access_ticket(t, &self.node_id(), &self.config.node.owners, requester, now)
                .map_err(|e| NodeError::Forbidden(e.to_string()))?;
        }
        let mut live = self.live_voice.lock().await;
        live.prune(now);
        if !live.signals.contains_key(&target) && live.signals.len() >= CALL_SIGNAL_MAX_USERS {
            return Err(NodeError::QuotaExceeded(
                "node call signaling capacity reached".into(),
            ));
        }
        let incoming_len = signal_json.len();
        if live.total_signal_bytes.saturating_add(incoming_len) > CALL_SIGNAL_MAX_TOTAL_BYTES {
            return Err(NodeError::QuotaExceeded(
                "node call signaling RAM budget reached".into(),
            ));
        }
        let mut dropped_bytes = 0usize;
        let q = live.signals.entry(target).or_default();
        // Per-sender fairness cap: prefer evicting low-priority `ice` trickle candidates before
        // ever dropping SDP `offer`/`answer` or call lifecycle packets!
        let is_ice_pkt = |p: &CallSignalPacket| p.signal_json.contains("\"kind\":\"ice\"");
        let sender_count = q.iter().filter(|p| p.sender == *requester).count();
        if sender_count >= CALL_SIGNAL_MAX_PER_SENDER {
            let evict_idx = q
                .iter()
                .position(|p| p.sender == *requester && is_ice_pkt(p))
                .or_else(|| q.iter().position(|p| p.sender == *requester));
            if let Some(idx) = evict_idx
                && let Some(dropped) = q.remove(idx)
            {
                dropped_bytes = dropped_bytes.saturating_add(dropped.signal_json.len());
            }
        }
        if q.len() >= CALL_SIGNAL_MAX_PER_USER {
            let evict_idx = q.iter().position(is_ice_pkt).unwrap_or(0);
            if let Some(dropped) = q.remove(evict_idx) {
                dropped_bytes = dropped_bytes.saturating_add(dropped.signal_json.len());
            }
        }
        let pkt = CallSignalPacket {
            sender: *requester,
            room_id,
            signal_json,
            created_at: now,
        };
        q.push_back(pkt.clone());
        live.total_signal_bytes = live
            .total_signal_bytes
            .saturating_sub(dropped_bytes)
            .saturating_add(incoming_len);
        drop(live);

        // Push immediately to connected WS clients (`< 30 ms` signaling latency!).
        self.hub
            .publish_user(&target, NodePushEvent::CallSignal { packet: pkt })
            .await;
        Ok(())
    }

    pub async fn poll_call_signals(
        &self,
        requester: &RuneId,
        room_id: Option<&str>,
        now: i64,
    ) -> Result<Vec<CallSignalPacket>, NodeError> {
        self.ensure_not_tombstoned(requester).await?;
        let mut live = self.live_voice.lock().await;
        live.prune(now);
        let filter_room = room_id.filter(|r| !r.is_empty() && *r != "*");
        let Some(q) = live.signals.get_mut(requester) else {
            return Ok(Vec::new());
        };
        let out = if let Some(rid) = filter_room {
            let mut matched = Vec::new();
            let mut remaining = VecDeque::new();
            while let Some(pkt) = q.pop_front() {
                if pkt.room_id == rid {
                    matched.push(pkt);
                } else {
                    remaining.push_back(pkt);
                }
            }
            *q = remaining;
            matched
        } else {
            q.drain(..).collect()
        };
        let drained_bytes: usize = out.iter().map(|p| p.signal_json.len()).sum();
        if q.is_empty() {
            live.signals.remove(requester);
        }
        live.total_signal_bytes = live.total_signal_bytes.saturating_sub(drained_bytes);
        Ok(out)
    }

    // -------------------------------------------------------------------------
    // Blind Envelopes & Authorized Deletion (Tombstone)
    // -------------------------------------------------------------------------

    pub async fn submit_envelope(
        &self,
        requester: &RuneId,
        env: Envelope,
        now: i64,
    ) -> Result<Envelope, NodeError> {
        self.ensure_storage_enabled()?;
        self.ensure_not_tombstoned(requester).await?;

        if env.expires_at.is_some_and(|exp| exp <= now) {
            return Err(NodeError::BadRequest(
                "envelope expires_at is already in the past".into(),
            ));
        }

        let max_inline = (self.config.storage.max_inline_event_kb as usize)
            .saturating_mul(1024)
            .saturating_add(MLS_ENVELOPE_FRAMING_OVERHEAD);
        if env.ciphertext.len() > max_inline {
            return Err(NodeError::BlobTooLarge {
                size: env.ciphertext.len() as u64,
                max_allowed: max_inline as u64,
            });
        }

        let cfg = self
            .load_guild_config_cached(&env.guild_id)
            .await?
            .ok_or_else(|| NodeError::NotFound("guild not found".into()))?;

        if cfg.is_banned(requester) {
            return Err(NodeError::Forbidden("user is banned from guild".into()));
        }

        // Normally sender_pubkey must equal requester; authorized guild admins (`MANAGE_CONFIG`)
        // may also reseed cached historical envelopes during seamless guild node migration.
        if env.sender_pubkey != *requester
            && !cfg.has_permission(requester, RolePermissions::MANAGE_CONFIG)
        {
            return Err(NodeError::Forbidden(
                "envelope sender_pubkey must match authenticated requester".into(),
            ));
        }

        match env.kind {
            EnvelopeKind::MlsApplication | EnvelopeKind::MlsProposal => {
                if !cfg.has_permission(requester, RolePermissions::WRITE) {
                    return Err(NodeError::Forbidden(
                        "member lacks WRITE permission in guild".into(),
                    ));
                }
            }
            EnvelopeKind::MlsCommit => {
                // Only guild admins/moderators (MANAGE_CONFIG / KICK_BAN / CREATE_INVITE) may submit
                // MLS Commits in Private/Knock guilds; Public guilds also allow non-banned External Commits.
                let allowed_admin = cfg.has_permission(requester, RolePermissions::MANAGE_CONFIG)
                    || cfg.has_permission(requester, RolePermissions::KICK_BAN)
                    || cfg.has_permission(requester, RolePermissions::CREATE_INVITE)
                    || self.config.is_owner(requester);
                let allowed_public_external_commit = matches!(cfg.join_policy, JoinPolicy::Public);
                if !allowed_admin && !allowed_public_external_commit {
                    return Err(NodeError::Forbidden(
                        "not authorized to submit MLS commit to this guild".into(),
                    ));
                }
            }
            EnvelopeKind::GuildConfigUpdate | EnvelopeKind::Tombstone => {
                return Err(NodeError::BadRequest(
                    "use dedicated config/delete endpoints for config updates and tombstones"
                        .into(),
                ));
            }
        }

        let mut to_store = env;
        to_store.created_at = now;
        let saved = self.storage.append_envelope(to_store).await?;

        self.hub
            .publish_guild(
                &saved.guild_id,
                NodePushEvent::Envelope {
                    envelope: saved.clone(),
                },
            )
            .await;

        Ok(saved)
    }

    pub async fn fetch_envelopes(
        &self,
        requester: &RuneId,
        guild_id: &GuildId,
        after_seq: u64,
        limit: u32,
    ) -> Result<Vec<Envelope>, NodeError> {
        self.ensure_storage_enabled()?;
        self.ensure_not_tombstoned(requester).await?;

        let cfg = self
            .load_guild_config_cached(guild_id)
            .await?
            .ok_or_else(|| NodeError::NotFound("guild not found".into()))?;

        if cfg.is_banned(requester) {
            return Err(NodeError::Forbidden("user is banned from guild".into()));
        }
        if !matches!(cfg.join_policy, JoinPolicy::Public)
            && !cfg.is_member(requester)
            && !self.config.is_owner(requester)
        {
            return Err(NodeError::Forbidden("not a member of private guild".into()));
        }

        // Throttle background TTL shredding on reads to once every 30s.
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        let need_purge = {
            let mut cache = self.hot_cache.lock().await;
            if now.saturating_sub(cache.last_ttl_purge_at) >= TTL_PURGE_READ_THROTTLE_SECS {
                cache.last_ttl_purge_at = now;
                true
            } else {
                false
            }
        };
        if need_purge {
            let _ = self.storage.purge_expired_envelopes(now).await?;
        }

        let mut rows = self.storage.fetch_envelopes(guild_id, after_seq, limit).await?;
        // Convert any in-flight expired TTL envelopes (when background purge is throttled) into
        // Tombstones IN PLACE instead of dropping them out of the page, preserving `rows.len()`
        // so client pagination loops (`batch_len == PAGE_LIMIT`) NEVER terminate early!
        for env in &mut rows {
            if env.expires_at.is_some_and(|exp| exp <= now) {
                env.kind = EnvelopeKind::Tombstone;
                env.ciphertext.clear();
                env.expires_at = None;
            }
        }
        Ok(rows)
    }

    /// Explicitly shreds expired TTL envelopes (also called on read and by background timers).
    pub async fn purge_expired_envelopes(&self, now: i64) -> Result<u64, NodeError> {
        self.ensure_storage_enabled()?;
        self.storage.purge_expired_envelopes(now).await
    }

    pub async fn delete_envelope(&self, del: EnvelopeDelete) -> Result<(), NodeError> {
        self.ensure_storage_enabled()?;
        self.ensure_not_tombstoned(&del.requested_by).await?;

        let cfg = self
            .load_guild_config_cached(&del.guild_id)
            .await?
            .ok_or_else(|| NodeError::NotFound("guild not found".into()))?;

        let existing = self
            .storage
            .get_envelope_by_msg_id(&del.guild_id, &del.target_msg_id)
            .await?
            .ok_or_else(|| NodeError::NotFound("target message not found".into()))?;

        verify_envelope_delete(&del, &existing.sender_pubkey, &cfg)?;

        self.storage
            .tombstone_envelope(
                &del.guild_id,
                &del.target_msg_id,
                &del.requested_by,
                del.deleted_at,
            )
            .await?;

        self.hub
            .publish_guild(
                &del.guild_id,
                NodePushEvent::EnvelopeDeleted {
                    guild_id: del.guild_id,
                    msg_id: del.target_msg_id,
                    deleted_by: del.requested_by,
                    deleted_at: del.deleted_at,
                },
            )
            .await;

        Ok(())
    }

    // -------------------------------------------------------------------------
    // MLS GroupInfo & single-use KeyPackages
    // -------------------------------------------------------------------------

    pub async fn put_mls_group_info(
        &self,
        requester: &RuneId,
        guild_id: &GuildId,
        epoch: u64,
        raw_group_info: &[u8],
        now: i64,
    ) -> Result<(), NodeError> {
        self.ensure_storage_enabled()?;
        self.ensure_not_tombstoned(requester).await?;

        if raw_group_info.len() > 512 * 1024 {
            return Err(NodeError::BlobTooLarge {
                size: raw_group_info.len() as u64,
                max_allowed: 512 * 1024,
            });
        }
        // Cryptographically validate RFC 9420 MLS GroupInfo structure, group_id, and epoch so
        // nobody can poison External Commits with malformed/garbage bytes!
        validate_group_info_bytes(raw_group_info, guild_id.0.as_bytes(), epoch)
            .map_err(|e| NodeError::BadRequest(format!("invalid MLS GroupInfo: {e}")))?;

        let cfg = self
            .storage
            .get_latest_guild_config(guild_id)
            .await?
            .ok_or_else(|| NodeError::NotFound("guild not found".into()))?;

        if cfg.is_banned(requester) {
            return Err(NodeError::Forbidden("user is banned from guild".into()));
        }
        let is_authorized_admin = cfg.has_permission(requester, RolePermissions::MANAGE_CONFIG)
            || cfg.has_permission(requester, RolePermissions::KICK_BAN)
            || cfg.has_permission(requester, RolePermissions::CREATE_INVITE)
            || self.config.is_owner(requester);
        let require_strict_plus_one = if is_authorized_admin {
            false
        } else if matches!(cfg.join_policy, JoinPolicy::Public) {
            // Regular/external joiners in Public guilds may ONLY advance epoch by +1 atomically!
            true
        } else {
            return Err(NodeError::Forbidden(
                "only guild admins/moderators may publish MLS GroupInfo for private guilds".into(),
            ));
        };

        self.storage
            .put_mls_group_info_checked(
                guild_id,
                epoch,
                raw_group_info,
                require_strict_plus_one,
                now,
            )
            .await
    }

    pub async fn get_mls_group_info(
        &self,
        guild_id: &GuildId,
        requester: Option<&RuneId>,
    ) -> Result<(u64, Vec<u8>), NodeError> {
        self.ensure_storage_enabled()?;
        if let Some(u) = requester {
            self.ensure_not_tombstoned(u).await?;
        }
        let cfg = self
            .storage
            .get_latest_guild_config(guild_id)
            .await?
            .ok_or_else(|| NodeError::NotFound("guild not found".into()))?;
        if !matches!(cfg.join_policy, JoinPolicy::Public) {
            let u = requester.ok_or_else(|| {
                NodeError::Unauthorized("authentication required for private guild GroupInfo".into())
            })?;
            if cfg.is_banned(u) || !cfg.is_member(u) {
                return Err(NodeError::Forbidden("access denied".into()));
            }
        }
        self.storage
            .get_mls_group_info(guild_id)
            .await?
            .ok_or_else(|| NodeError::NotFound("MLS GroupInfo not published yet".into()))
    }

    pub async fn add_key_package(
        &self,
        requester: &RuneId,
        device_id: &[u8; 32],
        raw_key_package: &[u8],
        ticket: Option<&NodeAccessTicket>,
        now: i64,
    ) -> Result<(), NodeError> {
        self.check_node_admission(requester, ticket, now)?;
        self.ensure_not_tombstoned(requester).await?;
        if raw_key_package.len() > 64 * 1024 {
            return Err(NodeError::BlobTooLarge {
                size: raw_key_package.len() as u64,
                max_allowed: 64 * 1024,
            });
        }
        // Cryptographically validate the uploaded MLS KeyPackage and ensure its credential
        // binds to `requester`'s RuneId (blocks BasicCredential spoofing at upload time!).
        let validated_id = validate_key_package_bytes(raw_key_package, Some(requester), true)
            .map_err(|e| NodeError::Forbidden(format!("invalid MLS KeyPackage credential: {e}")))?;
        if validated_id.device_id.0.as_bytes() != device_id {
            return Err(NodeError::Forbidden(
                "KeyPackage device_id does not match certified MLS credential".into(),
            ));
        }
        self.storage
            .add_key_package(requester, device_id, raw_key_package, now)
            .await
    }

    pub async fn claim_key_package(
        &self,
        requester: &RuneId,
        target_rune_id: &RuneId,
        ticket: Option<&NodeAccessTicket>,
        now: i64,
    ) -> Result<Vec<u8>, NodeError> {
        self.claim_key_package_for_device(requester, target_rune_id, None, ticket, now)
            .await
    }

    pub async fn claim_key_package_for_device(
        &self,
        requester: &RuneId,
        target_rune_id: &RuneId,
        device_id: Option<&[u8; 32]>,
        ticket: Option<&NodeAccessTicket>,
        now: i64,
    ) -> Result<Vec<u8>, NodeError> {
        self.check_node_admission(requester, ticket, now)?;
        self.ensure_not_tombstoned(requester).await?;
        self.ensure_not_tombstoned(target_rune_id).await?;
        self.storage
            .claim_key_package_for_device(target_rune_id, device_id)
            .await?
            .ok_or_else(|| NodeError::NotFound("no unconsumed key packages available".into()))
    }

    // -------------------------------------------------------------------------
    // Encrypted Blobs (supports both guild storage & External Blob Host!)
    // -------------------------------------------------------------------------

    pub async fn upload_blob(
        &self,
        requester: &RuneId,
        guild_id: &GuildId,
        blob_id: &BlobId,
        ciphertext: &[u8],
        ticket: Option<&NodeAccessTicket>,
        now: i64,
    ) -> Result<(), NodeError> {
        self.ensure_storage_enabled()?;
        self.ensure_not_tombstoned(requester).await?;

        // If the guild is hosted here, check membership & WRITE; otherwise allow External Blob Host
        // uploads subject to node admission (owner / public / valid ticket).
        if let Some(cfg) = self.storage.get_latest_guild_config(guild_id).await? {
            if cfg.is_banned(requester) {
                return Err(NodeError::Forbidden("user is banned from guild".into()));
            }
            if !cfg.has_permission(requester, RolePermissions::WRITE)
                && !self.config.is_owner(requester)
            {
                return Err(NodeError::Forbidden(
                    "member lacks WRITE permission to upload blobs".into(),
                ));
            }
        } else {
            self.check_node_admission(requester, ticket, now)?;
        }

        self.storage
            .store_blob(&self.config, guild_id, requester, blob_id, ciphertext, now)
            .await
    }

    pub async fn download_blob(
        &self,
        requester: Option<&RuneId>,
        blob_id: &BlobId,
        ticket: Option<&NodeAccessTicket>,
        now: i64,
    ) -> Result<Vec<u8>, NodeError> {
        self.authorize_blob_read(requester, blob_id, ticket, now)
            .await?;
        self.storage.load_blob(blob_id).await
    }

    pub async fn download_blob_chunk(
        &self,
        requester: Option<&RuneId>,
        blob_id: &BlobId,
        offset: u64,
        len: usize,
        ticket: Option<&NodeAccessTicket>,
        now: i64,
    ) -> Result<(u64, Vec<u8>), NodeError> {
        self.authorize_blob_read(requester, blob_id, ticket, now)
            .await?;
        self.storage.load_blob_chunk(blob_id, offset, len).await
    }

    async fn authorize_blob_read(
        &self,
        requester: Option<&RuneId>,
        blob_id: &BlobId,
        ticket: Option<&NodeAccessTicket>,
        now: i64,
    ) -> Result<(), NodeError> {
        self.ensure_storage_enabled()?;
        if let Some(u) = requester {
            self.ensure_not_tombstoned(u).await?;
        }
        if matches!(
            self.config.storage.mode,
            StorageMode::Private | StorageMode::InviteOnly
        ) {
            let u = requester.ok_or_else(|| {
                NodeError::Unauthorized(
                    "private node requires authentication to download blobs".into(),
                )
            })?;
            if !self.config.is_owner(u) {
                self.check_node_admission(u, ticket, now)?;
            }
        }

        // Enforce guild-scoped access control & ban checks for blobs hosted by guild timelines.
        let guild_ids = self.storage.list_blob_guilds(blob_id).await?;
        let mut hosted_guilds = Vec::new();
        for gid in &guild_ids {
            if let Some(cfg) = self.load_guild_config_cached(gid).await? {
                hosted_guilds.push(cfg);
            }
        }
        if !hosted_guilds.is_empty() {
            let any_public = hosted_guilds
                .iter()
                .any(|c| matches!(c.join_policy, JoinPolicy::Public));
            match requester {
                None => {
                    if !any_public {
                        return Err(NodeError::Unauthorized(
                            "authentication required to download private guild blob".into(),
                        ));
                    }
                }
                Some(u) => {
                    if !self.config.is_owner(u) {
                        let allowed = hosted_guilds.iter().any(|c| {
                            !c.is_banned(u)
                                && (matches!(c.join_policy, JoinPolicy::Public) || c.is_member(u))
                        });
                        if !allowed {
                            return Err(NodeError::Forbidden(
                                "not authorized to download blob from private guild".into(),
                            ));
                        }
                    }
                }
            }
        }
        Ok(())
    }

    // -------------------------------------------------------------------------
    // Blind Mailboxes (Common DMs)
    // -------------------------------------------------------------------------

    pub async fn push_mailbox(
        &self,
        sender: &RuneId,
        recipient: &RuneId,
        msg_id: MessageId,
        ciphertext: Vec<u8>,
        ticket: Option<&NodeAccessTicket>,
        now: i64,
    ) -> Result<u64, NodeError> {
        self.check_node_admission(sender, ticket, now)?;
        self.ensure_not_tombstoned(sender).await?;
        self.ensure_not_tombstoned(recipient).await?;

        let max_inline = (self.config.storage.max_inline_event_kb as usize)
            .saturating_mul(1024)
            .saturating_add(MLS_ENVELOPE_FRAMING_OVERHEAD);
        if ciphertext.len() > max_inline {
            return Err(NodeError::BlobTooLarge {
                size: ciphertext.len() as u64,
                max_allowed: max_inline as u64,
            });
        }

        let seq = self
            .storage
            .append_mailbox_message(recipient, &msg_id, sender, &ciphertext, now)
            .await?;

        self.hub
            .publish_user(
                recipient,
                NodePushEvent::MailboxMessage {
                    recipient: *recipient,
                    seq,
                    msg_id,
                    sender: *sender,
                    ciphertext,
                    created_at: now,
                },
            )
            .await;

        Ok(seq)
    }

    pub async fn fetch_mailbox(
        &self,
        requester: &RuneId,
        recipient: &RuneId,
        after_seq: u64,
        limit: u32,
    ) -> Result<Vec<MailboxEntry>, NodeError> {
        self.ensure_storage_enabled()?;
        self.ensure_not_tombstoned(requester).await?;
        if requester != recipient {
            return Err(NodeError::Forbidden(
                "cannot fetch another user's mailbox".into(),
            ));
        }
        self.storage
            .fetch_mailbox_messages(recipient, after_seq, limit)
            .await
    }

    pub async fn purge_mailbox(
        &self,
        requester: &RuneId,
        recipient: &RuneId,
    ) -> Result<u64, NodeError> {
        self.ensure_storage_enabled()?;
        self.ensure_not_tombstoned(requester).await?;
        if requester != recipient {
            return Err(NodeError::Forbidden(
                "cannot purge another user's mailbox".into(),
            ));
        }
        self.storage.purge_mailbox(recipient).await
    }

    // -------------------------------------------------------------------------
    // Strictly RAM-only Ephemeral Relay (NAT fallback for Shadow/Secret/SuperSecret)
    // ZERO SQLite / disk persistence — packets vanish immediately on poll or 60s TTL.
    // -------------------------------------------------------------------------

    fn ensure_relay_enabled(&self) -> Result<(), NodeError> {
        if matches!(self.config.relay.mode, RelayMode::Off) {
            return Err(NodeError::ServiceUnavailable(
                "relay role is disabled on this node".into(),
            ));
        }
        Ok(())
    }

    pub async fn push_ephemeral_relay(
        &self,
        sender: &RuneId,
        recipient: &RuneId,
        payload: Vec<u8>,
        require_online: bool,
        ticket: Option<&NodeAccessTicket>,
        now: i64,
    ) -> Result<(), NodeError> {
        self.ensure_relay_enabled()?;
        self.ensure_not_tombstoned(sender).await?;
        self.ensure_not_tombstoned(recipient).await?;

        if matches!(self.config.relay.mode, RelayMode::Private)
            && !self.config.is_owner(sender)
            && !self.config.node.owners.is_empty()
        {
            let Some(t) = ticket else {
                return Err(NodeError::Forbidden(
                    "private relay requires owner identity or valid NodeAccessTicket".into(),
                ));
            };
            verify_node_access_ticket(
                t,
                &self.node_id(),
                &self.config.node.owners,
                sender,
                now,
            )
            .map_err(|e| NodeError::Forbidden(e.to_string()))?;
        }

        if payload.is_empty() {
            return Err(NodeError::BadRequest("empty relay payload".into()));
        }
        if payload.len() > EPHEMERAL_RELAY_MAX_PACKET_BYTES {
            return Err(NodeError::BlobTooLarge {
                size: payload.len() as u64,
                max_allowed: EPHEMERAL_RELAY_MAX_PACKET_BYTES as u64,
            });
        }

        let mut state = self.ephemeral_relay.lock().await;
        state.prune(now);

        if require_online && !state.is_user_online(recipient, now) {
            return Err(NodeError::NotFound("recipient is currently offline".into()));
        }

        if !state.queues.contains_key(recipient) && state.queues.len() >= EPHEMERAL_RELAY_MAX_USERS
        {
            return Err(NodeError::QuotaExceeded(
                "ephemeral relay active user cap reached".into(),
            ));
        }
        let incoming_len = payload.len();
        if state.total_bytes.saturating_add(incoming_len) > EPHEMERAL_RELAY_MAX_TOTAL_BYTES {
            return Err(NodeError::QuotaExceeded(
                "ephemeral relay RAM budget reached".into(),
            ));
        }

        let mut dropped_bytes = 0usize;
        state.next_seq = state.next_seq.wrapping_add(1).max(1);
        let seq = state.next_seq;
        let q = state.queues.entry(*recipient).or_default();
        while q.len() >= EPHEMERAL_RELAY_MAX_PER_USER {
            if let Some((_, dropped)) = q.pop_front() {
                dropped_bytes = dropped_bytes.saturating_add(dropped.payload.len());
            }
        }
        let relay_pkt = EphemeralRelayPacket {
            sender: *sender,
            payload,
            created_at: now,
        };
        q.push_back((seq, relay_pkt.clone()));
        state.total_bytes = state
            .total_bytes
            .saturating_sub(dropped_bytes)
            .saturating_add(incoming_len);
        drop(state);

        // Push immediately over WebSocket to online clients (`DaemonP2p::replay_cache` deduplicates if also polled).
        self.hub
            .publish_user(
                recipient,
                NodePushEvent::EphemeralRelayPacket {
                    sender: relay_pkt.sender,
                    payload: relay_pkt.payload,
                    created_at: relay_pkt.created_at,
                },
            )
            .await;
        Ok(())
    }

    pub async fn poll_ephemeral_relay(
        &self,
        requester: &RuneId,
        recipient: &RuneId,
        now: i64,
    ) -> Result<Vec<EphemeralRelayPacket>, NodeError> {
        self.poll_ephemeral_relay_with_presence(requester, recipient, true, now)
            .await
    }

    pub async fn poll_ephemeral_relay_with_presence(
        &self,
        requester: &RuneId,
        recipient: &RuneId,
        announce_self: bool,
        now: i64,
    ) -> Result<Vec<EphemeralRelayPacket>, NodeError> {
        self.poll_ephemeral_relay_with_device(requester, recipient, "default", announce_self, now)
            .await
    }

    pub async fn poll_ephemeral_relay_with_device(
        &self,
        requester: &RuneId,
        recipient: &RuneId,
        device_key: &str,
        announce_self: bool,
        now: i64,
    ) -> Result<Vec<EphemeralRelayPacket>, NodeError> {
        self.ensure_relay_enabled()?;
        self.ensure_not_tombstoned(requester).await?;
        if requester != recipient {
            return Err(NodeError::Forbidden(
                "cannot poll another user's ephemeral relay queue".into(),
            ));
        }

        let mut state = self.ephemeral_relay.lock().await;
        state.prune(now);
        if announce_self {
            state.set_device_online(*recipient, device_key, now);
        } else {
            state.clear_device_presence(recipient, Some(device_key), Some(now));
        }
        let cursor_key = (*recipient, device_key.to_string());
        let last_seen_seq = state.device_cursors.get(&cursor_key).copied().unwrap_or(0);
        let mut max_returned = last_seen_seq;
        let packets: Vec<EphemeralRelayPacket> = state
            .queues
            .get(recipient)
            .map(|q| {
                q.iter()
                    .filter(|(seq, _)| *seq > last_seen_seq)
                    .map(|(seq, pkt)| {
                        max_returned = max_returned.max(*seq);
                        pkt.clone()
                    })
                    .collect()
            })
            .unwrap_or_default();
        if max_returned > last_seen_seq {
            state.device_cursors.insert(cursor_key, max_returned);
        }
        // Keep packets in RAM until `EPHEMERAL_RELAY_TTL_SECS` (60s) or per-user cap so other
        // devices of the same `RuneId` (including a phone waking up a few seconds later) can also
        // poll them via their own per-device cursor without losing messages!
        Ok(packets)
    }

    /// Immediately clears a user's RAM-only live presence timestamp on clean logout / app exit.
    pub async fn clear_ephemeral_presence(
        &self,
        requester: &RuneId,
        recipient: &RuneId,
    ) -> Result<(), NodeError> {
        self.clear_ephemeral_presence_device(requester, recipient, None)
            .await
    }

    pub async fn clear_ephemeral_presence_device(
        &self,
        requester: &RuneId,
        recipient: &RuneId,
        device_key: Option<&str>,
    ) -> Result<(), NodeError> {
        self.ensure_not_tombstoned(requester).await?;
        if requester != recipient {
            return Err(NodeError::Forbidden(
                "cannot clear another user's presence".into(),
            ));
        }
        let mut state = self.ephemeral_relay.lock().await;
        state.clear_device_presence(recipient, device_key, None);
        Ok(())
    }

    /// Returns the strictly RAM-only subset of `peers` currently active on this node
    /// (polled ephemeral relay or presence within `EPHEMERAL_RELAY_ONLINE_WINDOW_SECS` OR active in a voice room).
    /// Zero SQLite / disk writes and zero historical `last_seen` timestamps.
    pub async fn query_online_presence(
        &self,
        requester: &RuneId,
        peers: &[RuneId],
        now: i64,
    ) -> Result<Vec<RuneId>, NodeError> {
        self.query_online_presence_with_announce(requester, peers, true, now)
            .await
    }

    pub async fn query_online_presence_with_announce(
        &self,
        requester: &RuneId,
        peers: &[RuneId],
        announce_self: bool,
        now: i64,
    ) -> Result<Vec<RuneId>, NodeError> {
        self.query_online_presence_full(requester, "default", peers, announce_self, None, now)
            .await
    }

    pub async fn query_online_presence_full(
        &self,
        requester: &RuneId,
        device_key: &str,
        peers: &[RuneId],
        announce_self: bool,
        ticket: Option<&NodeAccessTicket>,
        now: i64,
    ) -> Result<Vec<RuneId>, NodeError> {
        self.ensure_not_tombstoned(requester).await?;
        if matches!(self.config.relay.mode, RelayMode::Private)
            && !self.config.is_owner(requester)
            && !self.config.node.owners.is_empty()
        {
            let Some(t) = ticket else {
                return Err(NodeError::Forbidden(
                    "private relay requires owner identity or valid NodeAccessTicket".into(),
                ));
            };
            verify_node_access_ticket(t, &self.node_id(), &self.config.node.owners, requester, now)
                .map_err(|e| NodeError::Forbidden(e.to_string()))?;
        }
        let mut relay_state = self.ephemeral_relay.lock().await;
        relay_state.prune(now);
        // Register requester's live RAM-only heartbeat immediately on presence query so friends
        // sharing a node see each other online right away without needing a prior message/connection.
        if announce_self {
            relay_state.set_device_online(*requester, device_key, now);
        } else {
            relay_state.clear_device_presence(requester, Some(device_key), Some(now));
        }
        let mut voice_state = self.live_voice.lock().await;
        voice_state.prune(now);

        let mut online = Vec::new();
        for peer in peers.iter().take(MAX_PRESENCE_QUERY_PEERS) {
            let relay_active = relay_state.is_user_online(peer, now);
            // Respect explicit Invisible status: never leak `voice_active` for invisible users!
            let voice_active = !relay_state.is_user_invisible(peer, now)
                && voice_state.active_users.get(peer).copied().unwrap_or(0) > 0;
            if (relay_active || voice_active) && !online.contains(peer) {
                online.push(*peer);
            }
        }
        Ok(online)
    }

    /// Marks a WebSocket-connected device online (or invisible) in RAM-only presence and broadcasts
    /// `PresenceChanged` ONLY when the user's aggregate multi-device online status actually transitions.
    pub async fn set_ws_device_presence(
        &self,
        user: RuneId,
        device_key: &str,
        invisible: bool,
        now: i64,
    ) {
        let transition = {
            let mut state = self.ephemeral_relay.lock().await;
            state.prune(now);
            let was_online = state.is_user_online(&user, now);
            if invisible {
                state.clear_device_presence(&user, Some(device_key), Some(now));
            } else {
                state.set_device_online(user, device_key, now);
            }
            let now_online = state.is_user_online(&user, now);
            if was_online != now_online {
                Some(now_online)
            } else {
                None
            }
        };
        if let Some(online) = transition {
            self.hub
                .publish_presence(&user, NodePushEvent::PresenceChanged { rune_id: user, online })
                .await;
        }
    }

    /// Clears a disconnected WebSocket device from RAM-only presence and broadcasts offline if no
    /// other device of this user remains active.
    pub async fn clear_ws_device_presence(&self, user: &RuneId, device_key: &str, now: i64) {
        let went_offline = {
            let mut state = self.ephemeral_relay.lock().await;
            state.prune(now);
            let was_online = state.is_user_online(user, now);
            state.clear_device_presence(user, Some(device_key), None);
            was_online && !state.is_user_online(user, now)
        };
        if went_offline {
            self.hub
                .publish_presence(
                    user,
                    NodePushEvent::PresenceChanged {
                        rune_id: *user,
                        online: false,
                    },
                )
                .await;
        }
    }

    /// Snapshot check of whether a single peer is currently online (used on WS `SubscribePresence`).
    pub async fn is_peer_online_now(&self, peer: &RuneId, now: i64) -> bool {
        let mut relay_state = self.ephemeral_relay.lock().await;
        relay_state.prune(now);
        if relay_state.is_user_online(peer, now) {
            return true;
        }
        if relay_state.is_user_invisible(peer, now) {
            return false;
        }
        drop(relay_state);
        let mut voice_state = self.live_voice.lock().await;
        voice_state.prune(now);
        voice_state.active_users.get(peer).copied().unwrap_or(0) > 0
    }

    // -------------------------------------------------------------------------
    // Blind Profile Vaults (self-signed, monotonic version)
    // -------------------------------------------------------------------------

    pub async fn put_vault(
        &self,
        blob: ProfileVaultBlob,
        ticket: Option<&NodeAccessTicket>,
        now: i64,
    ) -> Result<(), NodeError> {
        self.ensure_storage_enabled()?;
        self.ensure_not_tombstoned(&blob.owner_pubkey).await?;

        // Verify cryptographic Ed25519 signature by `owner_pubkey` before checking quotas or writing!
        let signing_bytes = blob.canonical_signing_bytes()?;
        verify_ed25519(&blob.owner_pubkey.0, &signing_bytes, &blob.signature)
            .map_err(|_| NodeError::Unauthorized("invalid vault blob signature".into()))?;

        if !self.config.is_owner(&blob.owner_pubkey) {
            if !self.config.storage.allow_public_vaults {
                // Non-owner requires an explicit access ticket when public vaults are disabled.
                let Some(t) = ticket else {
                    return Err(NodeError::Forbidden(
                        "public vaults are disabled on this node".into(),
                    ));
                };
                verify_node_access_ticket(
                    t,
                    &self.node_id(),
                    &self.config.node.owners,
                    &blob.owner_pubkey,
                    now,
                )
                .map_err(|e| NodeError::Forbidden(e.to_string()))?;
            } else {
                self.check_node_admission(&blob.owner_pubkey, ticket, now)?;
            }
        }

        let owner = blob.owner_pubkey;
        let version = blob.version;
        self.storage.put_vault(&self.config, &blob, now).await?;
        self.hub
            .publish_user(&owner, NodePushEvent::VaultUpdated { owner, version })
            .await;
        Ok(())
    }

    pub async fn get_vault(
        &self,
        owner: &RuneId,
        requester: Option<&RuneId>,
        ticket: Option<&NodeAccessTicket>,
        now: i64,
    ) -> Result<ProfileVaultBlob, NodeError> {
        self.ensure_storage_enabled()?;
        let u = requester.ok_or_else(|| {
            NodeError::Unauthorized("signed authentication required to fetch vault".into())
        })?;
        self.ensure_not_tombstoned(u).await?;
        self.ensure_not_tombstoned(owner).await?;
        // Strict privacy guard: only the vault owner (whose seed derives IdentityKeyPair)
        // may fetch their encrypted vault — prevents unauthenticated metadata/ciphertext scraping!
        if u != owner {
            return Err(NodeError::Forbidden(
                "only the vault owner may fetch their vault".into(),
            ));
        }
        if matches!(
            self.config.storage.mode,
            StorageMode::Private | StorageMode::InviteOnly
        ) && !self.config.is_owner(u)
        {
            self.check_node_admission(u, ticket, now)?;
        }
        self.storage
            .get_vault(owner)
            .await?
            .ok_or_else(|| NodeError::NotFound("vault not found".into()))
    }

    pub async fn delete_vault(&self, requester: &RuneId, owner: &RuneId) -> Result<bool, NodeError> {
        self.ensure_storage_enabled()?;
        self.ensure_not_tombstoned(requester).await?;
        if requester != owner {
            return Err(NodeError::Forbidden(
                "only the vault owner may delete their vault".into(),
            ));
        }
        self.storage.delete_vault(owner).await
    }

    // -------------------------------------------------------------------------
    // Account Tombstones (verified self-signed permanent deletion)
    // -------------------------------------------------------------------------

    pub async fn submit_account_tombstone(
        &self,
        tombstone: AccountTombstone,
    ) -> Result<(), NodeError> {
        verify_account_tombstone(&tombstone)
            .map_err(|_| NodeError::Unauthorized("invalid AccountTombstone signature".into()))?;

        let target = tombstone.identity_pubkey;
        self.storage.record_account_tombstone(&tombstone).await?;

        // Immediately wipe all RAM-only state (`live_voice`, `signals`, `ephemeral_relay`) for the deleted account!
        {
            let mut relay = self.ephemeral_relay.lock().await;
            relay.purge_user(&target);
        }
        let mut departed_rooms: Vec<(String, rune_proto::DeviceId)> = Vec::new();
        {
            let mut live = self.live_voice.lock().await;
            for (rid, peers) in live.rooms.iter_mut() {
                if let Some((st, _)) = peers.remove(&target) {
                    departed_rooms.push((rid.clone(), st.device_id));
                }
            }
            live.rooms.retain(|_, peers| !peers.is_empty());
            live.rebuild_active_users();
            if let Some(q) = live.signals.remove(&target) {
                let bytes: usize = q.iter().map(|p| p.signal_json.len()).sum();
                live.total_signal_bytes = live.total_signal_bytes.saturating_sub(bytes);
            }
        }
        let now_ts = tombstone.deleted_at;
        for (rid, dev_id) in departed_rooms {
            self.hub
                .publish_voice_room(
                    &rid,
                    NodePushEvent::VoicePeerDisconnected {
                        room_id: rid.clone(),
                        rune_id: target,
                        device_id: dev_id,
                        timestamp: now_ts,
                    },
                )
                .await;
        }

        // Immediately notify any online WebSocket sessions of this account so they self-wipe.
        self.hub
            .publish_user(&target, NodePushEvent::AccountTombstone { tombstone })
            .await;

        Ok(())
    }

    pub async fn get_account_tombstone(
        &self,
        rune_id: &RuneId,
    ) -> Result<Option<AccountTombstone>, NodeError> {
        self.storage.get_account_tombstone(rune_id).await
    }

    // -------------------------------------------------------------------------
    // Signed User Profile Cards (`UserProfileCard`)
    // -------------------------------------------------------------------------

    pub async fn put_user_profile(
        &self,
        card: UserProfileCard,
        ticket: Option<&NodeAccessTicket>,
        now: i64,
    ) -> Result<(), NodeError> {
        self.check_node_admission(&card.rune_id, ticket, now)?;
        self.ensure_not_tombstoned(&card.rune_id).await?;
        verify_user_profile_card(&card)
            .map_err(|e| NodeError::Unauthorized(format!("invalid UserProfileCard: {e}")))?;
        let raw_len = postcard::to_allocvec(&card)
            .map(|b| b.len())
            .unwrap_or(usize::MAX);
        if raw_len > 64 * 1024 {
            return Err(NodeError::BlobTooLarge {
                size: raw_len as u64,
                max_allowed: 64 * 1024,
            });
        }
        let rune_id = card.rune_id;
        let version = card.version;
        self.storage.put_user_profile(&card).await?;
        self.hub
            .publish_presence(&rune_id, NodePushEvent::ProfileUpdated { rune_id, version })
            .await;
        Ok(())
    }

    pub async fn get_user_profile(
        &self,
        target: &RuneId,
        requester: Option<&RuneId>,
        ticket: Option<&NodeAccessTicket>,
        now: i64,
    ) -> Result<UserProfileCard, NodeError> {
        self.ensure_storage_enabled()?;
        if let Some(u) = requester {
            self.ensure_not_tombstoned(u).await?;
        }
        self.ensure_not_tombstoned(target).await?;
        if matches!(
            self.config.storage.mode,
            StorageMode::Private | StorageMode::InviteOnly
        ) {
            let u = requester.ok_or_else(|| {
                NodeError::Unauthorized("private node requires authentication to fetch profile".into())
            })?;
            if !self.config.is_owner(u) {
                self.check_node_admission(u, ticket, now)?;
            }
        }
        self.storage
            .get_user_profile(target)
            .await?
            .ok_or_else(|| NodeError::NotFound("profile card not found".into()))
    }

    // -------------------------------------------------------------------------
    // Knock Join Requests (`JoinPolicy::Knock`)
    // -------------------------------------------------------------------------

    pub async fn submit_knock_request(
        &self,
        req: KnockRequest,
        ticket: Option<&NodeAccessTicket>,
        now: i64,
    ) -> Result<(), NodeError> {
        self.ensure_storage_enabled()?;
        self.ensure_not_tombstoned(&req.applicant).await?;
        if matches!(
            self.config.storage.mode,
            StorageMode::Private | StorageMode::InviteOnly
        ) {
            self.check_node_admission(&req.applicant, ticket, now)?;
        }
        if req.intro_text.len() > 1024 {
            return Err(NodeError::BadRequest(
                "knock intro_text exceeds 1024 bytes".into(),
            ));
        }
        verify_knock_request(&req)
            .map_err(|_| NodeError::Unauthorized("invalid KnockRequest signature".into()))?;
        let cfg = self
            .storage
            .get_latest_guild_config(&req.guild_id)
            .await?
            .ok_or_else(|| NodeError::NotFound("guild not found".into()))?;
        if !matches!(cfg.join_policy, JoinPolicy::Knock) {
            return Err(NodeError::Forbidden(
                "guild does not accept knock join requests".into(),
            ));
        }
        if cfg.is_banned(&req.applicant) {
            return Err(NodeError::Forbidden("applicant is banned from guild".into()));
        }
        if cfg.is_member(&req.applicant) {
            return Err(NodeError::Conflict("user is already a member of guild".into()));
        }
        let guild_id = req.guild_id;
        let applicant = req.applicant;
        self.storage.put_knock_request(&req).await?;
        self.hub
            .publish_guild(&guild_id, NodePushEvent::KnockUpdated { guild_id, applicant })
            .await;
        Ok(())
    }

    pub async fn list_knock_requests(
        &self,
        requester: &RuneId,
        guild_id: &GuildId,
    ) -> Result<Vec<KnockRequest>, NodeError> {
        self.ensure_storage_enabled()?;
        self.ensure_not_tombstoned(requester).await?;
        let cfg = self
            .storage
            .get_latest_guild_config(guild_id)
            .await?
            .ok_or_else(|| NodeError::NotFound("guild not found".into()))?;
        if !cfg.has_permission(requester, RolePermissions::CREATE_INVITE)
            && !cfg.has_permission(requester, RolePermissions::MANAGE_CONFIG)
        {
            return Err(NodeError::Forbidden(
                "requires CREATE_INVITE or MANAGE_CONFIG to list knock requests".into(),
            ));
        }
        self.storage.list_knock_requests(guild_id).await
    }

    pub async fn delete_knock_request(
        &self,
        requester: &RuneId,
        guild_id: &GuildId,
        applicant: &RuneId,
    ) -> Result<bool, NodeError> {
        self.ensure_storage_enabled()?;
        self.ensure_not_tombstoned(requester).await?;
        let cfg = self
            .storage
            .get_latest_guild_config(guild_id)
            .await?
            .ok_or_else(|| NodeError::NotFound("guild not found".into()))?;
        let allowed = requester == applicant
            || cfg.has_permission(requester, RolePermissions::CREATE_INVITE)
            || cfg.has_permission(requester, RolePermissions::MANAGE_CONFIG);
        if !allowed {
            return Err(NodeError::Forbidden(
                "not authorized to delete knock request".into(),
            ));
        }
        self.storage.delete_knock_request(guild_id, applicant).await
    }

    // -------------------------------------------------------------------------
    // Public Guild Discovery Catalog (`GET /v1/explore`)
    // -------------------------------------------------------------------------

    pub async fn explore_guilds(
        &self,
        query: Option<&str>,
        tag: Option<&str>,
        limit: u32,
        requester: Option<&RuneId>,
        ticket: Option<&NodeAccessTicket>,
        now: i64,
    ) -> Result<Vec<ExploreGuildEntry>, NodeError> {
        self.ensure_storage_enabled()?;
        if let Some(u) = requester {
            self.ensure_not_tombstoned(u).await?;
        }
        if matches!(
            self.config.storage.mode,
            StorageMode::Private | StorageMode::InviteOnly
        ) {
            let u = requester.ok_or_else(|| {
                NodeError::Unauthorized("private node requires authentication for explore".into())
            })?;
            if !self.config.is_owner(u) {
                self.check_node_admission(u, ticket, now)?;
            }
        }
        self.storage.list_explore_guilds(query, tag, limit).await
    }

    /// Authorizes a WebSocket guild subscription.
    pub async fn authorize_guild_subscription(
        &self,
        requester: &RuneId,
        guild_id: &GuildId,
    ) -> Result<(), NodeError> {
        self.ensure_not_tombstoned(requester).await?;
        let cfg = self
            .storage
            .get_latest_guild_config(guild_id)
            .await?
            .ok_or_else(|| NodeError::NotFound("guild not found".into()))?;
        if cfg.is_banned(requester) {
            return Err(NodeError::Forbidden("user is banned from guild".into()));
        }
        if !matches!(cfg.join_policy, JoinPolicy::Public)
            && !cfg.is_member(requester)
            && !self.config.is_owner(requester)
        {
            return Err(NodeError::Forbidden("not a member of private guild".into()));
        }
        Ok(())
    }

    // -------------------------------------------------------------------------
    // Signed Release Mirroring (`mirror_releases = true`, `ARCHITECTURE.md §11.2`)
    // -------------------------------------------------------------------------

    pub fn get_release_manifest(&self) -> Result<Option<ReleaseManifest>, NodeError> {
        let Some(cache) = &self.release_cache else {
            return Ok(None);
        };
        cache
            .load_manifest(&self.trusted_release_keys)
            .map_err(|e| NodeError::BadRequest(e.to_string()))
    }

    pub fn get_release_manifest_bytes(&self) -> Result<Option<Vec<u8>>, NodeError> {
        let Some(cache) = &self.release_cache else {
            return Ok(None);
        };
        cache
            .load_manifest_bytes(&self.trusted_release_keys)
            .map_err(|e| NodeError::BadRequest(e.to_string()))
    }

    /// Accepts a signed `ReleaseManifest` (`latest.json`) for P2P/HTTP release mirroring.
    /// Requires `mirror_releases = true` AND a valid Ed25519 signature under trusted release keys
    /// AND no version downgrade.
    pub fn put_release_manifest(&self, manifest: ReleaseManifest) -> Result<bool, NodeError> {
        if !self.config.node.mirror_releases {
            return Err(NodeError::Forbidden(
                "release mirroring is disabled on this node".into(),
            ));
        }
        if self.config.node.update_manifest_url.is_none()
            && manifest
                .parsed_version()
                .map(|v| v.is_prerelease())
                .unwrap_or(false)
        {
            return Err(NodeError::Forbidden(
                "stable node refuses pre-release/canary manifest mirroring".into(),
            ));
        }
        let cache = self
            .release_cache
            .as_ref()
            .ok_or_else(|| NodeError::ServiceUnavailable("release cache unavailable".into()))?;
        cache
            .save_verified_manifest(&manifest, &self.trusted_release_keys)
            .map_err(|e| NodeError::BadRequest(e.to_string()))
    }

    /// Pre-validates a release artifact upload BEFORE buffering any HTTP request body bytes
    /// (prevents unauthenticated 128 MiB RAM OOM DoS).
    pub fn prepare_release_artifact_upload(
        &self,
        blake3_hex: &str,
    ) -> Result<(String, rune_updater::manifest::ReleaseArtifact), NodeError> {
        if !self.config.node.mirror_releases {
            return Err(NodeError::Forbidden(
                "release mirroring is disabled on this node".into(),
            ));
        }
        let cache = self
            .release_cache
            .as_ref()
            .ok_or_else(|| NodeError::ServiceUnavailable("release cache unavailable".into()))?;
        let manifest = cache
            .load_manifest(&self.trusted_release_keys)
            .map_err(|e| NodeError::BadRequest(e.to_string()))?
            .ok_or_else(|| {
                NodeError::NotFound("no signed release manifest stored on this node".into())
            })?;
        let (_platform, artifact) = manifest
            .find_artifact_by_blake3(blake3_hex)
            .ok_or_else(|| {
                NodeError::NotFound("artifact blake3 not listed in current signed manifest".into())
            })?;
        Ok((manifest.version.clone(), artifact.clone()))
    }

    /// Accepts a release artifact binary ONLY if its BLAKE3 hash appears in this node's currently
    /// stored verified `latest.json` AND every chunk BLAKE3 + full BLAKE3 + SHA-256 verify!
    pub fn put_release_artifact(&self, blake3_hex: &str, bytes: &[u8]) -> Result<(), NodeError> {
        let (version, artifact) = self.prepare_release_artifact_upload(blake3_hex)?;
        let cache = self
            .release_cache
            .as_ref()
            .ok_or_else(|| NodeError::ServiceUnavailable("release cache unavailable".into()))?;
        cache
            .store_verified_bytes(&version, &artifact, bytes)
            .map_err(|e| NodeError::BadRequest(e.to_string()))?;
        Ok(())
    }

    /// Serves a bounded byte chunk `(total_size, bytes)` of a mirrored release artifact.
    pub fn get_release_chunk(
        &self,
        blake3_hex: &str,
        offset: u64,
        len: u32,
    ) -> Result<(u64, Vec<u8>), NodeError> {
        let cache = self
            .release_cache
            .as_ref()
            .ok_or_else(|| NodeError::NotFound("release mirroring not enabled".into()))?;
        if !cache.has_artifact(blake3_hex) {
            return Err(NodeError::NotFound("release artifact not cached on node".into()));
        }
        cache
            .read_chunk(blake3_hex, offset, len)
            .map_err(|e| NodeError::BadRequest(e.to_string()))
    }
}
