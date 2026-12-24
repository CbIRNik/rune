use rune_proto::{AccountTombstone, WipeTarget};
use thiserror::Error;

/// Errors returned by `rune-daemon` profile, lock, storage, P2P, and network engine layers.
#[derive(Debug, Error)]
pub enum DaemonError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("database error: {0}")]
    Db(#[from] sqlx::Error),

    #[error("protocol error: {0}")]
    Proto(#[from] rune_proto::ProtoError),

    #[error("core crypto error: {0}")]
    Core(#[from] rune_core::CoreError),

    #[error("network error: {0}")]
    Network(String),

    #[error("remote node rejected request (HTTP {status}): {message}")]
    RemoteNode { status: u16, message: String },

    #[error("remote node reported permanent account deletion")]
    RemoteAccountDeleted(Option<Box<AccountTombstone>>),

    #[error("profile not found")]
    ProfileNotFound,

    #[error("no unlocked profile session")]
    ProfileLocked,

    #[error("secret privacy layer is locked; unlock with local Secret password first")]
    SecretLayerLocked,

    #[error("invalid password")]
    InvalidPassword,

    #[error("duress password triggered silent wipe")]
    DuressWiped(WipeTarget),

    #[error("wrong password threshold exceeded; wipe executed")]
    MaxAttemptsWiped(WipeTarget),

    #[error("account has been permanently deleted (AccountTombstone verified)")]
    AccountTombstoned,

    #[error("SuperSecret messages cannot be persisted to disk or queued offline")]
    SuperSecretNotPersistable,

    #[error("peer is currently offline; SuperSecret requires both peers online")]
    PeerOffline,

    #[error("invalid storage or profile state: {0}")]
    InvalidState(String),
}
