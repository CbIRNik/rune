use std::fmt;

use argon2::{Algorithm, Argon2, Params, Version};
use chacha20poly1305::{
    XChaCha20Poly1305, XNonce,
    aead::{Aead, KeyInit, Payload},
};
use rand::{RngCore, rngs::OsRng};
use rune_proto::{WipePolicy, WipeTarget};
use serde::{Deserialize, Serialize};
use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};

use crate::error::CoreError;

const AAD_DEK_WRAP: &[u8] = b"rune:v1:local-dek-wrap";
const AAD_SECRET_VERIFY: &[u8] = b"rune:v1:secret-layer-verify";

/// Argon2id tuning parameters persisted alongside each wrapped key slot.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct KdfParams {
    pub m_cost_kib: u32,
    pub t_cost: u32,
    pub p_cost: u32,
}

impl KdfParams {
    /// Recommended production Argon2id parameters (64 MiB, 3 iterations, 1 lane).
    pub const fn production() -> Self {
        Self {
            m_cost_kib: 64 * 1024,
            t_cost: 3,
            p_cost: 1,
        }
    }

    /// Lightweight parameters for unit tests (4 MiB, 1 iteration, 1 lane).
    pub const fn fast_for_tests() -> Self {
        Self {
            m_cost_kib: 4 * 1024,
            t_cost: 1,
            p_cost: 1,
        }
    }

    pub fn derive_key(&self, password: &str, salt: &[u8; 16]) -> Result<Zeroizing<[u8; 32]>, CoreError> {
        let params = Params::new(self.m_cost_kib, self.t_cost, self.p_cost, Some(32))
            .map_err(|e| CoreError::KeyDerivation(e.to_string()))?;
        let argon2 = Argon2::new(Algorithm::Argon2id, Version::V0x13, params);
        let mut out = Zeroizing::new([0u8; 32]);
        argon2
            .hash_password_into(password.as_bytes(), salt, out.as_mut())
            .map_err(|e| CoreError::KeyDerivation(e.to_string()))?;
        Ok(out)
    }
}

/// 32-byte per-device Data Encryption Key (`DEK`).
///
/// Wrapped by the user's local device password (`KEK`) so password changes are instant
/// and never require re-encrypting local SQLite history or synchronizing across devices.
#[derive(Clone, Zeroize, ZeroizeOnDrop)]
pub struct DataEncryptionKey(pub [u8; 32]);

impl fmt::Debug for DataEncryptionKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("DataEncryptionKey([REDACTED])")
    }
}

impl DataEncryptionKey {
    pub fn generate() -> Self {
        let mut key = [0u8; 32];
        OsRng.fill_bytes(&mut key);
        Self(key)
    }

    pub fn encrypt(&self, plaintext: &[u8], aad: &[u8]) -> Result<([u8; 24], Vec<u8>), CoreError> {
        aead_encrypt(&self.0, plaintext, aad)
    }

    pub fn decrypt(
        &self,
        nonce: &[u8; 24],
        ciphertext: &[u8],
        aad: &[u8],
    ) -> Result<Vec<u8>, CoreError> {
        aead_decrypt(&self.0, nonce, ciphertext, aad)
    }
}

/// Encrypted slot wrapping a 32-byte DEK under a password-derived Argon2id KEK.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WrappedKeySlot {
    pub salt: [u8; 16],
    pub nonce: [u8; 24],
    pub ciphertext: Vec<u8>,
    pub kdf: KdfParams,
}

impl WrappedKeySlot {
    pub fn wrap(key_bytes: &[u8; 32], password: &str, kdf: KdfParams) -> Result<Self, CoreError> {
        let mut salt = [0u8; 16];
        OsRng.fill_bytes(&mut salt);
        let kek = kdf.derive_key(password, &salt)?;
        let (nonce, ciphertext) = aead_encrypt(&kek, key_bytes, AAD_DEK_WRAP)?;
        Ok(Self {
            salt,
            nonce,
            ciphertext,
            kdf,
        })
    }

    pub fn unwrap(&self, password: &str) -> Result<Zeroizing<[u8; 32]>, CoreError> {
        let kek = self.kdf.derive_key(password, &self.salt)?;
        let plain = aead_decrypt(&kek, &self.nonce, &self.ciphertext, AAD_DEK_WRAP)?;
        let arr: [u8; 32] = plain
            .try_into()
            .map_err(|_| CoreError::Decryption)?;
        Ok(Zeroizing::new(arr))
    }
}

/// Verifier for a silent duress password (never unlocks DEK; only detects duress entry).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DuressVerifier {
    pub salt: [u8; 16],
    pub digest: [u8; 32],
    pub kdf: KdfParams,
}

impl DuressVerifier {
    pub fn new(duress_password: &str, kdf: KdfParams) -> Result<Self, CoreError> {
        let mut salt = [0u8; 16];
        OsRng.fill_bytes(&mut salt);
        let derived = kdf.derive_key(duress_password, &salt)?;
        let digest = *blake3::hash(derived.as_ref()).as_bytes();
        Ok(Self { salt, digest, kdf })
    }

    pub fn matches(&self, candidate: &str) -> Result<bool, CoreError> {
        let derived = self.kdf.derive_key(candidate, &self.salt)?;
        let digest = blake3::hash(derived.as_ref());
        // Constant-time comparison via blake3::Hash Eq (constant_time_eq).
        Ok(digest == blake3::Hash::from(self.digest))
    }
}

/// Outcome of attempting to unlock a local device profile.
#[derive(Debug)]
pub enum UnlockOutcome {
    Unlocked(DataEncryptionKey),
    DuressTriggered(WipeTarget),
    MaxAttemptsWipe(WipeTarget),
    InvalidPassword {
        failed_attempts: u8,
        remaining: Option<u8>,
    },
}

/// Persisted per-device lock metadata (local password + optional duress + wrong-attempt wipe).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceLockRecord {
    pub primary_slot: WrappedKeySlot,
    pub duress_verifier: Option<DuressVerifier>,
    pub failed_attempts: u8,
    pub wipe_policy: WipePolicy,
}

impl DeviceLockRecord {
    /// Creates a new local device lock and returns `(record, fresh_dek)`.
    pub fn create(
        password: &str,
        kdf: KdfParams,
        wipe_policy: WipePolicy,
    ) -> Result<(Self, DataEncryptionKey), CoreError> {
        if password.is_empty() {
            return Err(CoreError::InvalidPassword);
        }
        let dek = DataEncryptionKey::generate();
        let primary_slot = WrappedKeySlot::wrap(&dek.0, password, kdf)?;
        Ok((
            Self {
                primary_slot,
                duress_verifier: None,
                failed_attempts: 0,
                wipe_policy,
            },
            dek,
        ))
    }

    /// Configures or updates the silent duress password (must differ from primary password).
    pub fn set_duress_password(
        &mut self,
        primary_password: &str,
        duress_password: &str,
    ) -> Result<(), CoreError> {
        if duress_password.is_empty() {
            return Err(CoreError::InvalidPassword);
        }
        // Verify caller actually knows the primary password.
        let _ = self
            .primary_slot
            .unwrap(primary_password)
            .map_err(|_| CoreError::InvalidPassword)?;
        if primary_password == duress_password {
            return Err(CoreError::DuressMatchesPrimary);
        }
        self.duress_verifier = Some(DuressVerifier::new(duress_password, self.primary_slot.kdf)?);
        Ok(())
    }

    /// Attempts to unlock the local device DEK, handling duress and wrong-attempt wipe thresholds.
    pub fn unlock(&mut self, password: &str) -> Result<UnlockOutcome, CoreError> {
        if let Some(ref duress) = self.duress_verifier
            && duress.matches(password)?
        {
            return Ok(UnlockOutcome::DuressTriggered(
                self.wipe_policy.on_duress_password.clone(),
            ));
        }

        match self.primary_slot.unwrap(password) {
            Ok(dek_bytes) => {
                self.failed_attempts = 0;
                Ok(UnlockOutcome::Unlocked(DataEncryptionKey(*dek_bytes)))
            }
            Err(_) => {
                self.failed_attempts = self.failed_attempts.saturating_add(1);
                if let Some(max) = self.wipe_policy.max_wrong_attempts {
                    if self.failed_attempts >= max {
                        return Ok(UnlockOutcome::MaxAttemptsWipe(
                            self.wipe_policy.on_max_attempts.clone(),
                        ));
                    }
                    return Ok(UnlockOutcome::InvalidPassword {
                        failed_attempts: self.failed_attempts,
                        remaining: Some(max - self.failed_attempts),
                    });
                }
                Ok(UnlockOutcome::InvalidPassword {
                    failed_attempts: self.failed_attempts,
                    remaining: None,
                })
            }
        }
    }

    /// Instantly rotates the local device password by re-wrapping only the 32-byte DEK.
    pub fn change_password(
        &mut self,
        old_password: &str,
        new_password: &str,
    ) -> Result<(), CoreError> {
        if new_password.is_empty() {
            return Err(CoreError::InvalidPassword);
        }
        if let Some(ref duress) = self.duress_verifier
            && duress.matches(new_password)?
        {
            return Err(CoreError::DuressMatchesPrimary);
        }
        let dek = self
            .primary_slot
            .unwrap(old_password)
            .map_err(|_| CoreError::InvalidPassword)?;
        self.primary_slot = WrappedKeySlot::wrap(&dek, new_password, self.primary_slot.kdf)?;
        self.failed_attempts = 0;
        Ok(())
    }
}

/// RAM-only encryption key for `PrivacyLevel::Secret` local messages & Outbox copies.
///
/// Derived directly from the user's local `Secret` password via Argon2id and never written to disk.
#[derive(Clone, Zeroize, ZeroizeOnDrop)]
pub struct SecretLayerKey([u8; 32]);

impl fmt::Debug for SecretLayerKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SecretLayerKey([REDACTED])")
    }
}

impl SecretLayerKey {
    pub fn encrypt(&self, plaintext: &[u8], aad: &[u8]) -> Result<([u8; 24], Vec<u8>), CoreError> {
        aead_encrypt(&self.0, plaintext, aad)
    }

    pub fn decrypt(
        &self,
        nonce: &[u8; 24],
        ciphertext: &[u8],
        aad: &[u8],
    ) -> Result<Vec<u8>, CoreError> {
        aead_decrypt(&self.0, nonce, ciphertext, aad)
    }
}

/// Non-secret metadata stored on disk to derive and verify the RAM-only `SecretLayerKey`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SecretLayerConfig {
    pub salt: [u8; 16],
    pub verify_nonce: [u8; 24],
    pub verify_ciphertext: Vec<u8>,
    pub kdf: KdfParams,
}

impl SecretLayerConfig {
    const VERIFY_SENTINEL: &'static [u8] = b"rune-secret-layer-ok";

    pub fn create(secret_password: &str, kdf: KdfParams) -> Result<(Self, SecretLayerKey), CoreError> {
        if secret_password.is_empty() {
            return Err(CoreError::InvalidPassword);
        }
        let mut salt = [0u8; 16];
        OsRng.fill_bytes(&mut salt);
        let derived = kdf.derive_key(secret_password, &salt)?;
        let key = SecretLayerKey(*derived);
        let (verify_nonce, verify_ciphertext) =
            key.encrypt(Self::VERIFY_SENTINEL, AAD_SECRET_VERIFY)?;
        Ok((
            Self {
                salt,
                verify_nonce,
                verify_ciphertext,
                kdf,
            },
            key,
        ))
    }

    pub fn unlock(&self, secret_password: &str) -> Result<SecretLayerKey, CoreError> {
        let derived = self.kdf.derive_key(secret_password, &self.salt)?;
        let key = SecretLayerKey(*derived);
        let plain = key
            .decrypt(&self.verify_nonce, &self.verify_ciphertext, AAD_SECRET_VERIFY)
            .map_err(|_| CoreError::InvalidPassword)?;
        if plain.as_slice() != Self::VERIFY_SENTINEL {
            return Err(CoreError::InvalidPassword);
        }
        Ok(key)
    }
}

/// Strictly RAM-only ephemeral buffer for `PrivacyLevel::SuperSecret` sessions.
/// Zeroizes all entries on explicit `burn()` and on `Drop`.
#[derive(Default)]
pub struct SuperSecretSessionBuffer {
    entries: Vec<Zeroizing<Vec<u8>>>,
}

impl SuperSecretSessionBuffer {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push(&mut self, plaintext: Vec<u8>) {
        self.entries.push(Zeroizing::new(plaintext));
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = &[u8]> {
        self.entries.iter().map(|e| e.as_slice())
    }

    /// Immediately zeroizes and clears every entry in RAM.
    pub fn burn(&mut self) {
        for entry in &mut self.entries {
            entry.zeroize();
        }
        self.entries.clear();
        self.entries.shrink_to_fit();
    }
}

impl Drop for SuperSecretSessionBuffer {
    fn drop(&mut self) {
        self.burn();
    }
}

pub(crate) fn aead_encrypt(
    key: &[u8; 32],
    plaintext: &[u8],
    aad: &[u8],
) -> Result<([u8; 24], Vec<u8>), CoreError> {
    let cipher = XChaCha20Poly1305::new(key.into());
    let mut nonce = [0u8; 24];
    OsRng.fill_bytes(&mut nonce);
    let ciphertext = cipher
        .encrypt(
            XNonce::from_slice(&nonce),
            Payload {
                msg: plaintext,
                aad,
            },
        )
        .map_err(|e| CoreError::Encryption(e.to_string()))?;
    Ok((nonce, ciphertext))
}

pub(crate) fn aead_decrypt(
    key: &[u8; 32],
    nonce: &[u8; 24],
    ciphertext: &[u8],
    aad: &[u8],
) -> Result<Vec<u8>, CoreError> {
    let cipher = XChaCha20Poly1305::new(key.into());
    cipher
        .decrypt(
            XNonce::from_slice(nonce),
            Payload {
                msg: ciphertext,
                aad,
            },
        )
        .map_err(|_| CoreError::Decryption)
}
