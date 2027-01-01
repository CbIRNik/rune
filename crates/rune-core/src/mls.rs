use openmls::prelude::{
    tls_codec::{Deserialize as TlsDeserialize, Serialize as TlsSerialize},
    *,
};
use openmls_basic_credential::SignatureKeyPair;
use openmls_rust_crypto::OpenMlsRustCrypto;
use rune_proto::{ChatPayload, DeviceCertificate, DeviceId, RuneId, SignatureBytes};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use crate::{
    error::CoreError,
    identity::verify_device_certificate,
    keys::{DeviceKeyPair, verify_ed25519},
};

/// Default Rune MLS ciphersuite (X25519 + ChaCha20Poly1305 + SHA256 + Ed25519).
pub const RUNE_MLS_CIPHERSUITE: Ciphersuite =
    Ciphersuite::MLS_128_DHKEMX25519_CHACHA20POLY1305_SHA256_Ed25519;

const DOMAIN_MLS_CREDENTIAL: &[u8] = b"rune:v2:mls-leaf-cred:";
const MLS_SIGNED_CRED_MAGIC: &[u8; 5] = b"RNMC2";

/// Identity payload embedded inside each MLS BasicCredential.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MlsMemberIdentity {
    pub rune_id: RuneId,
    pub device_id: DeviceId,
}

/// Cryptographically bound MLS credential proving that `mls_sig_pubkey` belongs to
/// `(device_cert.identity_pubkey, device_cert.device_pubkey)` via the chain:
/// `IdentityKey -> DeviceCertificate -> DeviceKeyPair -> mls_sig_pubkey`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MlsSignedCredential {
    pub device_cert: DeviceCertificate,
    pub mls_sig_pubkey: Vec<u8>,
    pub device_signature: SignatureBytes,
}

#[derive(Serialize)]
struct MlsCredentialBindingSignable<'a> {
    rune_id: RuneId,
    device_id: DeviceId,
    mls_sig_pubkey: &'a [u8],
}

fn canonical_mls_credential_binding(
    rune_id: RuneId,
    device_id: DeviceId,
    mls_sig_pubkey: &[u8],
) -> Result<Vec<u8>, CoreError> {
    let payload = postcard::to_allocvec(&MlsCredentialBindingSignable {
        rune_id,
        device_id,
        mls_sig_pubkey,
    })
    .map_err(|e| CoreError::Serialization(e.to_string()))?;
    let mut out = Vec::with_capacity(DOMAIN_MLS_CREDENTIAL.len() + payload.len());
    out.extend_from_slice(DOMAIN_MLS_CREDENTIAL);
    out.extend_from_slice(&payload);
    Ok(out)
}

fn encode_signed_credential(signed: &MlsSignedCredential) -> Result<Vec<u8>, CoreError> {
    let body = postcard::to_allocvec(signed).map_err(|e| CoreError::Serialization(e.to_string()))?;
    let mut out = Vec::with_capacity(MLS_SIGNED_CRED_MAGIC.len() + body.len());
    out.extend_from_slice(MLS_SIGNED_CRED_MAGIC);
    out.extend_from_slice(&body);
    Ok(out)
}

/// Verifies an MLS `BasicCredential` and binds it to `expected_sig_key` (the leaf's MLS signature key).
///
/// When `require_certified == true`, unsigned legacy `BasicCredential`s are strictly rejected.
pub fn verify_mls_credential(
    cred: &Credential,
    expected_sig_key: Option<&[u8]>,
    require_certified: bool,
) -> Result<MlsMemberIdentity, CoreError> {
    let basic = BasicCredential::try_from(cred.clone())
        .map_err(|e| CoreError::Mls(format!("expected BasicCredential: {e}")))?;
    let raw = basic.identity();

    if raw.len() > MLS_SIGNED_CRED_MAGIC.len() && &raw[..MLS_SIGNED_CRED_MAGIC.len()] == MLS_SIGNED_CRED_MAGIC {
        let signed: MlsSignedCredential = postcard::from_bytes(&raw[MLS_SIGNED_CRED_MAGIC.len()..])
            .map_err(|e| CoreError::Mls(format!("malformed signed MLS credential: {e}")))?;
        verify_device_certificate(&signed.device_cert)?;
        if let Some(sig_key) = expected_sig_key
            && signed.mls_sig_pubkey.as_slice() != sig_key
        {
            return Err(CoreError::PermissionDenied(
                "MLS leaf signature key does not match signed credential".into(),
            ));
        }
        let binding_bytes = canonical_mls_credential_binding(
            signed.device_cert.identity_pubkey,
            signed.device_cert.device_pubkey,
            &signed.mls_sig_pubkey,
        )?;
        verify_ed25519(
            &signed.device_cert.device_pubkey.0,
            &binding_bytes,
            &signed.device_signature,
        )?;
        return Ok(MlsMemberIdentity {
            rune_id: signed.device_cert.identity_pubkey,
            device_id: signed.device_cert.device_pubkey,
        });
    }

    if require_certified {
        return Err(CoreError::PermissionDenied(
            "unsigned MLS BasicCredential rejected".into(),
        ));
    }

    postcard::from_bytes(raw).map_err(|e| CoreError::Serialization(e.to_string()))
}

/// Validates a serialized MLS `KeyPackage` (wire format, OpenMLS cryptographic validation,
/// signed Rune credential chain, and optional expected owner `RuneId`).
///
/// Used on BOTH `rune-node` (at KeyPackage upload time) and clients (before `add_members`).
pub fn validate_key_package_bytes(
    raw: &[u8],
    expected_rune_id: Option<&RuneId>,
    require_certified: bool,
) -> Result<MlsMemberIdentity, CoreError> {
    let provider = OpenMlsRustCrypto::default();
    let kp_in = KeyPackageIn::tls_deserialize_exact(raw)
        .map_err(|e| CoreError::Mls(format!("invalid key package bytes: {e}")))?;
    let kp = kp_in
        .validate(provider.crypto(), ProtocolVersion::Mls10)
        .map_err(|e| CoreError::Mls(format!("key package validation failed: {e}")))?;

    let leaf = kp.leaf_node();
    let sig_key = leaf.signature_key().as_slice();
    let identity = verify_mls_credential(leaf.credential(), Some(sig_key), require_certified)?;
    if let Some(expected) = expected_rune_id
        && &identity.rune_id != expected
    {
        return Err(CoreError::PermissionDenied(
            "KeyPackage credential rune_id does not match expected member".into(),
        ));
    }
    Ok(identity)
}

/// Extracts and verifies the `DeviceCertificate.device_x25519_pubkey` embedded inside a certified
/// MLS `KeyPackage`, guaranteeing callers always have an authenticated X25519 key to seal `Welcome`s
/// even before any `UserProfileCard` or friend handshake has occurred.
pub fn extract_certified_key_package_x25519(
    raw: &[u8],
    expected_rune_id: &RuneId,
) -> Result<rune_proto::X25519PublicKeyBytes, CoreError> {
    let provider = OpenMlsRustCrypto::default();
    let kp_in = KeyPackageIn::tls_deserialize_exact(raw)
        .map_err(|e| CoreError::Mls(format!("invalid key package bytes: {e}")))?;
    let kp = kp_in
        .validate(provider.crypto(), ProtocolVersion::Mls10)
        .map_err(|e| CoreError::Mls(format!("key package validation failed: {e}")))?;
    let leaf = kp.leaf_node();
    let basic = BasicCredential::try_from(leaf.credential().clone())
        .map_err(|e| CoreError::Mls(format!("expected BasicCredential: {e}")))?;
    let bytes = basic.identity();
    if bytes.len() <= MLS_SIGNED_CRED_MAGIC.len()
        || &bytes[..MLS_SIGNED_CRED_MAGIC.len()] != MLS_SIGNED_CRED_MAGIC
    {
        return Err(CoreError::PermissionDenied(
            "KeyPackage does not carry a certified DeviceCertificate".into(),
        ));
    }
    let signed: MlsSignedCredential = postcard::from_bytes(&bytes[MLS_SIGNED_CRED_MAGIC.len()..])
        .map_err(|e| CoreError::Mls(format!("malformed signed MLS credential: {e}")))?;
    let id = verify_mls_credential(
        leaf.credential(),
        Some(leaf.signature_key().as_slice()),
        true,
    )?;
    if &id.rune_id != expected_rune_id {
        return Err(CoreError::PermissionDenied(
            "KeyPackage credential rune_id mismatch".into(),
        ));
    }
    Ok(signed.device_cert.device_x25519_pubkey)
}

/// Validates that serialized MLS `GroupInfo` bytes decode as a well-formed RFC 9420 `GroupInfo`
/// matching `expected_group_id` and `expected_epoch`, preventing garbage payload DoS on `PUT /group-info`.
pub fn validate_group_info_bytes(
    raw: &[u8],
    expected_group_id: &[u8],
    expected_epoch: u64,
) -> Result<(), CoreError> {
    let msg_in = MlsMessageIn::tls_deserialize_exact(raw)
        .map_err(|e| CoreError::Mls(format!("invalid MLS GroupInfo wire bytes: {e}")))?;
    let verifiable_gi = match msg_in.extract() {
        MlsMessageBodyIn::GroupInfo(gi) => gi,
        _ => return Err(CoreError::Mls("expected MLS GroupInfo message".into())),
    };
    if verifiable_gi.group_id().as_slice() != expected_group_id {
        return Err(CoreError::PermissionDenied(
            "MLS GroupInfo group_id does not match guild_id".into(),
        ));
    }
    if verifiable_gi.epoch().as_u64() != expected_epoch {
        return Err(CoreError::PermissionDenied(
            "MLS GroupInfo epoch does not match claimed epoch".into(),
        ));
    }
    Ok(())
}

/// Output produced when staging or merging an MLS member-addition commit.
#[derive(Clone, Debug)]
pub struct MlsCommitBundle {
    /// Broadcast commit message for existing group members (sent via Delivery Service).
    pub commit_bytes: Vec<u8>,
    /// Welcome message delivered to newly added members.
    pub welcome_bytes: Vec<u8>,
    /// Updated `GroupInfo` (present when `use_ratchet_tree_extension` is enabled).
    pub group_info_bytes: Option<Vec<u8>>,
}

/// Inspected summary of a `StagedCommit` passed to authorization policies BEFORE merging.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StagedCommitSummary {
    /// Verified identity of the commit sender (`None` only if external commit without prior leaf).
    pub sender: Option<MlsMemberIdentity>,
    /// Whether this commit was created via RFC 9420 `ExternalInit` (join by GroupInfo).
    pub is_external_commit: bool,
    /// Newly added leaves (each already cryptographically verified against its `signature_key`).
    pub added_members: Vec<MlsMemberIdentity>,
    /// Leaves removed by this commit (resolved from the pre-commit ratchet tree).
    pub removed_members: Vec<MlsMemberIdentity>,
    /// Whether this commit contains a `GroupContextExtensions` or `ReInit` proposal.
    pub has_reinit_or_extensions: bool,
}

/// Decrypted / processed result of an incoming MLS wire message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProcessedMlsEvent {
    Application {
        sender: MlsMemberIdentity,
        payload: Box<ChatPayload>,
    },
    CommitMerged {
        new_epoch: u64,
    },
    ProposalQueued,
    OwnMessageEchoed,
}

/// Per-device OpenMLS client owning its cryptographic provider, storage, and MLS signature keypair.
pub struct MlsClient {
    provider: OpenMlsRustCrypto,
    signer: SignatureKeyPair,
    credential_with_key: CredentialWithKey,
    identity: MlsMemberIdentity,
    certified: bool,
}

/// Legacy v1 snapshot format (kept for seamless migration of existing local SQLite databases).
#[derive(Serialize, Deserialize)]
struct LegacyMlsClientSnapshotV1 {
    identity: MlsMemberIdentity,
    signature_public_key: Vec<u8>,
    storage_entries: Vec<(Vec<u8>, Vec<u8>)>,
}

/// Serializable v2 snapshot of `MlsClient` state (for DEK-encrypted persistence in `rune-daemon` SQLite).
#[derive(Serialize, Deserialize)]
struct MlsClientSnapshotV2 {
    magic: [u8; 4],
    identity: MlsMemberIdentity,
    signature_public_key: Vec<u8>,
    credential_bytes: Vec<u8>,
    certified: bool,
    storage_entries: Vec<(Vec<u8>, Vec<u8>)>,
}

const SNAPSHOT_V2_MAGIC: [u8; 4] = *b"MLS2";

impl MlsClient {
    /// Creates an MLS client with an unsigned legacy credential (retained for unit tests).
    /// Production daemons MUST use [`Self::new_certified`].
    pub fn new(rune_id: RuneId, device_id: DeviceId) -> Result<Self, CoreError> {
        let provider = OpenMlsRustCrypto::default();
        let identity = MlsMemberIdentity { rune_id, device_id };
        let identity_bytes = postcard::to_allocvec(&identity)
            .map_err(|e| CoreError::Serialization(e.to_string()))?;

        let credential = BasicCredential::new(identity_bytes);
        let signer = SignatureKeyPair::new(RUNE_MLS_CIPHERSUITE.signature_algorithm())
            .map_err(|e| CoreError::Mls(format!("failed to create MLS signature keypair: {e}")))?;
        signer
            .store(provider.storage())
            .map_err(|e| CoreError::Mls(format!("failed to store MLS signature keypair: {e}")))?;

        let credential_with_key = CredentialWithKey {
            credential: credential.into(),
            signature_key: signer.public().into(),
        };

        Ok(Self {
            provider,
            signer,
            credential_with_key,
            identity,
            certified: false,
        })
    }

    /// Creates a cryptographically certified MLS client whose `BasicCredential` binds
    /// the ephemeral MLS Ed25519 leaf key to `(device, device_cert)` via `IdentityKey -> DeviceCert -> DeviceKey`.
    pub fn new_certified(
        device: &DeviceKeyPair,
        device_cert: DeviceCertificate,
    ) -> Result<Self, CoreError> {
        verify_device_certificate(&device_cert)?;
        if device_cert.device_pubkey != device.device_id() {
            return Err(CoreError::PermissionDenied(
                "DeviceCertificate does not match DeviceKeyPair".into(),
            ));
        }

        let provider = OpenMlsRustCrypto::default();
        let signer = SignatureKeyPair::new(RUNE_MLS_CIPHERSUITE.signature_algorithm())
            .map_err(|e| CoreError::Mls(format!("failed to create MLS signature keypair: {e}")))?;
        signer
            .store(provider.storage())
            .map_err(|e| CoreError::Mls(format!("failed to store MLS signature keypair: {e}")))?;

        let identity = MlsMemberIdentity {
            rune_id: device_cert.identity_pubkey,
            device_id: device_cert.device_pubkey,
        };
        let binding_bytes = canonical_mls_credential_binding(
            identity.rune_id,
            identity.device_id,
            signer.public(),
        )?;
        let device_signature = device.sign(&binding_bytes);
        let signed = MlsSignedCredential {
            device_cert,
            mls_sig_pubkey: signer.public().to_vec(),
            device_signature,
        };
        let credential_bytes = encode_signed_credential(&signed)?;
        let credential = BasicCredential::new(credential_bytes);
        let credential_with_key = CredentialWithKey {
            credential: credential.into(),
            signature_key: signer.public().into(),
        };

        Ok(Self {
            provider,
            signer,
            credential_with_key,
            identity,
            certified: true,
        })
    }

    /// Upgrades a legacy restored `MlsClient` in-place to use a cryptographically signed credential
    /// for all newly generated KeyPackages and new groups while preserving existing OpenMLS storage.
    pub fn ensure_certified(
        &mut self,
        device: &DeviceKeyPair,
        device_cert: DeviceCertificate,
    ) -> Result<(), CoreError> {
        if self.certified {
            return Ok(());
        }
        verify_device_certificate(&device_cert)?;
        if device_cert.identity_pubkey != self.identity.rune_id
            || device_cert.device_pubkey != self.identity.device_id
            || device_cert.device_pubkey != device.device_id()
        {
            return Err(CoreError::PermissionDenied(
                "DeviceCertificate does not match MlsClient identity".into(),
            ));
        }
        let binding_bytes = canonical_mls_credential_binding(
            self.identity.rune_id,
            self.identity.device_id,
            self.signer.public(),
        )?;
        let device_signature = device.sign(&binding_bytes);
        let signed = MlsSignedCredential {
            device_cert,
            mls_sig_pubkey: self.signer.public().to_vec(),
            device_signature,
        };
        let credential_bytes = encode_signed_credential(&signed)?;
        self.credential_with_key = CredentialWithKey {
            credential: BasicCredential::new(credential_bytes).into(),
            signature_key: self.signer.public().into(),
        };
        self.certified = true;
        Ok(())
    }

    pub fn is_certified(&self) -> bool {
        self.certified
    }

    /// Exports the entire OpenMLS key store + leaf identity so `rune-daemon` can persist it
    /// encrypted under the local device DEK and survive restarts/locks without losing MLS groups.
    pub fn export_snapshot(&self) -> Result<Zeroizing<Vec<u8>>, CoreError> {
        let storage_entries: Vec<(Vec<u8>, Vec<u8>)> = {
            let guard = self
                .provider
                .storage()
                .values
                .read()
                .map_err(|_| CoreError::Mls("MLS storage lock poisoned".into()))?;
            guard.iter().map(|(k, v)| (k.clone(), v.clone())).collect()
        };
        let basic = BasicCredential::try_from(self.credential_with_key.credential.clone())
            .map_err(|e| CoreError::Mls(format!("expected BasicCredential: {e}")))?;
        let snapshot = MlsClientSnapshotV2 {
            magic: SNAPSHOT_V2_MAGIC,
            identity: self.identity.clone(),
            signature_public_key: self.signer.public().to_vec(),
            credential_bytes: basic.identity().to_vec(),
            certified: self.certified,
            storage_entries,
        };
        let raw = postcard::to_allocvec(&snapshot)
            .map_err(|e| CoreError::Serialization(e.to_string()))?;
        Ok(Zeroizing::new(raw))
    }

    /// Restores an `MlsClient` (leaf signer, unused KeyPackages, and all group states) from a snapshot.
    pub fn import_snapshot(raw: &[u8]) -> Result<Self, CoreError> {
        if raw.len() >= SNAPSHOT_V2_MAGIC.len() && raw[..SNAPSHOT_V2_MAGIC.len()] == SNAPSHOT_V2_MAGIC
            && let Ok(snapshot) = postcard::from_bytes::<MlsClientSnapshotV2>(raw)
            && snapshot.magic == SNAPSHOT_V2_MAGIC
        {
            let provider = OpenMlsRustCrypto::default();
            {
                let mut guard = provider
                    .storage()
                    .values
                    .write()
                    .map_err(|_| CoreError::Mls("MLS storage lock poisoned".into()))?;
                for (k, v) in snapshot.storage_entries {
                    guard.insert(k, v);
                }
            }
            let signer = SignatureKeyPair::read(
                provider.storage(),
                &snapshot.signature_public_key,
                RUNE_MLS_CIPHERSUITE.signature_algorithm(),
            )
            .ok_or_else(|| CoreError::Mls("MLS signature keypair missing from snapshot".into()))?;
            let credential = BasicCredential::new(snapshot.credential_bytes);
            let credential_with_key = CredentialWithKey {
                credential: credential.into(),
                signature_key: signer.public().into(),
            };
            return Ok(Self {
                provider,
                signer,
                credential_with_key,
                identity: snapshot.identity,
                certified: snapshot.certified,
            });
        }

        // Legacy v1 snapshot migration path.
        let snapshot: LegacyMlsClientSnapshotV1 =
            postcard::from_bytes(raw).map_err(|e| CoreError::Serialization(e.to_string()))?;
        let provider = OpenMlsRustCrypto::default();
        {
            let mut guard = provider
                .storage()
                .values
                .write()
                .map_err(|_| CoreError::Mls("MLS storage lock poisoned".into()))?;
            for (k, v) in snapshot.storage_entries {
                guard.insert(k, v);
            }
        }
        let signer = SignatureKeyPair::read(
            provider.storage(),
            &snapshot.signature_public_key,
            RUNE_MLS_CIPHERSUITE.signature_algorithm(),
        )
        .ok_or_else(|| CoreError::Mls("MLS signature keypair missing from snapshot".into()))?;

        let identity_bytes = postcard::to_allocvec(&snapshot.identity)
            .map_err(|e| CoreError::Serialization(e.to_string()))?;
        let credential = BasicCredential::new(identity_bytes);
        let credential_with_key = CredentialWithKey {
            credential: credential.into(),
            signature_key: signer.public().into(),
        };

        Ok(Self {
            provider,
            signer,
            credential_with_key,
            identity: snapshot.identity,
            certified: false,
        })
    }

    /// Loads an existing persisted `MlsGroup` from the restored OpenMLS storage.
    pub fn load_group(&self, group_id_bytes: &[u8]) -> Result<Option<MlsGroup>, CoreError> {
        MlsGroup::load(self.provider.storage(), &GroupId::from_slice(group_id_bytes))
            .map_err(|e| CoreError::Mls(format!("load_group failed: {e}")))
    }

    /// Permanently deletes an `MlsGroup` from OpenMLS storage (used on group leave / kick so
    /// the stale MLS state cannot resurrect across restarts).
    pub fn delete_group(&self, group: &mut MlsGroup) -> Result<(), CoreError> {
        group
            .delete(self.provider.storage())
            .map_err(|e| CoreError::Mls(format!("delete_group failed: {e}")))
    }

    /// Returns whether any leaf in `group` belongs to `target_rune_id`.
    pub fn has_member_rune_id(&self, group: &MlsGroup, target_rune_id: &RuneId) -> bool {
        group.members().any(|m| {
            extract_member_identity(&m.credential)
                .map(|id| &id.rune_id == target_rune_id)
                .unwrap_or(false)
        })
    }

    /// Returns whether a specific `(rune_id, device_id)` leaf exists in `group`.
    pub fn has_member_device(
        &self,
        group: &MlsGroup,
        target_rune_id: &RuneId,
        target_device_id: &DeviceId,
    ) -> bool {
        group.members().any(|m| {
            extract_member_identity(&m.credential)
                .map(|id| &id.rune_id == target_rune_id && &id.device_id == target_device_id)
                .unwrap_or(false)
        })
    }

    /// Returns whether `target_device_id` is the deterministic primary leaf (lexicographically
    /// smallest `DeviceId`) for `target_rune_id` in `group`. Used so a multi-device group owner
    /// never emits concurrent duplicate MLS cleanup commits from two online devices at once.
    pub fn is_primary_device_in_group(
        &self,
        group: &MlsGroup,
        target_rune_id: &RuneId,
        target_device_id: &DeviceId,
    ) -> bool {
        group
            .members()
            .filter_map(|m| {
                let id = extract_member_identity(&m.credential).ok()?;
                (&id.rune_id == target_rune_id).then_some(id.device_id)
            })
            .min()
            .is_some_and(|min_dev| &min_dev == target_device_id)
    }

    pub fn identity(&self) -> &MlsMemberIdentity {
        &self.identity
    }

    /// Generates a serialized `KeyPackage` so another peer/admin can add this device to an MLS group.
    pub fn generate_key_package(&self) -> Result<Vec<u8>, CoreError> {
        let bundle = KeyPackage::builder()
            .build(
                RUNE_MLS_CIPHERSUITE,
                &self.provider,
                &self.signer,
                self.credential_with_key.clone(),
            )
            .map_err(|e| CoreError::Mls(format!("key package build failed: {e}")))?;

        bundle
            .key_package()
            .tls_serialize_detached()
            .map_err(|e| CoreError::Mls(format!("key package serialize failed: {e}")))
    }

    /// Creates a brand new MLS group (used for a guild, private channel, or synced DM).
    pub fn create_group(&self, group_id_bytes: &[u8]) -> Result<MlsGroup, CoreError> {
        let config = MlsGroupCreateConfig::builder()
            .ciphersuite(RUNE_MLS_CIPHERSUITE)
            .use_ratchet_tree_extension(true)
            .build();

        MlsGroup::new_with_group_id(
            &self.provider,
            &self.signer,
            &config,
            GroupId::from_slice(group_id_bytes),
            self.credential_with_key.clone(),
        )
        .map_err(|e| CoreError::Mls(format!("create_group failed: {e}")))
    }

    /// Stages adding new members WITHOUT merging the pending commit yet!
    ///
    /// Callers MUST submit `bundle.commit_bytes` to the Delivery Service first, and ONLY on
    /// server acceptance call [`Self::merge_pending_commit`]. On failure, call
    /// [`Self::clear_pending_commit`] so local RAM/SQLite never forks away from the node epoch.
    pub fn stage_add_members_checked(
        &self,
        group: &mut MlsGroup,
        key_packages_with_expected: &[(Vec<u8>, Option<RuneId>)],
        require_certified: bool,
    ) -> Result<MlsCommitBundle, CoreError> {
        let mut key_packages = Vec::with_capacity(key_packages_with_expected.len());
        for (raw, expected_rune_id) in key_packages_with_expected {
            let kp_in = KeyPackageIn::tls_deserialize_exact(raw)
                .map_err(|e| CoreError::Mls(format!("invalid key package bytes: {e}")))?;
            let kp = kp_in
                .validate(self.provider.crypto(), ProtocolVersion::Mls10)
                .map_err(|e| CoreError::Mls(format!("key package validation failed: {e}")))?;
            let leaf = kp.leaf_node();
            let member_id = verify_mls_credential(
                leaf.credential(),
                Some(leaf.signature_key().as_slice()),
                require_certified,
            )?;
            if let Some(expected) = expected_rune_id
                && &member_id.rune_id != expected
            {
                return Err(CoreError::PermissionDenied(
                    "KeyPackage credential rune_id does not match invited member".into(),
                ));
            }
            key_packages.push(kp);
        }

        let (commit_out, welcome_out, group_info_opt) = group
            .add_members(&self.provider, &self.signer, &key_packages)
            .map_err(|e| CoreError::Mls(format!("add_members failed: {e}")))?;

        let commit_bytes = commit_out
            .tls_serialize_detached()
            .map_err(|e| CoreError::Mls(format!("commit serialize failed: {e}")))?;
        let welcome_bytes = welcome_out
            .tls_serialize_detached()
            .map_err(|e| CoreError::Mls(format!("welcome serialize failed: {e}")))?;
        let group_info_bytes = match group_info_opt {
            Some(gi) => Some(
                gi.tls_serialize_detached()
                    .map_err(|e| CoreError::Mls(format!("group_info serialize failed: {e}")))?,
            ),
            None => None,
        };

        Ok(MlsCommitBundle {
            commit_bytes,
            welcome_bytes,
            group_info_bytes,
        })
    }

    /// Merges a previously staged local pending commit into `group`.
    pub fn merge_pending_commit(&self, group: &mut MlsGroup) -> Result<u64, CoreError> {
        group
            .merge_pending_commit(&self.provider)
            .map_err(|e| CoreError::Mls(format!("merge_pending_commit failed: {e}")))?;
        Ok(group.epoch().as_u64())
    }

    /// Discards a staged local pending commit after a network failure or epoch conflict,
    /// keeping the group cleanly at its pre-commit epoch.
    pub fn clear_pending_commit(&self, group: &mut MlsGroup) -> Result<(), CoreError> {
        group
            .clear_pending_commit(self.provider.storage())
            .map_err(|e| CoreError::Mls(format!("clear_pending_commit failed: {e}")))
    }

    /// Adds new members by their serialized `KeyPackage`s and immediately merges the pending commit.
    pub fn add_members(
        &self,
        group: &mut MlsGroup,
        key_package_bytes: &[Vec<u8>],
    ) -> Result<MlsCommitBundle, CoreError> {
        let items: Vec<(Vec<u8>, Option<RuneId>)> = key_package_bytes
            .iter()
            .cloned()
            .map(|b| (b, None))
            .collect();
        let bundle = self.stage_add_members_checked(group, &items, self.certified)?;
        self.merge_pending_commit(group)?;
        Ok(bundle)
    }

    /// Joins an existing MLS group from a serialized `Welcome` message, validating every
    /// member leaf credential in the group ratchet tree.
    pub fn join_from_welcome(&self, welcome_bytes: &[u8]) -> Result<MlsGroup, CoreError> {
        self.join_from_welcome_checked(welcome_bytes, self.certified)
    }

    pub fn join_from_welcome_checked(
        &self,
        welcome_bytes: &[u8],
        require_certified: bool,
    ) -> Result<MlsGroup, CoreError> {
        let msg_in = MlsMessageIn::tls_deserialize_exact(welcome_bytes)
            .map_err(|e| CoreError::Mls(format!("welcome deserialize failed: {e}")))?;

        let welcome = match msg_in.extract() {
            MlsMessageBodyIn::Welcome(w) => w,
            _ => return Err(CoreError::Mls("expected MLS Welcome message".into())),
        };

        let join_config = MlsGroupJoinConfig::builder()
            .use_ratchet_tree_extension(true)
            .build();

        let staged = StagedWelcome::new_from_welcome(&self.provider, &join_config, welcome, None)
            .map_err(|e| CoreError::Mls(format!("staged welcome failed: {e}")))?;

        let mut group = staged
            .into_group(&self.provider)
            .map_err(|e| CoreError::Mls(format!("welcome into_group failed: {e}")))?;

        if let Err(err) = verify_group_members_credentials(&group, require_certified) {
            let _ = group.delete(self.provider.storage());
            return Err(err);
        }
        Ok(group)
    }

    /// Exports a `VerifiableGroupInfo` (with ratchet tree) for `JoinPolicy::Public` External Commits.
    pub fn export_group_info(&self, group: &MlsGroup) -> Result<Vec<u8>, CoreError> {
        let gi = group
            .export_group_info(self.provider.crypto(), &self.signer, true)
            .map_err(|e| CoreError::Mls(format!("export_group_info failed: {e}")))?;
        gi.tls_serialize_detached()
            .map_err(|e| CoreError::Mls(format!("group_info serialize failed: {e}")))
    }

    /// Stages joining a `JoinPolicy::Public` group via RFC 9420 External Commit WITHOUT merging
    /// the pending commit until the Delivery Service accepts it.
    ///
    /// Cryptographically validates the GroupInfo signer credential and all existing group members!
    pub fn stage_join_by_external_commit(
        &self,
        group_info_bytes: &[u8],
        require_certified: bool,
    ) -> Result<(MlsGroup, Vec<u8>), CoreError> {
        let msg_in = MlsMessageIn::tls_deserialize_exact(group_info_bytes)
            .map_err(|e| CoreError::Mls(format!("group_info deserialize failed: {e}")))?;
        let verifiable_gi = match msg_in.extract() {
            MlsMessageBodyIn::GroupInfo(gi) => gi,
            _ => return Err(CoreError::Mls("expected MLS GroupInfo message".into())),
        };

        let (mut group, commit_bundle) = MlsGroup::external_commit_builder()
            .with_config(
                MlsGroupJoinConfig::builder()
                    .use_ratchet_tree_extension(true)
                    .build(),
            )
            .build_group(
                &self.provider,
                verifiable_gi,
                self.credential_with_key.clone(),
            )
            .map_err(|e| CoreError::Mls(format!("external commit build_group failed: {e}")))?
            .load_psks(self.provider.storage())
            .map_err(|e| CoreError::Mls(format!("external commit load_psks failed: {e}")))?
            .build(
                self.provider.rand(),
                self.provider.crypto(),
                &self.signer,
                |queued| match queued.proposal() {
                    Proposal::ExternalInit(_) => true,
                    Proposal::Add(add) => {
                        let leaf = add.key_package().leaf_node();
                        verify_mls_credential(
                            leaf.credential(),
                            Some(leaf.signature_key().as_slice()),
                            require_certified,
                        )
                        .is_ok()
                    }
                    Proposal::Update(upd) => {
                        let leaf = upd.leaf_node();
                        verify_mls_credential(
                            leaf.credential(),
                            Some(leaf.signature_key().as_slice()),
                            require_certified,
                        )
                        .is_ok()
                    }
                    // Reject arbitrary removes / reinit / extensions inside external join proposals.
                    _ => false,
                },
            )
            .map_err(|e| CoreError::Mls(format!("external commit build failed: {e}")))?
            .finalize(&self.provider)
            .map_err(|e| CoreError::Mls(format!("external commit finalize failed: {e}")))?;

        if let Err(err) = verify_group_members_credentials(&group, require_certified) {
            let _ = group.delete(self.provider.storage());
            return Err(err);
        }

        let commit_bytes = commit_bundle
            .into_commit()
            .tls_serialize_detached()
            .map_err(|e| CoreError::Mls(format!("external commit serialize failed: {e}")))?;
        Ok((group, commit_bytes))
    }

    /// Joins a `JoinPolicy::Public` group via RFC 9420 External Commit (even while admins are offline).
    /// Returns `(joined_group, external_commit_bytes_to_broadcast)`.
    pub fn join_by_external_commit(
        &self,
        group_info_bytes: &[u8],
    ) -> Result<(MlsGroup, Vec<u8>), CoreError> {
        let (mut group, commit_bytes) =
            self.stage_join_by_external_commit(group_info_bytes, self.certified)?;
        self.merge_pending_commit(&mut group)?;
        Ok((group, commit_bytes))
    }

    /// Stages removing all devices belonging to `target_rune_id` WITHOUT merging yet.
    /// Callers MUST submit the returned commit to the Delivery Service before calling
    /// [`Self::merge_pending_commit`].
    pub fn stage_remove_member_by_rune_id(
        &self,
        group: &mut MlsGroup,
        target_rune_id: &RuneId,
    ) -> Result<Vec<u8>, CoreError> {
        let leaves: Vec<LeafNodeIndex> = group
            .members()
            .filter_map(|m| {
                let id = extract_member_identity(&m.credential).ok()?;
                if &id.rune_id == target_rune_id {
                    Some(m.index)
                } else {
                    None
                }
            })
            .collect();

        if leaves.is_empty() {
            return Err(CoreError::Mls("target rune_id not found in MLS group".into()));
        }

        let (commit_out, _welcome_opt, _gi_opt) = group
            .remove_members(&self.provider, &self.signer, &leaves)
            .map_err(|e| CoreError::Mls(format!("remove_members failed: {e}")))?;

        commit_out
            .tls_serialize_detached()
            .map_err(|e| CoreError::Mls(format!("remove commit serialize failed: {e}")))
    }

    /// Removes all devices belonging to `target_rune_id` (ban/kick) and immediately merges.
    pub fn remove_member_by_rune_id(
        &self,
        group: &mut MlsGroup,
        target_rune_id: &RuneId,
    ) -> Result<Vec<u8>, CoreError> {
        let commit_bytes = self.stage_remove_member_by_rune_id(group, target_rune_id)?;
        self.merge_pending_commit(group)?;
        Ok(commit_bytes)
    }

    /// Stages removing a single revoked device leaf (`target_device_id`) without merging yet.
    pub fn stage_remove_device(
        &self,
        group: &mut MlsGroup,
        target_device_id: &DeviceId,
    ) -> Result<Vec<u8>, CoreError> {
        let leaves: Vec<LeafNodeIndex> = group
            .members()
            .filter_map(|m| {
                let id = extract_member_identity(&m.credential).ok()?;
                if &id.device_id == target_device_id {
                    Some(m.index)
                } else {
                    None
                }
            })
            .collect();

        if leaves.is_empty() {
            return Err(CoreError::Mls("target device_id not found in MLS group".into()));
        }

        let (commit_out, _welcome_opt, _gi_opt) = group
            .remove_members(&self.provider, &self.signer, &leaves)
            .map_err(|e| CoreError::Mls(format!("remove_members failed: {e}")))?;

        commit_out
            .tls_serialize_detached()
            .map_err(|e| CoreError::Mls(format!("remove device commit serialize failed: {e}")))
    }

    /// Encrypts a `ChatPayload` into an MLS PrivateMessage for the group's current epoch.
    pub fn encrypt_payload(
        &self,
        group: &mut MlsGroup,
        payload: &ChatPayload,
    ) -> Result<Vec<u8>, CoreError> {
        let plaintext =
            postcard::to_allocvec(payload).map_err(|e| CoreError::Serialization(e.to_string()))?;
        let msg_out = group
            .create_message(&self.provider, &self.signer, &plaintext)
            .map_err(|e| CoreError::Mls(format!("create_message failed: {e}")))?;
        msg_out
            .tls_serialize_detached()
            .map_err(|e| CoreError::Mls(format!("message serialize failed: {e}")))
    }

    /// Processes an incoming MLS message without an external RBAC commit policy
    /// (still strictly validates signed credentials when `self.certified == true`).
    pub fn process_incoming(
        &self,
        group: &mut MlsGroup,
        raw_bytes: &[u8],
    ) -> Result<ProcessedMlsEvent, CoreError> {
        self.process_incoming_with_policy(group, raw_bytes, self.certified, |_| Ok(()))
    }

    /// Processes an incoming MLS message with strict credential verification AND
    /// pre-merge `StagedCommit` inspection via `commit_policy`.
    ///
    /// If `commit_policy` rejects the commit (e.g. an unauthorized member trying to kick admins
    /// or ExternalCommit in a private guild), the commit is NEVER merged into `group`!
    pub fn process_incoming_with_policy<F>(
        &self,
        group: &mut MlsGroup,
        raw_bytes: &[u8],
        require_certified: bool,
        commit_policy: F,
    ) -> Result<ProcessedMlsEvent, CoreError>
    where
        F: FnOnce(&StagedCommitSummary) -> Result<(), CoreError>,
    {
        let msg_in = MlsMessageIn::tls_deserialize_exact(raw_bytes)
            .map_err(|e| CoreError::Mls(format!("incoming message deserialize failed: {e}")))?;

        let protocol_msg: ProtocolMessage = msg_in
            .try_into_protocol_message()
            .map_err(|e| CoreError::Mls(format!("expected protocol message: {e}")))?;

        let processed = group
            .process_message(&self.provider, protocol_msg)
            .map_err(|e| CoreError::Mls(format!("process_message failed: {e}")))?;

        let sender_cred = processed.credential().clone();
        // Resolve the sender leaf's signature key from the current ratchet tree if present
        // so we verify binding to the exact leaf key that signed this message.
        let is_external_commit_sender = matches!(processed.sender(), Sender::NewMemberCommit);
        let sender_sig_key: Option<Vec<u8>> = match processed.sender() {
            Sender::Member(leaf_idx) => group
                .members()
                .find(|m| m.index == *leaf_idx)
                .map(|m| m.signature_key),
            Sender::NewMemberCommit => None,
            Sender::External(_) | Sender::NewMemberProposal => None,
        };

        match processed.into_content() {
            ProcessedMessageContent::ApplicationMessage(app_msg) => {
                let sender = verify_mls_credential(
                    &sender_cred,
                    sender_sig_key.as_deref(),
                    require_certified,
                )?;
                let payload: ChatPayload = postcard::from_bytes(&app_msg.into_bytes())
                    .map_err(|e| CoreError::Serialization(e.to_string()))?;
                Ok(ProcessedMlsEvent::Application {
                    sender,
                    payload: Box::new(payload),
                })
            }
            ProcessedMessageContent::StagedCommitMessage(staged_commit) => {
                let summary = inspect_staged_commit(
                    group,
                    &staged_commit,
                    &sender_cred,
                    sender_sig_key.as_deref(),
                    is_external_commit_sender,
                    require_certified,
                )?;
                // Enforce caller's GuildConfig / GroupConfig RBAC policy BEFORE merging!
                commit_policy(&summary)?;
                group
                    .merge_staged_commit(&self.provider, *staged_commit)
                    .map_err(|e| CoreError::Mls(format!("merge_staged_commit failed: {e}")))?;
                Ok(ProcessedMlsEvent::CommitMerged {
                    new_epoch: group.epoch().as_u64(),
                })
            }
            ProcessedMessageContent::ProposalMessage(proposal) => {
                let sender_id = verify_mls_credential(
                    &sender_cred,
                    sender_sig_key.as_deref(),
                    require_certified,
                )?;
                match proposal.proposal() {
                    Proposal::Update(upd) => {
                        let leaf = upd.leaf_node();
                        let updated_id = verify_mls_credential(
                            leaf.credential(),
                            Some(leaf.signature_key().as_slice()),
                            require_certified,
                        )?;
                        if updated_id != sender_id {
                            return Err(CoreError::PermissionDenied(
                                "MLS Update proposal cannot change member (rune_id, device_id)"
                                    .into(),
                            ));
                        }
                    }
                    Proposal::Add(add) => {
                        let leaf = add.key_package().leaf_node();
                        let _ = verify_mls_credential(
                            leaf.credential(),
                            Some(leaf.signature_key().as_slice()),
                            require_certified,
                        )?;
                    }
                    Proposal::Remove(_)
                    | Proposal::GroupContextExtensions(_)
                    | Proposal::ReInit(_) => {
                        return Err(CoreError::PermissionDenied(
                            "unsolicited Remove/ReInit/Extension proposals are not queued".into(),
                        ));
                    }
                    _ => {}
                }
                group
                    .store_pending_proposal(self.provider.storage(), *proposal)
                    .map_err(|e| CoreError::Mls(format!("store_pending_proposal failed: {e}")))?;
                Ok(ProcessedMlsEvent::ProposalQueued)
            }
            ProcessedMessageContent::ExternalJoinProposalMessage(proposal) => {
                let sig_key_opt = match proposal.proposal() {
                    Proposal::Add(add) => Some(add.key_package().leaf_node().signature_key().as_slice()),
                    _ => None,
                };
                let _ = verify_mls_credential(&sender_cred, sig_key_opt, require_certified)?;
                if let Proposal::Add(add) = proposal.proposal() {
                    let leaf = add.key_package().leaf_node();
                    let _ = verify_mls_credential(
                        leaf.credential(),
                        Some(leaf.signature_key().as_slice()),
                        require_certified,
                    )?;
                } else {
                    return Err(CoreError::PermissionDenied(
                        "ExternalJoinProposal must contain an Add proposal".into(),
                    ));
                }
                group
                    .store_pending_proposal(self.provider.storage(), *proposal)
                    .map_err(|e| CoreError::Mls(format!("store external proposal failed: {e}")))?;
                Ok(ProcessedMlsEvent::ProposalQueued)
            }
            ProcessedMessageContent::OwnPendingCommit => {
                group
                    .merge_pending_commit(&self.provider)
                    .map_err(|e| CoreError::Mls(format!("merge own pending commit failed: {e}")))?;
                Ok(ProcessedMlsEvent::CommitMerged {
                    new_epoch: group.epoch().as_u64(),
                })
            }
            ProcessedMessageContent::OwnPrivateMessage => Ok(ProcessedMlsEvent::OwnMessageEchoed),
        }
    }

    /// Derives a symmetric media key for SFrame (RFC 9605) voice/video bound to the group's current MLS epoch.
    pub fn export_sframe_secret(
        &self,
        group: &MlsGroup,
        channel_context: &[u8],
        key_length: usize,
    ) -> Result<Vec<u8>, CoreError> {
        group
            .export_secret(
                self.provider.crypto(),
                "rune:v1:sframe-media",
                channel_context,
                key_length,
            )
            .map_err(|e| CoreError::Mls(format!("export_secret failed: {e}")))
    }
}

fn verify_group_members_credentials(
    group: &MlsGroup,
    require_certified: bool,
) -> Result<(), CoreError> {
    for member in group.members() {
        verify_mls_credential(
            &member.credential,
            Some(member.signature_key.as_slice()),
            require_certified,
        )?;
    }
    Ok(())
}

fn inspect_staged_commit(
    group: &MlsGroup,
    staged_commit: &StagedCommit,
    sender_cred: &Credential,
    sender_sig_key: Option<&[u8]>,
    is_external_commit: bool,
    require_certified: bool,
) -> Result<StagedCommitSummary, CoreError> {
    // For ExternalCommit, the joiner's new leaf signature key lives on `staged_commit.update_path_leaf_node()`.
    let effective_sender_sig_key = sender_sig_key.or_else(|| {
        staged_commit
            .update_path_leaf_node()
            .map(|leaf| leaf.signature_key().as_slice())
    });

    let sender = Some(verify_mls_credential(
        sender_cred,
        effective_sender_sig_key,
        require_certified,
    )?);

    let mut added_members = Vec::new();
    for add in staged_commit.add_proposals() {
        let leaf = add.add_proposal().key_package().leaf_node();
        let member = verify_mls_credential(
            leaf.credential(),
            Some(leaf.signature_key().as_slice()),
            require_certified,
        )?;
        added_members.push(member);
    }

    let mut removed_members = Vec::new();
    for rem in staged_commit.remove_proposals() {
        let removed_idx = rem.remove_proposal().removed();
        if let Some(m) = group.members().find(|m| m.index == removed_idx) {
            let member = verify_mls_credential(
                &m.credential,
                Some(m.signature_key.as_slice()),
                false,
            )?;
            removed_members.push(member);
        }
    }

    // Check Update proposals' leaf credentials AND forbid identity swapping!
    // Every updating leaf MUST keep the exact same `(rune_id, device_id)` as the existing leaf.
    for upd in staged_commit.update_proposals() {
        let leaf = upd.update_proposal().leaf_node();
        let updated_id = verify_mls_credential(
            leaf.credential(),
            Some(leaf.signature_key().as_slice()),
            require_certified,
        )?;
        if let Sender::Member(leaf_idx) = upd.sender()
            && let Some(existing) = group.members().find(|m| m.index == *leaf_idx)
        {
            let existing_id = verify_mls_credential(
                &existing.credential,
                Some(existing.signature_key.as_slice()),
                false,
            )?;
            if updated_id != existing_id {
                return Err(CoreError::PermissionDenied(
                    "MLS Update proposal cannot change member (rune_id, device_id)".into(),
                ));
            }
        }
    }
    if let Some(path_leaf) = staged_commit.update_path_leaf_node() {
        let path_id = verify_mls_credential(
            path_leaf.credential(),
            Some(path_leaf.signature_key().as_slice()),
            require_certified,
        )?;
        if let Some(ref sender_id) = sender
            && &path_id != sender_id
        {
            return Err(CoreError::PermissionDenied(
                "MLS Commit update_path leaf cannot swap sender (rune_id, device_id)".into(),
            ));
        }
    }

    let mut has_external_init_proposal = false;
    let mut has_reinit_or_extensions = false;
    for queued in staged_commit.queued_proposals() {
        match queued.proposal() {
            Proposal::ExternalInit(_) => has_external_init_proposal = true,
            Proposal::GroupContextExtensions(_) | Proposal::ReInit(_) => {
                has_reinit_or_extensions = true;
            }
            _ => {}
        }
    }

    Ok(StagedCommitSummary {
        sender,
        is_external_commit: is_external_commit || has_external_init_proposal,
        added_members,
        removed_members,
        has_reinit_or_extensions,
    })
}

fn extract_member_identity(cred: &Credential) -> Result<MlsMemberIdentity, CoreError> {
    verify_mls_credential(cred, None, false)
}
