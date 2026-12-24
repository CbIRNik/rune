use thiserror::Error;

/// Errors returned by `rune-node` config, key management, storage, domain service, and API layers.
#[derive(Debug, Error)]
pub enum NodeError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("database error: {0}")]
    Db(#[from] sqlx::Error),

    #[error("configuration error: {0}")]
    Config(String),

    #[error("protocol error: {0}")]
    Proto(#[from] rune_proto::ProtoError),

    #[error("core crypto error: {0}")]
    Core(#[from] rune_core::CoreError),

    #[error("bad request: {0}")]
    BadRequest(String),

    #[error("unauthorized: {0}")]
    Unauthorized(String),

    #[error("forbidden: {0}")]
    Forbidden(String),

    #[error("service unavailable: {0}")]
    ServiceUnavailable(String),

    #[error("blob size {size} bytes exceeds node limit {max_allowed} bytes")]
    BlobTooLarge { size: u64, max_allowed: u64 },

    #[error("quota exceeded: {0}")]
    QuotaExceeded(String),

    #[error("blob BLAKE3 hash mismatch")]
    BlobHashMismatch,

    #[error("not found: {0}")]
    NotFound(String),

    #[error("conflict: {0}")]
    Conflict(String),

    #[error("account has been permanently deleted (AccountTombstone present)")]
    AccountDeleted,
}
