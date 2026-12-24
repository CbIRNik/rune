use rune_proto::ProtoError;
use thiserror::Error;

/// Core cryptographic, validation, and MLS errors.
#[derive(Debug, Error)]
pub enum CoreError {
    #[error("protocol error: {0}")]
    Proto(#[from] ProtoError),

    #[error("invalid BIP-39 mnemonic: {0}")]
    InvalidMnemonic(String),

    #[error("key derivation failed: {0}")]
    KeyDerivation(String),

    #[error("invalid Ed25519 signature")]
    InvalidSignature,

    #[error("AEAD encryption failed: {0}")]
    Encryption(String),

    #[error("AEAD decryption failed (wrong key or tampered ciphertext)")]
    Decryption,

    #[error("invalid password")]
    InvalidPassword,

    #[error("duress password cannot equal primary password")]
    DuressMatchesPrimary,

    #[error("invalid guild config: {0}")]
    GuildConfigInvalid(String),

    #[error("permission denied: {0}")]
    PermissionDenied(String),

    #[error("ticket expired or invalid: {0}")]
    InvalidTicket(String),

    #[error("blob BLAKE3 hash mismatch (corrupted or tampered data)")]
    BlobHashMismatch,

    #[error("payload size {size} bytes exceeds node storage limit {max_allowed} bytes")]
    PayloadTooLarge { size: u64, max_allowed: u64 },

    #[error("MLS error: {0}")]
    Mls(String),

    #[error("transport error: {0}")]
    Transport(String),

    #[error("storage error: {0}")]
    Storage(String),

    #[error("serialization error: {0}")]
    Serialization(String),
}
