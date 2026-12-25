use serde::{Deserialize, Serialize};

use crate::error::ProtoError;

/// Four-tier privacy hierarchy for DMs and messages (`0` -> `3`).
///
/// Invariant enforced across all layers: `msg_level >= chat_level`.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[repr(u8)]
pub enum PrivacyLevel {
    /// Synced E2EE stored on node (Mailbox / Storage) and local SQLite.
    #[default]
    Common = 0,
    /// Pure P2P (never hits storage nodes), stored only in local SQLite.
    Shadow = 1,
    /// Pure P2P, stored locally under a separate local `Secret` password with anti-spy blur.
    Secret = 2,
    /// Pure P2P, strictly RAM-only (`zeroize` on exit), no password, requires peer online.
    SuperSecret = 3,
}

impl PrivacyLevel {
    /// Whether messages at this level may be persisted on a `rune-node` (Mailbox / Storage).
    pub const fn allows_node_storage(self) -> bool {
        matches!(self, Self::Common)
    }

    /// Whether messages at this level may be persisted to local disk (SQLite).
    pub const fn allows_disk_storage(self) -> bool {
        !matches!(self, Self::SuperSecret)
    }

    /// Whether sending requires the recipient to be actively online right now.
    pub const fn requires_online_peer(self) -> bool {
        matches!(self, Self::SuperSecret)
    }

    /// Whether viewing/decrypting local history requires the device's local `Secret` password.
    pub const fn requires_secret_password(self) -> bool {
        matches!(self, Self::Secret)
    }

    /// Whether anti-spy blur and OS screen-capture protection apply.
    pub const fn uses_anti_spy_protection(self) -> bool {
        matches!(self, Self::Secret | Self::SuperSecret)
    }
}

/// Enforces the monotonic privacy invariant: a message can never be weaker than its chat.
pub fn validate_message_level(
    chat_level: PrivacyLevel,
    msg_level: PrivacyLevel,
) -> Result<(), ProtoError> {
    if msg_level < chat_level {
        return Err(ProtoError::PrivacyLevelViolation {
            chat_level,
            msg_level,
        });
    }
    Ok(())
}

/// Enforces the chat privacy transition rule:
/// - **Lowering** persistent chat privacy is ALLOWED (`Secret -> Shadow -> Common`):
///   older messages keep their stronger level and storage (`msg_level >= new_chat_level`).
/// - **Raising** an existing chat's privacy level is FORBIDDEN (`Common -> Shadow/Secret`,
///   `Shadow -> Secret`): past history already existed at a weaker tier and cannot be made
///   retroactively private; open a new higher-privacy chat/tab instead.
/// - **`SuperSecret` is strictly immutable**: ephemeral RAM sessions cannot be converted
///   to or from any persistent tier.
pub fn validate_chat_level_transition(
    current: PrivacyLevel,
    next: PrivacyLevel,
) -> Result<(), ProtoError> {
    if current == next {
        return Ok(());
    }
    if matches!(current, PrivacyLevel::SuperSecret) || matches!(next, PrivacyLevel::SuperSecret) {
        return Err(ProtoError::InvalidChatPrivacyTransition {
            from: current,
            to: next,
        });
    }
    if next > current {
        return Err(ProtoError::InvalidChatPrivacyTransition {
            from: current,
            to: next,
        });
    }
    Ok(())
}

/// Strictly forbids forwarding messages out of `Secret` or `SuperSecret` tiers to prevent leaks.
pub fn validate_forward_allowed(source_level: PrivacyLevel) -> Result<(), ProtoError> {
    if matches!(
        source_level,
        PrivacyLevel::Secret | PrivacyLevel::SuperSecret
    ) {
        return Err(ProtoError::ForwardNotAllowed(source_level));
    }
    Ok(())
}

/// Granular categories to wipe on wrong-password threshold or duress password trigger.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WipeTarget {
    pub common_local: bool,
    pub common_nodes: bool,
    pub shadow_local: bool,
    pub secret_local: bool,
    pub revoke_device: bool,
}

/// Emergency wipe & duress password settings stored per device profile.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WipePolicy {
    /// Optional number of consecutive wrong password attempts before triggering `on_max_attempts`.
    pub max_wrong_attempts: Option<u8>,
    pub on_max_attempts: WipeTarget,
    pub on_duress_password: WipeTarget,
}

impl Default for WipePolicy {
    fn default() -> Self {
        Self {
            max_wrong_attempts: None,
            on_max_attempts: WipeTarget::default(),
            on_duress_password: WipeTarget {
                common_local: false,
                common_nodes: false,
                shadow_local: true,
                secret_local: true,
                revoke_device: false,
            },
        }
    }
}
