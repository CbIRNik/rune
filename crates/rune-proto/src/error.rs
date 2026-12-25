use thiserror::Error;

use crate::privacy::PrivacyLevel;

/// Errors returned by protocol types, link codecs, and structural validations.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum ProtoError {
    #[error("invalid hex encoding: {0}")]
    InvalidHex(String),

    #[error("invalid byte length: expected {expected}, got {actual}")]
    InvalidLength { expected: usize, actual: usize },

    #[error("invalid rune link format: {0}")]
    InvalidLink(String),

    #[error("unsupported rune link version: {0}")]
    UnsupportedLinkVersion(u8),

    #[error("serialization error: {0}")]
    Serialization(String),

    #[error("privacy level violation: message level {msg_level:?} is weaker than chat minimum {chat_level:?}")]
    PrivacyLevelViolation {
        chat_level: PrivacyLevel,
        msg_level: PrivacyLevel,
    },

    #[error("invalid chat privacy transition from {from:?} to {to:?}: chat privacy can only be lowered (Secret -> Shadow -> Common), never raised, and SuperSecret is immutable")]
    InvalidChatPrivacyTransition {
        from: PrivacyLevel,
        to: PrivacyLevel,
    },

    #[error("forwarding messages from {0:?} privacy level is strictly forbidden")]
    ForwardNotAllowed(PrivacyLevel),

    #[error("invalid payload: {0}")]
    InvalidPayload(String),
}
