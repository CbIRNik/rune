use std::collections::BTreeMap;

use bitflags::bitflags;
use serde::{Deserialize, Serialize};

use crate::{
    error::ProtoError,
    ids::{GroupId, Hash32, NodeEndpoint, RuneId, SignatureBytes},
    message::ExternalBlobRef,
    privacy::PrivacyLevel,
};

pub const DOMAIN_GROUP_CONFIG: &[u8] = b"rune:v1:group-config:";

bitflags! {
    /// Granular permission flags assigned by a Group DM owner to group members.
    /// When a member holds the relevant flag, the action executes in 1 click without peer confirmation.
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
    #[serde(transparent)]
    pub struct GroupPermissions: u32 {
        const INVITE            = 1 << 0;
        const KICK              = 1 << 1;
        const EDIT_META         = 1 << 2;
        const DELETE_ANY        = 1 << 3;
        const DOWNGRADE_PRIVACY = 1 << 4;

        const OWNER_ALL         = Self::INVITE.bits()
                                | Self::KICK.bits()
                                | Self::EDIT_META.bits()
                                | Self::DELETE_ANY.bits()
                                | Self::DOWNGRADE_PRIVACY.bits();
    }
}

/// Signed, versioned manifest for a lightweight Group DM chat (`GroupConfig`).
///
/// Roles:
/// - `owner_pubkey` always has `GroupPermissions::OWNER_ALL` plus exclusive rights to change
///   member permissions or transfer ownership.
/// - Other members hold whatever `GroupPermissions` the owner assigns them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GroupConfig {
    pub group_id: GroupId,
    pub version: u64,
    pub prev_hash: Hash32,
    pub owner_pubkey: RuneId,
    pub name: String,
    pub avatar_ref: Option<ExternalBlobRef>,
    /// Shared privacy tier (`Common`, `Shadow`, or `Secret`); can only be lowered, never raised.
    pub chat_level: PrivacyLevel,
    /// Optional storage node for `Common` group history; `None` for pure P2P `Shadow`/`Secret` groups.
    pub primary_node: Option<NodeEndpoint>,
    pub members: BTreeMap<RuneId, GroupPermissions>,
    pub updated_at: i64,
    pub signed_by: RuneId,
    pub signature: SignatureBytes,
}

#[derive(Serialize)]
struct GroupConfigSignable<'a> {
    group_id: GroupId,
    version: u64,
    prev_hash: Hash32,
    owner_pubkey: RuneId,
    name: &'a str,
    avatar_ref: &'a Option<ExternalBlobRef>,
    chat_level: PrivacyLevel,
    primary_node: &'a Option<NodeEndpoint>,
    members: &'a BTreeMap<RuneId, GroupPermissions>,
    updated_at: i64,
    signed_by: RuneId,
}

impl GroupConfig {
    pub fn canonical_signing_bytes(&self) -> Result<Vec<u8>, ProtoError> {
        let payload = postcard::to_allocvec(&GroupConfigSignable {
            group_id: self.group_id,
            version: self.version,
            prev_hash: self.prev_hash,
            owner_pubkey: self.owner_pubkey,
            name: &self.name,
            avatar_ref: &self.avatar_ref,
            chat_level: self.chat_level,
            primary_node: &self.primary_node,
            members: &self.members,
            updated_at: self.updated_at,
            signed_by: self.signed_by,
        })
        .map_err(|e| ProtoError::Serialization(e.to_string()))?;
        let mut out = Vec::with_capacity(DOMAIN_GROUP_CONFIG.len() + payload.len());
        out.extend_from_slice(DOMAIN_GROUP_CONFIG);
        out.extend_from_slice(&payload);
        Ok(out)
    }

    pub fn config_hash(&self) -> Result<Hash32, ProtoError> {
        let mut bytes = self.canonical_signing_bytes()?;
        bytes.extend_from_slice(self.signature.as_bytes());
        Ok(Hash32::blake3(&bytes))
    }

    pub fn is_member(&self, user: &RuneId) -> bool {
        *user == self.owner_pubkey || self.members.contains_key(user)
    }

    pub fn effective_permissions(&self, user: &RuneId) -> GroupPermissions {
        if *user == self.owner_pubkey {
            return GroupPermissions::OWNER_ALL;
        }
        self.members
            .get(user)
            .copied()
            .unwrap_or_else(GroupPermissions::empty)
    }

    pub fn has_permission(&self, user: &RuneId, required: GroupPermissions) -> bool {
        self.effective_permissions(user).contains(required)
    }
}
