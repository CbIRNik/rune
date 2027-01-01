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
    dm_ratchet::{DmRatchetState, RatchetMessage, derive_initial_root_key, x25519_dh_shared},
    group::{
        NewGroupParams, create_genesis_group_config, sign_group_config_update,
        verify_genesis_group_config, verify_group_config_transition,
    },
    guild::{
        NewGuildParams, create_genesis_guild_config, sign_envelope_delete,
        sign_guild_config_update, sign_invite_ticket, sign_knock_request,
        verify_guild_config_transition, verify_knock_request,
    },
    identity::{
        decrypt_vault_blob, encrypt_vault_blob, sign_user_profile_card, verify_user_profile_card,
    },
    keys::{IdentityKeyPair, SeedWordCount},
    lock::KdfParams,
    mls::{MlsClient, ProcessedMlsEvent, extract_certified_key_package_x25519},
    outbox::{
        MultiDeviceSealedEnvelope, SealedPeerPacket, open_authenticated_multi_device,
        open_call_signal_json, open_from_peer, seal_authenticated_for_devices,
        seal_call_signal_json, seal_for_peer,
    },
    voice::{VoiceRoomTracker, VoiceStateOutcome, sign_voice_state, verify_voice_state},
};
use zeroize::{Zeroize, Zeroizing};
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
    mls_policy::{
        authorize_group_staged_commit, authorize_guild_staged_commit,
        verify_guild_config_history_from_genesis, verify_guild_config_steps,
    },
    net_guard::validate_node_endpoint,
    node_client::NodeHttpClient,
    p2p::{
        DaemonP2p, IncomingP2pEvent, PeerChatControlKind, PeerWireRequest, PeerWireResponse,
        sign_peer_burn, sign_peer_chat_control, sign_peer_dm,
    },
    plugins::PluginManager,
    profile::{
        AAD_SEALED_OUTBOX, AutoLockOutcome, CreatedAccount, DecryptedLocalMessage,
        PasswordVerifyOutcome, ProfileManager, ProfileUnlockResult,
    },
    storage::{DaemonStorage, StoredReceipt},
    sync_queue::CoalescingSyncQueue,
    updater::{
        CheckUpdateOutcome, DaemonUpdater, DownloadUpdateOutcome, UpdateExecutionContext,
    },
    vault_merge::merge_social_graphs_crdt,
};

pub use crate::net_guard::{default_community_public_node, is_loopback_node};

const AAD_COMMON_MAILBOX_DM: &[u8] = b"rune:v1:common-mailbox-dm";
const DM_RATCHET_WIRE_MAGIC: [u8; 4] = *b"RDR3";
const MAX_PENDING_SECRET_INBOX: usize = 512;
const DEFAULT_GROUP_CHANNEL_ID: ChannelId = ChannelId(Uuid::nil());

/// Delivery transport outcome for direct P2P vs ephemeral RAM relay (`Shadow`/`Secret` outbox ACK safety).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum P2pDeliveryPath {
    /// Recipient's daemon directly acknowledged receipt over `iroh` QUIC (`PeerWireResponse::Ack`).
    DirectAck,
    /// Delivered into a node's RAM-only ephemeral relay (`202 Accepted` — NOT yet recipient-ACKed!).
    EphemeralRelay,
}

/// Versioned v3 Double Ratchet DM wire envelope carried inside `SealedPeerPacket` for
/// per-message Forward Secrecy (FS) and Post-Compromise Security (PCS).
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
struct DmRatchetWirePacket {
    magic: [u8; 4],
    session_id: [u8; 16],
    sender_x25519: rune_proto::X25519PublicKeyBytes,
    init_ephem_pub: Option<rune_proto::X25519PublicKeyBytes>,
    msg: RatchetMessage,
}

/// Persisted (or RAM-only for `SuperSecret`) Double Ratchet session metadata + state.
#[derive(Clone, serde::Serialize, serde::Deserialize)]
struct StoredDmRatchetEntry {
    session_id: [u8; 16],
    init_ephem_pub: Option<rune_proto::X25519PublicKeyBytes>,
    state: DmRatchetState,
}

fn dm_ratchet_context_aad(
    privacy_level: PrivacyLevel,
    a: &RuneId,
    b: &RuneId,
    session_id: &[u8; 16],
) -> Vec<u8> {
    let (first, second) = if a.0.as_bytes() <= b.0.as_bytes() {
        (a.0.as_bytes(), b.0.as_bytes())
    } else {
        (b.0.as_bytes(), a.0.as_bytes())
    };
    let mut aad = Vec::with_capacity(18 + 1 + 32 + 32 + 16);
    aad.extend_from_slice(b"rune:v3:dm-ratchet:");
    aad.push(privacy_level as u8);
    aad.extend_from_slice(first);
    aad.extend_from_slice(second);
    aad.extend_from_slice(session_id);
    aad
}

fn dm_ratchet_level_prefix(level: PrivacyLevel) -> &'static str {
    match level {
        PrivacyLevel::Secret => "secret",
        PrivacyLevel::Shadow => "shadow",
        PrivacyLevel::SuperSecret => "super_secret",
        PrivacyLevel::Common => "common",
    }
}

fn dm_ratchet_session_key(level: PrivacyLevel, peer: &RuneId, session_id: &[u8; 16]) -> String {
    format!(
        "{}:sess:{}:{}",
        dm_ratchet_level_prefix(level),
        peer.0.to_hex(),
        hex::encode(session_id)
    )
}

fn dm_ratchet_active_ptr_key(
    level: PrivacyLevel,
    peer: &RuneId,
    peer_x25519: &rune_proto::X25519PublicKeyBytes,
) -> String {
    format!(
        "{}:ptr:{}:{}",
        dm_ratchet_level_prefix(level),
        peer.0.to_hex(),
        hex::encode(peer_x25519.as_bytes())
    )
}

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
        #[serde(default)]
        self_copy_peer: Option<RuneId>,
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
    pub session_epoch: u64,
    pub nodes: Vec<NodeEndpoint>,
    pub node_client: NodeHttpClient,
    pub identity_secret: [u8; 32],
    pub device_ed25519_secret: [u8; 32],
    pub device_x25519_secret: [u8; 32],
    pub device_cert: rune_proto::DeviceCertificate,
    pub room_id: String,
    pub target: RuneId,
    pub signal_json: String,
    pub target_x25519_keys: Vec<rune_proto::X25519PublicKeyBytes>,
}

impl PreparedCallSignalSend {
    /// Seals `self.signal_json` with E2EE signcryption (`rune_sig_e2ee == 2`) for `keys`.
    pub fn seal_for_keys(
        &self,
        keys: &[rune_proto::X25519PublicKeyBytes],
    ) -> Result<String, DaemonError> {
        if keys.is_empty() {
            return Err(DaemonError::InvalidState(
                "cannot establish E2EE call signaling: target device X25519 key unavailable".into(),
            ));
        }
        let dev = rune_core::keys::DeviceKeyPair::from_bytes(
            self.device_ed25519_secret,
            self.device_x25519_secret,
        );
        Ok(seal_call_signal_json(
            &dev,
            self.device_cert.clone(),
            self.target,
            keys,
            &self.room_id,
            &self.signal_json,
        )?)
    }
}

impl Drop for PreparedCallSignalSend {
    fn drop(&mut self) {
        self.identity_secret.zeroize();
        self.device_ed25519_secret.zeroize();
        self.device_x25519_secret.zeroize();
    }
}

/// Lock-free snapshot for executing `PollCallSignals` HTTP fan-out outside `Mutex<DaemonEngine>`.
pub struct PreparedCallSignalPoll {
    pub session_epoch: u64,
    pub nodes: Vec<NodeEndpoint>,
    pub node_client: NodeHttpClient,
    pub identity_secret: [u8; 32],
    pub device_ed25519_secret: [u8; 32],
    pub device_x25519_secret: [u8; 32],
    pub my_id: RuneId,
    pub room_id: Option<String>,
    pub revoked_by_peer: HashMap<RuneId, Vec<rune_proto::DeviceId>>,
}

impl PreparedCallSignalPoll {
    /// Strictly decrypts & cryptographically verifies an E2EE `CallSignalPacket` (`rune_sig_e2ee == 2`).
    /// Rejects ALL plaintext, downgraded, tampered, or revoked-device signaling packets!
    pub fn open_packet(&self, mut pkt: CallSignalPacket) -> Option<CallSignalPacket> {
        let dev = rune_core::keys::DeviceKeyPair::from_bytes(
            self.device_ed25519_secret,
            self.device_x25519_secret,
        );
        let revoked = self
            .revoked_by_peer
            .get(&pkt.sender)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        match open_call_signal_json(
            &dev,
            &self.my_id,
            &pkt.sender,
            &pkt.room_id,
            &pkt.signal_json,
            revoked,
        ) {
            Ok(plain) => {
                pkt.signal_json = plain;
                Some(pkt)
            }
            Err(_) => None,
        }
    }
}

impl Drop for PreparedCallSignalPoll {
    fn drop(&mut self) {
        self.identity_secret.zeroize();
        self.device_ed25519_secret.zeroize();
        self.device_x25519_secret.zeroize();
    }
}

/// Lock-free snapshot for executing `SyncRoomVoiceStates` HTTP fan-out outside `Mutex<DaemonEngine>`.
pub struct PreparedVoiceRoomSync {
    pub session_epoch: u64,
    pub nodes: Vec<NodeEndpoint>,
    pub node_client: NodeHttpClient,
    pub identity_secret: [u8; 32],
    pub room_id: String,
}

impl Drop for PreparedVoiceRoomSync {
    fn drop(&mut self) {
        self.identity_secret.zeroize();
    }
}

/// Lock-free snapshot for executing `SyncGuildVoiceStates` HTTP fetch outside `Mutex<DaemonEngine>`.
pub struct PreparedGuildVoiceSync {
    pub session_epoch: u64,
    pub node: NodeEndpoint,
    pub node_client: NodeHttpClient,
    pub identity_secret: [u8; 32],
    pub guild_id: GuildId,
}

impl Drop for PreparedGuildVoiceSync {
    fn drop(&mut self) {
        self.identity_secret.zeroize();
    }
}

/// Lock-free snapshot for uploading freshly generated MLS KeyPackages across remote nodes in parallel.
pub struct PreparedKeyPackageReplenish {
    pub session_epoch: u64,
    pub session_epoch_handle: Arc<std::sync::atomic::AtomicU64>,
    pub node_client: NodeHttpClient,
    pub identity_secret: [u8; 32],
    pub device_pubkey: rune_proto::PublicKeyBytes,
    pub uploads: Vec<(NodeEndpoint, Vec<u8>)>,
}

impl Drop for PreparedKeyPackageReplenish {
    fn drop(&mut self) {
        self.identity_secret.zeroize();
    }
}

/// Lock-free snapshot for executing `UploadFileBlob` (base64 decode + XChaCha20-Poly1305 encrypt +
/// HTTP/P2P upload) completely outside `Mutex<DaemonEngine>`.
pub struct PreparedFileBlobUpload {
    pub session_epoch: u64,
    pub session_epoch_handle: Arc<std::sync::atomic::AtomicU64>,
    pub my_id: RuneId,
    pub my_device_id: rune_proto::DeviceId,
    pub identity_secret: [u8; 32],
    pub target_node: Option<NodeEndpoint>,
    pub guild_id: Option<GuildId>,
    pub p2p_only: bool,
    pub node_client: NodeHttpClient,
    pub p2p: Option<Arc<DaemonP2p>>,
}

impl Drop for PreparedFileBlobUpload {
    fn drop(&mut self) {
        self.identity_secret.zeroize();
    }
}

/// Lock-free snapshot for executing `DownloadFileBlob` (HTTP/P2P fetch + XChaCha20-Poly1305 decrypt +
/// base64 encode) completely outside `Mutex<DaemonEngine>`.
pub struct PreparedFileBlobDownload {
    pub session_epoch: u64,
    pub session_epoch_handle: Arc<std::sync::atomic::AtomicU64>,
    pub trusted_nodes: Vec<NodeEndpoint>,
    pub identity_secret: Option<[u8; 32]>,
    pub node_client: NodeHttpClient,
    pub hide_ip_relay_only: bool,
    pub p2p: Option<Arc<DaemonP2p>>,
    pub peer_addr: Option<EndpointAddr>,
}

impl Drop for PreparedFileBlobDownload {
    fn drop(&mut self) {
        if let Some(sec) = self.identity_secret.as_mut() {
            sec.zeroize();
        }
    }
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
    /// Rate-limits multi-device `GroupDeviceJoinRequest` broadcasts per `GroupId` (seconds).
    group_device_join_req_ts: HashMap<GroupId, i64>,
    /// In-RAM cache of verified non-revoked peer X25519 device keys (from `UserProfileCard`s & `VoiceState`s)
    /// so E2EE call signaling works seamlessly across multi-device friends AND non-friend guild voice peers!
    peer_x25519_cache: HashMap<RuneId, Vec<rune_proto::X25519PublicKeyBytes>>,
    /// In-RAM cache of verified revoked `DeviceId`s per peer (enforced in E2EE call signaling & mailboxes).
    peer_revoked_devices: HashMap<RuneId, Vec<rune_proto::DeviceId>>,
    /// Strictly RAM-only Double Ratchet sessions for `SuperSecret` DMs (zeroized on burn/lock/exit!).
    super_secret_ratchets: HashMap<(RuneId, [u8; 16]), StoredDmRatchetEntry>,
    super_secret_active_ratchet: HashMap<(RuneId, [u8; 32]), [u8; 16]>,
    /// Tracks last ephemeral-relay attempt timestamp for queued outbox items awaiting `DeliveryReceipt`.
    outbox_relay_sent_at: HashMap<MessageId, i64>,
    /// Last Unix timestamp when single-use MLS KeyPackages were replenished across nodes.
    last_kp_replenish_at: i64,
    /// Lock-free message history read handle shared with IPC so `ListMessages` never blocks on sync.
    local_reader_slot: Arc<tokio::sync::RwLock<Option<crate::profile::LocalMessageReader>>>,
    /// Lock-free health status slots so `/v1/health` NEVER blocks on `Mutex<DaemonEngine>`.
    unlocked_flag: Arc<std::sync::atomic::AtomicBool>,
    p2p_addr_slot: Arc<tokio::sync::RwLock<Option<EndpointAddr>>>,
    /// Persistent per-node WebSocket push pool (spawned lazily on first unlock inside Tokio runtime).
    node_ws: Option<crate::node_ws::NodeWsPool>,
    sync_queue: CoalescingSyncQueue,
    sync_queue_taken: bool,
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
        let sync_queue = CoalescingSyncQueue::new();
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
            group_device_join_req_ts: HashMap::new(),
            peer_x25519_cache: HashMap::new(),
            peer_revoked_devices: HashMap::new(),
            super_secret_ratchets: HashMap::new(),
            super_secret_active_ratchet: HashMap::new(),
            outbox_relay_sent_at: HashMap::new(),
            last_kp_replenish_at: 0,
            local_reader_slot: Arc::new(tokio::sync::RwLock::new(None)),
            unlocked_flag: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            p2p_addr_slot: Arc::new(tokio::sync::RwLock::new(None)),
            node_ws: None,
            sync_queue,
            sync_queue_taken: false,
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

    pub fn events_tx(&self) -> broadcast::Sender<DaemonEvent> {
        self.events_tx.clone()
    }

    pub fn node_ws(&self) -> Option<crate::node_ws::NodeWsPool> {
        self.node_ws.clone()
    }

    /// Enables the background push driver (used by `IpcState`) and returns the coalescing queue handle.
    pub fn take_sync_queue(&mut self) -> Option<CoalescingSyncQueue> {
        if self.sync_queue_taken {
            return None;
        }
        self.sync_queue_taken = true;
        self.push_driver_active = true;
        Some(self.sync_queue.clone())
    }

    pub fn sync_queue(&self) -> CoalescingSyncQueue {
        self.sync_queue.clone()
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
        if !has_loopback && nodes.is_empty() {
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
            access_tickets_by_node: HashMap::new(),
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
        if !has_loopback_test_node && nodes.is_empty() {
            // Zero-config fallback ONLY when no private/external nodes are configured.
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

    /// Updates in-RAM verified X25519 device keys & revocation list from a verified `UserProfileCard`.
    pub fn cache_peer_profile_keys(&mut self, card: &UserProfileCard) {
        let revoked: Vec<rune_proto::DeviceId> = card
            .revoked_devices
            .iter()
            .map(|r| r.device_pubkey)
            .collect();
        let mut active_keys = Vec::new();
        for dev in &card.devices {
            if !revoked.contains(&dev.device_pubkey)
                && !active_keys.contains(&dev.device_x25519_pubkey)
            {
                active_keys.push(dev.device_x25519_pubkey);
            }
        }
        if !active_keys.is_empty() {
            self.peer_x25519_cache.insert(card.rune_id, active_keys);
        }
        if revoked.is_empty() {
            self.peer_revoked_devices.remove(&card.rune_id);
        } else {
            self.peer_revoked_devices.insert(card.rune_id, revoked);
        }
    }

    /// Records a verified `VoiceState`'s certified `device_x25519_pubkey` into `peer_x25519_cache`
    /// so guild/group/DM voice peers always have an authenticated E2EE signaling key!
    pub fn cache_voice_state_key(&mut self, state: &VoiceState) {
        let revoked = self
            .peer_revoked_devices
            .get(&state.rune_id)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        if revoked.contains(&state.device_id) {
            return;
        }
        let xk = state.device_cert.device_x25519_pubkey;
        let entry = self.peer_x25519_cache.entry(state.rune_id).or_default();
        if !entry.contains(&xk) {
            entry.push(xk);
        }
    }

    /// Collects ALL locally cached verified non-revoked X25519 keys for `target` synchronously
    /// across `voice_tracker`, `peer_x25519_cache` (multi-device `UserProfileCard`s), and `friends`.
    fn cached_peer_x25519_keys_sync(&self, target: &RuneId) -> Vec<rune_proto::X25519PublicKeyBytes> {
        let mut keys = Vec::new();
        let revoked = self
            .peer_revoked_devices
            .get(target)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        if let Some(vst) = self.voice_tracker.latest_for_user(target)
            && !revoked.contains(&vst.device_id)
        {
            let xk = vst.device_cert.device_x25519_pubkey;
            if !keys.contains(&xk) {
                keys.push(xk);
            }
        }
        if let Some(cached) = self.peer_x25519_cache.get(target) {
            for xk in cached {
                if !keys.contains(xk) {
                    keys.push(*xk);
                }
            }
        }
        if let Some(s) = self.profiles.active_session()
            && let Some(f) = s.social_graph.friends.get(target)
            && let Some(xk) = f.x25519_pubkey
            && !keys.contains(&xk)
        {
            keys.push(xk);
        }
        keys
    }

    fn encrypt_call_signal_required(
        &self,
        room_id: &str,
        target: &RuneId,
        keys: &[rune_proto::X25519PublicKeyBytes],
        signal_json: &str,
    ) -> Result<String, DaemonError> {
        if keys.is_empty() {
            return Err(DaemonError::InvalidState(
                "cannot establish E2EE call signaling: target device X25519 key unavailable".into(),
            ));
        }
        let s = self
            .profiles
            .active_session()
            .ok_or(DaemonError::ProfileLocked)?;
        Ok(seal_call_signal_json(
            &s.device,
            s.device_cert.clone(),
            *target,
            keys,
            room_id,
            signal_json,
        )?)
    }

    /// Strictly decrypts & verifies an incoming E2EE `CallSignalPacket` (`rune_sig_e2ee == 2`).
    /// Drops ALL unencrypted/downgraded plaintext, tampered, or revoked-device signaling packets!
    fn decrypt_call_signal_packet(&self, mut pkt: CallSignalPacket) -> Option<CallSignalPacket> {
        let s = self.profiles.active_session()?;
        let my_id = s.identity.rune_id();
        let revoked = self
            .peer_revoked_devices
            .get(&pkt.sender)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        match open_call_signal_json(
            &s.device,
            &my_id,
            &pkt.sender,
            &pkt.room_id,
            &pkt.signal_json,
            revoked,
        ) {
            Ok(plain) => {
                pkt.signal_json = plain;
                Some(pkt)
            }
            Err(_) => None,
        }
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
        let target_x25519_keys = self.cached_peer_x25519_keys_sync(&target);
        let (dev_ed, dev_x) = s.device.to_secret_bytes();
        Ok(PreparedCallSignalSend {
            session_epoch: self.profiles.session_epoch(),
            nodes,
            node_client: self.node_client.clone(),
            identity_secret: s.identity.to_secret_bytes(),
            device_ed25519_secret: dev_ed,
            device_x25519_secret: dev_x,
            device_cert: s.device_cert.clone(),
            room_id,
            target,
            signal_json,
            target_x25519_keys,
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
            if !has_loopback && nodes.is_empty() {
                let comm = default_community_public_node();
                if !nodes.iter().any(|x| x.node_id == comm.node_id) {
                    nodes.push(comm);
                }
            }
        }
        let (dev_ed, dev_x) = s.device.to_secret_bytes();
        Ok(PreparedCallSignalPoll {
            session_epoch: self.profiles.session_epoch(),
            nodes,
            node_client: self.node_client.clone(),
            identity_secret: s.identity.to_secret_bytes(),
            device_ed25519_secret: dev_ed,
            device_x25519_secret: dev_x,
            my_id: s.identity.rune_id(),
            room_id,
            revoked_by_peer: self.peer_revoked_devices.clone(),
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
            session_epoch: self.profiles.session_epoch(),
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
            session_epoch: self.profiles.session_epoch(),
            node,
            node_client: self.node_client.clone(),
            identity_secret: s.identity.to_secret_bytes(),
            guild_id,
        })
    }

    pub fn commit_verified_voice_states(
        &mut self,
        expected_session_epoch: u64,
        states: &[VoiceState],
    ) -> bool {
        if self.profiles.session_epoch() != expected_session_epoch {
            return false;
        }
        for st in states {
            if self.voice_tracker.apply(st.clone()).is_ok() {
                self.cache_voice_state_key(st);
            }
        }
        true
    }

    /// Exports an MLS-derived 32-byte base64 SFrame media key for a guild or group voice room
    /// (`voice:guild:<hex>:<ch>` or `voice:group:<hex>`), enabling real WebRTC Insertable Streams E2EE.
    pub fn export_sframe_key_b64(&self, room_id: &str) -> Result<Option<String>, DaemonError> {
        let Some(mls) = self.mls.as_ref() else {
            return Ok(None);
        };
        if let Some(rest) = room_id.strip_prefix("voice:guild:")
            && let Some((guild_hex, _)) = rest.split_once(':')
            && let Ok(pk) = rune_proto::PublicKeyBytes::from_hex(guild_hex)
            && let Some(grp) = self.mls_groups.get(&GuildId(pk))
        {
            let secret = mls.export_sframe_secret(grp, room_id.as_bytes(), 32)?;
            return Ok(Some(base64::engine::general_purpose::STANDARD.encode(secret)));
        }
        if let Some(rest) = room_id.strip_prefix("voice:group:")
            && let Ok(pk) = rune_proto::PublicKeyBytes::from_hex(rest)
            && let Some(grp) = self.mls_group_dms.get(&GroupId(pk))
        {
            let secret = mls.export_sframe_secret(grp, room_id.as_bytes(), 32)?;
            return Ok(Some(base64::engine::general_purpose::STANDARD.encode(secret)));
        }
        Ok(None)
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
        &mut self,
        profile_id: Uuid,
        password: &str,
    ) -> Result<bool, DaemonError> {
        match self
            .profiles
            .verify_profile_password_detailed(profile_id, password)
            .await?
        {
            PasswordVerifyOutcome::Valid => Ok(true),
            PasswordVerifyOutcome::Invalid => Ok(false),
            PasswordVerifyOutcome::Wiped { was_active, reason } => {
                if was_active {
                    self.stop_session_subsystems().await;
                }
                let _ = self.events_tx.send(DaemonEvent::AccountWiped {
                    reason: reason.into(),
                });
                Ok(false)
            }
        }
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

        let (rune_id, dev_copy, device_cert, guild_ids, group_ids) = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            let (ed, x) = s.device.to_secret_bytes();
            let gids: Vec<GuildId> = s.social_graph.guilds.keys().copied().collect();
            let grps: Vec<GroupId> = s.social_graph.groups.keys().copied().collect();
            (
                s.identity.rune_id(),
                rune_core::keys::DeviceKeyPair::from_bytes(ed, x),
                s.device_cert.clone(),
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

        // Initialize monotonic voice session_seq from wall-clock milliseconds so restarts/transfers
        // always outrank stale sessions without collisions.
        self.voice_session_seq = unix_now_ms();

        self.mls_groups.clear();
        self.mls_group_dms.clear();
        if let Some(raw_mls) = self.profiles.load_encrypted_mls_snapshot().await? {
            let mut mls = MlsClient::import_snapshot(&raw_mls)?;
            let upgraded = !mls.is_certified();
            mls.ensure_certified(&dev_copy, device_cert)?;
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
            if upgraded {
                self.persist_mls_state().await?;
            }
        } else {
            self.mls = Some(MlsClient::new_certified(&dev_copy, device_cert)?);
            self.persist_mls_state().await?;
        }

        let (pid_warm, friend_ids_warm) = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            let mut ids: Vec<RuneId> = s.social_graph.friends.keys().copied().collect();
            ids.push(s.identity.rune_id());
            (s.profile_id, ids)
        };
        for fid in friend_ids_warm {
            if let Ok(Some(card)) = self.profiles.storage().load_user_profile(pid_warm, &fid).await
                && verify_user_profile_card(&card).is_ok()
            {
                self.cache_peer_profile_keys(&card);
            }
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
            let wake_q = self.sync_queue.clone();
            let mut raw_rx = rx;
            self.p2p_wakeup_task = Some(tokio::spawn(async move {
                while let Some(ev) = raw_rx.recv().await {
                    if fwd_tx.send(ev).await.is_err() {
                        break;
                    }
                    wake_q.push(crate::node_ws::NodePushAction::DrainP2pInbox).await;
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
                    self.sync_queue.clone(),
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
        self.group_device_join_req_ts.clear();
        self.peer_x25519_cache.clear();
        self.peer_revoked_devices.clear();
        for (_, mut entry) in self.super_secret_ratchets.drain() {
            entry.state.burn();
        }
        self.super_secret_active_ratchet.clear();
        self.outbox_relay_sent_at.clear();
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


    /// Snapshots session credentials and node/P2P handles under a brief lock so `UploadFileBlob`
    /// runs base64 decode, XChaCha20-Poly1305 encryption, and network/P2P upload completely
    /// outside `Mutex<DaemonEngine>`.
    pub fn prepare_upload_file_blob(
        &self,
        node: Option<NodeEndpoint>,
        guild_id: Option<GuildId>,
        p2p_only: bool,
    ) -> Result<PreparedFileBlobUpload, DaemonError> {
        let s = self
            .profiles
            .active_session()
            .ok_or(DaemonError::ProfileLocked)?;
        let target_node = node
            .or_else(|| {
                s.social_graph
                    .known_nodes
                    .iter()
                    .find(|n| !is_loopback_node(n))
                    .cloned()
            })
            .or_else(|| s.social_graph.known_nodes.first().cloned());
        Ok(PreparedFileBlobUpload {
            session_epoch: self.profiles.session_epoch(),
            session_epoch_handle: self.profiles.session_epoch_handle(),
            my_id: s.identity.rune_id(),
            my_device_id: s.device.device_id(),
            identity_secret: s.identity.to_secret_bytes(),
            target_node,
            guild_id,
            p2p_only,
            node_client: self.node_client.clone(),
            p2p: self.p2p.clone(),
        })
    }

    /// Snapshots trusted nodes, optional signing identity, and P2P peer address under a brief lock
    /// so `DownloadFileBlob` runs network/P2P download, decryption, and base64 encoding completely
    /// outside `Mutex<DaemonEngine>`.
    pub fn prepare_download_file_blob(
        &self,
        peer_owner: Option<&RuneId>,
    ) -> PreparedFileBlobDownload {
        let trusted_nodes = self.collect_known_and_guild_nodes();
        let identity_secret = self
            .profiles
            .active_session()
            .map(|s| s.identity.to_secret_bytes());
        let peer_addr = peer_owner.and_then(|peer_id| self.peer_addrs.get(peer_id).cloned());
        PreparedFileBlobDownload {
            session_epoch: self.profiles.session_epoch(),
            session_epoch_handle: self.profiles.session_epoch_handle(),
            trusted_nodes,
            identity_secret,
            node_client: self.node_client.clone(),
            hide_ip_relay_only: self.hide_ip_relay_only,
            p2p: self.p2p.clone(),
            peer_addr,
        }
    }

    /// Applies a node-returned `AccountTombstone` ONLY if the daemon is still on `expected_session_epoch`.
    pub async fn apply_remote_account_tombstone_if_epoch(
        &mut self,
        expected_session_epoch: u64,
        tombstone: Box<rune_proto::AccountTombstone>,
    ) -> Result<(), DaemonError> {
        if self.profiles.session_epoch() != expected_session_epoch {
            return Err(DaemonError::ProfileLocked);
        }
        self.handle_node_result::<()>(Err(DaemonError::RemoteAccountDeleted(Some(tombstone))))
            .await
    }
}

mod dm;
mod group;
mod guild;
mod nodes_vault;
mod profile_lifecycle;
mod social;
mod sync;
mod voice;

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

/// Embeds UI forward display metadata (`f`) into a daemon-verified message body while preserving
/// only safe media fields (`t`, `a`, `v`) and stripping source-scope contextual fields (`r` reply,
/// `w` whisper, `p` forum post, `c` call log) so stale context never leaks into the target chat.
fn embed_forward_metadata_in_body(
    body: &str,
    sender_name: Option<&str>,
    original_time: Option<&str>,
) -> String {
    const RICH_PREFIX: &str = "\u{2063}RUNE_RICH\u{2063}";
    let fwd_obj = serde_json::json!({
        "senderName": sender_name,
        "originalTime": original_time.unwrap_or(""),
    });
    if let Some(raw_json) = body.strip_prefix(RICH_PREFIX)
        && let Ok(mut val) = serde_json::from_str::<serde_json::Value>(raw_json)
        && let Some(map) = val.as_object_mut()
    {
        map.remove("r");
        map.remove("w");
        map.remove("p");
        map.remove("c");
        map.insert("f".into(), fwd_obj);
        return format!("{RICH_PREFIX}{val}");
    }
    let wrapped = serde_json::json!({
        "t": body,
        "f": fwd_obj,
    });
    format!("{RICH_PREFIX}{wrapped}")
}

/// Strips prior forward/reply/whisper metadata from a `\u{2063}RUNE_RICH\u{2063}` body when
/// `hide_original_sender` is requested without explicit UI display strings so previous forward
/// attribution (`f.senderName`) is never leaked.
fn scrub_forwarded_rich_body(body: &str, strip_forward_meta: bool) -> String {
    const RICH_PREFIX: &str = "\u{2063}RUNE_RICH\u{2063}";
    if let Some(raw_json) = body.strip_prefix(RICH_PREFIX)
        && let Ok(mut val) = serde_json::from_str::<serde_json::Value>(raw_json)
        && let Some(map) = val.as_object_mut()
    {
        map.remove("r");
        map.remove("w");
        map.remove("p");
        map.remove("c");
        if strip_forward_meta {
            map.remove("f");
        }
        return format!("{RICH_PREFIX}{val}");
    }
    body.to_string()
}

/// Renders an MLS guild message `body` + `attachments`, preserving `ContentPayload::ExternalRef`
/// metadata using the UI's `\u{2063}RUNE_RICH\u{2063}` attachment envelope when text is empty.
fn render_guild_message_body(body: &ContentPayload, attachments: &[ContentPayload]) -> String {
    let text = match body {
        ContentPayload::ExternalRef(r) => {
            if let Ok(blob_ref_json) = serde_json::to_string(r) {
                let compact = serde_json::json!({
                    "t": "",
                    "a": {
                        "filename": r.filename.clone().unwrap_or_else(|| "file".into()),
                        "mimeType": r.mime_type,
                        "sizeBytes": r.size_bytes,
                        "blobRefJson": blob_ref_json,
                    }
                });
                return format!("\u{2063}RUNE_RICH\u{2063}{compact}");
            }
            String::new()
        }
        other => other.as_inline_str().unwrap_or("").to_string(),
    };
    if text.is_empty()
        && let Some(ContentPayload::ExternalRef(r)) = attachments.first()
        && let Ok(blob_ref_json) = serde_json::to_string(r)
    {
        let compact = serde_json::json!({
            "t": "",
            "a": {
                "filename": r.filename.clone().unwrap_or_else(|| "file".into()),
                "mimeType": r.mime_type,
                "sizeBytes": r.size_bytes,
                "blobRefJson": blob_ref_json,
            }
        });
        return format!("\u{2063}RUNE_RICH\u{2063}{compact}");
    }
    text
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
    drop(push_unique);
    let has_loopback = graph.known_nodes.iter().any(is_loopback_node);
    if !has_loopback && out.is_empty() {
        out.push(default_community_public_node());
    }
    // 4. Loopback fallback (local unit tests / single-host dev only).
    if let Some(friend) = graph.friends.get(peer) {
        for h in &friend.routing_hints {
            if h.api_url.is_some() && !out.iter().any(|n| n.node_id == h.node_id) {
                out.push(h.clone());
            }
        }
    }
    for n in &graph.known_nodes {
        if n.api_url.is_some() && !out.iter().any(|x| x.node_id == n.node_id) {
            out.push(n.clone());
        }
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

fn unix_now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(1)
}
