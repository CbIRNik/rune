use rand::{RngCore, rngs::OsRng};
use rune_proto::{
    AccountTombstone, DeviceCertificate, DeviceId, DeviceRevocation, EncryptedProfileBackup,
    ExternalBlobRef, LegacySocialGraphV1, NodeAccessTicket, NodeId, ProfileVaultBlob, RuneId,
    SignatureBytes, SocialGraph, UserProfileCard,
};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use crate::{
    error::CoreError,
    keys::{DeviceKeyPair, IdentityKeyPair, VaultKey, verify_ed25519},
    lock::{KdfParams, aead_decrypt, aead_encrypt},
};

const AAD_BACKUP_V1: &[u8] = b"rune:v1:profile-backup";

/// Signs a new Device Rune certificate with the user's master `IdentityKey`.
pub fn sign_device_certificate(
    identity: &IdentityKeyPair,
    device: &DeviceKeyPair,
    label: impl Into<String>,
    issued_at: i64,
) -> Result<DeviceCertificate, CoreError> {
    let mut cert = DeviceCertificate {
        identity_pubkey: identity.rune_id(),
        device_pubkey: device.device_id(),
        device_x25519_pubkey: device.x25519_public(),
        label: label.into(),
        issued_at,
        signature: SignatureBytes([0u8; 64]),
    };
    let signing_bytes = cert.canonical_signing_bytes()?;
    cert.signature = identity.sign(&signing_bytes);
    Ok(cert)
}

pub fn verify_device_certificate(cert: &DeviceCertificate) -> Result<(), CoreError> {
    let signing_bytes = cert.canonical_signing_bytes()?;
    verify_ed25519(&cert.identity_pubkey.0, &signing_bytes, &cert.signature)
}

/// Signs a Device Rune revocation («Разбить руну»).
pub fn sign_device_revocation(
    identity: &IdentityKeyPair,
    device_pubkey: DeviceId,
    revoked_at: i64,
) -> Result<DeviceRevocation, CoreError> {
    let mut rev = DeviceRevocation {
        identity_pubkey: identity.rune_id(),
        device_pubkey,
        revoked_at,
        signature: SignatureBytes([0u8; 64]),
    };
    let signing_bytes = rev.canonical_signing_bytes()?;
    rev.signature = identity.sign(&signing_bytes);
    Ok(rev)
}

pub fn verify_device_revocation(rev: &DeviceRevocation) -> Result<(), CoreError> {
    let signing_bytes = rev.canonical_signing_bytes()?;
    verify_ed25519(&rev.identity_pubkey.0, &signing_bytes, &rev.signature)
}

/// Signs a permanent global account deletion tombstone (`AccountTombstone`).
pub fn sign_account_tombstone(
    identity: &IdentityKeyPair,
    deleted_at: i64,
) -> Result<AccountTombstone, CoreError> {
    let mut tombstone = AccountTombstone {
        identity_pubkey: identity.rune_id(),
        deleted_at,
        signature: SignatureBytes([0u8; 64]),
    };
    let signing_bytes = tombstone.canonical_signing_bytes()?;
    tombstone.signature = identity.sign(&signing_bytes);
    Ok(tombstone)
}

/// Verifies that an `AccountTombstone` was genuinely signed by the account's master `IdentityKey`.
pub fn verify_account_tombstone(tombstone: &AccountTombstone) -> Result<(), CoreError> {
    let signing_bytes = tombstone.canonical_signing_bytes()?;
    verify_ed25519(
        &tombstone.identity_pubkey.0,
        &signing_bytes,
        &tombstone.signature,
    )
}

/// Issues a signed access ticket for using a private `rune-node`.
pub fn sign_node_access_ticket(
    owner: &IdentityKeyPair,
    node_id: NodeId,
    issued_to: Option<RuneId>,
    expires_at: Option<i64>,
) -> Result<NodeAccessTicket, CoreError> {
    let mut nonce = [0u8; 16];
    OsRng.fill_bytes(&mut nonce);
    let mut ticket = NodeAccessTicket {
        node_id,
        issued_to,
        expires_at,
        nonce,
        issued_by: owner.rune_id(),
        signature: SignatureBytes([0u8; 64]),
    };
    let signing_bytes = ticket.canonical_signing_bytes()?;
    ticket.signature = owner.sign(&signing_bytes);
    Ok(ticket)
}

pub fn verify_node_access_ticket(
    ticket: &NodeAccessTicket,
    expected_node_id: &NodeId,
    allowed_owners: &[RuneId],
    requester: &RuneId,
    now: i64,
) -> Result<(), CoreError> {
    if &ticket.node_id != expected_node_id {
        return Err(CoreError::InvalidTicket("node_id mismatch".into()));
    }
    if !allowed_owners.contains(&ticket.issued_by) {
        return Err(CoreError::InvalidTicket("issuer is not a node owner".into()));
    }
    if let Some(target) = ticket.issued_to
        && target != *requester
    {
        return Err(CoreError::InvalidTicket("ticket issued to another user".into()));
    }
    if let Some(exp) = ticket.expires_at
        && now > exp
    {
        return Err(CoreError::InvalidTicket("ticket expired".into()));
    }
    let signing_bytes = ticket.canonical_signing_bytes()?;
    verify_ed25519(&ticket.issued_by.0, &signing_bytes, &ticket.signature)
}

fn vault_aad(owner: &RuneId, version: u64) -> Vec<u8> {
    let mut aad = Vec::with_capacity(48);
    aad.extend_from_slice(b"rune:v1:vault:");
    aad.extend_from_slice(owner.0.as_bytes());
    aad.extend_from_slice(&version.to_le_bytes());
    aad
}

/// Encrypts and signs the user's `SocialGraph` into a blind `ProfileVaultBlob` for `rune-node`.
pub fn encrypt_vault_blob(
    identity: &IdentityKeyPair,
    vault_key: &VaultKey,
    graph: &SocialGraph,
) -> Result<ProfileVaultBlob, CoreError> {
    let plaintext = Zeroizing::new(
        postcard::to_allocvec(graph).map_err(|e| CoreError::Serialization(e.to_string()))?,
    );
    let owner = identity.rune_id();
    let aad = vault_aad(&owner, graph.version);
    let (nonce, ciphertext) = aead_encrypt(vault_key.as_bytes(), &plaintext, &aad)?;

    let mut blob = ProfileVaultBlob {
        owner_pubkey: owner,
        version: graph.version,
        nonce,
        ciphertext,
        updated_at: graph.updated_at,
        signature: SignatureBytes([0u8; 64]),
    };
    let signing_bytes = blob.canonical_signing_bytes()?;
    blob.signature = identity.sign(&signing_bytes);
    Ok(blob)
}

/// Verifies signature and decrypts a `ProfileVaultBlob` using the seed-derived `VaultKey`.
pub fn decrypt_vault_blob(
    vault_key: &VaultKey,
    blob: &ProfileVaultBlob,
) -> Result<SocialGraph, CoreError> {
    let signing_bytes = blob.canonical_signing_bytes()?;
    verify_ed25519(&blob.owner_pubkey.0, &signing_bytes, &blob.signature)?;

    let aad = vault_aad(&blob.owner_pubkey, blob.version);
    let plaintext = Zeroizing::new(aead_decrypt(
        vault_key.as_bytes(),
        &blob.nonce,
        &blob.ciphertext,
        &aad,
    )?);
    SocialGraph::from_postcard_bytes(&plaintext)
        .map_err(|e| CoreError::Serialization(e.to_string()))
}

#[derive(Serialize, Deserialize)]
struct ProfileBackupPlain {
    social_graph: SocialGraph,
    mnemonic: Option<String>,
}

#[derive(Serialize, Deserialize)]
struct LegacyProfileBackupPlainV1 {
    social_graph: LegacySocialGraphV1,
    mnemonic: Option<String>,
}

/// Exports a portable password-encrypted `.rune-profile` backup file.
pub fn export_profile_backup(
    graph: &SocialGraph,
    mnemonic: Option<&str>,
    password: &str,
    kdf: KdfParams,
) -> Result<EncryptedProfileBackup, CoreError> {
    let plain = ProfileBackupPlain {
        social_graph: graph.clone(),
        mnemonic: mnemonic.map(ToOwned::to_owned),
    };
    let raw = Zeroizing::new(
        postcard::to_allocvec(&plain).map_err(|e| CoreError::Serialization(e.to_string()))?,
    );
    let mut salt = [0u8; 16];
    OsRng.fill_bytes(&mut salt);
    let key = kdf.derive_key(password, &salt)?;
    let (nonce, ciphertext) = aead_encrypt(&key, &raw, AAD_BACKUP_V1)?;
    Ok(EncryptedProfileBackup {
        format_version: 1,
        salt,
        nonce,
        includes_seed: mnemonic.is_some(),
        ciphertext,
    })
}

/// Imports a portable `.rune-profile` backup file.
pub fn import_profile_backup(
    backup: &EncryptedProfileBackup,
    password: &str,
    kdf: KdfParams,
) -> Result<(SocialGraph, Option<String>), CoreError> {
    if backup.format_version != 1 {
        return Err(CoreError::Serialization(format!(
            "unsupported backup version {}",
            backup.format_version
        )));
    }
    let key = kdf.derive_key(password, &backup.salt)?;
    let raw = Zeroizing::new(aead_decrypt(
        &key,
        &backup.nonce,
        &backup.ciphertext,
        AAD_BACKUP_V1,
    )?);
    match postcard::from_bytes::<ProfileBackupPlain>(&raw) {
        Ok(plain) => Ok((plain.social_graph, plain.mnemonic)),
        Err(v2_err) => {
            let legacy: LegacyProfileBackupPlainV1 = postcard::from_bytes(&raw)
                .map_err(|_| CoreError::Serialization(v2_err.to_string()))?;
            Ok((SocialGraph::from(legacy.social_graph), legacy.mnemonic))
        }
    }
}

/// Signs a versioned `UserProfileCard` (display name, bio, avatar, and active/revoked devices).
#[allow(clippy::too_many_arguments)]
pub fn sign_user_profile_card(
    identity: &IdentityKeyPair,
    version: u64,
    display_name: impl Into<String>,
    bio: impl Into<String>,
    avatar_ref: Option<ExternalBlobRef>,
    devices: Vec<DeviceCertificate>,
    revoked_devices: Vec<DeviceRevocation>,
    updated_at: i64,
) -> Result<UserProfileCard, CoreError> {
    let mut card = UserProfileCard {
        rune_id: identity.rune_id(),
        version,
        display_name: display_name.into(),
        bio: bio.into(),
        avatar_ref,
        devices,
        revoked_devices,
        updated_at,
        signature: SignatureBytes([0u8; 64]),
    };
    let signing_bytes = card.canonical_signing_bytes()?;
    card.signature = identity.sign(&signing_bytes);
    Ok(card)
}

/// Verifies a `UserProfileCard`'s master `IdentityKey` signature and every embedded device record.
pub fn verify_user_profile_card(card: &UserProfileCard) -> Result<(), CoreError> {
    if card.version == 0 {
        return Err(CoreError::GuildConfigInvalid(
            "UserProfileCard version must be >= 1".into(),
        ));
    }
    let signing_bytes = card.canonical_signing_bytes()?;
    verify_ed25519(&card.rune_id.0, &signing_bytes, &card.signature)?;

    for cert in &card.devices {
        if cert.identity_pubkey != card.rune_id {
            return Err(CoreError::PermissionDenied(
                "embedded DeviceCertificate belongs to another RuneId".into(),
            ));
        }
        verify_device_certificate(cert)?;
    }
    for rev in &card.revoked_devices {
        if rev.identity_pubkey != card.rune_id {
            return Err(CoreError::PermissionDenied(
                "embedded DeviceRevocation belongs to another RuneId".into(),
            ));
        }
        verify_device_revocation(rev)?;
    }
    Ok(())
}
