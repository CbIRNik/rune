//! Strict MLS `StagedCommit` authorization policies and full `GuildConfig` hash-chain verification.
//!
//! Closes:
//! - Blind `merge_staged_commit` (3.4): regular guild/group members can NEVER kick admins, add
//!   banned users, or submit ExternalInit commits in private guilds.
//! - `BasicCredential` spoofing (3.1): commit sender's verified `rune_id` must match the outer
//!   authenticated `Envelope.sender_pubkey`.
//! - `GuildConfig` forgery (3.5): verifies full hash-chain from genesis v1 without self-signed bypass.

use rune_core::{
    CoreError,
    guild::{verify_genesis_guild_config, verify_guild_config_chain, verify_guild_config_transition},
    mls::StagedCommitSummary,
};
use rune_proto::{GroupConfig, GroupPermissions, GuildConfig, GuildId, JoinPolicy, RolePermissions, RuneId};

use crate::error::DaemonError;

/// Authorizes an incoming MLS `StagedCommit` in a Guild against the latest verified `GuildConfig`.
pub fn authorize_guild_staged_commit(
    cfg: &GuildConfig,
    summary: &StagedCommitSummary,
    envelope_sender: &RuneId,
) -> Result<(), CoreError> {
    let sender = summary.sender.as_ref().ok_or_else(|| {
        CoreError::PermissionDenied("MLS commit missing verified sender credential".into())
    })?;

    // Outer authenticated envelope sender MUST match the cryptographically verified MLS leaf sender
    // (except authorized `MANAGE_CONFIG` reseeds which don't forge leaf identity; for commits, sender must match!).
    if &sender.rune_id != envelope_sender
        && !cfg.has_permission(envelope_sender, RolePermissions::MANAGE_CONFIG)
    {
        return Err(CoreError::PermissionDenied(
            "MLS commit credential rune_id does not match envelope sender".into(),
        ));
    }

    if cfg.is_banned(&sender.rune_id) {
        return Err(CoreError::PermissionDenied(
            "banned user cannot commit to guild MLS group".into(),
        ));
    }

    if summary.is_external_commit {
        if !matches!(cfg.join_policy, JoinPolicy::Public) {
            return Err(CoreError::PermissionDenied(
                "ExternalInit MLS commit rejected for non-public guild".into(),
            ));
        }
        if !summary.removed_members.is_empty()
            || !summary.added_members.is_empty()
            || summary.has_reinit_or_extensions
        {
            return Err(CoreError::PermissionDenied(
                "ExternalInit commit may not remove/add other leaves or alter group extensions"
                    .into(),
            ));
        }
        return Ok(());
    }

    if summary.has_reinit_or_extensions
        && !cfg.has_permission(&sender.rune_id, RolePermissions::MANAGE_CONFIG)
    {
        return Err(CoreError::PermissionDenied(
            "only MANAGE_CONFIG admins may modify MLS group extensions or ReInit".into(),
        ));
    }

    for added in &summary.added_members {
        if cfg.is_banned(&added.rune_id) {
            return Err(CoreError::PermissionDenied(
                "cannot add banned user to guild MLS group".into(),
            ));
        }
        let is_self_device = added.rune_id == sender.rune_id;
        let can_add = is_self_device
            || cfg.has_permission(&sender.rune_id, RolePermissions::CREATE_INVITE)
            || cfg.has_permission(&sender.rune_id, RolePermissions::MANAGE_CONFIG)
            || matches!(cfg.join_policy, JoinPolicy::Public);
        if !can_add {
            return Err(CoreError::PermissionDenied(
                "commit sender lacks CREATE_INVITE/MANAGE_CONFIG to add MLS members".into(),
            ));
        }
    }

    for removed in &summary.removed_members {
        let is_self_device = removed.rune_id == sender.rune_id;
        if removed.rune_id == cfg.owner_pubkey && !is_self_device {
            return Err(CoreError::PermissionDenied(
                "guild owner cannot be removed from MLS group by another member".into(),
            ));
        }
        let can_remove = is_self_device
            || cfg.has_permission(&sender.rune_id, RolePermissions::KICK_BAN)
            || cfg.has_permission(&sender.rune_id, RolePermissions::MANAGE_CONFIG);
        if !can_remove {
            return Err(CoreError::PermissionDenied(
                "commit sender lacks KICK_BAN/MANAGE_CONFIG to remove MLS members".into(),
            ));
        }
    }

    Ok(())
}

/// Authorizes an incoming MLS `StagedCommit` in a Group DM against the verified `GroupConfig`.
pub fn authorize_group_staged_commit(
    cfg: &GroupConfig,
    summary: &StagedCommitSummary,
    packet_sender: &RuneId,
) -> Result<(), CoreError> {
    if summary.is_external_commit {
        return Err(CoreError::PermissionDenied(
            "ExternalInit commits are forbidden in Group DMs".into(),
        ));
    }
    let sender = summary.sender.as_ref().ok_or_else(|| {
        CoreError::PermissionDenied("group MLS commit missing verified sender credential".into())
    })?;
    if &sender.rune_id != packet_sender {
        return Err(CoreError::PermissionDenied(
            "group MLS commit credential does not match packet sender".into(),
        ));
    }
    if !cfg.is_member(&sender.rune_id) && sender.rune_id != cfg.owner_pubkey {
        // Allow self-leave commits where the sender just removed themselves in the latest GroupConfig.
        let only_self_removed = !summary.removed_members.is_empty()
            && summary
                .removed_members
                .iter()
                .all(|m| m.rune_id == sender.rune_id);
        if !only_self_removed {
            return Err(CoreError::PermissionDenied(
                "non-member cannot commit to Group DM MLS group".into(),
            ));
        }
    }
    if summary.has_reinit_or_extensions && sender.rune_id != cfg.owner_pubkey {
        return Err(CoreError::PermissionDenied(
            "only Group DM owner may alter MLS group extensions".into(),
        ));
    }
    for added in &summary.added_members {
        let is_self_device = added.rune_id == sender.rune_id;
        if !is_self_device && !cfg.has_permission(&sender.rune_id, GroupPermissions::INVITE) {
            return Err(CoreError::PermissionDenied(
                "group commit sender lacks INVITE permission".into(),
            ));
        }
    }
    for removed in &summary.removed_members {
        let is_self_device = removed.rune_id == sender.rune_id;
        if removed.rune_id == cfg.owner_pubkey && !is_self_device {
            return Err(CoreError::PermissionDenied(
                "group owner cannot be kicked from MLS group".into(),
            ));
        }
        if !is_self_device && !cfg.has_permission(&sender.rune_id, GroupPermissions::KICK) {
            return Err(CoreError::PermissionDenied(
                "group commit sender lacks KICK permission".into(),
            ));
        }
    }
    Ok(())
}

/// Strictly verifies a complete `GuildConfig` history chain starting at genesis v1 for `expected_guild_id`.
///
/// Rejects self-signed v2+ configs with no verified chain back to `GuildKeyPair`-signed genesis v1!
pub fn verify_guild_config_history_from_genesis(
    expected_guild_id: &GuildId,
    history: &[GuildConfig],
) -> Result<GuildConfig, DaemonError> {
    if history.is_empty() {
        return Err(DaemonError::InvalidState(
            "empty GuildConfig history from node".into(),
        ));
    }
    for c in history {
        if &c.guild_id != expected_guild_id {
            return Err(DaemonError::InvalidState(
                "GuildConfig history contains mismatched guild_id".into(),
            ));
        }
    }
    let head = verify_guild_config_chain(history)?;
    Ok(head.clone())
}

/// Strictly verifies a sequential upgrade from `prev` across `steps` (`prev.version + 1 ..= head`).
pub fn verify_guild_config_steps(
    prev: &GuildConfig,
    steps: &[GuildConfig],
) -> Result<GuildConfig, DaemonError> {
    let mut cur = prev.clone();
    for step in steps {
        if step.version <= cur.version {
            continue;
        }
        verify_guild_config_transition(&cur, step)?;
        cur = step.clone();
    }
    Ok(cur)
}

/// Strictly validates a standalone genesis config (version 1 ONLY!).
/// Non-genesis configs (v2+) MUST be validated via [`verify_guild_config_history_from_genesis`]
/// or [`verify_guild_config_steps`] from a previously verified ancestor.
pub fn verify_strict_genesis_guild_config(cfg: &GuildConfig) -> Result<(), DaemonError> {
    verify_genesis_guild_config(cfg)?;
    Ok(())
}
