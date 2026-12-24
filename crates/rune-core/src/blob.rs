use rand::{RngCore, rngs::OsRng};
use rune_proto::{
    BlobId, BlobLocation, ContentPayload, ExternalBlobRef, FileKeyBytes, Hash32, ThumbnailRef,
};

use crate::{
    error::CoreError,
    lock::{aead_decrypt, aead_encrypt},
};

const AAD_E2EE_BLOB: &[u8] = b"rune:v1:e2ee-blob";

/// Locally encrypted attachment ready for upload to a `rune-node` or P2P seeding via `iroh-blobs`.
pub struct EncryptedBlobData {
    pub blob_id: BlobId,
    pub file_key: FileKeyBytes,
    pub nonce: [u8; 24],
    pub ciphertext: Vec<u8>,
}

/// Encrypts a file/image with a fresh random one-time `file_key` (never the node's key!).
pub fn encrypt_blob(plaintext: &[u8]) -> Result<EncryptedBlobData, CoreError> {
    let mut raw_key = [0u8; 32];
    OsRng.fill_bytes(&mut raw_key);
    let file_key = FileKeyBytes(raw_key);

    let (nonce, ciphertext) = aead_encrypt(file_key.as_bytes(), plaintext, AAD_E2EE_BLOB)?;
    let blob_id = BlobId(Hash32::blake3(&ciphertext));

    Ok(EncryptedBlobData {
        blob_id,
        file_key,
        nonce,
        ciphertext,
    })
}

/// Verifies `blake3(ciphertext) == blob_id` first, then AEAD-decrypts with the one-time `file_key`.
pub fn decrypt_blob(
    expected_blob_id: &BlobId,
    file_key: &FileKeyBytes,
    nonce: &[u8; 24],
    ciphertext: &[u8],
) -> Result<Vec<u8>, CoreError> {
    let actual = Hash32::blake3(ciphertext);
    if actual != expected_blob_id.0 {
        return Err(CoreError::BlobHashMismatch);
    }
    aead_decrypt(file_key.as_bytes(), nonce, ciphertext, AAD_E2EE_BLOB)
}

/// Metadata options when building an external content reference.
pub struct ExternalContentMeta {
    pub mime_type: String,
    pub filename: Option<String>,
    pub blurhash: Option<String>,
    pub thumbnail: Option<Box<ThumbnailRef>>,
    pub locations: Vec<BlobLocation>,
}

/// Implements Layer 1 of the two-layer history model:
/// - payloads `<= inline_threshold` are returned as `ContentPayload::Inline`,
/// - heavier payloads are encrypted into an `ExternalBlobRef` + `EncryptedBlobData`.
///
/// If any target location is a `StorageNode` and the ciphertext exceeds `max_stored_blob_bytes`,
/// returns `CoreError::PayloadTooLarge` so the caller can switch to P2P-only or pick a larger node.
pub fn prepare_content_payload(
    plaintext: &[u8],
    inline_threshold: usize,
    max_stored_blob_bytes: u64,
    meta: ExternalContentMeta,
) -> Result<(ContentPayload, Option<EncryptedBlobData>), CoreError> {
    if plaintext.len() <= inline_threshold && meta.filename.is_none() {
        return Ok((ContentPayload::Inline(plaintext.to_vec()), None));
    }

    let encrypted = encrypt_blob(plaintext)?;
    let encrypted_len = encrypted.ciphertext.len() as u64;

    let stores_on_node = meta
        .locations
        .iter()
        .any(|loc| matches!(loc, BlobLocation::StorageNode(_)));
    if stores_on_node && encrypted_len > max_stored_blob_bytes {
        return Err(CoreError::PayloadTooLarge {
            size: encrypted_len,
            max_allowed: max_stored_blob_bytes,
        });
    }

    let ext = ExternalBlobRef {
        blob_id: encrypted.blob_id,
        file_key: encrypted.file_key.clone(),
        nonce: encrypted.nonce,
        size_bytes: plaintext.len() as u64,
        mime_type: meta.mime_type,
        filename: meta.filename,
        blurhash: meta.blurhash,
        thumbnail: meta.thumbnail,
        locations: meta.locations,
    };

    Ok((ContentPayload::ExternalRef(Box::new(ext)), Some(encrypted)))
}
