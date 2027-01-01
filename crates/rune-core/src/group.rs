use std::collections::BTreeMap;

use ed25519_dalek::{Signer, SigningKey};
use rand::rngs::OsRng;
use rune_proto::{
    ExternalBlobRef, GroupConfig, GroupId, GroupPermissions, Hash32, NodeEndpoint, PrivacyLevel,
    PublicKeyBytes, RuneId, SignatureBytes, validate_chat_level_transition,
};
use zeroize::{Zeroize, ZeroizeOnDrop};

use crate::{
    error::CoreError,
    keys::{IdentityKeyPair, verify_ed25519},
};

/// Ephemeral Ed25519 key pair used to mint a fresh globally unique `GroupId`.
#[derive(Zeroize, ZeroizeOnDrop)]
pub struct GroupKeyPair {
    secret: [u8; 32],
}

impl GroupKeyPair {
    pub fn generate() -> Self {
        let sk = SigningKey::generate(&mut OsRng);
        Self {
            secret: sk.to_bytes(),
        }
    }

    pub fn group_id(&self) -> GroupId {
        let sk = SigningKey::from_bytes(&self.secret);
        GroupId(PublicKeyBytes(sk.verifying_key().to_bytes()))
    }

    pub fn sign(&self, message: &[u8]) -> SignatureBytes {
        let sk = SigningKey::from_bytes(&self.secret);
        SignatureBytes(sk.sign(message).to_bytes())
    }
}

/// Parameters for creating a new Group DM in 1 click.
pub struct NewGroupParams {
    pub name: String,
    pub avatar_ref: Option<ExternalBlobRef>,
    pub chat_level: PrivacyLevel,
    pub primary_node: Option<NodeEndpoint>,
    pub initial_members: BTreeMap<RuneId, GroupPermissions>,
    pub now: i64,
}

/// Creates a new `GroupId` and signed genesis `GroupConfig` (version 1).
/// `SuperSecret` is rejected for persistent Group DM configs (ephemeral RAM-only).
pub fn create_genesis_group_config(
    owner: &IdentityKeyPair,
    params: NewGroupParams,
) -> Result<(GroupKeyPair, GroupConfig), CoreError> {
    if matches!(params.chat_level, PrivacyLevel::SuperSecret) {
        return Err(CoreError::GuildConfigInvalid(
            "Group DM cannot use SuperSecret persistent config".into(),
        ));
    }
    let kp = GroupKeyPair::generate();
    let owner_id = owner.rune_id();
    let mut members = params.initial_members;
    members.insert(owner_id, GroupPermissions::OWNER_ALL);

    let mut cfg = GroupConfig {
        group_id: kp.group_id(),
        version: 1,
        prev_hash: Hash32::ZERO,
        owner_pubkey: owner_id,
        name: params.name,
        avatar_ref: params.avatar_ref,
        chat_level: params.chat_level,
        primary_node: params.primary_node,
        members,
        updated_at: params.now,
        signed_by: owner_id,
        signature: SignatureBytes([0u8; 64]),
    };
    let signing_bytes = cfg.canonical_signing_bytes()?;
    // Genesis v1 is signed by `GroupKeyPair` whose public key IS `cfg.group_id`,
    // cryptographically proving ownership of `group_id` and preventing genesis forgery.
    cfg.signature = kp.sign(&signing_bytes);
    Ok((kp, cfg))
}

/// Validates a genesis `GroupConfig` (version 1).
pub fn verify_genesis_group_config(cfg: &GroupConfig) -> Result<(), CoreError> {
    if cfg.version != 1 {
        return Err(CoreError::GuildConfigInvalid(format!(
            "group genesis version must be 1, got {}",
            cfg.version
        )));
    }
    if cfg.prev_hash != Hash32::ZERO {
        return Err(CoreError::GuildConfigInvalid(
            "group genesis prev_hash must be zero".into(),
        ));
    }
    if cfg.signed_by != cfg.owner_pubkey {
        return Err(CoreError::GuildConfigInvalid(
            "group genesis must declare owner_pubkey as signed_by".into(),
        ));
    }
    if !cfg.is_member(&cfg.owner_pubkey) {
        return Err(CoreError::GuildConfigInvalid(
            "group genesis owner must be a member".into(),
        ));
    }
    if matches!(cfg.chat_level, PrivacyLevel::SuperSecret) {
        return Err(CoreError::GuildConfigInvalid(
            "group chat_level cannot be SuperSecret".into(),
        ));
    }
    let signing_bytes = cfg.canonical_signing_bytes()?;
    verify_ed25519(&cfg.group_id.0, &signing_bytes, &cfg.signature)
}

/// Verifies a complete `GroupConfig` hash-chain starting from genesis version 1.
pub fn verify_group_config_chain(chain: &[GroupConfig]) -> Result<&GroupConfig, CoreError> {
    let first = chain.first().ok_or_else(|| {
        CoreError::GuildConfigInvalid("empty GroupConfig chain".into())
    })?;
    verify_genesis_group_config(first)?;
    let mut prev = first;
    for next in &chain[1..] {
        verify_group_config_transition(prev, next)?;
        prev = next;
    }
    Ok(prev)
}

/// Signs the next version of a `GroupConfig`, enforcing exact owner / delegated member permissions
/// (actions execute immediately in 1 click with no confirmation from other members!).
pub fn sign_group_config_update(
    prev: &GroupConfig,
    mut next: GroupConfig,
    signer: &IdentityKeyPair,
) -> Result<GroupConfig, CoreError> {
    next.guild_like_prepare(prev, signer)?;
    verify_group_config_transition(prev, &next)?;
    Ok(next)
}

trait GroupConfigPrepareExt {
    fn guild_like_prepare(
        &mut self,
        prev: &GroupConfig,
        signer: &IdentityKeyPair,
    ) -> Result<(), CoreError>;
}

impl GroupConfigPrepareExt for GroupConfig {
    fn guild_like_prepare(
        &mut self,
        prev: &GroupConfig,
        signer: &IdentityKeyPair,
    ) -> Result<(), CoreError> {
        self.group_id = prev.group_id;
        self.version = prev.version.saturating_add(1);
        self.prev_hash = prev.config_hash()?;
        self.signed_by = signer.rune_id();
        let signing_bytes = self.canonical_signing_bytes()?;
        self.signature = signer.sign(&signing_bytes);
        Ok(())
    }
}

/// Verifies a `GroupConfig` state transition `prev -> next`.
///
/// Enforces:
/// - Hash-chain & version continuity (`next.version == prev.version + 1`, `next.prev_hash == prev.config_hash()`).
/// - Strict Ed25519 signature by `next.signed_by` (who must be a member in `prev`).
/// - Owner-only: transferring `owner_pubkey`, changing `primary_node`, or modifying any member's `GroupPermissions`.
/// - `EDIT_META`: changing `name` or `avatar_ref`.
/// - `INVITE`: adding new members (non-owners can only add members with empty permissions — no privilege escalation!).
/// - `KICK`: removing other members (owner can NEVER be kicked; any member may remove themselves to leave!).
/// - `DOWNGRADE_PRIVACY` + `validate_chat_level_transition`: lowering `chat_level` (raising is NEVER allowed, even by owner!).
pub fn verify_group_config_transition(
    prev: &GroupConfig,
    next: &GroupConfig,
) -> Result<(), CoreError> {
    if next.group_id != prev.group_id {
        return Err(CoreError::GuildConfigInvalid("group_id mismatch".into()));
    }
    if next.version != prev.version + 1 {
        return Err(CoreError::GuildConfigInvalid(format!(
            "expected group version {}, got {}",
            prev.version + 1,
            next.version
        )));
    }
    let expected_prev = prev.config_hash()?;
    if next.prev_hash != expected_prev {
        return Err(CoreError::GuildConfigInvalid("group prev_hash mismatch".into()));
    }
    let signer = &next.signed_by;
    if !prev.is_member(signer) {
        return Err(CoreError::PermissionDenied(
            "signer is not a member of previous GroupConfig".into(),
        ));
    }

    let is_owner = *signer == prev.owner_pubkey;

    // 1. Ownership transfer & storage node migration are strictly owner-only.
    if next.owner_pubkey != prev.owner_pubkey && !is_owner {
        return Err(CoreError::PermissionDenied(
            "only group owner may transfer ownership".into(),
        ));
    }
    if next.primary_node != prev.primary_node && !is_owner {
        return Err(CoreError::PermissionDenied(
            "only group owner may change primary_node".into(),
        ));
    }
    // Owner must remain a member of the group.
    if !next.is_member(&next.owner_pubkey) {
        return Err(CoreError::GuildConfigInvalid(
            "group owner cannot be removed from members".into(),
        ));
    }

    // 2. Metadata edits (`name`, `avatar_ref`).
    if (next.name != prev.name || next.avatar_ref != prev.avatar_ref)
        && !prev.has_permission(signer, GroupPermissions::EDIT_META)
    {
        return Err(CoreError::PermissionDenied(
            "signer lacks EDIT_META permission in group".into(),
        ));
    }

    // 3. Privacy transition: lowering ONLY (`Secret -> Shadow -> Common`), requires `DOWNGRADE_PRIVACY`.
    if next.chat_level != prev.chat_level {
        validate_chat_level_transition(prev.chat_level, next.chat_level)?;
        if !prev.has_permission(signer, GroupPermissions::DOWNGRADE_PRIVACY) {
            return Err(CoreError::PermissionDenied(
                "signer lacks DOWNGRADE_PRIVACY permission in group".into(),
            ));
        }
    }

    // 4. Member additions, removals (kick / self-leave), and permission edits.
    for (member, next_perms) in &next.members {
        match prev.members.get(member) {
            None => {
                // Added a brand-new member.
                if !prev.has_permission(signer, GroupPermissions::INVITE) {
                    return Err(CoreError::PermissionDenied(
                        "signer lacks INVITE permission in group".into(),
                    ));
                }
                if !is_owner && !next_perms.is_empty() {
                    return Err(CoreError::PermissionDenied(
                        "only group owner may grant non-empty permissions to new members".into(),
                    ));
                }
            }
            Some(prev_perms) => {
                if next_perms != prev_perms && !is_owner {
                    return Err(CoreError::PermissionDenied(
                        "only group owner may modify member permissions".into(),
                    ));
                }
            }
        }
    }

    for removed_member in prev.members.keys() {
        if !next.members.contains_key(removed_member) {
            let is_self_leave = removed_member == signer;
            if *removed_member == prev.owner_pubkey {
                // Only the owner themselves may voluntarily leave, and ONLY while transferring
                // ownership to another remaining member (`next.owner_pubkey != prev.owner_pubkey`).
                if !is_self_leave || next.owner_pubkey == prev.owner_pubkey {
                    return Err(CoreError::PermissionDenied(
                        "group owner cannot be kicked".into(),
                    ));
                }
            } else if !is_self_leave && !prev.has_permission(signer, GroupPermissions::KICK) {
                return Err(CoreError::PermissionDenied(
                    "signer lacks KICK permission in group".into(),
                ));
            }
        }
    }

    // 5. Verify cryptographic Ed25519 signature by `signer`.
    let signing_bytes = next.canonical_signing_bytes()?;
    verify_ed25519(&signer.0, &signing_bytes, &next.signature)
}
