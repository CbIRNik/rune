use serde::{Deserialize, Serialize};

use crate::{
    error::ProtoError,
    ids::{
        BlobId, ChannelId, DeviceId, FileKeyBytes, GuildId, Hash32, MessageId, NodeEndpoint,
        RoleId, RuneId, SignatureBytes,
    },
    privacy::PrivacyLevel,
};

/// Default threshold for inlining payloads directly inside timeline events (32 KiB).
pub const DEFAULT_INLINE_THRESHOLD_BYTES: usize = 32 * 1024;

pub const DOMAIN_ENVELOPE_DELETE: &[u8] = b"rune:v1:envelope-delete:";

/// Where an encrypted external blob can be fetched from.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum BlobLocation {
    /// Direct P2P transfer from an online peer (`iroh-blobs`), zero server storage.
    Peer(DeviceId),
    /// Any `rune-node` capable of storing this blob (guild primary, private node, or auto-selected public node).
    StorageNode(NodeEndpoint),
}

/// Encrypted lightweight thumbnail reference for instant low-bandwidth previews.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThumbnailRef {
    pub blob_id: BlobId,
    pub file_key: FileKeyBytes,
    pub nonce: [u8; 24],
    pub size_bytes: u32,
    pub width: u16,
    pub height: u16,
}

/// Compact pointer (~200 bytes) stored in the chat timeline for heavy messages/files.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExternalBlobRef {
    pub blob_id: BlobId,
    pub file_key: FileKeyBytes,
    pub nonce: [u8; 24],
    pub size_bytes: u64,
    pub mime_type: String,
    pub filename: Option<String>,
    pub blurhash: Option<String>,
    pub thumbnail: Option<Box<ThumbnailRef>>,
    pub locations: Vec<BlobLocation>,
}

/// Two-layer message body: small data inline, heavy data by content-addressed reference.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ContentPayload {
    Inline(Vec<u8>),
    ExternalRef(Box<ExternalBlobRef>),
}

impl ContentPayload {
    pub fn inline_text(text: impl Into<String>) -> Self {
        Self::Inline(text.into().into_bytes())
    }

    pub fn as_inline_str(&self) -> Option<&str> {
        match self {
            Self::Inline(bytes) => std::str::from_utf8(bytes).ok(),
            Self::ExternalRef(_) => None,
        }
    }
}

/// Metadata for an asynchronous audio voice message (Opus blob + waveform bars, no video).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VoiceMessageMeta {
    pub duration_ms: u32,
    /// Compact amplitude peaks (0..=255) for instant waveform rendering.
    pub waveform: Vec<u8>,
}

/// Mention target embedded strictly inside E2EE `ChatPayload`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum MentionTarget {
    User(RuneId),
    Role(RoleId),
    Everyone,
}

/// Attribution metadata attached when forwarding a `Common` or `Shadow` message.
/// Forwarding from `Secret` or `SuperSecret` is strictly forbidden.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ForwardMeta {
    pub original_sender: Option<RuneId>,
    pub original_created_at: i64,
}

/// Sender-fetched E2EE link preview (prevents recipient IP leakage to third-party sites).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LinkPreview {
    pub url: String,
    pub title: Option<String>,
    pub description: Option<String>,
    pub site_name: Option<String>,
    pub image: Option<Box<ExternalBlobRef>>,
}

/// Delivery / read receipt status for a message.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ReceiptStatus {
    Delivered,
    Read,
}

/// Application-layer event encrypted inside MLS (or P2P Sealed Box for Shadow/Secret/SuperSecret).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ChatPayload {
    MessageNew {
        msg_id: MessageId,
        channel_id: ChannelId,
        privacy_level: PrivacyLevel,
        reply_to: Option<MessageId>,
        body: ContentPayload,
        attachments: Vec<ContentPayload>,
        #[serde(default)]
        voice_meta: Option<Box<VoiceMessageMeta>>,
        #[serde(default)]
        mentions: Vec<MentionTarget>,
        #[serde(default)]
        forwarded_from: Option<Box<ForwardMeta>>,
        #[serde(default)]
        link_preview: Option<Box<LinkPreview>>,
        /// Optional self-destruct expiration timestamp (Unix seconds).
        #[serde(default)]
        expires_at: Option<i64>,
        created_at: i64,
    },
    MessageEdit {
        target_msg_id: MessageId,
        channel_id: ChannelId,
        new_body: ContentPayload,
        edited_at: i64,
    },
    MessageDelete {
        target_msg_id: MessageId,
        channel_id: ChannelId,
        deleted_at: i64,
    },
    DeliveryReceipt {
        msg_id: MessageId,
        status: ReceiptStatus,
        at: i64,
    },
    /// P2P signal in `SuperSecret` mode requesting both sides to immediately zeroize RAM.
    BurnSession {
        requested_at: i64,
    },
}

/// Type of blind envelope persisted in a `rune-node` timeline.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum EnvelopeKind {
    MlsApplication,
    MlsCommit,
    MlsProposal,
    GuildConfigUpdate,
    Tombstone,
}

/// Hash-chained blind envelope stored on `rune-node` (and cached locally on clients for Reseed).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Envelope {
    pub guild_id: GuildId,
    pub seq: u64,
    pub msg_id: MessageId,
    pub prev_hash: Hash32,
    pub sender_pubkey: RuneId,
    pub mls_epoch: u64,
    pub kind: EnvelopeKind,
    pub ciphertext: Vec<u8>,
    pub created_at: i64,
    /// Optional self-destruct TTL timestamp so blind `rune-node` automatically shreds expired messages.
    #[serde(default)]
    pub expires_at: Option<i64>,
}

impl Envelope {
    pub fn envelope_hash(&self) -> Result<Hash32, ProtoError> {
        let raw = postcard::to_allocvec(self).map_err(|e| ProtoError::Serialization(e.to_string()))?;
        Ok(Hash32::blake3(&raw))
    }
}

/// Signed request sent to `rune-node` to physically wipe an envelope ciphertext and emit a Tombstone.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnvelopeDelete {
    pub guild_id: GuildId,
    pub target_msg_id: MessageId,
    pub requested_by: RuneId,
    pub deleted_at: i64,
    pub signature: SignatureBytes,
}

#[derive(Serialize)]
struct EnvelopeDeleteSignable {
    guild_id: GuildId,
    target_msg_id: MessageId,
    requested_by: RuneId,
    deleted_at: i64,
}

impl EnvelopeDelete {
    pub fn canonical_signing_bytes(&self) -> Result<Vec<u8>, ProtoError> {
        let payload = postcard::to_allocvec(&EnvelopeDeleteSignable {
            guild_id: self.guild_id,
            target_msg_id: self.target_msg_id,
            requested_by: self.requested_by,
            deleted_at: self.deleted_at,
        })
        .map_err(|e| ProtoError::Serialization(e.to_string()))?;
        let mut out = Vec::with_capacity(DOMAIN_ENVELOPE_DELETE.len() + payload.len());
        out.extend_from_slice(DOMAIN_ENVELOPE_DELETE);
        out.extend_from_slice(&payload);
        Ok(out)
    }
}

/// Metadata entry for a sealed immutable history segment (Layer 2 sharding).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistorySegmentMeta {
    pub guild_id: GuildId,
    pub segment_idx: u64,
    pub seq_from: u64,
    pub seq_to: u64,
    pub segment_hash: Hash32,
    pub locations: Vec<BlobLocation>,
}

/// Lightweight root index of sealed history segments for a guild.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryIndex {
    pub guild_id: GuildId,
    pub segments: Vec<HistorySegmentMeta>,
}
