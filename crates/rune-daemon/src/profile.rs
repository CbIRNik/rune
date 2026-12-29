use std::{
    collections::HashMap,
    sync::{
        Arc, RwLock,
        atomic::{AtomicU64, Ordering},
    },
};

use rune_core::{
    identity::{
        import_profile_backup, sign_account_tombstone, sign_device_certificate,
        sign_device_revocation, verify_account_tombstone,
    },
    keys::{DeviceKeyPair, IdentityKeyPair, MasterSeed, SeedWordCount, VaultKey},
    lock::{
        DataEncryptionKey, DeviceLockRecord, KdfParams, SecretLayerConfig, SecretLayerKey,
        SuperSecretSessionBuffer, UnlockOutcome,
    },
    outbox::{
        SealedPeerPacket, decrypt_secret_local_copy, encrypt_secret_local_copy, seal_for_peer,
    },
};
use rune_proto::{
    AccountTombstone, ChannelId, DeviceCertificate, DeviceRevocation, EncryptedProfileBackup,
    LocalProfileSummary, MessageId, PrivacyLevel, RuneId, SearchHit, SocialGraph, WipePolicy,
    WipeTarget, X25519PublicKeyBytes, validate_message_level,
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;
use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};

use crate::{
    error::DaemonError,
    storage::{DaemonStorage, StoredEncryptedMessage, StoredOutboxItem, StoredProfileRow},
};

const AAD_PROFILE_SECRETS: &[u8] = b"rune:v1:daemon:profile-secrets";
const AAD_SOCIAL_GRAPH: &[u8] = b"rune:v1:daemon:social-graph";
const AAD_MLS_STATE: &[u8] = b"rune:v1:daemon:mls-state:";
const AAD_LOCAL_MSG: &[u8] = b"rune:v1:daemon:local-msg";
const AAD_SECRET_MSG: &[u8] = b"rune:v1:daemon:secret-msg";
const AAD_OUTBOX_LOCAL: &[u8] = b"rune:v1:daemon:outbox-local";
pub(crate) const AAD_SEALED_OUTBOX: &[u8] = b"rune:v1:daemon:sealed-p2p-dm";

fn message_aad(
    prefix: &[u8],
    msg_id: &MessageId,
    scope_id: &str,
    channel_id: &ChannelId,
    sender: &RuneId,
    level: PrivacyLevel,
) -> Vec<u8> {
    let mut aad = Vec::with_capacity(prefix.len() + scope_id.len() + 65);
    aad.extend_from_slice(prefix);
    aad.extend_from_slice(msg_id.0.as_bytes());
    aad.extend_from_slice(scope_id.as_bytes());
    aad.extend_from_slice(channel_id.0.as_bytes());
    aad.extend_from_slice(sender.0.as_bytes());
    aad.push(level as u8);
    aad
}

/// Sensitive profile key bundle stored DEK-encrypted inside `profiles.encrypted_secrets_ct`.
#[derive(Serialize, Deserialize, Zeroize, ZeroizeOnDrop)]
struct ProfileSecretBundle {
    identity_secret: [u8; 32],
    vault_key: [u8; 32],
    device_ed25519_secret: [u8; 32],
    device_x25519_secret: [u8; 32],
    #[zeroize(skip)]
    device_cert: DeviceCertificate,
}

/// Active unlocked profile session kept strictly in RAM (zeroized on lock/drop).
pub struct UnlockedProfileSession {
    pub profile_id: Uuid,
    pub display_name: String,
    pub dek: DataEncryptionKey,
    pub identity: IdentityKeyPair,
    pub vault_key: VaultKey,
    pub device: DeviceKeyPair,
    pub device_cert: DeviceCertificate,
    pub social_graph: SocialGraph,
    /// RAM-only key for `PrivacyLevel::Secret` (never persisted to disk!).
    pub secret_key: Option<SecretLayerKey>,
    /// Strictly RAM-only `PrivacyLevel::SuperSecret` buffers keyed by peer `RuneId`.
    pub super_secret_sessions: HashMap<RuneId, SuperSecretSessionBuffer>,
    /// Last activity timestamps for `auto_lock_secs` and `secret_auto_lock_secs`.
    pub last_activity_at: i64,
    pub last_secret_activity_at: i64,
}

/// Outcome of calling `ProfileManager::check_auto_lock`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AutoLockOutcome {
    None,
    SecretLayerLocked,
    ProfileLocked,
}

/// Outcome of `ProfileManager::verify_profile_password_detailed`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PasswordVerifyOutcome {
    Valid,
    Invalid,
    Wiped {
        was_active: bool,
        reason: &'static str,
    },
}

/// Plaintext message returned to UI / engine after local decryption.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DecryptedLocalMessage {
    pub msg_id: MessageId,
    pub scope_id: String,
    pub channel_id: ChannelId,
    pub privacy_level: PrivacyLevel,
    pub sender_pubkey: RuneId,
    pub body: String,
    pub created_at: i64,
    pub edited_at: Option<i64>,
    pub is_deleted: bool,
    pub expires_at: Option<i64>,
}

/// Result returned when creating a brand-new account.
#[derive(Debug)]
pub struct CreatedAccount {
    pub profile_id: Uuid,
    pub rune_id: RuneId,
    pub mnemonic: String,
    pub device_cert: DeviceCertificate,
}

/// Result returned when unlocking a profile.
#[derive(Debug)]
pub enum ProfileUnlockResult {
    Unlocked {
        profile_id: Uuid,
        rune_id: RuneId,
        display_name: String,
    },
    DuressWiped {
        profile_id: Uuid,
        rune_id: RuneId,
        target: WipeTarget,
    },
    MaxAttemptsWiped {
        profile_id: Uuid,
        rune_id: RuneId,
        target: WipeTarget,
    },
    InvalidPassword {
        failed_attempts: u8,
        remaining: Option<u8>,
    },
}

/// Manages local multi-account profiles, device lock (`Argon2id` → `DEK`), `Secret`/`SuperSecret`
/// layers, offline-first Forward-Encrypted Outbox, `Duress`/`Wipe`, and `AccountTombstone` self-wipe.
pub struct ProfileManager {
    storage: DaemonStorage,
    kdf: KdfParams,
    active: Option<UnlockedProfileSession>,
    /// Monotonic generation bumped on every profile unlock/lock/wipe (guards `LocalMessageReader` & async commits).
    session_epoch: Arc<AtomicU64>,
    /// Monotonic generation bumped on every Secret layer unlock/lock (guards `LocalMessageReader` against Secret leaks).
    secret_epoch: Arc<AtomicU64>,
    /// Strictly RAM-only structured `SuperSecret` messages per peer (zeroized on lock/burn; never persisted).
    super_secret_ram_msgs: Arc<RwLock<HashMap<RuneId, Vec<DecryptedLocalMessage>>>>,
}

impl ProfileManager {
    pub fn new(storage: DaemonStorage, kdf: KdfParams) -> Self {
        Self {
            storage,
            kdf,
            active: None,
            session_epoch: Arc::new(AtomicU64::new(1)),
            secret_epoch: Arc::new(AtomicU64::new(1)),
            super_secret_ram_msgs: Arc::new(RwLock::new(HashMap::new())),
        }
    }

    pub fn session_epoch(&self) -> u64 {
        self.session_epoch.load(Ordering::Acquire)
    }

    pub fn session_epoch_handle(&self) -> Arc<AtomicU64> {
        Arc::clone(&self.session_epoch)
    }

    pub fn secret_epoch(&self) -> u64 {
        self.secret_epoch.load(Ordering::Acquire)
    }

    pub fn clear_super_secret_ram_for_peer(&self, peer: &RuneId) {
        if let Ok(mut map) = self.super_secret_ram_msgs.write()
            && let Some(mut msgs) = map.remove(peer)
        {
            for m in &mut msgs {
                m.body.zeroize();
            }
        }
    }

    pub fn clear_all_super_secret_ram(&self) {
        if let Ok(mut map) = self.super_secret_ram_msgs.write() {
            for (_, mut msgs) in map.drain() {
                for m in &mut msgs {
                    m.body.zeroize();
                }
            }
        }
    }

    /// Returns `true` if `msg_id` is a strictly RAM-only `SuperSecret` message (including
    /// per-message `SuperSecret` messages inside a `Common`/`Shadow`/`Secret` DM scope).
    pub fn is_super_secret_ram_msg(&self, msg_id: &MessageId) -> bool {
        if let Ok(map) = self.super_secret_ram_msgs.read() {
            return map
                .values()
                .any(|list| list.iter().any(|m| &m.msg_id == msg_id));
        }
        false
    }

    /// Deletes and zeroizes a strictly RAM-only `SuperSecret` message by `msg_id`.
    pub fn delete_super_secret_ram_msg(&self, msg_id: &MessageId) -> bool {
        if let Ok(mut map) = self.super_secret_ram_msgs.write() {
            for list in map.values_mut() {
                if let Some(pos) = list.iter().position(|m| &m.msg_id == msg_id) {
                    let mut removed = list.remove(pos);
                    removed.body.zeroize();
                    return true;
                }
            }
        }
        false
    }

    /// Persists an encrypted `DmRatchetState` under DEK (`Common`/`Shadow`) or `SecretLayerKey`
    /// (`Secret`). `SuperSecret` ratchets are NEVER persisted to SQLite!
    pub async fn save_dm_ratchet_bytes(
        &self,
        scope_key: &str,
        privacy_level: PrivacyLevel,
        raw_state: &[u8],
        now: i64,
    ) -> Result<(), DaemonError> {
        if privacy_level == PrivacyLevel::SuperSecret {
            return Ok(());
        }
        let session = self.active.as_ref().ok_or(DaemonError::ProfileLocked)?;
        let aad = format!("rune:v2:dm-ratchet:{}:{scope_key}", session.profile_id);
        let (nonce, ct) = match privacy_level {
            PrivacyLevel::Secret => {
                let sk = session
                    .secret_key
                    .as_ref()
                    .ok_or(DaemonError::SecretLayerLocked)?;
                sk.encrypt(raw_state, aad.as_bytes())?
            }
            _ => session.dek.encrypt(raw_state, aad.as_bytes())?,
        };
        self.storage
            .save_dm_ratchet(session.profile_id, scope_key, &nonce, &ct, now)
            .await
    }

    /// Loads and decrypts a persisted `DmRatchetState` for `scope_key`.
    pub async fn load_dm_ratchet_bytes(
        &self,
        scope_key: &str,
        privacy_level: PrivacyLevel,
    ) -> Result<Option<Zeroizing<Vec<u8>>>, DaemonError> {
        if privacy_level == PrivacyLevel::SuperSecret {
            return Ok(None);
        }
        let session = self.active.as_ref().ok_or(DaemonError::ProfileLocked)?;
        let Some((nonce, ct)) = self
            .storage
            .load_dm_ratchet(session.profile_id, scope_key)
            .await?
        else {
            return Ok(None);
        };
        let aad = format!("rune:v2:dm-ratchet:{}:{scope_key}", session.profile_id);
        let plain = match privacy_level {
            PrivacyLevel::Secret => {
                let sk = session
                    .secret_key
                    .as_ref()
                    .ok_or(DaemonError::SecretLayerLocked)?;
                sk.decrypt(&nonce, &ct, aad.as_bytes())?
            }
            _ => session.dek.decrypt(&nonce, &ct, aad.as_bytes())?,
        };
        Ok(Some(Zeroizing::new(plain)))
    }

    pub fn storage(&self) -> &DaemonStorage {
        &self.storage
    }

    pub fn active_session(&self) -> Option<&UnlockedProfileSession> {
        self.active.as_ref()
    }

    pub fn active_session_mut(&mut self) -> Option<&mut UnlockedProfileSession> {
        self.active.as_mut()
    }

    /// Lists only non-hidden local profiles for the login switcher screen.
    pub async fn list_visible_profiles(&self) -> Result<Vec<LocalProfileSummary>, DaemonError> {
        let rows = self.storage.list_profiles(false).await?;
        Ok(rows
            .into_iter()
            .map(|r| LocalProfileSummary {
                profile_id: r.profile_id,
                rune_id: r.rune_id,
                display_name: r.display_name,
                biometric_enabled: r.biometric_enabled,
            })
            .collect())
    }

    /// Creates a new account (nickname + local device password -> BIP-39 Перворуна + 1st Device Rune).
    /// Note: the mnemonic phrase is returned ONCE for user backup and is NEVER stored on disk.
    pub async fn create_account(
        &mut self,
        display_name: impl Into<String>,
        local_password: &str,
        hidden: bool,
        words: SeedWordCount,
        device_label: impl Into<String>,
        now: i64,
    ) -> Result<CreatedAccount, DaemonError> {
        let (seed, mnemonic) = MasterSeed::generate(words)?;
        let display_name = display_name.into();
        let (profile_id, rune_id, device_cert) = self
            .initialize_profile_from_seed(
                &seed,
                display_name,
                local_password,
                hidden,
                device_label.into(),
                None,
                now,
            )
            .await?;

        Ok(CreatedAccount {
            profile_id,
            rune_id,
            mnemonic,
            device_cert,
        })
    }

    /// Recovers an account from an existing BIP-39 mnemonic phrase with a fresh local device password.
    pub async fn recover_from_seed(
        &mut self,
        mnemonic: &str,
        display_name: impl Into<String>,
        local_password: &str,
        hidden: bool,
        device_label: impl Into<String>,
        now: i64,
    ) -> Result<(Uuid, RuneId, DeviceCertificate), DaemonError> {
        let seed = MasterSeed::from_mnemonic(mnemonic)?;
        self.initialize_profile_from_seed(
            &seed,
            display_name.into(),
            local_password,
            hidden,
            device_label.into(),
            None,
            now,
        )
        .await
    }

    /// Restores an account from a portable `.rune-profile` encrypted backup file (must include seed).
    pub async fn import_backup_file(
        &mut self,
        backup: &EncryptedProfileBackup,
        backup_password: &str,
        local_password: &str,
        hidden: bool,
        device_label: impl Into<String>,
        now: i64,
    ) -> Result<(Uuid, RuneId, DeviceCertificate), DaemonError> {
        let backup_owned = backup.clone();
        let bp = Zeroizing::new(backup_password.to_string());
        let kdf = self.kdf;
        let (graph, mnemonic_opt) =
            tokio::task::spawn_blocking(move || import_profile_backup(&backup_owned, &bp, kdf))
                .await
                .map_err(|e| DaemonError::InvalidState(format!("KDF task failed: {e}")))??;
        let mnemonic = mnemonic_opt.ok_or_else(|| {
            DaemonError::InvalidState(
                "backup file does not contain seed; unlock existing profile to import contacts only"
                    .into(),
            )
        })?;
        let seed = MasterSeed::from_mnemonic(&mnemonic)?;
        let display_name = graph.display_name.clone();
        self.initialize_profile_from_seed(
            &seed,
            display_name,
            local_password,
            hidden,
            device_label.into(),
            Some(graph),
            now,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn initialize_profile_from_seed(
        &mut self,
        seed: &MasterSeed,
        display_name: String,
        local_password: &str,
        hidden: bool,
        device_label: String,
        existing_graph: Option<SocialGraph>,
        now: i64,
    ) -> Result<(Uuid, RuneId, DeviceCertificate), DaemonError> {
        let identity = seed.derive_identity_keypair()?;
        let rune_id = identity.rune_id();
        if self.storage.has_account_tombstone(&rune_id).await? {
            return Err(DaemonError::AccountTombstoned);
        }

        // If this exact RuneId already exists locally on this device (e.g. re-signing in by seed),
        // cleanly replace the stale local row so the login screen never accumulates duplicates.
        if let Some(existing) = self.storage.get_profile_by_rune_id(&rune_id).await? {
            if self
                .active
                .as_ref()
                .is_some_and(|s| s.profile_id == existing.profile_id)
            {
                self.lock_profile();
            }
            let _ = self
                .storage
                .purge_profile_completely(existing.profile_id)
                .await?;
        }

        let vault_key = seed.derive_vault_key()?;
        let device = DeviceKeyPair::generate();
        let device_cert = sign_device_certificate(&identity, &device, device_label, now)?;
        let pw_owned = Zeroizing::new(local_password.to_string());
        let kdf = self.kdf;
        let (lock_record, dek) = tokio::task::spawn_blocking(move || {
            DeviceLockRecord::create(&pw_owned, kdf, WipePolicy::default())
        })
        .await
        .map_err(|e| DaemonError::InvalidState(format!("KDF task failed: {e}")))??;

        let profile_id = Uuid::new_v4();
        let (dev_ed, dev_x) = device.to_secret_bytes();
        let secrets = ProfileSecretBundle {
            identity_secret: identity.to_secret_bytes(),
            vault_key: *vault_key.as_bytes(),
            device_ed25519_secret: dev_ed,
            device_x25519_secret: dev_x,
            device_cert: device_cert.clone(),
        };
        let secrets_raw = Zeroizing::new(
            postcard::to_allocvec(&secrets)
                .map_err(|e| DaemonError::Proto(rune_proto::ProtoError::Serialization(e.to_string())))?,
        );
        let (sec_nonce, sec_ct) = dek.encrypt(&secrets_raw, AAD_PROFILE_SECRETS)?;

        let graph = existing_graph.unwrap_or_else(|| SocialGraph::new(display_name.clone(), now));
        let graph_raw = Zeroizing::new(
            postcard::to_allocvec(&graph)
                .map_err(|e| DaemonError::Proto(rune_proto::ProtoError::Serialization(e.to_string())))?,
        );
        let (g_nonce, g_ct) = dek.encrypt(&graph_raw, AAD_SOCIAL_GRAPH)?;

        self.storage
            .insert_profile(&StoredProfileRow {
                profile_id,
                rune_id,
                display_name: display_name.clone(),
                is_hidden: hidden,
                biometric_enabled: false,
                lock_record,
                secret_config: None,
                encrypted_secrets_nonce: sec_nonce,
                encrypted_secrets_ct: sec_ct,
                created_at: now,
            })
            .await?;

        self.storage
            .save_encrypted_social_graph(profile_id, &g_nonce, &g_ct, now)
            .await?;

        // Explicitly burn/zeroize any prior unlocked session before activating the new profile.
        self.lock_profile();
        self.session_epoch.fetch_add(1, Ordering::AcqRel);
        self.secret_epoch.fetch_add(1, Ordering::AcqRel);
        self.active = Some(UnlockedProfileSession {
            profile_id,
            display_name,
            dek,
            identity,
            vault_key,
            device,
            device_cert: device_cert.clone(),
            social_graph: graph,
            secret_key: None,
            super_secret_sessions: HashMap::new(),
            last_activity_at: now,
            last_secret_activity_at: now,
        });

        Ok((profile_id, rune_id, device_cert))
    }

    /// Unlocks a specific profile (`Some(profile_id)`) or searches hidden profiles (`None`) by password.
    /// Runs `Argon2id` on a blocking thread pool (single pass per hidden profile — never doubles KDF!)
    /// and executes silent `Duress` wipe or `MaxAttemptsWipe` automatically when triggered.
    pub async fn unlock_profile(
        &mut self,
        profile_id: Option<Uuid>,
        password: &str,
    ) -> Result<ProfileUnlockResult, DaemonError> {
        let (mut row, precomputed_outcome): (StoredProfileRow, Option<UnlockOutcome>) =
            match profile_id {
                Some(id) => (
                    self.storage
                        .get_profile(id)
                        .await?
                        .ok_or(DaemonError::ProfileNotFound)?,
                    None,
                ),
                None => {
                    // Hidden-profile login: single-pass Argon2id on blocking pool (eliminates 2x KDF!).
                    let hidden_rows: Vec<StoredProfileRow> = self
                        .storage
                        .list_profiles(true)
                        .await?
                        .into_iter()
                        .filter(|p| p.is_hidden)
                        .collect();
                    let pw_owned = Zeroizing::new(password.to_string());
                    let evaluated: Vec<(StoredProfileRow, UnlockOutcome)> =
                        tokio::task::spawn_blocking(move || -> Result<_, rune_core::CoreError> {
                            let mut out = Vec::with_capacity(hidden_rows.len());
                            for mut candidate in hidden_rows {
                                let outcome = candidate.lock_record.unlock(&pw_owned)?;
                                let matched = matches!(
                                    outcome,
                                    UnlockOutcome::Unlocked(_) | UnlockOutcome::DuressTriggered(_)
                                );
                                out.push((candidate, outcome));
                                if matched {
                                    break;
                                }
                            }
                            Ok(out)
                        })
                        .await
                        .map_err(|e| DaemonError::InvalidState(format!("KDF task failed: {e}")))??;

                    // If one matched Unlocked or DuressTriggered, use that row directly (don't penalize others).
                    if let Some(pos) = evaluated.iter().position(|(_, o)| {
                        matches!(
                            o,
                            UnlockOutcome::Unlocked(_) | UnlockOutcome::DuressTriggered(_)
                        )
                    }) {
                        let (matched_row, matched_outcome) = evaluated.into_iter().nth(pos).unwrap();
                        (matched_row, Some(matched_outcome))
                    } else {
                        // None matched -> persist incremented wrong-attempt counters & trigger wipes.
                        let mut max_failed = 1u8;
                        let mut min_remaining: Option<u8> = None;
                        for (h, res) in evaluated {
                            self.storage
                                .update_lock_record(h.profile_id, &h.lock_record)
                                .await?;
                            match res {
                                UnlockOutcome::MaxAttemptsWipe(target) => {
                                    self.storage
                                        .execute_selective_wipe(h.profile_id, &target)
                                        .await?;
                                    return Ok(ProfileUnlockResult::MaxAttemptsWiped {
                                        profile_id: h.profile_id,
                                        rune_id: h.rune_id,
                                        target,
                                    });
                                }
                                UnlockOutcome::InvalidPassword {
                                    failed_attempts,
                                    remaining,
                                } => {
                                    max_failed = max_failed.max(failed_attempts);
                                    if let Some(rem) = remaining {
                                        min_remaining = Some(
                                            min_remaining.map_or(rem, |prev| prev.min(rem)),
                                        );
                                    }
                                }
                                _ => {}
                            }
                        }
                        return Ok(ProfileUnlockResult::InvalidPassword {
                            failed_attempts: max_failed,
                            remaining: min_remaining,
                        });
                    }
                }
            };

        // If an AccountTombstone was already recorded for this RuneId, immediately self-wipe!
        if self.storage.has_account_tombstone(&row.rune_id).await? {
            self.storage.purge_profile_completely(row.profile_id).await?;
            return Err(DaemonError::AccountTombstoned);
        }

        let outcome = match precomputed_outcome {
            Some(o) => o,
            None => {
                let mut lr = row.lock_record.clone();
                let pw_owned = Zeroizing::new(password.to_string());
                let (updated_lr, out) = tokio::task::spawn_blocking(move || {
                    let res = lr.unlock(&pw_owned);
                    res.map(|o| (lr, o))
                })
                .await
                .map_err(|e| DaemonError::InvalidState(format!("KDF task failed: {e}")))??;
                row.lock_record = updated_lr;
                out
            }
        };
        // Scrub duress verifier on DuressTriggered so forensics can't confirm a duress password existed.
        if matches!(outcome, UnlockOutcome::DuressTriggered(_)) {
            row.lock_record.duress_verifier = None;
        }
        self.storage
            .update_lock_record(row.profile_id, &row.lock_record)
            .await?;

        match outcome {
            UnlockOutcome::DuressTriggered(target) => {
                self.lock_profile();
                self.storage
                    .execute_selective_wipe(row.profile_id, &target)
                    .await?;
                Ok(ProfileUnlockResult::DuressWiped {
                    profile_id: row.profile_id,
                    rune_id: row.rune_id,
                    target,
                })
            }
            UnlockOutcome::MaxAttemptsWipe(target) => {
                self.lock_profile();
                self.storage
                    .execute_selective_wipe(row.profile_id, &target)
                    .await?;
                Ok(ProfileUnlockResult::MaxAttemptsWiped {
                    profile_id: row.profile_id,
                    rune_id: row.rune_id,
                    target,
                })
            }
            UnlockOutcome::InvalidPassword {
                failed_attempts,
                remaining,
            } => Ok(ProfileUnlockResult::InvalidPassword {
                failed_attempts,
                remaining,
            }),
            UnlockOutcome::Unlocked(dek) => {
                let secrets_raw = Zeroizing::new(dek.decrypt(
                    &row.encrypted_secrets_nonce,
                    &row.encrypted_secrets_ct,
                    AAD_PROFILE_SECRETS,
                )?);
                let bundle: ProfileSecretBundle = postcard::from_bytes(&secrets_raw).map_err(|e| {
                    DaemonError::Proto(rune_proto::ProtoError::Serialization(e.to_string()))
                })?;

                let graph = match self
                    .storage
                    .load_encrypted_social_graph(row.profile_id)
                    .await?
                {
                    Some((gn, gct)) => {
                        let raw = Zeroizing::new(dek.decrypt(&gn, &gct, AAD_SOCIAL_GRAPH)?);
                        SocialGraph::from_postcard_bytes(&raw).map_err(DaemonError::Proto)?
                    }
                    None => SocialGraph::new(row.display_name.clone(), row.created_at),
                };

                let identity = IdentityKeyPair::from_secret_bytes(bundle.identity_secret);
                let vault_key = VaultKey(bundle.vault_key);
                let device = DeviceKeyPair::from_bytes(
                    bundle.device_ed25519_secret,
                    bundle.device_x25519_secret,
                );

                let unlock_ts = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_secs() as i64)
                    .unwrap_or(row.created_at);
                // Explicitly burn/zeroize any prior unlocked session before switching profiles.
                self.lock_profile();
                self.session_epoch.fetch_add(1, Ordering::AcqRel);
                self.secret_epoch.fetch_add(1, Ordering::AcqRel);
                self.active = Some(UnlockedProfileSession {
                    profile_id: row.profile_id,
                    display_name: row.display_name.clone(),
                    dek,
                    identity,
                    vault_key,
                    device,
                    device_cert: bundle.device_cert.clone(),
                    social_graph: graph,
                    secret_key: None,
                    super_secret_sessions: HashMap::new(),
                    last_activity_at: unlock_ts,
                    last_secret_activity_at: unlock_ts,
                });

                Ok(ProfileUnlockResult::Unlocked {
                    profile_id: row.profile_id,
                    rune_id: row.rune_id,
                    display_name: row.display_name,
                })
            }
        }
    }

    /// Persists whether OS biometric unlock (e.g. macOS Touch ID) is enabled for `profile_id`.
    pub async fn set_biometric_enabled(
        &self,
        profile_id: Uuid,
        enabled: bool,
    ) -> Result<(), DaemonError> {
        if self.storage.get_profile(profile_id).await?.is_none() {
            return Err(DaemonError::ProfileNotFound);
        }
        self.storage.set_profile_biometric(profile_id, enabled).await
    }

    /// Returns whether OS biometric unlock is marked enabled in local storage for `profile_id`.
    pub async fn is_biometric_enabled(&self, profile_id: Uuid) -> Result<bool, DaemonError> {
        let Some(row) = self.storage.get_profile(profile_id).await? else {
            return Ok(false);
        };
        Ok(row.biometric_enabled)
    }

    /// Verifies `password` against `profile_id` via attempt-counted `lock_record.unlock` on a
    /// blocking thread (prevents uncounted brute-force oracle in biometric enroll/verify endpoints!).
    /// If duress or max-attempts wipe triggers, executes the selective/full wipe and locks any
    /// matching active session immediately.
    pub async fn verify_profile_password_detailed(
        &mut self,
        profile_id: Uuid,
        password: &str,
    ) -> Result<PasswordVerifyOutcome, DaemonError> {
        let mut row = self
            .storage
            .get_profile(profile_id)
            .await?
            .ok_or(DaemonError::ProfileNotFound)?;
        let mut lr = row.lock_record.clone();
        let pw_owned = Zeroizing::new(password.to_string());
        let (updated_lr, outcome) = tokio::task::spawn_blocking(move || {
            let res = lr.unlock(&pw_owned);
            res.map(|o| (lr, o))
        })
        .await
        .map_err(|e| DaemonError::InvalidState(format!("KDF task failed: {e}")))??;
        row.lock_record = updated_lr;
        let wipe_reason = match &outcome {
            UnlockOutcome::DuressTriggered(_) => Some("profile reset"),
            UnlockOutcome::MaxAttemptsWipe(_) => Some("max wrong password attempts"),
            _ => None,
        };
        if matches!(outcome, UnlockOutcome::DuressTriggered(_)) {
            row.lock_record.duress_verifier = None;
        }
        self.storage
            .update_lock_record(profile_id, &row.lock_record)
            .await?;
        match outcome {
            UnlockOutcome::Unlocked(_) => Ok(PasswordVerifyOutcome::Valid),
            UnlockOutcome::MaxAttemptsWipe(target) | UnlockOutcome::DuressTriggered(target) => {
                self.storage
                    .execute_selective_wipe(profile_id, &target)
                    .await?;
                let was_active = self
                    .active
                    .as_ref()
                    .is_some_and(|s| s.profile_id == profile_id);
                if was_active {
                    self.lock_profile();
                }
                Ok(PasswordVerifyOutcome::Wiped {
                    was_active,
                    reason: wipe_reason.unwrap_or("profile reset"),
                })
            }
            UnlockOutcome::InvalidPassword { .. } => Ok(PasswordVerifyOutcome::Invalid),
        }
    }

    pub async fn verify_profile_password(
        &mut self,
        profile_id: Uuid,
        password: &str,
    ) -> Result<bool, DaemonError> {
        Ok(matches!(
            self.verify_profile_password_detailed(profile_id, password)
                .await?,
            PasswordVerifyOutcome::Valid
        ))
    }

    /// Encrypts and persists the active session's mutated `SocialGraph` to SQLite.
    pub async fn save_active_social_graph(&mut self, now: i64) -> Result<(), DaemonError> {
        let session = self.active.as_mut().ok_or(DaemonError::ProfileLocked)?;
        session.social_graph.version = session.social_graph.version.saturating_add(1);
        session.social_graph.updated_at = now;
        let raw = Zeroizing::new(
            postcard::to_allocvec(&session.social_graph)
                .map_err(|e| DaemonError::Proto(rune_proto::ProtoError::Serialization(e.to_string())))?,
        );
        let (nonce, ct) = session.dek.encrypt(&raw, AAD_SOCIAL_GRAPH)?;
        self.storage
            .save_encrypted_social_graph(session.profile_id, &nonce, &ct, now)
            .await
    }

    /// Encrypts and persists per-profile UI preferences JSON using the active profile's unique DEK
    /// with profile-bound AAD (strictly isolated per account, zero plaintext in localStorage).
    pub async fn save_client_prefs_json(
        &self,
        prefs_json: &str,
        now: i64,
    ) -> Result<(), DaemonError> {
        const MAX_CLIENT_PREFS_BYTES: usize = 64 * 1024;
        if prefs_json.len() > MAX_CLIENT_PREFS_BYTES {
            return Err(DaemonError::InvalidState(
                "client preferences payload exceeds 64 KiB limit".into(),
            ));
        }
        let session = self.active.as_ref().ok_or(DaemonError::ProfileLocked)?;
        let aad = format!("rune.client_prefs.v1:{}", session.profile_id);
        let raw = Zeroizing::new(prefs_json.as_bytes().to_vec());
        let (nonce, ct) = session.dek.encrypt(&raw, aad.as_bytes())?;
        self.storage
            .save_encrypted_client_prefs(session.profile_id, &nonce, &ct, now)
            .await
    }

    /// Loads and decrypts per-profile UI preferences JSON for the active unlocked profile only.
    pub async fn load_client_prefs_json(&self) -> Result<Option<String>, DaemonError> {
        let session = self.active.as_ref().ok_or(DaemonError::ProfileLocked)?;
        let Some((nonce, ct)) = self
            .storage
            .load_encrypted_client_prefs(session.profile_id)
            .await?
        else {
            return Ok(None);
        };
        let aad = format!("rune.client_prefs.v1:{}", session.profile_id);
        let plain = Zeroizing::new(session.dek.decrypt(&nonce, &ct, aad.as_bytes())?);
        let s = String::from_utf8(plain.to_vec())
            .map_err(|e| DaemonError::InvalidState(format!("invalid client prefs utf8: {e}")))?;
        Ok(Some(s))
    }

    /// Encrypts and persists per-profile auto-update settings using the active profile's unique DEK
    /// with profile-bound AAD (never written to a shared plaintext file across accounts).
    pub async fn save_update_settings_json(
        &self,
        settings_json: &str,
        now: i64,
    ) -> Result<(), DaemonError> {
        let session = self.active.as_ref().ok_or(DaemonError::ProfileLocked)?;
        let aad = format!("rune.update_settings.v1:{}", session.profile_id);
        let raw = Zeroizing::new(settings_json.as_bytes().to_vec());
        let (nonce, ct) = session.dek.encrypt(&raw, aad.as_bytes())?;
        self.storage
            .save_encrypted_update_settings(session.profile_id, &nonce, &ct, now)
            .await
    }

    /// Loads and decrypts per-profile auto-update settings for the active unlocked profile only.
    pub async fn load_update_settings_json(&self) -> Result<Option<String>, DaemonError> {
        let session = self.active.as_ref().ok_or(DaemonError::ProfileLocked)?;
        let Some((nonce, ct)) = self
            .storage
            .load_encrypted_update_settings(session.profile_id)
            .await?
        else {
            return Ok(None);
        };
        let aad = format!("rune.update_settings.v1:{}", session.profile_id);
        let plain = Zeroizing::new(session.dek.decrypt(&nonce, &ct, aad.as_bytes())?);
        let s = String::from_utf8(plain.to_vec())
            .map_err(|e| DaemonError::InvalidState(format!("invalid update settings utf8: {e}")))?;
        Ok(Some(s))
    }

    /// Locks the active profile, zeroizing DEK, IdentityKey, SecretLayerKey, and all SuperSecret RAM buffers.
    pub fn lock_profile(&mut self) {
        self.session_epoch.fetch_add(1, Ordering::AcqRel);
        self.secret_epoch.fetch_add(1, Ordering::AcqRel);
        self.clear_all_super_secret_ram();
        if let Some(mut session) = self.active.take() {
            for (_, mut buf) in session.super_secret_sessions.drain() {
                buf.burn();
            }
            // Drop zeroizes dek, identity, vault_key, device, secret_key automatically.
        }
    }

    /// Instantly changes THIS device's local password (re-wraps 32-byte DEK only; never touches other devices).
    pub async fn change_local_password(
        &mut self,
        old_password: &str,
        new_password: &str,
    ) -> Result<(), DaemonError> {
        let profile_id = self
            .active
            .as_ref()
            .ok_or(DaemonError::ProfileLocked)?
            .profile_id;
        let row = self
            .storage
            .get_profile(profile_id)
            .await?
            .ok_or(DaemonError::ProfileNotFound)?;
        let mut lr = row.lock_record;
        let old_pw = Zeroizing::new(old_password.to_string());
        let new_pw = Zeroizing::new(new_password.to_string());
        let lr = tokio::task::spawn_blocking(move || {
            lr.change_password(&old_pw, &new_pw)?;
            Ok::<_, rune_core::CoreError>(lr)
        })
        .await
        .map_err(|e| DaemonError::InvalidState(format!("KDF task failed: {e}")))??;
        self.storage.update_lock_record(profile_id, &lr).await?;
        Ok(())
    }

    pub async fn set_duress_password(
        &mut self,
        primary_password: &str,
        duress_password: &str,
    ) -> Result<(), DaemonError> {
        let profile_id = self
            .active
            .as_ref()
            .ok_or(DaemonError::ProfileLocked)?
            .profile_id;
        let row = self
            .storage
            .get_profile(profile_id)
            .await?
            .ok_or(DaemonError::ProfileNotFound)?;
        let mut lr = row.lock_record;
        let prim = Zeroizing::new(primary_password.to_string());
        let dur = Zeroizing::new(duress_password.to_string());
        let lr = tokio::task::spawn_blocking(move || {
            lr.set_duress_password(&prim, &dur)?;
            Ok::<_, rune_core::CoreError>(lr)
        })
        .await
        .map_err(|e| DaemonError::InvalidState(format!("KDF task failed: {e}")))??;
        self.storage.update_lock_record(profile_id, &lr).await?;
        Ok(())
    }

    pub async fn update_wipe_policy(&mut self, policy: WipePolicy) -> Result<(), DaemonError> {
        if policy.max_wrong_attempts == Some(0) {
            return Err(DaemonError::InvalidState(
                "max_wrong_attempts must be None or >= 1".into(),
            ));
        }
        let profile_id = self
            .active
            .as_ref()
            .ok_or(DaemonError::ProfileLocked)?
            .profile_id;
        let mut row = self
            .storage
            .get_profile(profile_id)
            .await?
            .ok_or(DaemonError::ProfileNotFound)?;
        row.lock_record.wipe_policy = policy;
        self.storage
            .update_lock_record(profile_id, &row.lock_record)
            .await?;
        Ok(())
    }

    /// Encrypts and persists the OpenMLS state snapshot under the active profile's local DEK.
    pub async fn save_encrypted_mls_snapshot(
        &self,
        snapshot: &[u8],
        now: i64,
    ) -> Result<(), DaemonError> {
        let session = self.active.as_ref().ok_or(DaemonError::ProfileLocked)?;
        let mut aad = Vec::with_capacity(AAD_MLS_STATE.len() + 48);
        aad.extend_from_slice(AAD_MLS_STATE);
        aad.extend_from_slice(session.profile_id.as_bytes());
        aad.extend_from_slice(session.identity.rune_id().0.as_bytes());
        let (nonce, ct) = session.dek.encrypt(snapshot, &aad)?;
        self.storage
            .save_encrypted_mls_state(session.profile_id, &nonce, &ct, now)
            .await
    }

    /// Loads and decrypts the persisted OpenMLS state snapshot for the active profile.
    pub async fn load_encrypted_mls_snapshot(&self) -> Result<Option<Zeroizing<Vec<u8>>>, DaemonError> {
        let session = self.active.as_ref().ok_or(DaemonError::ProfileLocked)?;
        let Some((nonce, ct)) = self
            .storage
            .load_encrypted_mls_state(session.profile_id)
            .await?
        else {
            return Ok(None);
        };
        let mut aad = Vec::with_capacity(AAD_MLS_STATE.len() + 48);
        aad.extend_from_slice(AAD_MLS_STATE);
        aad.extend_from_slice(session.profile_id.as_bytes());
        aad.extend_from_slice(session.identity.rune_id().0.as_bytes());
        let plain = session.dek.decrypt(&nonce, &ct, &aad)?;
        Ok(Some(Zeroizing::new(plain)))
    }

    // -------------------------------------------------------------------------
    // Local `Secret` Layer (RAM-only Argon2id key) & `SuperSecret` RAM Sessions
    // -------------------------------------------------------------------------

    /// Records user activity timestamps to keep auto-lock timers fresh.
    pub fn touch_activity(&mut self, now: i64, secret_activity: bool) {
        if let Some(s) = self.active.as_mut() {
            s.last_activity_at = now;
            if secret_activity {
                s.last_secret_activity_at = now;
            }
        }
    }

    /// Evaluates `auto_lock_secs` and `secret_auto_lock_secs` inactivity timeouts.
    pub fn check_auto_lock(&mut self, now: i64) -> AutoLockOutcome {
        let Some(s) = self.active.as_ref() else {
            return AutoLockOutcome::None;
        };
        if let Some(limit) = s.social_graph.privacy_settings.auto_lock_secs
            && now.saturating_sub(s.last_activity_at) >= limit as i64
        {
            self.lock_profile();
            return AutoLockOutcome::ProfileLocked;
        }
        if s.secret_key.is_some()
            && let Some(limit) = s.social_graph.privacy_settings.secret_auto_lock_secs
            && now.saturating_sub(s.last_secret_activity_at) >= limit as i64
        {
            self.lock_secret_layer();
            return AutoLockOutcome::SecretLayerLocked;
        }
        AutoLockOutcome::None
    }

    pub async fn configure_secret_layer(&mut self, secret_password: &str) -> Result<(), DaemonError> {
        let profile_id = self
            .active
            .as_ref()
            .ok_or(DaemonError::ProfileLocked)?
            .profile_id;
        let pw = Zeroizing::new(secret_password.to_string());
        let kdf = self.kdf;
        let (cfg, key) = tokio::task::spawn_blocking(move || SecretLayerConfig::create(&pw, kdf))
            .await
            .map_err(|e| DaemonError::InvalidState(format!("KDF task failed: {e}")))??;
        self.storage
            .update_secret_config(profile_id, Some(&cfg))
            .await?;
        self.secret_epoch.fetch_add(1, Ordering::AcqRel);
        if let Some(session) = self.active.as_mut() {
            session.secret_key = Some(key);
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs() as i64)
                .unwrap_or(0);
            session.last_secret_activity_at = now;
        }
        Ok(())
    }

    pub async fn unlock_secret_layer(&mut self, secret_password: &str) -> Result<(), DaemonError> {
        let profile_id = self
            .active
            .as_ref()
            .ok_or(DaemonError::ProfileLocked)?
            .profile_id;
        let row = self
            .storage
            .get_profile(profile_id)
            .await?
            .ok_or(DaemonError::ProfileNotFound)?;
        let cfg = row.secret_config.ok_or_else(|| {
            DaemonError::InvalidState("secret layer password not configured yet".into())
        })?;
        let pw = Zeroizing::new(secret_password.to_string());
        let key = tokio::task::spawn_blocking(move || cfg.unlock(&pw))
            .await
            .map_err(|e| DaemonError::InvalidState(format!("KDF task failed: {e}")))?
            .map_err(|_| DaemonError::InvalidPassword)?;
        self.secret_epoch.fetch_add(1, Ordering::AcqRel);
        if let Some(s) = self.active.as_mut() {
            s.secret_key = Some(key);
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs() as i64)
                .unwrap_or(0);
            s.last_secret_activity_at = now;
        }
        Ok(())
    }

    pub fn lock_secret_layer(&mut self) {
        self.secret_epoch.fetch_add(1, Ordering::AcqRel);
        if let Some(s) = self.active.as_mut() {
            s.secret_key = None; // Zeroized on Drop
        }
    }

    /// Persists a message according to the 4-tier privacy rules (`msg_level >= chat_level`).
    /// `SuperSecret` messages are kept strictly in RAM and NEVER written to SQLite.
    #[allow(clippy::too_many_arguments)]
    pub async fn record_local_message(
        &mut self,
        scope_id: &str,
        channel_id: ChannelId,
        msg_id: MessageId,
        chat_level: PrivacyLevel,
        msg_level: PrivacyLevel,
        sender_pubkey: RuneId,
        body: &str,
        super_secret_peer: Option<RuneId>,
        now: i64,
    ) -> Result<(), DaemonError> {
        self.record_local_message_with_ttl(
            scope_id,
            channel_id,
            msg_id,
            chat_level,
            msg_level,
            sender_pubkey,
            body,
            super_secret_peer,
            now,
            None,
        )
        .await
    }

    /// Persists a message with optional TTL `expires_at` (`SuperSecret` stays strictly RAM-only).
    #[allow(clippy::too_many_arguments)]
    pub async fn record_local_message_with_ttl(
        &mut self,
        scope_id: &str,
        channel_id: ChannelId,
        msg_id: MessageId,
        chat_level: PrivacyLevel,
        msg_level: PrivacyLevel,
        sender_pubkey: RuneId,
        body: &str,
        super_secret_peer: Option<RuneId>,
        now: i64,
        expires_at: Option<i64>,
    ) -> Result<(), DaemonError> {
        validate_message_level(chat_level, msg_level)?;
        let session = self.active.as_mut().ok_or(DaemonError::ProfileLocked)?;

        match msg_level {
            PrivacyLevel::Common | PrivacyLevel::Shadow => {
                let aad = message_aad(
                    AAD_LOCAL_MSG,
                    &msg_id,
                    scope_id,
                    &channel_id,
                    &sender_pubkey,
                    msg_level,
                );
                let (nonce, ciphertext) = session.dek.encrypt(body.as_bytes(), &aad)?;
                self.storage
                    .put_message(
                        session.profile_id,
                        &StoredEncryptedMessage {
                            msg_id,
                            scope_id: scope_id.to_string(),
                            channel_id,
                            privacy_level: msg_level,
                            sender_pubkey,
                            nonce,
                            ciphertext,
                            created_at: now,
                            edited_at: None,
                            is_deleted: false,
                            expires_at,
                        },
                    )
                    .await
            }
            PrivacyLevel::Secret => {
                let sk = session
                    .secret_key
                    .as_ref()
                    .ok_or(DaemonError::SecretLayerLocked)?;
                let aad = message_aad(
                    AAD_SECRET_MSG,
                    &msg_id,
                    scope_id,
                    &channel_id,
                    &sender_pubkey,
                    PrivacyLevel::Secret,
                );
                let (nonce, ciphertext) = sk.encrypt(body.as_bytes(), &aad)?;
                self.storage
                    .put_message(
                        session.profile_id,
                        &StoredEncryptedMessage {
                            msg_id,
                            scope_id: scope_id.to_string(),
                            channel_id,
                            privacy_level: PrivacyLevel::Secret,
                            sender_pubkey,
                            nonce,
                            ciphertext,
                            created_at: now,
                            edited_at: None,
                            is_deleted: false,
                            expires_at,
                        },
                    )
                    .await
            }
            PrivacyLevel::SuperSecret => {
                let peer = super_secret_peer.ok_or_else(|| {
                    DaemonError::InvalidState("SuperSecret message requires peer RuneId".into())
                })?;
                session
                    .super_secret_sessions
                    .entry(peer)
                    .or_default()
                    .push(body.as_bytes().to_vec());
                if let Ok(mut ram_map) = self.super_secret_ram_msgs.write() {
                    let list = ram_map.entry(peer).or_default();
                    if list.len() >= 512 {
                        let mut oldest = list.remove(0);
                        oldest.body.zeroize();
                    }
                    list.push(DecryptedLocalMessage {
                        msg_id,
                        scope_id: scope_id.to_string(),
                        channel_id,
                        privacy_level: PrivacyLevel::SuperSecret,
                        sender_pubkey,
                        body: body.to_string(),
                        created_at: now,
                        edited_at: None,
                        is_deleted: false,
                        expires_at: None,
                    });
                }
                Ok(())
            }
        }
    }

    /// Physically deletes locally expired TTL messages from `messages` and `secret_messages`.
    pub async fn purge_expired_local_messages(&self, now: i64) -> Result<u64, DaemonError> {
        let session = self.active.as_ref().ok_or(DaemonError::ProfileLocked)?;
        self.storage
            .purge_expired_messages(session.profile_id, now)
            .await
    }

    /// Reads and decrypts a single message by ID (checking `messages`, and `secret_messages` if unlocked).
    pub async fn read_single_message_for_forward(
        &self,
        msg_id: &MessageId,
    ) -> Result<Option<DecryptedLocalMessage>, DaemonError> {
        let session = self.active.as_ref().ok_or(DaemonError::ProfileLocked)?;
        if let Some(r) = self.storage.get_message(session.profile_id, msg_id).await? {
            if r.is_deleted {
                return Ok(None);
            }
            let aad = message_aad(
                AAD_LOCAL_MSG,
                &r.msg_id,
                &r.scope_id,
                &r.channel_id,
                &r.sender_pubkey,
                r.privacy_level,
            );
            let plain = session.dek.decrypt(&r.nonce, &r.ciphertext, &aad)?;
            let body = String::from_utf8(plain)
                .map_err(|_| DaemonError::InvalidState("invalid UTF-8 in message".into()))?;
            return Ok(Some(DecryptedLocalMessage {
                msg_id: r.msg_id,
                scope_id: r.scope_id,
                channel_id: r.channel_id,
                privacy_level: r.privacy_level,
                sender_pubkey: r.sender_pubkey,
                body,
                created_at: r.created_at,
                edited_at: r.edited_at,
                is_deleted: r.is_deleted,
                expires_at: r.expires_at,
            }));
        }
        if let Some(r) = self
            .storage
            .get_secret_message(session.profile_id, msg_id)
            .await?
        {
            // Return metadata with PrivacyLevel::Secret so `validate_forward_allowed` rejects it!
            return Ok(Some(DecryptedLocalMessage {
                msg_id: r.msg_id,
                scope_id: r.scope_id,
                channel_id: r.channel_id,
                privacy_level: PrivacyLevel::Secret,
                sender_pubkey: r.sender_pubkey,
                body: String::new(),
                created_at: r.created_at,
                edited_at: r.edited_at,
                is_deleted: r.is_deleted,
                expires_at: r.expires_at,
            }));
        }
        Ok(None)
    }

    /// Searches local encrypted messages strictly in RAM (ZERO plaintext ever written to disk!).
    /// - `Common` & `Shadow` are decrypted with `DEK` in RAM.
    /// - `Secret` is searched ONLY when `include_secret == true` AND `secret_key` is unlocked.
    pub async fn search_local_messages(
        &self,
        query: &str,
        include_secret: bool,
        limit: u32,
        now: i64,
    ) -> Result<Vec<SearchHit>, DaemonError> {
        let session = self.active.as_ref().ok_or(DaemonError::ProfileLocked)?;
        let q = query.trim().to_lowercase();
        if q.is_empty() {
            return Ok(Vec::new());
        }
        let max_hits = limit.clamp(1, 200) as usize;
        if include_secret && session.secret_key.is_none() {
            return Err(DaemonError::SecretLayerLocked);
        }

        // Purge expired TTL messages before running search.
        let _ = self
            .storage
            .purge_expired_messages(session.profile_id, now)
            .await?;

        let mut hits = Vec::new();
        let rows = self
            .storage
            .list_all_active_messages(session.profile_id)
            .await?;
        for r in rows {
            if hits.len() >= max_hits {
                break;
            }
            if r.expires_at.is_some_and(|exp| exp <= now) || r.ciphertext.is_empty() {
                continue;
            }
            let aad = message_aad(
                AAD_LOCAL_MSG,
                &r.msg_id,
                &r.scope_id,
                &r.channel_id,
                &r.sender_pubkey,
                r.privacy_level,
            );
            let Ok(plain) = session.dek.decrypt(&r.nonce, &r.ciphertext, &aad) else {
                continue;
            };
            let Ok(body) = String::from_utf8(plain) else {
                continue;
            };
            if body.to_lowercase().contains(&q) {
                hits.push(SearchHit {
                    msg_id: r.msg_id,
                    scope_id: r.scope_id,
                    channel_id: r.channel_id,
                    privacy_level: r.privacy_level,
                    sender: r.sender_pubkey,
                    body,
                    created_at: r.created_at,
                });
            }
        }

        if include_secret && let Some(sk) = session.secret_key.as_ref() {
            let secret_rows = self
                .storage
                .list_all_active_secret_messages(session.profile_id)
                .await?;
            for r in secret_rows {
                if hits.len() >= max_hits {
                    break;
                }
                if r.expires_at.is_some_and(|exp| exp <= now) || r.ciphertext.is_empty() {
                    continue;
                }
                let aad = message_aad(
                    AAD_SECRET_MSG,
                    &r.msg_id,
                    &r.scope_id,
                    &r.channel_id,
                    &r.sender_pubkey,
                    PrivacyLevel::Secret,
                );
                let Ok(plain) = sk.decrypt(&r.nonce, &r.ciphertext, &aad) else {
                    continue;
                };
                let Ok(body) = String::from_utf8(plain) else {
                    continue;
                };
                if body.to_lowercase().contains(&q) {
                    hits.push(SearchHit {
                        msg_id: r.msg_id,
                        scope_id: r.scope_id,
                        channel_id: r.channel_id,
                        privacy_level: PrivacyLevel::Secret,
                        sender: r.sender_pubkey,
                        body,
                        created_at: r.created_at,
                    });
                }
            }
        }

        hits.sort_by_key(|a| std::cmp::Reverse(a.created_at));
        hits.truncate(max_hits);
        Ok(hits)
    }

    /// Edits a stored `Common`, `Shadow`, OR `Secret` message strictly if `editor_pubkey == original_sender`,
    /// preserving original `created_at` and setting `edited_at`.
    pub async fn edit_local_message(
        &mut self,
        scope_id: &str,
        channel_id: ChannelId,
        msg_id: MessageId,
        editor_pubkey: RuneId,
        new_body: &str,
        edited_at: i64,
    ) -> Result<bool, DaemonError> {
        let session = self.active.as_ref().ok_or(DaemonError::ProfileLocked)?;
        if let Some(existing) = self.storage.get_message(session.profile_id, &msg_id).await? {
            if existing.scope_id != scope_id
                || existing.channel_id != channel_id
                || existing.sender_pubkey != editor_pubkey
                || existing.is_deleted
            {
                return Ok(false);
            }
            let aad = message_aad(
                AAD_LOCAL_MSG,
                &msg_id,
                scope_id,
                &channel_id,
                &editor_pubkey,
                existing.privacy_level,
            );
            let (nonce, ciphertext) = session.dek.encrypt(new_body.as_bytes(), &aad)?;
            return self
                .storage
                .update_message_edit(
                    session.profile_id,
                    &msg_id,
                    &editor_pubkey,
                    &nonce,
                    &ciphertext,
                    edited_at,
                )
                .await;
        }
        // Check `secret_messages` when Secret layer is unlocked!
        if let Some(sk) = session.secret_key.as_ref()
            && let Some(existing) = self
                .storage
                .get_secret_message(session.profile_id, &msg_id)
                .await?
        {
            if existing.scope_id != scope_id
                || existing.channel_id != channel_id
                || existing.sender_pubkey != editor_pubkey
                || existing.is_deleted
            {
                return Ok(false);
            }
            let aad = message_aad(
                AAD_SECRET_MSG,
                &msg_id,
                scope_id,
                &channel_id,
                &editor_pubkey,
                PrivacyLevel::Secret,
            );
            let (nonce, ciphertext) = sk.encrypt(new_body.as_bytes(), &aad)?;
            return self
                .storage
                .update_secret_message_edit(
                    session.profile_id,
                    &msg_id,
                    &editor_pubkey,
                    &nonce,
                    &ciphertext,
                    edited_at,
                )
                .await;
        }
        Ok(false)
    }

    /// Marks a local message deleted and physically wipes its ciphertext from SQLite.
    pub async fn mark_local_message_deleted(
        &mut self,
        scope_id: &str,
        channel_id: ChannelId,
        msg_id: MessageId,
    ) -> Result<bool, DaemonError> {
        let session = self.active.as_ref().ok_or(DaemonError::ProfileLocked)?;
        self.storage
            .mark_message_deleted(session.profile_id, scope_id, &channel_id, &msg_id)
            .await
    }

    pub fn local_message_reader(&self) -> Option<LocalMessageReader> {
        let s = self.active.as_ref()?;
        Some(LocalMessageReader {
            storage: self.storage.clone(),
            profile_id: s.profile_id,
            my_id: s.identity.rune_id(),
            dek: s.dek.clone(),
            secret_key: s.secret_key.clone(),
            expected_session_epoch: self.session_epoch.load(Ordering::Acquire),
            session_epoch: Arc::clone(&self.session_epoch),
            expected_secret_epoch: self.secret_epoch.load(Ordering::Acquire),
            secret_epoch: Arc::clone(&self.secret_epoch),
            super_secret_ram_msgs: Arc::clone(&self.super_secret_ram_msgs),
        })
    }

    pub async fn read_decrypted_messages(
        &self,
        scope_id: &str,
        channel_id: &ChannelId,
    ) -> Result<Vec<DecryptedLocalMessage>, DaemonError> {
        let session = self.active.as_ref().ok_or(DaemonError::ProfileLocked)?;
        let rows = self
            .storage
            .list_messages(session.profile_id, scope_id, channel_id)
            .await?;
        let mut out = Vec::with_capacity(rows.len());
        for r in rows {
            let body = if r.is_deleted && r.ciphertext.is_empty() {
                String::new()
            } else {
                let aad = message_aad(
                    AAD_LOCAL_MSG,
                    &r.msg_id,
                    &r.scope_id,
                    &r.channel_id,
                    &r.sender_pubkey,
                    r.privacy_level,
                );
                let plain = session.dek.decrypt(&r.nonce, &r.ciphertext, &aad)?;
                String::from_utf8(plain)
                    .map_err(|_| DaemonError::InvalidState("invalid UTF-8 in message".into()))?
            };
            out.push(DecryptedLocalMessage {
                msg_id: r.msg_id,
                scope_id: r.scope_id,
                channel_id: r.channel_id,
                privacy_level: r.privacy_level,
                sender_pubkey: r.sender_pubkey,
                body,
                created_at: r.created_at,
                edited_at: r.edited_at,
                is_deleted: r.is_deleted,
                expires_at: r.expires_at,
            });
        }
        Ok(out)
    }

    pub async fn read_decrypted_secret_messages(
        &self,
        scope_id: &str,
        channel_id: &ChannelId,
    ) -> Result<Vec<DecryptedLocalMessage>, DaemonError> {
        let session = self.active.as_ref().ok_or(DaemonError::ProfileLocked)?;
        let sk = session
            .secret_key
            .as_ref()
            .ok_or(DaemonError::SecretLayerLocked)?;
        let rows = self
            .storage
            .list_secret_messages(session.profile_id, scope_id, channel_id)
            .await?;
        let mut out = Vec::with_capacity(rows.len());
        for r in rows {
            let body = if r.is_deleted && r.ciphertext.is_empty() {
                String::new()
            } else {
                let aad = message_aad(
                    AAD_SECRET_MSG,
                    &r.msg_id,
                    &r.scope_id,
                    &r.channel_id,
                    &r.sender_pubkey,
                    PrivacyLevel::Secret,
                );
                let plain = sk.decrypt(&r.nonce, &r.ciphertext, &aad)?;
                String::from_utf8(plain).map_err(|_| {
                    DaemonError::InvalidState("invalid UTF-8 in secret message".into())
                })?
            };
            out.push(DecryptedLocalMessage {
                msg_id: r.msg_id,
                scope_id: r.scope_id,
                channel_id: r.channel_id,
                privacy_level: PrivacyLevel::Secret,
                sender_pubkey: r.sender_pubkey,
                body,
                created_at: r.created_at,
                edited_at: r.edited_at,
                is_deleted: r.is_deleted,
                expires_at: r.expires_at,
            });
        }
        Ok(out)
    }

    /// Queues an offline-first outbound message in `outbox`.
    /// - `SuperSecret` is rejected (must only be sent live while peer is online).
    /// - `Shadow` / `Secret` are immediately sealed to `recipient_x25519` (Forward-Encrypted Outbox),
    ///   so even compromising this device cannot decrypt unsent wire packets; `Secret` local copies
    ///   are encrypted solely with the RAM-only `SecretLayerKey`.
    #[allow(clippy::too_many_arguments)]
    pub async fn enqueue_offline_message(
        &self,
        msg_id: MessageId,
        scope_id: &str,
        chat_level: PrivacyLevel,
        msg_level: PrivacyLevel,
        recipient: Option<(RuneId, X25519PublicKeyBytes)>,
        plaintext: &[u8],
        common_wire_ciphertext: Option<Vec<u8>>,
        now: i64,
    ) -> Result<(), DaemonError> {
        validate_message_level(chat_level, msg_level)?;
        let session = self.active.as_ref().ok_or(DaemonError::ProfileLocked)?;

        match msg_level {
            PrivacyLevel::SuperSecret => Err(DaemonError::SuperSecretNotPersistable),
            PrivacyLevel::Common => {
                let wire = common_wire_ciphertext.ok_or_else(|| {
                    DaemonError::InvalidState("Common outbox requires MLS ciphertext".into())
                })?;
                let (nonce, local_ct) = session.dek.encrypt(plaintext, AAD_OUTBOX_LOCAL)?;
                self.storage
                    .enqueue_outbox(
                        session.profile_id,
                        &StoredOutboxItem {
                            msg_id,
                            scope_id: scope_id.to_string(),
                            privacy_level: PrivacyLevel::Common,
                            recipient_pubkey: recipient.map(|(r, _)| r),
                            wire_payload: wire,
                            local_copy_nonce: nonce,
                            local_copy_ct: local_ct,
                            created_at: now,
                            attempts: 0,
                        },
                    )
                    .await
            }
            PrivacyLevel::Shadow => {
                let (peer_id, peer_x25519) = recipient.ok_or_else(|| {
                    DaemonError::InvalidState("Shadow outbox requires peer X25519 pubkey".into())
                })?;
                let sealed: SealedPeerPacket =
                    seal_for_peer(&peer_x25519, plaintext, AAD_SEALED_OUTBOX)?;
                let wire = postcard::to_allocvec(&sealed).map_err(|e| {
                    DaemonError::Proto(rune_proto::ProtoError::Serialization(e.to_string()))
                })?;
                let (nonce, local_ct) = session.dek.encrypt(plaintext, AAD_OUTBOX_LOCAL)?;
                self.storage
                    .enqueue_outbox(
                        session.profile_id,
                        &StoredOutboxItem {
                            msg_id,
                            scope_id: scope_id.to_string(),
                            privacy_level: PrivacyLevel::Shadow,
                            recipient_pubkey: Some(peer_id),
                            wire_payload: wire,
                            local_copy_nonce: nonce,
                            local_copy_ct: local_ct,
                            created_at: now,
                            attempts: 0,
                        },
                    )
                    .await
            }
            PrivacyLevel::Secret => {
                let sk = session
                    .secret_key
                    .as_ref()
                    .ok_or(DaemonError::SecretLayerLocked)?;
                let (peer_id, peer_x25519) = recipient.ok_or_else(|| {
                    DaemonError::InvalidState("Secret outbox requires peer X25519 pubkey".into())
                })?;
                let sealed = seal_for_peer(&peer_x25519, plaintext, AAD_SEALED_OUTBOX)?;
                let wire = postcard::to_allocvec(&sealed).map_err(|e| {
                    DaemonError::Proto(rune_proto::ProtoError::Serialization(e.to_string()))
                })?;
                let local_copy = encrypt_secret_local_copy(sk, plaintext)?;
                self.storage
                    .enqueue_outbox(
                        session.profile_id,
                        &StoredOutboxItem {
                            msg_id,
                            scope_id: scope_id.to_string(),
                            privacy_level: PrivacyLevel::Secret,
                            recipient_pubkey: Some(peer_id),
                            wire_payload: wire,
                            local_copy_nonce: local_copy.nonce,
                            local_copy_ct: local_copy.ciphertext,
                            created_at: now,
                            attempts: 0,
                        },
                    )
                    .await
            }
        }
    }

    pub fn decrypt_secret_outbox_local_copy(
        &self,
        item: &StoredOutboxItem,
    ) -> Result<Vec<u8>, DaemonError> {
        let session = self.active.as_ref().ok_or(DaemonError::ProfileLocked)?;
        let sk = session
            .secret_key
            .as_ref()
            .ok_or(DaemonError::SecretLayerLocked)?;
        let copy = rune_core::outbox::SecretLocalOutboxCopy {
            nonce: item.local_copy_nonce,
            ciphertext: item.local_copy_ct.clone(),
        };
        Ok(decrypt_secret_local_copy(sk, &copy)?)
    }

    pub fn burn_super_secret_session(&mut self, peer: &RuneId) {
        self.clear_super_secret_ram_for_peer(peer);
        if let Some(session) = self.active.as_mut()
            && let Some(mut buf) = session.super_secret_sessions.remove(peer)
        {
            buf.burn();
        }
    }

    // -------------------------------------------------------------------------
    // Account Deletion (Device-Only vs Global AccountTombstone) & Offline Self-Wipe
    // -------------------------------------------------------------------------

    /// Removes the account ONLY from this device: signs `DeviceRevocation` and purges local DB.
    pub async fn delete_from_this_device(
        &mut self,
        confirm_password: &str,
        now: i64,
    ) -> Result<DeviceRevocation, DaemonError> {
        let (profile_id, device_id) = {
            let s = self.active.as_ref().ok_or(DaemonError::ProfileLocked)?;
            (s.profile_id, s.device.device_id())
        };
        let row = self
            .storage
            .get_profile(profile_id)
            .await?
            .ok_or(DaemonError::ProfileNotFound)?;
        let pw = Zeroizing::new(confirm_password.to_string());
        let primary_slot = row.lock_record.primary_slot.clone();
        tokio::task::spawn_blocking(move || primary_slot.unwrap(&pw))
            .await
            .map_err(|e| DaemonError::InvalidState(format!("KDF task failed: {e}")))?
            .map_err(|_| DaemonError::InvalidPassword)?;

        let rev = {
            let s = self.active.as_ref().ok_or(DaemonError::ProfileLocked)?;
            sign_device_revocation(&s.identity, device_id, now)?
        };

        self.lock_profile();
        self.storage.purge_profile_completely(profile_id).await?;
        Ok(rev)
    }

    /// Permanently deletes a local profile from THIS device only (callable from the login screen
    /// without unlocking). Never issues an `AccountTombstone` or affects remote nodes/other devices.
    pub async fn delete_local_profile_unauthenticated(
        &mut self,
        profile_id: Uuid,
    ) -> Result<bool, DaemonError> {
        if self
            .active
            .as_ref()
            .is_some_and(|s| s.profile_id == profile_id)
        {
            self.lock_profile();
        }
        self.storage.purge_profile_completely(profile_id).await
    }

    /// Permanently deletes the account globally: signs `AccountTombstone`, persists it, and purges local DB.
    pub async fn delete_account_everywhere(
        &mut self,
        confirm_password: &str,
        now: i64,
    ) -> Result<AccountTombstone, DaemonError> {
        let profile_id = self
            .active
            .as_ref()
            .ok_or(DaemonError::ProfileLocked)?
            .profile_id;
        let row = self
            .storage
            .get_profile(profile_id)
            .await?
            .ok_or(DaemonError::ProfileNotFound)?;
        let pw = Zeroizing::new(confirm_password.to_string());
        let primary_slot = row.lock_record.primary_slot.clone();
        tokio::task::spawn_blocking(move || primary_slot.unwrap(&pw))
            .await
            .map_err(|e| DaemonError::InvalidState(format!("KDF task failed: {e}")))?
            .map_err(|_| DaemonError::InvalidPassword)?;

        let tombstone = {
            let s = self.active.as_ref().ok_or(DaemonError::ProfileLocked)?;
            sign_account_tombstone(&s.identity, now)?
        };

        self.lock_profile();
        self.storage.save_account_tombstone(&tombstone).await?;
        self.storage.purge_profile_completely(profile_id).await?;
        Ok(tombstone)
    }

    /// Verifies an incoming `AccountTombstone` received from a node/peer (e.g. when an offline device
    /// reconnects). If cryptographically valid and matches a local profile (even locked!), immediately
    /// triggers local self-wipe + `VACUUM`. Returns `true` if a local profile was wiped.
    pub async fn apply_incoming_account_tombstone(
        &mut self,
        tombstone: &AccountTombstone,
    ) -> Result<bool, DaemonError> {
        // Reject forged tombstones from malicious nodes before doing anything!
        verify_account_tombstone(tombstone)?;
        self.storage.save_account_tombstone(tombstone).await?;

        if let Some(active) = self.active.as_ref()
            && active.identity.rune_id() == tombstone.identity_pubkey
        {
            self.lock_profile();
        }

        if let Some(row) = self
            .storage
            .get_profile_by_rune_id(&tombstone.identity_pubkey)
            .await?
        {
            return self.storage.purge_profile_completely(row.profile_id).await;
        }
        Ok(false)
    }
}

/// Lock-free snapshot of the active profile's read handle (SQLite pool + zeroized-on-drop keys)
/// guarded by atomic `session_epoch` and `secret_epoch` counters so `LockProfile`, `LockSecretLayer`,
/// or `DuressWipe` NEVER leaks decrypted plaintext from an in-flight `ListMessages` read!
#[derive(Clone)]
pub struct LocalMessageReader {
    storage: DaemonStorage,
    profile_id: Uuid,
    my_id: RuneId,
    dek: DataEncryptionKey,
    secret_key: Option<SecretLayerKey>,
    expected_session_epoch: u64,
    session_epoch: Arc<AtomicU64>,
    expected_secret_epoch: u64,
    secret_epoch: Arc<AtomicU64>,
    super_secret_ram_msgs: Arc<RwLock<HashMap<RuneId, Vec<DecryptedLocalMessage>>>>,
}

impl LocalMessageReader {
    fn check_session_still_valid(&self) -> Result<(), DaemonError> {
        if self.session_epoch.load(Ordering::Acquire) != self.expected_session_epoch {
            return Err(DaemonError::ProfileLocked);
        }
        Ok(())
    }

    fn is_secret_still_valid(&self) -> bool {
        self.secret_key.is_some()
            && self.secret_epoch.load(Ordering::Acquire) == self.expected_secret_epoch
    }

    pub async fn read_hydrated_history(
        &self,
        scope_id: &str,
        channel_id: &ChannelId,
        include_secret: bool,
        now: i64,
        limit: Option<u32>,
        before_ts: Option<i64>,
    ) -> Result<Vec<rune_proto::HydratedMessage>, DaemonError> {
        self.check_session_still_valid()?;

        let rows = self
            .storage
            .list_messages_page(self.profile_id, scope_id, channel_id, limit, before_ts)
            .await?;
        let mut msgs = Vec::with_capacity(rows.len());
        for r in rows {
            if r.is_deleted || r.expires_at.is_some_and(|exp| exp <= now) {
                continue;
            }
            let body = if r.ciphertext.is_empty() {
                String::new()
            } else {
                let aad = message_aad(
                    AAD_LOCAL_MSG,
                    &r.msg_id,
                    &r.scope_id,
                    &r.channel_id,
                    &r.sender_pubkey,
                    r.privacy_level,
                );
                let plain = self.dek.decrypt(&r.nonce, &r.ciphertext, &aad)?;
                String::from_utf8(plain)
                    .map_err(|_| DaemonError::InvalidState("invalid UTF-8 in message".into()))?
            };
            msgs.push(DecryptedLocalMessage {
                msg_id: r.msg_id,
                scope_id: r.scope_id,
                channel_id: r.channel_id,
                privacy_level: r.privacy_level,
                sender_pubkey: r.sender_pubkey,
                body,
                created_at: r.created_at,
                edited_at: r.edited_at,
                is_deleted: r.is_deleted,
                expires_at: r.expires_at,
            });
        }

        if include_secret
            && self.is_secret_still_valid()
            && let Some(sk) = &self.secret_key
            && let Ok(sec_rows) = self
                .storage
                .list_secret_messages_page(self.profile_id, scope_id, channel_id, limit, before_ts)
                .await
        {
            for r in sec_rows {
                if r.is_deleted || r.expires_at.is_some_and(|exp| exp <= now) {
                    continue;
                }
                let body = if r.ciphertext.is_empty() {
                    String::new()
                } else {
                    let aad = message_aad(
                        AAD_SECRET_MSG,
                        &r.msg_id,
                        &r.scope_id,
                        &r.channel_id,
                        &r.sender_pubkey,
                        PrivacyLevel::Secret,
                    );
                    let plain = sk.decrypt(&r.nonce, &r.ciphertext, &aad)?;
                    String::from_utf8(plain).map_err(|_| {
                        DaemonError::InvalidState("invalid UTF-8 in secret message".into())
                    })?
                };
                msgs.push(DecryptedLocalMessage {
                    msg_id: r.msg_id,
                    scope_id: r.scope_id,
                    channel_id: r.channel_id,
                    privacy_level: PrivacyLevel::Secret,
                    sender_pubkey: r.sender_pubkey,
                    body,
                    created_at: r.created_at,
                    edited_at: r.edited_at,
                    is_deleted: r.is_deleted,
                    expires_at: r.expires_at,
                });
            }
        }

        // Also include strictly RAM-only active `SuperSecret` messages for this scope (survives WebView reload,
        // disappears permanently on lock/burn/process exit!).
        if let Ok(ram_map) = self.super_secret_ram_msgs.read() {
            for list in ram_map.values() {
                for m in list {
                    if m.scope_id == scope_id
                        && m.channel_id == *channel_id
                        && before_ts.is_none_or(|bts| m.created_at <= bts)
                    {
                        msgs.push(m.clone());
                    }
                }
            }
        }

        // Re-verify epoch AFTER all SQLite/decryption work! If profile or secret layer locked
        // mid-read, zeroize and refuse to return decrypted plaintext!
        if self.check_session_still_valid().is_err() {
            for m in &mut msgs {
                m.body.zeroize();
            }
            return Err(DaemonError::ProfileLocked);
        }
        if include_secret && self.secret_key.is_some() && !self.is_secret_still_valid() {
            for m in &mut msgs {
                if m.privacy_level == PrivacyLevel::Secret {
                    m.body.zeroize();
                }
            }
            msgs.retain(|m| m.privacy_level != PrivacyLevel::Secret);
        }

        let scope_receipts = self
            .storage
            .list_receipts_for_scope(self.profile_id, scope_id)
            .await
            .unwrap_or_default();
        let mut receipt_map: std::collections::HashMap<MessageId, rune_proto::ReceiptStatus> =
            std::collections::HashMap::new();
        let mut read_by_map: std::collections::HashMap<
            MessageId,
            Vec<rune_proto::MessageReadReceipt>,
        > = std::collections::HashMap::new();
        for r in scope_receipts {
            if r.by_pubkey == self.my_id {
                continue;
            }
            receipt_map
                .entry(r.msg_id)
                .and_modify(|cur| {
                    if matches!(r.status, rune_proto::ReceiptStatus::Read) {
                        *cur = rune_proto::ReceiptStatus::Read;
                    }
                })
                .or_insert(r.status);
            if matches!(r.status, rune_proto::ReceiptStatus::Read) {
                let list = read_by_map.entry(r.msg_id).or_default();
                if let Some(existing) = list.iter_mut().find(|item| item.by == r.by_pubkey) {
                    if r.updated_at > existing.at {
                        existing.at = r.updated_at;
                    }
                } else {
                    list.push(rune_proto::MessageReadReceipt {
                        by: r.by_pubkey,
                        status: r.status,
                        at: r.updated_at,
                    });
                }
            }
        }
        for list in read_by_map.values_mut() {
            list.sort_by_key(|item| item.at);
        }

        msgs.sort_by_key(|m| m.created_at);
        Ok(msgs
            .into_iter()
            .map(|m| {
                let receipt_status = receipt_map.get(&m.msg_id).copied();
                let read_by = read_by_map.remove(&m.msg_id).unwrap_or_default();
                rune_proto::HydratedMessage {
                    msg_id: m.msg_id,
                    scope_id: m.scope_id,
                    channel_id: m.channel_id,
                    privacy_level: m.privacy_level,
                    sender: m.sender_pubkey,
                    body: m.body,
                    created_at: m.created_at,
                    edited_at: m.edited_at,
                    is_deleted: m.is_deleted,
                    expires_at: m.expires_at,
                    receipt_status,
                    read_by,
                }
            })
            .collect())
    }
}
