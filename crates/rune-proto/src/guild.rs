use std::collections::{BTreeMap, BTreeSet};

use bitflags::bitflags;
use serde::{Deserialize, Serialize};

use crate::{
    error::ProtoError,
    ids::{ChannelId, GuildId, Hash32, NodeEndpoint, RoleId, RuneId, SignatureBytes},
};

pub const DOMAIN_GUILD_CONFIG: &[u8] = b"rune:v1:guild-config:";
pub const DOMAIN_INVITE_TICKET: &[u8] = b"rune:v1:invite-ticket:";
pub const DOMAIN_KNOCK_REQUEST: &[u8] = b"rune:v1:knock-request:";
/// Reserved RoleId range for per-member custom permission overrides (no shared guild role).
pub const CUSTOM_MEMBER_ROLE_ID_MIN: u32 = 100_000;

bitflags! {
    /// Bitmask of permissions granted to a guild role.
    #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
    #[serde(transparent)]
    pub struct RolePermissions: u32 {
        const MANAGE_CONFIG   = 1 << 0;
        const MANAGE_CHANNELS = 1 << 1;
        const KICK_BAN        = 1 << 2;
        const CREATE_INVITE   = 1 << 3;
        const WRITE           = 1 << 4;
        const SPEAK           = 1 << 5;
        const DELETE_ANY      = 1 << 6;

        const DEFAULT_MEMBER  = Self::WRITE.bits() | Self::SPEAK.bits();
        const MODERATOR       = Self::DEFAULT_MEMBER.bits() | Self::KICK_BAN.bits() | Self::DELETE_ANY.bits() | Self::CREATE_INVITE.bits();
        const ADMIN           = Self::MANAGE_CONFIG.bits()
                              | Self::MANAGE_CHANNELS.bits()
                              | Self::KICK_BAN.bits()
                              | Self::CREATE_INVITE.bits()
                              | Self::WRITE.bits()
                              | Self::SPEAK.bits()
                              | Self::DELETE_ANY.bits();
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoleDef {
    pub id: RoleId,
    pub name: String,
    pub permissions: RolePermissions,
    pub color: Option<u32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ChannelKind {
    Text,
    Voice,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum AudioQualityPreset {
    LowSurvival,
    Standard,
    #[default]
    High,
    UltraMusic,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelDef {
    pub id: ChannelId,
    /// Plaintext name for public guilds; for private guilds may hold a placeholder while real name lives in `encrypted_meta`.
    pub name: String,
    pub kind: ChannelKind,
    /// `None` = open to all guild members (shares main guild MLS group).
    /// `Some(roles)` = restricted channel (gets dedicated MLS group).
    pub allowed_roles: Option<BTreeSet<RoleId>>,
    pub max_audio_preset: Option<AudioQualityPreset>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum JoinPolicy {
    #[default]
    Private,
    Knock,
    Public,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum HistoryVisibility {
    #[default]
    Strict,
    Shared,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PublicListingMeta {
    pub name: String,
    pub description: String,
    pub tags: Vec<String>,
}

/// Private guild metadata encrypted under the guild's metadata key.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrivateGuildMeta {
    pub name: String,
    pub description: String,
    pub channel_names: BTreeMap<ChannelId, String>,
    pub role_names: BTreeMap<RoleId, String>,
}

/// Signed, versioned guild charter / manifest (`GuildConfig`).
///
/// Validated by BOTH `rune-node` (enforcement) and clients (anti-tamper chain verification).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GuildConfig {
    pub guild_id: GuildId,
    pub version: u64,
    pub prev_hash: Hash32,
    pub owner_pubkey: RuneId,

    pub default_role_id: RoleId,
    pub roles: BTreeMap<RoleId, RoleDef>,
    pub member_roles: BTreeMap<RuneId, BTreeSet<RoleId>>,
    pub banned: BTreeSet<RuneId>,

    pub channels: BTreeMap<ChannelId, ChannelDef>,

    pub join_policy: JoinPolicy,
    pub history_visibility: HistoryVisibility,
    pub max_file_size_bytes: u64,

    pub primary_node: NodeEndpoint,
    pub backup_nodes: Vec<NodeEndpoint>,
    /// Whether admin/clients seamlessly failover to `backup_nodes` when `primary_node` goes down.
    #[serde(default)]
    pub auto_failover: bool,
    /// Seconds `primary_node` must be unreachable before triggering automatic failover.
    #[serde(default)]
    pub failover_timeout_secs: u32,

    /// Encrypted `PrivateGuildMeta` for private guilds (node cannot read names).
    pub encrypted_meta: Option<Vec<u8>>,
    /// Open listing metadata for public guilds (shown in Explore / Gossip).
    pub public_meta: Option<PublicListingMeta>,

    pub updated_at: i64,
    pub signed_by: RuneId,
    pub signature: SignatureBytes,
}

#[derive(Serialize)]
struct GuildConfigSignable<'a> {
    guild_id: GuildId,
    version: u64,
    prev_hash: Hash32,
    owner_pubkey: RuneId,
    default_role_id: RoleId,
    roles: &'a BTreeMap<RoleId, RoleDef>,
    member_roles: &'a BTreeMap<RuneId, BTreeSet<RoleId>>,
    banned: &'a BTreeSet<RuneId>,
    channels: &'a BTreeMap<ChannelId, ChannelDef>,
    join_policy: JoinPolicy,
    history_visibility: HistoryVisibility,
    max_file_size_bytes: u64,
    primary_node: &'a NodeEndpoint,
    backup_nodes: &'a [NodeEndpoint],
    auto_failover: bool,
    failover_timeout_secs: u32,
    encrypted_meta: &'a Option<Vec<u8>>,
    public_meta: &'a Option<PublicListingMeta>,
    updated_at: i64,
    signed_by: RuneId,
}

impl GuildConfig {
    pub fn canonical_signing_bytes(&self) -> Result<Vec<u8>, ProtoError> {
        let signable = GuildConfigSignable {
            guild_id: self.guild_id,
            version: self.version,
            prev_hash: self.prev_hash,
            owner_pubkey: self.owner_pubkey,
            default_role_id: self.default_role_id,
            roles: &self.roles,
            member_roles: &self.member_roles,
            banned: &self.banned,
            channels: &self.channels,
            join_policy: self.join_policy,
            history_visibility: self.history_visibility,
            max_file_size_bytes: self.max_file_size_bytes,
            primary_node: &self.primary_node,
            backup_nodes: &self.backup_nodes,
            auto_failover: self.auto_failover,
            failover_timeout_secs: self.failover_timeout_secs,
            encrypted_meta: &self.encrypted_meta,
            public_meta: &self.public_meta,
            updated_at: self.updated_at,
            signed_by: self.signed_by,
        };
        let payload =
            postcard::to_allocvec(&signable).map_err(|e| ProtoError::Serialization(e.to_string()))?;
        let mut out = Vec::with_capacity(DOMAIN_GUILD_CONFIG.len() + payload.len());
        out.extend_from_slice(DOMAIN_GUILD_CONFIG);
        out.extend_from_slice(&payload);
        Ok(out)
    }

    /// Deterministic BLAKE3 hash of this signed config version (used as `prev_hash` in `version + 1`).
    pub fn config_hash(&self) -> Result<Hash32, ProtoError> {
        let mut bytes = self.canonical_signing_bytes()?;
        bytes.extend_from_slice(self.signature.as_bytes());
        Ok(Hash32::blake3(&bytes))
    }

    pub fn is_banned(&self, user: &RuneId) -> bool {
        self.banned.contains(user)
    }

    pub fn is_member(&self, user: &RuneId) -> bool {
        *user == self.owner_pubkey || self.member_roles.contains_key(user)
    }

    /// Computes effective role permissions for a user. Banned users always have empty permissions.
    pub fn effective_permissions(&self, user: &RuneId) -> RolePermissions {
        if self.is_banned(user) {
            return RolePermissions::empty();
        }
        if *user == self.owner_pubkey {
            return RolePermissions::ADMIN;
        }
        let Some(role_ids) = self.member_roles.get(user) else {
            if matches!(self.join_policy, JoinPolicy::Public) {
                return self
                    .roles
                    .get(&self.default_role_id)
                    .map(|r| r.permissions)
                    .unwrap_or_else(RolePermissions::empty);
            }
            return RolePermissions::empty();
        };
        // If a member has a dedicated per-member custom permission override (`id >= 100_000`),
        // apply that exact bitmask directly so admins can both grant extra rights and restrict
        // baseline rights for an individual without creating a shared guild role.
        if let Some(custom_role) = role_ids
            .iter()
            .filter(|rid| rid.0 >= CUSTOM_MEMBER_ROLE_ID_MIN)
            .find_map(|rid| self.roles.get(rid))
        {
            return custom_role.permissions;
        }
        let mut perms = self
            .roles
            .get(&self.default_role_id)
            .map(|r| r.permissions)
            .unwrap_or_else(RolePermissions::empty);
        for role_id in role_ids {
            if let Some(role) = self.roles.get(role_id) {
                perms |= role.permissions;
            }
        }
        perms
    }

    pub fn has_permission(&self, user: &RuneId, required: RolePermissions) -> bool {
        self.effective_permissions(user).contains(required)
    }

    pub fn can_access_channel(&self, user: &RuneId, channel_id: &ChannelId) -> bool {
        if self.is_banned(user) || !self.is_member(user) {
            return false;
        }
        let Some(channel) = self.channels.get(channel_id) else {
            return false;
        };
        if *user == self.owner_pubkey {
            return true;
        }
        match &channel.allowed_roles {
            None => true,
            Some(allowed) => self
                .member_roles
                .get(user)
                .map(|roles| roles.iter().any(|r| allowed.contains(r)))
                .unwrap_or(false),
        }
    }
}

/// Cryptographic invite ticket signed by a guild member with `CREATE_INVITE`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct InviteTicket {
    pub guild_id: GuildId,
    pub ticket_id: [u8; 16],
    pub issued_by: RuneId,
    pub expires_at: Option<i64>,
    pub max_uses: Option<u32>,
    pub signature: SignatureBytes,
}

#[derive(Serialize)]
struct InviteTicketSignable {
    guild_id: GuildId,
    ticket_id: [u8; 16],
    issued_by: RuneId,
    expires_at: Option<i64>,
    max_uses: Option<u32>,
}

impl InviteTicket {
    pub fn canonical_signing_bytes(&self) -> Result<Vec<u8>, ProtoError> {
        let payload = postcard::to_allocvec(&InviteTicketSignable {
            guild_id: self.guild_id,
            ticket_id: self.ticket_id,
            issued_by: self.issued_by,
            expires_at: self.expires_at,
            max_uses: self.max_uses,
        })
        .map_err(|e| ProtoError::Serialization(e.to_string()))?;
        let mut out = Vec::with_capacity(DOMAIN_INVITE_TICKET.len() + payload.len());
        out.extend_from_slice(DOMAIN_INVITE_TICKET);
        out.extend_from_slice(&payload);
        Ok(out)
    }
}

/// Signed join application submitted for guilds with `JoinPolicy::Knock`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct KnockRequest {
    pub guild_id: GuildId,
    pub applicant: RuneId,
    pub intro_text: String,
    pub created_at: i64,
    pub signature: SignatureBytes,
}

#[derive(Serialize)]
struct KnockRequestSignable<'a> {
    guild_id: GuildId,
    applicant: RuneId,
    intro_text: &'a str,
    created_at: i64,
}

impl KnockRequest {
    pub fn canonical_signing_bytes(&self) -> Result<Vec<u8>, ProtoError> {
        let payload = postcard::to_allocvec(&KnockRequestSignable {
            guild_id: self.guild_id,
            applicant: self.applicant,
            intro_text: &self.intro_text,
            created_at: self.created_at,
        })
        .map_err(|e| ProtoError::Serialization(e.to_string()))?;
        let mut out = Vec::with_capacity(DOMAIN_KNOCK_REQUEST.len() + payload.len());
        out.extend_from_slice(DOMAIN_KNOCK_REQUEST);
        out.extend_from_slice(&payload);
        Ok(out)
    }
}

/// Publicly discoverable guild summary returned by `GET /v1/explore` on public nodes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExploreGuildEntry {
    pub guild_id: GuildId,
    pub primary_node: NodeEndpoint,
    pub meta: PublicListingMeta,
    pub join_policy: JoinPolicy,
    pub member_count: u32,
    pub updated_at: i64,
}
