use super::*;

impl DaemonEngine {
    // -------------------------------------------------------------------------
    // 4-Tier Direct Messages (`Common`, `Shadow`, `Secret`, `SuperSecret`),
    // Forwarding, Receipts, Local Search, & P2P / Mailbox Event Processing
    // -------------------------------------------------------------------------

    /// Helper computing the local storage scope for a DM (`dm:{peer}` or `dm:{peer}:{chat_id}`).
    pub fn dm_scope_id(peer: &RuneId, chat_id: Option<ChatId>) -> String {
        match chat_id {
            Some(cid) => format!("dm:{}:{}", peer.0, cid.0),
            None => format!("dm:{}", peer.0),
        }
    }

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
        self.send_direct_message_full(
            peer,
            None,
            channel_id,
            privacy_level,
            body,
            None,
            None,
            None,
            None,
            None,
        )
        .await
    }

    /// Collects all active non-revoked device X25519 keys for `peer` (newest first),
    /// refreshing from remote nodes if none are cached locally yet.
    pub(super) async fn resolve_peer_x25519_keys(
        &mut self,
        peer: &RuneId,
        preferred_node: Option<&NodeEndpoint>,
    ) -> Result<Vec<rune_proto::X25519PublicKeyBytes>, DaemonError> {
        let (pid, friend_key, candidates) = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            let fk = s.social_graph.friends.get(peer).and_then(|f| f.x25519_pubkey);
            let cands = resolve_peer_mailbox_candidates(&s.social_graph, peer, preferred_node);
            (s.profile_id, fk, cands)
        };
        let mut keys: Vec<rune_proto::X25519PublicKeyBytes> = Vec::new();
        let load_card_keys = |card: &UserProfileCard, out: &mut Vec<rune_proto::X25519PublicKeyBytes>| {
            let revoked: std::collections::HashSet<_> =
                card.revoked_devices.iter().map(|r| r.device_pubkey).collect();
            let mut active_devs: Vec<_> = card
                .devices
                .iter()
                .filter(|d| !revoked.contains(&d.device_pubkey))
                .collect();
            active_devs.sort_by_key(|a| std::cmp::Reverse(a.issued_at));
            for dev in active_devs {
                if !out.contains(&dev.device_x25519_pubkey) {
                    out.push(dev.device_x25519_pubkey);
                }
            }
        };
        if let Ok(Some(card)) = self.profiles.storage().load_user_profile(pid, peer).await {
            load_card_keys(&card, &mut keys);
        }
        if let Some(fk) = friend_key
            && !keys.contains(&fk)
        {
            keys.push(fk);
        }
        if keys.is_empty() {
            for cand in candidates.iter().take(2) {
                if let Ok(Ok(Some(card))) = tokio::time::timeout(
                    Duration::from_secs(2),
                    self.fetch_user_profile(cand, peer),
                )
                .await
                {
                    load_card_keys(&card, &mut keys);
                    if !keys.is_empty() {
                        break;
                    }
                }
            }
        }
        if keys.is_empty() {
            return Err(DaemonError::InvalidState(
                "friend missing X25519 pubkey".into(),
            ));
        }
        Ok(keys)
    }

    /// Sends a rich DM to a specific sub-chat (`chat_id`) or default friend DM with optional
    /// voice metadata, forwarding provenance, sender-encrypted link preview, and TTL `ttl_secs`.
    #[allow(clippy::too_many_arguments)]
    pub async fn send_direct_message_full(
        &mut self,
        peer: &RuneId,
        chat_id: Option<ChatId>,
        channel_id: ChannelId,
        privacy_level: PrivacyLevel,
        body: impl Into<String>,
        _reply_to: Option<MessageId>,
        voice_meta: Option<VoiceMessageMeta>,
        forwarded_from: Option<ForwardMeta>,
        link_preview: Option<LinkPreview>,
        ttl_secs: Option<u64>,
    ) -> Result<MessageId, DaemonError> {
        let body = body.into();
        let now = unix_now();
        let expires_at = ttl_secs.map(|s| now.saturating_add(s as i64));
        let msg_id = MessageId::new();
        let scope_id = Self::dm_scope_id(peer, chat_id);

        let mut registered_missing_chat = false;
        let (my_id, my_dev_id, chat_level, friend_node) = {
            let s = self
                .profiles
                .active_session_mut()
                .ok_or(DaemonError::ProfileLocked)?;
            if s.social_graph.blocked_users.contains(peer) {
                return Err(DaemonError::InvalidState("recipient is blocked".into()));
            }
            let friend = s
                .social_graph
                .friends
                .get(peer)
                .ok_or_else(|| DaemonError::InvalidState("recipient is not in friends list".into()))?;
            let friend_default_level = friend.chat_level;
            let node = resolve_peer_mailbox_node(&s.social_graph, peer, None);
            let resolved_level = if let Some(cid) = chat_id {
                if self
                    .ephemeral_super_secret_chats
                    .get(&cid)
                    .is_some_and(|rec| rec.peer == *peer)
                {
                    PrivacyLevel::SuperSecret
                } else if let Some(rec) = s.social_graph.dm_chats.get(&cid) {
                    if rec.peer != *peer {
                        return Err(DaemonError::InvalidState(
                            "chat_id does not belong to recipient".into(),
                        ));
                    }
                    rec.chat_level
                } else if privacy_level != PrivacyLevel::SuperSecret {
                    // Self-heal race where UI references a valid friend's DM chat_id before hydrate settled.
                    let create_ts = s
                        .social_graph
                        .deleted_dm_chats
                        .get(&cid)
                        .map(|&dt| now.max(dt.saturating_add(1)))
                        .unwrap_or(now);
                    s.social_graph.dm_chats.insert(
                        cid,
                        DmChatRecord {
                            chat_id: cid,
                            peer: *peer,
                            chat_level: privacy_level,
                            title: None,
                            local_alias: None,
                            pinned: false,
                            sort_order: 0,
                            created_at: create_ts,
                        },
                    );
                    registered_missing_chat = true;
                    privacy_level
                } else {
                    return Err(DaemonError::InvalidState("DM chat_id not found".into()));
                }
            } else {
                friend_default_level
            };
            (
                s.identity.rune_id(),
                s.device.device_id(),
                resolved_level,
                node,
            )
        };
        if registered_missing_chat {
            let _ = self.profiles.save_active_social_graph(now).await;
        }

        validate_message_level(chat_level, privacy_level)?;
        let peer_x25519_keys = self
            .resolve_peer_x25519_keys(peer, friend_node.as_ref())
            .await?;

        match privacy_level {
            PrivacyLevel::Common => {
                let wire_payload = MailboxWirePayload::CommonDm {
                    msg_id,
                    chat_id,
                    self_copy_peer: None,
                    body: body.clone(),
                    voice_meta: voice_meta.clone(),
                    forwarded_from: forwarded_from.clone(),
                    link_preview: link_preview.clone(),
                    expires_at,
                    created_at: now,
                };
                let raw = postcard::to_allocvec(&wire_payload)
                    .map_err(|e| DaemonError::Proto(rune_proto::ProtoError::Serialization(e.to_string())))?;

                // Seal ONCE using `MultiDeviceSealedEnvelope` (1 ciphertext + N compact key-wraps,
                // sender-authenticated via Ed25519, NO `.take(6)` device cap!).
                let sealed_env = {
                    let s = self
                        .profiles
                        .active_session()
                        .ok_or(DaemonError::ProfileLocked)?;
                    seal_authenticated_for_devices(
                        &s.device,
                        s.device_cert.clone(),
                        *peer,
                        &peer_x25519_keys,
                        AAD_COMMON_MAILBOX_DM,
                        b"mailbox-v2",
                        &raw,
                    )?
                };
                let sealed_bytes = postcard::to_allocvec(&sealed_env)
                    .map_err(|e| DaemonError::Proto(rune_proto::ProtoError::Serialization(e.to_string())))?;
                self.push_mailbox_replicated(peer, msg_id, sealed_bytes, friend_node.as_ref())
                    .await?;

                // Multi-device own-message sync: if our own `UserProfileCard` lists OTHER active
                // linked devices, send a single signcrypted self-copy to our own mailbox so Device B
                // immediately displays messages sent from Device A!
                let other_own_keys = self.resolve_other_own_x25519_keys().await;
                if !other_own_keys.is_empty() {
                    let self_payload = MailboxWirePayload::CommonDm {
                        msg_id,
                        chat_id,
                        self_copy_peer: Some(*peer),
                        body: body.clone(),
                        voice_meta,
                        forwarded_from,
                        link_preview,
                        expires_at,
                        created_at: now,
                    };
                    if let Ok(self_raw) = postcard::to_allocvec(&self_payload)
                        && let Some(self_bytes) = self.profiles.active_session().and_then(|s| {
                            seal_authenticated_for_devices(
                                &s.device,
                                s.device_cert.clone(),
                                my_id,
                                &other_own_keys,
                                AAD_COMMON_MAILBOX_DM,
                                b"mailbox-v2",
                                &self_raw,
                            )
                            .ok()
                            .and_then(|e| postcard::to_allocvec(&e).ok())
                        })
                    {
                        let _ = self
                            .push_mailbox_replicated(&my_id, MessageId::new(), self_bytes, friend_node.as_ref())
                            .await;
                    }
                }

                self.profiles
                    .record_local_message_with_ttl(
                        &scope_id,
                        channel_id,
                        msg_id,
                        chat_level,
                        PrivacyLevel::Common,
                        my_id,
                        &body,
                        None,
                        now,
                        expires_at,
                    )
                    .await?;
                Ok(msg_id)
            }
            PrivacyLevel::Shadow | PrivacyLevel::Secret => {
                // Record locally first (verifies SecretLayerKey is unlocked for `Secret`!).
                self.profiles
                    .record_local_message_with_ttl(
                        &scope_id,
                        channel_id,
                        msg_id,
                        chat_level,
                        privacy_level,
                        my_id,
                        &body,
                        None,
                        now,
                        expires_at,
                    )
                    .await?;

                let wire_body = DirectMessageWireBody {
                    body: body.clone(),
                    chat_id,
                    voice_meta,
                    forwarded_from,
                    link_preview,
                    expires_at,
                };
                let wire_raw = postcard::to_allocvec(&wire_body)
                    .map_err(|e| DaemonError::Proto(rune_proto::ProtoError::Serialization(e.to_string())))?;

                // 1. Encrypt each target device payload using per-device Signal Double Ratchet (FS + PCS!),
                //    persisted encrypted in `dm_ratchets` BEFORE sending.
                let mut direct_acked = false;
                let mut relayed_any = false;
                let mut first_outbox_payload: Option<Vec<u8>> = None;
                for x25519 in &peer_x25519_keys {
                    let ratcheted_raw = self
                        .ratchet_encrypt_dm_payload(privacy_level, peer, x25519, &wire_raw, now)
                        .await?;
                    if first_outbox_payload.is_none() {
                        first_outbox_payload = Some(ratcheted_raw.clone());
                    }
                    let packet = seal_for_peer(x25519, &ratcheted_raw, AAD_SEALED_OUTBOX)?;
                    let sig = {
                        let s = self.profiles.active_session().ok_or(DaemonError::ProfileLocked)?;
                        sign_peer_dm(&s.identity, &msg_id, peer, privacy_level, &packet, now)?
                    };
                    let wire_req = PeerWireRequest::DirectMessage {
                        msg_id,
                        sender_rune_id: my_id,
                        sender_device_id: my_dev_id,
                        recipient_rune_id: *peer,
                        privacy_level,
                        packet,
                        timestamp: now,
                        signature: sig,
                    };
                    match self
                        .send_peer_wire_request_direct_or_relay(
                            peer,
                            &wire_req,
                            true,
                            friend_node.as_ref(),
                        )
                        .await
                    {
                        Ok(P2pDeliveryPath::DirectAck) => direct_acked = true,
                        Ok(P2pDeliveryPath::EphemeralRelay) => relayed_any = true,
                        Err(_) => {}
                    }
                }

                // Keep in Forward-Encrypted local Outbox if NOT directly ACKed by peer's daemon!
                // (HTTP 202 ephemeral relay alone does NOT prove the peer is still online; the item
                // is removed once the recipient's `DeliveryReceipt::Delivered` arrives!)
                if !direct_acked {
                    let outbox_plain = first_outbox_payload.as_deref().unwrap_or(&wire_raw);
                    self.profiles
                        .enqueue_offline_message(
                            msg_id,
                            &scope_id,
                            chat_level,
                            privacy_level,
                            Some((*peer, peer_x25519_keys[0])),
                            outbox_plain,
                            None,
                            now,
                        )
                        .await?;
                    if relayed_any {
                        self.outbox_relay_sent_at.insert(msg_id, now);
                    }
                }
                Ok(msg_id)
            }
            PrivacyLevel::SuperSecret => {
                // Must NEVER touch any node SQLite or client disk; peer MUST be live online right now!
                // Uses strictly RAM-only Double Ratchet (FS + PCS) burned immediately on session close!
                let wire_body = DirectMessageWireBody {
                    body: body.clone(),
                    chat_id,
                    voice_meta,
                    forwarded_from,
                    link_preview,
                    expires_at,
                };
                let wire_raw = postcard::to_allocvec(&wire_body)
                    .map_err(|e| DaemonError::Proto(rune_proto::ProtoError::Serialization(e.to_string())))?;
                let mut delivered = false;
                let mut last_err = None;
                for x25519 in &peer_x25519_keys {
                    let ratcheted_raw = self
                        .ratchet_encrypt_dm_payload(
                            PrivacyLevel::SuperSecret,
                            peer,
                            x25519,
                            &wire_raw,
                            now,
                        )
                        .await?;
                    let packet = seal_for_peer(x25519, &ratcheted_raw, AAD_SEALED_OUTBOX)?;
                    let sig = {
                        let s = self.profiles.active_session().ok_or(DaemonError::ProfileLocked)?;
                        sign_peer_dm(&s.identity, &msg_id, peer, PrivacyLevel::SuperSecret, &packet, now)?
                    };
                    let wire_req = PeerWireRequest::DirectMessage {
                        msg_id,
                        sender_rune_id: my_id,
                        sender_device_id: my_dev_id,
                        recipient_rune_id: *peer,
                        privacy_level: PrivacyLevel::SuperSecret,
                        packet,
                        timestamp: now,
                        signature: sig,
                    };
                    match self
                        .send_peer_wire_request_direct_or_relay(
                            peer,
                            &wire_req,
                            true,
                            friend_node.as_ref(),
                        )
                        .await
                    {
                        Ok(_) => delivered = true,
                        Err(e) => last_err = Some(e),
                    }
                }
                if !delivered {
                    return Err(last_err.unwrap_or(DaemonError::PeerOffline));
                }

                // Store ONLY in RAM buffer!
                self.profiles
                    .record_local_message_with_ttl(
                        &scope_id,
                        channel_id,
                        msg_id,
                        chat_level,
                        PrivacyLevel::SuperSecret,
                        my_id,
                        &body,
                        Some(*peer),
                        now,
                        None,
                    )
                    .await?;
                Ok(msg_id)
            }
        }
    }

    /// Encrypts `wire_raw` with a per-device Signal Double Ratchet (`RDR3`), providing true
    /// per-message Forward Secrecy (FS) and Post-Compromise Security (PCS).
    /// Persists updated state under DEK (`Shadow`) or `SecretLayerKey` (`Secret`), or keeps
    /// it strictly in RAM (`SuperSecret`, burned on close/lock).
    pub(super) async fn ratchet_encrypt_dm_payload(
        &mut self,
        privacy_level: PrivacyLevel,
        peer: &RuneId,
        peer_x25519: &rune_proto::X25519PublicKeyBytes,
        wire_raw: &[u8],
        now: i64,
    ) -> Result<Vec<u8>, DaemonError> {
        let (my_id, my_x25519) = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            (s.identity.rune_id(), s.device.x25519_public())
        };

        // Load existing active Double Ratchet session for `(privacy_level, peer, peer_x25519)` if present.
        let existing_sid: Option<[u8; 16]> = if privacy_level == PrivacyLevel::SuperSecret {
            self.super_secret_active_ratchet
                .get(&(*peer, peer_x25519.0))
                .copied()
        } else {
            let ptr_key = dm_ratchet_active_ptr_key(privacy_level, peer, peer_x25519);
            self.profiles
                .load_dm_ratchet_bytes(&ptr_key, privacy_level)
                .await
                .ok()
                .flatten()
                .and_then(|b| b.as_slice().try_into().ok())
        };

        let mut entry_opt: Option<StoredDmRatchetEntry> = None;
        if let Some(sid) = existing_sid {
            if privacy_level == PrivacyLevel::SuperSecret {
                entry_opt = self.super_secret_ratchets.get(&(*peer, sid)).cloned();
            } else {
                let sess_key = dm_ratchet_session_key(privacy_level, peer, &sid);
                if let Ok(Some(raw)) = self
                    .profiles
                    .load_dm_ratchet_bytes(&sess_key, privacy_level)
                    .await
                {
                    entry_opt = postcard::from_bytes::<StoredDmRatchetEntry>(&raw).ok();
                }
            }
        }

        let mut entry = match entry_opt {
            Some(e) => e,
            None => {
                let mut sid = [0u8; 16];
                OsRng.fill_bytes(&mut sid);
                let aad = dm_ratchet_context_aad(privacy_level, &my_id, peer, &sid);
                let (mut init_sec, init_pub) = DmRatchetState::generate_ephemeral_secret();
                let dh_shared = x25519_dh_shared(&init_sec, peer_x25519);
                init_sec.zeroize();
                let root = derive_initial_root_key(&dh_shared, &aad)?;
                let state = DmRatchetState::init_initiator(&root, *peer_x25519)?;
                StoredDmRatchetEntry {
                    session_id: sid,
                    init_ephem_pub: Some(init_pub),
                    state,
                }
            }
        };

        let aad = dm_ratchet_context_aad(privacy_level, &my_id, peer, &entry.session_id);
        let msg = entry.state.encrypt(wire_raw, &aad)?;

        let wire_pkt = DmRatchetWirePacket {
            magic: DM_RATCHET_WIRE_MAGIC,
            session_id: entry.session_id,
            sender_x25519: my_x25519,
            init_ephem_pub: entry.init_ephem_pub,
            msg,
        };

        // Write-ahead persist advanced ratchet state BEFORE sending!
        if privacy_level == PrivacyLevel::SuperSecret {
            self.super_secret_active_ratchet
                .insert((*peer, peer_x25519.0), entry.session_id);
            self.super_secret_ratchets
                .insert((*peer, entry.session_id), entry);
        } else {
            let sess_key = dm_ratchet_session_key(privacy_level, peer, &entry.session_id);
            let ptr_key = dm_ratchet_active_ptr_key(privacy_level, peer, peer_x25519);
            let encoded = Zeroizing::new(
                postcard::to_allocvec(&entry)
                    .map_err(|e| DaemonError::Proto(rune_proto::ProtoError::Serialization(e.to_string())))?,
            );
            self.profiles
                .save_dm_ratchet_bytes(&sess_key, privacy_level, &encoded, now)
                .await?;
            self.profiles
                .save_dm_ratchet_bytes(&ptr_key, privacy_level, &entry.session_id, now)
                .await?;
        }

        postcard::to_allocvec(&wire_pkt)
            .map_err(|e| DaemonError::Proto(rune_proto::ProtoError::Serialization(e.to_string())))
    }

    /// Decrypts a `DmRatchetWirePacket` (`RDR3`) advancing the Double Ratchet (FS + PCS),
    /// or passes legacy plain `DirectMessageWireBody` bytes through unchanged for backwards compat.
    pub(super) async fn ratchet_decrypt_dm_payload(
        &mut self,
        privacy_level: PrivacyLevel,
        sender_rune_id: &RuneId,
        plain_bytes: &[u8],
        now: i64,
    ) -> Result<Vec<u8>, DaemonError> {
        if plain_bytes.len() < DM_RATCHET_WIRE_MAGIC.len()
            || plain_bytes[..DM_RATCHET_WIRE_MAGIC.len()] != DM_RATCHET_WIRE_MAGIC
        {
            return Ok(plain_bytes.to_vec());
        }
        let wire_pkt: DmRatchetWirePacket = postcard::from_bytes(plain_bytes)
            .map_err(|e| DaemonError::Proto(rune_proto::ProtoError::Serialization(e.to_string())))?;
        if wire_pkt.magic != DM_RATCHET_WIRE_MAGIC {
            return Ok(plain_bytes.to_vec());
        }

        let (my_id, dev_x_secret) = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            let (_, x_sec) = s.device.to_secret_bytes();
            (s.identity.rune_id(), Zeroizing::new(x_sec))
        };

        let aad = dm_ratchet_context_aad(privacy_level, sender_rune_id, &my_id, &wire_pkt.session_id);

        let mut entry_opt: Option<StoredDmRatchetEntry> =
            if privacy_level == PrivacyLevel::SuperSecret {
                self.super_secret_ratchets
                    .get(&(*sender_rune_id, wire_pkt.session_id))
                    .cloned()
            } else {
                let sess_key =
                    dm_ratchet_session_key(privacy_level, sender_rune_id, &wire_pkt.session_id);
                if let Ok(Some(raw)) = self
                    .profiles
                    .load_dm_ratchet_bytes(&sess_key, privacy_level)
                    .await
                {
                    postcard::from_bytes::<StoredDmRatchetEntry>(&raw).ok()
                } else {
                    None
                }
            };

        let mut entry = match entry_opt.take() {
            Some(e) => e,
            None => {
                let init_pub = wire_pkt.init_ephem_pub.ok_or_else(|| {
                    DaemonError::InvalidState(
                        "missing initial ephemeral key for unknown Double Ratchet session".into(),
                    )
                })?;
                let dh_shared = {
                    let s = self
                        .profiles
                        .active_session()
                        .ok_or(DaemonError::ProfileLocked)?;
                    Zeroizing::new(s.device.diffie_hellman(&init_pub))
                };
                let root = derive_initial_root_key(&dh_shared, &aad)?;
                let state = DmRatchetState::init_responder(&root, *dev_x_secret);
                StoredDmRatchetEntry {
                    session_id: wire_pkt.session_id,
                    init_ephem_pub: None,
                    state,
                }
            }
        };

        let decrypted = entry.state.decrypt(&wire_pkt.msg, &aad)?;
        // Once we've decrypted a message from peer on this session, handshake is established!
        entry.init_ephem_pub = None;

        if privacy_level == PrivacyLevel::SuperSecret {
            self.super_secret_active_ratchet
                .insert((*sender_rune_id, wire_pkt.sender_x25519.0), entry.session_id);
            self.super_secret_ratchets
                .insert((*sender_rune_id, entry.session_id), entry);
        } else {
            let sess_key =
                dm_ratchet_session_key(privacy_level, sender_rune_id, &entry.session_id);
            let ptr_key =
                dm_ratchet_active_ptr_key(privacy_level, sender_rune_id, &wire_pkt.sender_x25519);
            let encoded = Zeroizing::new(
                postcard::to_allocvec(&entry)
                    .map_err(|e| DaemonError::Proto(rune_proto::ProtoError::Serialization(e.to_string())))?,
            );
            self.profiles
                .save_dm_ratchet_bytes(&sess_key, privacy_level, &encoded, now)
                .await?;
            self.profiles
                .save_dm_ratchet_bytes(&ptr_key, privacy_level, &entry.session_id, now)
                .await?;
        }

        Ok(decrypted)
    }

    /// Returns active non-revoked X25519 keys of our OTHER linked devices (excluding this device).
    pub(super) async fn resolve_other_own_x25519_keys(&self) -> Vec<rune_proto::X25519PublicKeyBytes> {
        let Some((pid, my_id, my_x)) = self.profiles.active_session().map(|s| {
            (
                s.profile_id,
                s.identity.rune_id(),
                s.device.x25519_public(),
            )
        }) else {
            return Vec::new();
        };
        let Ok(Some(card)) = self.profiles.storage().load_user_profile(pid, &my_id).await else {
            return Vec::new();
        };
        let revoked: std::collections::HashSet<_> = card
            .revoked_devices
            .iter()
            .map(|r| r.device_pubkey)
            .collect();
        let mut out = Vec::new();
        for dev in &card.devices {
            if !revoked.contains(&dev.device_pubkey)
                && dev.device_x25519_pubkey != my_x
                && !out.contains(&dev.device_x25519_pubkey)
            {
                out.push(dev.device_x25519_pubkey);
            }
        }
        out
    }

    /// Returns `true` if `scope_id` refers to an active RAM-only `SuperSecret` DM sub-chat.
    pub(super) fn is_super_secret_scope(&self, scope_id: &str) -> bool {
        if let Some(rest) = scope_id.strip_prefix("dm:")
            && let Some((_, cid_str)) = rest.split_once(':')
            && let Ok(cid_uuid) = Uuid::parse_str(cid_str)
        {
            return self
                .ephemeral_super_secret_chats
                .contains_key(&ChatId(cid_uuid));
        }
        false
    }

    /// Edits a DM or Group DM message locally AND propagates `PeerChatControlKind::MessageEdit`
    /// to the DM peer (or all Group DM members) so edits stay synchronized across participants!
    pub async fn edit_direct_or_group_message(
        &mut self,
        scope_id: &str,
        channel_id: ChannelId,
        target_msg_id: MessageId,
        new_body: String,
    ) -> Result<i64, DaemonError> {
        let edited_at = unix_now();
        let (pid, my_id) = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            (s.profile_id, s.identity.rune_id())
        };
        let updated = self
            .profiles
            .edit_local_message(
                scope_id,
                channel_id,
                target_msg_id,
                my_id,
                &new_body,
                edited_at,
            )
            .await?;
        if !updated {
            return Err(DaemonError::InvalidState(
                "cannot edit another user's message".into(),
            ));
        }
        if let Some(rest) = scope_id.strip_prefix("dm:") {
            let (peer_hex, chat_id_opt) = match rest.split_once(':') {
                Some((p, c)) => (p, Uuid::parse_str(c).ok().map(ChatId)),
                None => (rest, None),
            };
            if let Ok(pk) = rune_proto::PublicKeyBytes::from_hex(peer_hex) {
                let peer = RuneId(pk);
                let allow_mb = self.profiles.active_session().is_some_and(|s| {
                    if let Some(cid) = chat_id_opt {
                        !self.ephemeral_super_secret_chats.contains_key(&cid)
                            && s.social_graph
                                .dm_chats
                                .get(&cid)
                                .is_none_or(|c| c.chat_level == PrivacyLevel::Common)
                    } else {
                        s.social_graph
                            .friends
                            .get(&peer)
                            .is_none_or(|f| f.chat_level == PrivacyLevel::Common)
                    }
                });
                self.send_peer_control_or_mailbox(
                    &peer,
                    PeerChatControlKind::MessageEdit {
                        scope_id: scope_id.to_string(),
                        channel_id,
                        target_msg_id,
                        new_body: new_body.clone(),
                        edited_at,
                    },
                    allow_mb,
                )
                .await;
                // Multi-device self-copy for Common DM edits so our other linked devices stay synced!
                if allow_mb {
                    let other_own_keys = self.resolve_other_own_x25519_keys().await;
                    if !other_own_keys.is_empty() {
                        let ctrl = PeerChatControlKind::MessageEdit {
                            scope_id: scope_id.to_string(),
                            channel_id,
                            target_msg_id,
                            new_body,
                            edited_at,
                        };
                        if let Ok(raw) =
                            postcard::to_allocvec(&MailboxWirePayload::PeerControl { control: ctrl })
                            && let Some(bytes) = self.profiles.active_session().and_then(|s| {
                                seal_authenticated_for_devices(
                                    &s.device,
                                    s.device_cert.clone(),
                                    my_id,
                                    &other_own_keys,
                                    AAD_COMMON_MAILBOX_DM,
                                    b"mailbox-v2",
                                    &raw,
                                )
                                .ok()
                                .and_then(|e| postcard::to_allocvec(&e).ok())
                            })
                        {
                            let _ = self
                                .push_mailbox_replicated(&my_id, MessageId::new(), bytes, None)
                                .await;
                        }
                    }
                }
            }
        } else if let Some(hex_gid) = scope_id.strip_prefix("group:")
            && let Ok(pk) = rune_proto::PublicKeyBytes::from_hex(hex_gid)
        {
            let gid = GroupId(pk);
            if let Ok(Some(cfg)) = self
                .profiles
                .storage()
                .load_latest_group_config(pid, &gid)
                .await
            {
                let allow_mb = cfg.chat_level == PrivacyLevel::Common;
                let ctrl = PeerChatControlKind::MessageEdit {
                    scope_id: scope_id.to_string(),
                    channel_id,
                    target_msg_id,
                    new_body,
                    edited_at,
                };
                let mut deliveries: Vec<(RuneId, PeerChatControlKind)> = cfg
                    .members
                    .keys()
                    .copied()
                    .filter(|m| *m != my_id)
                    .map(|m| (m, ctrl.clone()))
                    .collect();
                let mut other_own = self.resolve_other_own_x25519_keys().await;
                if other_own.is_empty() {
                    let siblings = self.sync_own_profile_card_from_nodes().await;
                    other_own = siblings.into_iter().map(|(_, x)| x).collect();
                }
                if !other_own.is_empty() {
                    deliveries.push((my_id, ctrl));
                }
                self.send_peer_controls_parallel(deliveries, allow_mb, cfg.primary_node.as_ref())
                    .await;
            }
        }
        Ok(edited_at)
    }

    /// Deletes a DM or Group DM message locally AND propagates `PeerChatControlKind::MessageDelete`
    /// to the DM peer (or all Group DM members) so deletions stay synchronized across participants!
    pub async fn delete_direct_or_group_message(
        &mut self,
        scope_id: &str,
        channel_id: ChannelId,
        target_msg_id: MessageId,
    ) -> Result<(), DaemonError> {
        let deleted_at = unix_now();
        let (pid, my_id) = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            (s.profile_id, s.identity.rune_id())
        };
        let _ = self
            .profiles
            .mark_local_message_deleted(scope_id, channel_id, target_msg_id)
            .await?;
        self.profiles.delete_super_secret_ram_msg(&target_msg_id);

        if let Some(rest) = scope_id.strip_prefix("dm:") {
            let (peer_hex, chat_id_opt) = match rest.split_once(':') {
                Some((p, c)) => (p, Uuid::parse_str(c).ok().map(ChatId)),
                None => (rest, None),
            };
            if let Ok(pk) = rune_proto::PublicKeyBytes::from_hex(peer_hex) {
                let peer = RuneId(pk);
                let allow_mb = self.profiles.active_session().is_some_and(|s| {
                    if let Some(cid) = chat_id_opt {
                        !self.ephemeral_super_secret_chats.contains_key(&cid)
                            && s.social_graph
                                .dm_chats
                                .get(&cid)
                                .is_none_or(|c| c.chat_level == PrivacyLevel::Common)
                    } else {
                        s.social_graph
                            .friends
                            .get(&peer)
                            .is_none_or(|f| f.chat_level == PrivacyLevel::Common)
                    }
                });
                self.send_peer_control_or_mailbox(
                    &peer,
                    PeerChatControlKind::MessageDelete {
                        scope_id: scope_id.to_string(),
                        channel_id,
                        target_msg_id,
                        deleted_at,
                    },
                    allow_mb,
                )
                .await;
                // Multi-device self-copy for Common DM deletes so our other linked devices stay synced!
                if allow_mb {
                    let other_own_keys = self.resolve_other_own_x25519_keys().await;
                    if !other_own_keys.is_empty() {
                        let ctrl = PeerChatControlKind::MessageDelete {
                            scope_id: scope_id.to_string(),
                            channel_id,
                            target_msg_id,
                            deleted_at,
                        };
                        if let Ok(raw) =
                            postcard::to_allocvec(&MailboxWirePayload::PeerControl { control: ctrl })
                            && let Some(bytes) = self.profiles.active_session().and_then(|s| {
                                seal_authenticated_for_devices(
                                    &s.device,
                                    s.device_cert.clone(),
                                    my_id,
                                    &other_own_keys,
                                    AAD_COMMON_MAILBOX_DM,
                                    b"mailbox-v2",
                                    &raw,
                                )
                                .ok()
                                .and_then(|e| postcard::to_allocvec(&e).ok())
                            })
                        {
                            let _ = self
                                .push_mailbox_replicated(&my_id, MessageId::new(), bytes, None)
                                .await;
                        }
                    }
                }
            }
        } else if let Some(hex_gid) = scope_id.strip_prefix("group:")
            && let Ok(pk) = rune_proto::PublicKeyBytes::from_hex(hex_gid)
        {
            let gid = GroupId(pk);
            if let Ok(Some(cfg)) = self
                .profiles
                .storage()
                .load_latest_group_config(pid, &gid)
                .await
            {
                let allow_mb = cfg.chat_level == PrivacyLevel::Common;
                let ctrl = PeerChatControlKind::MessageDelete {
                    scope_id: scope_id.to_string(),
                    channel_id,
                    target_msg_id,
                    deleted_at,
                };
                let mut deliveries: Vec<(RuneId, PeerChatControlKind)> = cfg
                    .members
                    .keys()
                    .copied()
                    .filter(|m| *m != my_id)
                    .map(|m| (m, ctrl.clone()))
                    .collect();
                let mut other_own = self.resolve_other_own_x25519_keys().await;
                if other_own.is_empty() {
                    let siblings = self.sync_own_profile_card_from_nodes().await;
                    other_own = siblings.into_iter().map(|(_, x)| x).collect();
                }
                if !other_own.is_empty() {
                    deliveries.push((my_id, ctrl));
                }
                self.send_peer_controls_parallel(deliveries, allow_mb, cfg.primary_node.as_ref())
                    .await;
            }
        }
        Ok(())
    }

    /// Physically wipes expired local TTL messages from `messages` & `secret_messages`.
    pub async fn purge_expired_local_messages(&self, now: i64) -> Result<u64, DaemonError> {
        self.profiles.purge_expired_local_messages(now).await
    }

    /// Local full-text search across DEK-decrypted `Common`/`Shadow` messages in RAM (0 plaintext on disk!)
    /// and optionally `Secret` messages (ONLY when `include_secret == true` and `secret_key` is unlocked).
    pub async fn search_messages(
        &self,
        query: &str,
        include_secret: bool,
        limit: u32,
    ) -> Result<Vec<SearchHit>, DaemonError> {
        let hits = self
            .profiles
            .search_local_messages(query, include_secret, limit, unix_now())
            .await?;
        let _ = self.events_tx.send(DaemonEvent::SearchResults {
            hits: hits.clone(),
        });
        Ok(hits)
    }

    /// Marks a message as read locally and notifies `peer` via `DeliveryReceipt::Read`
    /// ONLY if `social_graph.privacy_settings.send_read_receipts == true`.
    pub async fn mark_message_read(
        &mut self,
        scope_id: String,
        peer: Option<RuneId>,
        msg_id: MessageId,
    ) -> Result<(), DaemonError> {
        // SuperSecret invariant: NEVER persist receipts (or msg_id/scope_id metadata!) to SQLite,
        // including for per-message `SuperSecret` messages inside a Common/Shadow/Secret DM!
        if self.is_super_secret_scope(&scope_id) || self.profiles.is_super_secret_ram_msg(&msg_id) {
            return Ok(());
        }
        let now = unix_now();
        let (pid, my_id, send_read) = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            (
                s.profile_id,
                s.identity.rune_id(),
                s.social_graph.privacy_settings.send_read_receipts,
            )
        };
        self.profiles
            .storage()
            .upsert_receipt(
                pid,
                &StoredReceipt {
                    scope_id: scope_id.clone(),
                    msg_id,
                    by_pubkey: my_id,
                    status: ReceiptStatus::Read,
                    updated_at: now,
                },
            )
            .await?;

        if send_read {
            if let Some(p) = peer {
                let is_common_chat = self.profiles.active_session().is_none_or(|s| {
                    if let Some(rest) = scope_id.strip_prefix("dm:")
                        && let Some((_, cid_str)) = rest.split_once(':')
                        && let Ok(cid_uuid) = Uuid::parse_str(cid_str)
                    {
                        let cid = ChatId(cid_uuid);
                        if self.ephemeral_super_secret_chats.contains_key(&cid) {
                            return false;
                        }
                        return s
                            .social_graph
                            .dm_chats
                            .get(&cid)
                            .is_none_or(|c| c.chat_level == PrivacyLevel::Common);
                    }
                    true
                });
                self.send_peer_control_or_mailbox(
                    &p,
                    PeerChatControlKind::DeliveryReceipt {
                        scope_id: scope_id.clone(),
                        msg_id,
                        status: ReceiptStatus::Read,
                        at: now,
                    },
                    is_common_chat,
                )
                .await;
            } else if let Some(hex_gid) = scope_id.strip_prefix("group:")
                && let Ok(pk) = rune_proto::PublicKeyBytes::from_hex(hex_gid)
                && let Ok(Some(cfg)) = self
                    .profiles
                    .storage()
                    .load_latest_group_config(pid, &GroupId(pk))
                    .await
            {
                let allow_mb = cfg.chat_level == PrivacyLevel::Common;
                let targets: Vec<(RuneId, PeerChatControlKind)> = cfg
                    .members
                    .keys()
                    .copied()
                    .filter(|m| *m != my_id)
                    .map(|member| {
                        (
                            member,
                            PeerChatControlKind::DeliveryReceipt {
                                scope_id: scope_id.clone(),
                                msg_id,
                                status: ReceiptStatus::Read,
                                at: now,
                            },
                        )
                    })
                    .collect();
                if !targets.is_empty() {
                    self.send_peer_controls_parallel(targets, allow_mb, cfg.primary_node.as_ref())
                        .await;
                }
            }
        }
        let _ = self.events_tx.send(DaemonEvent::ReceiptUpdated {
            scope_id,
            msg_id,
            by: my_id,
            status: ReceiptStatus::Read,
            at: now,
        });
        Ok(())
    }

    /// Forwards a `Common` or `Shadow` message to another DM, group, or guild channel.
    /// Forwarding from `Secret` or `SuperSecret` is STRICTLY FORBIDDEN (`PrivacyLevelViolation`)!
    #[allow(clippy::too_many_arguments)]
    pub async fn forward_message(
        &mut self,
        source_scope_id: &str,
        source_msg_id: MessageId,
        target_peer: Option<RuneId>,
        target_chat_id: Option<ChatId>,
        target_guild_id: Option<GuildId>,
        target_channel_id: Option<ChannelId>,
        hide_original_sender: bool,
    ) -> Result<(MessageId, ForwardMeta), DaemonError> {
        self.forward_message_with_options(
            source_scope_id,
            None,
            source_msg_id,
            target_peer,
            target_chat_id,
            target_guild_id,
            target_channel_id,
            None,
            hide_original_sender,
            None,
            None,
        )
        .await
    }

    fn enforce_source_scope_forward_policy(&self, scope_id: &str) -> Result<(), DaemonError> {
        if let Some(rest) = scope_id.strip_prefix("dm:") {
            if let Some((_, cid_str)) = rest.split_once(':') {
                if let Ok(cid_uuid) = Uuid::parse_str(cid_str) {
                    let cid = ChatId(cid_uuid);
                    if self.ephemeral_super_secret_chats.contains_key(&cid) {
                        validate_forward_allowed(PrivacyLevel::SuperSecret)?;
                    }
                    if let Some(level) = self
                        .profiles
                        .active_session()
                        .and_then(|s| s.social_graph.dm_chats.get(&cid))
                        .map(|c| c.chat_level)
                    {
                        validate_forward_allowed(level)?;
                    }
                }
            } else if let Ok(pk) = rune_proto::PublicKeyBytes::from_hex(rest)
                && let Some(level) = self
                    .profiles
                    .active_session()
                    .and_then(|s| s.social_graph.friends.get(&RuneId(pk)))
                    .map(|f| f.chat_level)
            {
                validate_forward_allowed(level)?;
            }
        } else if let Some(gid_hex) = scope_id.strip_prefix("group:")
            && let Ok(pk) = rune_proto::PublicKeyBytes::from_hex(gid_hex)
            && let Some(level) = self
                .profiles
                .active_session()
                .and_then(|s| s.social_graph.groups.get(&GroupId(pk)))
                .map(|g| g.chat_level)
        {
            validate_forward_allowed(level)?;
        }
        Ok(())
    }

    /// Extended daemon-enforced forward supporting DM, Guild, and Group targets while
    /// strictly enforcing `validate_forward_allowed` against SQLite, current chat/group levels,
    /// scope/channel binding, TTL expiry, and active RAM sessions.
    #[allow(clippy::too_many_arguments)]
    pub async fn forward_message_with_options(
        &mut self,
        source_scope_id: &str,
        source_channel_id: Option<ChannelId>,
        source_msg_id: MessageId,
        target_peer: Option<RuneId>,
        target_chat_id: Option<ChatId>,
        target_guild_id: Option<GuildId>,
        target_channel_id: Option<ChannelId>,
        target_group_id: Option<GroupId>,
        hide_original_sender: bool,
        forwarded_sender_name: Option<String>,
        forwarded_original_time: Option<String>,
    ) -> Result<(MessageId, ForwardMeta), DaemonError> {
        self.enforce_source_scope_forward_policy(source_scope_id)?;

        let source_opt = self
            .profiles
            .read_single_message_for_forward(&source_msg_id)
            .await?;
        let Some(source) = source_opt else {
            // If not in SQLite, check if the scope is a peer with an active SuperSecret RAM session!
            let has_ss = self.profiles.active_session().is_some_and(|s| {
                !s.super_secret_sessions.is_empty() && source_scope_id.starts_with("dm:")
            });
            if has_ss {
                validate_forward_allowed(PrivacyLevel::SuperSecret)?;
            }
            return Err(DaemonError::InvalidState(
                "source message not found for forwarding".into(),
            ));
        };

        // Enforce privacy invariant on BOTH the message's stored privacy level and its actual scope!
        validate_forward_allowed(source.privacy_level)?;
        self.enforce_source_scope_forward_policy(&source.scope_id)?;

        if source.scope_id != source_scope_id {
            return Err(DaemonError::InvalidState(
                "source message does not belong to source_scope_id".into(),
            ));
        }
        if let Some(expected_ch) = source_channel_id
            && source.channel_id != expected_ch
        {
            return Err(DaemonError::InvalidState(
                "source message does not belong to source_channel_id".into(),
            ));
        }
        if source.expires_at.is_some_and(|exp| exp <= unix_now()) {
            return Err(DaemonError::InvalidState(
                "cannot forward expired message".into(),
            ));
        }

        let meta = ForwardMeta {
            original_sender: if hide_original_sender {
                None
            } else {
                Some(source.sender_pubkey)
            },
            original_created_at: source.created_at,
        };

        let forwarded_body = if forwarded_sender_name.is_some() || forwarded_original_time.is_some()
        {
            embed_forward_metadata_in_body(
                &source.body,
                if hide_original_sender {
                    None
                } else {
                    forwarded_sender_name.as_deref()
                },
                forwarded_original_time.as_deref(),
            )
        } else {
            scrub_forwarded_rich_body(&source.body, hide_original_sender)
        };

        let new_id = if let (Some(gid), Some(ch_id)) = (target_guild_id, target_channel_id) {
            self.send_guild_message_full(
                &gid,
                ch_id,
                forwarded_body,
                None,
                vec![],
                None,
                Some(meta.clone()),
                None,
                None,
            )
            .await?
        } else if let Some(group_id) = target_group_id {
            self.send_group_message(&group_id, forwarded_body, None)
                .await?
        } else if let Some(peer) = target_peer {
            let target_level = {
                let s = self
                    .profiles
                    .active_session()
                    .ok_or(DaemonError::ProfileLocked)?;
                if let Some(cid) = target_chat_id {
                    if self.ephemeral_super_secret_chats.contains_key(&cid) {
                        PrivacyLevel::SuperSecret
                    } else {
                        s.social_graph
                            .dm_chats
                            .get(&cid)
                            .map(|c| c.chat_level)
                            .unwrap_or(PrivacyLevel::Common)
                    }
                } else {
                    s.social_graph
                        .friends
                        .get(&peer)
                        .map(|f| f.chat_level)
                        .unwrap_or(PrivacyLevel::Common)
                }
            };
            self.send_direct_message_full(
                &peer,
                target_chat_id,
                target_channel_id.unwrap_or(DEFAULT_GROUP_CHANNEL_ID),
                target_level,
                forwarded_body,
                None,
                None,
                Some(meta.clone()),
                None,
                None,
            )
            .await?
        } else {
            return Err(DaemonError::InvalidState(
                "forward target must specify either (target_guild_id, target_channel_id), target_group_id, or target_peer"
                    .into(),
            ));
        };

        let _ = self.events_tx.send(DaemonEvent::MessageForwarded {
            msg_id: new_id,
            forwarded_from: meta.clone(),
        });
        Ok((new_id, meta))
    }

    /// Delivers queued Forward-Encrypted `Shadow` and `Secret` outbox items to `peer` directly
    /// over `iroh` P2P (or live RAM-only ephemeral relay) once `peer` is online (works even while `Secret` layer is locked!).
    pub async fn drain_p2p_outbox(&mut self, peer: &RuneId) -> Result<usize, DaemonError> {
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
            // Avoid spamming relay every second for items awaiting recipient `DeliveryReceipt`
            // (retry after 25s if still unconfirmed!).
            if let Some(&last_relay) = self.outbox_relay_sent_at.get(&item.msg_id)
                && now.saturating_sub(last_relay) < 25
            {
                continue;
            }
            let sig = {
                let s = self.profiles.active_session().ok_or(DaemonError::ProfileLocked)?;
                sign_peer_dm(&s.identity, &item.msg_id, peer, item.privacy_level, &packet, now)?
            };
            let wire_req = PeerWireRequest::DirectMessage {
                msg_id: item.msg_id,
                sender_rune_id: my_id,
                sender_device_id: my_dev_id,
                recipient_rune_id: *peer,
                privacy_level: item.privacy_level,
                packet,
                timestamp: now,
                signature: sig,
            };
            match self
                .send_peer_wire_request_direct_or_relay(peer, &wire_req, true, None)
                .await
            {
                Ok(P2pDeliveryPath::DirectAck) => {
                    self.outbox_relay_sent_at.remove(&item.msg_id);
                    self.profiles
                        .storage()
                        .remove_outbox_item(pid, &item.msg_id)
                        .await?;
                    delivered += 1;
                }
                Ok(P2pDeliveryPath::EphemeralRelay) => {
                    // Keep in local Forward-Encrypted Outbox until recipient confirms with
                    // `DeliveryReceipt::Delivered` (prevents message loss if peer closed laptop!).
                    self.outbox_relay_sent_at.insert(item.msg_id, now);
                    delivered += 1;
                }
                Err(_) => {}
            }
        }
        Ok(delivered)
    }

    /// Burns a `SuperSecret` RAM session locally (including its RAM-only Double Ratchet!)
    /// and optionally sends a signed P2P burn signal to peer.
    pub async fn close_super_secret_session(
        &mut self,
        peer: &RuneId,
        burn_for_both: bool,
    ) -> Result<(), DaemonError> {
        self.profiles.burn_super_secret_session(peer);
        self.ephemeral_super_secret_chats
            .retain(|_, rec| rec.peer != *peer);
        self.super_secret_active_ratchet
            .retain(|(p, _), _| p != peer);
        let burn_keys: Vec<(RuneId, [u8; 16])> = self
            .super_secret_ratchets
            .keys()
            .filter(|(p, _)| p == peer)
            .copied()
            .collect();
        for k in burn_keys {
            if let Some(mut entry) = self.super_secret_ratchets.remove(&k) {
                entry.state.burn();
            }
        }
        if burn_for_both
            && let Some((my_id, sig, now)) = self.profiles.active_session().map(|s| {
                let now = unix_now();
                let sig = sign_peer_burn(&s.identity, peer, now);
                (s.identity.rune_id(), sig, now)
            })
        {
            let req = PeerWireRequest::BurnSuperSecret {
                sender_rune_id: my_id,
                recipient_rune_id: *peer,
                timestamp: now,
                signature: sig,
            };
            let _ = self
                .send_peer_wire_request_direct_or_relay(peer, &req, true, None)
                .await;
        }
        let _ = self
            .events_tx
            .send(DaemonEvent::SuperSecretBurned { peer: *peer });
        Ok(())
    }

    /// Processes an authenticated `PeerChatControlKind` received via P2P or Mailbox.
    /// Returns any newly decrypted Group DM message so callers receive it synchronously.
    pub(super) async fn handle_peer_control_event(
        &mut self,
        sender_rune_id: RuneId,
        control: PeerChatControlKind,
        event_ts: i64,
    ) -> Result<Option<DecryptedLocalMessage>, DaemonError> {
        let (pid, my_id, is_blocked, is_friend) = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            (
                s.profile_id,
                s.identity.rune_id(),
                s.social_graph.blocked_users.contains(&sender_rune_id),
                s.social_graph.friends.contains_key(&sender_rune_id)
                    || sender_rune_id == s.identity.rune_id(),
            )
        };
        if is_blocked {
            return Ok(None);
        }

        match control {
            PeerChatControlKind::CreateDmChat {
                chat_id,
                chat_level,
                title,
            } => {
                if !is_friend {
                    return Ok(None);
                }
                // Strictly forbid remotely mutating or upgrading an ALREADY-EXISTING `chat_id`
                // (prevents attacker from hijacking an existing Common/Shadow chat into SuperSecret!).
                let already_exists = self.ephemeral_super_secret_chats.contains_key(&chat_id)
                    || self
                        .profiles
                        .active_session()
                        .is_some_and(|s| s.social_graph.dm_chats.contains_key(&chat_id));
                if already_exists {
                    return Ok(None);
                }
                let now = unix_now();
                let is_tombstoned = self.profiles.active_session().is_some_and(|s| {
                    s.social_graph
                        .deleted_dm_chats
                        .get(&chat_id)
                        .is_some_and(|&dt| dt >= event_ts)
                });
                if is_tombstoned {
                    return Ok(None);
                }
                if chat_level == PrivacyLevel::SuperSecret {
                    self.ephemeral_super_secret_chats.insert(
                        chat_id,
                        DmChatRecord {
                            chat_id,
                            peer: sender_rune_id,
                            chat_level: PrivacyLevel::SuperSecret,
                            title: title.clone(),
                            local_alias: None,
                            pinned: false,
                            sort_order: 0,
                            created_at: now,
                        },
                    );
                    if let Some(s) = self.profiles.active_session_mut() {
                        s.super_secret_sessions.entry(sender_rune_id).or_default();
                    }
                } else {
                    {
                        let s = self
                            .profiles
                            .active_session_mut()
                            .ok_or(DaemonError::ProfileLocked)?;
                        s.social_graph.dm_chats.entry(chat_id).or_insert(DmChatRecord {
                            chat_id,
                            peer: sender_rune_id,
                            chat_level,
                            title: title.clone(),
                            local_alias: None,
                            pinned: false,
                            sort_order: 0,
                            created_at: now,
                        });
                    }
                    self.profiles.save_active_social_graph(now).await?;
                }
                let _ = self.events_tx.send(DaemonEvent::DmChatCreated {
                    chat_id,
                    peer: sender_rune_id,
                    chat_level,
                    title,
                });
                Ok(None)
            }
            PeerChatControlKind::DowngradeDmChat { chat_id, new_level } => {
                if !is_friend || self.ephemeral_super_secret_chats.contains_key(&chat_id) {
                    return Ok(None);
                }
                let updated = {
                    let s = self
                        .profiles
                        .active_session_mut()
                        .ok_or(DaemonError::ProfileLocked)?;
                    if let Some(chat) = s.social_graph.dm_chats.get_mut(&chat_id) {
                        if chat.peer == sender_rune_id
                            && validate_chat_level_transition(chat.chat_level, new_level).is_ok()
                            && new_level < chat.chat_level
                        {
                            chat.chat_level = new_level;
                            true
                        } else {
                            false
                        }
                    } else {
                        false
                    }
                };
                if updated {
                    self.profiles.save_active_social_graph(unix_now()).await?;
                    let _ = self.events_tx.send(DaemonEvent::ChatPrivacyChanged {
                        chat_id: Some(chat_id),
                        peer: sender_rune_id,
                        new_level,
                    });
                }
                Ok(None)
            }
            PeerChatControlKind::GroupConfigUpdate {
                config,
                welcome_bytes,
                commit_bytes,
            } => {
                fn verify_standalone_group_config(cfg: &GroupConfig) -> bool {
                    if cfg.version == 0 || !cfg.is_member(&cfg.owner_pubkey) {
                        return false;
                    }
                    if cfg.version == 1 {
                        return verify_genesis_group_config(cfg).is_ok();
                    }
                    if cfg.prev_hash == Hash32::ZERO {
                        return false;
                    }
                    let Ok(sb) = cfg.canonical_signing_bytes() else {
                        return false;
                    };
                    rune_core::keys::verify_ed25519(&cfg.signed_by.0, &sb, &cfg.signature).is_ok()
                }

                let group_id = config.group_id;
                let prev_opt = self
                    .profiles
                    .storage()
                    .load_latest_group_config(pid, &group_id)
                    .await?;
                if let Some(prev) = prev_opt {
                    if config.version < prev.version {
                        return Ok(None);
                    }
                    // Same config version carrying a multi-device MLS Welcome or MLS Commit
                    // (e.g. sibling device onboarding or owner MLS leaf cleanup after a peer left).
                    if config.version == prev.version {
                        if config.config_hash().ok() != prev.config_hash().ok()
                            || !prev.is_member(&my_id)
                        {
                            return Ok(None);
                        }
                        if self.mls_group_dms.contains_key(&group_id) {
                            if let Some(commit) = commit_bytes
                                && let (Some(mls), Some(grp)) =
                                    (self.mls.as_ref(), self.mls_group_dms.get_mut(&group_id))
                                && mls
                                    .process_incoming_with_policy(grp, &commit, true, |summary| {
                                        authorize_group_staged_commit(
                                            &prev,
                                            summary,
                                            &sender_rune_id,
                                        )
                                    })
                                    .is_ok()
                            {
                                self.persist_mls_state().await?;
                            }
                        } else if let Some(welcome) = welcome_bytes
                            && let Some(mls) = self.mls.as_ref()
                            && let Ok(g) = mls.join_from_welcome(&welcome)
                            && g.group_id().as_slice() == group_id.0.as_bytes()
                            && mls.has_member_rune_id(&g, &prev.owner_pubkey)
                        {
                            self.mls_group_dms.insert(group_id, g);
                            self.group_device_join_req_ts.remove(&group_id);
                            self.persist_mls_state().await?;
                            let _ = self.events_tx.send(DaemonEvent::GroupUpdated {
                                group_id,
                                version: prev.version,
                                chat_level: prev.chat_level,
                            });
                        }
                        return Ok(None);
                    }

                    // Strict sequential verification first; if an intermediate version was missed
                    // while offline (`version > prev.version + 1`), accept only cryptographically
                    // signed configs that preserve the downgrade-only & owner-protection invariants.
                    let transition_ok = if verify_group_config_transition(&prev, &config).is_ok() {
                        true
                    } else if config.version > prev.version + 1
                        && verify_standalone_group_config(&config)
                        && config.chat_level <= prev.chat_level
                    {
                        if sender_rune_id == my_id {
                            true
                        } else {
                            let signer_was_member = prev.is_member(&config.signed_by);
                            let owner_protected = config.is_member(&prev.owner_pubkey)
                                || config.signed_by == prev.owner_pubkey;
                            signer_was_member && owner_protected
                        }
                    } else {
                        false
                    };
                    if !transition_ok {
                        return Ok(None);
                    }

                    self.profiles
                        .storage()
                        .save_group_config(pid, &config)
                        .await?;
                    if !config.is_member(&my_id) {
                        if let Some(mut grp) = self.mls_group_dms.remove(&group_id)
                            && let Some(mls) = self.mls.as_ref()
                        {
                            let _ = mls.delete_group(&mut grp);
                        }
                        self.group_device_join_req_ts.remove(&group_id);
                        let now = unix_now();
                        if let Some(s) = self.profiles.active_session_mut() {
                            let prev_joined = s
                                .social_graph
                                .groups
                                .remove(&group_id)
                                .map(|g| g.joined_at)
                                .unwrap_or(0);
                            let del_ts = now.max(prev_joined);
                            s.social_graph
                                .deleted_groups
                                .entry(group_id)
                                .and_modify(|t| *t = (*t).max(del_ts))
                                .or_insert(del_ts);
                        }
                        self.profiles.save_active_social_graph(now).await?;
                        self.persist_mls_state().await?;
                    } else {
                        let had_commit = commit_bytes.is_some();
                        if self.mls_group_dms.contains_key(&group_id) {
                            if let Some(commit) = commit_bytes
                                && let (Some(mls), Some(grp)) =
                                    (self.mls.as_ref(), self.mls_group_dms.get_mut(&group_id))
                            {
                                let _ =
                                    mls.process_incoming_with_policy(grp, &commit, true, |summary| {
                                        authorize_group_staged_commit(
                                            &config,
                                            summary,
                                            &sender_rune_id,
                                        )
                                    });
                                self.persist_mls_state().await?;
                            } else if !had_commit && config.owner_pubkey == my_id {
                                // Deterministic single committer (`config.owner_pubkey`'s primary
                                // device leaf) prunes MLS leaves of voluntarily departed members
                                // (including a former owner who handed ownership over to us!) so
                                // multi-device owners never race with concurrent cleanup commits.
                                let my_dev_id = self
                                    .profiles
                                    .active_session()
                                    .map(|s| s.device.device_id());
                                let departed: Vec<RuneId> = prev
                                    .members
                                    .keys()
                                    .copied()
                                    .filter(|m| !config.is_member(m))
                                    .collect();
                                let mut cleanup_commits = Vec::new();
                                if let (Some(mls), Some(grp), Some(dev_id)) = (
                                    self.mls.as_ref(),
                                    self.mls_group_dms.get_mut(&group_id),
                                    my_dev_id,
                                ) && mls.is_primary_device_in_group(grp, &my_id, &dev_id)
                                {
                                    for gone in departed {
                                        if mls.has_member_rune_id(grp, &gone)
                                            && let Ok(c) = mls.remove_member_by_rune_id(grp, &gone)
                                        {
                                            cleanup_commits.push(c);
                                        }
                                    }
                                }
                                if !cleanup_commits.is_empty() {
                                    self.persist_mls_state().await?;
                                    for c in cleanup_commits {
                                        self.broadcast_group_config_update(&config, Some(c), &[])
                                            .await;
                                    }
                                }
                            }
                        } else if let Some(welcome) = welcome_bytes
                            && let Some(mls) = self.mls.as_ref()
                            && let Ok(g) = mls.join_from_welcome(&welcome)
                            && g.group_id().as_slice() == group_id.0.as_bytes()
                            && mls.has_member_rune_id(&g, &config.owner_pubkey)
                        {
                            self.mls_group_dms.insert(group_id, g);
                            self.group_device_join_req_ts.remove(&group_id);
                            self.persist_mls_state().await?;
                        } else {
                            self.request_group_device_join(
                                &group_id,
                                config.primary_node.as_ref(),
                                false,
                            )
                            .await;
                        }

                        let now = unix_now();
                        if let Some(s) = self.profiles.active_session_mut() {
                            if let Some(rec) = s.social_graph.groups.get_mut(&group_id) {
                                rec.chat_level = config.chat_level;
                                if config.primary_node.is_some() {
                                    rec.primary_node = config.primary_node.clone();
                                }
                            } else {
                                let join_ts = s
                                    .social_graph
                                    .deleted_groups
                                    .get(&group_id)
                                    .map(|&dt| now.max(dt.saturating_add(1)))
                                    .unwrap_or(now);
                                s.social_graph.groups.insert(
                                    group_id,
                                    GroupMembershipRecord {
                                        group_id,
                                        primary_node: config.primary_node.clone(),
                                        chat_level: config.chat_level,
                                        local_alias: None,
                                        pinned: false,
                                        sort_order: 0,
                                        joined_at: join_ts,
                                    },
                                );
                            }
                        }
                        self.profiles.save_active_social_graph(now).await?;
                    }
                    let _ = self.events_tx.send(DaemonEvent::GroupUpdated {
                        group_id,
                        version: config.version,
                        chat_level: config.chat_level,
                    });
                } else {
                    // Brand-new group on this device: verify signature!
                    if !config.is_member(&my_id) {
                        // Sibling device notified us that we left a group we hadn't synced yet.
                        if sender_rune_id == my_id && verify_standalone_group_config(&config) {
                            let now = unix_now();
                            if let Some(s) = self.profiles.active_session_mut() {
                                let prev_joined = s
                                    .social_graph
                                    .groups
                                    .remove(&group_id)
                                    .map(|g| g.joined_at)
                                    .unwrap_or(0);
                                let del_ts = now.max(prev_joined);
                                s.social_graph
                                    .deleted_groups
                                    .entry(group_id)
                                    .and_modify(|t| *t = (*t).max(del_ts))
                                    .or_insert(del_ts);
                            }
                            self.profiles.save_active_social_graph(now).await?;
                        }
                        return Ok(None);
                    }

                    let valid_sig = if sender_rune_id == my_id {
                        verify_standalone_group_config(&config)
                    } else if config.version == 1 {
                        verify_genesis_group_config(&config).is_ok()
                    } else {
                        let signer_authorized = config.version > 1
                            && config.prev_hash != Hash32::ZERO
                            && config.signed_by == sender_rune_id
                            && (config.signed_by == config.owner_pubkey
                                || config
                                    .members
                                    .get(&config.signed_by)
                                    .is_some_and(|p| p.contains(GroupPermissions::INVITE)));
                        signer_authorized && verify_standalone_group_config(&config)
                    };
                    if !valid_sig {
                        return Ok(None);
                    }

                    let joined_mls = if let Some(welcome) = welcome_bytes.as_deref() {
                        let mls = self.mls.as_ref().ok_or(DaemonError::ProfileLocked)?;
                        match mls.join_from_welcome(welcome) {
                            Ok(g)
                                if g.group_id().as_slice() == group_id.0.as_bytes()
                                    && mls.has_member_rune_id(&g, &config.owner_pubkey) =>
                            {
                                Some(g)
                            }
                            _ => None,
                        }
                    } else {
                        None
                    };

                    // If `Welcome` belonged to a sibling device (or wasn't attached on self-sync),
                    // STILL persist `GroupConfig` + membership and ask our sibling device to add
                    // this device's KeyPackage into the MLS tree!
                    let has_sibling_devices = sender_rune_id == my_id
                        || !self.resolve_other_own_x25519_keys().await.is_empty()
                        || !self.sync_own_profile_card_from_nodes().await.is_empty();
                    if joined_mls.is_none() && !has_sibling_devices {
                        return Ok(None);
                    }

                    let needs_sibling_join = joined_mls.is_none();
                    if let Some(grp) = joined_mls {
                        self.mls_group_dms.insert(group_id, grp);
                        self.group_device_join_req_ts.remove(&group_id);
                    }
                    self.profiles
                        .storage()
                        .save_group_config(pid, &config)
                        .await?;
                    let now = unix_now();
                    if let Some(s) = self.profiles.active_session_mut() {
                        let join_ts = s
                            .social_graph
                            .deleted_groups
                            .get(&group_id)
                            .map(|&dt| now.max(dt.saturating_add(1)))
                            .unwrap_or(now);
                        s.social_graph.groups.insert(
                            group_id,
                            GroupMembershipRecord {
                                group_id,
                                primary_node: config.primary_node.clone(),
                                chat_level: config.chat_level,
                                local_alias: None,
                                pinned: false,
                                sort_order: 0,
                                joined_at: join_ts,
                            },
                        );
                    }
                    self.profiles.save_active_social_graph(now).await?;
                    self.persist_mls_state().await?;

                    if needs_sibling_join {
                        self.request_group_device_join(
                            &group_id,
                            config.primary_node.as_ref(),
                            true,
                        )
                        .await;
                    }

                    let _ = self.events_tx.send(DaemonEvent::GroupCreated {
                        group_id,
                        name: config.name.clone(),
                        chat_level: config.chat_level,
                    });
                }
                Ok(None)
            }
            PeerChatControlKind::GroupDeviceJoinRequest {
                group_id,
                device_id,
                key_package_bytes,
            } => {
                // Strictly accept multi-device MLS onboarding requests from our own account's
                // non-revoked sibling devices only!
                if sender_rune_id != my_id {
                    return Ok(None);
                }
                let my_dev_id = self
                    .profiles
                    .active_session()
                    .ok_or(DaemonError::ProfileLocked)?
                    .device
                    .device_id();
                if device_id == my_dev_id {
                    return Ok(None);
                }
                // Check revocation list on our own profile card.
                let is_revoked = self
                    .profiles
                    .storage()
                    .load_user_profile(pid, &my_id)
                    .await
                    .ok()
                    .flatten()
                    .is_some_and(|c| {
                        c.revoked_devices
                            .iter()
                            .any(|r| r.device_pubkey == device_id)
                    });
                if is_revoked {
                    return Ok(None);
                }
                // Verify KeyPackage cryptographically belongs to `(my_id, device_id)`.
                let Ok(kp_ident) = rune_core::mls::validate_key_package_bytes(
                    &key_package_bytes,
                    Some(&my_id),
                    true,
                ) else {
                    return Ok(None);
                };
                if kp_ident.device_id != device_id {
                    return Ok(None);
                }
                let Some(cfg) = self
                    .profiles
                    .storage()
                    .load_latest_group_config(pid, &group_id)
                    .await?
                else {
                    return Ok(None);
                };
                if !cfg.is_member(&my_id) {
                    return Ok(None);
                }
                let bundle_opt = {
                    let mls = self.mls.as_ref().ok_or(DaemonError::ProfileLocked)?;
                    let Some(grp) = self.mls_group_dms.get_mut(&group_id) else {
                        return Ok(None);
                    };
                    if mls.has_member_device(grp, &my_id, &device_id) {
                        None
                    } else {
                        match mls.stage_add_members_checked(
                            grp,
                            &[(key_package_bytes, Some(my_id))],
                            true,
                        ) {
                            Ok(b) => {
                                if mls.merge_pending_commit(grp).is_ok() {
                                    Some(b)
                                } else {
                                    let _ = mls.clear_pending_commit(grp);
                                    None
                                }
                            }
                            Err(_) => None,
                        }
                    }
                };
                let Some(bundle) = bundle_opt else {
                    return Ok(None);
                };
                self.persist_mls_state().await?;

                let allow_mb = cfg.chat_level == PrivacyLevel::Common;
                let mut deliveries: Vec<(RuneId, PeerChatControlKind)> = Vec::new();
                // Send fresh Welcome + latest GroupConfig to our sibling device!
                deliveries.push((
                    my_id,
                    PeerChatControlKind::GroupConfigUpdate {
                        config: Box::new(cfg.clone()),
                        welcome_bytes: Some(bundle.welcome_bytes),
                        commit_bytes: None,
                    },
                ));
                // Send MLS Commit (adding our sibling device leaf) to all other group members!
                for peer in cfg.members.keys().copied().filter(|p| *p != my_id) {
                    deliveries.push((
                        peer,
                        PeerChatControlKind::GroupConfigUpdate {
                            config: Box::new(cfg.clone()),
                            welcome_bytes: None,
                            commit_bytes: Some(bundle.commit_bytes.clone()),
                        },
                    ));
                }
                self.send_peer_controls_parallel(deliveries, allow_mb, cfg.primary_node.as_ref())
                    .await;
                Ok(None)
            }
            PeerChatControlKind::GroupSelfMessageCopy {
                group_id,
                channel_id,
                msg_id,
                privacy_level,
                body,
                expires_at,
                created_at,
            } => {
                if sender_rune_id != my_id {
                    return Ok(None);
                }
                if expires_at.is_some_and(|e| e <= unix_now()) {
                    return Ok(None);
                }
                let Some(cfg) = self
                    .profiles
                    .storage()
                    .load_latest_group_config(pid, &group_id)
                    .await?
                else {
                    self.request_group_device_join(&group_id, None, false).await;
                    return Ok(None);
                };
                if !cfg.is_member(&my_id) || validate_message_level(cfg.chat_level, privacy_level).is_err() {
                    return Ok(None);
                }
                if self.profiles.storage().has_message(pid, &msg_id).await? {
                    return Ok(None);
                }
                let scope_id = format!("group:{}", group_id.0);
                self.profiles
                    .record_local_message_with_ttl(
                        &scope_id,
                        channel_id,
                        msg_id,
                        cfg.chat_level,
                        privacy_level,
                        my_id,
                        &body,
                        None,
                        created_at,
                        expires_at,
                    )
                    .await?;
                let _ = self.events_tx.send(DaemonEvent::MessageReceived {
                    scope_id: scope_id.clone(),
                    channel_id,
                    msg_id,
                    sender: my_id,
                    privacy_level,
                    body: body.clone(),
                    created_at,
                    expires_at,
                    receipt_status: None,
                });
                Ok(Some(DecryptedLocalMessage {
                    msg_id,
                    scope_id,
                    channel_id,
                    privacy_level,
                    sender_pubkey: my_id,
                    body,
                    created_at,
                    edited_at: None,
                    is_deleted: false,
                    expires_at,
                }))
            }
            PeerChatControlKind::GroupEnvelope {
                group_id,
                msg_id,
                mls_epoch,
                ciphertext,
                expires_at,
            } => {
                if self.profiles.storage().has_message(pid, &msg_id).await? {
                    return Ok(None);
                }
                let Some(cfg) = self
                    .profiles
                    .storage()
                    .load_latest_group_config(pid, &group_id)
                    .await?
                else {
                    self.request_group_device_join(&group_id, None, false).await;
                    return Ok(None);
                };
                if !cfg.is_member(&sender_rune_id) || !cfg.is_member(&my_id) {
                    return Ok(None);
                }
                if cfg.chat_level == PrivacyLevel::Secret {
                    let locked = self
                        .profiles
                        .active_session()
                        .ok_or(DaemonError::ProfileLocked)?
                        .secret_key
                        .is_none();
                    if locked {
                        let deferred = IncomingP2pEvent::ChatControl {
                            sender_rune_id,
                            control: PeerChatControlKind::GroupEnvelope {
                                group_id,
                                msg_id,
                                mls_epoch,
                                ciphertext,
                                expires_at,
                            },
                        };
                        if let Ok(raw_ev) = postcard::to_allocvec(&deferred) {
                            let _ = self
                                .profiles
                                .storage()
                                .enqueue_pending_secret_inbox(pid, &raw_ev, unix_now())
                                .await;
                        } else if self.pending_secret_inbox.len() < MAX_PENDING_SECRET_INBOX {
                            self.pending_secret_inbox.push(deferred);
                        }
                        return Ok(None);
                    }
                }
                if !self.mls_group_dms.contains_key(&group_id) {
                    self.request_group_device_join(
                        &group_id,
                        cfg.primary_node.as_ref(),
                        false,
                    )
                    .await;
                    return Ok(None);
                }
                let event = {
                    let mls = self.mls.as_ref().ok_or(DaemonError::ProfileLocked)?;
                    let Some(grp) = self.mls_group_dms.get_mut(&group_id) else {
                        return Ok(None);
                    };
                    match mls.process_incoming_with_policy(grp, &ciphertext, true, |summary| {
                        authorize_group_staged_commit(&cfg, summary, &sender_rune_id)
                    }) {
                        Ok(ev) => ev,
                        Err(_) => return Ok(None),
                    }
                };
                self.persist_mls_state().await?;

                if let ProcessedMlsEvent::Application { sender, payload } = event {
                    if sender.rune_id != sender_rune_id {
                        return Ok(None);
                    }
                    let scope_id = format!("group:{}", group_id.0);
                    match *payload {
                        ChatPayload::MessageNew {
                            msg_id: inner_id,
                            channel_id,
                            privacy_level,
                            body,
                            expires_at: inner_exp,
                            created_at,
                            ..
                        } => {
                            let eff_exp = inner_exp.or(expires_at);
                            if eff_exp.is_some_and(|e| e <= unix_now()) {
                                return Ok(None);
                            }
                            if validate_message_level(cfg.chat_level, privacy_level).is_err() {
                                return Ok(None);
                            }
                            let text = body.as_inline_str().unwrap_or("").to_string();
                            self.profiles
                                .record_local_message_with_ttl(
                                    &scope_id,
                                    channel_id,
                                    inner_id,
                                    cfg.chat_level,
                                    privacy_level,
                                    sender.rune_id,
                                    &text,
                                    None,
                                    created_at,
                                    eff_exp,
                                )
                                .await?;
                            let _ = self.events_tx.send(DaemonEvent::MessageReceived {
                                scope_id: scope_id.clone(),
                                channel_id,
                                msg_id: inner_id,
                                sender: sender.rune_id,
                                privacy_level,
                                body: text.clone(),
                                created_at,
                                expires_at: eff_exp,
                                receipt_status: None,
                            });
                            return Ok(Some(DecryptedLocalMessage {
                                msg_id: inner_id,
                                scope_id,
                                channel_id,
                                privacy_level,
                                sender_pubkey: sender.rune_id,
                                body: text,
                                created_at,
                                edited_at: None,
                                is_deleted: false,
                                expires_at: eff_exp,
                            }));
                        }
                        ChatPayload::MessageEdit {
                            target_msg_id,
                            channel_id,
                            new_body,
                            edited_at,
                        } => {
                            let new_text = new_body.as_inline_str().unwrap_or("");
                            if self
                                .profiles
                                .edit_local_message(
                                    &scope_id,
                                    channel_id,
                                    target_msg_id,
                                    sender.rune_id,
                                    new_text,
                                    edited_at,
                                )
                                .await?
                            {
                                let _ = self.events_tx.send(DaemonEvent::MessageEdited {
                                    scope_id,
                                    channel_id,
                                    msg_id: target_msg_id,
                                    new_body: new_text.to_string(),
                                    edited_at,
                                });
                            }
                        }
                        ChatPayload::MessageDelete {
                            target_msg_id,
                            channel_id,
                            ..
                        } => {
                            let is_author = self
                                .profiles
                                .storage()
                                .get_message(pid, &target_msg_id)
                                .await
                                .ok()
                                .flatten()
                                .is_some_and(|m| {
                                    m.scope_id == scope_id && m.sender_pubkey == sender.rune_id
                                })
                                || self
                                    .profiles
                                    .storage()
                                    .get_secret_message(pid, &target_msg_id)
                                    .await
                                    .ok()
                                    .flatten()
                                    .is_some_and(|m| {
                                        m.scope_id == scope_id && m.sender_pubkey == sender.rune_id
                                    });
                            let can_mod = sender.rune_id == cfg.owner_pubkey
                                || cfg.has_permission(&sender.rune_id, GroupPermissions::KICK);
                            if is_author || can_mod {
                                let _ = self
                                    .profiles
                                    .mark_local_message_deleted(
                                        &scope_id,
                                        channel_id,
                                        target_msg_id,
                                    )
                                    .await?;
                                let _ = self.events_tx.send(DaemonEvent::MessageDeleted {
                                    scope_id,
                                    channel_id,
                                    msg_id: target_msg_id,
                                    deleted_by: sender.rune_id,
                                });
                            }
                        }
                        _ => {}
                    }
                }
                Ok(None)
            }
            PeerChatControlKind::DeliveryReceipt {
                scope_id,
                msg_id,
                status,
                at,
            } => {
                // Remap peer-perspective DM scope (`dm:<my_id>[:<chat_id>]`) to our local DM scope
                // (`dm:<sender_id>[:<chat_id>]`) and strictly validate ownership. For Group DM scopes,
                // accept receipts from any verified non-blocked member of that group even if not a 1:1 friend!
                let my_prefix = format!("dm:{}", my_id.0);
                let local_scope_id = if scope_id == my_prefix {
                    if !is_friend {
                        return Ok(None);
                    }
                    format!("dm:{}", sender_rune_id.0)
                } else if let Some(rest) = scope_id.strip_prefix(&format!("{my_prefix}:")) {
                    if !is_friend {
                        return Ok(None);
                    }
                    format!("dm:{}:{rest}", sender_rune_id.0)
                } else if let Some(hex_gid) = scope_id.strip_prefix("group:")
                    && let Ok(pk) = rune_proto::PublicKeyBytes::from_hex(hex_gid)
                    && self
                        .profiles
                        .storage()
                        .load_latest_group_config(pid, &GroupId(pk))
                        .await
                        .ok()
                        .flatten()
                        .is_some_and(|cfg| cfg.is_member(&sender_rune_id))
                {
                    scope_id
                } else {
                    return Ok(None);
                };
                // SuperSecret invariant: NEVER persist receipts to SQLite (including per-message SuperSecret)!
                if self.is_super_secret_scope(&local_scope_id)
                    || self.profiles.is_super_secret_ram_msg(&msg_id)
                {
                    return Ok(None);
                }
                // Confirmed delivery/read from peer -> safe to remove any relay-queued outbox copy!
                self.outbox_relay_sent_at.remove(&msg_id);
                let _ = self
                    .profiles
                    .storage()
                    .remove_outbox_item(pid, &msg_id)
                    .await;
                self.profiles
                    .storage()
                    .upsert_receipt(
                        pid,
                        &StoredReceipt {
                            scope_id: local_scope_id.clone(),
                            msg_id,
                            by_pubkey: sender_rune_id,
                            status,
                            updated_at: at,
                        },
                    )
                    .await?;
                let _ = self.events_tx.send(DaemonEvent::ReceiptUpdated {
                    scope_id: local_scope_id,
                    msg_id,
                    by: sender_rune_id,
                    status,
                    at,
                });
                Ok(None)
            }
            PeerChatControlKind::MessageEdit {
                scope_id,
                channel_id,
                target_msg_id,
                new_body,
                edited_at,
            } => {
                let my_prefix = format!("dm:{}", my_id.0);
                let local_scope = if sender_rune_id == my_id && scope_id.starts_with("dm:") {
                    // Multi-device self-copy of our own DM edit (scope_id is already our perspective!)
                    scope_id
                } else if scope_id == my_prefix {
                    if !is_friend {
                        return Ok(None);
                    }
                    format!("dm:{}", sender_rune_id.0)
                } else if let Some(rest) = scope_id.strip_prefix(&format!("{my_prefix}:")) {
                    if !is_friend {
                        return Ok(None);
                    }
                    format!("dm:{}:{rest}", sender_rune_id.0)
                } else if let Some(hex_gid) = scope_id.strip_prefix("group:")
                    && let Ok(pk) = rune_proto::PublicKeyBytes::from_hex(hex_gid)
                    && self
                        .profiles
                        .storage()
                        .load_latest_group_config(pid, &GroupId(pk))
                        .await
                        .ok()
                        .flatten()
                        .is_some_and(|cfg| cfg.is_member(&sender_rune_id))
                {
                    scope_id
                } else {
                    return Ok(None);
                };
                if self
                    .profiles
                    .edit_local_message(
                        &local_scope,
                        channel_id,
                        target_msg_id,
                        sender_rune_id,
                        &new_body,
                        edited_at,
                    )
                    .await?
                {
                    let _ = self.events_tx.send(DaemonEvent::MessageEdited {
                        scope_id: local_scope,
                        channel_id,
                        msg_id: target_msg_id,
                        new_body,
                        edited_at,
                    });
                }
                Ok(None)
            }
            PeerChatControlKind::MessageDelete {
                scope_id,
                channel_id,
                target_msg_id,
                ..
            } => {
                let my_prefix = format!("dm:{}", my_id.0);
                let (local_scope, is_group_mod) =
                    if sender_rune_id == my_id && scope_id.starts_with("dm:") {
                        (scope_id, false)
                    } else if scope_id == my_prefix {
                        if !is_friend {
                            return Ok(None);
                        }
                        (format!("dm:{}", sender_rune_id.0), false)
                    } else if let Some(rest) = scope_id.strip_prefix(&format!("{my_prefix}:")) {
                        if !is_friend {
                            return Ok(None);
                        }
                        (format!("dm:{}:{rest}", sender_rune_id.0), false)
                    } else if let Some(hex_gid) = scope_id.strip_prefix("group:")
                        && let Ok(pk) = rune_proto::PublicKeyBytes::from_hex(hex_gid)
                        && let Some(cfg) = self
                            .profiles
                            .storage()
                            .load_latest_group_config(pid, &GroupId(pk))
                            .await
                            .ok()
                            .flatten()
                        && cfg.is_member(&sender_rune_id)
                    {
                        let can_mod = sender_rune_id == cfg.owner_pubkey
                            || cfg.has_permission(&sender_rune_id, GroupPermissions::KICK);
                        (scope_id, can_mod)
                    } else {
                        return Ok(None);
                    };
                let is_ram_super_secret = self.profiles.is_super_secret_ram_msg(&target_msg_id);
                let is_author = self
                    .profiles
                    .storage()
                    .get_message(pid, &target_msg_id)
                    .await
                    .ok()
                    .flatten()
                    .is_some_and(|m| {
                        m.scope_id == local_scope && m.sender_pubkey == sender_rune_id
                    })
                    || self
                        .profiles
                        .storage()
                        .get_secret_message(pid, &target_msg_id)
                        .await
                        .ok()
                        .flatten()
                        .is_some_and(|m| {
                            m.scope_id == local_scope && m.sender_pubkey == sender_rune_id
                        });
                if is_author || is_group_mod || is_ram_super_secret {
                    let _ = self
                        .profiles
                        .mark_local_message_deleted(&local_scope, channel_id, target_msg_id)
                        .await?;
                    self.profiles.delete_super_secret_ram_msg(&target_msg_id);
                    let _ = self.events_tx.send(DaemonEvent::MessageDeleted {
                        scope_id: local_scope,
                        channel_id,
                        msg_id: target_msg_id,
                        deleted_by: sender_rune_id,
                    });
                }
                Ok(None)
            }
            PeerChatControlKind::ProfileCard(card) => {
                if card.rune_id != sender_rune_id || verify_user_profile_card(&card).is_err() {
                    return Ok(None);
                }
                if let Ok(Some(prev)) = self
                    .profiles
                    .storage()
                    .load_user_profile(pid, &sender_rune_id)
                    .await
                    && prev.updated_at > card.updated_at
                {
                    return Ok(None);
                }
                self.profiles
                    .storage()
                    .save_user_profile(pid, &card)
                    .await?;
                let mut graph_dirty = false;
                let latest_x = latest_active_device_x25519(&card);
                if let Some(s) = self.profiles.active_session_mut()
                    && let Some(f) = s.social_graph.friends.get_mut(&sender_rune_id)
                {
                    if f.display_name != card.display_name {
                        f.display_name = card.display_name.clone();
                        graph_dirty = true;
                    }
                    if let Some(lx) = latest_x
                        && f.x25519_pubkey != Some(lx)
                    {
                        f.x25519_pubkey = Some(lx);
                        graph_dirty = true;
                    }
                }
                if graph_dirty {
                    let _ = self.profiles.save_active_social_graph(unix_now()).await;
                }
                let _ = self.events_tx.send(DaemonEvent::ProfileUpdated {
                    card: *card,
                });
                Ok(None)
            }
            PeerChatControlKind::FriendHello {
                display_name,
                x25519_pubkey,
                routing_hints,
                profile_card,
                request_reciprocal,
            } => {
                if sender_rune_id == my_id {
                    return Ok(None);
                }
                // Never resurrect a friend who was explicitly deleted at or after this FriendHello!
                // Also ignore reciprocal replies (`!request_reciprocal`) for any deleted friend.
                let friend_deleted = self.profiles.active_session().is_some_and(|s| {
                    !s.social_graph.friends.contains_key(&sender_rune_id)
                        && s.social_graph
                            .deleted_friends
                            .get(&sender_rune_id)
                            .is_some_and(|&dt| !request_reciprocal || dt >= event_ts)
                });
                if friend_deleted {
                    return Ok(None);
                }
                let now = unix_now();
                let mut verified_card: Option<UserProfileCard> = None;
                if let Some(card) = profile_card
                    && card.rune_id == sender_rune_id
                    && verify_user_profile_card(&card).is_ok()
                {
                    let keep = self
                        .profiles
                        .storage()
                        .load_user_profile(pid, &sender_rune_id)
                        .await
                        .ok()
                        .flatten()
                        .is_none_or(|prev| card.updated_at >= prev.updated_at);
                    if keep {
                        let _ = self.profiles.storage().save_user_profile(pid, &card).await;
                        verified_card = Some(*card);
                    }
                }
                let final_name = verified_card
                    .as_ref()
                    .map(|c| c.display_name.clone())
                    .filter(|s| !s.trim().is_empty())
                    .or_else(|| (!display_name.trim().is_empty()).then_some(display_name))
                    .unwrap_or_else(|| sender_rune_id.short_display("user"));

                let (was_new_friend, my_name, my_x25519, my_hints) = {
                    let s = self
                        .profiles
                        .active_session_mut()
                        .ok_or(DaemonError::ProfileLocked)?;
                    for hint in &routing_hints {
                        let node_deleted = s.social_graph.deleted_known_nodes.contains_key(&hint.node_id)
                            && s.social_graph.known_node_added_at.get(&hint.node_id).copied().unwrap_or(0)
                                <= s.social_graph.deleted_known_nodes.get(&hint.node_id).copied().unwrap_or(0);
                        if !is_loopback_node(hint)
                            && !node_deleted
                            && !s.social_graph.known_nodes.iter().any(|n| n.node_id == hint.node_id)
                        {
                            s.social_graph.known_nodes.push(hint.clone());
                            s.social_graph
                                .known_node_added_at
                                .entry(hint.node_id)
                                .and_modify(|t| *t = (*t).max(now))
                                .or_insert(now);
                        }
                    }
                    let is_new = !s.social_graph.friends.contains_key(&sender_rune_id);
                    let add_ts = s
                        .social_graph
                        .deleted_friends
                        .get(&sender_rune_id)
                        .map(|&dt| now.max(dt.saturating_add(1)))
                        .unwrap_or(now);
                    s.social_graph
                        .friends
                        .entry(sender_rune_id)
                        .and_modify(|existing| {
                            existing.x25519_pubkey = Some(x25519_pubkey);
                            if !final_name.trim().is_empty() {
                                existing.display_name = final_name.clone();
                            }
                            for h in &routing_hints {
                                if !existing.routing_hints.iter().any(|n| n.node_id == h.node_id) {
                                    existing.routing_hints.push(h.clone());
                                }
                            }
                        })
                        .or_insert_with(|| FriendRecord {
                            rune_id: sender_rune_id,
                            x25519_pubkey: Some(x25519_pubkey),
                            display_name: final_name.clone(),
                            petname: None,
                            routing_hints: routing_hints.clone(),
                            chat_level: PrivacyLevel::Common,
                            pinned: false,
                            sort_order: 0,
                            added_at: add_ts,
                        });
                    let my_hints: Vec<NodeEndpoint> = s
                        .social_graph
                        .known_nodes
                        .iter()
                        .filter(|n| !is_loopback_node(n) && n.api_url.is_some())
                        .take(4)
                        .cloned()
                        .collect();
                    (is_new, s.display_name.clone(), s.device.x25519_public(), my_hints)
                };
                self.profiles.save_active_social_graph(now).await?;

                if let Some(card) = verified_card {
                    let _ = self.events_tx.send(DaemonEvent::ProfileUpdated { card });
                }
                if was_new_friend {
                    let _ = self.events_tx.send(DaemonEvent::FriendAdded {
                        rune_id: sender_rune_id,
                        display_name: final_name,
                    });
                }

                // Send one reciprocal FriendHello (with `request_reciprocal: false`) so the
                // initiator immediately receives our latest routing hints & profile card!
                if request_reciprocal {
                    let my_card = self.load_or_build_own_profile_card(pid, my_id, now).await;
                    self.send_peer_control_or_mailbox(
                        &sender_rune_id,
                        PeerChatControlKind::FriendHello {
                            display_name: my_name,
                            x25519_pubkey: my_x25519,
                            routing_hints: my_hints,
                            profile_card: my_card.map(Box::new),
                            request_reciprocal: false,
                        },
                        true,
                    )
                    .await;
                }
                Ok(None)
            }
            PeerChatControlKind::VoiceStateUpdate(state) => {
                if state.rune_id != sender_rune_id {
                    return Ok(None);
                }
                let _ = self.apply_remote_voice_state(*state);
                Ok(None)
            }
            PeerChatControlKind::PeerEndpointAnnounce { endpoint_addr_json } => {
                if !is_friend || self.hide_ip_relay_only {
                    return Ok(None);
                }
                if let Ok(addr) = serde_json::from_str::<EndpointAddr>(&endpoint_addr_json) {
                    let is_new = self
                        .peer_addrs
                        .get(&sender_rune_id)
                        .is_none_or(|existing| existing != &addr);
                    self.peer_addrs.insert(sender_rune_id, addr);
                    if is_new {
                        if let Some(my_json) =
                            self.p2p_addr().and_then(|a| serde_json::to_string(&a).ok())
                        {
                            let _ = self
                                .send_peer_chat_control(
                                    &sender_rune_id,
                                    PeerChatControlKind::PeerEndpointAnnounce {
                                        endpoint_addr_json: my_json,
                                    },
                                )
                                .await;
                        }
                        let _ = self.drain_p2p_outbox(&sender_rune_id).await;
                    }
                }
                Ok(None)
            }
            PeerChatControlKind::WhisperMessage {
                scope_id,
                channel_id,
                msg_id,
                recipients,
                body,
                created_at,
                expires_at,
            } => {
                if !recipients.contains(&my_id) && sender_rune_id != my_id {
                    return Ok(None);
                }
                if expires_at.is_some_and(|e| e <= unix_now()) {
                    return Ok(None);
                }
                // Verify sender belongs to the target guild or group (and is not banned).
                let chat_level = if let Some(hex_part) = scope_id.strip_prefix("guild:") {
                    let Ok(pk) = rune_proto::PublicKeyBytes::from_hex(hex_part) else {
                        return Ok(None);
                    };
                    let Some(cfg) = self
                        .profiles
                        .storage()
                        .load_latest_guild_config(pid, &GuildId(pk))
                        .await?
                    else {
                        return Ok(None);
                    };
                    if cfg.is_banned(&sender_rune_id) || !cfg.is_member(&sender_rune_id) {
                        return Ok(None);
                    }
                    PrivacyLevel::Common
                } else if let Some(hex_part) = scope_id.strip_prefix("group:") {
                    let Ok(pk) = rune_proto::PublicKeyBytes::from_hex(hex_part) else {
                        return Ok(None);
                    };
                    let Some(cfg) = self
                        .profiles
                        .storage()
                        .load_latest_group_config(pid, &GroupId(pk))
                        .await?
                    else {
                        return Ok(None);
                    };
                    if !cfg.is_member(&sender_rune_id) || !cfg.is_member(&my_id) {
                        return Ok(None);
                    }
                    cfg.chat_level
                } else {
                    return Ok(None);
                };

                self.profiles
                    .record_local_message_with_ttl(
                        &scope_id,
                        channel_id,
                        msg_id,
                        chat_level,
                        chat_level,
                        sender_rune_id,
                        &body,
                        None,
                        created_at,
                        expires_at,
                    )
                    .await?;
                let _ = self.events_tx.send(DaemonEvent::MessageReceived {
                    scope_id: scope_id.clone(),
                    channel_id,
                    msg_id,
                    sender: sender_rune_id,
                    privacy_level: chat_level,
                    body: body.clone(),
                    created_at,
                    expires_at,
                    receipt_status: None,
                });
                Ok(Some(DecryptedLocalMessage {
                    msg_id,
                    scope_id,
                    channel_id,
                    privacy_level: chat_level,
                    sender_pubkey: sender_rune_id,
                    body,
                    created_at,
                    edited_at: None,
                    is_deleted: false,
                    expires_at,
                }))
            }
        }
    }

}
