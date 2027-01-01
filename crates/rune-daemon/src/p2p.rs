use std::{
    collections::{HashMap, VecDeque},
    net::SocketAddr,
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use iroh::{
    Endpoint, EndpointAddr, EndpointId, RelayMap, RelayMode, RelayUrl, SecretKey,
    endpoint::{RecvStream, SendStream, presets},
};
use rune_core::{
    keys::{DeviceKeyPair, IdentityKeyPair, verify_ed25519},
    outbox::SealedPeerPacket,
};
use rune_proto::{
    BlobId, ChatId, DeviceId, GroupConfig, GroupId, Hash32, MessageId, PrivacyLevel, ReceiptStatus,
    RuneId, SignatureBytes, UserProfileCard, VoiceState,
};
use rune_updater::{cache::ReleaseCache, manifest::TrustedReleaseKey};
use serde::{Deserialize, Serialize};
use tokio::sync::{Mutex, RwLock, Semaphore, mpsc};

use crate::error::DaemonError;

/// ALPN for direct device-to-device Rune P2P messages (`Shadow`, `Secret`, `SuperSecret`, P2P blobs).
pub const RUNE_PEER_ALPN: &[u8] = b"/rune/peer/1";

const MAX_PEER_FRAME_BYTES: usize = 32 * 1024 * 1024; // 32 MiB max single P2P frame
const PEER_CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
const PEER_STREAM_TIMEOUT: Duration = Duration::from_secs(30);
const PEER_AUTH_MAX_SKEW_SECS: i64 = 300;
const MAX_DAEMON_CONNS_TOTAL: usize = 64;
const MAX_DAEMON_CONNS_PER_PEER: usize = 4;
const MAX_DAEMON_STREAMS_PER_CONN: usize = 16;
const MAX_HOSTED_P2P_BLOBS: usize = 64;
const MAX_REPLAY_CACHE_ENTRIES: usize = 4096;

const DOMAIN_PEER_DM: &[u8] = b"rune:v1:peer-dm:";
const DOMAIN_PEER_BURN: &[u8] = b"rune:v1:peer-burn:";
const DOMAIN_PEER_CHAT_CTRL: &[u8] = b"rune:v1:peer-chat-ctrl:";

/// Signed 1-click P2P control & signaling messages between peers (authenticated + replay-protected).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum PeerChatControlKind {
    /// 1-click DM sub-chat creation (same `chat_id` & `chat_level` immediately active on both sides).
    CreateDmChat {
        chat_id: ChatId,
        chat_level: PrivacyLevel,
        title: Option<String>,
    },
    /// Unilateral 1-click DM privacy downgrade (`Secret -> Shadow -> Common`).
    DowngradeDmChat {
        chat_id: ChatId,
        new_level: PrivacyLevel,
    },
    /// Signed Group DM config update + optional MLS Welcome (for added member) or Commit.
    GroupConfigUpdate {
        config: Box<GroupConfig>,
        welcome_bytes: Option<Vec<u8>>,
        commit_bytes: Option<Vec<u8>>,
    },
    /// Encrypted Group DM MLS application envelope (for P2P groups & live fanout).
    GroupEnvelope {
        group_id: GroupId,
        msg_id: MessageId,
        mls_epoch: u64,
        ciphertext: Vec<u8>,
        expires_at: Option<i64>,
    },
    /// Delivery or Read receipt.
    DeliveryReceipt {
        scope_id: String,
        msg_id: MessageId,
        status: ReceiptStatus,
        at: i64,
    },
    /// Self-signed `UserProfileCard` propagation.
    ProfileCard(Box<UserProfileCard>),
    /// Signed single-device `VoiceState` update.
    VoiceStateUpdate(Box<VoiceState>),
    /// Automatic P2P `iroh::EndpointAddr` exchange between friends for direct QUIC punching.
    PeerEndpointAnnounce {
        endpoint_addr_json: String,
    },
    /// Cryptographically private Whisper (`/w`) inside a Guild or Group — delivered ONLY to chosen recipients!
    WhisperMessage {
        scope_id: String,
        channel_id: rune_proto::ChannelId,
        msg_id: MessageId,
        recipients: Vec<RuneId>,
        body: String,
        created_at: i64,
        expires_at: Option<i64>,
    },
    /// Cryptographically authenticated mutual friend introduction sent when adding a peer via Contact Rune.
    FriendHello {
        display_name: String,
        x25519_pubkey: rune_proto::X25519PublicKeyBytes,
        routing_hints: Vec<rune_proto::NodeEndpoint>,
        profile_card: Option<Box<UserProfileCard>>,
        /// When `true`, receiver sends back a single reciprocal `FriendHello` (`request_reciprocal: false`).
        request_reciprocal: bool,
    },
    /// Authenticated network-propagated DM / Group DM message edit (author-only).
    MessageEdit {
        scope_id: String,
        channel_id: rune_proto::ChannelId,
        target_msg_id: MessageId,
        new_body: String,
        edited_at: i64,
    },
    /// Authenticated network-propagated DM / Group DM message delete (author or group `DELETE_ANY`).
    MessageDelete {
        scope_id: String,
        channel_id: rune_proto::ChannelId,
        target_msg_id: MessageId,
        deleted_at: i64,
    },
    /// Multi-device Group DM onboarding request sent by a sibling device (`sender_rune_id == my_id`)
    /// carrying a fresh certified MLS `KeyPackage` so an active device adds it to the MLS group
    /// and replies with `GroupConfigUpdate { config, welcome_bytes: Some(..), commit_bytes: None }`.
    GroupDeviceJoinRequest {
        group_id: GroupId,
        device_id: DeviceId,
        key_package_bytes: Vec<u8>,
    },
    /// Multi-device self-copy of a Group DM message sent from one of our own devices so all
    /// linked devices display outbound group messages immediately without waiting on MLS echo.
    GroupSelfMessageCopy {
        group_id: GroupId,
        channel_id: rune_proto::ChannelId,
        msg_id: MessageId,
        privacy_level: PrivacyLevel,
        body: String,
        expires_at: Option<i64>,
        created_at: i64,
    },
}

/// Direct device-to-device P2P wire request (never hits storage nodes).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum PeerWireRequest {
    DirectMessage {
        msg_id: MessageId,
        sender_rune_id: RuneId,
        sender_device_id: DeviceId,
        recipient_rune_id: RuneId,
        privacy_level: PrivacyLevel,
        packet: SealedPeerPacket,
        timestamp: i64,
        signature: SignatureBytes,
    },
    BurnSuperSecret {
        sender_rune_id: RuneId,
        recipient_rune_id: RuneId,
        timestamp: i64,
        signature: SignatureBytes,
    },
    ChatControl {
        sender_rune_id: RuneId,
        recipient_rune_id: RuneId,
        control: PeerChatControlKind,
        timestamp: i64,
        signature: SignatureBytes,
    },
    FetchP2pBlob {
        blob_id: BlobId,
    },
    /// Queries a peer for its cached Ed25519-signed `latest.json` release manifest.
    GetReleaseManifest,
    /// Downloads a bounded chunk of a signature-verified release artifact directly over `iroh` P2P.
    FetchReleaseChunk {
        blake3: String,
        offset: u64,
        len: u32,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum PeerWireResponse {
    Ack,
    BlobData(Vec<u8>),
    ReleaseManifest(Option<Vec<u8>>),
    ReleaseChunk {
        total_size: u64,
        offset: u64,
        data: Vec<u8>,
    },
    Error(String),
}

/// Authenticated incoming P2P event handed off from `DaemonP2p` listener to `DaemonEngine`.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum IncomingP2pEvent {
    DirectMessage {
        msg_id: MessageId,
        sender_rune_id: RuneId,
        sender_device_id: DeviceId,
        privacy_level: PrivacyLevel,
        packet: SealedPeerPacket,
        timestamp: i64,
    },
    BurnSuperSecret {
        sender_rune_id: RuneId,
    },
    ChatControl {
        sender_rune_id: RuneId,
        control: PeerChatControlKind,
    },
}

pub fn sign_peer_dm(
    identity: &IdentityKeyPair,
    msg_id: &MessageId,
    recipient: &RuneId,
    privacy_level: PrivacyLevel,
    packet: &SealedPeerPacket,
    timestamp: i64,
) -> Result<SignatureBytes, DaemonError> {
    let bytes = canonical_peer_dm_bytes(
        msg_id,
        &identity.rune_id(),
        recipient,
        privacy_level,
        packet,
        timestamp,
    )?;
    Ok(identity.sign(&bytes))
}

pub fn sign_peer_burn(
    identity: &IdentityKeyPair,
    recipient: &RuneId,
    timestamp: i64,
) -> SignatureBytes {
    let bytes = canonical_peer_burn_bytes(&identity.rune_id(), recipient, timestamp);
    identity.sign(&bytes)
}

pub fn sign_peer_chat_control(
    identity: &IdentityKeyPair,
    recipient: &RuneId,
    control: &PeerChatControlKind,
    timestamp: i64,
) -> Result<SignatureBytes, DaemonError> {
    let bytes = canonical_peer_chat_ctrl_bytes(&identity.rune_id(), recipient, control, timestamp)?;
    Ok(identity.sign(&bytes))
}

fn canonical_peer_dm_bytes(
    msg_id: &MessageId,
    sender: &RuneId,
    recipient: &RuneId,
    privacy_level: PrivacyLevel,
    packet: &SealedPeerPacket,
    timestamp: i64,
) -> Result<Vec<u8>, DaemonError> {
    let pkt_raw = postcard::to_allocvec(packet)
        .map_err(|e| DaemonError::Proto(rune_proto::ProtoError::Serialization(e.to_string())))?;
    let pkt_hash = Hash32::blake3(&pkt_raw);
    let mut out = Vec::with_capacity(DOMAIN_PEER_DM.len() + 121);
    out.extend_from_slice(DOMAIN_PEER_DM);
    out.extend_from_slice(msg_id.0.as_bytes());
    out.extend_from_slice(sender.0.as_bytes());
    out.extend_from_slice(recipient.0.as_bytes());
    out.push(privacy_level as u8);
    out.extend_from_slice(&timestamp.to_le_bytes());
    out.extend_from_slice(pkt_hash.as_bytes());
    Ok(out)
}

fn canonical_peer_burn_bytes(sender: &RuneId, recipient: &RuneId, timestamp: i64) -> Vec<u8> {
    let mut out = Vec::with_capacity(DOMAIN_PEER_BURN.len() + 72);
    out.extend_from_slice(DOMAIN_PEER_BURN);
    out.extend_from_slice(sender.0.as_bytes());
    out.extend_from_slice(recipient.0.as_bytes());
    out.extend_from_slice(&timestamp.to_le_bytes());
    out
}

fn canonical_peer_chat_ctrl_bytes(
    sender: &RuneId,
    recipient: &RuneId,
    control: &PeerChatControlKind,
    timestamp: i64,
) -> Result<Vec<u8>, DaemonError> {
    let ctrl_raw = postcard::to_allocvec(control)
        .map_err(|e| DaemonError::Proto(rune_proto::ProtoError::Serialization(e.to_string())))?;
    let mut out = Vec::with_capacity(DOMAIN_PEER_CHAT_CTRL.len() + 72 + ctrl_raw.len());
    out.extend_from_slice(DOMAIN_PEER_CHAT_CTRL);
    out.extend_from_slice(sender.0.as_bytes());
    out.extend_from_slice(recipient.0.as_bytes());
    out.extend_from_slice(&timestamp.to_le_bytes());
    out.extend_from_slice(&ctrl_raw);
    Ok(out)
}

#[derive(Clone)]
struct PeerConnTracker {
    max_total: usize,
    max_per_peer: usize,
    counts: Arc<Mutex<HashMap<EndpointId, usize>>>,
}

struct PeerConnPermit {
    peer: EndpointId,
    counts: Arc<Mutex<HashMap<EndpointId, usize>>>,
}

impl Drop for PeerConnPermit {
    fn drop(&mut self) {
        let peer = self.peer;
        let counts = Arc::clone(&self.counts);
        if let Ok(mut map) = counts.try_lock() {
            decrement_peer(&mut map, peer);
        } else {
            tokio::spawn(async move {
                let mut map = counts.lock().await;
                decrement_peer(&mut map, peer);
            });
        }
    }
}

fn decrement_peer(map: &mut HashMap<EndpointId, usize>, peer: EndpointId) {
    if let Some(c) = map.get_mut(&peer) {
        *c = c.saturating_sub(1);
        if *c == 0 {
            map.remove(&peer);
        }
    }
}

impl PeerConnTracker {
    fn new(max_total: usize, max_per_peer: usize) -> Self {
        Self {
            max_total,
            max_per_peer,
            counts: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    async fn try_acquire(&self, peer: EndpointId) -> Option<PeerConnPermit> {
        let mut map = self.counts.lock().await;
        let total: usize = map.values().sum();
        if total >= self.max_total {
            return None;
        }
        let per_peer = map.get(&peer).copied().unwrap_or(0);
        if per_peer >= self.max_per_peer {
            return None;
        }
        *map.entry(peer).or_insert(0) += 1;
        Some(PeerConnPermit {
            peer,
            counts: Arc::clone(&self.counts),
        })
    }
}

const MAX_HOSTED_P2P_BLOB_BYTES: usize = 256 * 1024 * 1024; // 256 MiB hard RAM cap

#[derive(Default)]
struct HostedBlobStore {
    blobs: HashMap<BlobId, Vec<u8>>,
    order: VecDeque<BlobId>,
    total_bytes: usize,
}

impl HostedBlobStore {
    fn insert(&mut self, blob_id: BlobId, ciphertext: Vec<u8>) {
        if self.blobs.contains_key(&blob_id) || ciphertext.len() > MAX_HOSTED_P2P_BLOB_BYTES {
            return;
        }
        let incoming = ciphertext.len();
        while self.blobs.len() >= MAX_HOSTED_P2P_BLOBS
            || self.total_bytes.saturating_add(incoming) > MAX_HOSTED_P2P_BLOB_BYTES
        {
            if let Some(oldest) = self.order.pop_front() {
                if let Some(removed) = self.blobs.remove(&oldest) {
                    self.total_bytes = self.total_bytes.saturating_sub(removed.len());
                }
            } else {
                self.total_bytes = 0;
                break;
            }
        }
        self.total_bytes = self.total_bytes.saturating_add(incoming);
        self.order.push_back(blob_id);
        self.blobs.insert(blob_id, ciphertext);
    }

    fn get(&self, blob_id: &BlobId) -> Option<&Vec<u8>> {
        self.blobs.get(blob_id)
    }
}

/// Shared P2P release seeder state exposed over `DaemonP2p`.
#[derive(Clone)]
struct PeerReleaseSeeder {
    cache: ReleaseCache,
    trusted_keys: Vec<TrustedReleaseKey>,
    enabled: bool,
}

/// Device-level `iroh` QUIC P2P endpoint for direct DMs (`Shadow`/`Secret`/`SuperSecret`),
/// direct P2P blob seeding, and voluntary P2P update chunk seeding (zero hardcoded n0 relays!).
pub struct DaemonP2p {
    endpoint: Endpoint,
    hosted_blobs: Arc<RwLock<HostedBlobStore>>,
    release_seeder: Arc<RwLock<Option<PeerReleaseSeeder>>>,
    replay_cache: Arc<Mutex<HashMap<Hash32, i64>>>,
    /// Persistent QUIC connection pool per `EndpointId` (eliminates per-RPC QUIC/TLS handshake churn!).
    conn_pool: Arc<Mutex<HashMap<EndpointId, iroh::endpoint::Connection>>>,
    accept_task: tokio::task::JoinHandle<()>,
}

impl DaemonP2p {
    pub async fn bind(
        my_rune_id: RuneId,
        device: &DeviceKeyPair,
        bind_addr: Option<SocketAddr>,
        custom_relays: Vec<RelayUrl>,
    ) -> Result<(Self, mpsc::Receiver<IncomingP2pEvent>), DaemonError> {
        let (ed_secret, _) = device.to_secret_bytes();
        let secret = SecretKey::from_bytes(&ed_secret);
        let relay_mode = if custom_relays.is_empty() {
            RelayMode::Disabled
        } else {
            RelayMode::Custom(RelayMap::from_iter(custom_relays))
        };

        let mut builder = Endpoint::builder(presets::Minimal)
            .secret_key(secret)
            .relay_mode(relay_mode)
            .alpns(vec![RUNE_PEER_ALPN.to_vec()]);
        if let Some(addr) = bind_addr {
            builder = builder
                .bind_addr(addr)
                .map_err(|e| DaemonError::Network(format!("invalid P2P bind addr: {e}")))?;
        }
        let endpoint = builder
            .bind()
            .await
            .map_err(|e| DaemonError::Network(format!("failed to bind daemon iroh: {e}")))?;

        let hosted_blobs = Arc::new(RwLock::new(HostedBlobStore::default()));
        let release_seeder: Arc<RwLock<Option<PeerReleaseSeeder>>> = Arc::new(RwLock::new(None));
        let replay_cache: Arc<Mutex<HashMap<Hash32, i64>>> =
            Arc::new(Mutex::new(HashMap::new()));
        let tracker = PeerConnTracker::new(MAX_DAEMON_CONNS_TOTAL, MAX_DAEMON_CONNS_PER_PEER);
        let (tx, rx) = mpsc::channel(256);

        let ep_clone = endpoint.clone();
        let blobs_clone = Arc::clone(&hosted_blobs);
        let seeder_clone = Arc::clone(&release_seeder);
        let replay_clone = Arc::clone(&replay_cache);
        let accept_task = tokio::spawn(async move {
            while let Some(incoming) = ep_clone.accept().await {
                let tx_i = tx.clone();
                let blobs_i = Arc::clone(&blobs_clone);
                let seeder_i = Arc::clone(&seeder_clone);
                let replay_i = Arc::clone(&replay_clone);
                let tracker_i = tracker.clone();
                tokio::spawn(async move {
                    let Ok(conn) = incoming.await else {
                        return;
                    };
                    let peer_id = conn.remote_id();
                    let Some(_conn_permit) = tracker_i.try_acquire(peer_id).await else {
                        conn.close(1u32.into(), b"too many connections");
                        return;
                    };
                    let stream_sem = Arc::new(Semaphore::new(MAX_DAEMON_STREAMS_PER_CONN));

                    while let Ok((mut send, mut recv)) = conn.accept_bi().await {
                        let Ok(stream_permit) = Arc::clone(&stream_sem).acquire_owned().await
                        else {
                            break;
                        };
                        let tx_s = tx_i.clone();
                        let blobs_s = Arc::clone(&blobs_i);
                        let seeder_s = Arc::clone(&seeder_i);
                        let replay_s = Arc::clone(&replay_i);
                        tokio::spawn(async move {
                            let _guard = stream_permit;
                            let req_bytes = match tokio::time::timeout(
                                PEER_STREAM_TIMEOUT,
                                read_frame(&mut recv),
                            )
                            .await
                            {
                                Ok(Ok(b)) => b,
                                _ => return,
                            };
                            let req: PeerWireRequest = match postcard::from_bytes(&req_bytes) {
                                Ok(r) => r,
                                Err(e) => {
                                    let _ = write_resp(
                                        &mut send,
                                        &PeerWireResponse::Error(e.to_string()),
                                    )
                                    .await;
                                    return;
                                }
                            };
                            let resp = handle_peer_request(
                                my_rune_id,
                                req,
                                &tx_s,
                                &blobs_s,
                                &seeder_s,
                                &replay_s,
                            )
                            .await;
                            let _ = tokio::time::timeout(
                                PEER_STREAM_TIMEOUT,
                                write_resp(&mut send, &resp),
                            )
                            .await;
                        });
                    }
                });
            }
        });

        Ok((
            Self {
                endpoint,
                hosted_blobs,
                release_seeder,
                replay_cache,
                conn_pool: Arc::new(Mutex::new(HashMap::new())),
                accept_task,
            },
            rx,
        ))
    }

    pub fn endpoint_addr(&self) -> EndpointAddr {
        self.endpoint.addr()
    }

    pub fn endpoint(&self) -> &Endpoint {
        &self.endpoint
    }

    /// Configures voluntary P2P seeding of locally cached, Ed25519-verified Rune updates.
    pub async fn configure_release_seeder(
        &self,
        cache: ReleaseCache,
        trusted_keys: Vec<TrustedReleaseKey>,
        enabled: bool,
    ) {
        *self.release_seeder.write().await = Some(PeerReleaseSeeder {
            cache,
            trusted_keys,
            enabled,
        });
    }

    /// Registers an encrypted blob locally for direct P2P serving (files exceeding node limits).
    pub async fn host_p2p_blob(&self, blob_id: BlobId, ciphertext: Vec<u8>) {
        self.hosted_blobs.write().await.insert(blob_id, ciphertext);
    }

    /// Acquires a pooled live QUIC `Connection` to `peer_addr` (zero handshake on cache hit),
    /// or dials a fresh one and caches it for subsequent RPCs.
    async fn get_or_connect(
        &self,
        peer_addr: EndpointAddr,
    ) -> Result<iroh::endpoint::Connection, DaemonError> {
        const MAX_POOLED_CONNS: usize = 64;
        let peer_id = peer_addr.id;
        {
            let mut pool = self.conn_pool.lock().await;
            if let Some(existing) = pool.get(&peer_id) {
                if existing.close_reason().is_none() {
                    return Ok(existing.clone());
                }
                pool.remove(&peer_id);
            }
        }
        let conn = tokio::time::timeout(
            PEER_CONNECT_TIMEOUT,
            self.endpoint.connect(peer_addr, RUNE_PEER_ALPN),
        )
        .await
        .map_err(|_| DaemonError::PeerOffline)?
        .map_err(|_| DaemonError::PeerOffline)?;
        {
            let mut pool = self.conn_pool.lock().await;
            pool.retain(|_, c| c.close_reason().is_none());
            if pool.len() >= MAX_POOLED_CONNS
                && let Some(evict) = pool.keys().next().copied()
            {
                pool.remove(&evict);
            }
            pool.insert(peer_id, conn.clone());
        }
        Ok(conn)
    }

    /// Sends a direct P2P wire request to another peer's `EndpointAddr` reusing pooled QUIC connections.
    pub async fn send_request(
        &self,
        peer_addr: EndpointAddr,
        req: &PeerWireRequest,
    ) -> Result<PeerWireResponse, DaemonError> {
        let req_bytes = postcard::to_allocvec(req)
            .map_err(|e| DaemonError::Proto(rune_proto::ProtoError::Serialization(e.to_string())))?;
        let peer_id = peer_addr.id;

        // Attempt 1 (pooled connection) + 1 transparent reconnect attempt if pooled socket went stale.
        for attempt in 0..2 {
            let conn = self.get_or_connect(peer_addr.clone()).await?;
            let open_res = conn.open_bi().await;
            let (mut send, mut recv) = match open_res {
                Ok(pair) => pair,
                Err(_) if attempt == 0 => {
                    self.conn_pool.lock().await.remove(&peer_id);
                    continue;
                }
                Err(e) => return Err(DaemonError::Network(format!("P2P open_bi failed: {e}"))),
            };

            let io_res: Result<Vec<u8>, DaemonError> = async {
                tokio::time::timeout(PEER_STREAM_TIMEOUT, write_frame(&mut send, &req_bytes))
                    .await
                    .map_err(|_| DaemonError::Network("P2P write timeout".into()))??;
                let resp_bytes =
                    tokio::time::timeout(PEER_STREAM_TIMEOUT, read_frame(&mut recv))
                        .await
                        .map_err(|_| DaemonError::Network("P2P read timeout".into()))??;
                Ok(resp_bytes)
            }
            .await;

            match io_res {
                Ok(resp_bytes) => {
                    let resp: PeerWireResponse = postcard::from_bytes(&resp_bytes).map_err(|e| {
                        DaemonError::Proto(rune_proto::ProtoError::Serialization(e.to_string()))
                    })?;
                    return Ok(resp);
                }
                Err(_) if attempt == 0 => {
                    self.conn_pool.lock().await.remove(&peer_id);
                    continue;
                }
                Err(e) => return Err(e),
            }
        }
        Err(DaemonError::PeerOffline)
    }

    /// Cryptographically verifies a `PeerWireRequest` delivered through a node's RAM-only
    /// ephemeral relay using the exact same Ed25519 signature, clock-skew, and replay rules.
    pub async fn verify_relayed_request(
        &self,
        my_rune_id: RuneId,
        expected_sender: RuneId,
        raw_bytes: &[u8],
    ) -> Result<IncomingP2pEvent, DaemonError> {
        let req: PeerWireRequest = postcard::from_bytes(raw_bytes)
            .map_err(|e| DaemonError::Proto(rune_proto::ProtoError::Serialization(e.to_string())))?;
        let now = unix_now();
        match req {
            PeerWireRequest::DirectMessage {
                msg_id,
                sender_rune_id,
                sender_device_id,
                recipient_rune_id,
                privacy_level,
                packet,
                timestamp,
                signature,
            } => {
                if sender_rune_id != expected_sender
                    || recipient_rune_id != my_rune_id
                    || matches!(privacy_level, PrivacyLevel::Common)
                {
                    return Err(DaemonError::InvalidState(
                        "invalid relayed DM sender/recipient/privacy".into(),
                    ));
                }
                if (now - timestamp).abs() > PEER_AUTH_MAX_SKEW_SECS {
                    return Err(DaemonError::InvalidState("relayed DM timestamp skew".into()));
                }
                let canonical = canonical_peer_dm_bytes(
                    &msg_id,
                    &sender_rune_id,
                    &recipient_rune_id,
                    privacy_level,
                    &packet,
                    timestamp,
                )?;
                verify_ed25519(&sender_rune_id.0, &canonical, &signature)?;
                let mut rk = Vec::with_capacity(68);
                rk.extend_from_slice(b"dm:");
                rk.extend_from_slice(signature.as_bytes());
                if !record_replay_key(&self.replay_cache, Hash32::blake3(&rk), timestamp, now).await
                {
                    return Err(DaemonError::InvalidState("replayed DM".into()));
                }
                Ok(IncomingP2pEvent::DirectMessage {
                    msg_id,
                    sender_rune_id,
                    sender_device_id,
                    privacy_level,
                    packet,
                    timestamp,
                })
            }
            PeerWireRequest::BurnSuperSecret {
                sender_rune_id,
                recipient_rune_id,
                timestamp,
                signature,
            } => {
                if sender_rune_id != expected_sender || recipient_rune_id != my_rune_id {
                    return Err(DaemonError::InvalidState("relayed burn mismatch".into()));
                }
                if (now - timestamp).abs() > PEER_AUTH_MAX_SKEW_SECS {
                    return Err(DaemonError::InvalidState("relayed burn timestamp skew".into()));
                }
                let canonical =
                    canonical_peer_burn_bytes(&sender_rune_id, &recipient_rune_id, timestamp);
                verify_ed25519(&sender_rune_id.0, &canonical, &signature)?;
                let mut rk = Vec::with_capacity(70);
                rk.extend_from_slice(b"burn:");
                rk.extend_from_slice(signature.as_bytes());
                if !record_replay_key(&self.replay_cache, Hash32::blake3(&rk), timestamp, now).await
                {
                    return Err(DaemonError::InvalidState("replayed burn".into()));
                }
                Ok(IncomingP2pEvent::BurnSuperSecret { sender_rune_id })
            }
            PeerWireRequest::ChatControl {
                sender_rune_id,
                recipient_rune_id,
                control,
                timestamp,
                signature,
            } => {
                if sender_rune_id != expected_sender || recipient_rune_id != my_rune_id {
                    return Err(DaemonError::InvalidState("relayed control mismatch".into()));
                }
                if (now - timestamp).abs() > PEER_AUTH_MAX_SKEW_SECS {
                    return Err(DaemonError::InvalidState(
                        "relayed control timestamp skew".into(),
                    ));
                }
                let canonical = canonical_peer_chat_ctrl_bytes(
                    &sender_rune_id,
                    &recipient_rune_id,
                    &control,
                    timestamp,
                )?;
                verify_ed25519(&sender_rune_id.0, &canonical, &signature)?;
                let mut rk = Vec::with_capacity(70);
                rk.extend_from_slice(b"ctrl:");
                rk.extend_from_slice(signature.as_bytes());
                if !record_replay_key(&self.replay_cache, Hash32::blake3(&rk), timestamp, now).await
                {
                    return Err(DaemonError::InvalidState("replayed control".into()));
                }
                Ok(IncomingP2pEvent::ChatControl {
                    sender_rune_id,
                    control,
                })
            }
            _ => Err(DaemonError::InvalidState(
                "unsupported PeerWireRequest variant over ephemeral relay".into(),
            )),
        }
    }

    pub async fn shutdown(&self) {
        self.accept_task.abort();
        let conns: Vec<iroh::endpoint::Connection> =
            self.conn_pool.lock().await.drain().map(|(_, c)| c).collect();
        for c in conns {
            c.close(0u32.into(), b"shutdown");
        }
        let _ = tokio::time::timeout(
            std::time::Duration::from_secs(2),
            self.endpoint.close(),
        )
        .await;
    }
}

async fn record_replay_key(
    replay_cache: &Mutex<HashMap<Hash32, i64>>,
    key: Hash32,
    timestamp: i64,
    now: i64,
) -> bool {
    let mut cache = replay_cache.lock().await;
    let cutoff = now - PEER_AUTH_MAX_SKEW_SECS - 1;
    if cache.len() >= MAX_REPLAY_CACHE_ENTRIES {
        cache.retain(|_, ts| *ts >= cutoff);
    }
    if cache.contains_key(&key) {
        return false;
    }
    // Hard O(1) memory bound even under high-rate burst floods within the 5-minute window.
    if cache.len() >= MAX_REPLAY_CACHE_ENTRIES {
        let mut by_ts: Vec<(Hash32, i64)> = cache.iter().map(|(k, v)| (*k, *v)).collect();
        by_ts.sort_by_key(|(_, ts)| *ts);
        let drop_n = (MAX_REPLAY_CACHE_ENTRIES / 4).max(1);
        for (old_k, _) in by_ts.into_iter().take(drop_n) {
            cache.remove(&old_k);
        }
    }
    cache.insert(key, timestamp);
    true
}

async fn handle_peer_request(
    my_rune_id: RuneId,
    req: PeerWireRequest,
    tx: &mpsc::Sender<IncomingP2pEvent>,
    hosted_blobs: &RwLock<HostedBlobStore>,
    release_seeder: &RwLock<Option<PeerReleaseSeeder>>,
    replay_cache: &Mutex<HashMap<Hash32, i64>>,
) -> PeerWireResponse {
    let now = unix_now();
    match req {
        PeerWireRequest::DirectMessage {
            msg_id,
            sender_rune_id,
            sender_device_id,
            recipient_rune_id,
            privacy_level,
            packet,
            timestamp,
            signature,
        } => {
            if matches!(privacy_level, PrivacyLevel::Common) {
                return PeerWireResponse::Error(
                    "direct P2P DM requires Shadow, Secret, or SuperSecret privacy level".into(),
                );
            }
            if recipient_rune_id != my_rune_id {
                return PeerWireResponse::Error("recipient mismatch".into());
            }
            if (now - timestamp).abs() > PEER_AUTH_MAX_SKEW_SECS {
                return PeerWireResponse::Error("timestamp outside window".into());
            }
            let Ok(canonical) = canonical_peer_dm_bytes(
                &msg_id,
                &sender_rune_id,
                &recipient_rune_id,
                privacy_level,
                &packet,
                timestamp,
            ) else {
                return PeerWireResponse::Error("canonical encode error".into());
            };
            if verify_ed25519(&sender_rune_id.0, &canonical, &signature).is_err() {
                return PeerWireResponse::Error("invalid sender signature".into());
            }

            let mut rk = Vec::with_capacity(68);
            rk.extend_from_slice(b"dm:");
            rk.extend_from_slice(signature.as_bytes());
            if !record_replay_key(replay_cache, Hash32::blake3(&rk), timestamp, now).await {
                return PeerWireResponse::Error("duplicate/replayed message id".into());
            }

            if tokio::time::timeout(
                Duration::from_secs(5),
                tx.send(IncomingP2pEvent::DirectMessage {
                    msg_id,
                    sender_rune_id,
                    sender_device_id,
                    privacy_level,
                    packet,
                    timestamp,
                }),
            )
            .await
            .map_err(|_| ())
            .and_then(|r| r.map_err(|_| ()))
            .is_err()
            {
                return PeerWireResponse::Error("daemon engine unavailable".into());
            }
            PeerWireResponse::Ack
        }
        PeerWireRequest::BurnSuperSecret {
            sender_rune_id,
            recipient_rune_id,
            timestamp,
            signature,
        } => {
            if recipient_rune_id != my_rune_id {
                return PeerWireResponse::Error("recipient mismatch".into());
            }
            if (now - timestamp).abs() > PEER_AUTH_MAX_SKEW_SECS {
                return PeerWireResponse::Error("timestamp outside window".into());
            }
            let canonical = canonical_peer_burn_bytes(&sender_rune_id, &recipient_rune_id, timestamp);
            if verify_ed25519(&sender_rune_id.0, &canonical, &signature).is_err() {
                return PeerWireResponse::Error("invalid burn signature".into());
            }
            let mut rk = Vec::with_capacity(70);
            rk.extend_from_slice(b"burn:");
            rk.extend_from_slice(signature.as_bytes());
            if !record_replay_key(replay_cache, Hash32::blake3(&rk), timestamp, now).await {
                return PeerWireResponse::Error("replayed burn signal".into());
            }
            let _ = tokio::time::timeout(
                Duration::from_secs(5),
                tx.send(IncomingP2pEvent::BurnSuperSecret { sender_rune_id }),
            )
            .await;
            PeerWireResponse::Ack
        }
        PeerWireRequest::ChatControl {
            sender_rune_id,
            recipient_rune_id,
            control,
            timestamp,
            signature,
        } => {
            if recipient_rune_id != my_rune_id {
                return PeerWireResponse::Error("recipient mismatch".into());
            }
            if (now - timestamp).abs() > PEER_AUTH_MAX_SKEW_SECS {
                return PeerWireResponse::Error("timestamp outside window".into());
            }
            let Ok(canonical) = canonical_peer_chat_ctrl_bytes(
                &sender_rune_id,
                &recipient_rune_id,
                &control,
                timestamp,
            ) else {
                return PeerWireResponse::Error("canonical encode error".into());
            };
            if verify_ed25519(&sender_rune_id.0, &canonical, &signature).is_err() {
                return PeerWireResponse::Error("invalid chat control signature".into());
            }
            let mut rk = Vec::with_capacity(70);
            rk.extend_from_slice(b"ctrl:");
            rk.extend_from_slice(signature.as_bytes());
            if !record_replay_key(replay_cache, Hash32::blake3(&rk), timestamp, now).await {
                return PeerWireResponse::Error("replayed chat control".into());
            }
            if tokio::time::timeout(
                Duration::from_secs(5),
                tx.send(IncomingP2pEvent::ChatControl {
                    sender_rune_id,
                    control,
                }),
            )
            .await
            .map_err(|_| ())
            .and_then(|r| r.map_err(|_| ()))
            .is_err()
            {
                return PeerWireResponse::Error("daemon engine unavailable".into());
            }
            PeerWireResponse::Ack
        }
        PeerWireRequest::FetchP2pBlob { blob_id } => match hosted_blobs.read().await.get(&blob_id) {
            Some(bytes) => PeerWireResponse::BlobData(bytes.clone()),
            None => PeerWireResponse::Error("blob not hosted on this peer".into()),
        },
        PeerWireRequest::GetReleaseManifest => {
            let guard = release_seeder.read().await;
            let Some(seeder) = guard.as_ref().filter(|s| s.enabled) else {
                return PeerWireResponse::ReleaseManifest(None);
            };
            let cache = seeder.cache.clone();
            let keys = seeder.trusted_keys.clone();
            drop(guard);
            match tokio::task::spawn_blocking(move || cache.load_manifest_bytes(&keys)).await {
                Ok(Ok(bytes)) => PeerWireResponse::ReleaseManifest(bytes),
                _ => PeerWireResponse::ReleaseManifest(None),
            }
        }
        PeerWireRequest::FetchReleaseChunk {
            blake3,
            offset,
            len,
        } => {
            let guard = release_seeder.read().await;
            let Some(seeder) = guard.as_ref().filter(|s| s.enabled) else {
                return PeerWireResponse::Error("P2P update seeding disabled on peer".into());
            };
            let cache = seeder.cache.clone();
            drop(guard);
            match tokio::task::spawn_blocking(move || {
                if !cache.has_artifact(&blake3) {
                    return Err("release artifact not cached on peer".to_string());
                }
                cache
                    .read_chunk(&blake3, offset, len)
                    .map_err(|e| e.to_string())
            })
            .await
            {
                Ok(Ok((total_size, data))) => PeerWireResponse::ReleaseChunk {
                    total_size,
                    offset,
                    data,
                },
                Ok(Err(e)) => PeerWireResponse::Error(e),
                Err(e) => PeerWireResponse::Error(e.to_string()),
            }
        }
    }
}

async fn write_frame(send: &mut SendStream, bytes: &[u8]) -> Result<(), DaemonError> {
    if bytes.len() > MAX_PEER_FRAME_BYTES {
        return Err(DaemonError::InvalidState("P2P frame exceeds max size".into()));
    }
    let len = u32::try_from(bytes.len())
        .map_err(|_| DaemonError::InvalidState("P2P frame length overflow".into()))?;
    send.write_all(&len.to_be_bytes())
        .await
        .map_err(|e| DaemonError::Network(e.to_string()))?;
    send.write_all(bytes)
        .await
        .map_err(|e| DaemonError::Network(e.to_string()))?;
    send.finish()
        .map_err(|e| DaemonError::Network(e.to_string()))?;
    Ok(())
}

async fn read_frame(recv: &mut RecvStream) -> Result<Vec<u8>, DaemonError> {
    let mut len_buf = [0u8; 4];
    recv.read_exact(&mut len_buf)
        .await
        .map_err(|e| DaemonError::Network(e.to_string()))?;
    let len = u32::from_be_bytes(len_buf) as usize;
    if len == 0 || len > MAX_PEER_FRAME_BYTES {
        return Err(DaemonError::InvalidState("invalid P2P frame length".into()));
    }
    let mut buf = vec![0u8; len];
    recv.read_exact(&mut buf)
        .await
        .map_err(|e| DaemonError::Network(e.to_string()))?;
    Ok(buf)
}

async fn write_resp(send: &mut SendStream, resp: &PeerWireResponse) -> Result<(), DaemonError> {
    let bytes = postcard::to_allocvec(resp)
        .map_err(|e| DaemonError::Proto(rune_proto::ProtoError::Serialization(e.to_string())))?;
    write_frame(send, &bytes).await
}

fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}
