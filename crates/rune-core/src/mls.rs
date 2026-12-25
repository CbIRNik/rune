use openmls::prelude::{
    tls_codec::{Deserialize as TlsDeserialize, Serialize as TlsSerialize},
    *,
};
use openmls_basic_credential::SignatureKeyPair;
use openmls_rust_crypto::OpenMlsRustCrypto;
use rune_proto::{ChatPayload, DeviceId, RuneId};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use crate::error::CoreError;

/// Default Rune MLS ciphersuite (X25519 + ChaCha20Poly1305 + SHA256 + Ed25519).
pub const RUNE_MLS_CIPHERSUITE: Ciphersuite =
    Ciphersuite::MLS_128_DHKEMX25519_CHACHA20POLY1305_SHA256_Ed25519;

/// Identity payload embedded inside each MLS BasicCredential.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MlsMemberIdentity {
    pub rune_id: RuneId,
    pub device_id: DeviceId,
}

/// Output produced when adding one or more members to an MLS group.
#[derive(Clone, Debug)]
pub struct MlsCommitBundle {
    /// Broadcast commit message for existing group members (sent via Delivery Service).
    pub commit_bytes: Vec<u8>,
    /// Welcome message delivered to newly added members.
    pub welcome_bytes: Vec<u8>,
    /// Updated `GroupInfo` (present when `use_ratchet_tree_extension` is enabled).
    pub group_info_bytes: Option<Vec<u8>>,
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
}

/// Serializable snapshot of `MlsClient` state (for DEK-encrypted persistence in `rune-daemon` SQLite).
#[derive(Serialize, Deserialize)]
struct MlsClientSnapshot {
    identity: MlsMemberIdentity,
    signature_public_key: Vec<u8>,
    storage_entries: Vec<(Vec<u8>, Vec<u8>)>,
}

impl MlsClient {
    /// Creates a new MLS client for `(rune_id, device_id)` with a fresh Ed25519 MLS leaf keypair.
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
        })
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
        let snapshot = MlsClientSnapshot {
            identity: self.identity.clone(),
            signature_public_key: self.signer.public().to_vec(),
            storage_entries,
        };
        let raw = postcard::to_allocvec(&snapshot)
            .map_err(|e| CoreError::Serialization(e.to_string()))?;
        Ok(Zeroizing::new(raw))
    }

    /// Restores an `MlsClient` (leaf signer, unused KeyPackages, and all group states) from a snapshot.
    pub fn import_snapshot(raw: &[u8]) -> Result<Self, CoreError> {
        let snapshot: MlsClientSnapshot =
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
        })
    }

    /// Loads an existing persisted `MlsGroup` from the restored OpenMLS storage.
    pub fn load_group(&self, group_id_bytes: &[u8]) -> Result<Option<MlsGroup>, CoreError> {
        MlsGroup::load(self.provider.storage(), &GroupId::from_slice(group_id_bytes))
            .map_err(|e| CoreError::Mls(format!("load_group failed: {e}")))
    }

    /// Returns whether any leaf in `group` belongs to `target_rune_id`.
    pub fn has_member_rune_id(&self, group: &MlsGroup, target_rune_id: &RuneId) -> bool {
        group.members().any(|m| {
            extract_member_identity(&m.credential)
                .map(|id| &id.rune_id == target_rune_id)
                .unwrap_or(false)
        })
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

    /// Adds new members by their serialized `KeyPackage`s and immediately merges the pending commit.
    pub fn add_members(
        &self,
        group: &mut MlsGroup,
        key_package_bytes: &[Vec<u8>],
    ) -> Result<MlsCommitBundle, CoreError> {
        let mut key_packages = Vec::with_capacity(key_package_bytes.len());
        for raw in key_package_bytes {
            let kp_in = KeyPackageIn::tls_deserialize_exact(raw)
                .map_err(|e| CoreError::Mls(format!("invalid key package bytes: {e}")))?;
            let kp = kp_in
                .validate(self.provider.crypto(), ProtocolVersion::Mls10)
                .map_err(|e| CoreError::Mls(format!("key package validation failed: {e}")))?;
            key_packages.push(kp);
        }

        let (commit_out, welcome_out, group_info_opt) = group
            .add_members(&self.provider, &self.signer, &key_packages)
            .map_err(|e| CoreError::Mls(format!("add_members failed: {e}")))?;

        group
            .merge_pending_commit(&self.provider)
            .map_err(|e| CoreError::Mls(format!("merge_pending_commit failed: {e}")))?;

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

    /// Joins an existing MLS group from a serialized `Welcome` message.
    pub fn join_from_welcome(&self, welcome_bytes: &[u8]) -> Result<MlsGroup, CoreError> {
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

        staged
            .into_group(&self.provider)
            .map_err(|e| CoreError::Mls(format!("welcome into_group failed: {e}")))
    }

    /// Exports a `VerifiableGroupInfo` (with ratchet tree) for `JoinPolicy::Public` External Commits.
    pub fn export_group_info(&self, group: &MlsGroup) -> Result<Vec<u8>, CoreError> {
        let gi = group
            .export_group_info(self.provider.crypto(), &self.signer, true)
            .map_err(|e| CoreError::Mls(format!("export_group_info failed: {e}")))?;
        gi.tls_serialize_detached()
            .map_err(|e| CoreError::Mls(format!("group_info serialize failed: {e}")))
    }

    /// Joins a `JoinPolicy::Public` group via RFC 9420 External Commit (even while admins are offline).
    /// Returns `(joined_group, external_commit_bytes_to_broadcast)`.
    pub fn join_by_external_commit(
        &self,
        group_info_bytes: &[u8],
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
                |_| true,
            )
            .map_err(|e| CoreError::Mls(format!("external commit build failed: {e}")))?
            .finalize(&self.provider)
            .map_err(|e| CoreError::Mls(format!("external commit finalize failed: {e}")))?;

        group
            .merge_pending_commit(&self.provider)
            .map_err(|e| CoreError::Mls(format!("merge external commit failed: {e}")))?;

        let commit_bytes = commit_bundle
            .into_commit()
            .tls_serialize_detached()
            .map_err(|e| CoreError::Mls(format!("external commit serialize failed: {e}")))?;
        Ok((group, commit_bytes))
    }

    /// Removes all devices belonging to `target_rune_id` (ban/kick) or a specific `target_device_id` (revoke).
    /// Rotates the epoch so removed leaves cannot decrypt subsequent messages.
    pub fn remove_member_by_rune_id(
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

        group
            .merge_pending_commit(&self.provider)
            .map_err(|e| CoreError::Mls(format!("merge_pending_commit failed: {e}")))?;

        commit_out
            .tls_serialize_detached()
            .map_err(|e| CoreError::Mls(format!("remove commit serialize failed: {e}")))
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

    /// Processes an incoming MLS message (application ciphertext, commit, or proposal).
    pub fn process_incoming(
        &self,
        group: &mut MlsGroup,
        raw_bytes: &[u8],
    ) -> Result<ProcessedMlsEvent, CoreError> {
        let msg_in = MlsMessageIn::tls_deserialize_exact(raw_bytes)
            .map_err(|e| CoreError::Mls(format!("incoming message deserialize failed: {e}")))?;

        let protocol_msg: ProtocolMessage = msg_in
            .try_into_protocol_message()
            .map_err(|e| CoreError::Mls(format!("expected protocol message: {e}")))?;

        let processed = group
            .process_message(&self.provider, protocol_msg)
            .map_err(|e| CoreError::Mls(format!("process_message failed: {e}")))?;

        let sender_cred = processed.credential().clone();

        match processed.into_content() {
            ProcessedMessageContent::ApplicationMessage(app_msg) => {
                let sender = extract_member_identity(&sender_cred)?;
                let payload: ChatPayload = postcard::from_bytes(&app_msg.into_bytes())
                    .map_err(|e| CoreError::Serialization(e.to_string()))?;
                Ok(ProcessedMlsEvent::Application {
                    sender,
                    payload: Box::new(payload),
                })
            }
            ProcessedMessageContent::StagedCommitMessage(staged_commit) => {
                group
                    .merge_staged_commit(&self.provider, *staged_commit)
                    .map_err(|e| CoreError::Mls(format!("merge_staged_commit failed: {e}")))?;
                Ok(ProcessedMlsEvent::CommitMerged {
                    new_epoch: group.epoch().as_u64(),
                })
            }
            ProcessedMessageContent::ProposalMessage(proposal) => {
                group
                    .store_pending_proposal(self.provider.storage(), *proposal)
                    .map_err(|e| CoreError::Mls(format!("store_pending_proposal failed: {e}")))?;
                Ok(ProcessedMlsEvent::ProposalQueued)
            }
            ProcessedMessageContent::ExternalJoinProposalMessage(proposal) => {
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

fn extract_member_identity(cred: &Credential) -> Result<MlsMemberIdentity, CoreError> {
    let basic = BasicCredential::try_from(cred.clone())
        .map_err(|e| CoreError::Mls(format!("expected BasicCredential: {e}")))?;
    postcard::from_bytes(basic.identity()).map_err(|e| CoreError::Serialization(e.to_string()))
}
