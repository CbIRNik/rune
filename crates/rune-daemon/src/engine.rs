use std::{
    collections::{BTreeSet, HashMap},
    net::SocketAddr,
    time::{SystemTime, UNIX_EPOCH},
};

use iroh::EndpointAddr;
use openmls::prelude::MlsGroup;
use rand::{RngCore, rngs::OsRng};
use rune_core::{
    blob::{ExternalContentMeta, decrypt_blob, prepare_content_payload},
    guild::{
        NewGuildParams, create_genesis_guild_config, sign_envelope_delete,
        sign_guild_config_update, sign_invite_ticket, verify_genesis_guild_config,
        verify_guild_config_transition,
    },
    identity::{decrypt_vault_blob, encrypt_vault_blob},
    keys::SeedWordCount,
    lock::KdfParams,
    mls::{MlsClient, ProcessedMlsEvent},
    outbox::{SealedPeerPacket, open_from_peer, seal_for_peer},
};
use rune_proto::{
    BlobLocation, ChannelDef, ChannelId, ChannelKind, ChatPayload, ContentPayload,
    DEFAULT_INLINE_THRESHOLD_BYTES, DaemonEvent, Envelope, EnvelopeKind, ExternalBlobRef,
    FriendRecord, GuildConfig, GuildId, GuildMembershipRecord, GuildRuneLink, Hash32,
    HistoryVisibility, JoinPolicy, LargeFileStrategy, LocalProfileSummary, MessageId, NodeEndpoint,
    PrivacyLevel, RoleId, RolePermissions, RuneId, RuneLink, UserRuneLink, VaultSyncMode,
    validate_chat_level_transition, validate_message_level,
};
use tokio::sync::{broadcast, mpsc};
use uuid::Uuid;

use crate::{
    error::DaemonError,
    node_client::NodeHttpClient,
    p2p::{
        DaemonP2p, IncomingP2pEvent, PeerChatControlKind, PeerWireRequest, PeerWireResponse,
        sign_peer_burn, sign_peer_chat_control, sign_peer_dm,
    },
    profile::{
        AAD_SEALED_OUTBOX, CreatedAccount, DecryptedLocalMessage, ProfileManager,
        ProfileUnlockResult,
    },
    storage::DaemonStorage,
};

const AAD_COMMON_MAILBOX_DM: &[u8] = b"rune:v1:common-mailbox-dm";
const MAX_PENDING_SECRET_INBOX: usize = 512;

/// Authenticated guild invite extracted from the user's blind Mailbox.
#[derive(Clone, Debug)]
pub struct IncomingGuildWelcome {
    pub sender: RuneId,
    pub guild_id: GuildId,
    pub primary_node: NodeEndpoint,
    pub welcome_bytes: Vec<u8>,
}

/// Envelope placed inside a blind `Mailbox` for offline `Common` DMs or MLS `Welcome` delivery.
#[derive(serde::Serialize, serde::Deserialize)]
enum MailboxWirePayload {
    CommonDm {
        msg_id: MessageId,
        body: String,
        created_at: i64,
    },
    GuildWelcome {
        guild_id: GuildId,
        primary_node: NodeEndpoint,
        welcome_bytes: Vec<u8>,
    },
}

/// Complete high-level `rune-daemon` runtime engine combining:
/// - `ProfileManager` (local lock, SQLite, 4-tier privacy, Outbox, Duress/Wipe, Tombstones)
/// - `MlsClient` + active `MlsGroup`s (OpenMLS RFC 9420)
/// - `NodeHttpClient` (blind `rune-node` sync, GuildConfig, Blobs, Mailbox, Vault)
/// - `DaemonP2p` (`iroh` QUIC direct P2P for `Shadow`/`Secret`/`SuperSecret` DMs & P2P blobs)
pub struct DaemonEngine {
    profiles: ProfileManager,
    node_client: NodeHttpClient,
    mls: Option<MlsClient>,
    mls_groups: HashMap<GuildId, MlsGroup>,
    p2p: Option<DaemonP2p>,
    p2p_rx: Option<mpsc::Receiver<IncomingP2pEvent>>,
    /// Still-sealed `PrivacyLevel::Secret` P2P messages that arrived while the local `Secret` layer
    /// was locked; decrypted & persisted only after the user unlocks their `Secret` password.
    pending_secret_inbox: Vec<IncomingP2pEvent>,
    /// Pending outgoing DM chat creation invites (`peer -> proposed chat_level`).
    outgoing_dm_invites: HashMap<RuneId, PrivacyLevel>,
    /// Pending incoming DM chat creation invites awaiting user acceptance (`peer -> proposed chat_level`).
    incoming_dm_invites: HashMap<RuneId, PrivacyLevel>,
    /// Pending outgoing chat privacy downgrades (`peer -> (from_level, to_level)`).
    outgoing_downgrades: HashMap<RuneId, (PrivacyLevel, PrivacyLevel)>,
    /// Pending incoming chat privacy downgrades awaiting user acceptance (`peer -> (from_level, to_level)`).
    incoming_downgrades: HashMap<RuneId, (PrivacyLevel, PrivacyLevel)>,
    peer_addrs: HashMap<RuneId, EndpointAddr>,
    p2p_bind_addr: Option<SocketAddr>,
    events_tx: broadcast::Sender<DaemonEvent>,
}

impl DaemonEngine {
    pub fn new(
        storage: DaemonStorage,
        kdf: KdfParams,
        p2p_bind_addr: Option<SocketAddr>,
    ) -> Self {
        let (events_tx, _) = broadcast::channel(256);
        Self {
            profiles: ProfileManager::new(storage, kdf),
            node_client: NodeHttpClient::new(),
            mls: None,
            mls_groups: HashMap::new(),
            p2p: None,
            p2p_rx: None,
            pending_secret_inbox: Vec::new(),
            outgoing_dm_invites: HashMap::new(),
            incoming_dm_invites: HashMap::new(),
            outgoing_downgrades: HashMap::new(),
            incoming_downgrades: HashMap::new(),
            peer_addrs: HashMap::new(),
            p2p_bind_addr,
            events_tx,
        }
    }

    pub fn subscribe_events(&self) -> broadcast::Receiver<DaemonEvent> {
        self.events_tx.subscribe()
    }

    pub fn profiles(&self) -> &ProfileManager {
        &self.profiles
    }

    pub fn profiles_mut(&mut self) -> &mut ProfileManager {
        &mut self.profiles
    }

    pub fn p2p_addr(&self) -> Option<EndpointAddr> {
        self.p2p.as_ref().map(|p| p.endpoint_addr())
    }

    pub fn register_peer_addr(&mut self, peer: RuneId, addr: EndpointAddr) {
        self.peer_addrs.insert(peer, addr);
    }

    async fn persist_mls_state(&self) -> Result<(), DaemonError> {
        if let Some(mls) = self.mls.as_ref() {
            let snapshot = mls.export_snapshot()?;
            self.profiles
                .save_encrypted_mls_snapshot(&snapshot, unix_now())
                .await?;
        }
        Ok(())
    }

    async fn start_session_subsystems(&mut self) -> Result<(), DaemonError> {
        let (rune_id, device_id, dev_copy, guild_ids) = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            let (ed, x) = s.device.to_secret_bytes();
            let gids: Vec<GuildId> = s.social_graph.guilds.keys().copied().collect();
            (
                s.identity.rune_id(),
                s.device.device_id(),
                rune_core::keys::DeviceKeyPair::from_bytes(ed, x),
                gids,
            )
        };

        self.mls_groups.clear();
        if let Some(raw_mls) = self.profiles.load_encrypted_mls_snapshot().await? {
            let mls = MlsClient::import_snapshot(&raw_mls)?;
            for gid in guild_ids {
                if let Some(group) = mls.load_group(gid.0.as_bytes())? {
                    self.mls_groups.insert(gid, group);
                }
            }
            self.mls = Some(mls);
        } else {
            self.mls = Some(MlsClient::new(rune_id, device_id)?);
            self.persist_mls_state().await?;
        }

        if let Some(old_p2p) = self.p2p.take() {
            old_p2p.shutdown().await;
        }
        let (p2p, rx) = DaemonP2p::bind(rune_id, &dev_copy, self.p2p_bind_addr, vec![]).await?;
        self.p2p = Some(p2p);
        self.p2p_rx = Some(rx);
        Ok(())
    }

    async fn stop_session_subsystems(&mut self) {
        self.mls = None;
        self.mls_groups.clear();
        self.p2p_rx = None;
        self.pending_secret_inbox.clear();
        self.outgoing_dm_invites.clear();
        self.incoming_dm_invites.clear();
        self.outgoing_downgrades.clear();
        self.incoming_downgrades.clear();
        if let Some(p2p) = self.p2p.take() {
            p2p.shutdown().await;
        }
    }

    /// Handles `RemoteAccountDeleted(Some(tombstone))` from any node call by cryptographically
    /// verifying the `AccountTombstone` and executing an immediate local self-wipe!
    async fn handle_node_result<T>(&mut self, res: Result<T, DaemonError>) -> Result<T, DaemonError> {
        match res {
            Ok(v) => Ok(v),
            Err(DaemonError::RemoteAccountDeleted(Some(ts))) => {
                if self.profiles.apply_incoming_account_tombstone(&ts).await? {
                    self.stop_session_subsystems().await;
                    let _ = self.events_tx.send(DaemonEvent::AccountWiped {
                        reason: "verified AccountTombstone received from node".into(),
                    });
                }
                Err(DaemonError::AccountTombstoned)
            }
            Err(other) => Err(other),
        }
    }

    // -------------------------------------------------------------------------
    // Profile Lifecycle
    // -------------------------------------------------------------------------

    pub async fn list_visible_profiles(&self) -> Result<Vec<LocalProfileSummary>, DaemonError> {
        self.profiles.list_visible_profiles().await
    }

    pub async fn create_account(
        &mut self,
        display_name: impl Into<String>,
        local_password: &str,
        hidden: bool,
        words: SeedWordCount,
        device_label: impl Into<String>,
    ) -> Result<CreatedAccount, DaemonError> {
        let created = self
            .profiles
            .create_account(display_name, local_password, hidden, words, device_label, unix_now())
            .await?;
        self.start_session_subsystems().await?;
        let _ = self.events_tx.send(DaemonEvent::AccountCreated {
            profile_id: created.profile_id,
            rune_id: created.rune_id,
            mnemonic: created.mnemonic.clone(),
        });
        Ok(created)
    }

    pub async fn recover_from_seed(
        &mut self,
        mnemonic: &str,
        display_name: impl Into<String>,
        local_password: &str,
        hidden: bool,
        device_label: impl Into<String>,
        vault_node: Option<&NodeEndpoint>,
    ) -> Result<(Uuid, RuneId), DaemonError> {
        let (pid, rune_id, _cert) = self
            .profiles
            .recover_from_seed(mnemonic, display_name, local_password, hidden, device_label, unix_now())
            .await?;
        self.start_session_subsystems().await?;

        if let Some(node) = vault_node {
            let _ = self.restore_vault_from_node(node).await?;
        }
        Ok((pid, rune_id))
    }

    pub async fn unlock_profile(
        &mut self,
        profile_id: Option<Uuid>,
        password: &str,
    ) -> Result<ProfileUnlockResult, DaemonError> {
        let res = self.profiles.unlock_profile(profile_id, password).await?;
        match &res {
            ProfileUnlockResult::Unlocked {
                profile_id,
                rune_id,
                display_name,
            } => {
                self.start_session_subsystems().await?;
                let _ = self.events_tx.send(DaemonEvent::ProfileUnlocked {
                    profile_id: *profile_id,
                    rune_id: *rune_id,
                    display_name: display_name.clone(),
                });
            }
            ProfileUnlockResult::DuressWiped { .. } => {
                self.stop_session_subsystems().await;
                let _ = self.events_tx.send(DaemonEvent::AccountWiped {
                    reason: "duress wipe".into(),
                });
            }
            ProfileUnlockResult::MaxAttemptsWiped { .. } => {
                self.stop_session_subsystems().await;
                let _ = self.events_tx.send(DaemonEvent::AccountWiped {
                    reason: "max wrong password attempts".into(),
                });
            }
            ProfileUnlockResult::InvalidPassword { .. } => {}
        }
        Ok(res)
    }

    pub async fn lock_profile(&mut self) {
        self.profiles.lock_profile();
        self.stop_session_subsystems().await;
        let _ = self.events_tx.send(DaemonEvent::ProfileLocked);
    }

    pub async fn delete_from_this_device(
        &mut self,
        confirm_password: &str,
    ) -> Result<(), DaemonError> {
        let _rev = self
            .profiles
            .delete_from_this_device(confirm_password, unix_now())
            .await?;
        self.stop_session_subsystems().await;
        let _ = self.events_tx.send(DaemonEvent::AccountWiped {
            reason: "account deleted from this device".into(),
        });
        Ok(())
    }

    pub async fn delete_account_everywhere(
        &mut self,
        confirm_password: &str,
        nodes_to_notify: &[NodeEndpoint],
    ) -> Result<(), DaemonError> {
        let tombstone = self
            .profiles
            .delete_account_everywhere(confirm_password, unix_now())
            .await?;
        self.stop_session_subsystems().await;
        for node in nodes_to_notify {
            let _ = self.node_client.submit_tombstone(node, &tombstone).await;
        }
        let _ = self.events_tx.send(DaemonEvent::AccountWiped {
            reason: "account deleted globally".into(),
        });
        Ok(())
    }

    // -------------------------------------------------------------------------
    // Friends, Contact Runes, and Vault Sync
    // -------------------------------------------------------------------------

    pub fn generate_contact_rune(&self, routing_hints: Vec<NodeEndpoint>) -> Result<String, DaemonError> {
        let s = self
            .profiles
            .active_session()
            .ok_or(DaemonError::ProfileLocked)?;
        let mut friend_token = [0u8; 16];
        OsRng.fill_bytes(&mut friend_token);
        let link = RuneLink::User(UserRuneLink {
            identity_pubkey: s.identity.rune_id(),
            x25519_pubkey: s.device.x25519_public(),
            display_name: Some(s.display_name.clone()),
            routing_hints,
            friend_token,
            node_access_ticket: None,
        });
        Ok(link.encode()?)
    }

    pub async fn add_friend_from_rune(
        &mut self,
        link: &str,
        peer_p2p_addr: Option<EndpointAddr>,
    ) -> Result<RuneId, DaemonError> {
        let parsed = RuneLink::decode(link)?;
        let RuneLink::User(u) = parsed else {
            return Err(DaemonError::InvalidState("expected rune://user/... link".into()));
        };
        let friend_id = u.identity_pubkey;
        {
            let s = self
                .profiles
                .active_session_mut()
                .ok_or(DaemonError::ProfileLocked)?;
            s.social_graph.friends.insert(
                friend_id,
                FriendRecord {
                    rune_id: friend_id,
                    x25519_pubkey: Some(u.x25519_pubkey),
                    display_name: u.display_name.unwrap_or_else(|| friend_id.short_display("user")),
                    petname: None,
                    routing_hints: u.routing_hints,
                    chat_level: PrivacyLevel::Common,
                    added_at: unix_now(),
                },
            );
        }
        self.profiles.save_active_social_graph(unix_now()).await?;
        if let Some(addr) = peer_p2p_addr {
            self.peer_addrs.insert(friend_id, addr);
        }
        Ok(friend_id)
    }

    async fn send_peer_chat_control(
        &self,
        peer: &RuneId,
        control: PeerChatControlKind,
    ) -> Result<(), DaemonError> {
        let p2p = self.p2p.as_ref().ok_or(DaemonError::PeerOffline)?;
        let addr = self
            .peer_addrs
            .get(peer)
            .cloned()
            .ok_or(DaemonError::PeerOffline)?;
        let now = unix_now();
        let (my_id, sig) = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            (
                s.identity.rune_id(),
                sign_peer_chat_control(&s.identity, peer, control, now)?,
            )
        };
        let resp = p2p
            .send_request(
                addr,
                &PeerWireRequest::ChatControl {
                    sender_rune_id: my_id,
                    recipient_rune_id: *peer,
                    control,
                    timestamp: now,
                    signature: sig,
                },
            )
            .await?;
        if !matches!(resp, PeerWireResponse::Ack) {
            return Err(DaemonError::PeerOffline);
        }
        Ok(())
    }

    /// Initiates a new DM chat with a friend at a unified agreed `chat_level`.
    /// Once the peer accepts via `accept_dm_chat`, BOTH peers share the exact same `chat_level`.
    pub async fn create_dm_chat(
        &mut self,
        peer: &RuneId,
        chat_level: PrivacyLevel,
    ) -> Result<(), DaemonError> {
        {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            if !s.social_graph.friends.contains_key(peer) {
                return Err(DaemonError::InvalidState("friend not found".into()));
            }
            if chat_level == PrivacyLevel::Secret && s.secret_key.is_none() {
                return Err(DaemonError::SecretLayerLocked);
            }
        }
        self.send_peer_chat_control(peer, PeerChatControlKind::InviteChat { chat_level })
            .await?;
        self.outgoing_dm_invites.insert(*peer, chat_level);
        Ok(())
    }

    /// Accepts a friend's DM chat invite so BOTH sides synchronously activate the exact same `chat_level`.
    pub async fn accept_dm_chat(
        &mut self,
        peer: &RuneId,
        chat_level: PrivacyLevel,
    ) -> Result<(), DaemonError> {
        if self.incoming_dm_invites.get(peer) != Some(&chat_level) {
            return Err(DaemonError::InvalidState(
                "no matching pending DM chat invite from this peer".into(),
            ));
        }
        {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            if chat_level == PrivacyLevel::Secret && s.secret_key.is_none() {
                return Err(DaemonError::SecretLayerLocked);
            }
        }
        self.send_peer_chat_control(peer, PeerChatControlKind::AcceptChat { chat_level })
            .await?;
        self.incoming_dm_invites.remove(peer);
        self.apply_agreed_chat_level(peer, chat_level).await
    }

    /// Proposes lowering a shared DM chat's privacy level (`Secret -> Shadow -> Common`).
    /// Raising privacy or altering `SuperSecret` is strictly forbidden (`InvalidChatPrivacyTransition`).
    /// Takes effect on BOTH sides only after the peer confirms via `accept_chat_downgrade`.
    pub async fn propose_chat_downgrade(
        &mut self,
        peer: &RuneId,
        new_level: PrivacyLevel,
    ) -> Result<(), DaemonError> {
        let current = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            let current = s
                .social_graph
                .friends
                .get(peer)
                .ok_or_else(|| DaemonError::InvalidState("friend not found".into()))?
                .chat_level;
            validate_chat_level_transition(current, new_level)?;
            if current == PrivacyLevel::Secret
                && new_level < PrivacyLevel::Secret
                && s.secret_key.is_none()
            {
                return Err(DaemonError::SecretLayerLocked);
            }
            current
        };
        if current == new_level {
            return Ok(());
        }
        self.send_peer_chat_control(
            peer,
            PeerChatControlKind::ProposeDowngrade {
                from_level: current,
                to_level: new_level,
            },
        )
        .await?;
        self.outgoing_downgrades.insert(*peer, (current, new_level));
        Ok(())
    }

    /// Accepts a peer's pending chat privacy downgrade proposal so BOTH sides lower `chat_level`
    /// synchronously (old messages keep their original stronger privacy & storage).
    pub async fn accept_chat_downgrade(
        &mut self,
        peer: &RuneId,
        new_level: PrivacyLevel,
    ) -> Result<(), DaemonError> {
        let current = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            let current = s
                .social_graph
                .friends
                .get(peer)
                .ok_or_else(|| DaemonError::InvalidState("friend not found".into()))?
                .chat_level;
            if self.incoming_downgrades.get(peer) != Some(&(current, new_level)) {
                return Err(DaemonError::InvalidState(
                    "no matching pending downgrade proposal from this peer".into(),
                ));
            }
            validate_chat_level_transition(current, new_level)?;
            if current == PrivacyLevel::Secret
                && new_level < PrivacyLevel::Secret
                && s.secret_key.is_none()
            {
                return Err(DaemonError::SecretLayerLocked);
            }
            current
        };
        self.send_peer_chat_control(
            peer,
            PeerChatControlKind::AcceptDowngrade {
                from_level: current,
                to_level: new_level,
            },
        )
        .await?;
        self.incoming_downgrades.remove(peer);
        self.apply_agreed_chat_level(peer, new_level).await
    }

    async fn apply_agreed_chat_level(
        &mut self,
        peer: &RuneId,
        new_level: PrivacyLevel,
    ) -> Result<(), DaemonError> {
        if new_level == PrivacyLevel::SuperSecret {
            let s = self
                .profiles
                .active_session_mut()
                .ok_or(DaemonError::ProfileLocked)?;
            s.super_secret_sessions.entry(*peer).or_default();
        } else {
            {
                let s = self
                    .profiles
                    .active_session_mut()
                    .ok_or(DaemonError::ProfileLocked)?;
                let f = s
                    .social_graph
                    .friends
                    .get_mut(peer)
                    .ok_or_else(|| DaemonError::InvalidState("friend not found".into()))?;
                f.chat_level = new_level;
            }
            self.profiles.save_active_social_graph(unix_now()).await?;
        }
        let _ = self.events_tx.send(DaemonEvent::ChatPrivacyChanged {
            peer: *peer,
            new_level,
        });
        Ok(())
    }

    /// Registers a known public/private node in `SocialGraph` (used for `AutoPublicNode` heavy files & vaults).
    pub async fn add_known_node(&mut self, node: NodeEndpoint) -> Result<(), DaemonError> {
        {
            let s = self
                .profiles
                .active_session_mut()
                .ok_or(DaemonError::ProfileLocked)?;
            if !s
                .social_graph
                .known_nodes
                .iter()
                .any(|n| n.node_id == node.node_id)
            {
                s.social_graph.known_nodes.push(node);
            }
        }
        self.profiles.save_active_social_graph(unix_now()).await
    }

    pub async fn sync_vault_to_node(&mut self, node: &NodeEndpoint) -> Result<(), DaemonError> {
        let blob = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            encrypt_vault_blob(&s.identity, &s.vault_key, &s.social_graph)?
        };
        let res = self.node_client.put_vault(node, &blob, None).await;
        self.handle_node_result(res).await
    }

    /// Replicates the encrypted Profile Vault according to `SocialGraph.vault_config`
    /// (`ManualOnly`, `AutoPublicOnly`, or `AutoAndManual`). Returns the number of synced replicas.
    pub async fn sync_vault_according_to_config(&mut self) -> Result<usize, DaemonError> {
        let (vault_cfg, known_nodes, blob) = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            let blob = encrypt_vault_blob(&s.identity, &s.vault_key, &s.social_graph)?;
            (
                s.social_graph.vault_config.clone(),
                s.social_graph.known_nodes.clone(),
                blob,
            )
        };

        let mut targets: Vec<NodeEndpoint> = Vec::new();
        if matches!(
            vault_cfg.mode,
            VaultSyncMode::Manual | VaultSyncMode::AutoAndManual
        ) {
            for n in vault_cfg.manual_nodes {
                if !targets.iter().any(|t| t.node_id == n.node_id) {
                    targets.push(n);
                }
            }
        }

        if matches!(
            vault_cfg.mode,
            VaultSyncMode::Auto | VaultSyncMode::AutoAndManual
        ) {
            let mut auto_added = 0usize;
            let limit = vault_cfg.auto_replica_count as usize;
            for cand in known_nodes {
                if auto_added >= limit {
                    break;
                }
                if targets.iter().any(|t| t.node_id == cand.node_id) {
                    continue;
                }
                if let Ok(info) = self.node_client.get_info(&cand).await
                    && info.allow_public_vaults
                {
                    targets.push(cand);
                    auto_added += 1;
                }
            }
        }

        let mut synced = 0usize;
        for target in &targets {
            let res = self.node_client.put_vault(target, &blob, None).await;
            match self.handle_node_result(res).await {
                Ok(()) => synced += 1,
                Err(DaemonError::AccountTombstoned) => return Err(DaemonError::AccountTombstoned),
                Err(_) => {}
            }
        }
        Ok(synced)
    }

    pub async fn restore_vault_from_node(&mut self, node: &NodeEndpoint) -> Result<bool, DaemonError> {
        let (owner, res) = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            let owner = s.identity.rune_id();
            let res = self
                .node_client
                .get_vault(node, &owner, Some(&s.identity), None)
                .await;
            (owner, res)
        };
        let _ = owner;
        let Some(blob) = self.handle_node_result(res).await? else {
            return Ok(false);
        };
        let graph = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            decrypt_vault_blob(&s.vault_key, &blob)?
        };
        {
            let s = self
                .profiles
                .active_session_mut()
                .ok_or(DaemonError::ProfileLocked)?;
            s.social_graph = graph;
        }
        self.profiles.save_active_social_graph(unix_now()).await?;
        Ok(true)
    }

    // -------------------------------------------------------------------------
    // Guilds (GuildConfig + OpenMLS + E2EE Chat + Edit/Delete + Files)
    // -------------------------------------------------------------------------

    pub async fn publish_my_key_package(&mut self, node: &NodeEndpoint) -> Result<(), DaemonError> {
        let kp_bytes = self
            .mls
            .as_ref()
            .ok_or(DaemonError::ProfileLocked)?
            .generate_key_package()?;
        let res = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            self.node_client
                .upload_key_package(node, &s.identity, s.device.device_id().0, kp_bytes, None)
                .await
        };
        self.handle_node_result(res).await?;
        self.persist_mls_state().await
    }

    pub async fn create_guild(
        &mut self,
        name: impl Into<String>,
        primary_node: NodeEndpoint,
        join_policy: JoinPolicy,
        history_visibility: HistoryVisibility,
    ) -> Result<(GuildConfig, ChannelId), DaemonError> {
        let now = unix_now();
        let (_gkp, cfg) = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            create_genesis_guild_config(
                &s.identity,
                NewGuildParams {
                    name: name.into(),
                    description: String::new(),
                    primary_node: primary_node.clone(),
                    backup_nodes: vec![],
                    join_policy,
                    history_visibility,
                    max_file_size_bytes: 25 * 1024 * 1024,
                    now,
                },
            )?
        };

        let res = self
            .node_client
            .submit_guild_config(&primary_node, &cfg, None)
            .await;
        let saved_cfg = self.handle_node_result(res).await?;

        let mls = self.mls.as_ref().ok_or(DaemonError::ProfileLocked)?;
        let group = mls.create_group(saved_cfg.guild_id.0.as_bytes())?;
        let gi_bytes = mls.export_group_info(&group)?;
        let epoch = group.epoch().as_u64();

        let gi_res = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            self.node_client
                .put_mls_group_info(&primary_node, &s.identity, &saved_cfg.guild_id, epoch, gi_bytes)
                .await
        };
        self.handle_node_result(gi_res).await?;

        self.mls_groups.insert(saved_cfg.guild_id, group);
        let default_channel = *saved_cfg
            .channels
            .keys()
            .next()
            .ok_or_else(|| DaemonError::InvalidState("genesis guild missing default channel".into()))?;

        let pid = self
            .profiles
            .active_session()
            .ok_or(DaemonError::ProfileLocked)?
            .profile_id;
        self.profiles
            .storage()
            .save_guild_config(pid, &saved_cfg)
            .await?;
        {
            let s = self
                .profiles
                .active_session_mut()
                .ok_or(DaemonError::ProfileLocked)?;
            s.social_graph.guilds.insert(
                saved_cfg.guild_id,
                GuildMembershipRecord {
                    guild_id: saved_cfg.guild_id,
                    primary_node,
                    backup_nodes: vec![],
                    joined_at: now,
                },
            );
        }
        self.profiles.save_active_social_graph(now).await?;
        self.persist_mls_state().await?;
        Ok((saved_cfg, default_channel))
    }

    /// Invites a member to a guild: updates `GuildConfig`, claims their `KeyPackage` from the node,
    /// performs MLS `add_members`, publishes `MlsCommit` + updated `GroupInfo`, and delivers `Welcome`
    /// encrypted to their Mailbox!
    pub async fn invite_member_to_guild(
        &mut self,
        guild_id: &GuildId,
        member: &RuneId,
        role_id: RoleId,
    ) -> Result<Vec<u8>, DaemonError> {
        let pid = self
            .profiles
            .active_session()
            .ok_or(DaemonError::ProfileLocked)?
            .profile_id;
        let prev_cfg = self
            .profiles
            .storage()
            .load_latest_guild_config(pid, guild_id)
            .await?
            .ok_or_else(|| DaemonError::InvalidState("guild config not cached".into()))?;
        let node = prev_cfg.primary_node.clone();

        // 1. Update & sign GuildConfig v+1 granting the member's role.
        let mut next_draft = prev_cfg.clone();
        next_draft
            .member_roles
            .entry(*member)
            .or_insert_with(BTreeSet::new)
            .insert(role_id);
        let next_cfg = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            sign_guild_config_update(&prev_cfg, next_draft, &s.identity)?
        };
        let cfg_res = self.node_client.submit_guild_config(&node, &next_cfg, None).await;
        let saved_cfg = self.handle_node_result(cfg_res).await?;
        self.profiles
            .storage()
            .save_guild_config(pid, &saved_cfg)
            .await?;

        // 2. Claim member's single-use KeyPackage from node.
        let kp_res = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            self.node_client
                .claim_key_package(&node, &s.identity, member, None)
                .await
        };
        let member_kp = self.handle_node_result(kp_res).await?;

        // 3. MLS add_members -> Commit + Welcome + updated GroupInfo.
        let mls = self.mls.as_ref().ok_or(DaemonError::ProfileLocked)?;
        let group = self
            .mls_groups
            .get_mut(guild_id)
            .ok_or_else(|| DaemonError::InvalidState("MLS group not loaded".into()))?;
        let bundle = mls.add_members(group, &[member_kp])?;
        let new_epoch = group.epoch().as_u64();

        // 4. Broadcast Commit envelope & update GroupInfo on node.
        let my_id = self
            .profiles
            .active_session()
            .ok_or(DaemonError::ProfileLocked)?
            .identity
            .rune_id();
        let env = Envelope {
            guild_id: *guild_id,
            seq: 0,
            msg_id: MessageId::new(),
            prev_hash: Hash32::ZERO,
            sender_pubkey: my_id,
            mls_epoch: new_epoch,
            kind: EnvelopeKind::MlsCommit,
            ciphertext: bundle.commit_bytes,
            created_at: unix_now(),
        };
        let env_res = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            self.node_client.submit_envelope(&node, &s.identity, &env).await
        };
        let saved_env = self.handle_node_result(env_res).await?;
        self.profiles.storage().cache_envelope(pid, &saved_env).await?;

        if let Some(gi) = bundle.group_info_bytes {
            let gi_res = {
                let s = self
                    .profiles
                    .active_session()
                    .ok_or(DaemonError::ProfileLocked)?;
                self.node_client
                    .put_mls_group_info(&node, &s.identity, guild_id, new_epoch, gi)
                    .await
            };
            if let Err(DaemonError::AccountTombstoned) = self.handle_node_result(gi_res).await {
                return Err(DaemonError::AccountTombstoned);
            }
        }

        // 5. Deliver Welcome via member's Mailbox (sealed to member's X25519 key when known,
        // hiding guild_id & primary_node metadata from the blind Mailbox node!).
        let welcome_payload = MailboxWirePayload::GuildWelcome {
            guild_id: *guild_id,
            primary_node: node.clone(),
            welcome_bytes: bundle.welcome_bytes.clone(),
        };
        let raw_wire = postcard::to_allocvec(&welcome_payload)
            .map_err(|e| DaemonError::Proto(rune_proto::ProtoError::Serialization(e.to_string())))?;
        let friend_x25519 = self
            .profiles
            .active_session()
            .and_then(|s| s.social_graph.friends.get(member))
            .and_then(|f| f.x25519_pubkey);
        let wire = if let Some(x) = friend_x25519 {
            let sealed = seal_for_peer(&x, &raw_wire, AAD_COMMON_MAILBOX_DM)?;
            postcard::to_allocvec(&sealed).map_err(|e| {
                DaemonError::Proto(rune_proto::ProtoError::Serialization(e.to_string()))
            })?
        } else {
            raw_wire
        };
        let mb_res = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            self.node_client
                .push_mailbox(&node, &s.identity, member, MessageId::new(), wire, None)
                .await
        };
        let _ = self.handle_node_result(mb_res).await?;
        self.persist_mls_state().await?;

        Ok(bundle.welcome_bytes)
    }

    /// Joins a `JoinPolicy::Public` guild via RFC 9420 External Commit without needing an invite
    /// or waiting for guild admins to be online!
    pub async fn join_public_guild_external_commit(
        &mut self,
        guild_id: &GuildId,
        primary_node: NodeEndpoint,
    ) -> Result<GuildConfig, DaemonError> {
        let cfg_res = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            self.node_client
                .get_guild_config(&primary_node, guild_id, Some(&s.identity), None)
                .await
        };
        let cfg = self.handle_node_result(cfg_res).await?;
        verify_guild_config_chain_or_genesis(&cfg)?;
        if !matches!(cfg.join_policy, JoinPolicy::Public) {
            return Err(DaemonError::InvalidState(
                "external commit join is only allowed for JoinPolicy::Public guilds".into(),
            ));
        }

        let gi_res = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            self.node_client
                .get_mls_group_info(&primary_node, guild_id, Some(&s.identity))
                .await
        };
        let (_epoch, raw_gi) = self.handle_node_result(gi_res).await?;

        let (group, ext_commit_bytes, new_gi_bytes) = {
            let mls = self.mls.as_ref().ok_or(DaemonError::ProfileLocked)?;
            let (grp, commit) = mls.join_by_external_commit(&raw_gi)?;
            let new_gi = mls.export_group_info(&grp)?;
            (grp, commit, new_gi)
        };
        let new_epoch = group.epoch().as_u64();

        let (pid, my_id) = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            (s.profile_id, s.identity.rune_id())
        };
        let now = unix_now();
        let env = Envelope {
            guild_id: *guild_id,
            seq: 0,
            msg_id: MessageId::new(),
            prev_hash: Hash32::ZERO,
            sender_pubkey: my_id,
            mls_epoch: new_epoch,
            kind: EnvelopeKind::MlsCommit,
            ciphertext: ext_commit_bytes,
            created_at: now,
        };
        let env_res = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            self.node_client
                .submit_envelope(&primary_node, &s.identity, &env)
                .await
        };
        let saved_env = self.handle_node_result(env_res).await?;
        self.profiles.storage().cache_envelope(pid, &saved_env).await?;

        let put_gi_res = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            self.node_client
                .put_mls_group_info(&primary_node, &s.identity, guild_id, new_epoch, new_gi_bytes)
                .await
        };
        if let Err(DaemonError::AccountTombstoned) = self.handle_node_result(put_gi_res).await {
            return Err(DaemonError::AccountTombstoned);
        }

        self.mls_groups.insert(*guild_id, group);
        self.profiles.storage().save_guild_config(pid, &cfg).await?;
        {
            let s = self
                .profiles
                .active_session_mut()
                .ok_or(DaemonError::ProfileLocked)?;
            s.social_graph.guilds.insert(
                *guild_id,
                GuildMembershipRecord {
                    guild_id: *guild_id,
                    primary_node,
                    backup_nodes: cfg.backup_nodes.clone(),
                    joined_at: now,
                },
            );
        }
        self.profiles.save_active_social_graph(now).await?;
        self.persist_mls_state().await?;
        Ok(cfg)
    }

    /// Joins a guild from a `Welcome` message (fetched from Mailbox or passed directly).
    pub async fn join_guild_from_welcome(
        &mut self,
        guild_id: &GuildId,
        primary_node: NodeEndpoint,
        welcome_bytes: &[u8],
    ) -> Result<GuildConfig, DaemonError> {
        let cfg_res = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            self.node_client
                .get_guild_config(&primary_node, guild_id, Some(&s.identity), None)
                .await
        };
        let cfg = self.handle_node_result(cfg_res).await?;
        if cfg.guild_id != *guild_id {
            return Err(DaemonError::InvalidState(
                "node returned GuildConfig for mismatched guild_id".into(),
            ));
        }
        verify_guild_config_chain_or_genesis(&cfg)?;

        let mls = self.mls.as_ref().ok_or(DaemonError::ProfileLocked)?;
        let group = mls.join_from_welcome(welcome_bytes)?;
        self.mls_groups.insert(*guild_id, group);

        let pid = self
            .profiles
            .active_session()
            .ok_or(DaemonError::ProfileLocked)?
            .profile_id;
        let now = unix_now();
        self.profiles.storage().save_guild_config(pid, &cfg).await?;
        {
            let s = self
                .profiles
                .active_session_mut()
                .ok_or(DaemonError::ProfileLocked)?;
            s.social_graph.guilds.insert(
                *guild_id,
                GuildMembershipRecord {
                    guild_id: *guild_id,
                    primary_node,
                    backup_nodes: cfg.backup_nodes.clone(),
                    joined_at: now,
                },
            );
        }
        self.profiles.save_active_social_graph(now).await?;
        self.persist_mls_state().await?;
        Ok(cfg)
    }

    /// Generates an invite rune (`rune://guild/...`) with a signed `InviteTicket` for a guild.
    pub async fn generate_guild_rune(
        &self,
        guild_id: &GuildId,
        expires_at: Option<i64>,
        max_uses: Option<u32>,
    ) -> Result<String, DaemonError> {
        let s = self
            .profiles
            .active_session()
            .ok_or(DaemonError::ProfileLocked)?;
        let cfg = self
            .profiles
            .storage()
            .load_latest_guild_config(s.profile_id, guild_id)
            .await?
            .ok_or_else(|| DaemonError::InvalidState("guild config not cached".into()))?;
        let invite_ticket = if matches!(cfg.join_policy, JoinPolicy::Public) {
            None
        } else {
            Some(sign_invite_ticket(&s.identity, &cfg, expires_at, max_uses)?)
        };
        let link = RuneLink::Guild(GuildRuneLink {
            guild_id: *guild_id,
            guild_name_hint: cfg.public_meta.as_ref().map(|m| m.name.clone()),
            primary_node: cfg.primary_node.clone(),
            backup_nodes: cfg.backup_nodes.clone(),
            relays: vec![cfg.primary_node],
            invite_ticket,
        });
        Ok(link.encode()?)
    }

    /// Bans a member from a guild: publishes signed `GuildConfig` v+1 adding them to `banned`,
    /// removes all of their MLS leaves (Post-Compromise Security epoch rotation), and broadcasts
    /// the removal `MlsCommit` + updated `GroupInfo` to `primary_node`.
    pub async fn ban_member_from_guild(
        &mut self,
        guild_id: &GuildId,
        target: &RuneId,
    ) -> Result<(), DaemonError> {
        let pid = self
            .profiles
            .active_session()
            .ok_or(DaemonError::ProfileLocked)?
            .profile_id;
        let prev_cfg = self
            .profiles
            .storage()
            .load_latest_guild_config(pid, guild_id)
            .await?
            .ok_or_else(|| DaemonError::InvalidState("guild config not cached".into()))?;
        let node = prev_cfg.primary_node.clone();

        let mut next_draft = prev_cfg.clone();
        next_draft.member_roles.remove(target);
        next_draft.banned.insert(*target);
        let next_cfg = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            sign_guild_config_update(&prev_cfg, next_draft, &s.identity)?
        };
        let cfg_res = self
            .node_client
            .submit_guild_config(&node, &next_cfg, None)
            .await;
        let saved_cfg = self.handle_node_result(cfg_res).await?;
        self.profiles
            .storage()
            .save_guild_config(pid, &saved_cfg)
            .await?;

        let removal_bundle = {
            let mls = self.mls.as_ref().ok_or(DaemonError::ProfileLocked)?;
            let group = self
                .mls_groups
                .get_mut(guild_id)
                .ok_or_else(|| DaemonError::InvalidState("MLS group not loaded".into()))?;
            if mls.has_member_rune_id(group, target) {
                let commit = mls.remove_member_by_rune_id(group, target)?;
                let gi = mls.export_group_info(group)?;
                Some((commit, gi, group.epoch().as_u64()))
            } else {
                // Pre-emptive ban: target had not joined MLS yet; GuildConfig ban still takes effect!
                None
            }
        };

        if let Some((remove_commit_bytes, new_gi_bytes, new_epoch)) = removal_bundle {
            let my_id = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?
                .identity
                .rune_id();
            let env = Envelope {
                guild_id: *guild_id,
                seq: 0,
                msg_id: MessageId::new(),
                prev_hash: Hash32::ZERO,
                sender_pubkey: my_id,
                mls_epoch: new_epoch,
                kind: EnvelopeKind::MlsCommit,
                ciphertext: remove_commit_bytes,
                created_at: unix_now(),
            };
            let env_res = {
                let s = self
                    .profiles
                    .active_session()
                    .ok_or(DaemonError::ProfileLocked)?;
                self.node_client.submit_envelope(&node, &s.identity, &env).await
            };
            let saved_env = self.handle_node_result(env_res).await?;
            self.profiles.storage().cache_envelope(pid, &saved_env).await?;

            let gi_res = {
                let s = self
                    .profiles
                    .active_session()
                    .ok_or(DaemonError::ProfileLocked)?;
                self.node_client
                    .put_mls_group_info(&node, &s.identity, guild_id, new_epoch, new_gi_bytes)
                    .await
            };
            if let Err(DaemonError::AccountTombstoned) = self.handle_node_result(gi_res).await {
                return Err(DaemonError::AccountTombstoned);
            }
            self.persist_mls_state().await?;
        }
        Ok(())
    }

    /// Creates a new text or voice channel inside a guild by signing `GuildConfig` v+1.
    pub async fn create_channel(
        &mut self,
        guild_id: &GuildId,
        name: String,
        kind: ChannelKind,
    ) -> Result<ChannelId, DaemonError> {
        let pid = self
            .profiles
            .active_session()
            .ok_or(DaemonError::ProfileLocked)?
            .profile_id;
        let prev_cfg = self
            .profiles
            .storage()
            .load_latest_guild_config(pid, guild_id)
            .await?
            .ok_or_else(|| DaemonError::InvalidState("guild config not cached".into()))?;
        let node = prev_cfg.primary_node.clone();

        let channel_id = ChannelId::new();
        let mut next_draft = prev_cfg.clone();
        next_draft.channels.insert(
            channel_id,
            ChannelDef {
                id: channel_id,
                name,
                kind,
                allowed_roles: None,
                max_audio_preset: None,
            },
        );
        let next_cfg = {
            let s = self.profiles.active_session().ok_or(DaemonError::ProfileLocked)?;
            sign_guild_config_update(&prev_cfg, next_draft, &s.identity)?
        };
        let res = self
            .node_client
            .submit_guild_config(&node, &next_cfg, None)
            .await;
        let saved = self.handle_node_result(res).await?;
        self.profiles.storage().save_guild_config(pid, &saved).await?;
        Ok(channel_id)
    }

    /// Assigns an existing guild role to a member by signing `GuildConfig` v+1.
    pub async fn assign_role(
        &mut self,
        guild_id: &GuildId,
        member: &RuneId,
        role_id: RoleId,
    ) -> Result<(), DaemonError> {
        let pid = self
            .profiles
            .active_session()
            .ok_or(DaemonError::ProfileLocked)?
            .profile_id;
        let prev_cfg = self
            .profiles
            .storage()
            .load_latest_guild_config(pid, guild_id)
            .await?
            .ok_or_else(|| DaemonError::InvalidState("guild config not cached".into()))?;
        let node = prev_cfg.primary_node.clone();

        let mut next_draft = prev_cfg.clone();
        next_draft
            .member_roles
            .entry(*member)
            .or_insert_with(BTreeSet::new)
            .insert(role_id);
        let next_cfg = {
            let s = self.profiles.active_session().ok_or(DaemonError::ProfileLocked)?;
            sign_guild_config_update(&prev_cfg, next_draft, &s.identity)?
        };
        let res = self
            .node_client
            .submit_guild_config(&node, &next_cfg, None)
            .await;
        let saved = self.handle_node_result(res).await?;
        self.profiles.storage().save_guild_config(pid, &saved).await?;
        Ok(())
    }

    /// Sends an E2EE text message to a guild channel via OpenMLS + blind `rune-node`.
    pub async fn send_guild_message(
        &mut self,
        guild_id: &GuildId,
        channel_id: ChannelId,
        body: impl Into<String>,
        reply_to: Option<MessageId>,
    ) -> Result<MessageId, DaemonError> {
        let body = body.into();
        let now = unix_now();
        let msg_id = MessageId::new();
        let payload = ChatPayload::MessageNew {
            msg_id,
            channel_id,
            privacy_level: PrivacyLevel::Common,
            reply_to,
            body: ContentPayload::inline_text(body.clone()),
            attachments: vec![],
            created_at: now,
        };
        self.send_guild_payload(guild_id, msg_id, &payload).await?;

        let sender = self.profiles.active_session().ok_or(DaemonError::ProfileLocked)?.identity.rune_id();
        self.profiles
            .record_local_message(
                &format!("guild:{}", guild_id.0),
                channel_id,
                msg_id,
                PrivacyLevel::Common,
                PrivacyLevel::Common,
                sender,
                &body,
                None,
                now,
            )
            .await?;
        Ok(msg_id)
    }

    /// Sends an E2EE file to a guild channel, checking `max_stored_blob_bytes` on the target node.
    /// Supports `LargeFileStrategy::P2POnly` (0 bytes on node), `ManualNode`, and `AutoPublicNode`!
    pub async fn send_guild_file(
        &mut self,
        guild_id: &GuildId,
        channel_id: ChannelId,
        filename: String,
        mime_type: String,
        plaintext_bytes: &[u8],
        strategy: Option<LargeFileStrategy>,
    ) -> Result<(MessageId, ExternalBlobRef), DaemonError> {
        let (my_device_id, primary_node, backup_nodes, known_nodes) = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            let membership = s
                .social_graph
                .guilds
                .get(guild_id)
                .ok_or_else(|| DaemonError::InvalidState("not a member of guild".into()))?;
            (
                s.device.device_id(),
                membership.primary_node.clone(),
                membership.backup_nodes.clone(),
                s.social_graph.known_nodes.clone(),
            )
        };

        let estimated_enc_size = (plaintext_bytes.len() as u64).saturating_add(16);
        let (max_allowed, locations) = match strategy {
            Some(LargeFileStrategy::P2POnly) => {
                (u64::MAX, vec![BlobLocation::Peer(my_device_id)])
            }
            Some(LargeFileStrategy::ManualNode(n)) => {
                let info = self.node_client.get_info(&n).await?;
                (info.max_stored_blob_bytes, vec![BlobLocation::StorageNode(n)])
            }
            Some(LargeFileStrategy::AutoPublicNode) => {
                let mut candidates = Vec::new();
                for n in known_nodes
                    .into_iter()
                    .chain(backup_nodes)
                    .chain(std::iter::once(primary_node.clone()))
                {
                    if !candidates.iter().any(|c: &NodeEndpoint| c.node_id == n.node_id) {
                        candidates.push(n);
                    }
                }
                let mut best: Option<(NodeEndpoint, u64)> = None;
                let mut highest_seen = 0u64;
                for cand in candidates {
                    if let Ok(info) = self.node_client.get_info(&cand).await {
                        highest_seen = highest_seen.max(info.max_stored_blob_bytes);
                        if info.max_stored_blob_bytes >= estimated_enc_size {
                            let replace = best
                                .as_ref()
                                .is_none_or(|(_, cap)| info.max_stored_blob_bytes > *cap);
                            if replace {
                                best = Some((cand, info.max_stored_blob_bytes));
                            }
                        }
                    }
                }
                let (chosen, cap) = best.ok_or(DaemonError::Core(
                    rune_core::CoreError::PayloadTooLarge {
                        size: estimated_enc_size,
                        max_allowed: highest_seen,
                    },
                ))?;
                (cap, vec![BlobLocation::StorageNode(chosen)])
            }
            None => {
                let info = self.node_client.get_info(&primary_node).await?;
                (
                    info.max_stored_blob_bytes,
                    vec![BlobLocation::StorageNode(primary_node.clone())],
                )
            }
        };

        let (content_payload, blob_opt) = prepare_content_payload(
            plaintext_bytes,
            DEFAULT_INLINE_THRESHOLD_BYTES,
            max_allowed,
            ExternalContentMeta {
                mime_type,
                filename: Some(filename),
                blurhash: None,
                thumbnail: None,
                locations: locations.clone(),
            },
        )?;

        let ContentPayload::ExternalRef(ext_ref) = content_payload else {
            return Err(DaemonError::InvalidState("file expected ExternalRef".into()));
        };
        let enc_blob = blob_opt.ok_or_else(|| DaemonError::InvalidState("missing blob".into()))?;

        match &locations[0] {
            BlobLocation::StorageNode(node) => {
                let up_res = {
                    let s = self.profiles.active_session().ok_or(DaemonError::ProfileLocked)?;
                    self.node_client
                        .upload_blob(node, &s.identity, guild_id, &enc_blob.blob_id, enc_blob.ciphertext, None)
                        .await
                };
                self.handle_node_result(up_res).await?;
            }
            BlobLocation::Peer(_) => {
                // Zero bytes stored on any node! Host encrypted blob directly on our iroh P2P endpoint.
                let p2p = self
                    .p2p
                    .as_ref()
                    .ok_or_else(|| DaemonError::InvalidState("P2P endpoint not running".into()))?;
                p2p.host_p2p_blob(enc_blob.blob_id, enc_blob.ciphertext)
                    .await;
            }
        }

        let now = unix_now();
        let msg_id = MessageId::new();
        let payload = ChatPayload::MessageNew {
            msg_id,
            channel_id,
            privacy_level: PrivacyLevel::Common,
            reply_to: None,
            body: ContentPayload::inline_text(""),
            attachments: vec![ContentPayload::ExternalRef(ext_ref.clone())],
            created_at: now,
        };
        self.send_guild_payload(guild_id, msg_id, &payload).await?;
        Ok((msg_id, *ext_ref))
    }

    /// Downloads and decrypts an `ExternalBlobRef` from either a `StorageNode` or directly via P2P!
    pub async fn fetch_and_decrypt_blob(
        &mut self,
        ext: &ExternalBlobRef,
        peer_owner: Option<&RuneId>,
    ) -> Result<Vec<u8>, DaemonError> {
        for loc in &ext.locations {
            match loc {
                BlobLocation::StorageNode(node) => {
                    let res = {
                        let s = self.profiles.active_session();
                        self.node_client
                            .download_blob(node, s.map(|x| &x.identity), &ext.blob_id, None)
                            .await
                    };
                    if let Ok(ct) = self.handle_node_result(res).await {
                        return Ok(decrypt_blob(&ext.blob_id, &ext.file_key, &ext.nonce, &ct)?);
                    }
                }
                BlobLocation::Peer(_) => {
                    if let (Some(peer_id), Some(p2p)) = (peer_owner, self.p2p.as_ref())
                        && let Some(addr) = self.peer_addrs.get(peer_id).cloned()
                        && let Ok(PeerWireResponse::BlobData(ct)) = p2p
                            .send_request(addr, &PeerWireRequest::FetchP2pBlob { blob_id: ext.blob_id })
                            .await
                    {
                        return Ok(decrypt_blob(&ext.blob_id, &ext.file_key, &ext.nonce, &ct)?);
                    }
                }
            }
        }
        Err(DaemonError::Network("failed to fetch blob from any location".into()))
    }

    pub async fn edit_guild_message(
        &mut self,
        guild_id: &GuildId,
        channel_id: ChannelId,
        target_msg_id: MessageId,
        new_body: impl Into<String>,
    ) -> Result<(), DaemonError> {
        let new_body = new_body.into();
        let now = unix_now();
        let payload = ChatPayload::MessageEdit {
            target_msg_id,
            channel_id,
            new_body: ContentPayload::inline_text(new_body.clone()),
            edited_at: now,
        };
        self.send_guild_payload(guild_id, MessageId::new(), &payload)
            .await?;

        let my_id = self.profiles.active_session().ok_or(DaemonError::ProfileLocked)?.identity.rune_id();
        let _ = self
            .profiles
            .edit_local_message(
                &format!("guild:{}", guild_id.0),
                channel_id,
                target_msg_id,
                my_id,
                &new_body,
                now,
            )
            .await?;
        Ok(())
    }

    pub async fn delete_guild_message(
        &mut self,
        guild_id: &GuildId,
        channel_id: ChannelId,
        target_msg_id: MessageId,
    ) -> Result<(), DaemonError> {
        let now = unix_now();
        let payload = ChatPayload::MessageDelete {
            target_msg_id,
            channel_id,
            deleted_at: now,
        };
        self.send_guild_payload(guild_id, MessageId::new(), &payload)
            .await?;

        let (node, del) = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            let node = s
                .social_graph
                .guilds
                .get(guild_id)
                .ok_or_else(|| DaemonError::InvalidState("not in guild".into()))?
                .primary_node
                .clone();
            let del = sign_envelope_delete(&s.identity, *guild_id, target_msg_id, now)?;
            (node, del)
        };
        let res = self.node_client.delete_envelope(&node, &del).await;
        self.handle_node_result(res).await?;

        let _ = self
            .profiles
            .mark_local_message_deleted(&format!("guild:{}", guild_id.0), channel_id, target_msg_id)
            .await?;
        Ok(())
    }

    async fn send_guild_payload(
        &mut self,
        guild_id: &GuildId,
        envelope_msg_id: MessageId,
        payload: &ChatPayload,
    ) -> Result<Envelope, DaemonError> {
        let mls = self.mls.as_ref().ok_or(DaemonError::ProfileLocked)?;
        let group = self
            .mls_groups
            .get_mut(guild_id)
            .ok_or_else(|| DaemonError::InvalidState("MLS group not loaded".into()))?;
        let ct = mls.encrypt_payload(group, payload)?;
        let epoch = group.epoch().as_u64();

        let (pid, node, env) = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            let node = s
                .social_graph
                .guilds
                .get(guild_id)
                .ok_or_else(|| DaemonError::InvalidState("not in guild".into()))?
                .primary_node
                .clone();
            let env = Envelope {
                guild_id: *guild_id,
                seq: 0,
                msg_id: envelope_msg_id,
                prev_hash: Hash32::ZERO,
                sender_pubkey: s.identity.rune_id(),
                mls_epoch: epoch,
                kind: EnvelopeKind::MlsApplication,
                ciphertext: ct,
                created_at: unix_now(),
            };
            (s.profile_id, node, env)
        };
        let res = {
            let s = self.profiles.active_session().ok_or(DaemonError::ProfileLocked)?;
            self.node_client.submit_envelope(&node, &s.identity, &env).await
        };
        let saved = self.handle_node_result(res).await?;
        self.profiles.storage().cache_envelope(pid, &saved).await?;
        self.persist_mls_state().await?;
        Ok(saved)
    }

    /// Pulls new envelopes from `primary_node`, processes MLS Commits & Application messages,
    /// verifies edit/delete authorship/permissions, and updates local encrypted SQLite.
    pub async fn sync_guild(
        &mut self,
        guild_id: &GuildId,
        after_seq: u64,
    ) -> Result<Vec<ChatPayload>, DaemonError> {
        let (pid, node, my_id) = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            let node = s
                .social_graph
                .guilds
                .get(guild_id)
                .ok_or_else(|| DaemonError::InvalidState("not in guild".into()))?
                .primary_node
                .clone();
            (s.profile_id, node, s.identity.rune_id())
        };

        let cfg_res = {
            let s = self.profiles.active_session().ok_or(DaemonError::ProfileLocked)?;
            self.node_client
                .get_guild_config(&node, guild_id, Some(&s.identity), None)
                .await
        };
        let latest_cfg = self.handle_node_result(cfg_res).await?;
        if latest_cfg.guild_id != *guild_id {
            return Err(DaemonError::InvalidState(
                "node returned GuildConfig for mismatched guild_id".into(),
            ));
        }
        if let Some(prev_cfg) = self
            .profiles
            .storage()
            .load_latest_guild_config(pid, guild_id)
            .await?
        {
            if latest_cfg.version > prev_cfg.version {
                verify_guild_config_transition(&prev_cfg, &latest_cfg)?;
                self.profiles
                    .storage()
                    .save_guild_config(pid, &latest_cfg)
                    .await?;
            }
        } else {
            verify_guild_config_chain_or_genesis(&latest_cfg)?;
            self.profiles
                .storage()
                .save_guild_config(pid, &latest_cfg)
                .await?;
        }

        let cursor_key = format!("guild:{}", guild_id.0);
        let stored_cursor = self
            .profiles
            .storage()
            .get_sync_cursor(pid, &cursor_key)
            .await?;
        let effective_after = after_seq.max(stored_cursor);

        let env_res = {
            let s = self.profiles.active_session().ok_or(DaemonError::ProfileLocked)?;
            self.node_client
                .fetch_envelopes(&node, &s.identity, guild_id, effective_after, 200)
                .await
        };
        let envelopes = self.handle_node_result(env_res).await?;

        let mut received = Vec::new();
        let scope_id = format!("guild:{}", guild_id.0);
        let mut prev_verified: Option<(u64, Hash32)> = None;
        let mut last_seen_seq = stored_cursor;

        for env in envelopes {
            if env.guild_id != *guild_id {
                return Err(DaemonError::InvalidState(
                    "node returned envelope belonging to another guild".into(),
                ));
            }
            if env.seq <= last_seen_seq {
                return Err(DaemonError::InvalidState(format!(
                    "non-monotonic envelope seq {} (last {})",
                    env.seq, last_seen_seq
                )));
            }
            if let Some((prev_seq, prev_hash)) = prev_verified
                && env.seq == prev_seq.saturating_add(1)
                && env.prev_hash != prev_hash
            {
                return Err(DaemonError::InvalidState(format!(
                    "envelope hash-chain mismatch at seq {}",
                    env.seq
                )));
            }
            prev_verified = if env.kind == EnvelopeKind::Tombstone {
                None
            } else {
                Some((env.seq, env.envelope_hash()?))
            };

            self.profiles.storage().cache_envelope(pid, &env).await?;
            last_seen_seq = env.seq;
            if env.kind == EnvelopeKind::Tombstone || env.ciphertext.is_empty() {
                continue;
            }
            if env.kind == EnvelopeKind::MlsCommit {
                let current_epoch = self
                    .mls_groups
                    .get(guild_id)
                    .map(|g| g.epoch().as_u64())
                    .unwrap_or(0);
                if env.mls_epoch <= current_epoch {
                    continue;
                }
            } else if env.sender_pubkey == my_id {
                continue;
            }
            let event = {
                let mls = self.mls.as_ref().ok_or(DaemonError::ProfileLocked)?;
                let group = self
                    .mls_groups
                    .get_mut(guild_id)
                    .ok_or_else(|| DaemonError::InvalidState("MLS group missing".into()))?;
                mls.process_incoming(group, &env.ciphertext)?
            };

            if let ProcessedMlsEvent::Application { sender, payload } = event {
                if latest_cfg.is_banned(&sender.rune_id) {
                    continue;
                }
                match &payload {
                    ChatPayload::MessageNew {
                        msg_id,
                        channel_id,
                        body,
                        created_at,
                        ..
                    } => {
                        let text = body.as_inline_str().unwrap_or("");
                        self.profiles
                            .record_local_message(
                                &scope_id,
                                *channel_id,
                                *msg_id,
                                PrivacyLevel::Common,
                                PrivacyLevel::Common,
                                sender.rune_id,
                                text,
                                None,
                                *created_at,
                            )
                            .await?;
                        let _ = self.events_tx.send(DaemonEvent::MessageReceived {
                            scope_id: scope_id.clone(),
                            channel_id: *channel_id,
                            msg_id: *msg_id,
                            sender: sender.rune_id,
                            privacy_level: PrivacyLevel::Common,
                            body: text.to_string(),
                            created_at: *created_at,
                        });
                    }
                    ChatPayload::MessageEdit {
                        target_msg_id,
                        channel_id,
                        new_body,
                        edited_at,
                    } => {
                        // Strict authorship check: only the original author can edit their message!
                        let new_text = new_body.as_inline_str().unwrap_or("");
                        let updated = self
                            .profiles
                            .edit_local_message(
                                &scope_id,
                                *channel_id,
                                *target_msg_id,
                                sender.rune_id,
                                new_text,
                                *edited_at,
                            )
                            .await?;
                        if updated {
                            let _ = self.events_tx.send(DaemonEvent::MessageEdited {
                                scope_id: scope_id.clone(),
                                channel_id: *channel_id,
                                msg_id: *target_msg_id,
                                new_body: new_text.to_string(),
                                edited_at: *edited_at,
                            });
                        }
                    }
                    ChatPayload::MessageDelete {
                        target_msg_id,
                        channel_id,
                        ..
                    } => {
                        let existing = self
                            .profiles
                            .read_decrypted_messages(&scope_id, channel_id)
                            .await?;
                        let is_author = existing
                            .iter()
                            .any(|m| m.msg_id == *target_msg_id && m.sender_pubkey == sender.rune_id);
                        let is_mod =
                            latest_cfg.has_permission(&sender.rune_id, RolePermissions::DELETE_ANY);
                        if is_author || is_mod {
                            let _ = self
                                .profiles
                                .mark_local_message_deleted(&scope_id, *channel_id, *target_msg_id)
                                .await?;
                            let _ = self.events_tx.send(DaemonEvent::MessageDeleted {
                                scope_id: scope_id.clone(),
                                channel_id: *channel_id,
                                msg_id: *target_msg_id,
                                deleted_by: sender.rune_id,
                            });
                        }
                    }
                    ChatPayload::BurnSession { .. } => {}
                }
                received.push(payload);
            }
        }

        if last_seen_seq > stored_cursor {
            self.profiles
                .storage()
                .set_sync_cursor(pid, &cursor_key, last_seen_seq)
                .await?;
            self.persist_mls_state().await?;
        }

        Ok(received)
    }

    // -------------------------------------------------------------------------
    // 4-Tier Direct Messages (`Common`, `Shadow`, `Secret`, `SuperSecret`)
    // -------------------------------------------------------------------------

    /// Sends a DM enforcing `msg_level >= chat_level`:
    /// - `Common`: encrypted to friend's X25519 key & delivered to friend's Mailbox on `rune-node`.
    /// - `Shadow` / `Secret`: NEVER hits any node; sent directly via `iroh` P2P (or queued in Forward-Encrypted Outbox if offline).
    /// - `SuperSecret`: NEVER hits any node or disk; fails with `PeerOffline` if friend is not reachable over `iroh`.
    pub async fn send_direct_message(
        &mut self,
        peer: &RuneId,
        channel_id: ChannelId,
        privacy_level: PrivacyLevel,
        body: impl Into<String>,
    ) -> Result<MessageId, DaemonError> {
        let body = body.into();
        let now = unix_now();
        let msg_id = MessageId::new();
        let scope_id = format!("dm:{}", peer.0);

        let (my_id, my_dev_id, friend_x25519, chat_level, friend_node) = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            let friend = s
                .social_graph
                .friends
                .get(peer)
                .ok_or_else(|| DaemonError::InvalidState("recipient is not in friends list".into()))?;
            let x = friend
                .x25519_pubkey
                .ok_or_else(|| DaemonError::InvalidState("friend missing X25519 pubkey".into()))?;
            let node = friend.routing_hints.first().cloned();
            (
                s.identity.rune_id(),
                s.device.device_id(),
                x,
                friend.chat_level,
                node,
            )
        };

        validate_message_level(chat_level, privacy_level)?;

        match privacy_level {
            PrivacyLevel::Common => {
                let node = friend_node.ok_or_else(|| {
                    DaemonError::Network("friend has no mailbox node routing hint".into())
                })?;
                let wire_payload = MailboxWirePayload::CommonDm {
                    msg_id,
                    body: body.clone(),
                    created_at: now,
                };
                let raw = postcard::to_allocvec(&wire_payload)
                    .map_err(|e| DaemonError::Proto(rune_proto::ProtoError::Serialization(e.to_string())))?;
                let sealed = seal_for_peer(&friend_x25519, &raw, AAD_COMMON_MAILBOX_DM)?;
                let sealed_bytes = postcard::to_allocvec(&sealed)
                    .map_err(|e| DaemonError::Proto(rune_proto::ProtoError::Serialization(e.to_string())))?;

                let push_res = {
                    let s = self.profiles.active_session().ok_or(DaemonError::ProfileLocked)?;
                    self.node_client
                        .push_mailbox(&node, &s.identity, peer, msg_id, sealed_bytes, None)
                        .await
                };
                self.handle_node_result(push_res).await?;

                self.profiles
                    .record_local_message(
                        &scope_id,
                        channel_id,
                        msg_id,
                        chat_level,
                        PrivacyLevel::Common,
                        my_id,
                        &body,
                        None,
                        now,
                    )
                    .await?;
                Ok(msg_id)
            }
            PrivacyLevel::Shadow | PrivacyLevel::Secret => {
                // Record locally first (verifies SecretLayerKey is unlocked for `Secret`!).
                self.profiles
                    .record_local_message(
                        &scope_id,
                        channel_id,
                        msg_id,
                        chat_level,
                        privacy_level,
                        my_id,
                        &body,
                        None,
                        now,
                    )
                    .await?;

                let packet = seal_for_peer(&friend_x25519, body.as_bytes(), AAD_SEALED_OUTBOX)?;
                let sig = {
                    let s = self.profiles.active_session().ok_or(DaemonError::ProfileLocked)?;
                    sign_peer_dm(&s.identity, &msg_id, peer, privacy_level, &packet, now)?
                };
                let delivered = if let (Some(p2p), Some(addr)) =
                    (self.p2p.as_ref(), self.peer_addrs.get(peer).cloned())
                {
                    matches!(
                        p2p.send_request(
                            addr,
                            &PeerWireRequest::DirectMessage {
                                msg_id,
                                sender_rune_id: my_id,
                                sender_device_id: my_dev_id,
                                recipient_rune_id: *peer,
                                privacy_level,
                                packet,
                                timestamp: now,
                                signature: sig,
                            },
                        )
                        .await,
                        Ok(PeerWireResponse::Ack)
                    )
                } else {
                    false
                };

                if !delivered {
                    // Peer offline -> queue in Forward-Encrypted local Outbox (NEVER sent to any node!).
                    self.profiles
                        .enqueue_offline_message(
                            msg_id,
                            &scope_id,
                            chat_level,
                            privacy_level,
                            Some((*peer, friend_x25519)),
                            body.as_bytes(),
                            None,
                            now,
                        )
                        .await?;
                }
                Ok(msg_id)
            }
            PrivacyLevel::SuperSecret => {
                // Must NEVER touch any node or SQLite; peer MUST be online right now!
                let p2p = self.p2p.as_ref().ok_or(DaemonError::PeerOffline)?;
                let addr = self
                    .peer_addrs
                    .get(peer)
                    .cloned()
                    .ok_or(DaemonError::PeerOffline)?;

                let packet = seal_for_peer(&friend_x25519, body.as_bytes(), AAD_SEALED_OUTBOX)?;
                let sig = {
                    let s = self.profiles.active_session().ok_or(DaemonError::ProfileLocked)?;
                    sign_peer_dm(&s.identity, &msg_id, peer, PrivacyLevel::SuperSecret, &packet, now)?
                };
                let resp = p2p
                    .send_request(
                        addr,
                        &PeerWireRequest::DirectMessage {
                            msg_id,
                            sender_rune_id: my_id,
                            sender_device_id: my_dev_id,
                            recipient_rune_id: *peer,
                            privacy_level: PrivacyLevel::SuperSecret,
                            packet,
                            timestamp: now,
                            signature: sig,
                        },
                    )
                    .await?;
                if !matches!(resp, PeerWireResponse::Ack) {
                    return Err(DaemonError::PeerOffline);
                }

                // Store ONLY in RAM buffer!
                self.profiles
                    .record_local_message(
                        &scope_id,
                        channel_id,
                        msg_id,
                        chat_level,
                        PrivacyLevel::SuperSecret,
                        my_id,
                        &body,
                        Some(*peer),
                        now,
                    )
                    .await?;
                Ok(msg_id)
            }
        }
    }

    /// Delivers queued Forward-Encrypted `Shadow` and `Secret` outbox items to `peer` directly
    /// over `iroh` P2P once `peer` is online (works even while `Secret` layer is locked!).
    pub async fn drain_p2p_outbox(&mut self, peer: &RuneId) -> Result<usize, DaemonError> {
        let Some(p2p) = self.p2p.as_ref() else {
            return Ok(0);
        };
        let Some(addr) = self.peer_addrs.get(peer).cloned() else {
            return Ok(0);
        };
        let (pid, my_id, my_dev_id) = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            (s.profile_id, s.identity.rune_id(), s.device.device_id())
        };

        let items = self.profiles.storage().list_outbox(pid).await?;
        let mut delivered = 0usize;
        for item in items {
            if item.recipient_pubkey != Some(*peer) {
                continue;
            }
            if !matches!(item.privacy_level, PrivacyLevel::Shadow | PrivacyLevel::Secret) {
                continue;
            }
            let Ok(packet) = postcard::from_bytes::<SealedPeerPacket>(&item.wire_payload) else {
                continue;
            };
            let now = unix_now();
            let sig = {
                let s = self.profiles.active_session().ok_or(DaemonError::ProfileLocked)?;
                sign_peer_dm(&s.identity, &item.msg_id, peer, item.privacy_level, &packet, now)?
            };
            let resp = p2p
                .send_request(
                    addr.clone(),
                    &PeerWireRequest::DirectMessage {
                        msg_id: item.msg_id,
                        sender_rune_id: my_id,
                        sender_device_id: my_dev_id,
                        recipient_rune_id: *peer,
                        privacy_level: item.privacy_level,
                        packet,
                        timestamp: now,
                        signature: sig,
                    },
                )
                .await;
            if matches!(resp, Ok(PeerWireResponse::Ack)) {
                self.profiles
                    .storage()
                    .remove_outbox_item(pid, &item.msg_id)
                    .await?;
                delivered += 1;
            }
        }
        Ok(delivered)
    }

    /// Burns a `SuperSecret` RAM session locally and optionally sends a signed P2P burn signal to peer.
    pub async fn close_super_secret_session(
        &mut self,
        peer: &RuneId,
        burn_for_both: bool,
    ) -> Result<(), DaemonError> {
        self.profiles.burn_super_secret_session(peer);
        if burn_for_both
            && let (Some(p2p), Some(addr), Some(s)) = (
                self.p2p.as_ref(),
                self.peer_addrs.get(peer).cloned(),
                self.profiles.active_session(),
            )
        {
            let now = unix_now();
            let sig = sign_peer_burn(&s.identity, peer, now);
            let _ = p2p
                .send_request(
                    addr,
                    &PeerWireRequest::BurnSuperSecret {
                        sender_rune_id: s.identity.rune_id(),
                        recipient_rune_id: *peer,
                        timestamp: now,
                        signature: sig,
                    },
                )
                .await;
        }
        let _ = self
            .events_tx
            .send(DaemonEvent::SuperSecretBurned { peer: *peer });
        Ok(())
    }

    /// Drains incoming direct P2P messages (`Shadow`/`Secret`/`SuperSecret` + `BurnSuperSecret`).
    /// If a `Secret` message arrives while the local `Secret` layer is locked, it remains X25519-sealed
    /// in RAM (`pending_secret_inbox`) until the user unlocks their `Secret` password — never lost and
    /// never decrypted to disk without `SecretLayerKey`!
    pub async fn process_incoming_p2p_events(
        &mut self,
        dm_channel: ChannelId,
    ) -> Result<Vec<DecryptedLocalMessage>, DaemonError> {
        let mut drained = std::mem::take(&mut self.pending_secret_inbox);
        if let Some(rx) = self.p2p_rx.as_mut() {
            while let Ok(ev) = rx.try_recv() {
                drained.push(ev);
            }
        }

        let mut received = Vec::new();
        for ev in drained {
            match ev {
                IncomingP2pEvent::BurnSuperSecret { sender_rune_id } => {
                    let is_allowed = self.profiles.active_session().is_some_and(|s| {
                        sender_rune_id == s.identity.rune_id()
                            || s.social_graph.friends.contains_key(&sender_rune_id)
                    });
                    if !is_allowed {
                        continue;
                    }
                    self.profiles.burn_super_secret_session(&sender_rune_id);
                    let _ = self.events_tx.send(DaemonEvent::SuperSecretBurned {
                        peer: sender_rune_id,
                    });
                }
                IncomingP2pEvent::ChatControl {
                    sender_rune_id,
                    control,
                } => {
                    let current_opt = self
                        .profiles
                        .active_session()
                        .and_then(|s| s.social_graph.friends.get(&sender_rune_id))
                        .map(|f| f.chat_level);
                    let Some(current_level) = current_opt else {
                        continue; // Reject control messages from non-friends.
                    };
                    match control {
                        PeerChatControlKind::InviteChat { chat_level } => {
                            self.incoming_dm_invites.insert(sender_rune_id, chat_level);
                            let _ = self.events_tx.send(DaemonEvent::DmChatInviteReceived {
                                peer: sender_rune_id,
                                chat_level,
                            });
                        }
                        PeerChatControlKind::AcceptChat { chat_level } => {
                            if self.outgoing_dm_invites.get(&sender_rune_id) == Some(&chat_level) {
                                self.outgoing_dm_invites.remove(&sender_rune_id);
                                self.apply_agreed_chat_level(&sender_rune_id, chat_level)
                                    .await?;
                            }
                        }
                        PeerChatControlKind::ProposeDowngrade {
                            from_level,
                            to_level,
                        } => {
                            if from_level == current_level
                                && to_level < from_level
                                && validate_chat_level_transition(from_level, to_level).is_ok()
                            {
                                self.incoming_downgrades
                                    .insert(sender_rune_id, (from_level, to_level));
                                let _ = self.events_tx.send(DaemonEvent::ChatDowngradeProposed {
                                    peer: sender_rune_id,
                                    from_level,
                                    to_level,
                                });
                            }
                        }
                        PeerChatControlKind::AcceptDowngrade {
                            from_level,
                            to_level,
                        } => {
                            if self.outgoing_downgrades.get(&sender_rune_id)
                                == Some(&(from_level, to_level))
                                && from_level == current_level
                                && validate_chat_level_transition(from_level, to_level).is_ok()
                            {
                                self.outgoing_downgrades.remove(&sender_rune_id);
                                self.apply_agreed_chat_level(&sender_rune_id, to_level)
                                    .await?;
                            }
                        }
                    }
                }
                IncomingP2pEvent::DirectMessage {
                    msg_id,
                    sender_rune_id,
                    sender_device_id,
                    privacy_level,
                    packet,
                    timestamp,
                } => {
                    // If `Secret` layer is currently locked, defer decryption while keeping packet sealed!
                    if privacy_level == PrivacyLevel::Secret {
                        let secret_locked = self
                            .profiles
                            .active_session()
                            .ok_or(DaemonError::ProfileLocked)?
                            .secret_key
                            .is_none();
                        if secret_locked {
                            if self.pending_secret_inbox.len() < MAX_PENDING_SECRET_INBOX {
                                self.pending_secret_inbox.push(IncomingP2pEvent::DirectMessage {
                                    msg_id,
                                    sender_rune_id,
                                    sender_device_id,
                                    privacy_level,
                                    packet,
                                    timestamp,
                                });
                            }
                            continue;
                        }
                    }

                    // Reject unsolicited P2P DMs from strangers (friends-only by Rune link!).
                    let (chat_level, plaintext) = {
                        let s = self
                            .profiles
                            .active_session()
                            .ok_or(DaemonError::ProfileLocked)?;
                        let chat_level = if let Some(f) = s.social_graph.friends.get(&sender_rune_id) {
                            f.chat_level
                        } else if sender_rune_id == s.identity.rune_id() {
                            PrivacyLevel::Shadow
                        } else {
                            continue;
                        };
                        if validate_message_level(chat_level, privacy_level).is_err() {
                            continue;
                        }
                        let Ok(plain) = open_from_peer(&s.device, &packet, AAD_SEALED_OUTBOX) else {
                            continue;
                        };
                        let Ok(text) = String::from_utf8(plain) else {
                            continue;
                        };
                        (chat_level, text)
                    };

                    let scope_id = format!("dm:{}", sender_rune_id.0);
                    self.profiles
                        .record_local_message(
                            &scope_id,
                            dm_channel,
                            msg_id,
                            chat_level,
                            privacy_level,
                            sender_rune_id,
                            &plaintext,
                            if privacy_level == PrivacyLevel::SuperSecret {
                                Some(sender_rune_id)
                            } else {
                                None
                            },
                            timestamp,
                        )
                        .await?;

                    let _ = self.events_tx.send(DaemonEvent::MessageReceived {
                        scope_id: scope_id.clone(),
                        channel_id: dm_channel,
                        msg_id,
                        sender: sender_rune_id,
                        privacy_level,
                        body: plaintext.clone(),
                        created_at: timestamp,
                    });

                    received.push(DecryptedLocalMessage {
                        msg_id,
                        scope_id,
                        channel_id: dm_channel,
                        privacy_level,
                        sender_pubkey: sender_rune_id,
                        body: plaintext,
                        created_at: timestamp,
                        edited_at: None,
                        is_deleted: false,
                    });
                }
            }
        }
        Ok(received)
    }

    /// Pulls Common DMs and Guild Welcome invites from our blind Mailbox on `node`.
    pub async fn sync_mailbox(
        &mut self,
        node: &NodeEndpoint,
        after_seq: u64,
        dm_channel: ChannelId,
    ) -> Result<(Vec<DecryptedLocalMessage>, Vec<IncomingGuildWelcome>), DaemonError>
    {
        let pid = self
            .profiles
            .active_session()
            .ok_or(DaemonError::ProfileLocked)?
            .profile_id;
        let mb_cursor_key = format!("mailbox:{}", node.node_id.0);
        let stored_cursor = self
            .profiles
            .storage()
            .get_sync_cursor(pid, &mb_cursor_key)
            .await?;
        let effective_after = after_seq.max(stored_cursor);

        let res = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            let my_id = s.identity.rune_id();
            self.node_client
                .fetch_mailbox(node, &s.identity, &my_id, effective_after, 200)
                .await
        };
        let items = self.handle_node_result(res).await?;

        let mut dms = Vec::new();
        let mut welcomes = Vec::new();
        let mut last_seen_seq = stored_cursor;

        for item in items {
            if item.seq > last_seen_seq {
                last_seen_seq = item.seq;
            }
            // Try opening sealed Mailbox payload first (covers both CommonDm & sealed GuildWelcome).
            let decoded_payload = if let Ok(sealed) =
                postcard::from_bytes::<SealedPeerPacket>(&item.ciphertext)
            {
                let plain_opt = {
                    let s = self.profiles.active_session().ok_or(DaemonError::ProfileLocked)?;
                    open_from_peer(&s.device, &sealed, AAD_COMMON_MAILBOX_DM).ok()
                };
                plain_opt.and_then(|plain| postcard::from_bytes::<MailboxWirePayload>(&plain).ok())
            } else {
                // Fallback for unsealed GuildWelcome (when sender didn't have our X25519 key yet).
                match postcard::from_bytes::<MailboxWirePayload>(&item.ciphertext) {
                    Ok(p @ MailboxWirePayload::GuildWelcome { .. }) => Some(p),
                    _ => None,
                }
            };

            let Some(payload) = decoded_payload else {
                continue;
            };

            match payload {
                MailboxWirePayload::GuildWelcome {
                    guild_id,
                    primary_node,
                    welcome_bytes,
                } => {
                    welcomes.push(IncomingGuildWelcome {
                        sender: item.sender_pubkey,
                        guild_id,
                        primary_node,
                        welcome_bytes,
                    });
                }
                MailboxWirePayload::CommonDm {
                    msg_id,
                    body,
                    created_at,
                } => {
                    // Reject Common DMs from strangers & enforce shared agreed chat_level!
                    let chat_level = {
                        let s = self.profiles.active_session().ok_or(DaemonError::ProfileLocked)?;
                        if let Some(f) = s.social_graph.friends.get(&item.sender_pubkey) {
                            f.chat_level
                        } else if item.sender_pubkey == s.identity.rune_id() {
                            PrivacyLevel::Common
                        } else {
                            continue;
                        }
                    };
                    if validate_message_level(chat_level, PrivacyLevel::Common).is_err() {
                        continue;
                    }
                    let scope_id = format!("dm:{}", item.sender_pubkey.0);
                    self.profiles
                        .record_local_message(
                            &scope_id,
                            dm_channel,
                            msg_id,
                            chat_level,
                            PrivacyLevel::Common,
                            item.sender_pubkey,
                            &body,
                            None,
                            created_at,
                        )
                        .await?;
                    dms.push(DecryptedLocalMessage {
                        msg_id,
                        scope_id,
                        channel_id: dm_channel,
                        privacy_level: PrivacyLevel::Common,
                        sender_pubkey: item.sender_pubkey,
                        body,
                        created_at,
                        edited_at: None,
                        is_deleted: false,
                    });
                }
            }
        }

        if last_seen_seq > stored_cursor {
            self.profiles
                .storage()
                .set_sync_cursor(pid, &mb_cursor_key, last_seen_seq)
                .await?;
        }

        Ok((dms, welcomes))
    }
}

fn verify_guild_config_chain_or_genesis(cfg: &GuildConfig) -> Result<(), DaemonError> {
    if cfg.version == 1 {
        verify_genesis_guild_config(cfg)?;
    } else {
        if cfg.version == 0 || cfg.prev_hash == Hash32::ZERO {
            return Err(DaemonError::InvalidState(
                "non-genesis GuildConfig must have version >= 2 and non-zero prev_hash".into(),
            ));
        }
        let signer_allowed = cfg.signed_by == cfg.owner_pubkey
            || cfg.has_permission(&cfg.signed_by, RolePermissions::MANAGE_CONFIG)
            || cfg.has_permission(&cfg.signed_by, RolePermissions::KICK_BAN);
        if !signer_allowed {
            return Err(DaemonError::Core(rune_core::CoreError::PermissionDenied(
                "GuildConfig signer lacks MANAGE_CONFIG / KICK_BAN permission".into(),
            )));
        }
        let bytes = cfg.canonical_signing_bytes()?;
        rune_core::keys::verify_ed25519(&cfg.signed_by.0, &bytes, &cfg.signature)?;
    }
    Ok(())
}

fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}
