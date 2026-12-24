use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::{
    error::ProtoError,
    ids::{DeviceId, GuildId, NodeEndpoint, NodeId, RuneId, SignatureBytes, X25519PublicKeyBytes},
    privacy::PrivacyLevel,
};

pub const DOMAIN_DEVICE_CERT: &[u8] = b"rune:v1:device-cert:";
pub const DOMAIN_DEVICE_REVOKE: &[u8] = b"rune:v1:device-revoke:";
pub const DOMAIN_ACCOUNT_TOMBSTONE: &[u8] = b"rune:v1:account-tombstone:";
pub const DOMAIN_VAULT_BLOB: &[u8] = b"rune:v1:vault-blob:";
pub const DOMAIN_NODE_ACCESS_TICKET: &[u8] = b"rune:v1:node-access-ticket:";

fn canonical_with_domain<T: Serialize>(domain: &[u8], value: &T) -> Result<Vec<u8>, ProtoError> {
    let payload = postcard::to_allocvec(value).map_err(|e| ProtoError::Serialization(e.to_string()))?;
    let mut out = Vec::with_capacity(domain.len() + payload.len());
    out.extend_from_slice(domain);
    out.extend_from_slice(&payload);
    Ok(out)
}

/// Device Rune certificate signed by the user's master `IdentityKey`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceCertificate {
    pub identity_pubkey: RuneId,
    pub device_pubkey: DeviceId,
    pub device_x25519_pubkey: X25519PublicKeyBytes,
    pub label: String,
    pub issued_at: i64,
    pub signature: SignatureBytes,
}

#[derive(Serialize)]
struct DeviceCertificateSignable<'a> {
    identity_pubkey: RuneId,
    device_pubkey: DeviceId,
    device_x25519_pubkey: X25519PublicKeyBytes,
    label: &'a str,
    issued_at: i64,
}

impl DeviceCertificate {
    pub fn canonical_signing_bytes(&self) -> Result<Vec<u8>, ProtoError> {
        canonical_with_domain(
            DOMAIN_DEVICE_CERT,
            &DeviceCertificateSignable {
                identity_pubkey: self.identity_pubkey,
                device_pubkey: self.device_pubkey,
                device_x25519_pubkey: self.device_x25519_pubkey,
                label: &self.label,
                issued_at: self.issued_at,
            },
        )
    }
}

/// Revocation of a single Device Rune («Разбить руну»).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceRevocation {
    pub identity_pubkey: RuneId,
    pub device_pubkey: DeviceId,
    pub revoked_at: i64,
    pub signature: SignatureBytes,
}

#[derive(Serialize)]
struct DeviceRevocationSignable {
    identity_pubkey: RuneId,
    device_pubkey: DeviceId,
    revoked_at: i64,
}

impl DeviceRevocation {
    pub fn canonical_signing_bytes(&self) -> Result<Vec<u8>, ProtoError> {
        canonical_with_domain(
            DOMAIN_DEVICE_REVOKE,
            &DeviceRevocationSignable {
                identity_pubkey: self.identity_pubkey,
                device_pubkey: self.device_pubkey,
                revoked_at: self.revoked_at,
            },
        )
    }
}

/// Permanent global account destruction certificate (`IdentityKey`-signed).
///
/// When offline devices later reconnect to any node or peer, verifying this tombstone
/// triggers an automatic local self-wipe.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountTombstone {
    pub identity_pubkey: RuneId,
    pub deleted_at: i64,
    pub signature: SignatureBytes,
}

#[derive(Serialize)]
struct AccountTombstoneSignable {
    identity_pubkey: RuneId,
    deleted_at: i64,
}

impl AccountTombstone {
    pub fn canonical_signing_bytes(&self) -> Result<Vec<u8>, ProtoError> {
        canonical_with_domain(
            DOMAIN_ACCOUNT_TOMBSTONE,
            &AccountTombstoneSignable {
                identity_pubkey: self.identity_pubkey,
                deleted_at: self.deleted_at,
            },
        )
    }
}

/// Signed access ticket for using a private `rune-node`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NodeAccessTicket {
    pub node_id: NodeId,
    /// If `Some`, restricted to a single user; if `None`, usable by any bearer (e.g. friend invite).
    pub issued_to: Option<RuneId>,
    pub expires_at: Option<i64>,
    pub nonce: [u8; 16],
    pub issued_by: RuneId,
    pub signature: SignatureBytes,
}

#[derive(Serialize)]
struct NodeAccessTicketSignable {
    node_id: NodeId,
    issued_to: Option<RuneId>,
    expires_at: Option<i64>,
    nonce: [u8; 16],
    issued_by: RuneId,
}

impl NodeAccessTicket {
    pub fn canonical_signing_bytes(&self) -> Result<Vec<u8>, ProtoError> {
        canonical_with_domain(
            DOMAIN_NODE_ACCESS_TICKET,
            &NodeAccessTicketSignable {
                node_id: self.node_id,
                issued_to: self.issued_to,
                expires_at: self.expires_at,
                nonce: self.nonce,
                issued_by: self.issued_by,
            },
        )
    }
}

/// Vault replication mode (manual trusted nodes, auto public nodes, or both).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum VaultSyncMode {
    #[default]
    Disabled,
    Manual,
    Auto,
    AutoAndManual,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VaultConfig {
    pub mode: VaultSyncMode,
    pub manual_nodes: Vec<NodeEndpoint>,
    pub auto_replica_count: u8,
}

impl Default for VaultConfig {
    fn default() -> Self {
        Self {
            mode: VaultSyncMode::Disabled,
            manual_nodes: Vec::new(),
            auto_replica_count: 2,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FriendRecord {
    pub rune_id: RuneId,
    pub x25519_pubkey: Option<X25519PublicKeyBytes>,
    pub display_name: String,
    pub petname: Option<String>,
    pub routing_hints: Vec<NodeEndpoint>,
    /// Shared agreed privacy level of the DM chat with this friend (identical on both sides).
    pub chat_level: PrivacyLevel,
    pub added_at: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GuildMembershipRecord {
    pub guild_id: GuildId,
    pub primary_node: NodeEndpoint,
    pub backup_nodes: Vec<NodeEndpoint>,
    pub joined_at: i64,
}

/// User's encrypted social graph (synced to Vault nodes and `.rune-profile` backups).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SocialGraph {
    pub version: u64,
    pub display_name: String,
    pub friends: BTreeMap<RuneId, FriendRecord>,
    pub guilds: BTreeMap<GuildId, GuildMembershipRecord>,
    pub known_nodes: Vec<NodeEndpoint>,
    pub vault_config: VaultConfig,
    pub updated_at: i64,
}

impl SocialGraph {
    pub fn new(display_name: impl Into<String>, now: i64) -> Self {
        Self {
            version: 1,
            display_name: display_name.into(),
            friends: BTreeMap::new(),
            guilds: BTreeMap::new(),
            known_nodes: Vec::new(),
            vault_config: VaultConfig::default(),
            updated_at: now,
        }
    }
}

/// Blind encrypted vault blob uploaded to `rune-node` (encrypted with `vault_key` from seed).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProfileVaultBlob {
    pub owner_pubkey: RuneId,
    pub version: u64,
    pub nonce: [u8; 24],
    pub ciphertext: Vec<u8>,
    pub updated_at: i64,
    pub signature: SignatureBytes,
}

#[derive(Serialize)]
struct ProfileVaultBlobSignable<'a> {
    owner_pubkey: RuneId,
    version: u64,
    nonce: [u8; 24],
    ciphertext: &'a [u8],
    updated_at: i64,
}

impl ProfileVaultBlob {
    pub fn canonical_signing_bytes(&self) -> Result<Vec<u8>, ProtoError> {
        canonical_with_domain(
            DOMAIN_VAULT_BLOB,
            &ProfileVaultBlobSignable {
                owner_pubkey: self.owner_pubkey,
                version: self.version,
                nonce: self.nonce,
                ciphertext: &self.ciphertext,
                updated_at: self.updated_at,
            },
        )
    }
}

/// Portable encrypted `.rune-profile` backup file container (Argon2id + XChaCha20-Poly1305).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EncryptedProfileBackup {
    pub format_version: u8,
    pub salt: [u8; 16],
    pub nonce: [u8; 24],
    pub includes_seed: bool,
    pub ciphertext: Vec<u8>,
}
