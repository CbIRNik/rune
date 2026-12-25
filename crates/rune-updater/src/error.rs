use thiserror::Error;

#[derive(Debug, Error)]
pub enum UpdaterError {
    #[error("invalid semver version: {0}")]
    InvalidVersion(String),

    #[error("invalid release manifest: {0}")]
    InvalidManifest(String),

    #[error("untrusted release signing key")]
    UntrustedKey,

    #[error("release manifest Ed25519 signature verification failed")]
    InvalidSignature,

    #[error("downgrade rejected: candidate {candidate} is not newer than current {current}")]
    DowngradeBlocked { current: String, candidate: String },

    #[error("no release artifact available for current platform ({0})")]
    UnsupportedPlatform(String),

    #[error("artifact size mismatch: expected {expected} bytes, got {actual}")]
    SizeMismatch { expected: u64, actual: u64 },

    #[error("artifact {algorithm} hash mismatch: expected {expected}, got {actual}")]
    HashMismatch {
        algorithm: &'static str,
        expected: String,
        actual: String,
    },

    #[error("chunk #{chunk_index} BLAKE3 mismatch: expected {expected}, got {actual}")]
    ChunkHashMismatch {
        chunk_index: usize,
        expected: String,
        actual: String,
    },

    #[error("update source unavailable: {0}")]
    SourceUnavailable(String),

    #[error("network error: {0}")]
    Network(String),

    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("update apply failed: {0}")]
    ApplyFailed(String),
}
