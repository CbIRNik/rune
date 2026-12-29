use hkdf::Hkdf;
use rand::{RngCore, rngs::OsRng};
use rune_proto::{
    DeviceCertificate, DeviceId, RuneId, SignatureBytes, X25519PublicKeyBytes,
};
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use x25519_dalek::{EphemeralSecret, PublicKey as X25519Public};
use zeroize::Zeroizing;

use crate::{
    error::CoreError,
    identity::verify_device_certificate,
    keys::{DeviceKeyPair, verify_ed25519},
    lock::{SecretLayerKey, aead_decrypt, aead_encrypt},
};

const SEALED_BOX_INFO: &[u8] = b"rune:v1:forward-encrypted-outbox";
const AAD_SECRET_OUTBOX_COPY: &[u8] = b"rune:v1:secret-outbox-local-copy";
const DOMAIN_SIGNED_PEER_ENVELOPE: &[u8] = b"rune:v2:signed-peer-envelope:";
const DOMAIN_MULTI_DEVICE_CONTENT: &[u8] = b"rune:v2:multi-device-content:";
const DOMAIN_CALL_SIGNAL_V2: &[u8] = b"rune:v2:e2ee-call-signal:";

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

/// Cryptographically authenticated inner payload signed by the sender's `DeviceKeyPair`
/// backed by its `IdentityKey`-signed `DeviceCertificate`.
///
/// Prevents a compromised `rune-node` or MITM from spoofing `sender_pubkey`, replaying packets
/// across recipients/contexts, or injecting forged control messages (e.g. `DowngradeDmChat`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignedPeerEnvelope {
    pub sender_rune_id: RuneId,
    pub sender_device_id: DeviceId,
    pub device_cert: DeviceCertificate,
    pub recipient_rune_id: RuneId,
    pub context_id: Vec<u8>,
    pub payload: Vec<u8>,
    pub device_signature: SignatureBytes,
}

#[derive(Serialize)]
struct SignedPeerEnvelopeSignable<'a> {
    sender_rune_id: RuneId,
    sender_device_id: DeviceId,
    recipient_rune_id: RuneId,
    context_id: &'a [u8],
    payload: &'a [u8],
}

impl SignedPeerEnvelope {
    fn canonical_signing_bytes(&self) -> Result<Vec<u8>, CoreError> {
        let body = postcard::to_allocvec(&SignedPeerEnvelopeSignable {
            sender_rune_id: self.sender_rune_id,
            sender_device_id: self.sender_device_id,
            recipient_rune_id: self.recipient_rune_id,
            context_id: &self.context_id,
            payload: &self.payload,
        })
        .map_err(|e| CoreError::Serialization(e.to_string()))?;
        let mut out = Vec::with_capacity(DOMAIN_SIGNED_PEER_ENVELOPE.len() + body.len());
        out.extend_from_slice(DOMAIN_SIGNED_PEER_ENVELOPE);
        out.extend_from_slice(&body);
        Ok(out)
    }

    pub fn sign(
        sender_device: &DeviceKeyPair,
        sender_cert: DeviceCertificate,
        recipient_rune_id: RuneId,
        context_id: Vec<u8>,
        payload: Vec<u8>,
    ) -> Result<Self, CoreError> {
        if sender_cert.device_pubkey != sender_device.device_id() {
            return Err(CoreError::PermissionDenied(
                "sender DeviceCertificate does not match DeviceKeyPair".into(),
            ));
        }
        let mut env = Self {
            sender_rune_id: sender_cert.identity_pubkey,
            sender_device_id: sender_cert.device_pubkey,
            device_cert: sender_cert,
            recipient_rune_id,
            context_id,
            payload,
            device_signature: SignatureBytes([0u8; 64]),
        };
        let bytes = env.canonical_signing_bytes()?;
        env.device_signature = sender_device.sign(&bytes);
        Ok(env)
    }

    pub fn verify(
        &self,
        expected_sender: Option<&RuneId>,
        expected_recipient: Option<&RuneId>,
        expected_context_id: Option<&[u8]>,
        revoked_devices: &[DeviceId],
    ) -> Result<(), CoreError> {
        verify_device_certificate(&self.device_cert)?;
        if self.device_cert.identity_pubkey != self.sender_rune_id
            || self.device_cert.device_pubkey != self.sender_device_id
        {
            return Err(CoreError::PermissionDenied(
                "SignedPeerEnvelope DeviceCertificate mismatch".into(),
            ));
        }
        if revoked_devices.contains(&self.sender_device_id) {
            return Err(CoreError::PermissionDenied(
                "sender device has been revoked".into(),
            ));
        }
        if let Some(exp_sender) = expected_sender
            && exp_sender != &self.sender_rune_id
        {
            return Err(CoreError::PermissionDenied(
                "SignedPeerEnvelope sender_rune_id does not match claimed sender".into(),
            ));
        }
        if let Some(exp_recip) = expected_recipient
            && exp_recip != &self.recipient_rune_id
        {
            return Err(CoreError::PermissionDenied(
                "SignedPeerEnvelope recipient_rune_id mismatch".into(),
            ));
        }
        if let Some(exp_ctx) = expected_context_id
            && exp_ctx != self.context_id.as_slice()
        {
            return Err(CoreError::PermissionDenied(
                "SignedPeerEnvelope context_id mismatch".into(),
            ));
        }
        let bytes = self.canonical_signing_bytes()?;
        verify_ed25519(&self.sender_device_id.0, &bytes, &self.device_signature)
    }
}

/// Compact per-device key wrap (48-byte AEAD ciphertext of the 32-byte symmetric content key).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceKeyWrap {
    pub recipient_x25519: X25519PublicKeyBytes,
    pub ephemeral_pubkey: X25519PublicKeyBytes,
    pub nonce: [u8; 24],
    pub wrapped_key: Vec<u8>,
}

/// Single-ciphertext multi-device sealed envelope (1 encrypted payload + N compact key-wraps).
///
/// Eliminates the legacy `.take(6)` device truncation and N-fold payload amplification while
/// seamlessly supporting self-copy delivery to the sender's other devices.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MultiDeviceSealedEnvelope {
    pub magic: [u8; 4],
    pub content_nonce: [u8; 24],
    pub content_ciphertext: Vec<u8>,
    pub key_wraps: Vec<DeviceKeyWrap>,
}

pub const MULTI_DEVICE_ENVELOPE_MAGIC: [u8; 4] = *b"RMD2";

/// Builds a domain-separated dynamic AAD binding `(domain, sender, recipient, recipient_x25519, context_id)`.
pub fn build_peer_aad(
    domain: &[u8],
    sender: &RuneId,
    recipient: &RuneId,
    recipient_x25519: &X25519PublicKeyBytes,
    context_id: &[u8],
) -> Vec<u8> {
    let mut aad = Vec::with_capacity(domain.len() + 32 + 32 + 32 + context_id.len() + 4);
    aad.extend_from_slice(domain);
    aad.extend_from_slice(sender.0.as_bytes());
    aad.extend_from_slice(recipient.0.as_bytes());
    aad.extend_from_slice(recipient_x25519.as_bytes());
    aad.extend_from_slice(&(context_id.len() as u32).to_le_bytes());
    aad.extend_from_slice(context_id);
    aad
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

/// Signcrypts a payload for a single recipient device with dynamic AAD and Ed25519 device signature.
pub fn seal_authenticated_for_peer(
    sender_device: &DeviceKeyPair,
    sender_cert: DeviceCertificate,
    recipient_rune_id: RuneId,
    recipient_x25519: &X25519PublicKeyBytes,
    domain: &[u8],
    context_id: &[u8],
    plaintext: &[u8],
) -> Result<SealedPeerPacket, CoreError> {
    let sender_rune_id = sender_cert.identity_pubkey;
    let signed = SignedPeerEnvelope::sign(
        sender_device,
        sender_cert,
        recipient_rune_id,
        context_id.to_vec(),
        plaintext.to_vec(),
    )?;
    let inner_bytes = Zeroizing::new(
        postcard::to_allocvec(&signed).map_err(|e| CoreError::Serialization(e.to_string()))?,
    );
    let aad = build_peer_aad(
        domain,
        &sender_rune_id,
        &recipient_rune_id,
        recipient_x25519,
        context_id,
    );
    seal_for_peer(recipient_x25519, &inner_bytes, &aad)
}

/// Opens and cryptographically verifies a signcrypted packet from a peer.
#[allow(clippy::too_many_arguments)]
pub fn open_authenticated_from_peer(
    recipient_device: &DeviceKeyPair,
    recipient_rune_id: &RuneId,
    expected_sender: &RuneId,
    domain: &[u8],
    context_id: &[u8],
    packet: &SealedPeerPacket,
    revoked_devices: &[DeviceId],
) -> Result<SignedPeerEnvelope, CoreError> {
    let recipient_x25519 = recipient_device.x25519_public();
    let aad = build_peer_aad(
        domain,
        expected_sender,
        recipient_rune_id,
        &recipient_x25519,
        context_id,
    );
    let inner_bytes = Zeroizing::new(open_from_peer(recipient_device, packet, &aad)?);
    let signed: SignedPeerEnvelope = postcard::from_bytes(&inner_bytes)
        .map_err(|e| CoreError::Serialization(e.to_string()))?;
    signed.verify(
        Some(expected_sender),
        Some(recipient_rune_id),
        Some(context_id),
        revoked_devices,
    )?;
    Ok(signed)
}

/// Encrypts and signs a single payload ONCE, wrapping the symmetric 32-byte key for ALL
/// `recipient_device_keys` (supporting unlimited active devices + sender self-copy devices).
#[allow(clippy::too_many_arguments)]
pub fn seal_authenticated_for_devices(
    sender_device: &DeviceKeyPair,
    sender_cert: DeviceCertificate,
    recipient_rune_id: RuneId,
    recipient_device_keys: &[X25519PublicKeyBytes],
    domain: &[u8],
    context_id: &[u8],
    plaintext: &[u8],
) -> Result<MultiDeviceSealedEnvelope, CoreError> {
    if recipient_device_keys.is_empty() {
        return Err(CoreError::KeyDerivation(
            "at least one recipient device X25519 key is required".into(),
        ));
    }
    let sender_rune_id = sender_cert.identity_pubkey;
    let signed = SignedPeerEnvelope::sign(
        sender_device,
        sender_cert,
        recipient_rune_id,
        context_id.to_vec(),
        plaintext.to_vec(),
    )?;
    let inner_bytes = Zeroizing::new(
        postcard::to_allocvec(&signed).map_err(|e| CoreError::Serialization(e.to_string()))?,
    );

    let mut content_key = Zeroizing::new([0u8; 32]);
    OsRng.fill_bytes(content_key.as_mut());

    let mut content_aad = Vec::with_capacity(
        DOMAIN_MULTI_DEVICE_CONTENT.len() + domain.len() + 64 + context_id.len(),
    );
    content_aad.extend_from_slice(DOMAIN_MULTI_DEVICE_CONTENT);
    content_aad.extend_from_slice(domain);
    content_aad.extend_from_slice(sender_rune_id.0.as_bytes());
    content_aad.extend_from_slice(recipient_rune_id.0.as_bytes());
    content_aad.extend_from_slice(context_id);

    let (content_nonce, content_ciphertext) = aead_encrypt(&content_key, &inner_bytes, &content_aad)?;

    let mut key_wraps = Vec::with_capacity(recipient_device_keys.len());
    for dev_x25519 in recipient_device_keys {
        if key_wraps
            .iter()
            .any(|w: &DeviceKeyWrap| &w.recipient_x25519 == dev_x25519)
        {
            continue;
        }
        let wrap_aad = build_peer_aad(
            domain,
            &sender_rune_id,
            &recipient_rune_id,
            dev_x25519,
            context_id,
        );
        let wrapped = seal_for_peer(dev_x25519, content_key.as_ref(), &wrap_aad)?;
        key_wraps.push(DeviceKeyWrap {
            recipient_x25519: *dev_x25519,
            ephemeral_pubkey: wrapped.ephemeral_pubkey,
            nonce: wrapped.nonce,
            wrapped_key: wrapped.ciphertext,
        });
    }

    Ok(MultiDeviceSealedEnvelope {
        magic: MULTI_DEVICE_ENVELOPE_MAGIC,
        content_nonce,
        content_ciphertext,
        key_wraps,
    })
}

/// Opens and verifies a `MultiDeviceSealedEnvelope` using this device's X25519 key.
#[allow(clippy::too_many_arguments)]
pub fn open_authenticated_multi_device(
    recipient_device: &DeviceKeyPair,
    mailbox_owner_rune_id: &RuneId,
    expected_sender: &RuneId,
    domain: &[u8],
    context_id: &[u8],
    envelope: &MultiDeviceSealedEnvelope,
    revoked_devices: &[DeviceId],
) -> Result<SignedPeerEnvelope, CoreError> {
    if envelope.magic != MULTI_DEVICE_ENVELOPE_MAGIC {
        return Err(CoreError::Decryption);
    }
    let my_x25519 = recipient_device.x25519_public();
    let wrap = envelope
        .key_wraps
        .iter()
        .find(|w| w.recipient_x25519 == my_x25519)
        .ok_or(CoreError::Decryption)?;

    let wrap_aad = build_peer_aad(
        domain,
        expected_sender,
        mailbox_owner_rune_id,
        &my_x25519,
        context_id,
    );
    let sealed_wrap = SealedPeerPacket {
        ephemeral_pubkey: wrap.ephemeral_pubkey,
        nonce: wrap.nonce,
        ciphertext: wrap.wrapped_key.clone(),
    };
    let raw_key = Zeroizing::new(open_from_peer(recipient_device, &sealed_wrap, &wrap_aad)?);
    let content_key: Zeroizing<[u8; 32]> = Zeroizing::new(
        raw_key
            .as_slice()
            .try_into()
            .map_err(|_| CoreError::Decryption)?,
    );

    let mut content_aad = Vec::with_capacity(
        DOMAIN_MULTI_DEVICE_CONTENT.len() + domain.len() + 64 + context_id.len(),
    );
    content_aad.extend_from_slice(DOMAIN_MULTI_DEVICE_CONTENT);
    content_aad.extend_from_slice(domain);
    content_aad.extend_from_slice(expected_sender.0.as_bytes());
    content_aad.extend_from_slice(mailbox_owner_rune_id.0.as_bytes());
    content_aad.extend_from_slice(context_id);

    let inner_bytes = Zeroizing::new(aead_decrypt(
        &content_key,
        &envelope.content_nonce,
        &envelope.content_ciphertext,
        &content_aad,
    )?);
    let signed: SignedPeerEnvelope = postcard::from_bytes(&inner_bytes)
        .map_err(|e| CoreError::Serialization(e.to_string()))?;
    signed.verify(
        Some(expected_sender),
        Some(mailbox_owner_rune_id),
        Some(context_id),
        revoked_devices,
    )?;
    Ok(signed)
}

/// Wire JSON wrapper for end-to-end encrypted & signed WebRTC `CallSignalPacket.signal_json`.
///
/// Prevents compromised `rune-node`s or network MITMs from reading or tampering with SDP
/// DTLS fingerprints (`a=fingerprint:sha-256`) and ICE candidates.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EncryptedCallSignalJson {
    pub rune_sig_e2ee: u8,
    pub envelope_b64: String,
}

/// Seals and signs a WebRTC signaling JSON string to all active X25519 devices of `target_rune_id`,
/// binding `room_id`, `sender`, and `target` in both the signature and AEAD AAD.
pub fn seal_call_signal_json(
    sender_device: &DeviceKeyPair,
    sender_cert: DeviceCertificate,
    target_rune_id: RuneId,
    target_device_keys: &[X25519PublicKeyBytes],
    room_id: &str,
    signal_json: &str,
) -> Result<String, CoreError> {
    let envelope = seal_authenticated_for_devices(
        sender_device,
        sender_cert,
        target_rune_id,
        target_device_keys,
        DOMAIN_CALL_SIGNAL_V2,
        room_id.as_bytes(),
        signal_json.as_bytes(),
    )?;
    let raw = postcard::to_allocvec(&envelope).map_err(|e| CoreError::Serialization(e.to_string()))?;
    use base64::Engine as _;
    let wrapped = EncryptedCallSignalJson {
        rune_sig_e2ee: 2,
        envelope_b64: base64::engine::general_purpose::STANDARD.encode(raw),
    };
    serde_json::to_string(&wrapped).map_err(|e| CoreError::Serialization(e.to_string()))
}

/// Opens and cryptographically verifies an E2EE `CallSignalPacket.signal_json`.
pub fn open_call_signal_json(
    recipient_device: &DeviceKeyPair,
    my_rune_id: &RuneId,
    claimed_sender: &RuneId,
    room_id: &str,
    wire_json: &str,
    revoked_devices: &[DeviceId],
) -> Result<String, CoreError> {
    let wrapped: EncryptedCallSignalJson =
        serde_json::from_str(wire_json).map_err(|e| CoreError::Serialization(e.to_string()))?;
    if wrapped.rune_sig_e2ee != 2 {
        return Err(CoreError::PermissionDenied(
            "unsupported E2EE call signal version".into(),
        ));
    }
    use base64::Engine as _;
    let raw = base64::engine::general_purpose::STANDARD
        .decode(&wrapped.envelope_b64)
        .map_err(|e| CoreError::Serialization(e.to_string()))?;
    let envelope: MultiDeviceSealedEnvelope =
        postcard::from_bytes(&raw).map_err(|e| CoreError::Serialization(e.to_string()))?;
    let signed = open_authenticated_multi_device(
        recipient_device,
        my_rune_id,
        claimed_sender,
        DOMAIN_CALL_SIGNAL_V2,
        room_id.as_bytes(),
        &envelope,
        revoked_devices,
    )?;
    String::from_utf8(signed.payload).map_err(|e| CoreError::Serialization(e.to_string()))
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
