use std::fmt;

use bip39::{Language, Mnemonic};
use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use hkdf::Hkdf;
use rand::rngs::OsRng;
use rune_proto::{
    DeviceId, GuildId, PublicKeyBytes, RuneId, SignatureBytes, X25519PublicKeyBytes,
};
use sha2::Sha256;
use x25519_dalek::{PublicKey as X25519Public, StaticSecret};
use zeroize::{Zeroize, ZeroizeOnDrop};

use crate::error::CoreError;

const KDF_SALT_MASTER: &[u8] = b"rune:v1:master-kdf";
const KDF_INFO_IDENTITY_ED25519: &[u8] = b"rune:v1:identity-ed25519";
const KDF_INFO_VAULT_KEY: &[u8] = b"rune:v1:vault-xchacha20poly1305";

/// Supported BIP-39 word counts for Перворуна (Master Seed).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SeedWordCount {
    Words12,
    Words24,
}

impl SeedWordCount {
    pub fn word_count(self) -> usize {
        match self {
            Self::Words12 => 12,
            Self::Words24 => 24,
        }
    }
}

/// 64-byte BIP-39 master seed (Перворуна). Automatically zeroized on drop.
#[derive(Zeroize, ZeroizeOnDrop)]
pub struct MasterSeed {
    seed: [u8; 64],
}

impl fmt::Debug for MasterSeed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("MasterSeed([REDACTED])")
    }
}

impl MasterSeed {
    /// Generates a brand new BIP-39 mnemonic and returns `(MasterSeed, mnemonic_phrase)`.
    pub fn generate(words: SeedWordCount) -> Result<(Self, String), CoreError> {
        let mnemonic = Mnemonic::generate_in(Language::English, words.word_count())
            .map_err(|e| CoreError::InvalidMnemonic(e.to_string()))?;
        let phrase = mnemonic.to_string();
        let seed = mnemonic.to_seed("");
        Ok((Self { seed }, phrase))
    }

    /// Parses and validates an existing BIP-39 mnemonic phrase.
    pub fn from_mnemonic(phrase: &str) -> Result<Self, CoreError> {
        let mnemonic = Mnemonic::parse_in_normalized(Language::English, phrase)
            .map_err(|e| CoreError::InvalidMnemonic(e.to_string()))?;
        let seed = mnemonic.to_seed("");
        Ok(Self { seed })
    }

    fn derive_32(&self, info: &[u8]) -> Result<[u8; 32], CoreError> {
        let hk = Hkdf::<Sha256>::new(Some(KDF_SALT_MASTER), &self.seed);
        let mut okm = [0u8; 32];
        hk.expand(info, &mut okm)
            .map_err(|e| CoreError::KeyDerivation(e.to_string()))?;
        Ok(okm)
    }

    /// Deterministically derives the user's master Ed25519 `IdentityKeyPair` (`RuneId`).
    pub fn derive_identity_keypair(&self) -> Result<IdentityKeyPair, CoreError> {
        let mut raw = self.derive_32(KDF_INFO_IDENTITY_ED25519)?;
        let kp = IdentityKeyPair::from_secret_bytes(raw);
        raw.zeroize();
        Ok(kp)
    }

    /// Deterministically derives the 256-bit `VaultKey` used to encrypt `SocialGraph` blobs on nodes.
    pub fn derive_vault_key(&self) -> Result<VaultKey, CoreError> {
        let raw = self.derive_32(KDF_INFO_VAULT_KEY)?;
        Ok(VaultKey(raw))
    }
}

/// Master Ed25519 key pair representing a user's global `RuneId`.
#[derive(Zeroize, ZeroizeOnDrop)]
pub struct IdentityKeyPair {
    secret: [u8; 32],
}

impl fmt::Debug for IdentityKeyPair {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "IdentityKeyPair(rune_id={:?})", self.rune_id())
    }
}

impl IdentityKeyPair {
    pub fn from_secret_bytes(secret: [u8; 32]) -> Self {
        Self { secret }
    }

    pub fn to_secret_bytes(&self) -> [u8; 32] {
        self.secret
    }

    fn signing_key(&self) -> SigningKey {
        SigningKey::from_bytes(&self.secret)
    }

    pub fn public_key(&self) -> PublicKeyBytes {
        PublicKeyBytes(self.signing_key().verifying_key().to_bytes())
    }

    pub fn rune_id(&self) -> RuneId {
        RuneId(self.public_key())
    }

    pub fn sign(&self, message: &[u8]) -> SignatureBytes {
        let sig = self.signing_key().sign(message);
        SignatureBytes(sig.to_bytes())
    }
}

/// 256-bit symmetric key derived from `MasterSeed` for encrypting the user's cloud Vault.
#[derive(Clone, Zeroize, ZeroizeOnDrop)]
pub struct VaultKey(pub [u8; 32]);

impl VaultKey {
    pub const fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }
}

impl fmt::Debug for VaultKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("VaultKey([REDACTED])")
    }
}

/// Per-device key material ("Руна устройства"): Ed25519 signing + X25519 sealed-box decryption.
#[derive(Zeroize, ZeroizeOnDrop)]
pub struct DeviceKeyPair {
    ed25519_secret: [u8; 32],
    x25519_secret: [u8; 32],
}

impl fmt::Debug for DeviceKeyPair {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "DeviceKeyPair(device_id={:?})", self.device_id())
    }
}

impl DeviceKeyPair {
    pub fn generate() -> Self {
        let ed = SigningKey::generate(&mut OsRng);
        let x = StaticSecret::random_from_rng(OsRng);
        Self {
            ed25519_secret: ed.to_bytes(),
            x25519_secret: x.to_bytes(),
        }
    }

    pub fn from_bytes(ed25519_secret: [u8; 32], x25519_secret: [u8; 32]) -> Self {
        Self {
            ed25519_secret,
            x25519_secret,
        }
    }

    pub fn to_secret_bytes(&self) -> ([u8; 32], [u8; 32]) {
        (self.ed25519_secret, self.x25519_secret)
    }

    pub fn device_id(&self) -> DeviceId {
        let sk = SigningKey::from_bytes(&self.ed25519_secret);
        DeviceId(PublicKeyBytes(sk.verifying_key().to_bytes()))
    }

    pub fn x25519_public(&self) -> X25519PublicKeyBytes {
        let secret = StaticSecret::from(self.x25519_secret);
        let public = X25519Public::from(&secret);
        X25519PublicKeyBytes(public.to_bytes())
    }

    pub fn sign(&self, message: &[u8]) -> SignatureBytes {
        let sk = SigningKey::from_bytes(&self.ed25519_secret);
        SignatureBytes(sk.sign(message).to_bytes())
    }

    pub fn diffie_hellman(&self, peer_public: &X25519PublicKeyBytes) -> [u8; 32] {
        let secret = StaticSecret::from(self.x25519_secret);
        let peer = X25519Public::from(peer_public.0);
        *secret.diffie_hellman(&peer).as_bytes()
    }
}

/// Ed25519 key pair generated when minting a new Guild (`GuildId`).
#[derive(Zeroize, ZeroizeOnDrop)]
pub struct GuildKeyPair {
    secret: [u8; 32],
}

impl fmt::Debug for GuildKeyPair {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "GuildKeyPair(guild_id={:?})", self.guild_id())
    }
}

impl GuildKeyPair {
    pub fn generate() -> Self {
        let sk = SigningKey::generate(&mut OsRng);
        Self {
            secret: sk.to_bytes(),
        }
    }

    pub fn guild_id(&self) -> GuildId {
        let sk = SigningKey::from_bytes(&self.secret);
        GuildId(PublicKeyBytes(sk.verifying_key().to_bytes()))
    }

    pub fn sign(&self, message: &[u8]) -> SignatureBytes {
        let sk = SigningKey::from_bytes(&self.secret);
        SignatureBytes(sk.sign(message).to_bytes())
    }
}

/// Strict Ed25519 signature verification (prevents malleable signatures).
pub fn verify_ed25519(
    pubkey: &PublicKeyBytes,
    message: &[u8],
    signature: &SignatureBytes,
) -> Result<(), CoreError> {
    let vk = VerifyingKey::from_bytes(pubkey.as_bytes()).map_err(|_| CoreError::InvalidSignature)?;
    let sig = Signature::from_bytes(signature.as_bytes());
    vk.verify_strict(message, &sig)
        .map_err(|_| CoreError::InvalidSignature)
}
