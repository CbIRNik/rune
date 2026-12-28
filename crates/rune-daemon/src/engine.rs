use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    net::SocketAddr,
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use base64::Engine as _;
use futures_util::{StreamExt, future::join_all};
use iroh::EndpointAddr;
use openmls::prelude::MlsGroup;
use rand::{RngCore, rngs::OsRng};
use rune_core::{
    blob::{ExternalContentMeta, decrypt_blob, prepare_content_payload},
    group::{
        NewGroupParams, create_genesis_group_config, sign_group_config_update,
        verify_genesis_group_config, verify_group_config_transition,
    },
    guild::{
        NewGuildParams, create_genesis_guild_config, sign_envelope_delete,
        sign_guild_config_update, sign_invite_ticket, sign_knock_request,
        verify_genesis_guild_config, verify_guild_config_transition, verify_knock_request,
    },
    identity::{
        decrypt_vault_blob, encrypt_vault_blob, sign_user_profile_card, verify_user_profile_card,
    },
    keys::{IdentityKeyPair, SeedWordCount},
    lock::KdfParams,
    mls::{MlsClient, ProcessedMlsEvent},
    outbox::{SealedPeerPacket, open_from_peer, seal_for_peer},
    voice::{VoiceRoomTracker, VoiceStateOutcome, sign_voice_state, verify_voice_state},
};
use rune_proto::{
    BlobLocation, CallSignalPacket, ChannelDef, ChannelId, ChannelKind, ChatId, ChatPayload,
    ContentPayload, DEFAULT_INLINE_THRESHOLD_BYTES, DaemonEvent, DmChatRecord, Envelope,
    EnvelopeKind, ExploreGuildEntry, ExternalBlobRef, ForwardMeta, FriendRecord, GroupConfig,
    GroupId, GroupMembershipRecord, GroupPermissions, GuildConfig, GuildId, GuildMembershipRecord,
    GuildRuneLink, Hash32, HistoryVisibility, IceServerCredential, JoinPolicy, KnockRequest,
    LargeFileStrategy, LinkPreview, LocalProfileSummary, MentionTarget, MessageId, NodeEndpoint,
    PrivacyLevel, PublicListingMeta, ReceiptStatus, RoleDef, RoleId, RolePermissions, RuneId,
    RuneLink, SearchHit, SidebarItemRef, UserPrivacySettings, UserProfileCard, UserRuneLink,
    VaultSyncMode, VoiceMessageMeta, VoiceState, validate_chat_level_transition,
    validate_forward_allowed, validate_message_level,
};
use tokio::sync::{broadcast, mpsc};
use uuid::Uuid;

use crate::{
    error::DaemonError,
    node_client::NodeHttpClient,
    p2p::{
        DaemonP2p, IncomingP2pEvent, PeerChatControlKind, PeerWireRequest, PeerWireResponse,
        sign_peer_burn, sign_peer_chat_control, sign_peer_dm,
    },
    plugins::PluginManager,
    profile::{
        AAD_SEALED_OUTBOX, AutoLockOutcome, CreatedAccount, DecryptedLocalMessage, ProfileManager,
        ProfileUnlockResult,
    },
    storage::{DaemonStorage, StoredReceipt},
    updater::{
        CheckUpdateOutcome, DaemonUpdater, DownloadUpdateOutcome, UpdateExecutionContext,
    },
};

const AAD_COMMON_MAILBOX_DM: &[u8] = b"rune:v1:common-mailbox-dm";
const MAX_PENDING_SECRET_INBOX: usize = 512;
const DEFAULT_GROUP_CHANNEL_ID: ChannelId = ChannelId(Uuid::nil());

/// Structured E2EE body carried inside a `SealedPeerPacket` for P2P DMs (`Shadow`/`Secret`/`SuperSecret`).
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
struct DirectMessageWireBody {
    body: String,
    #[serde(default)]
    chat_id: Option<ChatId>,
    #[serde(default)]
    voice_meta: Option<VoiceMessageMeta>,
    #[serde(default)]
    forwarded_from: Option<ForwardMeta>,
    #[serde(default)]
    link_preview: Option<LinkPreview>,
    #[serde(default)]
    expires_at: Option<i64>,
}

fn decode_dm_wire_body(raw: &[u8]) -> Option<DirectMessageWireBody> {
    if let Ok(parsed) = postcard::from_bytes::<DirectMessageWireBody>(raw) {
        return Some(parsed);
    }
    let text = String::from_utf8(raw.to_vec()).ok()?;
    Some(DirectMessageWireBody {
        body: text,
        chat_id: None,
        voice_meta: None,
        forwarded_from: None,
        link_preview: None,
        expires_at: None,
    })
}

/// Authenticated guild invite extracted from the user's blind Mailbox.
#[derive(Clone, Debug)]
pub struct IncomingGuildWelcome {
    pub sender: RuneId,
    pub guild_id: GuildId,
    pub primary_node: NodeEndpoint,
    pub welcome_bytes: Vec<u8>,
}

/// Envelope placed inside a blind `Mailbox` for offline `Common` DMs, MLS `Welcome`s,
/// Group DM config/envelopes, or 1-click DM sub-chat creation/downgrades.
#[derive(serde::Serialize, serde::Deserialize)]
enum MailboxWirePayload {
    CommonDm {
        msg_id: MessageId,
        #[serde(default)]
        chat_id: Option<ChatId>,
        body: String,
        #[serde(default)]
        voice_meta: Option<VoiceMessageMeta>,
        #[serde(default)]
        forwarded_from: Option<ForwardMeta>,
        #[serde(default)]
        link_preview: Option<LinkPreview>,
        #[serde(default)]
        expires_at: Option<i64>,
        created_at: i64,
    },
    GuildWelcome {
        guild_id: GuildId,
        primary_node: NodeEndpoint,
        welcome_bytes: Vec<u8>,
    },
    PeerControl {
        control: PeerChatControlKind,
    },
}

/// Pre-signed lock-free snapshot for querying live RAM-only peer presence across nodes.
pub struct PreparedPresenceQuery {
    pub nodes: Vec<NodeEndpoint>,
    pub node_client: NodeHttpClient,
    /// Chunked `(headers, body)` pairs (each chunk <= 256 peers so >256 peers never truncate).
    pub chunks: Vec<(reqwest::header::HeaderMap, Vec<u8>)>,
    pub local_online: Vec<RuneId>,
    pub node_ws: Option<crate::node_ws::NodeWsPool>,
}

/// Lock-free snapshot for executing `SendCallSignal` HTTP fan-out outside `Mutex<DaemonEngine>`.
pub struct PreparedCallSignalSend {
    pub nodes: Vec<NodeEndpoint>,
    pub node_client: NodeHttpClient,
    pub identity_secret: [u8; 32],
    pub room_id: String,
    pub target: RuneId,
    pub signal_json: String,
}

/// Lock-free snapshot for executing `PollCallSignals` HTTP fan-out outside `Mutex<DaemonEngine>`.
pub struct PreparedCallSignalPoll {
    pub nodes: Vec<NodeEndpoint>,
    pub node_client: NodeHttpClient,
    pub identity_secret: [u8; 32],
    pub room_id: Option<String>,
}

/// Lock-free snapshot for executing `SyncRoomVoiceStates` HTTP fan-out outside `Mutex<DaemonEngine>`.
pub struct PreparedVoiceRoomSync {
    pub nodes: Vec<NodeEndpoint>,
    pub node_client: NodeHttpClient,
    pub identity_secret: [u8; 32],
    pub room_id: String,
}

/// Lock-free snapshot for executing `SyncGuildVoiceStates` HTTP fetch outside `Mutex<DaemonEngine>`.
pub struct PreparedGuildVoiceSync {
    pub node: NodeEndpoint,
    pub node_client: NodeHttpClient,
    pub identity_secret: [u8; 32],
    pub guild_id: GuildId,
}

/// Complete high-level `rune-daemon` runtime engine combining:
/// - `ProfileManager` (local lock, SQLite, 4-tier privacy, Outbox, Duress/Wipe, Tombstones)
/// - `MlsClient` + active `MlsGroup`s (OpenMLS RFC 9420 for Guilds & Group DMs)
/// - `NodeHttpClient` (blind `rune-node` sync, GuildConfig, Blobs, Mailbox, Vault, Explore, Profiles, Knocks)
/// - `NodeWsPool` (persistent push WebSocket pool to all active `rune-node`s — zero polling!)
/// - `DaemonP2p` (`iroh` QUIC direct P2P for `Shadow`/`Secret`/`SuperSecret` DMs, Groups, VoiceState & P2P blobs)
pub struct DaemonEngine {
    profiles: ProfileManager,
    node_client: NodeHttpClient,
    mls: Option<MlsClient>,
    mls_groups: HashMap<GuildId, MlsGroup>,
    mls_group_dms: HashMap<GroupId, MlsGroup>,
    p2p: Option<Arc<DaemonP2p>>,
    p2p_rx: Option<mpsc::Receiver<IncomingP2pEvent>>,
    p2p_wakeup_task: Option<tokio::task::JoinHandle<()>>,
    /// Still-sealed `PrivacyLevel::Secret` P2P messages/group envelopes that arrived while
    /// the local `Secret` layer was locked; decrypted & persisted only after `Secret` unlock.
    pending_secret_inbox: Vec<IncomingP2pEvent>,
    /// RAM-only `SuperSecret` sub-chat records (`chat_id -> DmChatRecord`, NEVER persisted to disk!).
    ephemeral_super_secret_chats: HashMap<ChatId, DmChatRecord>,
    /// Multi-device voice tracker enforcing strictly 1 active `DeviceId` per `RuneId`.
    voice_tracker: VoiceRoomTracker,
    /// Monotonic local `VoiceState` sequence counter for this device.
    voice_session_seq: u64,
    active_voice_room: Option<String>,
    peer_addrs: HashMap<RuneId, EndpointAddr>,
    /// Rate-limits periodic `UserProfileCard` background fetches per `RuneId` (seconds).
    profile_fetch_ts: HashMap<RuneId, i64>,
    /// Last Unix timestamp when single-use MLS KeyPackages were replenished across nodes.
    last_kp_replenish_at: i64,
    /// Lock-free message history read handle shared with IPC so `ListMessages` never blocks on sync.
    local_reader_slot: Arc<tokio::sync::RwLock<Option<crate::profile::LocalMessageReader>>>,
    /// Lock-free health status slots so `/v1/health` NEVER blocks on `Mutex<DaemonEngine>`.
    unlocked_flag: Arc<std::sync::atomic::AtomicBool>,
    p2p_addr_slot: Arc<tokio::sync::RwLock<Option<EndpointAddr>>>,
    /// Persistent per-node WebSocket push pool (spawned lazily on first unlock inside Tokio runtime).
    node_ws: Option<crate::node_ws::NodeWsPool>,
    push_actions_tx: mpsc::Sender<crate::node_ws::NodePushAction>,
    push_actions_rx: Option<mpsc::Receiver<crate::node_ws::NodePushAction>>,
    push_driver_active: bool,
    /// IP-privacy safeguard (default `true`): never announce local/public `iroh` `SocketAddr`s
    /// to peers and never dial peer IPs directly — route all E2EE P2P control/DM frames strictly
    /// through `rune-node` RAM-only ephemeral relays.
    hide_ip_relay_only: bool,
    /// When `true` (user picked "Invisible" status), omit self from RAM-only online presence heartbeats.
    invisible_status: bool,
    p2p_bind_addr: Option<SocketAddr>,
    events_tx: broadcast::Sender<DaemonEvent>,
    updater: DaemonUpdater,
    plugins: PluginManager,
}

impl DaemonEngine {
    pub fn new(
        storage: DaemonStorage,
        kdf: KdfParams,
        p2p_bind_addr: Option<SocketAddr>,
    ) -> Self {
        let updater = DaemonUpdater::open_for_db(storage.db_path());
        let plugins = PluginManager::open_for_db(storage.db_path());
        let (events_tx, _) = broadcast::channel(512);
        let (push_actions_tx, push_actions_rx) = mpsc::channel(256);
        Self {
            profiles: ProfileManager::new(storage, kdf),
            node_client: NodeHttpClient::new(),
            mls: None,
            mls_groups: HashMap::new(),
            mls_group_dms: HashMap::new(),
            p2p: None,
            p2p_rx: None,
            p2p_wakeup_task: None,
            pending_secret_inbox: Vec::new(),
            ephemeral_super_secret_chats: HashMap::new(),
            voice_tracker: VoiceRoomTracker::new(),
            voice_session_seq: 0,
            active_voice_room: None,
            peer_addrs: HashMap::new(),
            profile_fetch_ts: HashMap::new(),
            last_kp_replenish_at: 0,
            local_reader_slot: Arc::new(tokio::sync::RwLock::new(None)),
            unlocked_flag: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            p2p_addr_slot: Arc::new(tokio::sync::RwLock::new(None)),
            node_ws: None,
            push_actions_tx,
            push_actions_rx: Some(push_actions_rx),
            push_driver_active: false,
            hide_ip_relay_only: true,
            invisible_status: false,
            p2p_bind_addr,
            events_tx,
            updater,
            plugins,
        }
    }

    pub fn unlocked_flag(&self) -> Arc<std::sync::atomic::AtomicBool> {
        Arc::clone(&self.unlocked_flag)
    }

    pub fn p2p_addr_slot(&self) -> Arc<tokio::sync::RwLock<Option<EndpointAddr>>> {
        Arc::clone(&self.p2p_addr_slot)
    }

    pub fn node_ws(&self) -> Option<crate::node_ws::NodeWsPool> {
        self.node_ws.clone()
    }

    /// Enables the background push driver (used by `IpcState`) and returns the push action receiver.
    pub fn take_push_actions_rx(&mut self) -> Option<mpsc::Receiver<crate::node_ws::NodePushAction>> {
        self.push_driver_active = true;
        self.push_actions_rx.take()
    }

    /// Synchronizes all active `NodeWsPool` subscriptions (nodes, guilds, presence peers, voice room, invisible flag).
    pub fn sync_node_ws_subscriptions(&self) {
        let Some(ws) = &self.node_ws else {
            return;
        };
        let Some(s) = self.profiles.active_session() else {
            return;
        };
        let mut nodes = self.collect_known_and_guild_nodes();
        let has_loopback = nodes.iter().any(is_loopback_node);
        if !has_loopback {
            let comm = default_community_public_node();
            if !nodes.iter().any(|n| n.node_id == comm.node_id) {
                nodes.push(comm);
            }
        }
        let mut guilds_by_node: HashMap<String, Vec<GuildId>> = HashMap::new();
        for g in s.social_graph.guilds.values() {
            if let Some(url) = g.primary_node.api_url.as_deref() {
                guilds_by_node
                    .entry(crate::node_ws::normalize_node_url(url))
                    .or_default()
                    .push(g.guild_id);
            }
            for bn in &g.backup_nodes {
                if let Some(url) = bn.api_url.as_deref() {
                    guilds_by_node
                        .entry(crate::node_ws::normalize_node_url(url))
                        .or_default()
                        .push(g.guild_id);
                }
            }
        }
        let mut peer_set: BTreeSet<RuneId> = BTreeSet::new();
        for fid in s.social_graph.friends.keys() {
            peer_set.insert(*fid);
        }
        for dm in s.social_graph.dm_chats.values() {
            peer_set.insert(dm.peer);
        }
        let presence_peers: Vec<RuneId> = peer_set.into_iter().take(512).collect();
        ws.update_state(crate::node_ws::NodeWsDesiredState {
            active: true,
            identity_secret: Some(s.identity.to_secret_bytes()),
            device_id: s.device.device_id().0.to_string(),
            invisible: self.invisible_status,
            nodes,
            guilds_by_node,
            presence_peers,
            active_voice_room: self.active_voice_room.clone(),
        });
    }

    pub fn updater_mut(&mut self) -> &mut DaemonUpdater {
        &mut self.updater
    }

    pub fn plugins(&self) -> PluginManager {
        self.plugins.clone()
    }

    pub fn local_reader_slot(
        &self,
    ) -> Arc<tokio::sync::RwLock<Option<crate::profile::LocalMessageReader>>> {
        Arc::clone(&self.local_reader_slot)
    }

    pub async fn refresh_local_reader(&self) {
        let next = self.profiles.local_message_reader();
        *self.local_reader_slot.write().await = next;
    }

    pub fn node_client(&self) -> NodeHttpClient {
        self.node_client.clone()
    }

    /// Returns currently active RAM-only `SuperSecret` sub-chats for UI snapshot hydration
    /// (strictly in-memory — NEVER persisted to SQLite).
    pub fn ephemeral_super_secret_chats(&self) -> Vec<DmChatRecord> {
        self.ephemeral_super_secret_chats.values().cloned().collect()
    }

    /// Pre-signs a lock-free RAM-only presence query for `peers` across ALL external known nodes,
    /// Collects all deduplicated known nodes, guild primary/backup nodes, group nodes, and friend routing hints.
    pub fn collect_known_and_guild_nodes(&self) -> Vec<NodeEndpoint> {
        let mut nodes: Vec<NodeEndpoint> = Vec::new();
        let push_unique = |list: &mut Vec<NodeEndpoint>, ep: &NodeEndpoint| {
            let Some(url) = ep.api_url.as_deref() else {
                return;
            };
            let norm = url.trim().trim_end_matches('/').to_ascii_lowercase();
            if norm.is_empty() {
                return;
            }
            if !list.iter().any(|existing| {
                existing.node_id == ep.node_id
                    || existing
                        .api_url
                        .as_deref()
                        .map(|u| u.trim().trim_end_matches('/').to_ascii_lowercase() == norm)
                        .unwrap_or(false)
            }) {
                list.push(ep.clone());
            }
        };
        if let Some(s) = self.profiles.active_session() {
            for n in &s.social_graph.known_nodes {
                push_unique(&mut nodes, n);
            }
            for g in s.social_graph.guilds.values() {
                push_unique(&mut nodes, &g.primary_node);
                for bn in &g.backup_nodes {
                    push_unique(&mut nodes, bn);
                }
            }
            for grp in s.social_graph.groups.values() {
                if let Some(pn) = grp.primary_node.as_ref() {
                    push_unique(&mut nodes, pn);
                }
            }
            for f in s.social_graph.friends.values() {
                for n in &f.routing_hints {
                    push_unique(&mut nodes, n);
                }
            }
        }
        nodes
    }

    /// friends' routing hint nodes, and guild home nodes so presence resolves immediately even
    /// before peers have exchanged any message or P2P handshake.
    pub fn prepare_presence_query(
        &self,
        peers: &[RuneId],
    ) -> Result<PreparedPresenceQuery, DaemonError> {
        let s = self
            .profiles
            .active_session()
            .ok_or(DaemonError::ProfileLocked)?;
        let mut nodes: Vec<NodeEndpoint> = Vec::new();
        let push_unique = |list: &mut Vec<NodeEndpoint>, ep: &NodeEndpoint| {
            let Some(url) = ep.api_url.as_deref() else {
                return;
            };
            let norm = url.trim().trim_end_matches('/').to_ascii_lowercase();
            if norm.is_empty() {
                return;
            }
            if !list.iter().any(|existing| {
                existing.node_id == ep.node_id
                    || existing
                        .api_url
                        .as_deref()
                        .map(|u| u.trim().trim_end_matches('/').to_ascii_lowercase() == norm)
                        .unwrap_or(false)
            }) {
                list.push(ep.clone());
            }
        };
        for n in s
            .social_graph
            .known_nodes
            .iter()
            .filter(|n| !is_loopback_node(n))
        {
            push_unique(&mut nodes, n);
        }
        for peer in peers {
            if let Some(f) = s.social_graph.friends.get(peer) {
                for n in f.routing_hints.iter().filter(|n| !is_loopback_node(n)) {
                    push_unique(&mut nodes, n);
                }
            }
        }
        for g in s.social_graph.guilds.values() {
            if !is_loopback_node(&g.primary_node) {
                push_unique(&mut nodes, &g.primary_node);
            }
            for bn in g.backup_nodes.iter().filter(|n| !is_loopback_node(n)) {
                push_unique(&mut nodes, bn);
            }
        }
        let has_loopback_test_node = s.social_graph.known_nodes.iter().any(is_loopback_node);
        if !has_loopback_test_node {
            // Include the community public relay so presence never split-brains from voice signaling!
            push_unique(&mut nodes, &default_community_public_node());
        }
        if nodes.is_empty() {
            for n in &s.social_graph.known_nodes {
                push_unique(&mut nodes, n);
            }
        }
        let announce_self = !self.invisible_status;
        let device_id_str = s.device.device_id().0.to_string();
        // Chunk peers into slices of 256 so contacts+guild members past 256 never silently show Offline!
        let mut chunks = Vec::new();
        for slice in peers.chunks(256) {
            chunks.push(NodeHttpClient::prepare_presence_query_with_device(
                &s.identity,
                Some(&device_id_str),
                slice,
                announce_self,
            )?);
        }
        let mut local_online = Vec::new();
        for peer in peers {
            if self
                .voice_tracker
                .latest_for_user(peer)
                .is_some_and(|st| st.active)
                && !local_online.contains(peer)
            {
                local_online.push(*peer);
            }
        }
        Ok(PreparedPresenceQuery {
            nodes,
            node_client: self.node_client.clone(),
            chunks,
            local_online,
            node_ws: self.node_ws.clone(),
        })
    }

    pub fn prepare_send_call_signal(
        &self,
        room_id: String,
        target: RuneId,
        signal_json: String,
        preferred_node: Option<NodeEndpoint>,
    ) -> Result<PreparedCallSignalSend, DaemonError> {
        let s = self
            .profiles
            .active_session()
            .ok_or(DaemonError::ProfileLocked)?;
        let mut nodes = Vec::new();
        if let Some(n) = preferred_node {
            nodes.push(n);
        }
        for n in self.resolve_voice_nodes(&room_id) {
            if !nodes.iter().any(|x| x.node_id == n.node_id) {
                nodes.push(n);
            }
        }
        if let Some(f) = s.social_graph.friends.get(&target) {
            for h in &f.routing_hints {
                if !nodes.iter().any(|x| x.node_id == h.node_id) {
                    nodes.push(h.clone());
                }
            }
        }
        if nodes.is_empty() {
            return Err(DaemonError::Network(
                "no connected node available for call signaling".into(),
            ));
        }
        Ok(PreparedCallSignalSend {
            nodes,
            node_client: self.node_client.clone(),
            identity_secret: s.identity.to_secret_bytes(),
            room_id,
            target,
            signal_json,
        })
    }

    pub fn prepare_poll_call_signals(
        &self,
        room_id: Option<String>,
        preferred_node: Option<NodeEndpoint>,
    ) -> Result<PreparedCallSignalPoll, DaemonError> {
        let s = self
            .profiles
            .active_session()
            .ok_or(DaemonError::ProfileLocked)?;
        let mut nodes = Vec::new();
        if let Some(n) = preferred_node {
            nodes.push(n);
        }
        if let Some(rid) = room_id.as_deref() {
            for n in self.resolve_voice_nodes(rid) {
                if !nodes.iter().any(|x| x.node_id == n.node_id) {
                    nodes.push(n);
                }
            }
        } else {
            let has_loopback = s.social_graph.known_nodes.iter().any(is_loopback_node);
            for n in self.collect_known_and_guild_nodes() {
                if (!has_loopback && is_loopback_node(&n)) || nodes.iter().any(|x| x.node_id == n.node_id) {
                    continue;
                }
                nodes.push(n);
            }
            if !has_loopback {
                let comm = default_community_public_node();
                if !nodes.iter().any(|x| x.node_id == comm.node_id) {
                    nodes.push(comm);
                }
            }
        }
        Ok(PreparedCallSignalPoll {
            nodes,
            node_client: self.node_client.clone(),
            identity_secret: s.identity.to_secret_bytes(),
            room_id,
        })
    }

    pub fn prepare_sync_room_voice_states(
        &self,
        room_id: String,
        preferred_node: Option<NodeEndpoint>,
    ) -> Result<PreparedVoiceRoomSync, DaemonError> {
        let s = self
            .profiles
            .active_session()
            .ok_or(DaemonError::ProfileLocked)?;
        let mut nodes = Vec::new();
        if let Some(n) = preferred_node {
            nodes.push(n);
        }
        for n in self.resolve_voice_nodes(&room_id) {
            if !nodes.iter().any(|x| x.node_id == n.node_id) {
                nodes.push(n);
            }
        }
        Ok(PreparedVoiceRoomSync {
            nodes,
            node_client: self.node_client.clone(),
            identity_secret: s.identity.to_secret_bytes(),
            room_id,
        })
    }

    pub fn prepare_sync_guild_voice_states(
        &self,
        guild_id: GuildId,
    ) -> Result<PreparedGuildVoiceSync, DaemonError> {
        let s = self
            .profiles
            .active_session()
            .ok_or(DaemonError::ProfileLocked)?;
        let node = s
            .social_graph
            .guilds
            .get(&guild_id)
            .map(|g| g.primary_node.clone())
            .ok_or_else(|| DaemonError::InvalidState("not in guild".into()))?;
        Ok(PreparedGuildVoiceSync {
            node,
            node_client: self.node_client.clone(),
            identity_secret: s.identity.to_secret_bytes(),
            guild_id,
        })
    }

    pub fn commit_verified_voice_states(&mut self, states: &[VoiceState]) {
        for st in states {
            let _ = self.voice_tracker.apply(st.clone());
        }
    }

    /// Re-syncs the P2P release seeder handle on the active `DaemonP2p` endpoint (if bound).
    pub async fn sync_p2p_release_seeder(&self) {
        if let Some(p2p) = &self.p2p {
            p2p.configure_release_seeder(
                self.updater.cache().clone(),
                self.updater.trusted_keys().to_vec(),
                self.updater.settings().seed_updates_p2p,
            )
            .await;
        }
    }

    pub fn get_update_settings(&self) -> DaemonEvent {
        self.updater.settings_event()
    }

    fn apply_runtime_privacy_prefs_from_json(&mut self, prefs_json: &str) {
        if let Ok(val) = serde_json::from_str::<serde_json::Value>(prefs_json) {
            if let Some(hide_ip) = val.get("hideIpViaRelay").and_then(|v| v.as_bool()) {
                self.hide_ip_relay_only = hide_ip;
                if hide_ip {
                    self.peer_addrs.clear();
                }
            }
            if let Some(invis) = val.get("invisibleStatus").and_then(|v| v.as_bool()) {
                self.invisible_status = invis;
            }
        }
    }

    pub async fn save_client_prefs(&mut self, prefs_json: &str) -> Result<(), DaemonError> {
        let was_invisible = self.invisible_status;
        self.apply_runtime_privacy_prefs_from_json(prefs_json);
        self.profiles
            .save_client_prefs_json(prefs_json, unix_now())
            .await?;
        // If user just switched into Invisible mode, immediately wipe RAM-only presence on ALL nodes.
        if self.invisible_status && !was_invisible {
            self.clear_own_presence_now().await;
        }
        self.sync_node_ws_subscriptions();
        Ok(())
    }

    async fn clear_own_presence_now(&self) {
        let clear_ctx = self.profiles.active_session().and_then(|s| {
            let my_id = s.identity.rune_id();
            let device_id_str = s.device.device_id().0.to_string();
            let mut nodes = self.collect_known_and_guild_nodes();
            let has_loopback = nodes.iter().any(is_loopback_node);
            if !has_loopback {
                let comm = default_community_public_node();
                if !nodes.iter().any(|n| n.node_id == comm.node_id) {
                    nodes.push(comm);
                }
            }
            nodes.retain(|n| n.api_url.is_some() && (has_loopback || !is_loopback_node(n)));
            let (path, headers) = NodeHttpClient::prepare_clear_presence_with_device(
                &s.identity,
                &my_id,
                Some(&device_id_str),
            )
            .ok()?;
            Some((nodes, path, headers))
        });
        if let Some((nodes, path, headers)) = clear_ctx {
            let client = self.node_client.clone();
            let futs = nodes.into_iter().map(|node| {
                let c = client.clone();
                let p = path.clone();
                let h = headers.clone();
                async move {
                    let _ = c.clear_presence_presigned(&node, &p, h).await;
                }
            });
            let _ = tokio::time::timeout(Duration::from_millis(900), join_all(futs)).await;
        }
    }

    pub async fn load_client_prefs(&self) -> Result<Option<String>, DaemonError> {
        self.profiles.load_client_prefs_json().await
    }

    pub async fn set_biometric_enabled(
        &self,
        profile_id: Uuid,
        enabled: bool,
    ) -> Result<(), DaemonError> {
        self.profiles
            .set_biometric_enabled(profile_id, enabled)
            .await
    }

    pub async fn is_biometric_enabled(&self, profile_id: Uuid) -> Result<bool, DaemonError> {
        self.profiles.is_biometric_enabled(profile_id).await
    }

    pub async fn verify_profile_password(
        &self,
        profile_id: Uuid,
        password: &str,
    ) -> Result<bool, DaemonError> {
        self.profiles
            .verify_profile_password(profile_id, password)
            .await
    }

    pub async fn update_update_settings(
        &mut self,
        mode: &str,
        auto_check: bool,
        seed_updates_p2p: bool,
        custom_manifest_url: Option<String>,
    ) -> Result<DaemonEvent, DaemonError> {
        let ev = self.updater.update_settings(
            mode,
            auto_check,
            seed_updates_p2p,
            custom_manifest_url,
        )?;
        if self.profiles.active_session().is_some()
            && let Ok(json) = serde_json::to_string(self.updater.settings())
        {
            self.profiles
                .save_update_settings_json(&json, unix_now())
                .await?;
        }
        self.sync_p2p_release_seeder().await;
        Ok(ev)
    }

    /// Captures a lock-free snapshot of inputs so `CheckForUpdates` and `DownloadUpdate` can
    /// execute network I/O outside `Mutex<DaemonEngine>` without freezing the app.
    pub fn snapshot_update_context(&self) -> UpdateExecutionContext {
        let known_nodes: Vec<NodeEndpoint> = self
            .profiles
            .active_session()
            .map(|s| s.social_graph.known_nodes.clone())
            .unwrap_or_default();
        self.updater.snapshot_context(
            known_nodes,
            self.p2p.clone(),
            self.peer_addrs.clone(),
            self.node_client.clone(),
            self.events_tx.clone(),
        )
    }

    pub fn commit_update_check(&mut self, outcome: CheckUpdateOutcome) -> DaemonEvent {
        self.updater.commit_check_outcome(outcome)
    }

    pub async fn commit_update_download(&mut self, outcome: DownloadUpdateOutcome) -> DaemonEvent {
        let ev = self.updater.commit_download_outcome(outcome);
        self.sync_p2p_release_seeder().await;
        ev
    }

    pub async fn check_for_updates(&mut self) -> DaemonEvent {
        let known_nodes: Vec<NodeEndpoint> = self
            .profiles
            .active_session()
            .map(|s| s.social_graph.known_nodes.clone())
            .unwrap_or_default();
        self.updater
            .check_for_updates(
                &known_nodes,
                self.p2p.clone(),
                &self.peer_addrs,
                &self.node_client,
                &self.events_tx,
            )
            .await
    }

    pub async fn download_update(&mut self) -> Result<DaemonEvent, DaemonError> {
        let known_nodes: Vec<NodeEndpoint> = self
            .profiles
            .active_session()
            .map(|s| s.social_graph.known_nodes.clone())
            .unwrap_or_default();
        let ev = self
            .updater
            .download_update(
                &known_nodes,
                self.p2p.clone(),
                &self.peer_addrs,
                &self.node_client,
                &self.events_tx,
            )
            .await?;
        self.sync_p2p_release_seeder().await;
        Ok(ev)
    }

    pub async fn apply_update(&self) -> Result<DaemonEvent, DaemonError> {
        self.updater.apply_update(self.profiles.storage()).await
    }

    pub fn subscribe_events(&self) -> broadcast::Receiver<DaemonEvent> {
        self.events_tx.subscribe()
    }

    pub fn profiles(&self) -> &ProfileManager {
        &self.profiles
    }

    pub fn profiles_mut(&mut self) -> &mut ProfileManager {
        &mut self.profiles
    }

    pub fn voice_tracker(&self) -> &VoiceRoomTracker {
        &self.voice_tracker
    }

    pub fn p2p_addr(&self) -> Option<EndpointAddr> {
        self.p2p.as_ref().map(|p| p.endpoint_addr())
    }

    pub fn set_hide_ip_relay_only(&mut self, hide_ip: bool) {
        self.hide_ip_relay_only = hide_ip;
        if hide_ip {
            self.peer_addrs.clear();
        }
    }

    pub fn register_peer_addr(&mut self, peer: RuneId, addr: EndpointAddr) {
        // NEVER silently override `self.hide_ip_relay_only` when registering a peer endpoint:
        // direct P2P dialing remains strictly gated on the user's explicit IP-protection setting.
        const MAX_PEER_ADDRS: usize = 4096;
        if self.peer_addrs.len() >= MAX_PEER_ADDRS
            && !self.peer_addrs.contains_key(&peer)
            && let Some(evict) = self.peer_addrs.keys().next().copied()
        {
            self.peer_addrs.remove(&evict);
        }
        self.peer_addrs.insert(peer, addr);
    }

    async fn persist_mls_state(&self) -> Result<(), DaemonError> {
        if let Some(mls) = self.mls.as_ref() {
            let snapshot = mls.export_snapshot()?;
            self.profiles
                .save_encrypted_mls_snapshot(&snapshot, unix_now())
                .await?;
        }
        Ok(())
    }

    async fn start_session_subsystems(&mut self) -> Result<(), DaemonError> {
        // Strictly tear down & wipe any prior session's runtime subsystems/caches first
        // so zero state (MLS, P2P, peer_addrs, pending secret inbox, SuperSecret chats,
        // voice tracker, or updater settings) can ever cross between profiles.
        self.stop_session_subsystems().await;

        let (rune_id, device_id, dev_copy, guild_ids, group_ids) = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            let (ed, x) = s.device.to_secret_bytes();
            let gids: Vec<GuildId> = s.social_graph.guilds.keys().copied().collect();
            let grps: Vec<GroupId> = s.social_graph.groups.keys().copied().collect();
            (
                s.identity.rune_id(),
                s.device.device_id(),
                rune_core::keys::DeviceKeyPair::from_bytes(ed, x),
                gids,
                grps,
            )
        };

        // Load this profile's DEK-encrypted update settings (or clean defaults for a fresh account).
        if let Ok(Some(raw_upd)) = self.profiles.load_update_settings_json().await
            && let Ok(parsed) = serde_json::from_str::<rune_updater::UpdateSettings>(&raw_upd)
        {
            self.updater.set_settings(parsed);
        } else {
            self.updater.reset_to_default_settings();
        }

        // Default IP protection ON (`hide_ip_relay_only = true`) and visible presence unless prefs override.
        self.hide_ip_relay_only = true;
        self.invisible_status = false;
        if let Ok(Some(raw_prefs)) = self.profiles.load_client_prefs_json().await {
            self.apply_runtime_privacy_prefs_from_json(&raw_prefs);
        }

        self.mls_groups.clear();
        self.mls_group_dms.clear();
        if let Some(raw_mls) = self.profiles.load_encrypted_mls_snapshot().await? {
            let mls = MlsClient::import_snapshot(&raw_mls)?;
            for gid in guild_ids {
                if let Some(group) = mls.load_group(gid.0.as_bytes())? {
                    self.mls_groups.insert(gid, group);
                }
            }
            for grpid in group_ids {
                if let Some(group) = mls.load_group(grpid.0.as_bytes())? {
                    self.mls_group_dms.insert(grpid, group);
                }
            }
            self.mls = Some(mls);
        } else {
            self.mls = Some(MlsClient::new(rune_id, device_id)?);
            self.persist_mls_state().await?;
        }

        let (p2p, rx) = DaemonP2p::bind(rune_id, &dev_copy, self.p2p_bind_addr, vec![]).await?;
        p2p.configure_release_seeder(
            self.updater.cache().clone(),
            self.updater.trusted_keys().to_vec(),
            self.updater.settings().seed_updates_p2p,
        )
        .await;
        let p2p_arc = Arc::new(p2p);
        let p2p_addr_now = p2p_arc.endpoint_addr();
        self.p2p = Some(p2p_arc);
        if self.push_driver_active {
            // Wake the background push driver immediately whenever a direct iroh P2P frame arrives (< 2ms)!
            let (fwd_tx, fwd_rx) = mpsc::channel(256);
            let wake_tx = self.push_actions_tx.clone();
            let mut raw_rx = rx;
            self.p2p_wakeup_task = Some(tokio::spawn(async move {
                while let Some(ev) = raw_rx.recv().await {
                    if fwd_tx.send(ev).await.is_err() {
                        break;
                    }
                    let _ = wake_tx.try_send(crate::node_ws::NodePushAction::DrainP2pInbox);
                }
            }));
            self.p2p_rx = Some(fwd_rx);
        } else {
            self.p2p_rx = Some(rx);
        }
        self.unlocked_flag
            .store(true, std::sync::atomic::Ordering::Relaxed);
        *self.p2p_addr_slot.write().await = Some(p2p_addr_now);
        self.refresh_local_reader().await;
        if self.push_driver_active {
            if self.node_ws.is_none() {
                self.node_ws = Some(crate::node_ws::NodeWsPool::spawn(
                    self.events_tx.clone(),
                    self.push_actions_tx.clone(),
                ));
            }
            self.sync_node_ws_subscriptions();
        }
        Ok(())
    }

    async fn stop_session_subsystems(&mut self) {
        self.unlocked_flag
            .store(false, std::sync::atomic::Ordering::Relaxed);
        *self.p2p_addr_slot.write().await = None;
        *self.local_reader_slot.write().await = None;
        self.active_voice_room = None;
        if let Some(ws) = &self.node_ws {
            ws.clear().await;
        }
        if let Some(task) = self.p2p_wakeup_task.take() {
            task.abort();
        }
        self.mls = None;
        self.mls_groups.clear();
        self.mls_group_dms.clear();
        self.p2p_rx = None;
        self.pending_secret_inbox.clear();
        self.ephemeral_super_secret_chats.clear();
        self.voice_tracker = VoiceRoomTracker::new();
        self.voice_session_seq = 0;
        self.peer_addrs.clear();
        self.profile_fetch_ts.clear();
        self.last_kp_replenish_at = 0;
        self.updater.reset_to_default_settings();
        if let Some(p2p) = self.p2p.take() {
            p2p.shutdown().await;
        }
    }

    /// Handles `RemoteAccountDeleted(Some(tombstone))` from any node call by cryptographically
    /// verifying the `AccountTombstone` and executing an immediate local self-wipe!
    async fn handle_node_result<T>(&mut self, res: Result<T, DaemonError>) -> Result<T, DaemonError> {
        match res {
            Ok(v) => Ok(v),
            Err(DaemonError::RemoteAccountDeleted(Some(ts))) => {
                if self.profiles.apply_incoming_account_tombstone(&ts).await? {
                    self.stop_session_subsystems().await;
                    let _ = self.events_tx.send(DaemonEvent::AccountWiped {
                        reason: "verified AccountTombstone received from node".into(),
                    });
                }
                Err(DaemonError::AccountTombstoned)
            }
            Err(other) => Err(other),
        }
    }

    // -------------------------------------------------------------------------
    // Profile Lifecycle
    // -------------------------------------------------------------------------

    pub async fn list_visible_profiles(&self) -> Result<Vec<LocalProfileSummary>, DaemonError> {
        self.profiles.list_visible_profiles().await
    }

    pub async fn create_account(
        &mut self,
        display_name: impl Into<String>,
        local_password: &str,
        hidden: bool,
        words: SeedWordCount,
        device_label: impl Into<String>,
    ) -> Result<CreatedAccount, DaemonError> {
        let created = self
            .profiles
            .create_account(display_name, local_password, hidden, words, device_label, unix_now())
            .await?;
        self.start_session_subsystems().await?;
        let _ = self.events_tx.send(DaemonEvent::AccountCreated {
            profile_id: created.profile_id,
            rune_id: created.rune_id,
            mnemonic: created.mnemonic.clone(),
        });
        Ok(created)
    }

    pub async fn recover_from_seed(
        &mut self,
        mnemonic: &str,
        display_name: impl Into<String>,
        local_password: &str,
        hidden: bool,
        device_label: impl Into<String>,
        vault_node: Option<&NodeEndpoint>,
    ) -> Result<(Uuid, RuneId), DaemonError> {
        let (pid, rune_id, _resolved_name) = self
            .recover_from_seed_full(
                mnemonic,
                display_name.into(),
                local_password,
                hidden,
                device_label.into(),
                vault_node.cloned(),
                None,
                vault_node.is_none(),
            )
            .await?;
        Ok((pid, rune_id))
    }

    /// Full cross-device seed-phrase sign-in:
    /// 1. Derives root `IdentityKey` + `VaultKey` and forges a fresh Device Rune for this device.
    /// 2. Automatically queries explicit/custom/community public nodes for the latest E2EE `ProfileVaultBlob`
    ///    and signed `UserProfileCard`, restoring display name, bio, avatar, friends, chats, groups,
    ///    guilds, and private nodes without requiring manual node URLs.
    /// 3. Appends this new device's `DeviceCertificate` to the user's signed `UserProfileCard` and
    ///    publishes it so existing devices immediately see the newly linked Device Rune.
    #[allow(clippy::too_many_arguments)]
    pub async fn recover_from_seed_full(
        &mut self,
        mnemonic: &str,
        display_name: String,
        local_password: &str,
        hidden: bool,
        device_label: String,
        vault_node: Option<NodeEndpoint>,
        vault_address: Option<String>,
        auto_probe_community_node: bool,
    ) -> Result<(Uuid, RuneId, String), DaemonError> {
        let user_supplied_name = display_name.trim().to_string();
        let initial_name = if user_supplied_name.is_empty() {
            "Rune".to_string()
        } else {
            user_supplied_name.clone()
        };

        let (pid, rune_id, _cert) = self
            .profiles
            .recover_from_seed(
                mnemonic,
                initial_name,
                local_password,
                hidden,
                device_label,
                unix_now(),
            )
            .await?;
        self.start_session_subsystems().await?;

        let mut candidate_nodes: Vec<NodeEndpoint> = Vec::new();
        if let Some(node) = vault_node {
            candidate_nodes.push(node);
        }
        if let Some(addr) = vault_address.as_deref().map(str::trim).filter(|s| !s.is_empty())
            && let Ok(Ok((ep, _, _))) = tokio::time::timeout(
                Duration::from_secs(4),
                self.connect_node_address(addr),
            )
            .await
            && !candidate_nodes.iter().any(|n| n.node_id == ep.node_id)
        {
            candidate_nodes.push(ep);
        }
        if auto_probe_community_node {
            let comm = default_community_public_node();
            if !candidate_nodes.iter().any(|n| n.node_id == comm.node_id) {
                candidate_nodes.push(comm);
            }
        }

        // 1. Pull the newest verified E2EE Vault across all candidate nodes in parallel (best-effort).
        let mut best_vault: Option<(u64, rune_proto::SocialGraph, NodeEndpoint)> = None;
        if !candidate_nodes.is_empty() {
            let (id_bytes, my_id) = {
                let s = self
                    .profiles
                    .active_session()
                    .ok_or(DaemonError::ProfileLocked)?;
                (s.identity.to_secret_bytes(), s.identity.rune_id())
            };
            let client = self.node_client.clone();
            let futs = candidate_nodes.iter().cloned().map(|node| {
                let c = client.clone();
                let id_copy = IdentityKeyPair::from_secret_bytes(id_bytes);
                async move {
                    let res = tokio::time::timeout(
                        Duration::from_secs(4),
                        c.get_vault(&node, &my_id, Some(&id_copy), None),
                    )
                    .await;
                    (node, res)
                }
            });
            let results = join_all(futs).await;
            for (node, res) in results {
                let Ok(node_res) = res else { continue };
                match self.handle_node_result(node_res).await {
                    Ok(Some(blob)) => {
                        let dec = {
                            let Some(s) = self.profiles.active_session() else {
                                return Err(DaemonError::ProfileLocked);
                            };
                            decrypt_vault_blob(&s.vault_key, &blob)
                        };
                        if let Ok(graph) = dec {
                            let ver = blob.version.max(graph.version);
                            if best_vault.as_ref().is_none_or(|(bver, _, _)| ver > *bver) {
                                best_vault = Some((ver, graph, node));
                            }
                        }
                    }
                    Ok(None) => {}
                    Err(DaemonError::AccountTombstoned) => return Err(DaemonError::AccountTombstoned),
                    Err(_) => {}
                }
            }
        }

        let mut restored_from_vault = false;
        if let Some((_ver, mut graph, source_node)) = best_vault {
            restored_from_vault = true;
            if !graph
                .known_nodes
                .iter()
                .any(|n| n.node_id == source_node.node_id)
            {
                graph.known_nodes.push(source_node);
            }
            // Ensure any newly supplied custom node is preserved too.
            for cn in &candidate_nodes {
                if !is_loopback_node(cn)
                    && !graph.known_nodes.iter().any(|n| n.node_id == cn.node_id)
                {
                    graph.known_nodes.push(cn.clone());
                }
            }
            if let Some(s) = self.profiles.active_session_mut() {
                s.social_graph = graph;
            }
        } else if auto_probe_community_node {
            // Ensure default public node is known so this new device can immediately talk/sync.
            let comm = default_community_public_node();
            if let Some(s) = self.profiles.active_session_mut()
                && !s.social_graph.known_nodes.iter().any(|n| n.node_id == comm.node_id)
            {
                s.social_graph.known_nodes.push(comm);
            }
        }

        // 2. Fetch existing signed `UserProfileCard` to recover real nickname/bio/avatar + existing Device Runes!
        let mut profile_nodes = candidate_nodes.clone();
        if let Some(s) = self.profiles.active_session() {
            for n in &s.social_graph.known_nodes {
                if !profile_nodes.iter().any(|x| x.node_id == n.node_id) {
                    profile_nodes.push(n.clone());
                }
            }
        }
        let mut latest_card: Option<UserProfileCard> = None;
        if !profile_nodes.is_empty() {
            let (id_bytes, my_id) = {
                let s = self
                    .profiles
                    .active_session()
                    .ok_or(DaemonError::ProfileLocked)?;
                (s.identity.to_secret_bytes(), s.identity.rune_id())
            };
            let client = self.node_client.clone();
            let futs = profile_nodes.iter().cloned().map(|node| {
                let c = client.clone();
                let id_copy = IdentityKeyPair::from_secret_bytes(id_bytes);
                async move {
                    tokio::time::timeout(
                        Duration::from_secs(3),
                        c.get_user_profile(&node, &my_id, Some(&id_copy), None),
                    )
                    .await
                }
            });
            for res in join_all(futs).await {
                let Ok(node_res) = res else { continue };
                match self.handle_node_result(node_res).await {
                    Ok(Some(card)) => {
                        if card.rune_id == my_id
                            && verify_user_profile_card(&card).is_ok()
                            && latest_card
                                .as_ref()
                                .is_none_or(|cur| card.version > cur.version)
                        {
                            latest_card = Some(card);
                        }
                    }
                    Ok(None) => {}
                    Err(DaemonError::AccountTombstoned) => return Err(DaemonError::AccountTombstoned),
                    Err(_) => {}
                }
            }
        }

        // 3. Resolve real display name (never fall back to "Восстановленный профиль"!).
        let is_placeholder_name = |name: &str| {
            let t = name.trim();
            t.is_empty()
                || t.eq_ignore_ascii_case("rune")
                || t.eq_ignore_ascii_case("recovered profile")
                || t == "Восстановленный профиль"
        };

        let resolved_name = {
            let s = self
                .profiles
                .active_session_mut()
                .ok_or(DaemonError::ProfileLocked)?;

            if let Some(card) = &latest_card
                && (!restored_from_vault || is_placeholder_name(&s.social_graph.display_name))
            {
                if !is_placeholder_name(&card.display_name) {
                    s.social_graph.display_name = card.display_name.clone();
                }
                if s.social_graph.bio.is_empty() && !card.bio.is_empty() {
                    s.social_graph.bio = card.bio.clone();
                }
                if s.social_graph.avatar_ref.is_none() && card.avatar_ref.is_some() {
                    s.social_graph.avatar_ref = card.avatar_ref.clone();
                }
            }

            if is_placeholder_name(&s.social_graph.display_name) {
                if !is_placeholder_name(&user_supplied_name) {
                    s.social_graph.display_name = user_supplied_name.clone();
                } else {
                    s.social_graph.display_name = rune_id.short_display("rune");
                }
            }

            s.display_name = s.social_graph.display_name.clone();
            s.display_name.clone()
        };

        let now = unix_now();
        self.profiles
            .storage()
            .update_profile_display_name(pid, &resolved_name)
            .await?;
        self.profiles.save_active_social_graph(now).await?;

        // 4. Register this device's new `DeviceCertificate` into `UserProfileCard` (preserving
        //    all previously linked devices!) and publish to known nodes best-effort.
        let updated_card = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            let mut merged_devices = latest_card
                .as_ref()
                .map(|c| c.devices.clone())
                .unwrap_or_default();
            let revoked = latest_card
                .as_ref()
                .map(|c| c.revoked_devices.clone())
                .unwrap_or_default();
            merged_devices.retain(|d| {
                d.device_pubkey != s.device_cert.device_pubkey
                    && !revoked.iter().any(|r| r.device_pubkey == d.device_pubkey)
            });
            merged_devices.push(s.device_cert.clone());
            let next_ver = latest_card.as_ref().map(|c| c.version).unwrap_or(0).saturating_add(1);
            sign_user_profile_card(
                &s.identity,
                next_ver,
                s.social_graph.display_name.clone(),
                s.social_graph.bio.clone(),
                s.social_graph.avatar_ref.clone(),
                merged_devices,
                revoked,
                now,
            )?
        };
        self.profiles
            .storage()
            .save_user_profile(pid, &updated_card)
            .await?;

        if !profile_nodes.is_empty() {
            let client = self.node_client.clone();
            let card_clone = updated_card.clone();
            let futs = profile_nodes.into_iter().map(|node| {
                let c = client.clone();
                let card_ref = card_clone.clone();
                async move {
                    let _ = tokio::time::timeout(
                        Duration::from_secs(3),
                        c.put_user_profile(&node, &card_ref, None),
                    )
                    .await;
                }
            });
            let _ = join_all(futs).await;
        }

        // 5. Best-effort hydrate guild configs for restored guilds so channels/names show up immediately.
        let restored_guild_ids: Vec<GuildId> = self
            .profiles
            .active_session()
            .map(|s| s.social_graph.guilds.keys().copied().collect())
            .unwrap_or_default();
        for gid in restored_guild_ids {
            let _ = tokio::time::timeout(
                Duration::from_secs(3),
                self.refresh_latest_guild_config(&gid),
            )
            .await;
        }

        Ok((pid, rune_id, resolved_name))
    }

    /// Imports an encrypted `.rune-profile` backup file onto this device and signs straight in.
    pub async fn import_profile_backup_b64(
        &mut self,
        bytes_b64: &str,
        backup_password: &str,
        local_password: &str,
        hidden: bool,
        device_label: impl Into<String>,
    ) -> Result<(Uuid, RuneId, String), DaemonError> {
        let raw = base64::engine::general_purpose::STANDARD
            .decode(bytes_b64.trim())
            .map_err(|e| DaemonError::InvalidState(format!("invalid backup base64: {e}")))?;
        let backup: rune_proto::EncryptedProfileBackup = postcard::from_bytes(&raw)
            .map_err(|e| DaemonError::InvalidState(format!("invalid .rune-profile file: {e}")))?;
        let (pid, rune_id, _cert) = self
            .profiles
            .import_backup_file(
                &backup,
                backup_password,
                local_password,
                hidden,
                device_label,
                unix_now(),
            )
            .await?;
        self.start_session_subsystems().await?;
        let display_name = self
            .profiles
            .active_session()
            .map(|s| s.display_name.clone())
            .unwrap_or_else(|| rune_id.short_display("rune"));
        Ok((pid, rune_id, display_name))
    }

    /// Deletes a local profile from THIS device without unlocking (login screen removal).
    pub async fn delete_local_profile(&mut self, profile_id: Uuid) -> Result<bool, DaemonError> {
        let was_active = self
            .profiles
            .active_session()
            .is_some_and(|s| s.profile_id == profile_id);
        let deleted = self
            .profiles
            .delete_local_profile_unauthenticated(profile_id)
            .await?;
        if was_active {
            self.stop_session_subsystems().await;
        }
        if deleted {
            let _ = self
                .events_tx
                .send(DaemonEvent::LocalProfileDeleted { profile_id });
        }
        Ok(deleted)
    }

    pub async fn unlock_profile(
        &mut self,
        profile_id: Option<Uuid>,
        password: &str,
    ) -> Result<ProfileUnlockResult, DaemonError> {
        let res = self.profiles.unlock_profile(profile_id, password).await?;
        match &res {
            ProfileUnlockResult::Unlocked {
                profile_id,
                rune_id,
                display_name,
            } => {
                self.start_session_subsystems().await?;
                let _ = self.events_tx.send(DaemonEvent::ProfileUnlocked {
                    profile_id: *profile_id,
                    rune_id: *rune_id,
                    display_name: display_name.clone(),
                });
            }
            ProfileUnlockResult::DuressWiped { .. } => {
                self.stop_session_subsystems().await;
                let _ = self.events_tx.send(DaemonEvent::AccountWiped {
                    reason: "duress wipe".into(),
                });
            }
            ProfileUnlockResult::MaxAttemptsWiped { .. } => {
                self.stop_session_subsystems().await;
                let _ = self.events_tx.send(DaemonEvent::AccountWiped {
                    reason: "max wrong password attempts".into(),
                });
            }
            ProfileUnlockResult::InvalidPassword { .. } => {}
        }
        Ok(res)
    }

    pub async fn lock_profile(&mut self) {
        // Leave any active voice room & notify peers immediately before wiping keys so peers never see a ghost user.
        let _ = tokio::time::timeout(
            std::time::Duration::from_millis(2000),
            self.leave_active_voice_now(),
        )
        .await;
        // Best-effort immediate RAM-only offline signal so friends see us go offline at once.
        let clear_ctx = self.profiles.active_session().and_then(|s| {
            let my_id = s.identity.rune_id();
            let mut nodes: Vec<NodeEndpoint> = s
                .social_graph
                .known_nodes
                .iter()
                .filter(|n| !is_loopback_node(n) && n.api_url.is_some())
                .cloned()
                .collect();
            if nodes.is_empty() {
                nodes = s
                    .social_graph
                    .known_nodes
                    .iter()
                    .filter(|n| n.api_url.is_some())
                    .cloned()
                    .collect();
            }
            if nodes.is_empty() {
                return None;
            }
            NodeHttpClient::prepare_clear_presence(&s.identity, &my_id)
                .ok()
                .map(|(path, headers)| (nodes, self.node_client.clone(), path, headers))
        });
        if let Some((nodes, client, path, headers)) = clear_ctx {
            let futs = nodes.into_iter().map(|node| {
                let c = client.clone();
                let p = path.clone();
                let h = headers.clone();
                async move {
                    let _ = c.clear_presence_presigned(&node, &p, h).await;
                }
            });
            let _ = tokio::time::timeout(
                std::time::Duration::from_millis(1200),
                futures_util::future::join_all(futs),
            )
            .await;
        }
        self.profiles.lock_profile();
        self.stop_session_subsystems().await;
        let _ = self.events_tx.send(DaemonEvent::ProfileLocked);
    }

    pub async fn delete_from_this_device(
        &mut self,
        confirm_password: &str,
    ) -> Result<(), DaemonError> {
        let _rev = self
            .profiles
            .delete_from_this_device(confirm_password, unix_now())
            .await?;
        self.stop_session_subsystems().await;
        let _ = self.events_tx.send(DaemonEvent::AccountWiped {
            reason: "account deleted from this device".into(),
        });
        Ok(())
    }

    pub async fn delete_account_everywhere(
        &mut self,
        confirm_password: &str,
        nodes_to_notify: &[NodeEndpoint],
    ) -> Result<(), DaemonError> {
        let tombstone = self
            .profiles
            .delete_account_everywhere(confirm_password, unix_now())
            .await?;
        self.stop_session_subsystems().await;
        // Notify all nodes in parallel with a strict 2.5s timeout so unreachable/dead nodes
        // NEVER hang account deletion or exceed the UI IPC command timeout!
        let client = self.node_client.clone();
        let futs = nodes_to_notify.iter().cloned().map(|node| {
            let c = client.clone();
            let ts = tombstone.clone();
            async move {
                let _ = tokio::time::timeout(
                    Duration::from_millis(2500),
                    c.submit_tombstone(&node, &ts),
                )
                .await;
            }
        });
        let _ = join_all(futs).await;
        let _ = self.events_tx.send(DaemonEvent::AccountWiped {
            reason: "account deleted globally".into(),
        });
        Ok(())
    }

    // -------------------------------------------------------------------------
    // Friends, Contact Runes, and Vault Sync
    // -------------------------------------------------------------------------

    pub fn generate_contact_rune(&self, mut routing_hints: Vec<NodeEndpoint>) -> Result<String, DaemonError> {
        let s = self
            .profiles
            .active_session()
            .ok_or(DaemonError::ProfileLocked)?;
        if routing_hints.is_empty() {
            for n in s
                .social_graph
                .known_nodes
                .iter()
                .filter(|n| !is_loopback_node(n))
                .take(4)
            {
                routing_hints.push(n.clone());
            }
        }
        let mut friend_token = [0u8; 16];
        OsRng.fill_bytes(&mut friend_token);
        let link = RuneLink::User(UserRuneLink {
            identity_pubkey: s.identity.rune_id(),
            x25519_pubkey: s.device.x25519_public(),
            display_name: Some(s.display_name.clone()),
            routing_hints,
            friend_token,
            node_access_ticket: None,
        });
        Ok(link.encode()?)
    }

    pub async fn add_friend_from_rune(
        &mut self,
        link: &str,
        peer_p2p_addr: Option<EndpointAddr>,
    ) -> Result<RuneId, DaemonError> {
        let parsed = RuneLink::decode(link)?;
        let RuneLink::User(u) = parsed else {
            return Err(DaemonError::InvalidState("expected rune://user/... link".into()));
        };
        let friend_id = u.identity_pubkey;
        let now = unix_now();
        let (pid, my_id, my_name, my_x25519, my_hints, friend_display, peer_nodes_to_probe) = {
            let s = self
                .profiles
                .active_session_mut()
                .ok_or(DaemonError::ProfileLocked)?;
            let my_id = s.identity.rune_id();
            if friend_id == my_id {
                return Err(DaemonError::InvalidState(
                    "cannot add your own rune as a friend".into(),
                ));
            }
            // Automatically merge friend's external routing hints into known_nodes unless explicitly removed.
            for hint in &u.routing_hints {
                let node_deleted = s.social_graph.deleted_known_nodes.contains_key(&hint.node_id)
                    && s.social_graph.known_node_added_at.get(&hint.node_id).copied().unwrap_or(0)
                        <= s.social_graph.deleted_known_nodes.get(&hint.node_id).copied().unwrap_or(0);
                if !is_loopback_node(hint)
                    && !node_deleted
                    && !s.social_graph.known_nodes.iter().any(|n| n.node_id == hint.node_id)
                {
                    s.social_graph.known_nodes.push(hint.clone());
                    s.social_graph
                        .known_node_added_at
                        .entry(hint.node_id)
                        .and_modify(|t| *t = (*t).max(now))
                        .or_insert(now);
                }
            }
            let incoming_name = u
                .display_name
                .clone()
                .unwrap_or_else(|| friend_id.short_display("user"));
            let add_ts = s
                .social_graph
                .deleted_friends
                .get(&friend_id)
                .map(|&dt| now.max(dt.saturating_add(1)))
                .unwrap_or(now);
            s.social_graph
                .friends
                .entry(friend_id)
                .and_modify(|existing| {
                    existing.x25519_pubkey = Some(u.x25519_pubkey);
                    existing.added_at = existing.added_at.max(add_ts);
                    if !incoming_name.trim().is_empty() {
                        existing.display_name = incoming_name.clone();
                    }
                    for h in &u.routing_hints {
                        if !existing.routing_hints.iter().any(|n| n.node_id == h.node_id) {
                            existing.routing_hints.push(h.clone());
                        }
                    }
                })
                .or_insert_with(|| FriendRecord {
                    rune_id: friend_id,
                    x25519_pubkey: Some(u.x25519_pubkey),
                    display_name: incoming_name.clone(),
                    petname: None,
                    routing_hints: u.routing_hints.clone(),
                    chat_level: PrivacyLevel::Common,
                    pinned: false,
                    sort_order: 0,
                    added_at: add_ts,
                });
            let my_hints: Vec<NodeEndpoint> = s
                .social_graph
                .known_nodes
                .iter()
                .filter(|n| !is_loopback_node(n) && n.api_url.is_some())
                .take(4)
                .cloned()
                .collect();
            let probe_nodes = resolve_peer_mailbox_candidates(&s.social_graph, &friend_id, None);
            (
                s.profile_id,
                my_id,
                s.display_name.clone(),
                s.device.x25519_public(),
                my_hints,
                incoming_name,
                probe_nodes,
            )
        };
        self.profiles.save_active_social_graph(now).await?;
        if !self.hide_ip_relay_only
            && let Some(addr) = peer_p2p_addr
        {
            self.peer_addrs.insert(friend_id, addr);
        }

        // Prepare our signed UserProfileCard so the peer immediately receives our avatar, bio & privacy flag.
        let my_card = self.load_or_build_own_profile_card(pid, my_id, now).await;

        // 1. Send authenticated mutual FriendHello over P2P / RAM relay + replicated multi-node Mailbox
        //    so we immediately appear in the friend's contact list on any reachable node!
        self.send_peer_control_or_mailbox(
            &friend_id,
            PeerChatControlKind::FriendHello {
                display_name: my_name,
                x25519_pubkey: my_x25519,
                routing_hints: my_hints,
                profile_card: my_card.map(Box::new),
                request_reciprocal: true,
            },
            true,
        )
        .await;
        self.announce_my_endpoint_to_peer(&friend_id).await;

        // 2. Best-effort fetch of friend's latest signed profile card across reachable nodes.
        for node in peer_nodes_to_probe.into_iter().take(3) {
            if let Ok(Ok(Some(card))) = tokio::time::timeout(
                Duration::from_secs(2),
                self.fetch_user_profile(&node, &friend_id),
            )
            .await
            {
                let _ = self.events_tx.send(DaemonEvent::ProfileUpdated { card });
                break;
            }
        }

        let _ = self.events_tx.send(DaemonEvent::FriendAdded {
            rune_id: friend_id,
            display_name: friend_display,
        });
        Ok(friend_id)
    }

    async fn load_or_build_own_profile_card(
        &self,
        pid: Uuid,
        my_id: RuneId,
        now: i64,
    ) -> Option<UserProfileCard> {
        if let Ok(Some(card)) = self.profiles.storage().load_user_profile(pid, &my_id).await {
            return Some(card);
        }
        let s = self.profiles.active_session()?;
        let card = sign_user_profile_card(
            &s.identity,
            1,
            s.display_name.clone(),
            s.social_graph.bio.clone(),
            s.social_graph.avatar_ref.clone(),
            vec![s.device_cert.clone()],
            vec![],
            now,
        )
        .ok()?;
        let _ = self.profiles.storage().save_user_profile(pid, &card).await;
        Some(card)
    }

    /// Periodically replenishes single-use MLS `KeyPackage`s (every 15 minutes) across connected
    /// remote nodes so users never exhaust their 8 initial KeyPackages during long sessions.
    pub async fn replenish_key_packages_if_needed(&mut self, now: i64) {
        const KP_REPLENISH_INTERVAL_SECS: i64 = 15 * 60;
        if self.profiles.active_session().is_none() || self.mls.is_none() {
            return;
        }
        if self.last_kp_replenish_at != 0
            && now.saturating_sub(self.last_kp_replenish_at) < KP_REPLENISH_INTERVAL_SECS
        {
            return;
        }
        self.last_kp_replenish_at = now;
        let mut nodes = self.collect_known_and_guild_nodes();
        let has_loopback = nodes.iter().any(is_loopback_node);
        if !has_loopback {
            let comm = default_community_public_node();
            if !nodes.iter().any(|n| n.node_id == comm.node_id) {
                nodes.push(comm);
            }
        }
        nodes.retain(|n| n.api_url.is_some() && (has_loopback || !is_loopback_node(n)));
        for node in nodes.into_iter().take(4) {
            let _ = tokio::time::timeout(
                Duration::from_secs(3),
                self.publish_my_key_package(&node),
            )
            .await;
        }
    }

    /// Evaluates profile & Secret layer inactivity timers, locking automatically when due.
    pub async fn check_auto_lock(&mut self, now: i64) -> AutoLockOutcome {
        let outcome = self.profiles.check_auto_lock(now);
        match outcome {
            AutoLockOutcome::ProfileLocked => {
                self.stop_session_subsystems().await;
                let _ = self.events_tx.send(DaemonEvent::ProfileLocked);
            }
            AutoLockOutcome::SecretLayerLocked => {
                // Immediately drop the cloned SecretLayerKey from the lock-free `LocalMessageReader`!
                self.refresh_local_reader().await;
                let _ = self.events_tx.send(DaemonEvent::SecretLayerLocked);
            }
            AutoLockOutcome::None => {}
        }
        outcome
    }

    async fn announce_my_endpoint_to_peer(&mut self, peer: &RuneId) {
        if self.hide_ip_relay_only {
            // IP-protection active: NEVER publish local or public iroh socket addresses to peers.
            return;
        }
        let Some(addr_json) = self.p2p_addr().and_then(|a| serde_json::to_string(&a).ok()) else {
            return;
        };
        self.send_peer_control_or_mailbox(
            peer,
            PeerChatControlKind::PeerEndpointAnnounce {
                endpoint_addr_json: addr_json,
            },
            true,
        )
        .await;
    }

    /// Sends a signed `PeerWireRequest` over direct `iroh` QUIC when IP-hiding relay mode is
    /// disabled; otherwise routes strictly through a shared node's RAM-only E2EE ephemeral relay
    /// (NEVER written to SQLite/disk; never reveals peer IP addresses!).
    async fn send_peer_wire_request_direct_or_relay(
        &mut self,
        peer: &RuneId,
        req: &PeerWireRequest,
        require_online_relay: bool,
        preferred_node: Option<&NodeEndpoint>,
    ) -> Result<(), DaemonError> {
        if !self.hide_ip_relay_only
            && let (Some(p2p), Some(addr)) = (self.p2p.as_ref(), self.peer_addrs.get(peer).cloned())
            && matches!(
                tokio::time::timeout(
                    std::time::Duration::from_millis(600),
                    p2p.send_request(addr, req),
                )
                .await,
                Ok(Ok(PeerWireResponse::Ack))
            )
        {
            return Ok(());
        }

        let relay_candidates: Vec<NodeEndpoint> = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            let mut nodes = Vec::new();
            let mut push_unique = |ep: NodeEndpoint| {
                if ep.api_url.is_some() && !nodes.iter().any(|n: &NodeEndpoint| n.node_id == ep.node_id) {
                    nodes.push(ep);
                }
            };
            if let Some(pref) = preferred_node {
                push_unique(pref.clone());
            }
            if let Some(f) = s.social_graph.friends.get(peer) {
                for n in f.routing_hints.iter().filter(|n| !is_loopback_node(n)) {
                    push_unique(n.clone());
                }
            }
            for n in s
                .social_graph
                .known_nodes
                .iter()
                .filter(|n| !is_loopback_node(n))
            {
                push_unique(n.clone());
            }
            let has_loopback = s.social_graph.known_nodes.iter().any(is_loopback_node);
            if !has_loopback {
                push_unique(default_community_public_node());
            }
            if let Some(f) = s.social_graph.friends.get(peer) {
                for n in &f.routing_hints {
                    push_unique(n.clone());
                }
            }
            for n in &s.social_graph.known_nodes {
                push_unique(n.clone());
            }
            nodes
        };

        if relay_candidates.is_empty() {
            return Err(DaemonError::PeerOffline);
        }

        let raw_req = postcard::to_allocvec(req)
            .map_err(|e| DaemonError::Proto(rune_proto::ProtoError::Serialization(e.to_string())))?;

        let id_bytes = self
            .profiles
            .active_session()
            .ok_or(DaemonError::ProfileLocked)?
            .identity
            .to_secret_bytes();
        let client = self.node_client.clone();
        let peer_copy = *peer;
        let healthy: Vec<NodeEndpoint> = relay_candidates
            .iter()
            .filter(|n| !client.is_in_backoff(n))
            .cloned()
            .collect();
        let chosen = if healthy.is_empty() {
            relay_candidates
        } else {
            healthy
        };
        let mut in_flight: futures_util::stream::FuturesUnordered<_> = chosen
            .into_iter()
            .take(4)
            .map(|node| {
                let c = client.clone();
                let raw = raw_req.clone();
                let id = IdentityKeyPair::from_secret_bytes(id_bytes);
                async move {
                    let res = tokio::time::timeout(
                        Duration::from_millis(2000),
                        c.push_ephemeral_relay(&node, &id, &peer_copy, raw, require_online_relay, None),
                    )
                    .await;
                    if res.is_err() {
                        c.note_timeout_for_node(&node);
                    }
                    res
                }
            })
            .collect();

        let mut delivered = false;
        while let Some(outcome) = in_flight.next().await {
            let Ok(res) = outcome else { continue };
            match self.handle_node_result(res).await {
                Ok(()) => {
                    delivered = true;
                    if !in_flight.is_empty() {
                        tokio::spawn(async move {
                            while in_flight.next().await.is_some() {}
                        });
                    }
                    break;
                }
                Err(DaemonError::AccountTombstoned) => return Err(DaemonError::AccountTombstoned),
                Err(_) => {}
            }
        }
        if delivered {
            Ok(())
        } else {
            Err(DaemonError::PeerOffline)
        }
    }

    /// Replicates a sealed Mailbox payload across up to 3 prioritized reachable nodes in parallel
    /// (shared friend+self nodes first, then friend hints, then own external nodes) so a single
    /// unreachable or split-brain node never drops DMs, FriendHello, group invites, or controls.
    async fn push_mailbox_replicated(
        &mut self,
        peer: &RuneId,
        msg_id: MessageId,
        sealed_bytes: Vec<u8>,
        preferred_node: Option<&NodeEndpoint>,
    ) -> Result<usize, DaemonError> {
        let (candidates, id_bytes) = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            let cands = resolve_peer_mailbox_candidates(&s.social_graph, peer, preferred_node);
            (cands, s.identity.to_secret_bytes())
        };
        if candidates.is_empty() {
            return Err(DaemonError::Network(
                "no mailbox node available for peer delivery".into(),
            ));
        }

        let client = self.node_client.clone();
        let peer_copy = *peer;
        let healthy: Vec<NodeEndpoint> = candidates
            .iter()
            .filter(|n| !client.is_in_backoff(n))
            .cloned()
            .collect();
        let ordered = if healthy.is_empty() {
            candidates
        } else {
            healthy
        };
        let primary_batch: Vec<NodeEndpoint> = ordered.iter().take(3).cloned().collect();
        let fallback_batch: Vec<NodeEndpoint> = ordered.into_iter().skip(3).collect();

        let mut delivered = 0usize;
        let mut last_err: Option<DaemonError> = None;

        for batch in [primary_batch, fallback_batch] {
            if batch.is_empty() {
                continue;
            }
            let mut in_flight: futures_util::stream::FuturesUnordered<_> = batch
                .into_iter()
                .map(|node| {
                    let c = client.clone();
                    let bytes = sealed_bytes.clone();
                    let id = IdentityKeyPair::from_secret_bytes(id_bytes);
                    async move {
                        let res = tokio::time::timeout(
                            Duration::from_millis(2500),
                            c.push_mailbox(&node, &id, &peer_copy, msg_id, bytes, None),
                        )
                        .await;
                        if res.is_err() {
                            c.note_timeout_for_node(&node);
                        }
                        res
                    }
                })
                .collect();
            while let Some(res) = in_flight.next().await {
                match res {
                    Ok(node_res) => match self.handle_node_result(node_res).await {
                        Ok(_seq) => {
                            delivered += 1;
                            // Give healthy sibling replicas a brief 250ms window to finish synchronously
                            // (deterministic multi-node replication) then detach any slow/dead node!
                            if !in_flight.is_empty() {
                                let grace_deadline =
                                    tokio::time::Instant::now() + Duration::from_millis(250);
                                while let Ok(Some(sib)) =
                                    tokio::time::timeout_at(grace_deadline, in_flight.next()).await
                                {
                                    if let Ok(Ok(_)) = sib {
                                        delivered += 1;
                                    }
                                }
                                if !in_flight.is_empty() {
                                    tokio::spawn(async move {
                                        while in_flight.next().await.is_some() {}
                                    });
                                }
                            }
                            return Ok(delivered);
                        }
                        Err(DaemonError::AccountTombstoned) => {
                            return Err(DaemonError::AccountTombstoned);
                        }
                        Err(err) => last_err = Some(err),
                    },
                    Err(_) => {
                        last_err = Some(DaemonError::Network("mailbox node timed out".into()));
                    }
                }
            }
            if delivered > 0 {
                return Ok(delivered);
            }
        }

        Err(last_err.unwrap_or_else(|| {
            DaemonError::Network("failed to deliver mailbox payload to any candidate node".into())
        }))
    }

    async fn send_peer_chat_control(
        &mut self,
        peer: &RuneId,
        control: PeerChatControlKind,
    ) -> Result<(), DaemonError> {
        self.send_peer_chat_control_via(peer, control, None).await
    }

    async fn send_peer_chat_control_via(
        &mut self,
        peer: &RuneId,
        control: PeerChatControlKind,
        preferred_node: Option<&NodeEndpoint>,
    ) -> Result<(), DaemonError> {
        let now = unix_now();
        let (my_id, sig) = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            (
                s.identity.rune_id(),
                sign_peer_chat_control(&s.identity, peer, &control, now)?,
            )
        };
        // Delivery/Read receipts queue in the RAM-only relay even if the sender hasn't polled yet;
        // other controls (like `GroupEnvelope`) require live online relay so offline peers fall back to Mailbox!
        let require_online = !matches!(control, PeerChatControlKind::DeliveryReceipt { .. });
        let req = PeerWireRequest::ChatControl {
            sender_rune_id: my_id,
            recipient_rune_id: *peer,
            control,
            timestamp: now,
            signature: sig,
        };
        self.send_peer_wire_request_direct_or_relay(peer, &req, require_online, preferred_node)
            .await
    }

    /// Sends a control message over P2P (or RAM-only ephemeral relay) first, falling back to the
    /// peer's blind Mailbox ONLY for allowed `Common` control events when a routing hint + X25519 key exist.
    async fn send_peer_control_or_mailbox(
        &mut self,
        peer: &RuneId,
        control: PeerChatControlKind,
        allow_mailbox_fallback: bool,
    ) {
        self.send_peer_control_or_mailbox_via(peer, control, allow_mailbox_fallback, None)
            .await;
    }

    async fn send_peer_control_or_mailbox_via(
        &mut self,
        peer: &RuneId,
        control: PeerChatControlKind,
        allow_mailbox_fallback: bool,
        preferred_node: Option<&NodeEndpoint>,
    ) {
        let fast_delivered = self
            .send_peer_chat_control_via(peer, control.clone(), preferred_node)
            .await
            .is_ok();
        // Durable state controls (`FriendHello`, `CreateDmChat`, `DowngradeDmChat`, `GroupConfigUpdate`,
        // `ProfileCard`) are ALSO replicated to Mailbox when `allow_mailbox_fallback` is true so
        // multi-device accounts and peers on secondary nodes never miss state transitions!
        let must_persist_mailbox = matches!(
            control,
            PeerChatControlKind::FriendHello { .. }
                | PeerChatControlKind::CreateDmChat { .. }
                | PeerChatControlKind::DowngradeDmChat { .. }
                | PeerChatControlKind::GroupConfigUpdate { .. }
                | PeerChatControlKind::ProfileCard(_)
        );
        if fast_delivered && !must_persist_mailbox {
            return;
        }
        if !allow_mailbox_fallback {
            return;
        }
        let (pid, candidates, friend_x25519) = {
            let Some(s) = self.profiles.active_session() else {
                return;
            };
            let cands = resolve_peer_mailbox_candidates(&s.social_graph, peer, preferred_node);
            let x = s
                .social_graph
                .friends
                .get(peer)
                .and_then(|f| f.x25519_pubkey);
            (s.profile_id, cands, x)
        };
        if candidates.is_empty() {
            return;
        }
        let mut x25519_keys: Vec<rune_proto::X25519PublicKeyBytes> = Vec::new();
        if let Ok(Some(card)) = self.profiles.storage().load_user_profile(pid, peer).await {
            for dev in &card.devices {
                if !x25519_keys.contains(&dev.device_x25519_pubkey) {
                    x25519_keys.push(dev.device_x25519_pubkey);
                }
            }
        }
        if x25519_keys.is_empty() {
            for cand in candidates.iter().take(2) {
                if let Ok(Ok(Some(card))) = tokio::time::timeout(
                    Duration::from_secs(2),
                    self.fetch_user_profile(cand, peer),
                )
                .await
                {
                    for dev in &card.devices {
                        if !x25519_keys.contains(&dev.device_x25519_pubkey) {
                            x25519_keys.push(dev.device_x25519_pubkey);
                        }
                    }
                    if !x25519_keys.is_empty() {
                        break;
                    }
                }
            }
        }
        if let Some(fk) = friend_x25519
            && !x25519_keys.contains(&fk)
        {
            x25519_keys.push(fk);
        }
        if !x25519_keys.is_empty() {
            let payload = MailboxWirePayload::PeerControl { control };
            if let Ok(raw) = postcard::to_allocvec(&payload) {
                // Seal to EVERY active device of the peer (multi-device mailbox support!).
                for x25519 in x25519_keys.into_iter().take(8) {
                    if let Ok(sealed) = seal_for_peer(&x25519, &raw, AAD_COMMON_MAILBOX_DM)
                        && let Ok(bytes) = postcard::to_allocvec(&sealed)
                    {
                        let _ = self
                            .push_mailbox_replicated(peer, MessageId::new(), bytes, preferred_node)
                            .await;
                    }
                }
            }
        }
    }

    /// Creates a new DM chat under `peer` in **1 click** (no peer confirmation required!).
    /// Both participants receive the exact same `chat_id` and `chat_level`.
    pub async fn create_dm_chat(
        &mut self,
        peer: &RuneId,
        chat_level: PrivacyLevel,
        title: Option<String>,
    ) -> Result<DmChatRecord, DaemonError> {
        self.create_dm_chat_with_node(peer, chat_level, title, None)
            .await
    }

    /// Creates a new DM chat under `peer` optionally binding a chosen `primary_node` for `Common` mailbox delivery.
    pub async fn create_dm_chat_with_node(
        &mut self,
        peer: &RuneId,
        chat_level: PrivacyLevel,
        title: Option<String>,
        primary_node: Option<NodeEndpoint>,
    ) -> Result<DmChatRecord, DaemonError> {
        let now = unix_now();
        {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            if s.social_graph.blocked_users.contains(peer) {
                return Err(DaemonError::InvalidState("user is blocked".into()));
            }
            if !s.social_graph.friends.contains_key(peer) {
                return Err(DaemonError::InvalidState("friend not found".into()));
            }
            if chat_level == PrivacyLevel::Secret && s.secret_key.is_none() {
                return Err(DaemonError::SecretLayerLocked);
            }
        }

        let chat_id = ChatId::new();
        let created_ts = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            let peer_del = s.social_graph.deleted_friends.get(peer).copied().unwrap_or(0);
            let chat_del = s
                .social_graph
                .deleted_dm_chats
                .get(&chat_id)
                .copied()
                .unwrap_or(0);
            now.max(peer_del.saturating_add(1))
                .max(chat_del.saturating_add(1))
        };
        let record = DmChatRecord {
            chat_id,
            peer: *peer,
            chat_level,
            title: title.clone(),
            local_alias: None,
            pinned: false,
            sort_order: 0,
            created_at: created_ts,
        };

        if chat_level == PrivacyLevel::SuperSecret {
            // SuperSecret sub-chats live STRICTLY in RAM — never written to SQLite (bounded at 512).
            if self.ephemeral_super_secret_chats.len() >= 512
                && let Some(oldest) = self
                    .ephemeral_super_secret_chats
                    .iter()
                    .min_by_key(|(_, r)| r.created_at)
                    .map(|(k, _)| *k)
            {
                self.ephemeral_super_secret_chats.remove(&oldest);
            }
            self.ephemeral_super_secret_chats
                .insert(chat_id, record.clone());
            if let Some(s) = self.profiles.active_session_mut() {
                s.super_secret_sessions.entry(*peer).or_default();
            }
        } else {
            {
                let s = self
                    .profiles
                    .active_session_mut()
                    .ok_or(DaemonError::ProfileLocked)?;
                s.social_graph.dm_chats.insert(chat_id, record.clone());
                if let Some(ref chosen) = primary_node
                    && let Some(friend) = s.social_graph.friends.get_mut(peer)
                {
                    friend.routing_hints.retain(|n| n.node_id != chosen.node_id);
                    friend.routing_hints.insert(0, chosen.clone());
                }
            }
            self.profiles.save_active_social_graph(now).await?;
        }

        let allow_mb = chat_level == PrivacyLevel::Common;
        self.announce_my_endpoint_to_peer(peer).await;
        self.send_peer_control_or_mailbox_via(
            peer,
            PeerChatControlKind::CreateDmChat {
                chat_id,
                chat_level,
                title: title.clone(),
            },
            allow_mb,
            primary_node.as_ref(),
        )
        .await;

        let _ = self.events_tx.send(DaemonEvent::DmChatCreated {
            chat_id,
            peer: *peer,
            chat_level,
            title,
        });
        Ok(record)
    }

    /// Deletes a DM sub-chat (or clears default DM history with `peer`) locally.
    pub async fn delete_dm_chat(
        &mut self,
        peer: &RuneId,
        chat_id: Option<ChatId>,
    ) -> Result<(), DaemonError> {
        let now = unix_now();
        let pid = self
            .profiles
            .active_session()
            .ok_or(DaemonError::ProfileLocked)?
            .profile_id;
        let scope_id = Self::dm_scope_id(peer, chat_id);
        let mut graph_changed = false;

        if let Some(cid) = chat_id {
            if self.ephemeral_super_secret_chats.remove(&cid).is_some() {
                self.profiles.burn_super_secret_session(peer);
            }
            if let Some(s) = self.profiles.active_session_mut() {
                let removed = s.social_graph.dm_chats.remove(&cid).is_some();
                let ts = s
                    .social_graph
                    .deleted_dm_chats
                    .get(&cid)
                    .copied()
                    .unwrap_or(0)
                    .max(now);
                s.social_graph.deleted_dm_chats.insert(cid, ts);
                if removed || ts == now {
                    graph_changed = true;
                }
            }
        }

        self.profiles
            .storage()
            .delete_messages_for_scope(pid, &scope_id)
            .await?;

        if graph_changed {
            self.profiles.save_active_social_graph(now).await?;
        }
        let _ = self.events_tx.send(DaemonEvent::DmChatDeleted {
            peer: *peer,
            chat_id,
        });
        Ok(())
    }

    /// Leaves a guild locally, removing its membership, MLS state, and cached messages.
    pub async fn leave_guild(&mut self, guild_id: &GuildId) -> Result<(), DaemonError> {
        let now = unix_now();
        let pid = self
            .profiles
            .active_session()
            .ok_or(DaemonError::ProfileLocked)?
            .profile_id;
        let scope_id = format!("guild:{}", guild_id.0);
        self.mls_groups.remove(guild_id);
        if let Some(s) = self.profiles.active_session_mut() {
            let prev_joined = s
                .social_graph
                .guilds
                .remove(guild_id)
                .map(|g| g.joined_at)
                .unwrap_or(0);
            let ts = now.max(prev_joined);
            s.social_graph
                .deleted_guilds
                .entry(*guild_id)
                .and_modify(|t| *t = (*t).max(ts))
                .or_insert(ts);
        }
        self.profiles
            .storage()
            .delete_messages_for_scope(pid, &scope_id)
            .await?;
        self.profiles.save_active_social_graph(now).await?;
        self.persist_mls_state().await?;
        self.sync_node_ws_subscriptions();
        let _ = self.events_tx.send(DaemonEvent::GuildLeft {
            guild_id: *guild_id,
        });
        Ok(())
    }

    /// Unilaterally lowers a DM chat's privacy level (`Secret -> Shadow -> Common`) in **1 click**
    /// without peer confirmation. Raising privacy or modifying `SuperSecret` is strictly forbidden.
    pub async fn downgrade_dm_chat(
        &mut self,
        chat_id: ChatId,
        peer: &RuneId,
        new_level: PrivacyLevel,
    ) -> Result<(), DaemonError> {
        if self.ephemeral_super_secret_chats.contains_key(&chat_id) {
            validate_chat_level_transition(PrivacyLevel::SuperSecret, new_level)?;
        }
        let current = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            let chat = s
                .social_graph
                .dm_chats
                .get(&chat_id)
                .ok_or_else(|| DaemonError::InvalidState("DM chat not found".into()))?;
            if chat.peer != *peer {
                return Err(DaemonError::InvalidState(
                    "DM chat does not belong to specified peer".into(),
                ));
            }
            validate_chat_level_transition(chat.chat_level, new_level)?;
            if chat.chat_level == PrivacyLevel::Secret
                && new_level < PrivacyLevel::Secret
                && s.secret_key.is_none()
            {
                return Err(DaemonError::SecretLayerLocked);
            }
            chat.chat_level
        };
        if current == new_level {
            return Ok(());
        }

        {
            let s = self
                .profiles
                .active_session_mut()
                .ok_or(DaemonError::ProfileLocked)?;
            if let Some(chat) = s.social_graph.dm_chats.get_mut(&chat_id) {
                chat.chat_level = new_level;
            }
        }
        self.profiles.save_active_social_graph(unix_now()).await?;

        self.send_peer_control_or_mailbox(
            peer,
            PeerChatControlKind::DowngradeDmChat { chat_id, new_level },
            new_level == PrivacyLevel::Common,
        )
        .await;

        let _ = self.events_tx.send(DaemonEvent::ChatPrivacyChanged {
            chat_id: Some(chat_id),
            peer: *peer,
            new_level,
        });
        Ok(())
    }

    // -------------------------------------------------------------------------
    // Groups (Group DM: Owner full access + delegated member perms in 1 click)
    // -------------------------------------------------------------------------

    async fn claim_member_key_package_for_group(
        &mut self,
        member: &RuneId,
        group_node: Option<&NodeEndpoint>,
    ) -> Result<Vec<u8>, DaemonError> {
        let (candidates, member_label) = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            let mut nodes: Vec<NodeEndpoint> = Vec::new();
            let mut push_unique = |ep: NodeEndpoint| {
                if ep.api_url.is_some() && !nodes.iter().any(|n| n.node_id == ep.node_id) {
                    nodes.push(ep);
                }
            };
            if let Some(n) = group_node {
                push_unique(n.clone());
            }
            for n in s.social_graph.known_nodes.iter().filter(|n| !is_loopback_node(n)) {
                push_unique(n.clone());
            }
            if let Some(f) = s.social_graph.friends.get(member) {
                for n in f.routing_hints.iter().filter(|n| !is_loopback_node(n)) {
                    push_unique(n.clone());
                }
            }
            // Loopback fallback (primarily for local integration tests)
            for n in &s.social_graph.known_nodes {
                push_unique(n.clone());
            }
            if let Some(f) = s.social_graph.friends.get(member) {
                for n in &f.routing_hints {
                    push_unique(n.clone());
                }
            }
            let label = s
                .social_graph
                .friends
                .get(member)
                .map(|f| {
                    f.petname
                        .clone()
                        .filter(|p| !p.trim().is_empty())
                        .unwrap_or_else(|| f.display_name.clone())
                })
                .filter(|name| !name.trim().is_empty())
                .unwrap_or_else(|| format!("{}…", &member.to_hex()[..10]));
            (nodes, label)
        };

        if candidates.is_empty() {
            return Err(DaemonError::Network(
                "no node available to claim member KeyPackage".into(),
            ));
        }

        let mut saw_no_key_packages = false;
        let mut last_err: Option<DaemonError> = None;
        for node in candidates {
            let kp_res = {
                let s = self
                    .profiles
                    .active_session()
                    .ok_or(DaemonError::ProfileLocked)?;
                self.node_client
                    .claim_key_package(&node, &s.identity, member, None)
                    .await
            };
            match self.handle_node_result(kp_res).await {
                Ok(kp) => return Ok(kp),
                Err(DaemonError::AccountTombstoned) => return Err(DaemonError::AccountTombstoned),
                Err(DaemonError::RemoteNode { status: 404, .. }) => {
                    saw_no_key_packages = true;
                }
                Err(e) => {
                    last_err = Some(e);
                }
            }
        }

        if saw_no_key_packages {
            return Err(DaemonError::InvalidState(format!(
                "У участника «{member_label}» нет активных MLS KeyPackage на общих нодах — попросите его открыть Rune и подключить ту же ноду"
            )));
        }
        Err(last_err.unwrap_or_else(|| {
            DaemonError::Network("failed to claim member KeyPackage from any connected node".into())
        }))
    }

    /// Creates a Group DM in 1 click with `Common`, `Shadow`, or `Secret` privacy.
    pub async fn create_group(
        &mut self,
        name: String,
        members: Vec<RuneId>,
        chat_level: PrivacyLevel,
        primary_node: Option<NodeEndpoint>,
    ) -> Result<GroupConfig, DaemonError> {
        let now = unix_now();
        let (pid, my_id) = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            if chat_level == PrivacyLevel::Secret && s.secret_key.is_none() {
                return Err(DaemonError::SecretLayerLocked);
            }
            (s.profile_id, s.identity.rune_id())
        };

        let mut initial_members: BTreeMap<RuneId, GroupPermissions> = BTreeMap::new();
        let mut peer_list: Vec<RuneId> = Vec::new();
        {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            for m in members {
                if m == my_id || s.social_graph.blocked_users.contains(&m) {
                    continue;
                }
                if initial_members
                    .insert(m, GroupPermissions::empty())
                    .is_none()
                {
                    peer_list.push(m);
                }
            }
        }

        let (_gkp, cfg) = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            create_genesis_group_config(
                &s.identity,
                NewGroupParams {
                    name: name.clone(),
                    avatar_ref: None,
                    chat_level,
                    primary_node: primary_node.clone(),
                    initial_members,
                    now,
                },
            )?
        };

        let mut group = self
            .mls
            .as_ref()
            .ok_or(DaemonError::ProfileLocked)?
            .create_group(cfg.group_id.0.as_bytes())?;

        let mut welcomes_by_peer: Vec<(RuneId, Vec<u8>)> = Vec::new();
        if !peer_list.is_empty() {
            let mut kps = Vec::with_capacity(peer_list.len());
            for peer in &peer_list {
                kps.push(
                    self.claim_member_key_package_for_group(peer, primary_node.as_ref())
                        .await?,
                );
            }
            let mls = self.mls.as_ref().ok_or(DaemonError::ProfileLocked)?;
            let bundle = mls.add_members(&mut group, &kps)?;
            for peer in &peer_list {
                welcomes_by_peer.push((*peer, bundle.welcome_bytes.clone()));
            }
        }

        self.mls_group_dms.insert(cfg.group_id, group);
        self.profiles
            .storage()
            .save_group_config(pid, &cfg)
            .await?;
        {
            let s = self
                .profiles
                .active_session_mut()
                .ok_or(DaemonError::ProfileLocked)?;
            s.social_graph.groups.insert(
                cfg.group_id,
                GroupMembershipRecord {
                    group_id: cfg.group_id,
                    primary_node: primary_node.clone(),
                    chat_level,
                    local_alias: None,
                    pinned: false,
                    sort_order: 0,
                    joined_at: now,
                },
            );
        }
        self.profiles.save_active_social_graph(now).await?;
        self.persist_mls_state().await?;

        let allow_mb = chat_level == PrivacyLevel::Common;
        for (peer, welcome_bytes) in welcomes_by_peer {
            self.send_peer_control_or_mailbox_via(
                &peer,
                PeerChatControlKind::GroupConfigUpdate {
                    config: Box::new(cfg.clone()),
                    welcome_bytes: Some(welcome_bytes),
                    commit_bytes: None,
                },
                allow_mb,
                cfg.primary_node.as_ref(),
            )
            .await;
        }

        let _ = self.events_tx.send(DaemonEvent::GroupCreated {
            group_id: cfg.group_id,
            name: cfg.name.clone(),
            chat_level: cfg.chat_level,
        });
        Ok(cfg)
    }

    async fn broadcast_group_config_update(
        &mut self,
        cfg: &GroupConfig,
        commit_bytes: Option<Vec<u8>>,
        extra_targets: &[RuneId],
    ) {
        let Some(my_id) = self.profiles.active_session().map(|s| s.identity.rune_id()) else {
            return;
        };
        let allow_mb = cfg.chat_level == PrivacyLevel::Common;
        let mut targets: BTreeSet<RuneId> = cfg.members.keys().copied().collect();
        for t in extra_targets {
            targets.insert(*t);
        }
        targets.remove(&my_id);
        for peer in targets {
            self.send_peer_control_or_mailbox(
                &peer,
                PeerChatControlKind::GroupConfigUpdate {
                    config: Box::new(cfg.clone()),
                    welcome_bytes: None,
                    commit_bytes: commit_bytes.clone(),
                },
                allow_mb,
            )
            .await;
        }
    }

    pub async fn update_group_meta(
        &mut self,
        group_id: &GroupId,
        name: String,
    ) -> Result<GroupConfig, DaemonError> {
        let pid = self
            .profiles
            .active_session()
            .ok_or(DaemonError::ProfileLocked)?
            .profile_id;
        let prev = self
            .profiles
            .storage()
            .load_latest_group_config(pid, group_id)
            .await?
            .ok_or_else(|| DaemonError::InvalidState("group config not found".into()))?;
        let mut next_draft = prev.clone();
        next_draft.name = name;
        next_draft.updated_at = unix_now();
        let next = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            sign_group_config_update(&prev, next_draft, &s.identity)?
        };
        self.profiles
            .storage()
            .save_group_config(pid, &next)
            .await?;
        self.broadcast_group_config_update(&next, None, &[]).await;
        let _ = self.events_tx.send(DaemonEvent::GroupUpdated {
            group_id: *group_id,
            version: next.version,
            chat_level: next.chat_level,
        });
        Ok(next)
    }

    pub async fn set_group_member_perms(
        &mut self,
        group_id: &GroupId,
        member: &RuneId,
        permissions: GroupPermissions,
    ) -> Result<GroupConfig, DaemonError> {
        let pid = self
            .profiles
            .active_session()
            .ok_or(DaemonError::ProfileLocked)?
            .profile_id;
        let prev = self
            .profiles
            .storage()
            .load_latest_group_config(pid, group_id)
            .await?
            .ok_or_else(|| DaemonError::InvalidState("group config not found".into()))?;
        if !prev.is_member(member) {
            return Err(DaemonError::InvalidState("target is not a group member".into()));
        }
        let mut next_draft = prev.clone();
        next_draft.members.insert(*member, permissions);
        next_draft.updated_at = unix_now();
        let next = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            sign_group_config_update(&prev, next_draft, &s.identity)?
        };
        self.profiles
            .storage()
            .save_group_config(pid, &next)
            .await?;
        self.broadcast_group_config_update(&next, None, &[]).await;
        let _ = self.events_tx.send(DaemonEvent::GroupUpdated {
            group_id: *group_id,
            version: next.version,
            chat_level: next.chat_level,
        });
        Ok(next)
    }

    pub async fn invite_group_member(
        &mut self,
        group_id: &GroupId,
        member: &RuneId,
    ) -> Result<GroupConfig, DaemonError> {
        let pid = self
            .profiles
            .active_session()
            .ok_or(DaemonError::ProfileLocked)?
            .profile_id;
        let prev = self
            .profiles
            .storage()
            .load_latest_group_config(pid, group_id)
            .await?
            .ok_or_else(|| DaemonError::InvalidState("group config not found".into()))?;
        let mut next_draft = prev.clone();
        next_draft
            .members
            .insert(*member, GroupPermissions::empty());
        next_draft.updated_at = unix_now();
        let next = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            sign_group_config_update(&prev, next_draft, &s.identity)?
        };

        let kp = self
            .claim_member_key_package_for_group(member, prev.primary_node.as_ref())
            .await?;
        let bundle = {
            let mls = self.mls.as_ref().ok_or(DaemonError::ProfileLocked)?;
            let group = self
                .mls_group_dms
                .get_mut(group_id)
                .ok_or_else(|| DaemonError::InvalidState("group MLS state missing".into()))?;
            mls.add_members(group, &[kp])?
        };
        self.profiles
            .storage()
            .save_group_config(pid, &next)
            .await?;
        self.persist_mls_state().await?;

        let allow_mb = next.chat_level == PrivacyLevel::Common;
        // Send Welcome to the new member!
        self.send_peer_control_or_mailbox(
            member,
            PeerChatControlKind::GroupConfigUpdate {
                config: Box::new(next.clone()),
                welcome_bytes: Some(bundle.welcome_bytes),
                commit_bytes: None,
            },
            allow_mb,
        )
        .await;
        // Send Commit + updated config to existing members!
        let my_id = self
            .profiles
            .active_session()
            .ok_or(DaemonError::ProfileLocked)?
            .identity
            .rune_id();
        for existing in prev.members.keys() {
            if *existing == my_id {
                continue;
            }
            self.send_peer_control_or_mailbox(
                existing,
                PeerChatControlKind::GroupConfigUpdate {
                    config: Box::new(next.clone()),
                    welcome_bytes: None,
                    commit_bytes: Some(bundle.commit_bytes.clone()),
                },
                allow_mb,
            )
            .await;
        }
        let _ = self.events_tx.send(DaemonEvent::GroupUpdated {
            group_id: *group_id,
            version: next.version,
            chat_level: next.chat_level,
        });
        Ok(next)
    }

    pub async fn kick_group_member(
        &mut self,
        group_id: &GroupId,
        member: &RuneId,
    ) -> Result<GroupConfig, DaemonError> {
        let pid = self
            .profiles
            .active_session()
            .ok_or(DaemonError::ProfileLocked)?
            .profile_id;
        let prev = self
            .profiles
            .storage()
            .load_latest_group_config(pid, group_id)
            .await?
            .ok_or_else(|| DaemonError::InvalidState("group config not found".into()))?;
        let mut next_draft = prev.clone();
        next_draft.members.remove(member);
        next_draft.updated_at = unix_now();
        let next = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            sign_group_config_update(&prev, next_draft, &s.identity)?
        };

        let commit_opt = {
            let mls = self.mls.as_ref().ok_or(DaemonError::ProfileLocked)?;
            let group = self
                .mls_group_dms
                .get_mut(group_id)
                .ok_or_else(|| DaemonError::InvalidState("group MLS state missing".into()))?;
            if mls.has_member_rune_id(group, member) {
                Some(mls.remove_member_by_rune_id(group, member)?)
            } else {
                None
            }
        };
        self.profiles
            .storage()
            .save_group_config(pid, &next)
            .await?;
        self.persist_mls_state().await?;

        self.broadcast_group_config_update(&next, commit_opt, &[*member])
            .await;
        let _ = self.events_tx.send(DaemonEvent::GroupUpdated {
            group_id: *group_id,
            version: next.version,
            chat_level: next.chat_level,
        });
        Ok(next)
    }

    pub async fn leave_group(&mut self, group_id: &GroupId) -> Result<(), DaemonError> {
        let (pid, my_id) = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            (s.profile_id, s.identity.rune_id())
        };
        let prev = self
            .profiles
            .storage()
            .load_latest_group_config(pid, group_id)
            .await?
            .ok_or_else(|| DaemonError::InvalidState("group config not found".into()))?;
        let mut next_draft = prev.clone();
        next_draft.members.remove(&my_id);
        next_draft.updated_at = unix_now();
        let next = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            sign_group_config_update(&prev, next_draft, &s.identity)?
        };
        self.broadcast_group_config_update(&next, None, &[]).await;
        self.mls_group_dms.remove(group_id);
        let now = unix_now();
        {
            let s = self
                .profiles
                .active_session_mut()
                .ok_or(DaemonError::ProfileLocked)?;
            let prev_joined = s
                .social_graph
                .groups
                .remove(group_id)
                .map(|g| g.joined_at)
                .unwrap_or(0);
            let ts = now.max(prev_joined);
            s.social_graph
                .deleted_groups
                .entry(*group_id)
                .and_modify(|t| *t = (*t).max(ts))
                .or_insert(ts);
        }
        self.profiles.save_active_social_graph(now).await?;
        let _ = self.events_tx.send(DaemonEvent::GroupUpdated {
            group_id: *group_id,
            version: next.version,
            chat_level: next.chat_level,
        });
        Ok(())
    }

    pub async fn downgrade_group_privacy(
        &mut self,
        group_id: &GroupId,
        new_level: PrivacyLevel,
    ) -> Result<GroupConfig, DaemonError> {
        let pid = self
            .profiles
            .active_session()
            .ok_or(DaemonError::ProfileLocked)?
            .profile_id;
        let prev = self
            .profiles
            .storage()
            .load_latest_group_config(pid, group_id)
            .await?
            .ok_or_else(|| DaemonError::InvalidState("group config not found".into()))?;
        if prev.chat_level == PrivacyLevel::Secret && new_level < PrivacyLevel::Secret {
            let secret_locked = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?
                .secret_key
                .is_none();
            if secret_locked {
                return Err(DaemonError::SecretLayerLocked);
            }
        }
        let mut next_draft = prev.clone();
        next_draft.chat_level = new_level;
        next_draft.updated_at = unix_now();
        let next = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            sign_group_config_update(&prev, next_draft, &s.identity)?
        };
        self.profiles
            .storage()
            .save_group_config(pid, &next)
            .await?;
        {
            let s = self
                .profiles
                .active_session_mut()
                .ok_or(DaemonError::ProfileLocked)?;
            if let Some(rec) = s.social_graph.groups.get_mut(group_id) {
                rec.chat_level = new_level;
            }
        }
        self.profiles.save_active_social_graph(unix_now()).await?;
        self.broadcast_group_config_update(&next, None, &[]).await;
        let _ = self.events_tx.send(DaemonEvent::GroupUpdated {
            group_id: *group_id,
            version: next.version,
            chat_level: next.chat_level,
        });
        Ok(next)
    }

    pub async fn send_group_message(
        &mut self,
        group_id: &GroupId,
        body: impl Into<String>,
        ttl_secs: Option<u64>,
    ) -> Result<MessageId, DaemonError> {
        let body = body.into();
        let now = unix_now();
        let expires_at = ttl_secs.map(|s| now.saturating_add(s as i64));
        let msg_id = MessageId::new();

        let (pid, my_id) = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            (s.profile_id, s.identity.rune_id())
        };
        let cfg = self
            .profiles
            .storage()
            .load_latest_group_config(pid, group_id)
            .await?
            .ok_or_else(|| DaemonError::InvalidState("group config not found".into()))?;
        if !cfg.is_member(&my_id) {
            return Err(DaemonError::InvalidState("not a member of group".into()));
        }

        let payload = ChatPayload::MessageNew {
            msg_id,
            channel_id: DEFAULT_GROUP_CHANNEL_ID,
            privacy_level: cfg.chat_level,
            reply_to: None,
            body: ContentPayload::inline_text(body.clone()),
            attachments: vec![],
            mentions: vec![],
            voice_meta: None,
            forwarded_from: None,
            link_preview: None,
            expires_at,
            created_at: now,
        };

        let scope_id = format!("group:{}", group_id.0);
        // Record locally first (verifies SecretLayerKey is unlocked if group is Secret!).
        self.profiles
            .record_local_message_with_ttl(
                &scope_id,
                DEFAULT_GROUP_CHANNEL_ID,
                msg_id,
                cfg.chat_level,
                cfg.chat_level,
                my_id,
                &body,
                None,
                now,
                expires_at,
            )
            .await?;

        let (ct, epoch) = {
            let mls = self.mls.as_ref().ok_or(DaemonError::ProfileLocked)?;
            let group = self
                .mls_group_dms
                .get_mut(group_id)
                .ok_or_else(|| DaemonError::InvalidState("group MLS state missing".into()))?;
            let ct = mls.encrypt_payload(group, &payload)?;
            (ct, group.epoch().as_u64())
        };
        self.persist_mls_state().await?;

        let allow_mb = cfg.chat_level == PrivacyLevel::Common;
        for peer in cfg.members.keys() {
            if *peer == my_id {
                continue;
            }
            self.send_peer_control_or_mailbox_via(
                peer,
                PeerChatControlKind::GroupEnvelope {
                    group_id: *group_id,
                    msg_id,
                    mls_epoch: epoch,
                    ciphertext: ct.clone(),
                    expires_at,
                },
                allow_mb,
                cfg.primary_node.as_ref(),
            )
            .await;
        }
        Ok(msg_id)
    }

    // -------------------------------------------------------------------------
    // Contacts, Blocking, Sidebar Layout (Pin / Reorder / Local Alias) & Settings
    // -------------------------------------------------------------------------

    pub async fn block_user(&mut self, user: RuneId) -> Result<(), DaemonError> {
        let now = unix_now();
        {
            let s = self
                .profiles
                .active_session_mut()
                .ok_or(DaemonError::ProfileLocked)?;
            let ts = s
                .social_graph
                .unblocked_at
                .get(&user)
                .map(|&ut| now.max(ut.saturating_add(1)))
                .unwrap_or(now);
            s.social_graph.blocked_users.insert(user);
            s.social_graph
                .blocked_at
                .entry(user)
                .and_modify(|t| *t = (*t).max(ts))
                .or_insert(ts);
        }
        self.profiles.save_active_social_graph(now).await
    }

    pub async fn unblock_user(&mut self, user: &RuneId) -> Result<(), DaemonError> {
        let now = unix_now();
        {
            let s = self
                .profiles
                .active_session_mut()
                .ok_or(DaemonError::ProfileLocked)?;
            let ts = s
                .social_graph
                .blocked_at
                .get(user)
                .map(|&bt| now.max(bt.saturating_add(1)))
                .unwrap_or(now);
            s.social_graph.blocked_users.remove(user);
            s.social_graph
                .unblocked_at
                .entry(*user)
                .and_modify(|t| *t = (*t).max(ts))
                .or_insert(ts);
        }
        self.profiles.save_active_social_graph(now).await
    }

    pub async fn remove_friend(&mut self, peer: &RuneId) -> Result<(), DaemonError> {
        let now = unix_now();
        self.profiles.burn_super_secret_session(peer);
        self.ephemeral_super_secret_chats
            .retain(|_, rec| rec.peer != *peer);
        let (pid, removed_chat_ids) = {
            let s = self
                .profiles
                .active_session_mut()
                .ok_or(DaemonError::ProfileLocked)?;
            let prev_added = s
                .social_graph
                .friends
                .remove(peer)
                .map(|f| f.added_at)
                .unwrap_or(0);
            let del_ts = now.max(prev_added);
            s.social_graph
                .deleted_friends
                .entry(*peer)
                .and_modify(|t| *t = (*t).max(del_ts))
                .or_insert(del_ts);
            let mut removed_cids = Vec::new();
            for (cid, rec) in &s.social_graph.dm_chats {
                if rec.peer == *peer {
                    removed_cids.push((*cid, rec.created_at));
                }
            }
            for (cid, created_at) in &removed_cids {
                s.social_graph.dm_chats.remove(cid);
                let cts = now.max(*created_at);
                s.social_graph
                    .deleted_dm_chats
                    .entry(*cid)
                    .and_modify(|t| *t = (*t).max(cts))
                    .or_insert(cts);
            }
            (
                s.profile_id,
                removed_cids.into_iter().map(|(c, _)| c).collect::<Vec<_>>(),
            )
        };
        let _ = self
            .profiles
            .storage()
            .delete_messages_for_scope(pid, &Self::dm_scope_id(peer, None))
            .await;
        for cid in removed_chat_ids {
            let _ = self
                .profiles
                .storage()
                .delete_messages_for_scope(pid, &Self::dm_scope_id(peer, Some(cid)))
                .await;
        }
        self.profiles.save_active_social_graph(now).await?;
        self.sync_node_ws_subscriptions();
        Ok(())
    }

    pub async fn pin_item(&mut self, item: SidebarItemRef, pinned: bool) -> Result<(), DaemonError> {
        {
            let s = self
                .profiles
                .active_session_mut()
                .ok_or(DaemonError::ProfileLocked)?;
            match item {
                SidebarItemRef::Friend { rune_id } => {
                    s.social_graph
                        .friends
                        .get_mut(&rune_id)
                        .ok_or_else(|| DaemonError::InvalidState("friend not found".into()))?
                        .pinned = pinned;
                }
                SidebarItemRef::DmChat { chat_id } => {
                    s.social_graph
                        .dm_chats
                        .get_mut(&chat_id)
                        .ok_or_else(|| DaemonError::InvalidState("DM chat not found".into()))?
                        .pinned = pinned;
                }
                SidebarItemRef::Group { group_id } => {
                    s.social_graph
                        .groups
                        .get_mut(&group_id)
                        .ok_or_else(|| DaemonError::InvalidState("group not found".into()))?
                        .pinned = pinned;
                }
                SidebarItemRef::Guild { guild_id } => {
                    s.social_graph
                        .guilds
                        .get_mut(&guild_id)
                        .ok_or_else(|| DaemonError::InvalidState("guild not found".into()))?
                        .pinned = pinned;
                }
            }
        }
        self.profiles.save_active_social_graph(unix_now()).await
    }

    pub async fn reorder_item(
        &mut self,
        item: SidebarItemRef,
        sort_order: u32,
    ) -> Result<(), DaemonError> {
        {
            let s = self
                .profiles
                .active_session_mut()
                .ok_or(DaemonError::ProfileLocked)?;
            match item {
                SidebarItemRef::Friend { rune_id } => {
                    s.social_graph
                        .friends
                        .get_mut(&rune_id)
                        .ok_or_else(|| DaemonError::InvalidState("friend not found".into()))?
                        .sort_order = sort_order;
                }
                SidebarItemRef::DmChat { chat_id } => {
                    s.social_graph
                        .dm_chats
                        .get_mut(&chat_id)
                        .ok_or_else(|| DaemonError::InvalidState("DM chat not found".into()))?
                        .sort_order = sort_order;
                }
                SidebarItemRef::Group { group_id } => {
                    s.social_graph
                        .groups
                        .get_mut(&group_id)
                        .ok_or_else(|| DaemonError::InvalidState("group not found".into()))?
                        .sort_order = sort_order;
                }
                SidebarItemRef::Guild { guild_id } => {
                    s.social_graph
                        .guilds
                        .get_mut(&guild_id)
                        .ok_or_else(|| DaemonError::InvalidState("guild not found".into()))?
                        .sort_order = sort_order;
                }
            }
        }
        self.profiles.save_active_social_graph(unix_now()).await
    }

    pub async fn rename_local(
        &mut self,
        item: SidebarItemRef,
        alias: Option<String>,
    ) -> Result<(), DaemonError> {
        {
            let s = self
                .profiles
                .active_session_mut()
                .ok_or(DaemonError::ProfileLocked)?;
            match item {
                SidebarItemRef::Friend { rune_id } => {
                    s.social_graph
                        .friends
                        .get_mut(&rune_id)
                        .ok_or_else(|| DaemonError::InvalidState("friend not found".into()))?
                        .petname = alias;
                }
                SidebarItemRef::DmChat { chat_id } => {
                    if let Some(ephem) = self.ephemeral_super_secret_chats.get_mut(&chat_id) {
                        ephem.local_alias = alias;
                        return Ok(());
                    }
                    s.social_graph
                        .dm_chats
                        .get_mut(&chat_id)
                        .ok_or_else(|| DaemonError::InvalidState("DM chat not found".into()))?
                        .local_alias = alias;
                }
                SidebarItemRef::Group { group_id } => {
                    s.social_graph
                        .groups
                        .get_mut(&group_id)
                        .ok_or_else(|| DaemonError::InvalidState("group not found".into()))?
                        .local_alias = alias;
                }
                SidebarItemRef::Guild { guild_id } => {
                    s.social_graph
                        .guilds
                        .get_mut(&guild_id)
                        .ok_or_else(|| DaemonError::InvalidState("guild not found".into()))?
                        .local_alias = alias;
                }
            }
        }
        self.profiles.save_active_social_graph(unix_now()).await
    }

    pub async fn update_privacy_settings(
        &mut self,
        settings: UserPrivacySettings,
    ) -> Result<(), DaemonError> {
        {
            let s = self
                .profiles
                .active_session_mut()
                .ok_or(DaemonError::ProfileLocked)?;
            s.social_graph.privacy_settings = settings;
        }
        self.profiles.save_active_social_graph(unix_now()).await
    }

    pub async fn set_peer_volume(
        &mut self,
        peer: RuneId,
        volume_percent: u16,
    ) -> Result<(), DaemonError> {
        {
            let s = self
                .profiles
                .active_session_mut()
                .ok_or(DaemonError::ProfileLocked)?;
            s.social_graph
                .privacy_settings
                .peer_volumes
                .insert(peer, volume_percent.min(200));
        }
        self.profiles.save_active_social_graph(unix_now()).await
    }

    // -------------------------------------------------------------------------
    // Signed UserProfileCards, Explore Directory, & Knock Join Requests
    // -------------------------------------------------------------------------

    pub async fn update_profile(
        &mut self,
        display_name: String,
        bio: String,
        publish_to_nodes: Vec<NodeEndpoint>,
    ) -> Result<UserProfileCard, DaemonError> {
        let now = unix_now();
        let (pid, my_id) = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            (s.profile_id, s.identity.rune_id())
        };
        let prev_card = self
            .profiles
            .storage()
            .load_user_profile(pid, &my_id)
            .await?;
        let prev_ver = prev_card.as_ref().map(|c| c.version).unwrap_or(0);
        let card = {
            let s = self
                .profiles
                .active_session_mut()
                .ok_or(DaemonError::ProfileLocked)?;
            s.display_name = display_name.clone();
            s.social_graph.display_name = display_name.clone();
            s.social_graph.bio = bio.clone();
            let mut merged_devices = prev_card
                .as_ref()
                .map(|c| c.devices.clone())
                .unwrap_or_default();
            let revoked = prev_card
                .as_ref()
                .map(|c| c.revoked_devices.clone())
                .unwrap_or_default();
            merged_devices.retain(|d| {
                d.device_pubkey != s.device_cert.device_pubkey
                    && !revoked.iter().any(|r| r.device_pubkey == d.device_pubkey)
            });
            merged_devices.push(s.device_cert.clone());
            sign_user_profile_card(
                &s.identity,
                prev_ver.saturating_add(1),
                display_name.clone(),
                bio,
                s.social_graph.avatar_ref.clone(),
                merged_devices,
                revoked,
                now,
            )?
        };
        self.profiles
            .storage()
            .update_profile_display_name(pid, &display_name)
            .await?;
        self.profiles
            .storage()
            .save_user_profile(pid, &card)
            .await?;
        self.profiles.save_active_social_graph(now).await?;

        let target_nodes: Vec<NodeEndpoint> = if !publish_to_nodes.is_empty() {
            publish_to_nodes
        } else {
            self.profiles
                .active_session()
                .map(|s| {
                    let mut list: Vec<NodeEndpoint> = Vec::new();
                    let push_unique = |list: &mut Vec<NodeEndpoint>, ep: NodeEndpoint| {
                        if ep.api_url.is_some() && !list.iter().any(|n| n.node_id == ep.node_id) {
                            list.push(ep);
                        }
                    };
                    for g in s.social_graph.guilds.values() {
                        push_unique(&mut list, g.primary_node.clone());
                    }
                    for n in s.social_graph.known_nodes.iter().filter(|n| !is_loopback_node(n)) {
                        push_unique(&mut list, n.clone());
                    }
                    if list.is_empty() {
                        for n in &s.social_graph.known_nodes {
                            push_unique(&mut list, n.clone());
                        }
                    }
                    list
                })
                .unwrap_or_default()
        };
        let client = self.node_client.clone();
        let pub_futs = target_nodes.into_iter().map(|node| {
            let c = client.clone();
            let card_copy = card.clone();
            async move {
                tokio::time::timeout(
                    Duration::from_secs(3),
                    c.put_user_profile(&node, &card_copy, None),
                )
                .await
            }
        });
        for res in join_all(pub_futs).await {
            if let Ok(node_res) = res
                && let Err(DaemonError::AccountTombstoned) = self.handle_node_result(node_res).await
            {
                return Err(DaemonError::AccountTombstoned);
            }
        }

        // Propagate updated card to all friends (P2P + replicated Mailbox so offline friends
        // immediately learn new avatar, display name, and privacyModesEnabled capability).
        let friend_ids: Vec<RuneId> = self
            .profiles
            .active_session()
            .map(|s| s.social_graph.friends.keys().copied().collect())
            .unwrap_or_default();
        for fid in friend_ids {
            self.send_peer_control_or_mailbox(
                &fid,
                PeerChatControlKind::ProfileCard(Box::new(card.clone())),
                true,
            )
            .await;
        }

        let _ = self.events_tx.send(DaemonEvent::ProfileUpdated {
            card: card.clone(),
        });
        Ok(card)
    }

    pub async fn fetch_user_profile(
        &mut self,
        node: &NodeEndpoint,
        target: &RuneId,
    ) -> Result<Option<UserProfileCard>, DaemonError> {
        let (pid, res) = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            let res = self
                .node_client
                .get_user_profile(node, target, Some(&s.identity), None)
                .await;
            (s.profile_id, res)
        };
        let Some(card) = self.handle_node_result(res).await? else {
            return Ok(None);
        };
        verify_user_profile_card(&card)?;
        if card.rune_id != *target {
            return Err(DaemonError::InvalidState(
                "node returned profile card for mismatched RuneId".into(),
            ));
        }
        self.profiles
            .storage()
            .save_user_profile(pid, &card)
            .await?;
        if let Some(latest_x) = latest_active_device_x25519(&card) {
            let mut updated = false;
            if let Some(s) = self.profiles.active_session_mut()
                && let Some(f) = s.social_graph.friends.get_mut(target)
                && f.x25519_pubkey != Some(latest_x)
            {
                f.x25519_pubkey = Some(latest_x);
                updated = true;
            }
            if updated {
                let _ = self.profiles.save_active_social_graph(unix_now()).await;
            }
        }
        Ok(Some(card))
    }

    pub async fn submit_knock(
        &mut self,
        guild_id: GuildId,
        primary_node: NodeEndpoint,
        intro_text: String,
    ) -> Result<KnockRequest, DaemonError> {
        let now = unix_now();
        let req = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            sign_knock_request(&s.identity, guild_id, intro_text, now)?
        };
        let res = self
            .node_client
            .submit_knock_request(&primary_node, &req, None)
            .await;
        self.handle_node_result(res).await?;
        Ok(req)
    }

    pub async fn list_knocks(&mut self, guild_id: &GuildId) -> Result<Vec<KnockRequest>, DaemonError> {
        let node = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            s.social_graph
                .guilds
                .get(guild_id)
                .ok_or_else(|| DaemonError::InvalidState("not a member of guild".into()))?
                .primary_node
                .clone()
        };
        let res = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            self.node_client
                .list_knock_requests(&node, &s.identity, guild_id)
                .await
        };
        let list = self.handle_node_result(res).await?;
        let mut verified = Vec::with_capacity(list.len());
        for k in list {
            if verify_knock_request(&k).is_ok() && k.guild_id == *guild_id {
                verified.push(k);
            }
        }
        Ok(verified)
    }

    pub async fn approve_knock(
        &mut self,
        guild_id: &GuildId,
        applicant: &RuneId,
        role_id: RoleId,
    ) -> Result<Vec<u8>, DaemonError> {
        let welcome = self
            .invite_member_to_guild(guild_id, applicant, role_id)
            .await?;
        let _ = self.reject_knock(guild_id, applicant).await;
        Ok(welcome)
    }

    pub async fn reject_knock(
        &mut self,
        guild_id: &GuildId,
        applicant: &RuneId,
    ) -> Result<(), DaemonError> {
        let node = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            s.social_graph
                .guilds
                .get(guild_id)
                .ok_or_else(|| DaemonError::InvalidState("not a member of guild".into()))?
                .primary_node
                .clone()
        };
        let res = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            self.node_client
                .delete_knock_request(&node, &s.identity, guild_id, applicant)
                .await
        };
        self.handle_node_result(res).await
    }

    pub async fn explore_guilds(
        &mut self,
        query: Option<&str>,
        tag: Option<&str>,
    ) -> Result<Vec<ExploreGuildEntry>, DaemonError> {
        let nodes: Vec<NodeEndpoint> = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            let mut all = s.social_graph.known_nodes.clone();
            for g in s.social_graph.guilds.values() {
                if !all.iter().any(|n| n.node_id == g.primary_node.node_id) {
                    all.push(g.primary_node.clone());
                }
            }
            all
        };

        let id_bytes = self
            .profiles
            .active_session()
            .ok_or(DaemonError::ProfileLocked)?
            .identity
            .to_secret_bytes();
        let client = self.node_client.clone();
        let q_owned = query.map(str::to_string);
        let t_owned = tag.map(str::to_string);
        let futs = nodes.into_iter().map(|node| {
            let c = client.clone();
            let q_ref = q_owned.clone();
            let t_ref = t_owned.clone();
            let id_copy = IdentityKeyPair::from_secret_bytes(id_bytes);
            async move {
                tokio::time::timeout(
                    Duration::from_secs(4),
                    c.explore_guilds(&node, q_ref.as_deref(), t_ref.as_deref(), 50, Some(&id_copy), None),
                )
                .await
            }
        });
        let mut seen: HashMap<GuildId, ExploreGuildEntry> = HashMap::new();
        for res in join_all(futs).await {
            let Ok(node_res) = res else { continue };
            if let Ok(entries) = self.handle_node_result(node_res).await {
                for entry in entries {
                    seen.entry(entry.guild_id)
                        .and_modify(|cur| {
                            if entry.updated_at > cur.updated_at {
                                *cur = entry.clone();
                            }
                        })
                        .or_insert(entry);
                }
            }
        }
        let mut results: Vec<ExploreGuildEntry> = seen.into_values().collect();
        results.sort_by_key(|a| std::cmp::Reverse(a.updated_at));
        let _ = self.events_tx.send(DaemonEvent::ExploreResults {
            guilds: results.clone(),
        });
        Ok(results)
    }

    // -------------------------------------------------------------------------
    // Multi-Device Voice Signaling (`VoiceState`: strictly 1 active device/RuneId)
    // -------------------------------------------------------------------------

    pub async fn join_voice(
        &mut self,
        room_id: String,
        muted: bool,
        deafened: bool,
    ) -> Result<(VoiceState, bool), DaemonError> {
        self.publish_local_voice_state(room_id, true, muted, deafened, false)
            .await
    }

    pub async fn update_voice_state(
        &mut self,
        room_id: String,
        muted: bool,
        deafened: bool,
        screen_sharing: bool,
    ) -> Result<(VoiceState, bool), DaemonError> {
        self.publish_local_voice_state(room_id, true, muted, deafened, screen_sharing)
            .await
    }

    pub async fn leave_voice(&mut self, room_id: String) -> Result<VoiceState, DaemonError> {
        let (st, _) = self
            .publish_local_voice_state(room_id, false, false, false, false)
            .await?;
        Ok(st)
    }

    /// Leaves whichever voice room the active profile is currently in (if any) and broadcasts
    /// both `VoiceState { active: false }` and immediate `call_leave` signals to peers.
    pub async fn leave_active_voice_now(&mut self) -> bool {
        let active_room = self.profiles.active_session().and_then(|s| {
            let my_id = s.identity.rune_id();
            self.voice_tracker
                .latest_for_user(&my_id)
                .filter(|st| st.active)
                .map(|st| st.room_id.clone())
        });
        let Some(room_id) = active_room else {
            return false;
        };
        let _ = self.leave_voice(room_id).await;
        true
    }

    async fn publish_local_voice_state(
        &mut self,
        room_id: String,
        active: bool,
        muted: bool,
        deafened: bool,
        screen_sharing: bool,
    ) -> Result<(VoiceState, bool), DaemonError> {
        let now = unix_now();
        let (my_id, next_seq) = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            let my_id = s.identity.rune_id();
            let known_max = self
                .voice_tracker
                .latest_for_user(&my_id)
                .map(|v| v.session_seq)
                .unwrap_or(0);
            (my_id, self.voice_session_seq.max(known_max).saturating_add(1))
        };
        // Snapshot peers currently in this room BEFORE applying `active = false` so we can
        // immediately notify them with a `call_leave` signal even on abrupt app close!
        let mut notify_leave_peers: BTreeSet<RuneId> = BTreeSet::new();
        if !active {
            for st in self.voice_tracker.active_in_room(&room_id) {
                if st.rune_id != my_id {
                    notify_leave_peers.insert(st.rune_id);
                }
            }
            if let Some(rest) = room_id.strip_prefix("voice:dm:") {
                for part in rest.split(':') {
                    if let Ok(pk) = rune_proto::PublicKeyBytes::from_hex(part) {
                        let candidate = RuneId(pk);
                        if candidate != my_id {
                            notify_leave_peers.insert(candidate);
                        }
                    }
                }
            }
        }

        self.voice_session_seq = next_seq;
        let state = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            sign_voice_state(
                &s.device,
                s.device_cert.clone(),
                room_id,
                next_seq,
                active,
                muted,
                deafened,
                screen_sharing,
                now,
            )?
        };
        let outcome = self.voice_tracker.apply(state.clone())?;
        let transferred = outcome == VoiceStateOutcome::TransferredFromOtherDevice;

        // 1. Publish signed VoiceState (and instant `call_leave` signals on disconnect) in
        //    parallel across all candidate voice signaling nodes FIRST so slow/offline QUIC peers
        //    NEVER stall or time out call exit during window close!
        let voice_nodes_all = self.resolve_voice_nodes(&state.room_id);
        let voice_nodes_healthy: Vec<NodeEndpoint> = voice_nodes_all
            .iter()
            .filter(|n| !self.node_client.is_in_backoff(n))
            .cloned()
            .collect();
        let voice_nodes = if voice_nodes_healthy.is_empty() {
            voice_nodes_all
        } else {
            voice_nodes_healthy
        };
        if !voice_nodes.is_empty()
            && let Some(id_bytes) = self
                .profiles
                .active_session()
                .map(|s| s.identity.to_secret_bytes())
        {
            let client = self.node_client.clone();
            let st_clone = state.clone();
            let state_futs = voice_nodes.iter().cloned().map(|node| {
                let c = client.clone();
                let st = st_clone.clone();
                let id_copy = IdentityKeyPair::from_secret_bytes(id_bytes);
                async move {
                    let res = tokio::time::timeout(
                        Duration::from_millis(1600),
                        c.post_voice_state(&node, &id_copy, &st, None),
                    )
                    .await;
                    if res.is_err() {
                        c.note_timeout_for_node(&node);
                    }
                    res
                }
            });

            let leave_signal_json = r#"{"kind":"call_leave"}"#;
            let mut signal_futs = Vec::new();
            if !active && !notify_leave_peers.is_empty() {
                for peer in &notify_leave_peers {
                    for node in &voice_nodes {
                        let c = client.clone();
                        let n = node.clone();
                        let rid = state.room_id.clone();
                        let target = *peer;
                        let id_copy = IdentityKeyPair::from_secret_bytes(id_bytes);
                        signal_futs.push(async move {
                            let _ = tokio::time::timeout(
                                Duration::from_millis(1500),
                                c.post_call_signal(&n, &id_copy, &rid, &target, leave_signal_json),
                            )
                            .await;
                        });
                    }
                }
            }

            let (state_results, _) = tokio::join!(join_all(state_futs), join_all(signal_futs));
            for res in state_results {
                let Ok(node_res) = res else { continue };
                if let Err(DaemonError::AccountTombstoned) =
                    self.handle_node_result(node_res).await
                {
                    return Err(DaemonError::AccountTombstoned);
                }
            }
        }

        // 2. Best-effort direct P2P broadcast ONLY when IP-protection relay-only mode is disabled.
        if !self.hide_ip_relay_only {
            let peers: Vec<RuneId> = self.peer_addrs.keys().copied().collect();
            if !peers.is_empty() {
                let _ = tokio::time::timeout(Duration::from_millis(450), async {
                    for peer in peers {
                        let _ = self
                            .send_peer_chat_control(
                                &peer,
                                PeerChatControlKind::VoiceStateUpdate(Box::new(state.clone())),
                            )
                            .await;
                    }
                })
                .await;
            }
        }

        if active {
            self.active_voice_room = Some(state.room_id.clone());
        } else if self.active_voice_room.as_deref() == Some(state.room_id.as_str()) {
            self.active_voice_room = None;
        }
        self.sync_node_ws_subscriptions();

        let _ = self.events_tx.send(DaemonEvent::VoiceStateUpdated {
            state: state.clone(),
            transferred_from_other_device: transferred,
        });
        Ok((state, transferred))
    }

    fn resolve_voice_nodes(&self, room_id: &str) -> Vec<NodeEndpoint> {
        let Some(s) = self.profiles.active_session() else {
            return Vec::new();
        };
        let has_loopback_test_node = s.social_graph.known_nodes.iter().any(is_loopback_node);
        let mut nodes = Vec::new();
        let mut push_unique = |ep: NodeEndpoint| {
            if !nodes.iter().any(|n: &NodeEndpoint| n.node_id == ep.node_id) {
                nodes.push(ep);
            }
        };
        if let Some(rest) = room_id.strip_prefix("voice:guild:")
            && let Some((guild_hex, _)) = rest.split_once(':')
            && let Ok(pk) = rune_proto::PublicKeyBytes::from_hex(guild_hex)
            && let Some(rec) = s.social_graph.guilds.get(&GuildId(pk))
        {
            push_unique(rec.primary_node.clone());
            for b in &rec.backup_nodes {
                push_unique(b.clone());
            }
        }
        if let Some(rest) = room_id.strip_prefix("voice:group:")
            && let Ok(pk) = rune_proto::PublicKeyBytes::from_hex(rest)
            && let Some(rec) = s.social_graph.groups.get(&GroupId(pk))
            && let Some(ep) = &rec.primary_node
        {
            push_unique(ep.clone());
        }
        if let Some(rest) = room_id.strip_prefix("voice:dm:") {
            // Automatically include friend routing hints for DM call rooms (`voice:dm:<peerA>:<peerB>` or `voice:dm:<chatId>`).
            let mut matched_peer = false;
            for part in rest.split(':') {
                if let Ok(pk) = rune_proto::PublicKeyBytes::from_hex(part) {
                    let rid = RuneId(pk);
                    if let Some(f) = s.social_graph.friends.get(&rid) {
                        matched_peer = true;
                        for h in &f.routing_hints {
                            push_unique(h.clone());
                        }
                    }
                } else if let Ok(cid) = Uuid::parse_str(part)
                    && let Some(dm) = s.social_graph.dm_chats.get(&ChatId(cid))
                    && let Some(f) = s.social_graph.friends.get(&dm.peer)
                {
                    matched_peer = true;
                    for h in &f.routing_hints {
                        push_unique(h.clone());
                    }
                }
            }
            if !matched_peer {
                for f in s.social_graph.friends.values() {
                    for h in f.routing_hints.iter().filter(|h| !is_loopback_node(h)) {
                        push_unique(h.clone());
                    }
                }
            }
        }
        for n in s.social_graph.known_nodes.iter().filter(|n| !is_loopback_node(n)) {
            push_unique(n.clone());
        }
        if !has_loopback_test_node {
            // Always include the community public relay as automatic zero-config fallback
            // so two peers on different private nodes still discover & connect calls seamlessly.
            push_unique(default_community_public_node());
        }
        drop(push_unique);
        if nodes.is_empty() {
            for n in &s.social_graph.known_nodes {
                if !nodes.iter().any(|x| x.node_id == n.node_id) {
                    nodes.push(n.clone());
                }
            }
        }
        nodes
    }

    /// Fetches all active verified `VoiceState` participants across all voice channels of `guild_id`.
    pub async fn sync_guild_voice_states(
        &mut self,
        guild_id: &GuildId,
    ) -> Result<Vec<VoiceState>, DaemonError> {
        let node = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            s.social_graph
                .guilds
                .get(guild_id)
                .map(|g| g.primary_node.clone())
                .ok_or_else(|| DaemonError::InvalidState("not in guild".into()))?
        };
        let res = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            self.node_client
                .get_guild_voice_states(&node, &s.identity, guild_id)
                .await
        };
        let raw_states = match self.handle_node_result(res).await {
            Ok(states) => states,
            Err(DaemonError::RemoteNode {
                status: 404 | 405 | 501,
                ..
            }) => return Ok(Vec::new()),
            Err(e) => return Err(e),
        };
        let mut verified = Vec::with_capacity(raw_states.len());
        for st in raw_states {
            if verify_voice_state(&st).is_ok() {
                let _ = self.voice_tracker.apply(st.clone());
                verified.push(st);
            }
        }
        Ok(verified)
    }

    /// Fetches all active verified `VoiceState` participants inside a specific room (`voice:dm:...` / `voice:group:...` / `voice:guild:...`).
    pub async fn sync_room_voice_states(
        &mut self,
        room_id: &str,
        preferred_node: Option<NodeEndpoint>,
    ) -> Result<Vec<VoiceState>, DaemonError> {
        let mut nodes = Vec::new();
        if let Some(n) = preferred_node {
            nodes.push(n);
        }
        for n in self.resolve_voice_nodes(room_id) {
            if !nodes.iter().any(|x| x.node_id == n.node_id) {
                nodes.push(n);
            }
        }
        let id_bytes = self
            .profiles
            .active_session()
            .ok_or(DaemonError::ProfileLocked)?
            .identity
            .to_secret_bytes();
        let client = self.node_client.clone();
        let room_owned = room_id.to_string();
        let futs = nodes.into_iter().map(|node| {
            let c = client.clone();
            let rid = room_owned.clone();
            let id_copy = IdentityKeyPair::from_secret_bytes(id_bytes);
            async move {
                tokio::time::timeout(
                    Duration::from_secs(3),
                    c.get_room_voice_states(&node, &id_copy, &rid),
                )
                .await
            }
        });
        let mut by_user: HashMap<RuneId, VoiceState> = HashMap::new();
        for res in join_all(futs).await {
            let Ok(node_res) = res else { continue };
            match self.handle_node_result(node_res).await {
                Ok(list) => {
                    for st in list {
                        if verify_voice_state(&st).is_ok() {
                            let _ = self.voice_tracker.apply(st.clone());
                            by_user
                                .entry(st.rune_id)
                                .and_modify(|cur| {
                                    if st.session_seq >= cur.session_seq {
                                        *cur = st.clone();
                                    }
                                })
                                .or_insert(st);
                        }
                    }
                }
                Err(DaemonError::AccountTombstoned) => return Err(DaemonError::AccountTombstoned),
                Err(_) => continue,
            }
        }
        Ok(by_user.into_values().collect())
    }

    /// Sends an ephemeral WebRTC SDP/ICE or call-invite packet strictly via RAM-only node signaling
    /// (fanned out in parallel across all shared/routing-hint/fallback nodes!).
    pub async fn send_call_signal(
        &mut self,
        room_id: String,
        target: RuneId,
        signal_json: String,
        preferred_node: Option<NodeEndpoint>,
    ) -> Result<(), DaemonError> {
        let mut nodes = Vec::new();
        if let Some(n) = preferred_node {
            nodes.push(n);
        }
        for n in self.resolve_voice_nodes(&room_id) {
            if !nodes.iter().any(|x| x.node_id == n.node_id) {
                nodes.push(n);
            }
        }
        if let Some(s) = self.profiles.active_session()
            && let Some(f) = s.social_graph.friends.get(&target)
        {
            for h in &f.routing_hints {
                if !nodes.iter().any(|x| x.node_id == h.node_id) {
                    nodes.push(h.clone());
                }
            }
        }
        if nodes.is_empty() {
            return Err(DaemonError::Network("no connected node available for call signaling".into()));
        }
        let id_bytes = self
            .profiles
            .active_session()
            .ok_or(DaemonError::ProfileLocked)?
            .identity
            .to_secret_bytes();
        let client = self.node_client.clone();
        let futs = nodes.into_iter().map(|node| {
            let c = client.clone();
            let rid = room_id.clone();
            let sig = signal_json.clone();
            let id_copy = IdentityKeyPair::from_secret_bytes(id_bytes);
            async move {
                tokio::time::timeout(
                    Duration::from_secs(3),
                    c.post_call_signal(&node, &id_copy, &rid, &target, &sig),
                )
                .await
            }
        });
        let mut delivered_any = false;
        let mut last_err = None;
        for res in join_all(futs).await {
            let Ok(node_res) = res else { continue };
            match self.handle_node_result(node_res).await {
                Ok(()) => delivered_any = true,
                Err(DaemonError::AccountTombstoned) => return Err(DaemonError::AccountTombstoned),
                Err(e) => last_err = Some(e),
            }
        }
        if delivered_any {
            return Ok(());
        }
        Err(last_err.unwrap_or_else(|| DaemonError::Network("failed to deliver call signal".into())))
    }

    /// Polls ephemeral WebRTC SDP/ICE & incoming call-invite packets in parallel across all
    /// connected nodes, guild nodes, friends' routing hints, and automatic public fallback node.
    /// Fetches ephemeral STUN/TURN ICE server credentials from all reachable `rune-node`s in parallel.
    pub async fn get_voice_ice_servers(
        &self,
        room_id: Option<&str>,
        preferred_node: Option<NodeEndpoint>,
    ) -> Result<Vec<IceServerCredential>, DaemonError> {
        let prep = self.prepare_poll_call_signals(room_id.map(str::to_string), preferred_node)?;
        let active_nodes: Vec<_> = prep
            .nodes
            .iter()
            .filter(|n| !prep.node_client.is_in_backoff(n))
            .cloned()
            .collect();
        let target_nodes = if active_nodes.is_empty() {
            prep.nodes
        } else {
            active_nodes
        };
        let futs = target_nodes.into_iter().map(|n| {
            let c = prep.node_client.clone();
            let rid = prep.room_id.clone();
            let id_copy = IdentityKeyPair::from_secret_bytes(prep.identity_secret);
            async move {
                let res = tokio::time::timeout(
                    Duration::from_millis(1800),
                    c.get_voice_ice_servers(&n, &id_copy, rid.as_deref(), None),
                )
                .await;
                if res.is_err() {
                    c.note_timeout_for_node(&n);
                }
                res
            }
        });
        let mut servers = Vec::new();
        let mut seen = BTreeSet::new();
        for res in join_all(futs).await {
            if let Ok(Ok(list)) = res {
                for entry in list {
                    let key = entry.urls.join(",");
                    if !key.is_empty() && seen.insert(key) {
                        servers.push(entry);
                    }
                }
            }
        }
        Ok(servers)
    }

    pub async fn poll_call_signals(
        &mut self,
        room_id: Option<&str>,
        preferred_node: Option<NodeEndpoint>,
    ) -> Result<Vec<CallSignalPacket>, DaemonError> {
        let mut nodes = Vec::new();
        if let Some(n) = preferred_node {
            nodes.push(n);
        }
        if let Some(rid) = room_id {
            for n in self.resolve_voice_nodes(rid) {
                if !nodes.iter().any(|x| x.node_id == n.node_id) {
                    nodes.push(n);
                }
            }
        }
        if let Some(s) = self.profiles.active_session() {
            let has_loopback_test_node = s.social_graph.known_nodes.iter().any(is_loopback_node);
            for g in s.social_graph.guilds.values() {
                if !nodes.iter().any(|x| x.node_id == g.primary_node.node_id) {
                    nodes.push(g.primary_node.clone());
                }
            }
            for f in s.social_graph.friends.values() {
                for h in f.routing_hints.iter().filter(|h| !is_loopback_node(h)) {
                    if !nodes.iter().any(|x| x.node_id == h.node_id) {
                        nodes.push(h.clone());
                    }
                }
            }
            for n in s.social_graph.known_nodes.iter().filter(|n| !is_loopback_node(n)) {
                if !nodes.iter().any(|x| x.node_id == n.node_id) {
                    nodes.push(n.clone());
                }
            }
            if !has_loopback_test_node {
                let comm = default_community_public_node();
                if !nodes.iter().any(|x| x.node_id == comm.node_id) {
                    nodes.push(comm);
                }
            }
            if nodes.is_empty() {
                for n in &s.social_graph.known_nodes {
                    if !nodes.iter().any(|x| x.node_id == n.node_id) {
                        nodes.push(n.clone());
                    }
                }
            }
        }
        let id_bytes = self
            .profiles
            .active_session()
            .ok_or(DaemonError::ProfileLocked)?
            .identity
            .to_secret_bytes();
        let client = self.node_client.clone();
        let room_owned = room_id.map(str::to_string);
        let futs = nodes.into_iter().map(|node| {
            let c = client.clone();
            let rid = room_owned.clone();
            let id_copy = IdentityKeyPair::from_secret_bytes(id_bytes);
            async move {
                tokio::time::timeout(
                    Duration::from_secs(3),
                    c.poll_call_signals(&node, &id_copy, rid.as_deref()),
                )
                .await
            }
        });
        let mut out = Vec::new();
        for res in join_all(futs).await {
            let Ok(node_res) = res else { continue };
            match self.handle_node_result(node_res).await {
                Ok(mut list) => out.append(&mut list),
                Err(DaemonError::AccountTombstoned) => return Err(DaemonError::AccountTombstoned),
                Err(_) => continue,
            }
        }
        Ok(out)
    }

    /// Verifies and applies a remote `VoiceState` update (e.g. from another device of our own
    /// account or a room peer), enforcing strictly 1 active device per `RuneId`.
    pub fn apply_remote_voice_state(
        &mut self,
        state: VoiceState,
    ) -> Result<VoiceStateOutcome, DaemonError> {
        let outcome = self.voice_tracker.apply(state.clone())?;
        if outcome != VoiceStateOutcome::StaleIgnored {
            let _ = self.events_tx.send(DaemonEvent::VoiceStateUpdated {
                state,
                transferred_from_other_device: outcome
                    == VoiceStateOutcome::TransferredFromOtherDevice,
            });
        }
        Ok(outcome)
    }

    /// Registers a known public/private node in `SocialGraph` (used for `AutoPublicNode` heavy files & vaults).
    pub async fn add_known_node(&mut self, node: NodeEndpoint) -> Result<(), DaemonError> {
        let now = unix_now();
        {
            let s = self
                .profiles
                .active_session_mut()
                .ok_or(DaemonError::ProfileLocked)?;
            let external = !is_loopback_node(&node);
            let nid = node.node_id;
            let add_ts = s
                .social_graph
                .deleted_known_nodes
                .get(&nid)
                .map(|&dt| now.max(dt.saturating_add(1)))
                .unwrap_or(now);
            s.social_graph
                .known_node_added_at
                .entry(nid)
                .and_modify(|t| *t = (*t).max(add_ts))
                .or_insert(add_ts);
            if let Some(pos) = s
                .social_graph
                .known_nodes
                .iter()
                .position(|n| n.node_id == nid)
            {
                s.social_graph.known_nodes[pos] = node;
                if external && pos > 0 {
                    let ep = s.social_graph.known_nodes.remove(pos);
                    s.social_graph.known_nodes.insert(0, ep);
                }
            } else if external {
                // External/private nodes automatically become primary ahead of embedded loopback.
                s.social_graph.known_nodes.insert(0, node);
            } else {
                s.social_graph.known_nodes.push(node);
            }
        }
        self.profiles.save_active_social_graph(now).await?;
        self.sync_node_ws_subscriptions();
        Ok(())
    }

    pub async fn set_primary_node(&mut self, node_id: rune_proto::NodeId) -> Result<(), DaemonError> {
        {
            let s = self
                .profiles
                .active_session_mut()
                .ok_or(DaemonError::ProfileLocked)?;
            let pos = s
                .social_graph
                .known_nodes
                .iter()
                .position(|n| n.node_id == node_id)
                .ok_or_else(|| DaemonError::InvalidState("node not found in known_nodes".into()))?;
            let ep = s.social_graph.known_nodes.remove(pos);
            s.social_graph.known_nodes.insert(0, ep);
        }
        self.profiles.save_active_social_graph(unix_now()).await
    }

    pub async fn remove_known_node(&mut self, node_id: rune_proto::NodeId) -> Result<(), DaemonError> {
        let now = unix_now();
        {
            let s = self
                .profiles
                .active_session_mut()
                .ok_or(DaemonError::ProfileLocked)?;
            let prev_added = s
                .social_graph
                .known_node_added_at
                .get(&node_id)
                .copied()
                .unwrap_or(0);
            let del_ts = now.max(prev_added);
            s.social_graph
                .deleted_known_nodes
                .entry(node_id)
                .and_modify(|t| *t = (*t).max(del_ts))
                .or_insert(del_ts);
            s.social_graph.known_nodes.retain(|n| n.node_id != node_id);
            s.social_graph
                .vault_config
                .manual_nodes
                .retain(|n| n.node_id != node_id);
            for g in s.social_graph.guilds.values_mut() {
                g.backup_nodes.retain(|n| n.node_id != node_id);
            }
        }
        self.profiles.save_active_social_graph(now).await?;
        self.sync_node_ws_subscriptions();
        Ok(())
    }

    pub async fn check_node_info(
        &self,
        node: &NodeEndpoint,
    ) -> Result<(crate::node_client::RemoteNodeInfo, u32), DaemonError> {
        let start = std::time::Instant::now();
        let info = self.node_client.get_info(node).await?;
        let ping_ms = start.elapsed().as_millis().min(u32::MAX as u128) as u32;
        Ok((info, ping_ms))
    }

    /// Connects a node from `rune://node/...`, `https://.../join/node/...`, `http(s)://host:port`,
    /// or `host:port`, immediately probes `/v1/info`, and persists the node in `known_nodes`.
    pub async fn connect_node_address(
        &mut self,
        address: &str,
    ) -> Result<(NodeEndpoint, crate::node_client::RemoteNodeInfo, u32), DaemonError> {
        let trimmed = address.trim();
        if trimmed.is_empty() {
            return Err(DaemonError::InvalidState("empty node address".into()));
        }

        // Convert web invite links (`http(s)://.../join/node/<payload>`) into `rune://node/<payload>`.
        let normalized_rune = if let Some(idx) = trimmed.find("/join/node/") {
            format!("rune://node/{}", &trimmed[idx + "/join/node/".len()..])
        } else {
            trimmed.to_string()
        };

        if normalized_rune.starts_with("rune://") {
            let parsed = RuneLink::decode(&normalized_rune)?;
            let RuneLink::Node(n) = parsed else {
                return Err(DaemonError::InvalidState("expected rune://node/... link".into()));
            };
            let endpoint = n.endpoint;
            self.add_known_node(endpoint.clone()).await?;
            let (info, ping_ms) = self.check_node_info(&endpoint).await?;
            return Ok((endpoint, info, ping_ms));
        }

        // Plain HTTP(S) URL or IP:port
        let base_url = if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
            trimmed.trim_end_matches('/').to_string()
        } else if trimmed.contains(':') {
            format!("http://{}", trimmed.trim_end_matches('/'))
        } else {
            format!("http://{}:8445", trimmed.trim_end_matches('/'))
        };

        let start = std::time::Instant::now();
        let info = self.node_client.get_info_by_url(&base_url).await?;
        let ping_ms = start.elapsed().as_millis().min(u32::MAX as u128) as u32;
        let node_id = info.node_id.ok_or_else(|| {
            DaemonError::Network("node /v1/info did not return node_id".into())
        })?;
        let endpoint = NodeEndpoint {
            node_id,
            relay_url: None,
            api_url: Some(base_url),
            direct_addrs: vec![],
        };
        self.add_known_node(endpoint.clone()).await?;
        Ok((endpoint, info, ping_ms))
    }

    /// Encrypts a file blob (`XChaCha20-Poly1305`) and uploads it to a storage node (checking
    /// `max_stored_blob_bytes`) or hosts it strictly P2P on `DaemonP2p` when `p2p_only == true`.
    pub async fn upload_file_blob(
        &mut self,
        node: Option<NodeEndpoint>,
        guild_id: Option<GuildId>,
        filename: String,
        mime_type: String,
        plaintext_bytes: &[u8],
        p2p_only: bool,
    ) -> Result<(ExternalBlobRef, u64), DaemonError> {
        let (my_id, my_device_id, target_node) = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            let chosen = node
                .or_else(|| {
                    s.social_graph
                        .known_nodes
                        .iter()
                        .find(|n| !is_loopback_node(n))
                        .cloned()
                })
                .or_else(|| s.social_graph.known_nodes.first().cloned());
            (s.identity.rune_id(), s.device.device_id(), chosen)
        };

        let (max_allowed, locations) = if p2p_only {
            (u64::MAX, vec![BlobLocation::Peer(my_device_id)])
        } else {
            let target = target_node.ok_or_else(|| {
                DaemonError::Network("no storage node connected for file upload".into())
            })?;
            let info = self.node_client.get_info(&target).await?;
            (
                info.max_stored_blob_bytes,
                vec![BlobLocation::StorageNode(target)],
            )
        };

        let (content_payload, blob_opt) = prepare_content_payload(
            plaintext_bytes,
            0, // Force ExternalRef for explicit file blob upload
            max_allowed,
            ExternalContentMeta {
                mime_type,
                filename: Some(filename),
                blurhash: None,
                thumbnail: None,
                locations: locations.clone(),
            },
        )?;

        let ContentPayload::ExternalRef(ext_ref) = content_payload else {
            return Err(DaemonError::InvalidState("file expected ExternalRef".into()));
        };
        let enc_blob = blob_opt.ok_or_else(|| DaemonError::InvalidState("missing blob".into()))?;
        let size_bytes = plaintext_bytes.len() as u64;

        match &locations[0] {
            BlobLocation::StorageNode(n) => {
                let effective_guild = guild_id.unwrap_or(GuildId(my_id.0));
                let up_res = {
                    let s = self
                        .profiles
                        .active_session()
                        .ok_or(DaemonError::ProfileLocked)?;
                    self.node_client
                        .upload_blob(
                            n,
                            &s.identity,
                            &effective_guild,
                            &enc_blob.blob_id,
                            enc_blob.ciphertext,
                            None,
                        )
                        .await
                };
                self.handle_node_result(up_res).await?;
            }
            BlobLocation::Peer(_) => {
                let p2p = self
                    .p2p
                    .as_ref()
                    .ok_or_else(|| DaemonError::InvalidState("P2P endpoint not running".into()))?;
                p2p.host_p2p_blob(enc_blob.blob_id, enc_blob.ciphertext)
                    .await;
            }
        }

        Ok((*ext_ref, size_bytes))
    }

    pub async fn sync_vault_to_node(&mut self, node: &NodeEndpoint) -> Result<(), DaemonError> {
        let blob = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            encrypt_vault_blob(&s.identity, &s.vault_key, &s.social_graph)?
        };
        let res = self.node_client.put_vault(node, &blob, None).await;
        self.handle_node_result(res).await
    }

    /// Replicates the encrypted Profile Vault according to `SocialGraph.vault_config`
    /// (`Manual`, `Auto`, or `AutoAndManual`), first pulling & merging any newer vault version
    /// pushed by another linked device of the same account! Returns the number of synced replicas.
    pub async fn sync_vault_according_to_config(&mut self) -> Result<usize, DaemonError> {
        let (vault_cfg, known_nodes, id_bytes, my_id, local_ver, pid) = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            (
                s.social_graph.vault_config.clone(),
                s.social_graph.known_nodes.clone(),
                s.identity.to_secret_bytes(),
                s.identity.rune_id(),
                s.social_graph.version,
                s.profile_id,
            )
        };

        let mut targets: Vec<NodeEndpoint> = Vec::new();
        if matches!(
            vault_cfg.mode,
            VaultSyncMode::Manual | VaultSyncMode::AutoAndManual
        ) {
            for n in vault_cfg.manual_nodes {
                if !targets.iter().any(|t| t.node_id == n.node_id) {
                    targets.push(n);
                }
            }
        }

        if matches!(
            vault_cfg.mode,
            VaultSyncMode::Auto | VaultSyncMode::AutoAndManual
        ) {
            let limit = (vault_cfg.auto_replica_count as usize).max(3);
            let client = self.node_client.clone();
            let cands: Vec<NodeEndpoint> = known_nodes
                .into_iter()
                .filter(|c| !targets.iter().any(|t| t.node_id == c.node_id))
                .collect();
            let info_futs = cands.into_iter().map(|cand| {
                let c = client.clone();
                async move {
                    let info = tokio::time::timeout(Duration::from_secs(3), c.get_info(&cand)).await;
                    (cand, info)
                }
            });
            let mut auto_added = 0usize;
            for (cand, res) in join_all(info_futs).await {
                if auto_added >= limit {
                    break;
                }
                if let Ok(Ok(info)) = res
                    && info.allow_public_vaults
                {
                    targets.push(cand);
                    auto_added += 1;
                }
            }
        }

        if targets.is_empty() {
            return Ok(0);
        }

        // 1. Bidirectional CRDT-style multi-node merge: pull vaults from ALL reachable targets
        //    and merge every unseen friend, routing hint, DM chat, group, guild, node, or newer
        //    profile metadata — even when two devices concurrently bumped the same version!
        let client = self.node_client.clone();
        let pull_futs = targets.iter().cloned().map(|target| {
            let c = client.clone();
            let id_copy = IdentityKeyPair::from_secret_bytes(id_bytes);
            async move {
                tokio::time::timeout(
                    Duration::from_secs(3),
                    c.get_vault(&target, &my_id, Some(&id_copy), None),
                )
                .await
            }
        });
        let mut remote_graphs: Vec<(u64, rune_proto::SocialGraph)> = Vec::new();
        for res in join_all(pull_futs).await {
            let Ok(node_res) = res else { continue };
            match self.handle_node_result(node_res).await {
                Ok(Some(blob)) => {
                    let dec = {
                        let Some(s) = self.profiles.active_session() else {
                            return Err(DaemonError::ProfileLocked);
                        };
                        decrypt_vault_blob(&s.vault_key, &blob)
                    };
                    if let Ok(remote_graph) = dec {
                        let rver = blob.version.max(remote_graph.version);
                        remote_graphs.push((rver, remote_graph));
                    }
                }
                Ok(None) => {}
                Err(DaemonError::AccountTombstoned) => return Err(DaemonError::AccountTombstoned),
                Err(_) => {}
            }
        }

        remote_graphs.sort_by_key(|(v, _)| *v);
        let mut merged_any = false;
        let mut highest_remote_ver = local_ver;
        let mut merged_display_name: Option<String> = None;
        let mut local_diverged_from_remote = remote_graphs.len() < targets.len();

        if !remote_graphs.is_empty() {
            let s = self
                .profiles
                .active_session_mut()
                .ok_or(DaemonError::ProfileLocked)?;
            for (rver, remote) in remote_graphs {
                if rver > highest_remote_ver {
                    highest_remote_ver = rver;
                }
                if remote.friends != s.social_graph.friends
                    || remote.dm_chats != s.social_graph.dm_chats
                    || remote.groups != s.social_graph.groups
                    || remote.guilds != s.social_graph.guilds
                    || remote.blocked_users != s.social_graph.blocked_users
                    || remote.known_nodes != s.social_graph.known_nodes
                    || remote.display_name != s.social_graph.display_name
                    || remote.bio != s.social_graph.bio
                    || remote.avatar_ref != s.social_graph.avatar_ref
                    || remote.vault_config != s.social_graph.vault_config
                    || remote.deleted_friends != s.social_graph.deleted_friends
                    || remote.deleted_dm_chats != s.social_graph.deleted_dm_chats
                    || remote.deleted_groups != s.social_graph.deleted_groups
                    || remote.deleted_guilds != s.social_graph.deleted_guilds
                    || remote.deleted_known_nodes != s.social_graph.deleted_known_nodes
                    || remote.known_node_added_at != s.social_graph.known_node_added_at
                    || remote.blocked_at != s.social_graph.blocked_at
                    || remote.unblocked_at != s.social_graph.unblocked_at
                {
                    local_diverged_from_remote = true;
                }

                // 1a. Merge LWW deletion tombstones & timestamps (take max timestamp per ID)
                for (id, ts) in remote.deleted_friends {
                    let cur = s.social_graph.deleted_friends.entry(id).or_insert(0);
                    if ts > *cur {
                        *cur = ts;
                        merged_any = true;
                    }
                }
                for (id, ts) in remote.deleted_dm_chats {
                    let cur = s.social_graph.deleted_dm_chats.entry(id).or_insert(0);
                    if ts > *cur {
                        *cur = ts;
                        merged_any = true;
                    }
                }
                for (id, ts) in remote.deleted_groups {
                    let cur = s.social_graph.deleted_groups.entry(id).or_insert(0);
                    if ts > *cur {
                        *cur = ts;
                        merged_any = true;
                    }
                }
                for (id, ts) in remote.deleted_guilds {
                    let cur = s.social_graph.deleted_guilds.entry(id).or_insert(0);
                    if ts > *cur {
                        *cur = ts;
                        merged_any = true;
                    }
                }
                for (id, ts) in remote.deleted_known_nodes {
                    let cur = s.social_graph.deleted_known_nodes.entry(id).or_insert(0);
                    if ts > *cur {
                        *cur = ts;
                        merged_any = true;
                    }
                }
                for (id, ts) in remote.known_node_added_at {
                    let cur = s.social_graph.known_node_added_at.entry(id).or_insert(0);
                    if ts > *cur {
                        *cur = ts;
                        merged_any = true;
                    }
                }
                for (id, ts) in remote.blocked_at {
                    let cur = s.social_graph.blocked_at.entry(id).or_insert(0);
                    if ts > *cur {
                        *cur = ts;
                        merged_any = true;
                    }
                }
                for (id, ts) in remote.unblocked_at {
                    let cur = s.social_graph.unblocked_at.entry(id).or_insert(0);
                    if ts > *cur {
                        *cur = ts;
                        merged_any = true;
                    }
                }

                // 1b. Merge active records strictly respecting LWW tombstones (deleted_ts >= added_ts wins!)
                for (fid, rf) in remote.friends {
                    if s.social_graph
                        .deleted_friends
                        .get(&fid)
                        .is_some_and(|&dt| dt >= rf.added_at)
                    {
                        continue;
                    }
                    if let Some(lf) = s.social_graph.friends.get_mut(&fid) {
                        for h in &rf.routing_hints {
                            if !lf.routing_hints.iter().any(|x| x.node_id == h.node_id) {
                                lf.routing_hints.push(h.clone());
                                merged_any = true;
                            }
                        }
                        if lf.x25519_pubkey.is_none() && rf.x25519_pubkey.is_some() {
                            lf.x25519_pubkey = rf.x25519_pubkey;
                            merged_any = true;
                        }
                        if rf.added_at > lf.added_at {
                            lf.added_at = rf.added_at;
                        }
                    } else {
                        s.social_graph.friends.insert(fid, rf);
                        merged_any = true;
                    }
                }
                for (cid, dm) in remote.dm_chats {
                    let chat_deleted = s
                        .social_graph
                        .deleted_dm_chats
                        .get(&cid)
                        .is_some_and(|&dt| dt >= dm.created_at);
                    let peer_deleted = s
                        .social_graph
                        .deleted_friends
                        .get(&dm.peer)
                        .is_some_and(|&dt| dt >= dm.created_at);
                    if chat_deleted || peer_deleted {
                        continue;
                    }
                    if let std::collections::btree_map::Entry::Vacant(e) =
                        s.social_graph.dm_chats.entry(cid)
                    {
                        e.insert(dm);
                        merged_any = true;
                    }
                }
                for (gid, grp) in remote.groups {
                    if s.social_graph
                        .deleted_groups
                        .get(&gid)
                        .is_some_and(|&dt| dt >= grp.joined_at)
                    {
                        continue;
                    }
                    if let std::collections::btree_map::Entry::Vacant(e) =
                        s.social_graph.groups.entry(gid)
                    {
                        e.insert(grp);
                        merged_any = true;
                    }
                }
                for (gid, g) in remote.guilds {
                    if s.social_graph
                        .deleted_guilds
                        .get(&gid)
                        .is_some_and(|&dt| dt >= g.joined_at)
                    {
                        continue;
                    }
                    if let std::collections::btree_map::Entry::Vacant(e) =
                        s.social_graph.guilds.entry(gid)
                    {
                        e.insert(g);
                        merged_any = true;
                    }
                }
                for b in remote.blocked_users {
                    let b_ts = s.social_graph.blocked_at.get(&b).copied().unwrap_or(1);
                    let u_ts = s.social_graph.unblocked_at.get(&b).copied().unwrap_or(0);
                    if b_ts > u_ts && s.social_graph.blocked_users.insert(b) {
                        merged_any = true;
                    }
                }
                for n in remote.known_nodes {
                    if is_loopback_node(&n) {
                        continue;
                    }
                    let add_ts = s
                        .social_graph
                        .known_node_added_at
                        .get(&n.node_id)
                        .copied()
                        .unwrap_or(0);
                    if s.social_graph
                        .deleted_known_nodes
                        .get(&n.node_id)
                        .is_some_and(|&dt| dt >= add_ts)
                    {
                        continue;
                    }
                    if !s.social_graph.known_nodes.iter().any(|x| x.node_id == n.node_id) {
                        s.social_graph.known_nodes.push(n);
                        merged_any = true;
                    }
                }

                // 1c. Prune local entries superseded by any newer remote tombstone!
                let before_f = s.social_graph.friends.len();
                let del_f = s.social_graph.deleted_friends.clone();
                s.social_graph
                    .friends
                    .retain(|fid, f| !del_f.get(fid).is_some_and(|&dt| dt >= f.added_at));
                if s.social_graph.friends.len() != before_f {
                    merged_any = true;
                }
                let before_dm = s.social_graph.dm_chats.len();
                let del_dm = s.social_graph.deleted_dm_chats.clone();
                s.social_graph.dm_chats.retain(|cid, dm| {
                    !del_dm.get(cid).is_some_and(|&dt| dt >= dm.created_at)
                        && !del_f.get(&dm.peer).is_some_and(|&dt| dt >= dm.created_at)
                });
                if s.social_graph.dm_chats.len() != before_dm {
                    merged_any = true;
                }
                let before_grp = s.social_graph.groups.len();
                let del_grp = s.social_graph.deleted_groups.clone();
                s.social_graph
                    .groups
                    .retain(|gid, g| !del_grp.get(gid).is_some_and(|&dt| dt >= g.joined_at));
                if s.social_graph.groups.len() != before_grp {
                    merged_any = true;
                }
                let before_g = s.social_graph.guilds.len();
                let del_g = s.social_graph.deleted_guilds.clone();
                s.social_graph
                    .guilds
                    .retain(|gid, g| !del_g.get(gid).is_some_and(|&dt| dt >= g.joined_at));
                if s.social_graph.guilds.len() != before_g {
                    merged_any = true;
                }
                let before_n = s.social_graph.known_nodes.len();
                let del_n = s.social_graph.deleted_known_nodes.clone();
                let add_n = s.social_graph.known_node_added_at.clone();
                s.social_graph.known_nodes.retain(|n| {
                    let a_ts = add_n.get(&n.node_id).copied().unwrap_or(0);
                    !del_n.get(&n.node_id).is_some_and(|&dt| dt >= a_ts)
                });
                if s.social_graph.known_nodes.len() != before_n {
                    merged_any = true;
                }
                let before_blk = s.social_graph.blocked_users.len();
                let blk_at = s.social_graph.blocked_at.clone();
                let unblk_at = s.social_graph.unblocked_at.clone();
                s.social_graph.blocked_users.retain(|u| {
                    let b = blk_at.get(u).copied().unwrap_or(1);
                    let ub = unblk_at.get(u).copied().unwrap_or(0);
                    b > ub
                });
                if s.social_graph.blocked_users.len() != before_blk {
                    merged_any = true;
                }
                if remote.updated_at > s.social_graph.updated_at {
                    if !remote.display_name.trim().is_empty()
                        && remote.display_name != s.social_graph.display_name
                    {
                        s.social_graph.display_name = remote.display_name;
                        s.display_name = s.social_graph.display_name.clone();
                        merged_display_name = Some(s.display_name.clone());
                        merged_any = true;
                    }
                    if !remote.bio.is_empty() && remote.bio != s.social_graph.bio {
                        s.social_graph.bio = remote.bio;
                        merged_any = true;
                    }
                    if remote.avatar_ref.is_some() && remote.avatar_ref != s.social_graph.avatar_ref
                    {
                        s.social_graph.avatar_ref = remote.avatar_ref;
                        merged_any = true;
                    }
                }
            }
            if merged_any || local_diverged_from_remote || highest_remote_ver > local_ver {
                s.social_graph.version = s
                    .social_graph
                    .version
                    .max(highest_remote_ver)
                    .saturating_add(1);
            }
        }

        if merged_any || local_diverged_from_remote || highest_remote_ver > local_ver {
            if let Some(name) = merged_display_name {
                let _ = self
                    .profiles
                    .storage()
                    .update_profile_display_name(pid, &name)
                    .await;
            }
            self.profiles.save_active_social_graph(unix_now()).await?;
            if merged_any {
                let new_ver = self
                    .profiles
                    .active_session()
                    .map(|s| s.social_graph.version)
                    .unwrap_or(highest_remote_ver);
                let _ = self.events_tx.send(DaemonEvent::VaultMerged { version: new_ver });
            }
        } else {
            // All target replicas already match our exact local graph version — skip redundant upload!
            return Ok(targets.len());
        }

        // 2. Encrypt & replicate our latest `SocialGraph` across all targets in parallel.
        let blob = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            encrypt_vault_blob(&s.identity, &s.vault_key, &s.social_graph)?
        };
        let push_futs = targets.iter().cloned().map(|target| {
            let c = client.clone();
            let b = blob.clone();
            async move {
                tokio::time::timeout(Duration::from_secs(4), c.put_vault(&target, &b, None)).await
            }
        });

        let mut synced = 0usize;
        for res in join_all(push_futs).await {
            let Ok(node_res) = res else { continue };
            match self.handle_node_result(node_res).await {
                Ok(()) => synced += 1,
                Err(DaemonError::AccountTombstoned) => return Err(DaemonError::AccountTombstoned),
                Err(_) => {}
            }
        }
        Ok(synced)
    }

    pub async fn restore_vault_from_node(&mut self, node: &NodeEndpoint) -> Result<bool, DaemonError> {
        let (owner, res) = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            let owner = s.identity.rune_id();
            let res = self
                .node_client
                .get_vault(node, &owner, Some(&s.identity), None)
                .await;
            (owner, res)
        };
        let _ = owner;
        let Some(blob) = self.handle_node_result(res).await? else {
            return Ok(false);
        };
        let graph = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            decrypt_vault_blob(&s.vault_key, &blob)?
        };
        {
            let s = self
                .profiles
                .active_session_mut()
                .ok_or(DaemonError::ProfileLocked)?;
            s.social_graph = graph;
        }
        self.profiles.save_active_social_graph(unix_now()).await?;
        Ok(true)
    }

    // -------------------------------------------------------------------------
    // Guilds (GuildConfig + OpenMLS + E2EE Chat + Edit/Delete + Files)
    // -------------------------------------------------------------------------

    pub async fn publish_my_key_package(&mut self, node: &NodeEndpoint) -> Result<(), DaemonError> {
        let kp_bytes = self
            .mls
            .as_ref()
            .ok_or(DaemonError::ProfileLocked)?
            .generate_key_package()?;
        let res = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            self.node_client
                .upload_key_package(node, &s.identity, s.device.device_id().0, kp_bytes, None)
                .await
        };
        self.handle_node_result(res).await?;
        self.persist_mls_state().await
    }

    pub async fn create_guild(
        &mut self,
        name: impl Into<String>,
        primary_node: NodeEndpoint,
        join_policy: JoinPolicy,
        history_visibility: HistoryVisibility,
    ) -> Result<(GuildConfig, ChannelId), DaemonError> {
        self.create_guild_with_options(
            name,
            primary_node,
            vec![],
            false,
            join_policy,
            history_visibility,
        )
        .await
    }

    pub async fn create_guild_with_options(
        &mut self,
        name: impl Into<String>,
        primary_node: NodeEndpoint,
        backup_nodes: Vec<NodeEndpoint>,
        auto_failover: bool,
        join_policy: JoinPolicy,
        history_visibility: HistoryVisibility,
    ) -> Result<(GuildConfig, ChannelId), DaemonError> {
        let now = unix_now();
        let guild_name = name.into();
        let (_gkp, cfg) = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            create_genesis_guild_config(
                &s.identity,
                NewGuildParams {
                    name: guild_name.clone(),
                    description: String::new(),
                    primary_node: primary_node.clone(),
                    backup_nodes: backup_nodes.clone(),
                    join_policy,
                    history_visibility,
                    max_file_size_bytes: 25 * 1024 * 1024,
                    auto_failover,
                    failover_timeout_secs: if auto_failover { 60 } else { 0 },
                    now,
                },
            )?
        };

        let res = self
            .node_client
            .submit_guild_config(&primary_node, &cfg, None)
            .await;
        let saved_cfg = self.handle_node_result(res).await?;

        let mls = self.mls.as_ref().ok_or(DaemonError::ProfileLocked)?;
        let group = mls.create_group(saved_cfg.guild_id.0.as_bytes())?;
        let gi_bytes = mls.export_group_info(&group)?;
        let epoch = group.epoch().as_u64();

        let gi_res = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            self.node_client
                .put_mls_group_info(&primary_node, &s.identity, &saved_cfg.guild_id, epoch, gi_bytes)
                .await
        };
        self.handle_node_result(gi_res).await?;

        self.mls_groups.insert(saved_cfg.guild_id, group);
        let default_channel = *saved_cfg
            .channels
            .keys()
            .next()
            .ok_or_else(|| DaemonError::InvalidState("genesis guild missing default channel".into()))?;

        let pid = self
            .profiles
            .active_session()
            .ok_or(DaemonError::ProfileLocked)?
            .profile_id;
        self.profiles
            .storage()
            .save_guild_config(pid, &saved_cfg)
            .await?;
        {
            let s = self
                .profiles
                .active_session_mut()
                .ok_or(DaemonError::ProfileLocked)?;
            s.social_graph.guilds.insert(
                saved_cfg.guild_id,
                GuildMembershipRecord {
                    guild_id: saved_cfg.guild_id,
                    primary_node,
                    backup_nodes,
                    local_alias: if matches!(join_policy, JoinPolicy::Private) && !guild_name.is_empty() {
                        Some(guild_name)
                    } else {
                        None
                    },
                    pinned: false,
                    sort_order: 0,
                    joined_at: now,
                },
            );
        }
        self.profiles.save_active_social_graph(now).await?;
        self.persist_mls_state().await?;
        Ok((saved_cfg, default_channel))
    }

    /// Seamlessly migrates a guild to `new_primary_node`:
    /// 1. Signs `GuildConfig` v+1 switching `primary_node` (retaining old primary in `backup_nodes`).
    /// 2. Replays the verified `GuildConfig` chain onto `new_primary_node` (and notifies old primary best-effort).
    /// 3. **Reseeds** all locally cached `envelopes` + latest MLS `GroupInfo` onto `new_primary_node`!
    pub async fn migrate_guild_node(
        &mut self,
        guild_id: &GuildId,
        new_primary_node: NodeEndpoint,
    ) -> Result<GuildConfig, DaemonError> {
        let now = unix_now();
        let pid = self
            .profiles
            .active_session()
            .ok_or(DaemonError::ProfileLocked)?
            .profile_id;
        let prev_cfg = self
            .profiles
            .storage()
            .load_latest_guild_config(pid, guild_id)
            .await?
            .ok_or_else(|| DaemonError::InvalidState("guild config not cached".into()))?;
        let old_primary = prev_cfg.primary_node.clone();

        let mut next_draft = prev_cfg.clone();
        next_draft.primary_node = new_primary_node.clone();
        next_draft
            .backup_nodes
            .retain(|n| n.node_id != new_primary_node.node_id);
        if old_primary.node_id != new_primary_node.node_id
            && !next_draft
                .backup_nodes
                .iter()
                .any(|n| n.node_id == old_primary.node_id)
        {
            next_draft.backup_nodes.push(old_primary.clone());
        }
        next_draft.updated_at = now;

        let next_cfg = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            sign_guild_config_update(&prev_cfg, next_draft, &s.identity)?
        };

        // Replay full GuildConfig history (v1..=v_prev) onto `new_primary_node` so it can verify
        // the entire cryptographic hash chain from genesis before accepting `next_cfg`!
        let history = self
            .profiles
            .storage()
            .load_all_guild_configs(pid, guild_id)
            .await?;
        for hist_cfg in &history {
            let _ = self
                .node_client
                .submit_guild_config(&new_primary_node, hist_cfg, None)
                .await;
        }
        let sub_res = self
            .node_client
            .submit_guild_config(&new_primary_node, &next_cfg, None)
            .await;
        let saved_cfg = self.handle_node_result(sub_res).await?;

        // Best-effort notify old primary node so peers polling it learn the new `primary_node`!
        if old_primary.node_id != new_primary_node.node_id {
            let _ = self
                .node_client
                .submit_guild_config(&old_primary, &saved_cfg, None)
                .await;
        }

        // Reseed locally cached non-tombstone envelopes onto `new_primary_node`!
        let cached = self
            .profiles
            .storage()
            .load_cached_envelopes(pid, guild_id, 0)
            .await?;
        for mut env in cached {
            if env.kind == EnvelopeKind::Tombstone || env.ciphertext.is_empty() {
                continue;
            }
            if env.expires_at.is_some_and(|exp| exp <= now) {
                continue;
            }
            env.seq = 0;
            env.prev_hash = Hash32::ZERO;
            let res = {
                let s = self
                    .profiles
                    .active_session()
                    .ok_or(DaemonError::ProfileLocked)?;
                self.node_client
                    .submit_envelope(&new_primary_node, &s.identity, &env)
                    .await
            };
            let _ = self.handle_node_result(res).await;
        }

        // Upload latest MLS GroupInfo to `new_primary_node`.
        if let (Some(mls), Some(group)) = (self.mls.as_ref(), self.mls_groups.get(guild_id))
            && let Ok(gi) = mls.export_group_info(group)
        {
            let epoch = group.epoch().as_u64();
            let gi_res = {
                let s = self
                    .profiles
                    .active_session()
                    .ok_or(DaemonError::ProfileLocked)?;
                self.node_client
                    .put_mls_group_info(&new_primary_node, &s.identity, guild_id, epoch, gi)
                    .await
            };
            let _ = self.handle_node_result(gi_res).await;
        }

        self.profiles
            .storage()
            .save_guild_config(pid, &saved_cfg)
            .await?;
        {
            let s = self
                .profiles
                .active_session_mut()
                .ok_or(DaemonError::ProfileLocked)?;
            if let Some(rec) = s.social_graph.guilds.get_mut(guild_id) {
                rec.primary_node = saved_cfg.primary_node.clone();
                rec.backup_nodes = saved_cfg.backup_nodes.clone();
            }
        }
        self.profiles.save_active_social_graph(now).await?;
        Ok(saved_cfg)
    }

    /// Checks whether a guild with `auto_failover == true` has an unreachable `primary_node`,
    /// and if so automatically migrates & reseeds it onto the first healthy `backup_node`!
    pub async fn try_auto_failover_guild(
        &mut self,
        guild_id: &GuildId,
    ) -> Result<Option<NodeEndpoint>, DaemonError> {
        let pid = self
            .profiles
            .active_session()
            .ok_or(DaemonError::ProfileLocked)?
            .profile_id;
        let cfg = self
            .profiles
            .storage()
            .load_latest_guild_config(pid, guild_id)
            .await?
            .ok_or_else(|| DaemonError::InvalidState("guild config not cached".into()))?;
        if !cfg.auto_failover || cfg.backup_nodes.is_empty() {
            return Ok(None);
        }
        if self.node_client.get_info(&cfg.primary_node).await.is_ok() {
            return Ok(None);
        }
        for backup in &cfg.backup_nodes {
            if self.node_client.get_info(backup).await.is_ok() {
                let migrated = self.migrate_guild_node(guild_id, backup.clone()).await?;
                return Ok(Some(migrated.primary_node));
            }
        }
        Ok(None)
    }

    /// Invites a member to a guild:
    /// 1. Claims their single-use MLS `KeyPackage` FIRST (prevents broken GuildConfig membership if 404).
    /// 2. Updates `GuildConfig v+1` with automatic `409 Conflict` rebase & retry.
    /// 3. Performs MLS `add_members`, publishes `MlsCommit` + updated `GroupInfo`, and delivers `Welcome`.
    pub async fn invite_member_to_guild(
        &mut self,
        guild_id: &GuildId,
        member: &RuneId,
        role_id: RoleId,
    ) -> Result<Vec<u8>, DaemonError> {
        let _ = self.refresh_latest_guild_config(guild_id).await;
        let pid = self
            .profiles
            .active_session()
            .ok_or(DaemonError::ProfileLocked)?
            .profile_id;
        let initial_cfg = self
            .profiles
            .storage()
            .load_latest_guild_config(pid, guild_id)
            .await?
            .ok_or_else(|| DaemonError::InvalidState("guild config not cached".into()))?;
        let node = initial_cfg.primary_node.clone();

        // 1. Claim member's single-use KeyPackage BEFORE mutating GuildConfig!
        let member_kp = self
            .claim_member_key_package_for_group(member, Some(&node))
            .await?;

        // 2. Update & sign GuildConfig v+1 with automatic `409 Conflict` pull-rebase-retry (up to 2 attempts).
        let mut saved_cfg_opt = None;
        for attempt in 0..2 {
            if attempt > 0 {
                let _ = self.refresh_latest_guild_config(guild_id).await;
            }
            let prev_cfg = self
                .profiles
                .storage()
                .load_latest_guild_config(pid, guild_id)
                .await?
                .ok_or_else(|| DaemonError::InvalidState("guild config not cached".into()))?;
            let mut next_draft = prev_cfg.clone();
            next_draft
                .member_roles
                .entry(*member)
                .or_insert_with(BTreeSet::new)
                .insert(role_id);
            let next_cfg = {
                let s = self
                    .profiles
                    .active_session()
                    .ok_or(DaemonError::ProfileLocked)?;
                sign_guild_config_update(&prev_cfg, next_draft, &s.identity)?
            };
            let cfg_res = self.node_client.submit_guild_config(&node, &next_cfg, None).await;
            match self.handle_node_result(cfg_res).await {
                Ok(saved_cfg) => {
                    self.profiles
                        .storage()
                        .save_guild_config(pid, &saved_cfg)
                        .await?;
                    let _ = self.events_tx.send(DaemonEvent::GuildConfigUpdated {
                        guild_id: *guild_id,
                        version: saved_cfg.version,
                    });
                    saved_cfg_opt = Some(saved_cfg);
                    break;
                }
                Err(DaemonError::RemoteNode { status: 409, .. }) if attempt == 0 => {
                    continue;
                }
                Err(e) => return Err(e),
            }
        }
        let _saved_cfg = saved_cfg_opt
            .ok_or_else(|| DaemonError::Network("failed to commit guild config after conflict retry".into()))?;

        // 3. MLS add_members -> Commit + Welcome + updated GroupInfo.
        let mls = self.mls.as_ref().ok_or(DaemonError::ProfileLocked)?;
        let group = self
            .mls_groups
            .get_mut(guild_id)
            .ok_or_else(|| DaemonError::InvalidState("MLS group not loaded".into()))?;
        let bundle = mls.add_members(group, &[member_kp])?;
        let new_epoch = group.epoch().as_u64();

        // 4. Broadcast Commit envelope & update GroupInfo on node.
        let my_id = self
            .profiles
            .active_session()
            .ok_or(DaemonError::ProfileLocked)?
            .identity
            .rune_id();
        let env = Envelope {
            guild_id: *guild_id,
            seq: 0,
            msg_id: MessageId::new(),
            prev_hash: Hash32::ZERO,
            sender_pubkey: my_id,
            mls_epoch: new_epoch,
            kind: EnvelopeKind::MlsCommit,
            ciphertext: bundle.commit_bytes,
            created_at: unix_now(),
            expires_at: None,
        };
        let env_res = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            self.node_client.submit_envelope(&node, &s.identity, &env).await
        };
        let saved_env = self.handle_node_result(env_res).await?;
        self.profiles.storage().cache_envelope(pid, &saved_env).await?;

        if let Some(gi) = bundle.group_info_bytes {
            let gi_res = {
                let s = self
                    .profiles
                    .active_session()
                    .ok_or(DaemonError::ProfileLocked)?;
                self.node_client
                    .put_mls_group_info(&node, &s.identity, guild_id, new_epoch, gi)
                    .await
            };
            if let Err(DaemonError::AccountTombstoned) = self.handle_node_result(gi_res).await {
                return Err(DaemonError::AccountTombstoned);
            }
        }

        // 5. Deliver Welcome via member's Mailbox (sealed to ALL active devices' X25519 keys when known,
        // hiding guild_id & primary_node metadata from the blind Mailbox node!).
        let welcome_payload = MailboxWirePayload::GuildWelcome {
            guild_id: *guild_id,
            primary_node: node.clone(),
            welcome_bytes: bundle.welcome_bytes.clone(),
        };
        let raw_wire = postcard::to_allocvec(&welcome_payload)
            .map_err(|e| DaemonError::Proto(rune_proto::ProtoError::Serialization(e.to_string())))?;
        let x25519_keys = self
            .resolve_peer_x25519_keys(member, Some(&node))
            .await
            .unwrap_or_default();
        if x25519_keys.is_empty() {
            let _ = self
                .push_mailbox_replicated(member, MessageId::new(), raw_wire, Some(&node))
                .await?;
        } else {
            let mut delivered_any = false;
            let mut last_err = None;
            for x in x25519_keys.iter().take(6) {
                let sealed = seal_for_peer(x, &raw_wire, AAD_COMMON_MAILBOX_DM)?;
                let wire = postcard::to_allocvec(&sealed).map_err(|e| {
                    DaemonError::Proto(rune_proto::ProtoError::Serialization(e.to_string()))
                })?;
                match self
                    .push_mailbox_replicated(member, MessageId::new(), wire, Some(&node))
                    .await
                {
                    Ok(_) => delivered_any = true,
                    Err(e) => last_err = Some(e),
                }
            }
            if !delivered_any {
                return Err(last_err.unwrap_or_else(|| {
                    DaemonError::Network("failed to deliver guild welcome to mailbox".into())
                }));
            }
        }
        self.persist_mls_state().await?;

        Ok(bundle.welcome_bytes)
    }

    /// Joins a `JoinPolicy::Public` guild via RFC 9420 External Commit without needing an invite
    /// or waiting for guild admins to be online!
    pub async fn join_public_guild_external_commit(
        &mut self,
        guild_id: &GuildId,
        primary_node: NodeEndpoint,
    ) -> Result<GuildConfig, DaemonError> {
        let cfg_res = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            self.node_client
                .get_guild_config(&primary_node, guild_id, Some(&s.identity), None)
                .await
        };
        let cfg = self.handle_node_result(cfg_res).await?;
        verify_guild_config_chain_or_genesis(&cfg)?;
        if !matches!(cfg.join_policy, JoinPolicy::Public) {
            return Err(DaemonError::InvalidState(
                "external commit join is only allowed for JoinPolicy::Public guilds".into(),
            ));
        }

        let gi_res = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            self.node_client
                .get_mls_group_info(&primary_node, guild_id, Some(&s.identity))
                .await
        };
        let (_epoch, raw_gi) = self.handle_node_result(gi_res).await?;

        let (group, ext_commit_bytes, new_gi_bytes) = {
            let mls = self.mls.as_ref().ok_or(DaemonError::ProfileLocked)?;
            let (grp, commit) = mls.join_by_external_commit(&raw_gi)?;
            let new_gi = mls.export_group_info(&grp)?;
            (grp, commit, new_gi)
        };
        let new_epoch = group.epoch().as_u64();

        let (pid, my_id) = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            (s.profile_id, s.identity.rune_id())
        };
        let now = unix_now();
        let env = Envelope {
            guild_id: *guild_id,
            seq: 0,
            msg_id: MessageId::new(),
            prev_hash: Hash32::ZERO,
            sender_pubkey: my_id,
            mls_epoch: new_epoch,
            kind: EnvelopeKind::MlsCommit,
            ciphertext: ext_commit_bytes,
            created_at: now,
            expires_at: None,
        };
        let env_res = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            self.node_client
                .submit_envelope(&primary_node, &s.identity, &env)
                .await
        };
        let saved_env = self.handle_node_result(env_res).await?;
        self.profiles.storage().cache_envelope(pid, &saved_env).await?;

        let put_gi_res = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            self.node_client
                .put_mls_group_info(&primary_node, &s.identity, guild_id, new_epoch, new_gi_bytes)
                .await
        };
        if let Err(DaemonError::AccountTombstoned) = self.handle_node_result(put_gi_res).await {
            return Err(DaemonError::AccountTombstoned);
        }

        self.mls_groups.insert(*guild_id, group);
        self.profiles.storage().save_guild_config(pid, &cfg).await?;
        {
            let s = self
                .profiles
                .active_session_mut()
                .ok_or(DaemonError::ProfileLocked)?;
            let join_ts = s
                .social_graph
                .deleted_guilds
                .get(guild_id)
                .map(|&dt| now.max(dt.saturating_add(1)))
                .unwrap_or(now);
            s.social_graph.guilds.insert(
                *guild_id,
                GuildMembershipRecord {
                    guild_id: *guild_id,
                    primary_node,
                    backup_nodes: cfg.backup_nodes.clone(),
                    local_alias: None,
                    pinned: false,
                    sort_order: 0,
                    joined_at: join_ts,
                },
            );
        }
        self.profiles.save_active_social_graph(now).await?;
        self.persist_mls_state().await?;
        Ok(cfg)
    }

    /// Joins a guild from a `Welcome` message (fetched from Mailbox or passed directly).
    pub async fn join_guild_from_welcome(
        &mut self,
        guild_id: &GuildId,
        primary_node: NodeEndpoint,
        welcome_bytes: &[u8],
    ) -> Result<GuildConfig, DaemonError> {
        let cfg_res = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            self.node_client
                .get_guild_config(&primary_node, guild_id, Some(&s.identity), None)
                .await
        };
        let cfg = self.handle_node_result(cfg_res).await?;
        if cfg.guild_id != *guild_id {
            return Err(DaemonError::InvalidState(
                "node returned GuildConfig for mismatched guild_id".into(),
            ));
        }
        verify_guild_config_chain_or_genesis(&cfg)?;

        let mls = self.mls.as_ref().ok_or(DaemonError::ProfileLocked)?;
        let group = mls.join_from_welcome(welcome_bytes)?;
        self.mls_groups.insert(*guild_id, group);

        let pid = self
            .profiles
            .active_session()
            .ok_or(DaemonError::ProfileLocked)?
            .profile_id;
        let now = unix_now();
        self.profiles.storage().save_guild_config(pid, &cfg).await?;
        {
            let s = self
                .profiles
                .active_session_mut()
                .ok_or(DaemonError::ProfileLocked)?;
            let join_ts = s
                .social_graph
                .deleted_guilds
                .get(guild_id)
                .map(|&dt| now.max(dt.saturating_add(1)))
                .unwrap_or(now);
            s.social_graph.guilds.insert(
                *guild_id,
                GuildMembershipRecord {
                    guild_id: *guild_id,
                    primary_node,
                    backup_nodes: cfg.backup_nodes.clone(),
                    local_alias: None,
                    pinned: false,
                    sort_order: 0,
                    joined_at: join_ts,
                },
            );
        }
        self.profiles.save_active_social_graph(now).await?;
        self.persist_mls_state().await?;
        Ok(cfg)
    }

    /// Generates an invite rune (`rune://guild/...`) with a signed `InviteTicket` for a guild.
    pub async fn generate_guild_rune(
        &self,
        guild_id: &GuildId,
        expires_at: Option<i64>,
        max_uses: Option<u32>,
    ) -> Result<String, DaemonError> {
        let s = self
            .profiles
            .active_session()
            .ok_or(DaemonError::ProfileLocked)?;
        let cfg = self
            .profiles
            .storage()
            .load_latest_guild_config(s.profile_id, guild_id)
            .await?
            .ok_or_else(|| DaemonError::InvalidState("guild config not cached".into()))?;
        let invite_ticket = if matches!(cfg.join_policy, JoinPolicy::Public) {
            None
        } else {
            Some(sign_invite_ticket(&s.identity, &cfg, expires_at, max_uses)?)
        };
        let link = RuneLink::Guild(GuildRuneLink {
            guild_id: *guild_id,
            guild_name_hint: cfg.public_meta.as_ref().map(|m| m.name.clone()),
            primary_node: cfg.primary_node.clone(),
            backup_nodes: cfg.backup_nodes.clone(),
            relays: vec![cfg.primary_node],
            invite_ticket,
        });
        Ok(link.encode()?)
    }

    /// Bans a member from a guild: publishes signed `GuildConfig` v+1 adding them to `banned`,
    /// removes all of their MLS leaves (Post-Compromise Security epoch rotation), and broadcasts
    /// the removal `MlsCommit` + updated `GroupInfo` to `primary_node`.
    pub async fn ban_member_from_guild(
        &mut self,
        guild_id: &GuildId,
        target: &RuneId,
    ) -> Result<(), DaemonError> {
        let _ = self.refresh_latest_guild_config(guild_id).await;
        let pid = self
            .profiles
            .active_session()
            .ok_or(DaemonError::ProfileLocked)?
            .profile_id;
        let prev_cfg = self
            .profiles
            .storage()
            .load_latest_guild_config(pid, guild_id)
            .await?
            .ok_or_else(|| DaemonError::InvalidState("guild config not cached".into()))?;
        let node = prev_cfg.primary_node.clone();

        let mut next_draft = prev_cfg.clone();
        next_draft.member_roles.remove(target);
        next_draft.banned.insert(*target);
        let next_cfg = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            sign_guild_config_update(&prev_cfg, next_draft, &s.identity)?
        };
        let cfg_res = self
            .node_client
            .submit_guild_config(&node, &next_cfg, None)
            .await;
        let saved_cfg = self.handle_node_result(cfg_res).await?;
        self.profiles
            .storage()
            .save_guild_config(pid, &saved_cfg)
            .await?;
        let _ = self.events_tx.send(DaemonEvent::GuildConfigUpdated {
            guild_id: *guild_id,
            version: saved_cfg.version,
        });

        let removal_bundle = {
            let mls = self.mls.as_ref().ok_or(DaemonError::ProfileLocked)?;
            let group = self
                .mls_groups
                .get_mut(guild_id)
                .ok_or_else(|| DaemonError::InvalidState("MLS group not loaded".into()))?;
            if mls.has_member_rune_id(group, target) {
                let commit = mls.remove_member_by_rune_id(group, target)?;
                let gi = mls.export_group_info(group)?;
                Some((commit, gi, group.epoch().as_u64()))
            } else {
                // Pre-emptive ban: target had not joined MLS yet; GuildConfig ban still takes effect!
                None
            }
        };

        if let Some((remove_commit_bytes, new_gi_bytes, new_epoch)) = removal_bundle {
            let my_id = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?
                .identity
                .rune_id();
            let env = Envelope {
                guild_id: *guild_id,
                seq: 0,
                msg_id: MessageId::new(),
                prev_hash: Hash32::ZERO,
                sender_pubkey: my_id,
                mls_epoch: new_epoch,
                kind: EnvelopeKind::MlsCommit,
                ciphertext: remove_commit_bytes,
                created_at: unix_now(),
                expires_at: None,
            };
            let env_res = {
                let s = self
                    .profiles
                    .active_session()
                    .ok_or(DaemonError::ProfileLocked)?;
                self.node_client.submit_envelope(&node, &s.identity, &env).await
            };
            let saved_env = self.handle_node_result(env_res).await?;
            self.profiles.storage().cache_envelope(pid, &saved_env).await?;

            let gi_res = {
                let s = self
                    .profiles
                    .active_session()
                    .ok_or(DaemonError::ProfileLocked)?;
                self.node_client
                    .put_mls_group_info(&node, &s.identity, guild_id, new_epoch, new_gi_bytes)
                    .await
            };
            if let Err(DaemonError::AccountTombstoned) = self.handle_node_result(gi_res).await {
                return Err(DaemonError::AccountTombstoned);
            }
            self.persist_mls_state().await?;
        }
        Ok(())
    }

    /// Creates a new text or voice channel inside a guild by signing `GuildConfig` v+1.
    pub async fn create_channel(
        &mut self,
        guild_id: &GuildId,
        name: String,
        kind: ChannelKind,
    ) -> Result<ChannelId, DaemonError> {
        let _ = self.refresh_latest_guild_config(guild_id).await;
        let pid = self
            .profiles
            .active_session()
            .ok_or(DaemonError::ProfileLocked)?
            .profile_id;
        let prev_cfg = self
            .profiles
            .storage()
            .load_latest_guild_config(pid, guild_id)
            .await?
            .ok_or_else(|| DaemonError::InvalidState("guild config not cached".into()))?;
        let node = prev_cfg.primary_node.clone();

        let channel_id = ChannelId::new();
        let mut next_draft = prev_cfg.clone();
        next_draft.updated_at = unix_now();
        next_draft.channels.insert(
            channel_id,
            ChannelDef {
                id: channel_id,
                name,
                kind,
                allowed_roles: None,
                max_audio_preset: None,
            },
        );
        let next_cfg = {
            let s = self.profiles.active_session().ok_or(DaemonError::ProfileLocked)?;
            sign_guild_config_update(&prev_cfg, next_draft, &s.identity)?
        };
        let res = self
            .node_client
            .submit_guild_config(&node, &next_cfg, None)
            .await;
        let saved = self.handle_node_result(res).await?;
        self.profiles.storage().save_guild_config(pid, &saved).await?;
        let _ = self.events_tx.send(DaemonEvent::GuildConfigUpdated {
            guild_id: *guild_id,
            version: saved.version,
        });
        Ok(channel_id)
    }

    /// Removes a channel from a guild (must leave at least 1 channel remaining).
    pub async fn delete_channel(
        &mut self,
        guild_id: &GuildId,
        channel_id: ChannelId,
    ) -> Result<(), DaemonError> {
        let _ = self.refresh_latest_guild_config(guild_id).await;
        let pid = self
            .profiles
            .active_session()
            .ok_or(DaemonError::ProfileLocked)?
            .profile_id;
        let prev_cfg = self
            .profiles
            .storage()
            .load_latest_guild_config(pid, guild_id)
            .await?
            .ok_or_else(|| DaemonError::InvalidState("guild config not cached".into()))?;
        if prev_cfg.channels.len() <= 1 {
            return Err(DaemonError::InvalidState(
                "cannot delete the last remaining channel in a guild".into(),
            ));
        }
        let node = prev_cfg.primary_node.clone();
        let mut next_draft = prev_cfg.clone();
        next_draft.updated_at = unix_now();
        next_draft.channels.remove(&channel_id);
        let next_cfg = {
            let s = self.profiles.active_session().ok_or(DaemonError::ProfileLocked)?;
            sign_guild_config_update(&prev_cfg, next_draft, &s.identity)?
        };
        let res = self
            .node_client
            .submit_guild_config(&node, &next_cfg, None)
            .await;
        let saved = self.handle_node_result(res).await?;
        self.profiles.storage().save_guild_config(pid, &saved).await?;
        let _ = self.events_tx.send(DaemonEvent::GuildConfigUpdated {
            guild_id: *guild_id,
            version: saved.version,
        });
        Ok(())
    }

    /// Updates guild settings, custom roles, `@everyone` default permissions, or channel role ACLs.
    #[allow(clippy::too_many_arguments)]
    pub async fn update_guild_config(
        &mut self,
        guild_id: &GuildId,
        name: Option<String>,
        description: Option<String>,
        join_policy: Option<JoinPolicy>,
        history_visibility: Option<HistoryVisibility>,
        auto_failover: Option<bool>,
        roles: Option<Vec<RoleDef>>,
        default_role_permissions: Option<u32>,
        channel_allowed_roles: Option<(ChannelId, Option<Vec<RoleId>>)>,
        rename_channel: Option<(ChannelId, String)>,
    ) -> Result<GuildConfig, DaemonError> {
        let _ = self.refresh_latest_guild_config(guild_id).await;
        let pid = self
            .profiles
            .active_session()
            .ok_or(DaemonError::ProfileLocked)?
            .profile_id;
        let prev_cfg = self
            .profiles
            .storage()
            .load_latest_guild_config(pid, guild_id)
            .await?
            .ok_or_else(|| DaemonError::InvalidState("guild config not cached".into()))?;
        let node = prev_cfg.primary_node.clone();

        let mut next_draft = prev_cfg.clone();
        next_draft.updated_at = unix_now();

        if let Some(jp) = join_policy {
            next_draft.join_policy = jp;
        }
        if let Some(hv) = history_visibility {
            next_draft.history_visibility = hv;
        }
        if let Some(af) = auto_failover {
            next_draft.auto_failover = af;
            next_draft.failover_timeout_secs = if af { 60 } else { 0 };
        }
        if name.is_some() || description.is_some() {
            let mut meta = next_draft.public_meta.clone().unwrap_or(PublicListingMeta {
                name: self
                    .profiles
                    .active_session()
                    .and_then(|s| s.social_graph.guilds.get(guild_id))
                    .and_then(|g| g.local_alias.clone())
                    .unwrap_or_else(|| format!("Guild {}", &guild_id.0.to_hex()[..8])),
                description: String::new(),
                tags: Vec::new(),
            });
            if let Some(new_name) = name {
                let trimmed = new_name.trim().to_string();
                if !trimmed.is_empty() {
                    meta.name = trimmed;
                }
            }
            if let Some(new_desc) = description {
                meta.description = new_desc;
            }
            next_draft.public_meta = Some(meta);
        }
        if let Some(new_roles) = roles {
            let mut role_map = BTreeMap::new();
            for r in new_roles {
                role_map.insert(r.id, r);
            }
            // Guarantee the default role (`@everyone`) always exists so non-role restrictions work.
            if !role_map.contains_key(&next_draft.default_role_id)
                && let Some(existing_def) = prev_cfg.roles.get(&prev_cfg.default_role_id)
            {
                role_map.insert(existing_def.id, existing_def.clone());
            }
            // Clean up member references to deleted roles.
            for assigned in next_draft.member_roles.values_mut() {
                assigned.retain(|rid| role_map.contains_key(rid));
            }
            next_draft.roles = role_map;
        }
        if let Some(bits) = default_role_permissions
            && let Some(def_role) = next_draft.roles.get_mut(&next_draft.default_role_id)
        {
            def_role.permissions = RolePermissions::from_bits_truncate(bits);
        }
        if let Some((cid, allowed)) = channel_allowed_roles
            && let Some(ch) = next_draft.channels.get_mut(&cid)
        {
            ch.allowed_roles = allowed.map(|v| v.into_iter().collect());
        }
        if let Some((cid, new_ch_name)) = rename_channel
            && let Some(ch) = next_draft.channels.get_mut(&cid)
        {
            let trimmed = new_ch_name.trim().to_string();
            if !trimmed.is_empty() {
                ch.name = trimmed;
            }
        }

        let next_cfg = {
            let s = self.profiles.active_session().ok_or(DaemonError::ProfileLocked)?;
            sign_guild_config_update(&prev_cfg, next_draft, &s.identity)?
        };
        let res = self
            .node_client
            .submit_guild_config(&node, &next_cfg, None)
            .await;
        let saved = self.handle_node_result(res).await?;
        self.profiles.storage().save_guild_config(pid, &saved).await?;
        if saved.public_meta.is_some() {
            if let Some(s) = self.profiles.active_session_mut()
                && let Some(rec) = s.social_graph.guilds.get_mut(guild_id)
            {
                rec.local_alias = None;
            }
            let _ = self.profiles.save_active_social_graph(unix_now()).await;
        }
        let _ = self.events_tx.send(DaemonEvent::GuildConfigUpdated {
            guild_id: *guild_id,
            version: saved.version,
        });
        Ok(saved)
    }

    /// Assigns an existing guild role to a member by signing `GuildConfig` v+1.
    pub async fn assign_role(
        &mut self,
        guild_id: &GuildId,
        member: &RuneId,
        role_id: RoleId,
    ) -> Result<(), DaemonError> {
        let _ = self.refresh_latest_guild_config(guild_id).await;
        let pid = self
            .profiles
            .active_session()
            .ok_or(DaemonError::ProfileLocked)?
            .profile_id;
        let prev_cfg = self
            .profiles
            .storage()
            .load_latest_guild_config(pid, guild_id)
            .await?
            .ok_or_else(|| DaemonError::InvalidState("guild config not cached".into()))?;
        let node = prev_cfg.primary_node.clone();

        let mut next_draft = prev_cfg.clone();
        next_draft.updated_at = unix_now();
        next_draft
            .member_roles
            .entry(*member)
            .or_insert_with(BTreeSet::new)
            .insert(role_id);
        let next_cfg = {
            let s = self.profiles.active_session().ok_or(DaemonError::ProfileLocked)?;
            sign_guild_config_update(&prev_cfg, next_draft, &s.identity)?
        };
        let res = self
            .node_client
            .submit_guild_config(&node, &next_cfg, None)
            .await;
        let saved = self.handle_node_result(res).await?;
        self.profiles.storage().save_guild_config(pid, &saved).await?;
        let _ = self.events_tx.send(DaemonEvent::GuildConfigUpdated {
            guild_id: *guild_id,
            version: saved.version,
        });
        Ok(())
    }

    /// Replaces the full role set of a guild member (an empty list leaves only `@everyone` default permissions).
    pub async fn set_member_roles(
        &mut self,
        guild_id: &GuildId,
        member: &RuneId,
        role_ids: Vec<RoleId>,
    ) -> Result<(), DaemonError> {
        let _ = self.refresh_latest_guild_config(guild_id).await;
        let pid = self
            .profiles
            .active_session()
            .ok_or(DaemonError::ProfileLocked)?
            .profile_id;
        let prev_cfg = self
            .profiles
            .storage()
            .load_latest_guild_config(pid, guild_id)
            .await?
            .ok_or_else(|| DaemonError::InvalidState("guild config not cached".into()))?;
        let node = prev_cfg.primary_node.clone();

        let mut next_draft = prev_cfg.clone();
        next_draft.updated_at = unix_now();
        let valid_set: BTreeSet<RoleId> = role_ids
            .into_iter()
            .filter(|rid| next_draft.roles.contains_key(rid))
            .collect();
        next_draft.member_roles.insert(*member, valid_set);
        let next_cfg = {
            let s = self.profiles.active_session().ok_or(DaemonError::ProfileLocked)?;
            sign_guild_config_update(&prev_cfg, next_draft, &s.identity)?
        };
        let res = self
            .node_client
            .submit_guild_config(&node, &next_cfg, None)
            .await;
        let saved = self.handle_node_result(res).await?;
        self.profiles.storage().save_guild_config(pid, &saved).await?;
        let _ = self.events_tx.send(DaemonEvent::GuildConfigUpdated {
            guild_id: *guild_id,
            version: saved.version,
        });
        Ok(())
    }

    /// Sends a cryptographically private Whisper (`/w`) inside a Guild or Group ONLY to `recipients`.
    /// Never touches the shared guild MLS timeline — non-recipients and nodes are 100% blind!
    pub async fn send_whisper(
        &mut self,
        scope_id: String,
        channel_id: ChannelId,
        recipients: Vec<RuneId>,
        body: String,
        ttl_secs: Option<u64>,
    ) -> Result<MessageId, DaemonError> {
        if body.trim().is_empty() {
            return Err(DaemonError::InvalidState("whisper body must not be empty".into()));
        }
        let (my_id, preferred_node, chat_level) = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            let my_id = s.identity.rune_id();
            if let Some(hex_part) = scope_id.strip_prefix("guild:") {
                let pk = rune_proto::PublicKeyBytes::from_hex(hex_part)?;
                let node = s
                    .social_graph
                    .guilds
                    .get(&GuildId(pk))
                    .map(|g| g.primary_node.clone());
                (my_id, node, PrivacyLevel::Common)
            } else if let Some(hex_part) = scope_id.strip_prefix("group:") {
                let pk = rune_proto::PublicKeyBytes::from_hex(hex_part)
                    .map_err(|_| DaemonError::InvalidState("invalid group scope_id".into()))?;
                let rec = s.social_graph.groups.get(&GroupId(pk));
                (
                    my_id,
                    rec.and_then(|r| r.primary_node.clone()),
                    rec.map(|r| r.chat_level).unwrap_or(PrivacyLevel::Common),
                )
            } else {
                return Err(DaemonError::InvalidState(
                    "whispers are only supported in guild and group chats".into(),
                ));
            }
        };

        let mut unique_targets: Vec<RuneId> = Vec::new();
        for r in recipients {
            if r != my_id && !unique_targets.contains(&r) {
                unique_targets.push(r);
            }
        }
        if unique_targets.is_empty() {
            return Err(DaemonError::InvalidState(
                "select at least one whisper recipient".into(),
            ));
        }

        let now = unix_now();
        let expires_at = ttl_secs.map(|s| now.saturating_add(s as i64));
        let msg_id = MessageId::new();

        // Store locally for sender only (encrypted at rest).
        self.profiles
            .record_local_message_with_ttl(
                &scope_id,
                channel_id,
                msg_id,
                chat_level,
                chat_level,
                my_id,
                &body,
                None,
                now,
                expires_at,
            )
            .await?;

        let allow_mailbox = chat_level == PrivacyLevel::Common;
        let control = PeerChatControlKind::WhisperMessage {
            scope_id: scope_id.clone(),
            channel_id,
            msg_id,
            recipients: unique_targets.clone(),
            body: body.clone(),
            created_at: now,
            expires_at,
        };
        for target in &unique_targets {
            self.send_peer_control_or_mailbox_via(
                target,
                control.clone(),
                allow_mailbox,
                preferred_node.as_ref(),
            )
            .await;
        }
        Ok(msg_id)
    }

    /// Sends an E2EE text message to a guild channel via OpenMLS + blind `rune-node`.
    pub async fn send_guild_message(
        &mut self,
        guild_id: &GuildId,
        channel_id: ChannelId,
        body: impl Into<String>,
        reply_to: Option<MessageId>,
    ) -> Result<MessageId, DaemonError> {
        self.send_guild_message_full(
            guild_id,
            channel_id,
            body,
            reply_to,
            vec![],
            None,
            None,
            None,
            None,
        )
        .await
    }

    /// Sends a rich E2EE message to a guild channel (mentions, voice metadata, forwarding,
    /// sender-encrypted link preview, and optional TTL `ttl_secs`).
    #[allow(clippy::too_many_arguments)]
    pub async fn send_guild_message_full(
        &mut self,
        guild_id: &GuildId,
        channel_id: ChannelId,
        body: impl Into<String>,
        reply_to: Option<MessageId>,
        mentions: Vec<MentionTarget>,
        voice_meta: Option<VoiceMessageMeta>,
        forwarded_from: Option<ForwardMeta>,
        link_preview: Option<LinkPreview>,
        ttl_secs: Option<u64>,
    ) -> Result<MessageId, DaemonError> {
        let body = body.into();
        let now = unix_now();
        let expires_at = ttl_secs.map(|s| now.saturating_add(s as i64));
        let msg_id = MessageId::new();
        let payload = ChatPayload::MessageNew {
            msg_id,
            channel_id,
            privacy_level: PrivacyLevel::Common,
            reply_to,
            body: ContentPayload::inline_text(body.clone()),
            attachments: vec![],
            mentions,
            voice_meta: voice_meta.map(Box::new),
            forwarded_from: forwarded_from.map(Box::new),
            link_preview: link_preview.map(Box::new),
            expires_at,
            created_at: now,
        };
        self.send_guild_payload(guild_id, msg_id, &payload, expires_at)
            .await?;

        let sender = self
            .profiles
            .active_session()
            .ok_or(DaemonError::ProfileLocked)?
            .identity
            .rune_id();
        self.profiles
            .record_local_message_with_ttl(
                &format!("guild:{}", guild_id.0),
                channel_id,
                msg_id,
                PrivacyLevel::Common,
                PrivacyLevel::Common,
                sender,
                &body,
                None,
                now,
                expires_at,
            )
            .await?;
        Ok(msg_id)
    }

    /// Sends an E2EE file to a guild channel, checking `max_stored_blob_bytes` on the target node.
    /// Supports `LargeFileStrategy::P2POnly` (0 bytes on node), `ManualNode`, and `AutoPublicNode`!
    pub async fn send_guild_file(
        &mut self,
        guild_id: &GuildId,
        channel_id: ChannelId,
        filename: String,
        mime_type: String,
        plaintext_bytes: &[u8],
        strategy: Option<LargeFileStrategy>,
    ) -> Result<(MessageId, ExternalBlobRef), DaemonError> {
        let (my_device_id, primary_node, backup_nodes, known_nodes) = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            let membership = s
                .social_graph
                .guilds
                .get(guild_id)
                .ok_or_else(|| DaemonError::InvalidState("not a member of guild".into()))?;
            (
                s.device.device_id(),
                membership.primary_node.clone(),
                membership.backup_nodes.clone(),
                s.social_graph.known_nodes.clone(),
            )
        };

        let estimated_enc_size = (plaintext_bytes.len() as u64).saturating_add(16);
        let (max_allowed, locations) = match strategy {
            Some(LargeFileStrategy::P2POnly) => {
                (u64::MAX, vec![BlobLocation::Peer(my_device_id)])
            }
            Some(LargeFileStrategy::ManualNode(n)) => {
                let info = self.node_client.get_info(&n).await?;
                (info.max_stored_blob_bytes, vec![BlobLocation::StorageNode(n)])
            }
            Some(LargeFileStrategy::AutoPublicNode) => {
                let mut candidates = Vec::new();
                for n in known_nodes
                    .into_iter()
                    .chain(backup_nodes)
                    .chain(std::iter::once(primary_node.clone()))
                {
                    if !candidates.iter().any(|c: &NodeEndpoint| c.node_id == n.node_id) {
                        candidates.push(n);
                    }
                }
                let mut best: Option<(NodeEndpoint, u64)> = None;
                let mut highest_seen = 0u64;
                for cand in candidates {
                    if let Ok(info) = self.node_client.get_info(&cand).await {
                        highest_seen = highest_seen.max(info.max_stored_blob_bytes);
                        if info.max_stored_blob_bytes >= estimated_enc_size {
                            let replace = best
                                .as_ref()
                                .is_none_or(|(_, cap)| info.max_stored_blob_bytes > *cap);
                            if replace {
                                best = Some((cand, info.max_stored_blob_bytes));
                            }
                        }
                    }
                }
                let (chosen, cap) = best.ok_or(DaemonError::Core(
                    rune_core::CoreError::PayloadTooLarge {
                        size: estimated_enc_size,
                        max_allowed: highest_seen,
                    },
                ))?;
                (cap, vec![BlobLocation::StorageNode(chosen)])
            }
            None => {
                let info = self.node_client.get_info(&primary_node).await?;
                (
                    info.max_stored_blob_bytes,
                    vec![BlobLocation::StorageNode(primary_node.clone())],
                )
            }
        };

        let (content_payload, blob_opt) = prepare_content_payload(
            plaintext_bytes,
            DEFAULT_INLINE_THRESHOLD_BYTES,
            max_allowed,
            ExternalContentMeta {
                mime_type,
                filename: Some(filename),
                blurhash: None,
                thumbnail: None,
                locations: locations.clone(),
            },
        )?;

        let ContentPayload::ExternalRef(ext_ref) = content_payload else {
            return Err(DaemonError::InvalidState("file expected ExternalRef".into()));
        };
        let enc_blob = blob_opt.ok_or_else(|| DaemonError::InvalidState("missing blob".into()))?;

        match &locations[0] {
            BlobLocation::StorageNode(node) => {
                let up_res = {
                    let s = self.profiles.active_session().ok_or(DaemonError::ProfileLocked)?;
                    self.node_client
                        .upload_blob(node, &s.identity, guild_id, &enc_blob.blob_id, enc_blob.ciphertext, None)
                        .await
                };
                self.handle_node_result(up_res).await?;
            }
            BlobLocation::Peer(_) => {
                // Zero bytes stored on any node! Host encrypted blob directly on our iroh P2P endpoint.
                let p2p = self
                    .p2p
                    .as_ref()
                    .ok_or_else(|| DaemonError::InvalidState("P2P endpoint not running".into()))?;
                p2p.host_p2p_blob(enc_blob.blob_id, enc_blob.ciphertext)
                    .await;
            }
        }

        let now = unix_now();
        let msg_id = MessageId::new();
        let payload = ChatPayload::MessageNew {
            msg_id,
            channel_id,
            privacy_level: PrivacyLevel::Common,
            reply_to: None,
            body: ContentPayload::inline_text(""),
            attachments: vec![ContentPayload::ExternalRef(ext_ref.clone())],
            mentions: vec![],
            voice_meta: None,
            forwarded_from: None,
            link_preview: None,
            expires_at: None,
            created_at: now,
        };
        self.send_guild_payload(guild_id, msg_id, &payload, None)
            .await?;
        Ok((msg_id, *ext_ref))
    }

    /// Downloads and decrypts an `ExternalBlobRef` from either a `StorageNode` or directly via P2P!
    /// Never forwards signed `x-rune-*` auth headers to untrusted external URLs outside known/guild nodes.
    pub async fn fetch_and_decrypt_blob(
        &mut self,
        ext: &ExternalBlobRef,
        peer_owner: Option<&RuneId>,
    ) -> Result<Vec<u8>, DaemonError> {
        let trusted_nodes = self.collect_known_and_guild_nodes();
        for loc in &ext.locations {
            match loc {
                BlobLocation::StorageNode(node) => {
                    let is_trusted_node = trusted_nodes.iter().any(|known| {
                        known.node_id == node.node_id
                            && (known.api_url.is_none()
                                || known.api_url.as_deref() == node.api_url.as_deref())
                    });
                    let res = {
                        let s = self.profiles.active_session();
                        let auth_identity = if is_trusted_node {
                            s.map(|x| &x.identity)
                        } else {
                            None
                        };
                        self.node_client
                            .download_blob(node, auth_identity, &ext.blob_id, None)
                            .await
                    };
                    if let Ok(ct) = self.handle_node_result(res).await {
                        return Ok(decrypt_blob(&ext.blob_id, &ext.file_key, &ext.nonce, &ct)?);
                    }
                }
                BlobLocation::Peer(_) => {
                    if !self.hide_ip_relay_only
                        && let (Some(peer_id), Some(p2p)) = (peer_owner, self.p2p.as_ref())
                        && let Some(addr) = self.peer_addrs.get(peer_id).cloned()
                        && let Ok(PeerWireResponse::BlobData(ct)) = p2p
                            .send_request(addr, &PeerWireRequest::FetchP2pBlob { blob_id: ext.blob_id })
                            .await
                    {
                        return Ok(decrypt_blob(&ext.blob_id, &ext.file_key, &ext.nonce, &ct)?);
                    }
                }
            }
        }
        Err(DaemonError::Network("failed to fetch blob from any location".into()))
    }

    pub async fn edit_guild_message(
        &mut self,
        guild_id: &GuildId,
        channel_id: ChannelId,
        target_msg_id: MessageId,
        new_body: impl Into<String>,
    ) -> Result<(), DaemonError> {
        let new_body = new_body.into();
        let (pid, my_id) = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            (s.profile_id, s.identity.rune_id())
        };
        // Enforce strict authorship BEFORE sending an MLS edit envelope!
        if let Some(existing) = self.profiles.storage().get_message(pid, &target_msg_id).await?
            && existing.sender_pubkey != my_id
        {
            return Err(DaemonError::InvalidState(
                "cannot edit another user's message".into(),
            ));
        }
        let now = unix_now();
        let payload = ChatPayload::MessageEdit {
            target_msg_id,
            channel_id,
            new_body: ContentPayload::inline_text(new_body.clone()),
            edited_at: now,
        };
        self.send_guild_payload(guild_id, MessageId::new(), &payload, None)
            .await?;

        let _ = self
            .profiles
            .edit_local_message(
                &format!("guild:{}", guild_id.0),
                channel_id,
                target_msg_id,
                my_id,
                &new_body,
                now,
            )
            .await?;
        Ok(())
    }

    pub async fn delete_guild_message(
        &mut self,
        guild_id: &GuildId,
        channel_id: ChannelId,
        target_msg_id: MessageId,
    ) -> Result<(), DaemonError> {
        let now = unix_now();
        let payload = ChatPayload::MessageDelete {
            target_msg_id,
            channel_id,
            deleted_at: now,
        };
        self.send_guild_payload(guild_id, MessageId::new(), &payload, None)
            .await?;

        let (node, del) = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            let node = s
                .social_graph
                .guilds
                .get(guild_id)
                .ok_or_else(|| DaemonError::InvalidState("not in guild".into()))?
                .primary_node
                .clone();
            let del = sign_envelope_delete(&s.identity, *guild_id, target_msg_id, now)?;
            (node, del)
        };
        let res = self.node_client.delete_envelope(&node, &del).await;
        self.handle_node_result(res).await?;

        let _ = self
            .profiles
            .mark_local_message_deleted(&format!("guild:{}", guild_id.0), channel_id, target_msg_id)
            .await?;
        Ok(())
    }

    async fn send_guild_payload(
        &mut self,
        guild_id: &GuildId,
        envelope_msg_id: MessageId,
        payload: &ChatPayload,
        expires_at: Option<i64>,
    ) -> Result<Envelope, DaemonError> {
        let mls = self.mls.as_ref().ok_or(DaemonError::ProfileLocked)?;
        let group = self
            .mls_groups
            .get_mut(guild_id)
            .ok_or_else(|| DaemonError::InvalidState("MLS group not loaded".into()))?;
        let ct = mls.encrypt_payload(group, payload)?;
        let epoch = group.epoch().as_u64();

        let (pid, primary_node, backup_nodes, env) = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            let rec = s
                .social_graph
                .guilds
                .get(guild_id)
                .ok_or_else(|| DaemonError::InvalidState("not in guild".into()))?;
            let env = Envelope {
                guild_id: *guild_id,
                seq: 0,
                msg_id: envelope_msg_id,
                prev_hash: Hash32::ZERO,
                sender_pubkey: s.identity.rune_id(),
                mls_epoch: epoch,
                kind: EnvelopeKind::MlsApplication,
                ciphertext: ct,
                created_at: unix_now(),
                expires_at,
            };
            (
                s.profile_id,
                rec.primary_node.clone(),
                rec.backup_nodes.clone(),
                env,
            )
        };
        let mut res = {
            let s = self.profiles.active_session().ok_or(DaemonError::ProfileLocked)?;
            self.node_client
                .submit_envelope(&primary_node, &s.identity, &env)
                .await
        };
        if matches!(res, Err(DaemonError::Network(_))) {
            for backup in &backup_nodes {
                let attempt = {
                    let s = self.profiles.active_session().ok_or(DaemonError::ProfileLocked)?;
                    self.node_client
                        .submit_envelope(backup, &s.identity, &env)
                        .await
                };
                if attempt.is_ok() {
                    res = attempt;
                    break;
                }
            }
        }
        let saved = self.handle_node_result(res).await?;
        self.profiles.storage().cache_envelope(pid, &saved).await?;
        self.persist_mls_state().await?;
        Ok(saved)
    }

    /// Fetches the latest `GuildConfig` from `primary_node` (or `backup_nodes`), verifying every
    /// intermediate version transition via `/v1/guilds/{id}/config/history` when catching up across
    /// multiple admin edits (prevents `expected version N+1, got M` errors!), and emits `GuildConfigUpdated`.
    async fn refresh_latest_guild_config(
        &mut self,
        guild_id: &GuildId,
    ) -> Result<(GuildConfig, NodeEndpoint, bool), DaemonError> {
        let (pid, mut node, fallback_nodes) = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            let rec = s
                .social_graph
                .guilds
                .get(guild_id)
                .ok_or_else(|| DaemonError::InvalidState("not in guild".into()))?;
            let mut fallbacks = rec.backup_nodes.clone();
            for kn in &s.social_graph.known_nodes {
                if kn.node_id != rec.primary_node.node_id
                    && !is_loopback_node(kn)
                    && !fallbacks.iter().any(|b| b.node_id == kn.node_id)
                {
                    fallbacks.push(kn.clone());
                }
            }
            (s.profile_id, rec.primary_node.clone(), fallbacks)
        };

        let mut cfg_res = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            self.node_client
                .get_guild_config(&node, guild_id, Some(&s.identity), None)
                .await
        };
        if matches!(cfg_res, Err(DaemonError::Network(_))) {
            for backup in &fallback_nodes {
                let probe = {
                    let s = self
                        .profiles
                        .active_session()
                        .ok_or(DaemonError::ProfileLocked)?;
                    self.node_client
                        .get_guild_config(backup, guild_id, Some(&s.identity), None)
                        .await
                };
                if probe.is_ok() {
                    node = backup.clone();
                    cfg_res = probe;
                    break;
                }
            }
        }
        let latest_cfg = self.handle_node_result(cfg_res).await?;
        if latest_cfg.guild_id != *guild_id {
            return Err(DaemonError::InvalidState(
                "node returned GuildConfig for mismatched guild_id".into(),
            ));
        }

        let changed;
        if let Some(prev_cfg) = self
            .profiles
            .storage()
            .load_latest_guild_config(pid, guild_id)
            .await?
        {
            if latest_cfg.version > prev_cfg.version {
                if latest_cfg.version == prev_cfg.version + 1 {
                    verify_guild_config_transition(&prev_cfg, &latest_cfg)?;
                    self.profiles
                        .storage()
                        .save_guild_config(pid, &latest_cfg)
                        .await?;
                } else {
                    // Multi-version catchup (e.g. v6 -> v12): fetch & verify EVERY intermediate transition!
                    let hist_res = {
                        let s = self
                            .profiles
                            .active_session()
                            .ok_or(DaemonError::ProfileLocked)?;
                        self.node_client
                            .get_guild_config_history(
                                &node,
                                guild_id,
                                prev_cfg.version,
                                Some(&s.identity),
                                None,
                            )
                            .await
                    };
                    let mut cur = prev_cfg.clone();
                    let mut verified_chain = false;
                    if let Ok(steps) = hist_res
                        && !steps.is_empty()
                    {
                        verified_chain = true;
                        for step in steps {
                            if step.version <= cur.version {
                                continue;
                            }
                            if verify_guild_config_transition(&cur, &step).is_err() {
                                verified_chain = false;
                                break;
                            }
                            self.profiles.storage().save_guild_config(pid, &step).await?;
                            cur = step;
                        }
                    }
                    if !verified_chain || cur.version < latest_cfg.version {
                        // Fallback for older nodes that do not expose `/config/history`:
                        // verify signature directly against a known authorized admin/owner in `cur`.
                        if latest_cfg.version <= cur.version {
                            return Ok((cur, node, false));
                        }
                        if latest_cfg.banned.contains(&latest_cfg.owner_pubkey) {
                            return Err(DaemonError::Core(
                                rune_core::CoreError::GuildConfigInvalid(
                                    "guild owner cannot be in banned list".into(),
                                ),
                            ));
                        }
                        let signer_ok = latest_cfg.signed_by == cur.owner_pubkey
                            || cur.has_permission(
                                &latest_cfg.signed_by,
                                RolePermissions::MANAGE_CONFIG,
                            )
                            || latest_cfg.signed_by == latest_cfg.owner_pubkey
                                && latest_cfg.owner_pubkey == cur.owner_pubkey;
                        if !signer_ok {
                            return Err(DaemonError::Core(
                                rune_core::CoreError::PermissionDenied(
                                    "GuildConfig jump signer lacks MANAGE_CONFIG".into(),
                                ),
                            ));
                        }
                        let sb = latest_cfg.canonical_signing_bytes()?;
                        rune_core::keys::verify_ed25519(
                            &latest_cfg.signed_by.0,
                            &sb,
                            &latest_cfg.signature,
                        )?;
                        self.profiles
                            .storage()
                            .save_guild_config(pid, &latest_cfg)
                            .await?;
                    }
                }
                changed = true;
                let _ = self.events_tx.send(DaemonEvent::GuildConfigUpdated {
                    guild_id: *guild_id,
                    version: latest_cfg.version,
                });
            } else {
                return Ok((prev_cfg, node, false));
            }
        } else {
            verify_guild_config_chain_or_genesis(&latest_cfg)?;
            self.profiles
                .storage()
                .save_guild_config(pid, &latest_cfg)
                .await?;
            changed = true;
            let _ = self.events_tx.send(DaemonEvent::GuildConfigUpdated {
                guild_id: *guild_id,
                version: latest_cfg.version,
            });
        }
        Ok((latest_cfg, node, changed))
    }

    /// Pulls new envelopes from `primary_node`, follows seamless guild migrations automatically,
    /// processes MLS Commits & Application messages, verifies edit/delete permissions, and updates SQLite.
    pub async fn sync_guild(
        &mut self,
        guild_id: &GuildId,
        after_seq: u64,
    ) -> Result<Vec<ChatPayload>, DaemonError> {
        let (pid, my_id) = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            if !s.social_graph.guilds.contains_key(guild_id) {
                return Err(DaemonError::InvalidState("not in guild".into()));
            }
            (s.profile_id, s.identity.rune_id())
        };

        let now = unix_now();
        let _ = self.profiles.storage().purge_expired_messages(pid, now).await?;
        let (latest_cfg, mut node, _cfg_changed) = self.refresh_latest_guild_config(guild_id).await?;

        // Best-effort publish own profile card + PARALLEL member profile card hydration (never stalls sync!).
        let my_last_pub = self.profile_fetch_ts.get(&my_id).copied().unwrap_or(0);
        if now.saturating_sub(my_last_pub) > 300 {
            self.profile_fetch_ts.insert(my_id, now);
            let my_card = self
                .profiles
                .storage()
                .load_user_profile(pid, &my_id)
                .await
                .ok()
                .flatten();
            let card_to_pub = match my_card {
                Some(c) => Some(c),
                None => self.profiles.active_session().and_then(|s| {
                    sign_user_profile_card(
                        &s.identity,
                        1,
                        s.display_name.clone(),
                        s.social_graph.bio.clone(),
                        s.social_graph.avatar_ref.clone(),
                        vec![s.device_cert.clone()],
                        vec![],
                        now,
                    )
                    .ok()
                }),
            };
            if let Some(c) = card_to_pub {
                let _ = self.profiles.storage().save_user_profile(pid, &c).await;
                let _ = tokio::time::timeout(
                    Duration::from_millis(1200),
                    self.node_client.put_user_profile(&node, &c, None),
                )
                .await;
            }
        }
        let mut members_to_fetch = Vec::new();
        for member in latest_cfg.member_roles.keys() {
            if *member == my_id || members_to_fetch.len() >= 8 {
                continue;
            }
            let last_ts = self.profile_fetch_ts.get(member).copied().unwrap_or(0);
            if now.saturating_sub(last_ts) > 90 {
                self.profile_fetch_ts.insert(*member, now);
                members_to_fetch.push(*member);
            }
        }
        if !members_to_fetch.is_empty() {
            let client = self.node_client.clone();
            let node_clone = node.clone();
            let id_bytes = self
                .profiles
                .active_session()
                .map(|s| s.identity.to_secret_bytes());
            let futs = members_to_fetch.into_iter().map(|member| {
                let c = client.clone();
                let n = node_clone.clone();
                let id_opt = id_bytes.map(IdentityKeyPair::from_secret_bytes);
                async move {
                    let res = tokio::time::timeout(
                        Duration::from_millis(1200),
                        c.get_user_profile(&n, &member, id_opt.as_ref(), None),
                    )
                    .await;
                    (member, res)
                }
            });
            for (_member, outcome) in join_all(futs).await {
                if let Ok(Ok(Some(card))) = outcome
                    && verify_user_profile_card(&card).is_ok()
                {
                    let _ = self.profiles.storage().save_user_profile(pid, &card).await;
                    let _ = self.events_tx.send(DaemonEvent::ProfileUpdated { card });
                }
            }
        }

        // Seamless node migration follow: if signed GuildConfig switched `primary_node`, follow it!
        let mut switched_node = false;
        if latest_cfg.primary_node.node_id != node.node_id {
            node = latest_cfg.primary_node.clone();
            switched_node = true;
            {
                let s = self
                    .profiles
                    .active_session_mut()
                    .ok_or(DaemonError::ProfileLocked)?;
                if let Some(rec) = s.social_graph.guilds.get_mut(guild_id) {
                    rec.primary_node = latest_cfg.primary_node.clone();
                    rec.backup_nodes = latest_cfg.backup_nodes.clone();
                }
            }
            self.profiles.save_active_social_graph(unix_now()).await?;
        }

        // Scope sync cursor by `(guild_id, node_id)` so migrating to a fresh node syncs cleanly from seq 0!
        let cursor_key = format!("guild:{}:{}", guild_id.0, node.node_id.0);
        let stored_cursor = self
            .profiles
            .storage()
            .get_sync_cursor(pid, &cursor_key)
            .await?;
        let effective_after = if switched_node {
            stored_cursor
        } else {
            after_seq.max(stored_cursor)
        };

        let env_res = {
            let s = self.profiles.active_session().ok_or(DaemonError::ProfileLocked)?;
            self.node_client
                .fetch_envelopes(&node, &s.identity, guild_id, effective_after, 200)
                .await
        };
        let envelopes = self.handle_node_result(env_res).await?;

        let mut received = Vec::new();
        let scope_id = format!("guild:{}", guild_id.0);
        let mut prev_verified: Option<(u64, Hash32)> = None;
        let mut last_seen_seq = stored_cursor;

        for env in envelopes {
            if env.guild_id != *guild_id {
                return Err(DaemonError::InvalidState(
                    "node returned envelope belonging to another guild".into(),
                ));
            }
            if env.seq <= last_seen_seq {
                return Err(DaemonError::InvalidState(format!(
                    "non-monotonic envelope seq {} (last {})",
                    env.seq, last_seen_seq
                )));
            }
            if let Some((prev_seq, prev_hash)) = prev_verified
                && env.seq == prev_seq.saturating_add(1)
                && env.prev_hash != prev_hash
            {
                return Err(DaemonError::InvalidState(format!(
                    "envelope hash-chain mismatch at seq {}",
                    env.seq
                )));
            }
            prev_verified = if env.kind == EnvelopeKind::Tombstone {
                None
            } else {
                Some((env.seq, env.envelope_hash()?))
            };

            let already_processed = self
                .profiles
                .storage()
                .has_cached_envelope_msg_id(pid, guild_id, &env.msg_id)
                .await?
                || self
                    .profiles
                    .storage()
                    .get_message(pid, &env.msg_id)
                    .await?
                    .is_some();

            self.profiles.storage().cache_envelope(pid, &env).await?;
            last_seen_seq = env.seq;
            if already_processed {
                continue;
            }
            if env.kind == EnvelopeKind::Tombstone || env.ciphertext.is_empty() {
                continue;
            }
            if env.kind == EnvelopeKind::MlsCommit {
                let current_epoch = self
                    .mls_groups
                    .get(guild_id)
                    .map(|g| g.epoch().as_u64())
                    .unwrap_or(0);
                if env.mls_epoch <= current_epoch {
                    continue;
                }
            } else if env.sender_pubkey == my_id {
                continue;
            }
            let event = {
                let mls = self.mls.as_ref().ok_or(DaemonError::ProfileLocked)?;
                let group = self
                    .mls_groups
                    .get_mut(guild_id)
                    .ok_or_else(|| DaemonError::InvalidState("MLS group missing".into()))?;
                match mls.process_incoming(group, &env.ciphertext) {
                    Ok(ev) => ev,
                    Err(err) => {
                        // Never permanently wedge guild sync on a single stale-epoch or
                        // undecryptable envelope — skip it and advance sync_cursor past it!
                        tracing::warn!(
                            guild_id = %guild_id.0,
                            seq = env.seq,
                            mls_epoch = env.mls_epoch,
                            error = %err,
                            "skipping undecryptable guild MLS envelope"
                        );
                        continue;
                    }
                }
            };

            if let ProcessedMlsEvent::Application { sender, payload } = event {
                let payload = *payload;
                let is_blocked = self
                    .profiles
                    .active_session()
                    .is_some_and(|s| s.social_graph.blocked_users.contains(&sender.rune_id));
                if latest_cfg.is_banned(&sender.rune_id) || is_blocked {
                    continue;
                }
                match &payload {
                    ChatPayload::MessageNew {
                        msg_id,
                        channel_id,
                        body,
                        expires_at,
                        created_at,
                        ..
                    } => {
                        if expires_at.is_some_and(|exp| exp <= unix_now()) {
                            continue;
                        }
                        let text = body.as_inline_str().unwrap_or("");
                        self.profiles
                            .record_local_message_with_ttl(
                                &scope_id,
                                *channel_id,
                                *msg_id,
                                PrivacyLevel::Common,
                                PrivacyLevel::Common,
                                sender.rune_id,
                                text,
                                None,
                                *created_at,
                                *expires_at,
                            )
                            .await?;
                        let _ = self.events_tx.send(DaemonEvent::MessageReceived {
                            scope_id: scope_id.clone(),
                            channel_id: *channel_id,
                            msg_id: *msg_id,
                            sender: sender.rune_id,
                            privacy_level: PrivacyLevel::Common,
                            body: text.to_string(),
                            created_at: *created_at,
                            expires_at: *expires_at,
                            receipt_status: None,
                        });
                    }
                    ChatPayload::MessageEdit {
                        target_msg_id,
                        channel_id,
                        new_body,
                        edited_at,
                    } => {
                        // Strict authorship check: only the original author can edit their message!
                        let new_text = new_body.as_inline_str().unwrap_or("");
                        let updated = self
                            .profiles
                            .edit_local_message(
                                &scope_id,
                                *channel_id,
                                *target_msg_id,
                                sender.rune_id,
                                new_text,
                                *edited_at,
                            )
                            .await?;
                        if updated {
                            let _ = self.events_tx.send(DaemonEvent::MessageEdited {
                                scope_id: scope_id.clone(),
                                channel_id: *channel_id,
                                msg_id: *target_msg_id,
                                new_body: new_text.to_string(),
                                edited_at: *edited_at,
                            });
                        }
                    }
                    ChatPayload::MessageDelete {
                        target_msg_id,
                        channel_id,
                        ..
                    } => {
                        // O(1) single-row lookup instead of decrypting the ENTIRE channel history!
                        let is_author = self
                            .profiles
                            .storage()
                            .get_message(pid, target_msg_id)
                            .await
                            .ok()
                            .flatten()
                            .is_some_and(|m| {
                                m.scope_id == scope_id
                                    && m.channel_id == *channel_id
                                    && m.sender_pubkey == sender.rune_id
                            });
                        let is_mod =
                            latest_cfg.has_permission(&sender.rune_id, RolePermissions::DELETE_ANY);
                        if is_author || is_mod {
                            let _ = self
                                .profiles
                                .mark_local_message_deleted(&scope_id, *channel_id, *target_msg_id)
                                .await?;
                            let _ = self.events_tx.send(DaemonEvent::MessageDeleted {
                                scope_id: scope_id.clone(),
                                channel_id: *channel_id,
                                msg_id: *target_msg_id,
                                deleted_by: sender.rune_id,
                            });
                        }
                    }
                    ChatPayload::DeliveryReceipt {
                        msg_id: target_msg_id,
                        status,
                        at,
                    } => {
                        let _ = self
                            .profiles
                            .storage()
                            .upsert_receipt(
                                pid,
                                &StoredReceipt {
                                    scope_id: scope_id.clone(),
                                    msg_id: *target_msg_id,
                                    by_pubkey: sender.rune_id,
                                    status: *status,
                                    updated_at: *at,
                                },
                            )
                            .await;
                        let _ = self.events_tx.send(DaemonEvent::ReceiptUpdated {
                            scope_id: scope_id.clone(),
                            msg_id: *target_msg_id,
                            by: sender.rune_id,
                            status: *status,
                            at: *at,
                        });
                    }
                    ChatPayload::BurnSession { .. } => {}
                }
                received.push(payload);
            }
        }

        if last_seen_seq > stored_cursor {
            self.profiles
                .storage()
                .set_sync_cursor(pid, &cursor_key, last_seen_seq)
                .await?;
            self.persist_mls_state().await?;
        }

        Ok(received)
    }

    // -------------------------------------------------------------------------
    // 4-Tier Direct Messages (`Common`, `Shadow`, `Secret`, `SuperSecret`),
    // Forwarding, Receipts, Local Search, & P2P / Mailbox Event Processing
    // -------------------------------------------------------------------------

    /// Helper computing the local storage scope for a DM (`dm:{peer}` or `dm:{peer}:{chat_id}`).
    pub fn dm_scope_id(peer: &RuneId, chat_id: Option<ChatId>) -> String {
        match chat_id {
            Some(cid) => format!("dm:{}:{}", peer.0, cid.0),
            None => format!("dm:{}", peer.0),
        }
    }

    /// Sends a DM enforcing `msg_level >= chat_level`:
    /// - `Common`: encrypted to friend's X25519 key & delivered to friend's Mailbox on `rune-node`.
    /// - `Shadow` / `Secret`: NEVER hits any node; sent directly via `iroh` P2P (or queued in Forward-Encrypted Outbox if offline).
    /// - `SuperSecret`: NEVER hits any node or disk; fails with `PeerOffline` if friend is not reachable over `iroh`.
    pub async fn send_direct_message(
        &mut self,
        peer: &RuneId,
        channel_id: ChannelId,
        privacy_level: PrivacyLevel,
        body: impl Into<String>,
    ) -> Result<MessageId, DaemonError> {
        self.send_direct_message_full(
            peer,
            None,
            channel_id,
            privacy_level,
            body,
            None,
            None,
            None,
            None,
            None,
        )
        .await
    }

    /// Collects all active non-revoked device X25519 keys for `peer` (newest first),
    /// refreshing from remote nodes if none are cached locally yet.
    async fn resolve_peer_x25519_keys(
        &mut self,
        peer: &RuneId,
        preferred_node: Option<&NodeEndpoint>,
    ) -> Result<Vec<rune_proto::X25519PublicKeyBytes>, DaemonError> {
        let (pid, friend_key, candidates) = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            let fk = s.social_graph.friends.get(peer).and_then(|f| f.x25519_pubkey);
            let cands = resolve_peer_mailbox_candidates(&s.social_graph, peer, preferred_node);
            (s.profile_id, fk, cands)
        };
        let mut keys: Vec<rune_proto::X25519PublicKeyBytes> = Vec::new();
        let load_card_keys = |card: &UserProfileCard, out: &mut Vec<rune_proto::X25519PublicKeyBytes>| {
            let revoked: std::collections::HashSet<_> =
                card.revoked_devices.iter().map(|r| r.device_pubkey).collect();
            let mut active_devs: Vec<_> = card
                .devices
                .iter()
                .filter(|d| !revoked.contains(&d.device_pubkey))
                .collect();
            active_devs.sort_by_key(|a| std::cmp::Reverse(a.issued_at));
            for dev in active_devs {
                if !out.contains(&dev.device_x25519_pubkey) {
                    out.push(dev.device_x25519_pubkey);
                }
            }
        };
        if let Ok(Some(card)) = self.profiles.storage().load_user_profile(pid, peer).await {
            load_card_keys(&card, &mut keys);
        }
        if let Some(fk) = friend_key
            && !keys.contains(&fk)
        {
            keys.push(fk);
        }
        if keys.is_empty() {
            for cand in candidates.iter().take(2) {
                if let Ok(Ok(Some(card))) = tokio::time::timeout(
                    Duration::from_secs(2),
                    self.fetch_user_profile(cand, peer),
                )
                .await
                {
                    load_card_keys(&card, &mut keys);
                    if !keys.is_empty() {
                        break;
                    }
                }
            }
        }
        if keys.is_empty() {
            return Err(DaemonError::InvalidState(
                "friend missing X25519 pubkey".into(),
            ));
        }
        Ok(keys)
    }

    /// Sends a rich DM to a specific sub-chat (`chat_id`) or default friend DM with optional
    /// voice metadata, forwarding provenance, sender-encrypted link preview, and TTL `ttl_secs`.
    #[allow(clippy::too_many_arguments)]
    pub async fn send_direct_message_full(
        &mut self,
        peer: &RuneId,
        chat_id: Option<ChatId>,
        channel_id: ChannelId,
        privacy_level: PrivacyLevel,
        body: impl Into<String>,
        _reply_to: Option<MessageId>,
        voice_meta: Option<VoiceMessageMeta>,
        forwarded_from: Option<ForwardMeta>,
        link_preview: Option<LinkPreview>,
        ttl_secs: Option<u64>,
    ) -> Result<MessageId, DaemonError> {
        let body = body.into();
        let now = unix_now();
        let expires_at = ttl_secs.map(|s| now.saturating_add(s as i64));
        let msg_id = MessageId::new();
        let scope_id = Self::dm_scope_id(peer, chat_id);

        let mut registered_missing_chat = false;
        let (my_id, my_dev_id, chat_level, friend_node) = {
            let s = self
                .profiles
                .active_session_mut()
                .ok_or(DaemonError::ProfileLocked)?;
            if s.social_graph.blocked_users.contains(peer) {
                return Err(DaemonError::InvalidState("recipient is blocked".into()));
            }
            let friend = s
                .social_graph
                .friends
                .get(peer)
                .ok_or_else(|| DaemonError::InvalidState("recipient is not in friends list".into()))?;
            let friend_default_level = friend.chat_level;
            let node = resolve_peer_mailbox_node(&s.social_graph, peer, None);
            let resolved_level = if let Some(cid) = chat_id {
                if self
                    .ephemeral_super_secret_chats
                    .get(&cid)
                    .is_some_and(|rec| rec.peer == *peer)
                {
                    PrivacyLevel::SuperSecret
                } else if let Some(rec) = s.social_graph.dm_chats.get(&cid) {
                    if rec.peer != *peer {
                        return Err(DaemonError::InvalidState(
                            "chat_id does not belong to recipient".into(),
                        ));
                    }
                    rec.chat_level
                } else if privacy_level != PrivacyLevel::SuperSecret {
                    // Self-heal race where UI references a valid friend's DM chat_id before hydrate settled.
                    let create_ts = s
                        .social_graph
                        .deleted_dm_chats
                        .get(&cid)
                        .map(|&dt| now.max(dt.saturating_add(1)))
                        .unwrap_or(now);
                    s.social_graph.dm_chats.insert(
                        cid,
                        DmChatRecord {
                            chat_id: cid,
                            peer: *peer,
                            chat_level: privacy_level,
                            title: None,
                            local_alias: None,
                            pinned: false,
                            sort_order: 0,
                            created_at: create_ts,
                        },
                    );
                    registered_missing_chat = true;
                    privacy_level
                } else {
                    return Err(DaemonError::InvalidState("DM chat_id not found".into()));
                }
            } else {
                friend_default_level
            };
            (
                s.identity.rune_id(),
                s.device.device_id(),
                resolved_level,
                node,
            )
        };
        if registered_missing_chat {
            let _ = self.profiles.save_active_social_graph(now).await;
        }

        validate_message_level(chat_level, privacy_level)?;
        let peer_x25519_keys = self
            .resolve_peer_x25519_keys(peer, friend_node.as_ref())
            .await?;

        match privacy_level {
            PrivacyLevel::Common => {
                let wire_payload = MailboxWirePayload::CommonDm {
                    msg_id,
                    chat_id,
                    body: body.clone(),
                    voice_meta,
                    forwarded_from,
                    link_preview,
                    expires_at,
                    created_at: now,
                };
                let raw = postcard::to_allocvec(&wire_payload)
                    .map_err(|e| DaemonError::Proto(rune_proto::ProtoError::Serialization(e.to_string())))?;

                let mut delivered_any = false;
                let mut last_err: Option<DaemonError> = None;
                for (idx, x25519) in peer_x25519_keys.iter().take(6).enumerate() {
                    let sealed = seal_for_peer(x25519, &raw, AAD_COMMON_MAILBOX_DM)?;
                    let sealed_bytes = postcard::to_allocvec(&sealed)
                        .map_err(|e| DaemonError::Proto(rune_proto::ProtoError::Serialization(e.to_string())))?;
                    // Outer mailbox table has UNIQUE(recipient, msg_id); use `msg_id` for primary device
                    // and fresh outer UUIDs for additional linked devices while preserving inner `msg_id`.
                    let outer_id = if idx == 0 { msg_id } else { MessageId::new() };
                    match self
                        .push_mailbox_replicated(peer, outer_id, sealed_bytes, friend_node.as_ref())
                        .await
                    {
                        Ok(_) => delivered_any = true,
                        Err(e) => last_err = Some(e),
                    }
                }
                if !delivered_any {
                    return Err(last_err.unwrap_or_else(|| {
                        DaemonError::Network("failed to deliver DM to any mailbox node".into())
                    }));
                }

                self.profiles
                    .record_local_message_with_ttl(
                        &scope_id,
                        channel_id,
                        msg_id,
                        chat_level,
                        PrivacyLevel::Common,
                        my_id,
                        &body,
                        None,
                        now,
                        expires_at,
                    )
                    .await?;
                Ok(msg_id)
            }
            PrivacyLevel::Shadow | PrivacyLevel::Secret => {
                // Record locally first (verifies SecretLayerKey is unlocked for `Secret`!).
                self.profiles
                    .record_local_message_with_ttl(
                        &scope_id,
                        channel_id,
                        msg_id,
                        chat_level,
                        privacy_level,
                        my_id,
                        &body,
                        None,
                        now,
                        expires_at,
                    )
                    .await?;

                let wire_body = DirectMessageWireBody {
                    body: body.clone(),
                    chat_id,
                    voice_meta,
                    forwarded_from,
                    link_preview,
                    expires_at,
                };
                let wire_raw = postcard::to_allocvec(&wire_body)
                    .map_err(|e| DaemonError::Proto(rune_proto::ProtoError::Serialization(e.to_string())))?;

                let mut delivered = false;
                for x25519 in peer_x25519_keys.iter().take(6) {
                    let packet = seal_for_peer(x25519, &wire_raw, AAD_SEALED_OUTBOX)?;
                    let sig = {
                        let s = self.profiles.active_session().ok_or(DaemonError::ProfileLocked)?;
                        sign_peer_dm(&s.identity, &msg_id, peer, privacy_level, &packet, now)?
                    };
                    let wire_req = PeerWireRequest::DirectMessage {
                        msg_id,
                        sender_rune_id: my_id,
                        sender_device_id: my_dev_id,
                        recipient_rune_id: *peer,
                        privacy_level,
                        packet,
                        timestamp: now,
                        signature: sig,
                    };
                    if self
                        .send_peer_wire_request_direct_or_relay(
                            peer,
                            &wire_req,
                            true,
                            friend_node.as_ref(),
                        )
                        .await
                        .is_ok()
                    {
                        delivered = true;
                    }
                }

                if !delivered {
                    // Peer offline -> queue in Forward-Encrypted local Outbox (NEVER stored on any node!).
                    self.profiles
                        .enqueue_offline_message(
                            msg_id,
                            &scope_id,
                            chat_level,
                            privacy_level,
                            Some((*peer, peer_x25519_keys[0])),
                            &wire_raw,
                            None,
                            now,
                        )
                        .await?;
                }
                Ok(msg_id)
            }
            PrivacyLevel::SuperSecret => {
                // Must NEVER touch any node SQLite or client disk; peer MUST be live online right now!
                let wire_body = DirectMessageWireBody {
                    body: body.clone(),
                    chat_id,
                    voice_meta,
                    forwarded_from,
                    link_preview,
                    expires_at,
                };
                let wire_raw = postcard::to_allocvec(&wire_body)
                    .map_err(|e| DaemonError::Proto(rune_proto::ProtoError::Serialization(e.to_string())))?;
                let mut delivered = false;
                let mut last_err = None;
                for x25519 in peer_x25519_keys.iter().take(6) {
                    let packet = seal_for_peer(x25519, &wire_raw, AAD_SEALED_OUTBOX)?;
                    let sig = {
                        let s = self.profiles.active_session().ok_or(DaemonError::ProfileLocked)?;
                        sign_peer_dm(&s.identity, &msg_id, peer, PrivacyLevel::SuperSecret, &packet, now)?
                    };
                    let wire_req = PeerWireRequest::DirectMessage {
                        msg_id,
                        sender_rune_id: my_id,
                        sender_device_id: my_dev_id,
                        recipient_rune_id: *peer,
                        privacy_level: PrivacyLevel::SuperSecret,
                        packet,
                        timestamp: now,
                        signature: sig,
                    };
                    match self
                        .send_peer_wire_request_direct_or_relay(
                            peer,
                            &wire_req,
                            true,
                            friend_node.as_ref(),
                        )
                        .await
                    {
                        Ok(()) => delivered = true,
                        Err(e) => last_err = Some(e),
                    }
                }
                if !delivered {
                    return Err(last_err.unwrap_or(DaemonError::PeerOffline));
                }

                // Store ONLY in RAM buffer!
                self.profiles
                    .record_local_message_with_ttl(
                        &scope_id,
                        channel_id,
                        msg_id,
                        chat_level,
                        PrivacyLevel::SuperSecret,
                        my_id,
                        &body,
                        Some(*peer),
                        now,
                        None,
                    )
                    .await?;
                Ok(msg_id)
            }
        }
    }

    /// Physically wipes expired local TTL messages from `messages` & `secret_messages`.
    pub async fn purge_expired_local_messages(&self, now: i64) -> Result<u64, DaemonError> {
        self.profiles.purge_expired_local_messages(now).await
    }

    /// Local full-text search across DEK-decrypted `Common`/`Shadow` messages in RAM (0 plaintext on disk!)
    /// and optionally `Secret` messages (ONLY when `include_secret == true` and `secret_key` is unlocked).
    pub async fn search_messages(
        &self,
        query: &str,
        include_secret: bool,
        limit: u32,
    ) -> Result<Vec<SearchHit>, DaemonError> {
        let hits = self
            .profiles
            .search_local_messages(query, include_secret, limit, unix_now())
            .await?;
        let _ = self.events_tx.send(DaemonEvent::SearchResults {
            hits: hits.clone(),
        });
        Ok(hits)
    }

    /// Marks a message as read locally and notifies `peer` via `DeliveryReceipt::Read`
    /// ONLY if `social_graph.privacy_settings.send_read_receipts == true`.
    pub async fn mark_message_read(
        &mut self,
        scope_id: String,
        peer: Option<RuneId>,
        msg_id: MessageId,
    ) -> Result<(), DaemonError> {
        let now = unix_now();
        let (pid, my_id, send_read) = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            (
                s.profile_id,
                s.identity.rune_id(),
                s.social_graph.privacy_settings.send_read_receipts,
            )
        };
        self.profiles
            .storage()
            .upsert_receipt(
                pid,
                &StoredReceipt {
                    scope_id: scope_id.clone(),
                    msg_id,
                    by_pubkey: my_id,
                    status: ReceiptStatus::Read,
                    updated_at: now,
                },
            )
            .await?;

        if send_read && let Some(p) = peer {
            let is_common_chat = self.profiles.active_session().is_none_or(|s| {
                if let Some(rest) = scope_id.strip_prefix("dm:")
                    && let Some((_, cid_str)) = rest.split_once(':')
                    && let Ok(cid_uuid) = Uuid::parse_str(cid_str)
                {
                    let cid = ChatId(cid_uuid);
                    if self.ephemeral_super_secret_chats.contains_key(&cid) {
                        return false;
                    }
                    return s
                        .social_graph
                        .dm_chats
                        .get(&cid)
                        .is_none_or(|c| c.chat_level == PrivacyLevel::Common);
                }
                true
            });
            self.send_peer_control_or_mailbox(
                &p,
                PeerChatControlKind::DeliveryReceipt {
                    scope_id: scope_id.clone(),
                    msg_id,
                    status: ReceiptStatus::Read,
                    at: now,
                },
                is_common_chat,
            )
            .await;
        }
        let _ = self.events_tx.send(DaemonEvent::ReceiptUpdated {
            scope_id,
            msg_id,
            by: my_id,
            status: ReceiptStatus::Read,
            at: now,
        });
        Ok(())
    }

    /// Forwards a `Common` or `Shadow` message to another DM or guild channel.
    /// Forwarding from `Secret` or `SuperSecret` is STRICTLY FORBIDDEN (`PrivacyLevelViolation`)!
    #[allow(clippy::too_many_arguments)]
    pub async fn forward_message(
        &mut self,
        source_scope_id: &str,
        source_msg_id: MessageId,
        target_peer: Option<RuneId>,
        target_chat_id: Option<ChatId>,
        target_guild_id: Option<GuildId>,
        target_channel_id: Option<ChannelId>,
        hide_original_sender: bool,
    ) -> Result<(MessageId, ForwardMeta), DaemonError> {
        // Check if source scope refers to an active ephemeral SuperSecret chat -> strictly forbidden!
        if let Some(rest) = source_scope_id.strip_prefix("dm:")
            && let Some((_, cid_str)) = rest.split_once(':')
            && let Ok(cid_uuid) = Uuid::parse_str(cid_str)
            && self
                .ephemeral_super_secret_chats
                .contains_key(&ChatId(cid_uuid))
        {
            validate_forward_allowed(PrivacyLevel::SuperSecret)?;
        }

        let source_opt = self
            .profiles
            .read_single_message_for_forward(&source_msg_id)
            .await?;
        let Some(source) = source_opt else {
            // If not in SQLite, check if the scope is a peer with an active SuperSecret RAM session!
            let has_ss = self.profiles.active_session().is_some_and(|s| {
                !s.super_secret_sessions.is_empty() && source_scope_id.starts_with("dm:")
            });
            if has_ss {
                validate_forward_allowed(PrivacyLevel::SuperSecret)?;
            }
            return Err(DaemonError::InvalidState(
                "source message not found for forwarding".into(),
            ));
        };

        // Enforce privacy invariant: Secret & SuperSecret messages can NEVER be forwarded!
        validate_forward_allowed(source.privacy_level)?;

        let meta = ForwardMeta {
            original_sender: if hide_original_sender {
                None
            } else {
                Some(source.sender_pubkey)
            },
            original_created_at: source.created_at,
        };

        let new_id = if let (Some(gid), Some(ch_id)) = (target_guild_id, target_channel_id) {
            self.send_guild_message_full(
                &gid,
                ch_id,
                source.body,
                None,
                vec![],
                None,
                Some(meta.clone()),
                None,
                None,
            )
            .await?
        } else if let Some(peer) = target_peer {
            let target_level = {
                let s = self
                    .profiles
                    .active_session()
                    .ok_or(DaemonError::ProfileLocked)?;
                if let Some(cid) = target_chat_id {
                    if self.ephemeral_super_secret_chats.contains_key(&cid) {
                        PrivacyLevel::SuperSecret
                    } else {
                        s.social_graph
                            .dm_chats
                            .get(&cid)
                            .map(|c| c.chat_level)
                            .unwrap_or(PrivacyLevel::Common)
                    }
                } else {
                    s.social_graph
                        .friends
                        .get(&peer)
                        .map(|f| f.chat_level)
                        .unwrap_or(PrivacyLevel::Common)
                }
            };
            self.send_direct_message_full(
                &peer,
                target_chat_id,
                target_channel_id.unwrap_or(DEFAULT_GROUP_CHANNEL_ID),
                target_level,
                source.body,
                None,
                None,
                Some(meta.clone()),
                None,
                None,
            )
            .await?
        } else {
            return Err(DaemonError::InvalidState(
                "forward target must specify either (target_guild_id, target_channel_id) or target_peer"
                    .into(),
            ));
        };

        let _ = self.events_tx.send(DaemonEvent::MessageForwarded {
            msg_id: new_id,
            forwarded_from: meta.clone(),
        });
        Ok((new_id, meta))
    }

    /// Delivers queued Forward-Encrypted `Shadow` and `Secret` outbox items to `peer` directly
    /// over `iroh` P2P (or live RAM-only ephemeral relay) once `peer` is online (works even while `Secret` layer is locked!).
    pub async fn drain_p2p_outbox(&mut self, peer: &RuneId) -> Result<usize, DaemonError> {
        let (pid, my_id, my_dev_id) = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            (s.profile_id, s.identity.rune_id(), s.device.device_id())
        };

        let items = self.profiles.storage().list_outbox(pid).await?;
        let mut delivered = 0usize;
        for item in items {
            if item.recipient_pubkey != Some(*peer) {
                continue;
            }
            if !matches!(item.privacy_level, PrivacyLevel::Shadow | PrivacyLevel::Secret) {
                continue;
            }
            let Ok(packet) = postcard::from_bytes::<SealedPeerPacket>(&item.wire_payload) else {
                continue;
            };
            let now = unix_now();
            let sig = {
                let s = self.profiles.active_session().ok_or(DaemonError::ProfileLocked)?;
                sign_peer_dm(&s.identity, &item.msg_id, peer, item.privacy_level, &packet, now)?
            };
            let wire_req = PeerWireRequest::DirectMessage {
                msg_id: item.msg_id,
                sender_rune_id: my_id,
                sender_device_id: my_dev_id,
                recipient_rune_id: *peer,
                privacy_level: item.privacy_level,
                packet,
                timestamp: now,
                signature: sig,
            };
            if self
                .send_peer_wire_request_direct_or_relay(peer, &wire_req, true, None)
                .await
                .is_ok()
            {
                self.profiles
                    .storage()
                    .remove_outbox_item(pid, &item.msg_id)
                    .await?;
                delivered += 1;
            }
        }
        Ok(delivered)
    }

    /// Burns a `SuperSecret` RAM session locally and optionally sends a signed P2P burn signal to peer.
    pub async fn close_super_secret_session(
        &mut self,
        peer: &RuneId,
        burn_for_both: bool,
    ) -> Result<(), DaemonError> {
        self.profiles.burn_super_secret_session(peer);
        self.ephemeral_super_secret_chats
            .retain(|_, rec| rec.peer != *peer);
        if burn_for_both
            && let Some((my_id, sig, now)) = self.profiles.active_session().map(|s| {
                let now = unix_now();
                let sig = sign_peer_burn(&s.identity, peer, now);
                (s.identity.rune_id(), sig, now)
            })
        {
            let req = PeerWireRequest::BurnSuperSecret {
                sender_rune_id: my_id,
                recipient_rune_id: *peer,
                timestamp: now,
                signature: sig,
            };
            let _ = self
                .send_peer_wire_request_direct_or_relay(peer, &req, true, None)
                .await;
        }
        let _ = self
            .events_tx
            .send(DaemonEvent::SuperSecretBurned { peer: *peer });
        Ok(())
    }

    /// Processes an authenticated `PeerChatControlKind` received via P2P or Mailbox.
    /// Returns any newly decrypted Group DM message so callers receive it synchronously.
    async fn handle_peer_control_event(
        &mut self,
        sender_rune_id: RuneId,
        control: PeerChatControlKind,
        event_ts: i64,
    ) -> Result<Option<DecryptedLocalMessage>, DaemonError> {
        let (pid, my_id, is_blocked, is_friend) = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            (
                s.profile_id,
                s.identity.rune_id(),
                s.social_graph.blocked_users.contains(&sender_rune_id),
                s.social_graph.friends.contains_key(&sender_rune_id)
                    || sender_rune_id == s.identity.rune_id(),
            )
        };
        if is_blocked {
            return Ok(None);
        }

        match control {
            PeerChatControlKind::CreateDmChat {
                chat_id,
                chat_level,
                title,
            } => {
                if !is_friend {
                    return Ok(None);
                }
                let now = unix_now();
                let is_tombstoned = self.profiles.active_session().is_some_and(|s| {
                    s.social_graph
                        .deleted_dm_chats
                        .get(&chat_id)
                        .is_some_and(|&dt| dt >= event_ts)
                });
                if is_tombstoned {
                    return Ok(None);
                }
                if chat_level == PrivacyLevel::SuperSecret {
                    self.ephemeral_super_secret_chats.insert(
                        chat_id,
                        DmChatRecord {
                            chat_id,
                            peer: sender_rune_id,
                            chat_level: PrivacyLevel::SuperSecret,
                            title: title.clone(),
                            local_alias: None,
                            pinned: false,
                            sort_order: 0,
                            created_at: now,
                        },
                    );
                    if let Some(s) = self.profiles.active_session_mut() {
                        s.super_secret_sessions.entry(sender_rune_id).or_default();
                    }
                } else {
                    {
                        let s = self
                            .profiles
                            .active_session_mut()
                            .ok_or(DaemonError::ProfileLocked)?;
                        s.social_graph.dm_chats.entry(chat_id).or_insert(DmChatRecord {
                            chat_id,
                            peer: sender_rune_id,
                            chat_level,
                            title: title.clone(),
                            local_alias: None,
                            pinned: false,
                            sort_order: 0,
                            created_at: now,
                        });
                    }
                    self.profiles.save_active_social_graph(now).await?;
                }
                let _ = self.events_tx.send(DaemonEvent::DmChatCreated {
                    chat_id,
                    peer: sender_rune_id,
                    chat_level,
                    title,
                });
                Ok(None)
            }
            PeerChatControlKind::DowngradeDmChat { chat_id, new_level } => {
                if !is_friend || self.ephemeral_super_secret_chats.contains_key(&chat_id) {
                    return Ok(None);
                }
                let updated = {
                    let s = self
                        .profiles
                        .active_session_mut()
                        .ok_or(DaemonError::ProfileLocked)?;
                    if let Some(chat) = s.social_graph.dm_chats.get_mut(&chat_id) {
                        if chat.peer == sender_rune_id
                            && validate_chat_level_transition(chat.chat_level, new_level).is_ok()
                            && new_level < chat.chat_level
                        {
                            chat.chat_level = new_level;
                            true
                        } else {
                            false
                        }
                    } else {
                        false
                    }
                };
                if updated {
                    self.profiles.save_active_social_graph(unix_now()).await?;
                    let _ = self.events_tx.send(DaemonEvent::ChatPrivacyChanged {
                        chat_id: Some(chat_id),
                        peer: sender_rune_id,
                        new_level,
                    });
                }
                Ok(None)
            }
            PeerChatControlKind::GroupConfigUpdate {
                config,
                welcome_bytes,
                commit_bytes,
            } => {
                let group_id = config.group_id;
                let prev_opt = self
                    .profiles
                    .storage()
                    .load_latest_group_config(pid, &group_id)
                    .await?;
                if let Some(prev) = prev_opt {
                    if config.version <= prev.version {
                        return Ok(None);
                    }
                    if verify_group_config_transition(&prev, &config).is_err() {
                        return Ok(None);
                    }
                    self.profiles
                        .storage()
                        .save_group_config(pid, &config)
                        .await?;
                    if !config.is_member(&my_id) {
                        self.mls_group_dms.remove(&group_id);
                        let now = unix_now();
                        if let Some(s) = self.profiles.active_session_mut() {
                            let prev_joined = s
                                .social_graph
                                .groups
                                .remove(&group_id)
                                .map(|g| g.joined_at)
                                .unwrap_or(0);
                            let del_ts = now.max(prev_joined);
                            s.social_graph
                                .deleted_groups
                                .entry(group_id)
                                .and_modify(|t| *t = (*t).max(del_ts))
                                .or_insert(del_ts);
                        }
                        self.profiles.save_active_social_graph(now).await?;
                    } else {
                        if let Some(commit) = commit_bytes
                            && let (Some(mls), Some(grp)) =
                                (self.mls.as_ref(), self.mls_group_dms.get_mut(&group_id))
                        {
                            let _ = mls.process_incoming(grp, &commit);
                            self.persist_mls_state().await?;
                        }
                        if let Some(s) = self.profiles.active_session_mut()
                            && let Some(rec) = s.social_graph.groups.get_mut(&group_id)
                        {
                            rec.chat_level = config.chat_level;
                        }
                        self.profiles.save_active_social_graph(unix_now()).await?;
                    }
                    let _ = self.events_tx.send(DaemonEvent::GroupUpdated {
                        group_id,
                        version: config.version,
                        chat_level: config.chat_level,
                    });
                } else {
                    // Brand-new group invitation: verify signature & join via MLS Welcome!
                    if !config.is_member(&my_id) {
                        return Ok(None);
                    }
                    if config.version == 1 {
                        if verify_genesis_group_config(&config).is_err() {
                            return Ok(None);
                        }
                    } else {
                        if config.version == 0 || config.prev_hash == Hash32::ZERO {
                            return Ok(None);
                        }
                        let signer_authorized = config.signed_by == config.owner_pubkey
                            || config
                                .members
                                .get(&config.signed_by)
                                .is_some_and(|p| p.contains(GroupPermissions::INVITE));
                        if !signer_authorized {
                            return Ok(None);
                        }
                        let Ok(sb) = config.canonical_signing_bytes() else {
                            return Ok(None);
                        };
                        if rune_core::keys::verify_ed25519(
                            &config.signed_by.0,
                            &sb,
                            &config.signature,
                        )
                        .is_err()
                        {
                            return Ok(None);
                        }
                    }
                    let Some(welcome) = welcome_bytes else {
                        return Ok(None);
                    };
                    let grp = {
                        let mls = self.mls.as_ref().ok_or(DaemonError::ProfileLocked)?;
                        match mls.join_from_welcome(&welcome) {
                            Ok(g) => g,
                            Err(_) => return Ok(None),
                        }
                    };
                    self.mls_group_dms.insert(group_id, grp);
                    self.profiles
                        .storage()
                        .save_group_config(pid, &config)
                        .await?;
                    let now = unix_now();
                    if let Some(s) = self.profiles.active_session_mut() {
                        let join_ts = s
                            .social_graph
                            .deleted_groups
                            .get(&group_id)
                            .map(|&dt| now.max(dt.saturating_add(1)))
                            .unwrap_or(now);
                        s.social_graph.groups.insert(
                            group_id,
                            GroupMembershipRecord {
                                group_id,
                                primary_node: config.primary_node.clone(),
                                chat_level: config.chat_level,
                                local_alias: None,
                                pinned: false,
                                sort_order: 0,
                                joined_at: join_ts,
                            },
                        );
                    }
                    self.profiles.save_active_social_graph(now).await?;
                    self.persist_mls_state().await?;
                    let _ = self.events_tx.send(DaemonEvent::GroupCreated {
                        group_id,
                        name: config.name.clone(),
                        chat_level: config.chat_level,
                    });
                }
                Ok(None)
            }
            PeerChatControlKind::GroupEnvelope {
                group_id,
                msg_id,
                mls_epoch,
                ciphertext,
                expires_at,
            } => {
                let Some(cfg) = self
                    .profiles
                    .storage()
                    .load_latest_group_config(pid, &group_id)
                    .await?
                else {
                    return Ok(None);
                };
                if !cfg.is_member(&sender_rune_id) || !cfg.is_member(&my_id) {
                    return Ok(None);
                }
                if cfg.chat_level == PrivacyLevel::Secret {
                    let locked = self
                        .profiles
                        .active_session()
                        .ok_or(DaemonError::ProfileLocked)?
                        .secret_key
                        .is_none();
                    if locked {
                        if self.pending_secret_inbox.len() < MAX_PENDING_SECRET_INBOX {
                            self.pending_secret_inbox.push(IncomingP2pEvent::ChatControl {
                                sender_rune_id,
                                control: PeerChatControlKind::GroupEnvelope {
                                    group_id,
                                    msg_id,
                                    mls_epoch,
                                    ciphertext,
                                    expires_at,
                                },
                            });
                        }
                        return Ok(None);
                    }
                }
                let event = {
                    let mls = self.mls.as_ref().ok_or(DaemonError::ProfileLocked)?;
                    let Some(grp) = self.mls_group_dms.get_mut(&group_id) else {
                        return Ok(None);
                    };
                    match mls.process_incoming(grp, &ciphertext) {
                        Ok(ev) => ev,
                        Err(_) => return Ok(None),
                    }
                };
                self.persist_mls_state().await?;

                if let ProcessedMlsEvent::Application { sender, payload } = event
                    && let ChatPayload::MessageNew {
                        msg_id: inner_id,
                        channel_id,
                        privacy_level,
                        body,
                        expires_at: inner_exp,
                        created_at,
                        ..
                    } = *payload
                {
                    let eff_exp = inner_exp.or(expires_at);
                    if eff_exp.is_some_and(|e| e <= unix_now()) {
                        return Ok(None);
                    }
                    if validate_message_level(cfg.chat_level, privacy_level).is_err() {
                        return Ok(None);
                    }
                    let text = body.as_inline_str().unwrap_or("").to_string();
                    let scope_id = format!("group:{}", group_id.0);
                    self.profiles
                        .record_local_message_with_ttl(
                            &scope_id,
                            channel_id,
                            inner_id,
                            cfg.chat_level,
                            privacy_level,
                            sender.rune_id,
                            &text,
                            None,
                            created_at,
                            eff_exp,
                        )
                        .await?;
                    let _ = self.events_tx.send(DaemonEvent::MessageReceived {
                        scope_id: scope_id.clone(),
                        channel_id,
                        msg_id: inner_id,
                        sender: sender.rune_id,
                        privacy_level,
                        body: text.clone(),
                        created_at,
                        expires_at: eff_exp,
                        receipt_status: None,
                    });
                    return Ok(Some(DecryptedLocalMessage {
                        msg_id: inner_id,
                        scope_id,
                        channel_id,
                        privacy_level,
                        sender_pubkey: sender.rune_id,
                        body: text,
                        created_at,
                        edited_at: None,
                        is_deleted: false,
                        expires_at: eff_exp,
                    }));
                }
                Ok(None)
            }
            PeerChatControlKind::DeliveryReceipt {
                scope_id,
                msg_id,
                status,
                at,
            } => {
                if !is_friend {
                    return Ok(None);
                }
                // Remap peer-perspective DM scope (`dm:<my_id>[:<chat_id>]`) to our local DM scope
                // (`dm:<sender_id>[:<chat_id>]`) so receipts match our outgoing chat!
                let my_prefix = format!("dm:{}", my_id.0);
                let local_scope_id = if scope_id == my_prefix {
                    format!("dm:{}", sender_rune_id.0)
                } else if let Some(rest) = scope_id.strip_prefix(&format!("{my_prefix}:")) {
                    format!("dm:{}:{rest}", sender_rune_id.0)
                } else {
                    scope_id
                };
                self.profiles
                    .storage()
                    .upsert_receipt(
                        pid,
                        &StoredReceipt {
                            scope_id: local_scope_id.clone(),
                            msg_id,
                            by_pubkey: sender_rune_id,
                            status,
                            updated_at: at,
                        },
                    )
                    .await?;
                let _ = self.events_tx.send(DaemonEvent::ReceiptUpdated {
                    scope_id: local_scope_id,
                    msg_id,
                    by: sender_rune_id,
                    status,
                    at,
                });
                Ok(None)
            }
            PeerChatControlKind::ProfileCard(card) => {
                if card.rune_id != sender_rune_id || verify_user_profile_card(&card).is_err() {
                    return Ok(None);
                }
                if let Ok(Some(prev)) = self
                    .profiles
                    .storage()
                    .load_user_profile(pid, &sender_rune_id)
                    .await
                    && prev.updated_at > card.updated_at
                {
                    return Ok(None);
                }
                self.profiles
                    .storage()
                    .save_user_profile(pid, &card)
                    .await?;
                let mut graph_dirty = false;
                let latest_x = latest_active_device_x25519(&card);
                if let Some(s) = self.profiles.active_session_mut()
                    && let Some(f) = s.social_graph.friends.get_mut(&sender_rune_id)
                {
                    if f.display_name != card.display_name {
                        f.display_name = card.display_name.clone();
                        graph_dirty = true;
                    }
                    if let Some(lx) = latest_x
                        && f.x25519_pubkey != Some(lx)
                    {
                        f.x25519_pubkey = Some(lx);
                        graph_dirty = true;
                    }
                }
                if graph_dirty {
                    let _ = self.profiles.save_active_social_graph(unix_now()).await;
                }
                let _ = self.events_tx.send(DaemonEvent::ProfileUpdated {
                    card: *card,
                });
                Ok(None)
            }
            PeerChatControlKind::FriendHello {
                display_name,
                x25519_pubkey,
                routing_hints,
                profile_card,
                request_reciprocal,
            } => {
                if sender_rune_id == my_id {
                    return Ok(None);
                }
                // Never resurrect a friend who was explicitly deleted at or after this FriendHello!
                // Also ignore reciprocal replies (`!request_reciprocal`) for any deleted friend.
                let friend_deleted = self.profiles.active_session().is_some_and(|s| {
                    !s.social_graph.friends.contains_key(&sender_rune_id)
                        && s.social_graph
                            .deleted_friends
                            .get(&sender_rune_id)
                            .is_some_and(|&dt| !request_reciprocal || dt >= event_ts)
                });
                if friend_deleted {
                    return Ok(None);
                }
                let now = unix_now();
                let mut verified_card: Option<UserProfileCard> = None;
                if let Some(card) = profile_card
                    && card.rune_id == sender_rune_id
                    && verify_user_profile_card(&card).is_ok()
                {
                    let keep = self
                        .profiles
                        .storage()
                        .load_user_profile(pid, &sender_rune_id)
                        .await
                        .ok()
                        .flatten()
                        .is_none_or(|prev| card.updated_at >= prev.updated_at);
                    if keep {
                        let _ = self.profiles.storage().save_user_profile(pid, &card).await;
                        verified_card = Some(*card);
                    }
                }
                let final_name = verified_card
                    .as_ref()
                    .map(|c| c.display_name.clone())
                    .filter(|s| !s.trim().is_empty())
                    .or_else(|| (!display_name.trim().is_empty()).then_some(display_name))
                    .unwrap_or_else(|| sender_rune_id.short_display("user"));

                let (was_new_friend, my_name, my_x25519, my_hints) = {
                    let s = self
                        .profiles
                        .active_session_mut()
                        .ok_or(DaemonError::ProfileLocked)?;
                    for hint in &routing_hints {
                        let node_deleted = s.social_graph.deleted_known_nodes.contains_key(&hint.node_id)
                            && s.social_graph.known_node_added_at.get(&hint.node_id).copied().unwrap_or(0)
                                <= s.social_graph.deleted_known_nodes.get(&hint.node_id).copied().unwrap_or(0);
                        if !is_loopback_node(hint)
                            && !node_deleted
                            && !s.social_graph.known_nodes.iter().any(|n| n.node_id == hint.node_id)
                        {
                            s.social_graph.known_nodes.push(hint.clone());
                            s.social_graph
                                .known_node_added_at
                                .entry(hint.node_id)
                                .and_modify(|t| *t = (*t).max(now))
                                .or_insert(now);
                        }
                    }
                    let is_new = !s.social_graph.friends.contains_key(&sender_rune_id);
                    let add_ts = s
                        .social_graph
                        .deleted_friends
                        .get(&sender_rune_id)
                        .map(|&dt| now.max(dt.saturating_add(1)))
                        .unwrap_or(now);
                    s.social_graph
                        .friends
                        .entry(sender_rune_id)
                        .and_modify(|existing| {
                            existing.x25519_pubkey = Some(x25519_pubkey);
                            if !final_name.trim().is_empty() {
                                existing.display_name = final_name.clone();
                            }
                            for h in &routing_hints {
                                if !existing.routing_hints.iter().any(|n| n.node_id == h.node_id) {
                                    existing.routing_hints.push(h.clone());
                                }
                            }
                        })
                        .or_insert_with(|| FriendRecord {
                            rune_id: sender_rune_id,
                            x25519_pubkey: Some(x25519_pubkey),
                            display_name: final_name.clone(),
                            petname: None,
                            routing_hints: routing_hints.clone(),
                            chat_level: PrivacyLevel::Common,
                            pinned: false,
                            sort_order: 0,
                            added_at: add_ts,
                        });
                    let my_hints: Vec<NodeEndpoint> = s
                        .social_graph
                        .known_nodes
                        .iter()
                        .filter(|n| !is_loopback_node(n) && n.api_url.is_some())
                        .take(4)
                        .cloned()
                        .collect();
                    (is_new, s.display_name.clone(), s.device.x25519_public(), my_hints)
                };
                self.profiles.save_active_social_graph(now).await?;

                if let Some(card) = verified_card {
                    let _ = self.events_tx.send(DaemonEvent::ProfileUpdated { card });
                }
                if was_new_friend {
                    let _ = self.events_tx.send(DaemonEvent::FriendAdded {
                        rune_id: sender_rune_id,
                        display_name: final_name,
                    });
                }

                // Send one reciprocal FriendHello (with `request_reciprocal: false`) so the
                // initiator immediately receives our latest routing hints & profile card!
                if request_reciprocal {
                    let my_card = self.load_or_build_own_profile_card(pid, my_id, now).await;
                    self.send_peer_control_or_mailbox(
                        &sender_rune_id,
                        PeerChatControlKind::FriendHello {
                            display_name: my_name,
                            x25519_pubkey: my_x25519,
                            routing_hints: my_hints,
                            profile_card: my_card.map(Box::new),
                            request_reciprocal: false,
                        },
                        true,
                    )
                    .await;
                }
                Ok(None)
            }
            PeerChatControlKind::VoiceStateUpdate(state) => {
                if state.rune_id != sender_rune_id {
                    return Ok(None);
                }
                let _ = self.apply_remote_voice_state(*state);
                Ok(None)
            }
            PeerChatControlKind::PeerEndpointAnnounce { endpoint_addr_json } => {
                if !is_friend || self.hide_ip_relay_only {
                    return Ok(None);
                }
                if let Ok(addr) = serde_json::from_str::<EndpointAddr>(&endpoint_addr_json) {
                    let is_new = self
                        .peer_addrs
                        .get(&sender_rune_id)
                        .is_none_or(|existing| existing != &addr);
                    self.peer_addrs.insert(sender_rune_id, addr);
                    if is_new {
                        if let Some(my_json) =
                            self.p2p_addr().and_then(|a| serde_json::to_string(&a).ok())
                        {
                            let _ = self
                                .send_peer_chat_control(
                                    &sender_rune_id,
                                    PeerChatControlKind::PeerEndpointAnnounce {
                                        endpoint_addr_json: my_json,
                                    },
                                )
                                .await;
                        }
                        let _ = self.drain_p2p_outbox(&sender_rune_id).await;
                    }
                }
                Ok(None)
            }
            PeerChatControlKind::WhisperMessage {
                scope_id,
                channel_id,
                msg_id,
                recipients,
                body,
                created_at,
                expires_at,
            } => {
                if !recipients.contains(&my_id) && sender_rune_id != my_id {
                    return Ok(None);
                }
                if expires_at.is_some_and(|e| e <= unix_now()) {
                    return Ok(None);
                }
                // Verify sender belongs to the target guild or group (and is not banned).
                let chat_level = if let Some(hex_part) = scope_id.strip_prefix("guild:") {
                    let Ok(pk) = rune_proto::PublicKeyBytes::from_hex(hex_part) else {
                        return Ok(None);
                    };
                    let Some(cfg) = self
                        .profiles
                        .storage()
                        .load_latest_guild_config(pid, &GuildId(pk))
                        .await?
                    else {
                        return Ok(None);
                    };
                    if cfg.is_banned(&sender_rune_id) || !cfg.is_member(&sender_rune_id) {
                        return Ok(None);
                    }
                    PrivacyLevel::Common
                } else if let Some(hex_part) = scope_id.strip_prefix("group:") {
                    let Ok(pk) = rune_proto::PublicKeyBytes::from_hex(hex_part) else {
                        return Ok(None);
                    };
                    let Some(cfg) = self
                        .profiles
                        .storage()
                        .load_latest_group_config(pid, &GroupId(pk))
                        .await?
                    else {
                        return Ok(None);
                    };
                    if !cfg.is_member(&sender_rune_id) || !cfg.is_member(&my_id) {
                        return Ok(None);
                    }
                    cfg.chat_level
                } else {
                    return Ok(None);
                };

                self.profiles
                    .record_local_message_with_ttl(
                        &scope_id,
                        channel_id,
                        msg_id,
                        chat_level,
                        chat_level,
                        sender_rune_id,
                        &body,
                        None,
                        created_at,
                        expires_at,
                    )
                    .await?;
                let _ = self.events_tx.send(DaemonEvent::MessageReceived {
                    scope_id: scope_id.clone(),
                    channel_id,
                    msg_id,
                    sender: sender_rune_id,
                    privacy_level: chat_level,
                    body: body.clone(),
                    created_at,
                    expires_at,
                    receipt_status: None,
                });
                Ok(Some(DecryptedLocalMessage {
                    msg_id,
                    scope_id,
                    channel_id,
                    privacy_level: chat_level,
                    sender_pubkey: sender_rune_id,
                    body,
                    created_at,
                    edited_at: None,
                    is_deleted: false,
                    expires_at,
                }))
            }
        }
    }

    /// Processes a single sealed ephemeral relay packet pushed directly over `rune-node` WebSocket
    /// (`< 5 ms` delivery without HTTP polling!).
    pub async fn process_single_relayed_packet(
        &mut self,
        sender: RuneId,
        payload: Vec<u8>,
        dm_channel: ChannelId,
    ) -> Result<Vec<DecryptedLocalMessage>, DaemonError> {
        let my_id = self
            .profiles
            .active_session()
            .ok_or(DaemonError::ProfileLocked)?
            .identity
            .rune_id();
        let Some(p2p) = self.p2p.as_ref() else {
            return Ok(Vec::new());
        };
        let Ok(ev) = p2p.verify_relayed_request(my_id, sender, &payload).await else {
            return Ok(Vec::new());
        };
        self.process_p2p_event_batch(vec![ev], dm_channel).await
    }

    /// Handles a push trigger delivered from `NodeWsPool` or direct `iroh` P2P receive loop.
    pub async fn apply_push_action(&mut self, action: crate::node_ws::NodePushAction) {
        if self.profiles.active_session().is_none() {
            return;
        }
        let dm_chan = ChannelId(Uuid::nil());
        match action {
            crate::node_ws::NodePushAction::DrainP2pInbox => {
                let _ = self.process_incoming_p2p_events(dm_chan).await;
            }
            crate::node_ws::NodePushAction::EphemeralRelayPacket {
                sender, payload, ..
            } => {
                let _ = self
                    .process_single_relayed_packet(sender, payload, dm_chan)
                    .await;
            }
            crate::node_ws::NodePushAction::SyncMailbox { node } => {
                if let Ok((dms, welcomes)) = self.sync_mailbox(&node, 0, dm_chan).await {
                    for dm in dms {
                        let _ = self.events_tx.send(DaemonEvent::MessageReceived {
                            scope_id: dm.scope_id,
                            channel_id: dm.channel_id,
                            msg_id: dm.msg_id,
                            sender: dm.sender_pubkey,
                            privacy_level: dm.privacy_level,
                            body: dm.body,
                            created_at: dm.created_at,
                            expires_at: dm.expires_at,
                            receipt_status: None,
                        });
                    }
                    for w in welcomes {
                        let _ = self.events_tx.send(DaemonEvent::GuildWelcomeReceived {
                            sender: w.sender,
                            guild_id: w.guild_id,
                            primary_node: w.primary_node,
                            welcome_bytes: w.welcome_bytes,
                        });
                    }
                }
            }
            crate::node_ws::NodePushAction::SyncGuild { guild_id } => {
                let _ = self.sync_guild(&guild_id, 0).await;
            }
            crate::node_ws::NodePushAction::SyncVault => {
                let _ = self.sync_vault_according_to_config().await;
            }
            crate::node_ws::NodePushAction::RefreshProfile { rune_id, node } => {
                let _ = self.fetch_user_profile(&node, &rune_id).await;
            }
            crate::node_ws::NodePushAction::AccountTombstone { tombstone } => {
                if let Ok(true) = self
                    .profiles
                    .apply_incoming_account_tombstone(&tombstone)
                    .await
                {
                    self.stop_session_subsystems().await;
                    let _ = self.events_tx.send(DaemonEvent::AccountWiped {
                        reason: "verified AccountTombstone pushed via node WebSocket".into(),
                    });
                }
            }
            crate::node_ws::NodePushAction::ResyncAll { reason } => {
                let _ = self.events_tx.send(DaemonEvent::ResyncRequired { reason });
            }
        }
    }

    /// Polls a connected node's strictly RAM-only ephemeral relay (`GET /v1/relay/{my_id}/poll`),
    /// verifies every sealed `PeerWireRequest` signature + replay window, processes them through
    /// the exact same P2P pipeline, and flushes any queued offline `Shadow`/`Secret` outbox items.
    pub async fn poll_ephemeral_relay(
        &mut self,
        node: &NodeEndpoint,
        dm_channel: ChannelId,
    ) -> Result<Vec<DecryptedLocalMessage>, DaemonError> {
        let (pid, my_id) = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            (s.profile_id, s.identity.rune_id())
        };
        let announce_self = !self.invisible_status;
        let res = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            self.node_client
                .poll_ephemeral_relay_with_presence(node, &s.identity, &my_id, announce_self)
                .await
        };
        let packets = match self.handle_node_result(res).await {
            Ok(pkts) => pkts,
            Err(DaemonError::RemoteNode {
                status: 404 | 405 | 501,
                ..
            }) => return Ok(Vec::new()),
            Err(e) => return Err(e),
        };

        let mut verified_events = Vec::new();
        if let Some(p2p) = self.p2p.as_ref() {
            for pkt in packets {
                if let Ok(ev) = p2p
                    .verify_relayed_request(my_id, pkt.sender, &pkt.payload)
                    .await
                {
                    verified_events.push(ev);
                }
            }
        }

        let msgs = self
            .process_p2p_event_batch(verified_events, dm_channel)
            .await?;

        // Opportunistically drain queued Shadow/Secret outbox items for any peer who just came online!
        let outbox_peers: BTreeSet<RuneId> = self
            .profiles
            .storage()
            .list_outbox(pid)
            .await
            .unwrap_or_default()
            .into_iter()
            .filter(|i| matches!(i.privacy_level, PrivacyLevel::Shadow | PrivacyLevel::Secret))
            .filter_map(|i| i.recipient_pubkey)
            .collect();
        for peer in outbox_peers {
            let _ = self.drain_p2p_outbox(&peer).await;
        }

        Ok(msgs)
    }

    /// Drains incoming direct P2P messages (`Shadow`/`Secret`/`SuperSecret`, Group DMs,
    /// 1-click DM chat updates, receipts, profiles, `VoiceState`, and `BurnSuperSecret`).
    pub async fn process_incoming_p2p_events(
        &mut self,
        dm_channel: ChannelId,
    ) -> Result<Vec<DecryptedLocalMessage>, DaemonError> {
        let mut drained = std::mem::take(&mut self.pending_secret_inbox);
        if let Some(rx) = self.p2p_rx.as_mut() {
            while let Ok(ev) = rx.try_recv() {
                drained.push(ev);
            }
        }
        self.process_p2p_event_batch(drained, dm_channel).await
    }

    async fn process_p2p_event_batch(
        &mut self,
        events: Vec<IncomingP2pEvent>,
        dm_channel: ChannelId,
    ) -> Result<Vec<DecryptedLocalMessage>, DaemonError> {
        let mut received = Vec::new();
        for ev in events {
            match ev {
                IncomingP2pEvent::BurnSuperSecret { sender_rune_id } => {
                    let is_allowed = self.profiles.active_session().is_some_and(|s| {
                        !s.social_graph.blocked_users.contains(&sender_rune_id)
                            && (sender_rune_id == s.identity.rune_id()
                                || s.social_graph.friends.contains_key(&sender_rune_id))
                    });
                    if !is_allowed {
                        continue;
                    }
                    self.profiles.burn_super_secret_session(&sender_rune_id);
                    self.ephemeral_super_secret_chats
                        .retain(|_, rec| rec.peer != sender_rune_id);
                    let _ = self.events_tx.send(DaemonEvent::SuperSecretBurned {
                        peer: sender_rune_id,
                    });
                }
                IncomingP2pEvent::ChatControl {
                    sender_rune_id,
                    control,
                } => {
                    if let Some(msg) = self
                        .handle_peer_control_event(sender_rune_id, control, unix_now())
                        .await?
                    {
                        received.push(msg);
                    }
                }
                IncomingP2pEvent::DirectMessage {
                    msg_id,
                    sender_rune_id,
                    sender_device_id,
                    privacy_level,
                    packet,
                    timestamp,
                } => {
                    // Drop messages from blocked users immediately!
                    let is_blocked = self
                        .profiles
                        .active_session()
                        .is_some_and(|s| s.social_graph.blocked_users.contains(&sender_rune_id));
                    if is_blocked {
                        continue;
                    }

                    // If `Secret` layer is currently locked, defer decryption while keeping packet sealed!
                    if privacy_level == PrivacyLevel::Secret {
                        let secret_locked = self
                            .profiles
                            .active_session()
                            .ok_or(DaemonError::ProfileLocked)?
                            .secret_key
                            .is_none();
                        if secret_locked {
                            if self.pending_secret_inbox.len() < MAX_PENDING_SECRET_INBOX {
                                self.pending_secret_inbox.push(IncomingP2pEvent::DirectMessage {
                                    msg_id,
                                    sender_rune_id,
                                    sender_device_id,
                                    privacy_level,
                                    packet,
                                    timestamp,
                                });
                            }
                            continue;
                        }
                    }

                    // Reject unsolicited P2P DMs from strangers (friends-only by Rune link!).
                    let mut created_chat_event = None;
                    let mut should_save_graph = false;
                    let (chat_level, wire_body) = {
                        let s = self
                            .profiles
                            .active_session_mut()
                            .ok_or(DaemonError::ProfileLocked)?;
                        let is_friend = s.social_graph.friends.contains_key(&sender_rune_id)
                            || sender_rune_id == s.identity.rune_id();
                        if !is_friend {
                            continue;
                        }
                        let Ok(plain) = open_from_peer(&s.device, &packet, AAD_SEALED_OUTBOX) else {
                            continue;
                        };
                        let Some(wb) = decode_dm_wire_body(&plain) else {
                            continue;
                        };
                        let chat_level = if let Some(cid) = wb.chat_id {
                            if self
                                .ephemeral_super_secret_chats
                                .get(&cid)
                                .is_some_and(|rec| rec.peer == sender_rune_id)
                            {
                                PrivacyLevel::SuperSecret
                            } else if let Some(rec) = s.social_graph.dm_chats.get(&cid) {
                                rec.chat_level
                            } else if privacy_level == PrivacyLevel::SuperSecret {
                                self.ephemeral_super_secret_chats.insert(
                                    cid,
                                    DmChatRecord {
                                        chat_id: cid,
                                        peer: sender_rune_id,
                                        chat_level: PrivacyLevel::SuperSecret,
                                        title: None,
                                        local_alias: None,
                                        pinned: false,
                                        sort_order: 0,
                                        created_at: timestamp,
                                    },
                                );
                                s.super_secret_sessions.entry(sender_rune_id).or_default();
                                created_chat_event = Some(DaemonEvent::DmChatCreated {
                                    chat_id: cid,
                                    peer: sender_rune_id,
                                    chat_level: PrivacyLevel::SuperSecret,
                                    title: None,
                                });
                                PrivacyLevel::SuperSecret
                            } else {
                                if s.social_graph
                                    .deleted_dm_chats
                                    .get(&cid)
                                    .is_some_and(|&dt| dt >= timestamp)
                                {
                                    continue;
                                }
                                let create_ts = s
                                    .social_graph
                                    .deleted_dm_chats
                                    .get(&cid)
                                    .map(|&dt| timestamp.max(dt.saturating_add(1)))
                                    .unwrap_or(timestamp);
                                s.social_graph.dm_chats.insert(
                                    cid,
                                    DmChatRecord {
                                        chat_id: cid,
                                        peer: sender_rune_id,
                                        chat_level: privacy_level,
                                        title: None,
                                        local_alias: None,
                                        pinned: false,
                                        sort_order: 0,
                                        created_at: create_ts,
                                    },
                                );
                                should_save_graph = true;
                                created_chat_event = Some(DaemonEvent::DmChatCreated {
                                    chat_id: cid,
                                    peer: sender_rune_id,
                                    chat_level: privacy_level,
                                    title: None,
                                });
                                privacy_level
                            }
                        } else if let Some(f) = s.social_graph.friends.get(&sender_rune_id) {
                            f.chat_level
                        } else {
                            PrivacyLevel::Shadow
                        };
                        if validate_message_level(chat_level, privacy_level).is_err() {
                            continue;
                        }
                        (chat_level, wb)
                    };
                    if should_save_graph {
                        let _ = self.profiles.save_active_social_graph(unix_now()).await;
                    }
                    if let Some(ev) = created_chat_event {
                        let _ = self.events_tx.send(ev);
                    }

                    if wire_body.expires_at.is_some_and(|exp| exp <= unix_now()) {
                        continue;
                    }
                    if privacy_level != PrivacyLevel::SuperSecret
                        && let Some(pid) = self.profiles.active_session().map(|s| s.profile_id)
                        && self.profiles.storage().has_message(pid, &msg_id).await?
                    {
                        continue;
                    }

                    let scope_id = Self::dm_scope_id(&sender_rune_id, wire_body.chat_id);
                    self.profiles
                        .record_local_message_with_ttl(
                            &scope_id,
                            dm_channel,
                            msg_id,
                            chat_level,
                            privacy_level,
                            sender_rune_id,
                            &wire_body.body,
                            if privacy_level == PrivacyLevel::SuperSecret {
                                Some(sender_rune_id)
                            } else {
                                None
                            },
                            timestamp,
                            wire_body.expires_at,
                        )
                        .await?;

                    // Send automatic DeliveryReceipt (`Delivered`, NOT `Read`) for non-SuperSecret P2P DMs!
                    if privacy_level != PrivacyLevel::SuperSecret {
                        let _ = self
                            .send_peer_chat_control(
                                &sender_rune_id,
                                PeerChatControlKind::DeliveryReceipt {
                                    scope_id: scope_id.clone(),
                                    msg_id,
                                    status: ReceiptStatus::Delivered,
                                    at: unix_now(),
                                },
                            )
                            .await;
                    }

                    let _ = self.events_tx.send(DaemonEvent::MessageReceived {
                        scope_id: scope_id.clone(),
                        channel_id: dm_channel,
                        msg_id,
                        sender: sender_rune_id,
                        privacy_level,
                        body: wire_body.body.clone(),
                        created_at: timestamp,
                        expires_at: wire_body.expires_at,
                        receipt_status: None,
                    });

                    received.push(DecryptedLocalMessage {
                        msg_id,
                        scope_id,
                        channel_id: dm_channel,
                        privacy_level,
                        sender_pubkey: sender_rune_id,
                        body: wire_body.body,
                        created_at: timestamp,
                        edited_at: None,
                        is_deleted: false,
                        expires_at: wire_body.expires_at,
                    });
                }
            }
        }
        Ok(received)
    }

    /// Pulls Common DMs, Guild Welcomes, Group updates, and 1-click DM chat updates from our blind Mailbox.
    pub async fn sync_mailbox(
        &mut self,
        node: &NodeEndpoint,
        after_seq: u64,
        dm_channel: ChannelId,
    ) -> Result<(Vec<DecryptedLocalMessage>, Vec<IncomingGuildWelcome>), DaemonError>
    {
        let pid = self
            .profiles
            .active_session()
            .ok_or(DaemonError::ProfileLocked)?
            .profile_id;
        let mb_cursor_key = format!("mailbox:{}", node.node_id.0);
        let stored_cursor = self
            .profiles
            .storage()
            .get_sync_cursor(pid, &mb_cursor_key)
            .await?;
        let effective_after = after_seq.max(stored_cursor);

        let res = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            let my_id = s.identity.rune_id();
            self.node_client
                .fetch_mailbox(node, &s.identity, &my_id, effective_after, 200)
                .await
        };
        let items = self.handle_node_result(res).await?;

        let mut dms = Vec::new();
        let mut welcomes = Vec::new();
        let mut last_seen_seq = stored_cursor;

        for item in items {
            if item.seq > last_seen_seq {
                last_seen_seq = item.seq;
            }
            let is_blocked = self
                .profiles
                .active_session()
                .is_some_and(|s| s.social_graph.blocked_users.contains(&item.sender_pubkey));
            if is_blocked {
                continue;
            }

            // Try opening sealed Mailbox payload first (covers CommonDm, sealed GuildWelcome, PeerControl).
            let decoded_payload = if let Ok(sealed) =
                postcard::from_bytes::<SealedPeerPacket>(&item.ciphertext)
            {
                let plain_opt = {
                    let s = self.profiles.active_session().ok_or(DaemonError::ProfileLocked)?;
                    open_from_peer(&s.device, &sealed, AAD_COMMON_MAILBOX_DM).ok()
                };
                plain_opt.and_then(|plain| postcard::from_bytes::<MailboxWirePayload>(&plain).ok())
            } else {
                // Fallback for unsealed GuildWelcome (when sender didn't have our X25519 key yet).
                match postcard::from_bytes::<MailboxWirePayload>(&item.ciphertext) {
                    Ok(p @ MailboxWirePayload::GuildWelcome { .. }) => Some(p),
                    _ => None,
                }
            };

            let Some(payload) = decoded_payload else {
                continue;
            };

            match payload {
                MailboxWirePayload::GuildWelcome {
                    guild_id,
                    primary_node,
                    welcome_bytes,
                } => {
                    welcomes.push(IncomingGuildWelcome {
                        sender: item.sender_pubkey,
                        guild_id,
                        primary_node,
                        welcome_bytes,
                    });
                }
                MailboxWirePayload::PeerControl { control } => {
                    if let Some(msg) = self
                        .handle_peer_control_event(item.sender_pubkey, control, item.created_at)
                        .await?
                    {
                        dms.push(msg);
                    }
                }
                MailboxWirePayload::CommonDm {
                    msg_id,
                    chat_id,
                    body,
                    expires_at,
                    created_at,
                    ..
                } => {
                    if expires_at.is_some_and(|exp| exp <= unix_now()) {
                        continue;
                    }
                    // Reject Common DMs from strangers & enforce shared chat_level!
                    let mut created_chat_event = None;
                    let chat_level = {
                        let s = self.profiles.active_session_mut().ok_or(DaemonError::ProfileLocked)?;
                        let is_friend = s.social_graph.friends.contains_key(&item.sender_pubkey)
                            || item.sender_pubkey == s.identity.rune_id();
                        if !is_friend {
                            continue;
                        }
                        if let Some(cid) = chat_id {
                            if let Some(rec) = s.social_graph.dm_chats.get(&cid) {
                                rec.chat_level
                            } else {
                                if s.social_graph
                                    .deleted_dm_chats
                                    .get(&cid)
                                    .is_some_and(|&dt| dt >= created_at)
                                {
                                    continue;
                                }
                                let create_ts = s
                                    .social_graph
                                    .deleted_dm_chats
                                    .get(&cid)
                                    .map(|&dt| created_at.max(dt.saturating_add(1)))
                                    .unwrap_or(created_at);
                                s.social_graph.dm_chats.insert(
                                    cid,
                                    DmChatRecord {
                                        chat_id: cid,
                                        peer: item.sender_pubkey,
                                        chat_level: PrivacyLevel::Common,
                                        title: None,
                                        local_alias: None,
                                        pinned: false,
                                        sort_order: 0,
                                        created_at: create_ts,
                                    },
                                );
                                created_chat_event = Some(DaemonEvent::DmChatCreated {
                                    chat_id: cid,
                                    peer: item.sender_pubkey,
                                    chat_level: PrivacyLevel::Common,
                                    title: None,
                                });
                                PrivacyLevel::Common
                            }
                        } else if let Some(f) = s.social_graph.friends.get(&item.sender_pubkey) {
                            f.chat_level
                        } else {
                            PrivacyLevel::Common
                        }
                    };
                    if let Some(ev) = created_chat_event {
                        let _ = self.profiles.save_active_social_graph(unix_now()).await;
                        let _ = self.events_tx.send(ev);
                    }
                    if validate_message_level(chat_level, PrivacyLevel::Common).is_err() {
                        continue;
                    }
                    // Idempotent multi-node deduplication: if this `msg_id` was already received
                    // from another replica node, skip re-recording and duplicate delivery receipts!
                    if self.profiles.storage().has_message(pid, &msg_id).await? {
                        continue;
                    }
                    let scope_id = Self::dm_scope_id(&item.sender_pubkey, chat_id);
                    self.profiles
                        .record_local_message_with_ttl(
                            &scope_id,
                            dm_channel,
                            msg_id,
                            chat_level,
                            PrivacyLevel::Common,
                            item.sender_pubkey,
                            &body,
                            None,
                            created_at,
                            expires_at,
                        )
                        .await?;
                    self.send_peer_control_or_mailbox(
                        &item.sender_pubkey,
                        PeerChatControlKind::DeliveryReceipt {
                            scope_id: scope_id.clone(),
                            msg_id,
                            status: ReceiptStatus::Delivered,
                            at: unix_now(),
                        },
                        true,
                    )
                    .await;
                    dms.push(DecryptedLocalMessage {
                        msg_id,
                        scope_id,
                        channel_id: dm_channel,
                        privacy_level: PrivacyLevel::Common,
                        sender_pubkey: item.sender_pubkey,
                        body,
                        created_at,
                        edited_at: None,
                        is_deleted: false,
                        expires_at,
                    });
                }
            }
        }

        if last_seen_seq > stored_cursor {
            self.profiles
                .storage()
                .set_sync_cursor(pid, &mb_cursor_key, last_seen_seq)
                .await?;
        }

        // Best-effort periodic friend profile card refresh on this node (at most every 45s per friend)
        // so display names, avatars, and `privacyModesEnabled` stay synced even across multiple nodes.
        let now = unix_now();
        let stale_friends: Vec<RuneId> = self
            .profiles
            .active_session()
            .map(|s| {
                s.social_graph
                    .friends
                    .keys()
                    .copied()
                    .filter(|fid| {
                        let last = self.profile_fetch_ts.get(fid).copied().unwrap_or(0);
                        now.saturating_sub(last) > 45
                    })
                    .take(6)
                    .collect()
            })
            .unwrap_or_default();
        for fid in stale_friends {
            self.profile_fetch_ts.insert(fid, now);
            let prev_ts = self
                .profiles
                .storage()
                .load_user_profile(pid, &fid)
                .await
                .ok()
                .flatten()
                .map(|c| c.updated_at)
                .unwrap_or(0);
            if let Ok(Ok(Some(card))) =
                tokio::time::timeout(Duration::from_secs(2), self.fetch_user_profile(node, &fid))
                    .await
                && card.updated_at > prev_ts
            {
                let _ = self.events_tx.send(DaemonEvent::ProfileUpdated { card });
            }
        }

        Ok((dms, welcomes))
    }
}

pub fn default_community_public_node() -> NodeEndpoint {
    let pk = rune_proto::PublicKeyBytes::from_hex(
        "9934cdcfb62b07666e16eaa3d3d1c8f8d9772111520d93d870583f9f8cc80f41",
    )
    .expect("valid default community node pubkey");
    NodeEndpoint {
        node_id: rune_proto::NodeId(pk),
        relay_url: None,
        api_url: Some("http://77.239.127.114:8445".into()),
        direct_addrs: vec![],
    }
}

pub fn default_device_label() -> &'static str {
    #[cfg(target_os = "android")]
    {
        "Android Device"
    }
    #[cfg(target_os = "macos")]
    {
        "macOS Device"
    }
    #[cfg(target_os = "windows")]
    {
        "Windows Device"
    }
    #[cfg(target_os = "linux")]
    {
        "Linux Device"
    }
    #[cfg(not(any(
        target_os = "android",
        target_os = "macos",
        target_os = "windows",
        target_os = "linux",
    )))]
    {
        "Rune Device"
    }
}

pub fn is_loopback_node(ep: &NodeEndpoint) -> bool {
    if let Some(url) = ep.api_url.as_deref() {
        let lower = url.to_ascii_lowercase();
        if lower.contains("://127.0.0.1")
            || lower.contains("://localhost")
            || lower.contains("://[::1]")
        {
            return true;
        }
    }
    false
}

fn resolve_peer_mailbox_candidates(
    graph: &rune_proto::SocialGraph,
    peer: &RuneId,
    preferred: Option<&NodeEndpoint>,
) -> Vec<NodeEndpoint> {
    let mut out: Vec<NodeEndpoint> = Vec::new();
    let mut push_unique = |ep: NodeEndpoint| {
        if ep.api_url.is_some() && !out.iter().any(|n| n.node_id == ep.node_id) {
            out.push(ep);
        }
    };

    if let Some(pref) = preferred {
        push_unique(pref.clone());
    }
    // 1. Highest priority: shared external nodes present in BOTH friend's routing hints AND our known_nodes.
    if let Some(friend) = graph.friends.get(peer) {
        for h in friend.routing_hints.iter().filter(|n| !is_loopback_node(n)) {
            if graph.known_nodes.iter().any(|k| k.node_id == h.node_id) {
                push_unique(h.clone());
            }
        }
        // 2. Remaining external friend routing hints.
        for h in friend.routing_hints.iter().filter(|n| !is_loopback_node(n)) {
            push_unique(h.clone());
        }
    }
    // 3. Remaining external known_nodes (including public community nodes).
    for n in graph.known_nodes.iter().filter(|n| !is_loopback_node(n)) {
        push_unique(n.clone());
    }
    let has_loopback = graph.known_nodes.iter().any(is_loopback_node);
    if !has_loopback {
        push_unique(default_community_public_node());
    }
    // 4. Loopback fallback (local unit tests / single-host dev only).
    if let Some(friend) = graph.friends.get(peer) {
        for h in &friend.routing_hints {
            push_unique(h.clone());
        }
    }
    for n in &graph.known_nodes {
        push_unique(n.clone());
    }
    out
}

fn resolve_peer_mailbox_node(
    graph: &rune_proto::SocialGraph,
    peer: &RuneId,
    preferred: Option<&NodeEndpoint>,
) -> Option<NodeEndpoint> {
    resolve_peer_mailbox_candidates(graph, peer, preferred)
        .into_iter()
        .next()
}

fn verify_guild_config_chain_or_genesis(cfg: &GuildConfig) -> Result<(), DaemonError> {
    if cfg.version == 1 {
        verify_genesis_guild_config(cfg)?;
    } else {
        if cfg.version == 0 || cfg.prev_hash == Hash32::ZERO {
            return Err(DaemonError::InvalidState(
                "non-genesis GuildConfig must have version >= 2 and non-zero prev_hash".into(),
            ));
        }
        let signer_allowed = cfg.signed_by == cfg.owner_pubkey
            || cfg.has_permission(&cfg.signed_by, RolePermissions::MANAGE_CONFIG)
            || cfg.has_permission(&cfg.signed_by, RolePermissions::KICK_BAN);
        if !signer_allowed {
            return Err(DaemonError::Core(rune_core::CoreError::PermissionDenied(
                "GuildConfig signer lacks MANAGE_CONFIG / KICK_BAN permission".into(),
            )));
        }
        let bytes = cfg.canonical_signing_bytes()?;
        rune_core::keys::verify_ed25519(&cfg.signed_by.0, &bytes, &cfg.signature)?;
    }
    Ok(())
}

fn latest_active_device_x25519(
    card: &UserProfileCard,
) -> Option<rune_proto::X25519PublicKeyBytes> {
    let revoked: std::collections::HashSet<_> =
        card.revoked_devices.iter().map(|r| r.device_pubkey).collect();
    card.devices
        .iter()
        .filter(|d| !revoked.contains(&d.device_pubkey))
        .max_by_key(|d| d.issued_at)
        .map(|d| d.device_x25519_pubkey)
}

fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}
