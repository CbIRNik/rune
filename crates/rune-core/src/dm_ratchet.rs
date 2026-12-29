//! Double Ratchet (X25519 DH Ratchet + HKDF-SHA256 Symmetric Chain + XChaCha20-Poly1305 AEAD)
//! providing per-message **Forward Secrecy (FS)** and **Post-Compromise Security (PCS)** for
//! Direct Messages (`Common`, `Shadow`, `Secret`, and RAM-only ephemeral `SuperSecret`).

use std::collections::BTreeMap;

use hkdf::Hkdf;
use rand::rngs::OsRng;
use rune_proto::X25519PublicKeyBytes;
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use x25519_dalek::{PublicKey as X25519Public, StaticSecret};
use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};

use crate::{
    error::CoreError,
    lock::{aead_decrypt, aead_encrypt},
};

const INFO_ROOT_KDF: &[u8] = b"rune:v2:dm-ratchet:root-kdf";
const INFO_CHAIN_MSG: &[u8] = b"rune:v2:dm-ratchet:msg-key";
const INFO_CHAIN_NEXT: &[u8] = b"rune:v2:dm-ratchet:next-ck";
const INFO_X3DH_INIT: &[u8] = b"rune:v2:dm-ratchet:x3dh-shared";
const MAX_SKIPPED_MESSAGE_KEYS: usize = 128;

/// Unencrypted ratchet header authenticated via AEAD AAD alongside sender/recipient/scope.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RatchetHeader {
    pub dh_public: X25519PublicKeyBytes,
    pub prev_chain_len: u32,
    pub msg_num: u32,
}

/// Ratchet-encrypted DM wire packet.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RatchetMessage {
    pub header: RatchetHeader,
    pub nonce: [u8; 24],
    pub ciphertext: Vec<u8>,
}

/// Zeroize-on-drop wrapper for a skipped message key so dropping or evicting `DmRatchetState`
/// never leaves orphaned symmetric message keys in heap memory.
#[derive(Clone, Serialize, Deserialize, Zeroize, ZeroizeOnDrop)]
struct SkippedMsgKey([u8; 32]);

/// Serializable Double Ratchet session state (stored under DEK / SecretLayerKey, or RAM-only for `SuperSecret`).
#[derive(Clone, Serialize, Deserialize, Zeroize, ZeroizeOnDrop)]
pub struct DmRatchetState {
    dh_self_secret: [u8; 32],
    dh_self_public: [u8; 32],
    dh_remote_public: Option<[u8; 32]>,
    root_key: [u8; 32],
    send_chain_key: Option<[u8; 32]>,
    recv_chain_key: Option<[u8; 32]>,
    send_msg_num: u32,
    recv_msg_num: u32,
    prev_send_chain_len: u32,
    /// Bounded out-of-order skipped message keys keyed by `(dh_pub_bytes, msg_num)`.
    /// Each value is `ZeroizeOnDrop` (`SkippedMsgKey`), guaranteeing full zeroization on drop/eviction.
    #[zeroize(skip)]
    skipped_keys: BTreeMap<([u8; 32], u32), SkippedMsgKey>,
}

impl std::fmt::Debug for DmRatchetState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DmRatchetState")
            .field("send_msg_num", &self.send_msg_num)
            .field("recv_msg_num", &self.recv_msg_num)
            .field("skipped_count", &self.skipped_keys.len())
            .finish()
    }
}

fn generate_dh_keypair() -> ([u8; 32], [u8; 32]) {
    let secret = StaticSecret::random_from_rng(OsRng);
    let public = X25519Public::from(&secret);
    (secret.to_bytes(), public.to_bytes())
}

fn dh_compute(secret_bytes: &[u8; 32], remote_pub_bytes: &[u8; 32]) -> Zeroizing<[u8; 32]> {
    let secret = StaticSecret::from(*secret_bytes);
    let remote = X25519Public::from(*remote_pub_bytes);
    Zeroizing::new(*secret.diffie_hellman(&remote).as_bytes())
}

fn kdf_rk(root_key: &[u8; 32], dh_out: &[u8; 32]) -> Result<([u8; 32], [u8; 32]), CoreError> {
    let hk = Hkdf::<Sha256>::new(Some(root_key), dh_out);
    let mut okm = Zeroizing::new([0u8; 64]);
    hk.expand(INFO_ROOT_KDF, okm.as_mut())
        .map_err(|e| CoreError::KeyDerivation(e.to_string()))?;
    let mut new_rk = [0u8; 32];
    let mut new_ck = [0u8; 32];
    new_rk.copy_from_slice(&okm[..32]);
    new_ck.copy_from_slice(&okm[32..]);
    Ok((new_rk, new_ck))
}

fn kdf_ck(chain_key: &[u8; 32]) -> Result<([u8; 32], Zeroizing<[u8; 32]>), CoreError> {
    let hk = Hkdf::<Sha256>::new(None, chain_key);
    let mut next_ck = [0u8; 32];
    let mut msg_key = Zeroizing::new([0u8; 32]);
    hk.expand(INFO_CHAIN_NEXT, &mut next_ck)
        .map_err(|e| CoreError::KeyDerivation(e.to_string()))?;
    hk.expand(INFO_CHAIN_MSG, msg_key.as_mut())
        .map_err(|e| CoreError::KeyDerivation(e.to_string()))?;
    Ok((next_ck, msg_key))
}

fn build_ratchet_aad(context_aad: &[u8], header: &RatchetHeader) -> Result<Vec<u8>, CoreError> {
    let hdr_bytes =
        postcard::to_allocvec(header).map_err(|e| CoreError::Serialization(e.to_string()))?;
    let mut aad = Vec::with_capacity(context_aad.len() + hdr_bytes.len() + 4);
    aad.extend_from_slice(context_aad);
    aad.extend_from_slice(&(hdr_bytes.len() as u32).to_le_bytes());
    aad.extend_from_slice(&hdr_bytes);
    Ok(aad)
}

/// Computes an X25519 Diffie-Hellman shared secret wrapped in `Zeroizing` so callers
/// outside `rune-core` never handle raw unzeroized DH outputs.
pub fn x25519_dh_shared(
    secret_bytes: &[u8; 32],
    remote_pub: &X25519PublicKeyBytes,
) -> Zeroizing<[u8; 32]> {
    dh_compute(secret_bytes, &remote_pub.0)
}

/// Derives an initial 32-byte shared root secret from an X25519 handshake DH output
/// bound to both parties' public keys and a session salt.
pub fn derive_initial_root_key(
    dh_shared: &[u8; 32],
    salt: &[u8],
) -> Result<Zeroizing<[u8; 32]>, CoreError> {
    let hk = Hkdf::<Sha256>::new(Some(salt), dh_shared);
    let mut rk = Zeroizing::new([0u8; 32]);
    hk.expand(INFO_X3DH_INIT, rk.as_mut())
        .map_err(|e| CoreError::KeyDerivation(e.to_string()))?;
    Ok(rk)
}

impl DmRatchetState {
    /// Initializes the **initiator** side (Alice) using an initial shared secret and
    /// Bob's current ratchet X25519 public key (performs the first DH ratchet step immediately).
    pub fn init_initiator(
        shared_secret: &[u8; 32],
        remote_ratchet_pub: X25519PublicKeyBytes,
    ) -> Result<Self, CoreError> {
        let (dh_self_secret, dh_self_public) = generate_dh_keypair();
        let dh_out = dh_compute(&dh_self_secret, &remote_ratchet_pub.0);
        let (root_key, send_chain_key) = kdf_rk(shared_secret, &dh_out)?;

        Ok(Self {
            dh_self_secret,
            dh_self_public,
            dh_remote_public: Some(remote_ratchet_pub.0),
            root_key,
            send_chain_key: Some(send_chain_key),
            recv_chain_key: None,
            send_msg_num: 0,
            recv_msg_num: 0,
            prev_send_chain_len: 0,
            skipped_keys: BTreeMap::new(),
        })
    }

    /// Initializes the **responder** side (Bob) with his initial ratchet keypair and shared secret.
    pub fn init_responder(
        shared_secret: &[u8; 32],
        own_ratchet_secret: [u8; 32],
    ) -> Self {
        let secret = StaticSecret::from(own_ratchet_secret);
        let dh_self_public = X25519Public::from(&secret).to_bytes();
        Self {
            dh_self_secret: own_ratchet_secret,
            dh_self_public,
            dh_remote_public: None,
            root_key: *shared_secret,
            send_chain_key: None,
            recv_chain_key: None,
            send_msg_num: 0,
            recv_msg_num: 0,
            prev_send_chain_len: 0,
            skipped_keys: BTreeMap::new(),
        }
    }

    /// Generates a fresh ephemeral X25519 secret for a responder / `SuperSecret` session.
    pub fn generate_ephemeral_secret() -> ([u8; 32], X25519PublicKeyBytes) {
        let (s, p) = generate_dh_keypair();
        (s, X25519PublicKeyBytes(p))
    }

    pub fn self_ratchet_public(&self) -> X25519PublicKeyBytes {
        X25519PublicKeyBytes(self.dh_self_public)
    }

    /// Encrypts `plaintext` advancing the symmetric sending chain key (Forward Secrecy).
    pub fn encrypt(
        &mut self,
        plaintext: &[u8],
        context_aad: &[u8],
    ) -> Result<RatchetMessage, CoreError> {
        let ck = self.send_chain_key.ok_or_else(|| {
            CoreError::KeyDerivation("ratchet send chain not initialized yet".into())
        })?;
        let (next_ck, msg_key) = kdf_ck(&ck)?;
        self.send_chain_key = Some(next_ck);

        let header = RatchetHeader {
            dh_public: X25519PublicKeyBytes(self.dh_self_public),
            prev_chain_len: self.prev_send_chain_len,
            msg_num: self.send_msg_num,
        };
        self.send_msg_num = self.send_msg_num.saturating_add(1);

        let aad = build_ratchet_aad(context_aad, &header)?;
        let (nonce, ciphertext) = aead_encrypt(&msg_key, plaintext, &aad)?;
        Ok(RatchetMessage {
            header,
            nonce,
            ciphertext,
        })
    }

    /// Decrypts a `RatchetMessage`, automatically performing DH ratchet steps (PCS)
    /// and tolerating bounded out-of-order delivery without losing Forward Secrecy.
    pub fn decrypt(
        &mut self,
        msg: &RatchetMessage,
        context_aad: &[u8],
    ) -> Result<Vec<u8>, CoreError> {
        let aad = build_ratchet_aad(context_aad, &msg.header)?;
        let key_id = (msg.header.dh_public.0, msg.header.msg_num);

        // 1. Check previously skipped out-of-order message keys.
        // Authenticate BEFORE removing so an attacker cannot DoS-destroy a skipped key via a forged packet!
        if let Some(skipped_mk) = self.skipped_keys.get(&key_id) {
            let plaintext = aead_decrypt(&skipped_mk.0, &msg.nonce, &msg.ciphertext, &aad)?;
            let _ = self.skipped_keys.remove(&key_id); // `SkippedMsgKey` zeroizes on drop!
            return Ok(plaintext);
        }

        // Work on a cloned candidate state so an unauthenticated/tampered packet can NEVER
        // corrupt our live ratchet chains!
        let mut candidate = self.clone();

        // 2. If peer rotated their DH ratchet public key, advance skipped keys from the old
        // receive chain and perform a fresh DH ratchet step (Post-Compromise Security!).
        if candidate.dh_remote_public != Some(msg.header.dh_public.0) {
            candidate.skip_message_keys(msg.header.prev_chain_len)?;
            candidate.dh_ratchet_step(msg.header.dh_public.0)?;
        }

        // 3. Skip any missing messages within the current receive chain.
        candidate.skip_message_keys(msg.header.msg_num)?;

        let ck = candidate.recv_chain_key.ok_or(CoreError::Decryption)?;
        let (next_ck, msg_key) = kdf_ck(&ck)?;
        candidate.recv_chain_key = Some(next_ck);
        candidate.recv_msg_num = candidate.recv_msg_num.saturating_add(1);

        let plaintext = aead_decrypt(&msg_key, &msg.nonce, &msg.ciphertext, &aad)?;

        // Commit advanced ratchet state ONLY after AEAD authentication succeeds!
        *self = candidate;
        Ok(plaintext)
    }

    fn skip_message_keys(&mut self, until: u32) -> Result<(), CoreError> {
        if self.recv_msg_num.saturating_add(MAX_SKIPPED_MESSAGE_KEYS as u32) < until {
            return Err(CoreError::Decryption);
        }
        let Some(remote_pub) = self.dh_remote_public else {
            return Ok(());
        };
        while self.recv_msg_num < until {
            let Some(ck) = self.recv_chain_key else {
                break;
            };
            let (next_ck, msg_key) = kdf_ck(&ck)?;
            self.recv_chain_key = Some(next_ck);
            if self.skipped_keys.len() >= MAX_SKIPPED_MESSAGE_KEYS
                && let Some(oldest) = self.skipped_keys.keys().next().copied()
            {
                let _ = self.skipped_keys.remove(&oldest);
            }
            self.skipped_keys
                .insert((remote_pub, self.recv_msg_num), SkippedMsgKey(*msg_key));
            self.recv_msg_num = self.recv_msg_num.saturating_add(1);
        }
        Ok(())
    }

    fn dh_ratchet_step(&mut self, new_remote_pub: [u8; 32]) -> Result<(), CoreError> {
        self.prev_send_chain_len = self.send_msg_num;
        self.send_msg_num = 0;
        self.recv_msg_num = 0;
        self.dh_remote_public = Some(new_remote_pub);

        let dh_recv = dh_compute(&self.dh_self_secret, &new_remote_pub);
        let (rk1, recv_ck) = kdf_rk(&self.root_key, &dh_recv)?;
        self.root_key = rk1;
        self.recv_chain_key = Some(recv_ck);

        let (new_self_sec, new_self_pub) = generate_dh_keypair();
        self.dh_self_secret.zeroize();
        self.dh_self_secret = new_self_sec;
        self.dh_self_public = new_self_pub;

        let dh_send = dh_compute(&self.dh_self_secret, &new_remote_pub);
        let (rk2, send_ck) = kdf_rk(&self.root_key, &dh_send)?;
        self.root_key = rk2;
        self.send_chain_key = Some(send_ck);
        Ok(())
    }

    /// Explicitly burns all key material (used for RAM-only `SuperSecret` sessions).
    pub fn burn(&mut self) {
        self.skipped_keys.clear(); // `SkippedMsgKey` zeroizes each key on drop
        self.dh_self_secret.zeroize();
        self.root_key.zeroize();
        if let Some(ref mut ck) = self.send_chain_key {
            ck.zeroize();
        }
        if let Some(ref mut ck) = self.recv_chain_key {
            ck.zeroize();
        }
        self.send_chain_key = None;
        self.recv_chain_key = None;
    }

    pub fn to_bytes(&self) -> Result<Zeroizing<Vec<u8>>, CoreError> {
        let raw = postcard::to_allocvec(self).map_err(|e| CoreError::Serialization(e.to_string()))?;
        Ok(Zeroizing::new(raw))
    }

    pub fn from_bytes(raw: &[u8]) -> Result<Self, CoreError> {
        postcard::from_bytes(raw).map_err(|e| CoreError::Serialization(e.to_string()))
    }
}
