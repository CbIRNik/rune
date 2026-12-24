use hkdf::Hkdf;
use rand::rngs::OsRng;
use rune_proto::X25519PublicKeyBytes;
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use x25519_dalek::{EphemeralSecret, PublicKey as X25519Public};
use zeroize::Zeroizing;

use crate::{
    error::CoreError,
    keys::DeviceKeyPair,
    lock::{SecretLayerKey, aead_decrypt, aead_encrypt},
};

const SEALED_BOX_INFO: &[u8] = b"rune:v1:forward-encrypted-outbox";
const AAD_SECRET_OUTBOX_COPY: &[u8] = b"rune:v1:secret-outbox-local-copy";

/// Forward-encrypted P2P outbox packet sealed directly to a recipient's X25519 public key.
///
/// The sender immediately drops the ephemeral X25519 private key, so even if the sender's
/// device and `IdentityKey` are later compromised, unsent queued packets cannot be decrypted.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SealedPeerPacket {
    pub ephemeral_pubkey: X25519PublicKeyBytes,
    pub nonce: [u8; 24],
    pub ciphertext: Vec<u8>,
}

/// Separate local copy of an unsent `Secret` message encrypted strictly under the RAM-only `SecretLayerKey`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SecretLocalOutboxCopy {
    pub nonce: [u8; 24],
    pub ciphertext: Vec<u8>,
}

fn derive_sealed_box_key(
    shared_secret: &[u8; 32],
    ephemeral_pub: &X25519PublicKeyBytes,
    recipient_pub: &X25519PublicKeyBytes,
) -> Result<Zeroizing<[u8; 32]>, CoreError> {
    let mut salt = [0u8; 64];
    salt[..32].copy_from_slice(ephemeral_pub.as_bytes());
    salt[32..].copy_from_slice(recipient_pub.as_bytes());
    let hk = Hkdf::<Sha256>::new(Some(&salt), shared_secret);
    let mut key = Zeroizing::new([0u8; 32]);
    hk.expand(SEALED_BOX_INFO, key.as_mut())
        .map_err(|e| CoreError::KeyDerivation(e.to_string()))?;
    Ok(key)
}

/// Seals a `Shadow` or `Secret` payload directly to the recipient's X25519 public key.
pub fn seal_for_peer(
    recipient_x25519: &X25519PublicKeyBytes,
    plaintext: &[u8],
    aad: &[u8],
) -> Result<SealedPeerPacket, CoreError> {
    let ephemeral_secret = EphemeralSecret::random_from_rng(OsRng);
    let ephemeral_pub = X25519PublicKeyBytes(X25519Public::from(&ephemeral_secret).to_bytes());
    let recipient_pub = X25519Public::from(recipient_x25519.0);
    let shared = Zeroizing::new(*ephemeral_secret.diffie_hellman(&recipient_pub).as_bytes());

    let key = derive_sealed_box_key(&shared, &ephemeral_pub, recipient_x25519)?;
    let (nonce, ciphertext) = aead_encrypt(&key, plaintext, aad)?;

    Ok(SealedPeerPacket {
        ephemeral_pubkey: ephemeral_pub,
        nonce,
        ciphertext,
    })
}

/// Opens a sealed outbox packet on the recipient's device.
pub fn open_from_peer(
    recipient_device: &DeviceKeyPair,
    packet: &SealedPeerPacket,
    aad: &[u8],
) -> Result<Vec<u8>, CoreError> {
    let recipient_pub = recipient_device.x25519_public();
    let shared = Zeroizing::new(recipient_device.diffie_hellman(&packet.ephemeral_pubkey));
    let key = derive_sealed_box_key(&shared, &packet.ephemeral_pubkey, &recipient_pub)?;
    aead_decrypt(&key, &packet.nonce, &packet.ciphertext, aad)
}

/// Encrypts the sender's local display copy of a `Secret` message under the RAM-only `SecretLayerKey`.
pub fn encrypt_secret_local_copy(
    secret_key: &SecretLayerKey,
    plaintext: &[u8],
) -> Result<SecretLocalOutboxCopy, CoreError> {
    let (nonce, ciphertext) = secret_key.encrypt(plaintext, AAD_SECRET_OUTBOX_COPY)?;
    Ok(SecretLocalOutboxCopy { nonce, ciphertext })
}

/// Decrypts the sender's local display copy of a `Secret` message using the unlocked `SecretLayerKey`.
pub fn decrypt_secret_local_copy(
    secret_key: &SecretLayerKey,
    copy: &SecretLocalOutboxCopy,
) -> Result<Vec<u8>, CoreError> {
    secret_key.decrypt(&copy.nonce, &copy.ciphertext, AAD_SECRET_OUTBOX_COPY)
}
