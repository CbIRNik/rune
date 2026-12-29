use std::{
    collections::HashMap,
    net::SocketAddr,
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use iroh::{
    Endpoint, EndpointAddr, EndpointId, RelayMap, RelayMode, RelayUrl, SecretKey,
    endpoint::{Connection, RecvStream, SendStream, presets},
};
use rune_proto::{
    AccountTombstone, BlobId, Envelope, EnvelopeDelete, GuildConfig, GuildId, MessageId,
    NodeAccessTicket, ProfileVaultBlob, PublicKeyBytes, RuneId, SignatureBytes,
};
use serde::{Deserialize, Serialize};
use tokio::sync::{Mutex, Semaphore};

use crate::{
    error::NodeError,
    keys::NodeKeyPair,
    service::{
        NodeInfoResponse, NodeService, canonical_auth_v2_bytes, verify_signed_request_v2,
    },
};

/// ALPN identifier for the Rune binary QUIC node protocol.
pub const RUNE_NODE_ALPN: &[u8] = b"/rune/node/1";

/// Maximum concurrent QUIC connections allowed from a single remote `EndpointId`.
pub const MAX_CONNS_PER_PEER: usize = 8;
/// Maximum concurrent bidirectional streams handled per QUIC connection.
pub const MAX_STREAMS_PER_CONN: usize = 32;
/// Maximum chunk size for resumable chunked blob downloads (256 KiB).
pub const MAX_BLOB_CHUNK_BYTES: usize = 256 * 1024;
/// I/O timeout per QUIC RPC stream (defends against Slowloris attacks).
pub const STREAM_IO_TIMEOUT: Duration = Duration::from_secs(30);

/// Signed per-request authentication envelope for QUIC RPCs with cryptographic anti-replay nonce.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct QuicAuth {
    pub pubkey: PublicKeyBytes,
    pub timestamp: i64,
    pub nonce: [u8; 16],
    pub signature: SignatureBytes,
}

impl QuicAuth {
    pub fn sign(
        identity: &rune_core::keys::IdentityKeyPair,
        op_path: &str,
        body_hash_input: &[u8],
        timestamp: i64,
    ) -> Self {
        use rand::RngCore;
        let mut nonce = [0u8; 16];
        rand::rngs::OsRng.fill_bytes(&mut nonce);
        let nonce_hex = hex::encode(nonce);
        let msg = canonical_auth_v2_bytes("QUIC", op_path, timestamp, &nonce_hex, body_hash_input);
        let signature = identity.sign(&msg);
        Self {
            pubkey: identity.public_key(),
            timestamp,
            nonce,
            signature,
        }
    }

    async fn verify(
        &self,
        service: &NodeService,
        op_path: &str,
        body_hash_input: &[u8],
        now: i64,
    ) -> Result<RuneId, NodeError> {
        let nonce_hex = hex::encode(self.nonce);
        let rune_id = verify_signed_request_v2(
            &self.pubkey,
            self.timestamp,
            &nonce_hex,
            &self.signature,
            "QUIC",
            op_path,
            body_hash_input,
            now,
        )?;
        service
            .record_http_replay_nonce(&self.pubkey, &nonce_hex, self.timestamp, now)
            .await?;
        Ok(rune_id)
    }
}

/// Binary RPC requests exchanged over `RUNE_NODE_ALPN` QUIC bidirectional streams.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum QuicRequest {
    GetInfo,
    SubmitGuildConfig {
        config: Box<GuildConfig>,
        ticket: Option<NodeAccessTicket>,
    },
    GetGuildConfig {
        guild_id: GuildId,
        auth: Option<QuicAuth>,
        ticket: Option<NodeAccessTicket>,
    },
    SubmitEnvelope {
        envelope: Envelope,
        auth: QuicAuth,
    },
    FetchEnvelopes {
        guild_id: GuildId,
        after_seq: u64,
        limit: u32,
        auth: QuicAuth,
    },
    DeleteEnvelope {
        delete: EnvelopeDelete,
    },
    UploadBlob {
        guild_id: GuildId,
        blob_id: BlobId,
        ciphertext: Vec<u8>,
        auth: QuicAuth,
        ticket: Option<NodeAccessTicket>,
    },
    DownloadBlob {
        blob_id: BlobId,
        auth: Option<QuicAuth>,
        ticket: Option<NodeAccessTicket>,
    },
    /// Resumable chunked download (for large files / poor connections).
    DownloadBlobChunk {
        blob_id: BlobId,
        offset: u64,
        len: u32,
        auth: Option<QuicAuth>,
        ticket: Option<NodeAccessTicket>,
    },
    PutVault {
        blob: ProfileVaultBlob,
        ticket: Option<NodeAccessTicket>,
    },
    GetVault {
        owner: RuneId,
        auth: Option<QuicAuth>,
        ticket: Option<NodeAccessTicket>,
    },
    PushMailbox {
        recipient: RuneId,
        msg_id: MessageId,
        ciphertext: Vec<u8>,
        auth: QuicAuth,
        ticket: Option<NodeAccessTicket>,
    },
    FetchMailbox {
        recipient: RuneId,
        after_seq: u64,
        limit: u32,
        auth: QuicAuth,
    },
    SubmitAccountTombstone {
        tombstone: AccountTombstone,
    },
    GetAccountTombstone {
        rune_id: RuneId,
    },
    PutMlsGroupInfo {
        guild_id: GuildId,
        epoch: u64,
        raw_group_info: Vec<u8>,
        auth: QuicAuth,
    },
    GetMlsGroupInfo {
        guild_id: GuildId,
        auth: Option<QuicAuth>,
    },
    AddKeyPackage {
        device_id: PublicKeyBytes,
        raw_key_package: Vec<u8>,
        auth: QuicAuth,
        ticket: Option<NodeAccessTicket>,
    },
    ClaimKeyPackage {
        target_rune_id: RuneId,
        auth: QuicAuth,
        ticket: Option<NodeAccessTicket>,
    },
    /// Fetches the node's cached Ed25519-signed `latest.json` release manifest over `iroh` QUIC.
    GetReleaseManifest,
    /// Fetches a verified byte chunk of a mirrored release artifact by its 64-hex BLAKE3 digest.
    FetchReleaseChunk {
        blake3: String,
        offset: u64,
        len: u32,
    },
}

/// Serializable mailbox item returned over QUIC.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuicMailboxItem {
    pub seq: u64,
    pub msg_id: MessageId,
    pub sender_pubkey: RuneId,
    pub ciphertext: Vec<u8>,
    pub created_at: i64,
}

/// Binary RPC responses returned over `RUNE_NODE_ALPN`.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum QuicResponse {
    Info(NodeInfoResponse),
    GuildConfig(Box<GuildConfig>),
    Envelope(Envelope),
    Envelopes(Vec<Envelope>),
    Blob(Vec<u8>),
    BlobChunk {
        total_size: u64,
        offset: u64,
        data: Vec<u8>,
    },
    Vault(ProfileVaultBlob),
    MailboxSeq(u64),
    MailboxEntries(Vec<QuicMailboxItem>),
    AccountTombstone(Option<AccountTombstone>),
    MlsGroupInfo {
        epoch: u64,
        raw_group_info: Vec<u8>,
    },
    KeyPackage(Vec<u8>),
    ReleaseManifest(Option<Vec<u8>>),
    ReleaseChunk {
        total_size: u64,
        offset: u64,
        data: Vec<u8>,
    },
    Ok,
    AccountDeleted {
        tombstone: Option<AccountTombstone>,
    },
    Error {
        code: String,
        message: String,
    },
}

/// Tracks active QUIC connections globally and per remote `EndpointId` (connection DoS guard).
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
        // Prefer try_lock for instant non-blocking drop; fall back to spawned cleanup if contended.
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
            max_total: max_total.max(1),
            max_per_peer: max_per_peer.max(1),
            counts: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    async fn try_acquire(&self, peer: EndpointId) -> Option<PeerConnPermit> {
        let mut map = self.counts.lock().await;
        let total: usize = map.values().sum();
        if total >= self.max_total {
            return None;
        }
        let entry = map.entry(peer).or_insert(0);
        if *entry >= self.max_per_peer {
            return None;
        }
        *entry += 1;
        Some(PeerConnPermit {
            peer,
            counts: Arc::clone(&self.counts),
        })
    }
}

/// Live `iroh` QUIC P2P server attached to `NodeService`.
///
/// Strictly disables default n0 relays (uses `RelayMode::Disabled` or only user-configured custom relays).
pub struct NodeP2pServer {
    endpoint: Endpoint,
    service: NodeService,
    max_frame_bytes: usize,
    tracker: PeerConnTracker,
}

impl NodeP2pServer {
    /// Binds a new `iroh::Endpoint` using the node's persistent Ed25519 `NodeKeyPair`.
    /// Zero hardcoded n0 relays or external discovery servers are contacted.
    pub async fn bind(
        service: NodeService,
        keys: &NodeKeyPair,
        bind_addr: Option<SocketAddr>,
        custom_relays: Vec<RelayUrl>,
    ) -> Result<Self, NodeError> {
        let secret = SecretKey::from_bytes(&keys.to_secret_bytes());
        let relay_mode = if custom_relays.is_empty() {
            RelayMode::Disabled
        } else {
            RelayMode::Custom(RelayMap::from_iter(custom_relays))
        };

        let mut builder = Endpoint::builder(presets::Minimal)
            .secret_key(secret)
            .relay_mode(relay_mode)
            .alpns(vec![RUNE_NODE_ALPN.to_vec()]);

        if let Some(addr) = bind_addr {
            builder = builder
                .bind_addr(addr)
                .map_err(|e| NodeError::Config(format!("invalid QUIC bind_addr {addr}: {e}")))?;
        }

        let endpoint = builder
            .bind()
            .await
            .map_err(|e| NodeError::Config(format!("failed to bind iroh endpoint: {e}")))?;

        let cfg = service.config();
        let max_frame_u64 = if cfg.node.owners.is_empty() {
            cfg.storage
                .max_stored_blob_bytes
                .as_bytes()
                .saturating_add(64 * 1024)
        } else {
            cfg.limits
                .max_disk_bytes
                .as_bytes()
                .min(cfg.storage.max_stored_blob_bytes.as_bytes().max(64 * 1024 * 1024))
                .saturating_add(64 * 1024)
        };
        let max_frame_bytes = max_frame_u64.min(128 * 1024 * 1024) as usize;
        let tracker = PeerConnTracker::new(
            cfg.limits.max_connections as usize,
            MAX_CONNS_PER_PEER,
        );

        Ok(Self {
            endpoint,
            service,
            max_frame_bytes,
            tracker,
        })
    }

    pub fn endpoint(&self) -> &Endpoint {
        &self.endpoint
    }

    pub fn endpoint_addr(&self) -> EndpointAddr {
        self.endpoint.addr()
    }

    /// Runs the accept loop until the endpoint is closed.
    pub async fn run_accept_loop(self) {
        let endpoint = self.endpoint.clone();
        while let Some(incoming) = endpoint.accept().await {
            let service = self.service.clone();
            let max_frame_bytes = self.max_frame_bytes;
            let tracker = self.tracker.clone();

            tokio::spawn(async move {
                let conn = match incoming.await {
                    Ok(c) => c,
                    Err(err) => {
                        tracing::debug!(error = %err, "failed incoming QUIC handshake");
                        return;
                    }
                };

                let remote_id = conn.remote_id();
                let Some(_permit) = tracker.try_acquire(remote_id).await else {
                    tracing::warn!(peer = %remote_id, "rejecting QUIC connection: peer/global limit reached");
                    conn.close(429u32.into(), b"connection limit exceeded");
                    return;
                };

                handle_quic_connection(conn, service, max_frame_bytes).await;
            });
        }
    }
}

async fn handle_quic_connection(conn: Connection, service: NodeService, max_frame_bytes: usize) {
    let stream_sem = Arc::new(Semaphore::new(MAX_STREAMS_PER_CONN));

    loop {
        let (send, recv) = match conn.accept_bi().await {
            Ok(pair) => pair,
            Err(_) => break,
        };

        let Ok(permit) = Arc::clone(&stream_sem).try_acquire_owned() else {
            let mut s = send;
            let _ = write_framed_response(
                &mut s,
                &QuicResponse::Error {
                    code: "too_many_streams".into(),
                    message: "concurrent stream limit exceeded".into(),
                },
                max_frame_bytes,
            )
            .await;
            continue;
        };

        let svc = service.clone();
        tokio::spawn(async move {
            let _permit = permit;
            handle_quic_stream(send, recv, svc, max_frame_bytes).await;
        });
    }
}

async fn handle_quic_stream(
    mut send: SendStream,
    mut recv: RecvStream,
    service: NodeService,
    max_frame_bytes: usize,
) {
    let req_bytes = match tokio::time::timeout(
        STREAM_IO_TIMEOUT,
        read_length_prefixed(&mut recv, max_frame_bytes),
    )
    .await
    {
        Ok(Ok(bytes)) => bytes,
        Ok(Err(err)) => {
            let _ = write_framed_response(
                &mut send,
                &QuicResponse::Error {
                    code: "frame_error".into(),
                    message: err.to_string(),
                },
                max_frame_bytes,
            )
            .await;
            return;
        }
        Err(_) => return,
    };

    let req: QuicRequest = match postcard::from_bytes(&req_bytes) {
        Ok(r) => r,
        Err(e) => {
            let _ = write_framed_response(
                &mut send,
                &QuicResponse::Error {
                    code: "bad_request".into(),
                    message: format!("malformed request: {e}"),
                },
                max_frame_bytes,
            )
            .await;
            return;
        }
    };

    let resp = dispatch_quic_request(&service, req).await;
    let _ = tokio::time::timeout(
        STREAM_IO_TIMEOUT,
        write_framed_response(&mut send, &resp, max_frame_bytes),
    )
    .await;
}

async fn dispatch_quic_request(service: &NodeService, req: QuicRequest) -> QuicResponse {
    let now = unix_now();
    match req {
        QuicRequest::GetInfo => match service.info().await {
            Ok(info) => QuicResponse::Info(info),
            Err(e) => map_quic_err(service, None, e).await,
        },
        QuicRequest::SubmitGuildConfig { config, ticket } => {
            let signer = config.signed_by;
            match service
                .submit_guild_config(*config, ticket.as_ref(), now)
                .await
            {
                Ok(saved) => QuicResponse::GuildConfig(Box::new(saved)),
                Err(e) => map_quic_err(service, Some(&signer), e).await,
            }
        }
        QuicRequest::GetGuildConfig {
            guild_id,
            auth,
            ticket,
        } => {
            let requester = match auth {
                Some(a) => match a
                    .verify(service, "get_guild_config", guild_id.0.as_bytes(), now)
                    .await
                {
                    Ok(u) => Some(u),
                    Err(e) => return map_quic_err(service, None, e).await,
                },
                None => None,
            };
            match service
                .get_latest_guild_config(&guild_id, requester.as_ref(), ticket.as_ref(), now)
                .await
            {
                Ok(cfg) => QuicResponse::GuildConfig(Box::new(cfg)),
                Err(e) => map_quic_err(service, requester.as_ref(), e).await,
            }
        }
        QuicRequest::SubmitEnvelope { envelope, auth } => {
            let body_bytes = match postcard::to_allocvec(&envelope) {
                Ok(b) => b,
                Err(e) => {
                    return QuicResponse::Error {
                        code: "bad_request".into(),
                        message: e.to_string(),
                    };
                }
            };
            let requester = match auth
                .verify(service, "submit_envelope", &body_bytes, now)
                .await
            {
                Ok(u) => u,
                Err(e) => return map_quic_err(service, None, e).await,
            };
            match service.submit_envelope(&requester, envelope, now).await {
                Ok(saved) => QuicResponse::Envelope(saved),
                Err(e) => map_quic_err(service, Some(&requester), e).await,
            }
        }
        QuicRequest::FetchEnvelopes {
            guild_id,
            after_seq,
            limit,
            auth,
        } => {
            let requester = match auth
                .verify(service, "fetch_envelopes", guild_id.0.as_bytes(), now)
                .await
            {
                Ok(u) => u,
                Err(e) => return map_quic_err(service, None, e).await,
            };
            match service
                .fetch_envelopes(&requester, &guild_id, after_seq, limit)
                .await
            {
                Ok(list) => QuicResponse::Envelopes(list),
                Err(e) => map_quic_err(service, Some(&requester), e).await,
            }
        }
        QuicRequest::DeleteEnvelope { delete } => {
            let requester = delete.requested_by;
            match service.delete_envelope(delete).await {
                Ok(()) => QuicResponse::Ok,
                Err(e) => map_quic_err(service, Some(&requester), e).await,
            }
        }
        QuicRequest::UploadBlob {
            guild_id,
            blob_id,
            ciphertext,
            auth,
            ticket,
        } => {
            let bound = upload_blob_auth_input(&guild_id, &blob_id);
            let requester = match auth.verify(service, "upload_blob", &bound, now).await {
                Ok(u) => u,
                Err(e) => return map_quic_err(service, None, e).await,
            };
            match service
                .upload_blob(
                    &requester,
                    &guild_id,
                    &blob_id,
                    &ciphertext,
                    ticket.as_ref(),
                    now,
                )
                .await
            {
                Ok(()) => QuicResponse::Ok,
                Err(e) => map_quic_err(service, Some(&requester), e).await,
            }
        }
        QuicRequest::DownloadBlob {
            blob_id,
            auth,
            ticket,
        } => {
            let requester = match auth {
                Some(a) => match a
                    .verify(service, "download_blob", blob_id.0.as_bytes(), now)
                    .await
                {
                    Ok(u) => Some(u),
                    Err(e) => return map_quic_err(service, None, e).await,
                },
                None => None,
            };
            match service
                .download_blob(requester.as_ref(), &blob_id, ticket.as_ref(), now)
                .await
            {
                Ok(bytes) => QuicResponse::Blob(bytes),
                Err(e) => map_quic_err(service, requester.as_ref(), e).await,
            }
        }
        QuicRequest::DownloadBlobChunk {
            blob_id,
            offset,
            len,
            auth,
            ticket,
        } => {
            let requester = match auth {
                Some(a) => match a
                    .verify(service, "download_blob_chunk", blob_id.0.as_bytes(), now)
                    .await
                {
                    Ok(u) => Some(u),
                    Err(e) => return map_quic_err(service, None, e).await,
                },
                None => None,
            };
            let clamped_len = (len as usize).min(MAX_BLOB_CHUNK_BYTES);
            match service
                .download_blob_chunk(
                    requester.as_ref(),
                    &blob_id,
                    offset,
                    clamped_len,
                    ticket.as_ref(),
                    now,
                )
                .await
            {
                Ok((total_size, data)) => QuicResponse::BlobChunk {
                    total_size,
                    offset: offset.min(total_size),
                    data,
                },
                Err(e) => map_quic_err(service, requester.as_ref(), e).await,
            }
        }
        QuicRequest::PutVault { blob, ticket } => {
            let owner = blob.owner_pubkey;
            match service.put_vault(blob, ticket.as_ref(), now).await {
                Ok(()) => QuicResponse::Ok,
                Err(e) => map_quic_err(service, Some(&owner), e).await,
            }
        }
        QuicRequest::GetVault {
            owner,
            auth,
            ticket,
        } => {
            let requester = match auth {
                Some(a) => match a
                    .verify(service, "get_vault", owner.0.as_bytes(), now)
                    .await
                {
                    Ok(u) => Some(u),
                    Err(e) => return map_quic_err(service, None, e).await,
                },
                None => None,
            };
            match service
                .get_vault(&owner, requester.as_ref(), ticket.as_ref(), now)
                .await
            {
                Ok(v) => QuicResponse::Vault(v),
                Err(e) => map_quic_err(service, requester.as_ref().or(Some(&owner)), e).await,
            }
        }
        QuicRequest::PushMailbox {
            recipient,
            msg_id,
            ciphertext,
            auth,
            ticket,
        } => {
            let bound = push_mailbox_auth_input(&recipient, &msg_id, &ciphertext);
            let requester = match auth.verify(service, "push_mailbox", &bound, now).await {
                Ok(u) => u,
                Err(e) => return map_quic_err(service, None, e).await,
            };
            match service
                .push_mailbox(
                    &requester,
                    &recipient,
                    msg_id,
                    ciphertext,
                    ticket.as_ref(),
                    now,
                )
                .await
            {
                Ok(seq) => QuicResponse::MailboxSeq(seq),
                Err(e) => map_quic_err(service, Some(&requester), e).await,
            }
        }
        QuicRequest::FetchMailbox {
            recipient,
            after_seq,
            limit,
            auth,
        } => {
            let requester = match auth
                .verify(service, "fetch_mailbox", recipient.0.as_bytes(), now)
                .await
            {
                Ok(u) => u,
                Err(e) => return map_quic_err(service, None, e).await,
            };
            match service
                .fetch_mailbox(&requester, &recipient, after_seq, limit)
                .await
            {
                Ok(entries) => QuicResponse::MailboxEntries(
                    entries
                        .into_iter()
                        .map(|m| QuicMailboxItem {
                            seq: m.seq,
                            msg_id: m.msg_id,
                            sender_pubkey: m.sender_pubkey,
                            ciphertext: m.ciphertext,
                            created_at: m.created_at,
                        })
                        .collect(),
                ),
                Err(e) => map_quic_err(service, Some(&requester), e).await,
            }
        }
        QuicRequest::SubmitAccountTombstone { tombstone } => {
            match service.submit_account_tombstone(tombstone).await {
                Ok(()) => QuicResponse::Ok,
                Err(e) => map_quic_err(service, None, e).await,
            }
        }
        QuicRequest::GetAccountTombstone { rune_id } => {
            match service.get_account_tombstone(&rune_id).await {
                Ok(ts) => QuicResponse::AccountTombstone(ts),
                Err(e) => map_quic_err(service, None, e).await,
            }
        }
        QuicRequest::PutMlsGroupInfo {
            guild_id,
            epoch,
            raw_group_info,
            auth,
        } => {
            let mut bound = Vec::with_capacity(40 + raw_group_info.len());
            bound.extend_from_slice(guild_id.0.as_bytes());
            bound.extend_from_slice(&epoch.to_le_bytes());
            bound.extend_from_slice(&raw_group_info);
            let requester = match auth
                .verify(service, "put_mls_group_info", &bound, now)
                .await
            {
                Ok(u) => u,
                Err(e) => return map_quic_err(service, None, e).await,
            };
            match service
                .put_mls_group_info(&requester, &guild_id, epoch, &raw_group_info, now)
                .await
            {
                Ok(()) => QuicResponse::Ok,
                Err(e) => map_quic_err(service, Some(&requester), e).await,
            }
        }
        QuicRequest::GetMlsGroupInfo { guild_id, auth } => {
            let requester = match auth {
                Some(a) => match a
                    .verify(service, "get_mls_group_info", guild_id.0.as_bytes(), now)
                    .await
                {
                    Ok(u) => Some(u),
                    Err(e) => return map_quic_err(service, None, e).await,
                },
                None => None,
            };
            match service
                .get_mls_group_info(&guild_id, requester.as_ref())
                .await
            {
                Ok((epoch, raw_group_info)) => QuicResponse::MlsGroupInfo {
                    epoch,
                    raw_group_info,
                },
                Err(e) => map_quic_err(service, requester.as_ref(), e).await,
            }
        }
        QuicRequest::AddKeyPackage {
            device_id,
            raw_key_package,
            auth,
            ticket,
        } => {
            let mut bound = Vec::with_capacity(32 + raw_key_package.len());
            bound.extend_from_slice(device_id.as_bytes());
            bound.extend_from_slice(&raw_key_package);
            let requester = match auth.verify(service, "add_key_package", &bound, now).await {
                Ok(u) => u,
                Err(e) => return map_quic_err(service, None, e).await,
            };
            match service
                .add_key_package(
                    &requester,
                    device_id.as_bytes(),
                    &raw_key_package,
                    ticket.as_ref(),
                    now,
                )
                .await
            {
                Ok(()) => QuicResponse::Ok,
                Err(e) => map_quic_err(service, Some(&requester), e).await,
            }
        }
        QuicRequest::ClaimKeyPackage {
            target_rune_id,
            auth,
            ticket,
        } => {
            let requester = match auth
                .verify(service, "claim_key_package", target_rune_id.0.as_bytes(), now)
                .await
            {
                Ok(u) => u,
                Err(e) => return map_quic_err(service, None, e).await,
            };
            match service
                .claim_key_package(&requester, &target_rune_id, ticket.as_ref(), now)
                .await
            {
                Ok(kp) => QuicResponse::KeyPackage(kp),
                Err(e) => map_quic_err(service, Some(&requester), e).await,
            }
        }
        QuicRequest::GetReleaseManifest => match service.get_release_manifest_bytes() {
            Ok(bytes) => QuicResponse::ReleaseManifest(bytes),
            Err(e) => map_quic_err(service, None, e).await,
        },
        QuicRequest::FetchReleaseChunk {
            blake3,
            offset,
            len,
        } => {
            let clamped = len.min(MAX_BLOB_CHUNK_BYTES as u32);
            let svc = service.clone();
            let res = tokio::task::spawn_blocking(move || svc.get_release_chunk(&blake3, offset, clamped))
                .await
                .map_err(|e| NodeError::Io(std::io::Error::other(e.to_string())))
                .and_then(|r| r);
            match res {
                Ok((total_size, data)) => QuicResponse::ReleaseChunk {
                    total_size,
                    offset,
                    data,
                },
                Err(e) => map_quic_err(service, None, e).await,
            }
        }
    }
}

async fn map_quic_err(
    service: &NodeService,
    user: Option<&RuneId>,
    err: NodeError,
) -> QuicResponse {
    if matches!(err, NodeError::AccountDeleted) {
        let tombstone = match user {
            Some(u) => service.get_account_tombstone(u).await.ok().flatten(),
            None => None,
        };
        return QuicResponse::AccountDeleted { tombstone };
    }
    let code = match &err {
        NodeError::Unauthorized(_) => "unauthorized",
        NodeError::Forbidden(_) => "forbidden",
        NodeError::NotFound(_) => "not_found",
        NodeError::Conflict(_) => "conflict",
        NodeError::BlobTooLarge { .. } => "payload_too_large",
        NodeError::QuotaExceeded(_) => "quota_exceeded",
        NodeError::BlobHashMismatch => "hash_mismatch",
        NodeError::BadRequest(_) | NodeError::Proto(_) | NodeError::Core(_) => "bad_request",
        NodeError::ServiceUnavailable(_) => "service_unavailable",
        NodeError::AccountDeleted => "account_deleted",
        NodeError::Io(_) | NodeError::Db(_) | NodeError::Config(_) => "internal",
    };
    QuicResponse::Error {
        code: code.into(),
        message: err.to_string(),
    }
}

/// Reusable length-prefixed framing helpers for `RUNE_NODE_ALPN` QUIC streams.
pub async fn write_length_prefixed(
    send: &mut SendStream,
    payload: &[u8],
    max_frame_bytes: usize,
) -> Result<(), NodeError> {
    if payload.len() > max_frame_bytes {
        return Err(NodeError::BlobTooLarge {
            size: payload.len() as u64,
            max_allowed: max_frame_bytes as u64,
        });
    }
    let len_u32 = u32::try_from(payload.len())
        .map_err(|_| NodeError::BadRequest("frame exceeds u32 length".into()))?;
    send.write_all(&len_u32.to_be_bytes())
        .await
        .map_err(|e| NodeError::Io(std::io::Error::other(e.to_string())))?;
    send.write_all(payload)
        .await
        .map_err(|e| NodeError::Io(std::io::Error::other(e.to_string())))?;
    send.finish()
        .map_err(|e| NodeError::Io(std::io::Error::other(e.to_string())))?;
    Ok(())
}

pub async fn read_length_prefixed(
    recv: &mut RecvStream,
    max_frame_bytes: usize,
) -> Result<Vec<u8>, NodeError> {
    let mut len_buf = [0u8; 4];
    recv.read_exact(&mut len_buf)
        .await
        .map_err(|e| NodeError::Io(std::io::Error::other(e.to_string())))?;
    let len = u32::from_be_bytes(len_buf) as usize;
    if len == 0 || len > max_frame_bytes {
        return Err(NodeError::BlobTooLarge {
            size: len as u64,
            max_allowed: max_frame_bytes as u64,
        });
    }
    let mut buf = vec![0u8; len];
    recv.read_exact(&mut buf)
        .await
        .map_err(|e| NodeError::Io(std::io::Error::other(e.to_string())))?;
    Ok(buf)
}

async fn write_framed_response(
    send: &mut SendStream,
    resp: &QuicResponse,
    max_frame_bytes: usize,
) -> Result<(), NodeError> {
    let bytes = postcard::to_allocvec(resp)
        .map_err(|e| NodeError::Proto(rune_proto::ProtoError::Serialization(e.to_string())))?;
    write_length_prefixed(send, &bytes, max_frame_bytes).await
}

/// Client helper for issuing binary QUIC RPCs over `RUNE_NODE_ALPN` from an `iroh::Endpoint`.
pub async fn send_quic_request(
    endpoint: &Endpoint,
    addr: EndpointAddr,
    req: &QuicRequest,
    max_frame_bytes: usize,
) -> Result<QuicResponse, NodeError> {
    let conn = endpoint
        .connect(addr, RUNE_NODE_ALPN)
        .await
        .map_err(|e| NodeError::Io(std::io::Error::other(format!("QUIC connect failed: {e}"))))?;

    let (mut send, mut recv) = conn
        .open_bi()
        .await
        .map_err(|e| NodeError::Io(std::io::Error::other(format!("open_bi failed: {e}"))))?;

    let req_bytes = postcard::to_allocvec(req)
        .map_err(|e| NodeError::Proto(rune_proto::ProtoError::Serialization(e.to_string())))?;

    tokio::time::timeout(
        STREAM_IO_TIMEOUT,
        write_length_prefixed(&mut send, &req_bytes, max_frame_bytes),
    )
    .await
    .map_err(|_| NodeError::Io(std::io::Error::new(std::io::ErrorKind::TimedOut, "QUIC write timeout")))??;

    let resp_bytes = tokio::time::timeout(
        STREAM_IO_TIMEOUT,
        read_length_prefixed(&mut recv, max_frame_bytes),
    )
    .await
    .map_err(|_| NodeError::Io(std::io::Error::new(std::io::ErrorKind::TimedOut, "QUIC read timeout")))??;

    let resp: QuicResponse = postcard::from_bytes(&resp_bytes)
        .map_err(|e| NodeError::Proto(rune_proto::ProtoError::Serialization(e.to_string())))?;
    conn.close(0u32.into(), b"done");
    Ok(resp)
}

/// Canonical signed input for `QuicRequest::UploadBlob` (binds `guild_id` + `blob_id`).
pub fn upload_blob_auth_input(guild_id: &GuildId, blob_id: &BlobId) -> [u8; 64] {
    let mut out = [0u8; 64];
    out[..32].copy_from_slice(guild_id.0.as_bytes());
    out[32..].copy_from_slice(blob_id.0.as_bytes());
    out
}

/// Canonical signed input for `QuicRequest::PushMailbox` (binds `recipient` + `msg_id` + `ciphertext`).
pub fn push_mailbox_auth_input(
    recipient: &RuneId,
    msg_id: &MessageId,
    ciphertext: &[u8],
) -> Vec<u8> {
    let mut out = Vec::with_capacity(48 + ciphertext.len());
    out.extend_from_slice(recipient.0.as_bytes());
    out.extend_from_slice(msg_id.0.as_bytes());
    out.extend_from_slice(ciphertext);
    out
}

fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}
