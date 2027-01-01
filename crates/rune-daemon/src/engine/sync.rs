use super::*;

impl DaemonEngine {
    /// Processes a single sealed ephemeral relay packet pushed directly over `rune-node` WebSocket
    /// (`< 5 ms` delivery without HTTP polling!).
    pub async fn process_single_relayed_packet(
        &mut self,
        sender: RuneId,
        payload: Vec<u8>,
        dm_channel: ChannelId,
    ) -> Result<Vec<DecryptedLocalMessage>, DaemonError> {
        let my_id = self
            .profiles
            .active_session()
            .ok_or(DaemonError::ProfileLocked)?
            .identity
            .rune_id();
        let Some(p2p) = self.p2p.as_ref() else {
            return Ok(Vec::new());
        };
        let Ok(ev) = p2p.verify_relayed_request(my_id, sender, &payload).await else {
            return Ok(Vec::new());
        };
        self.process_p2p_event_batch(vec![ev], dm_channel).await
    }

    /// Handles a push trigger delivered from `NodeWsPool` or direct `iroh` P2P receive loop.
    pub async fn apply_push_action(&mut self, action: crate::node_ws::NodePushAction) {
        if self.profiles.active_session().is_none() {
            return;
        }
        let dm_chan = ChannelId(Uuid::nil());
        match action {
            crate::node_ws::NodePushAction::DrainP2pInbox => {
                let _ = self.process_incoming_p2p_events(dm_chan).await;
            }
            crate::node_ws::NodePushAction::EphemeralRelayPacket {
                sender, payload, ..
            } => {
                let _ = self
                    .process_single_relayed_packet(sender, payload, dm_chan)
                    .await;
            }
            crate::node_ws::NodePushAction::CallSignal { packet } => {
                if let Some(opened) = self.decrypt_call_signal_packet(packet) {
                    let room_id = Some(opened.room_id.clone());
                    let _ = self.events_tx.send(DaemonEvent::CallSignals {
                        room_id,
                        signals: vec![opened],
                    });
                }
            }
            crate::node_ws::NodePushAction::VoiceStateUpdated { state } => {
                let _ = self.apply_remote_voice_state(*state);
            }
            crate::node_ws::NodePushAction::VoicePeerDisconnected {
                room_id,
                rune_id,
                device_id,
                timestamp,
            } => {
                self.apply_voice_peer_disconnected(&room_id, &rune_id, &device_id, timestamp);
            }
            crate::node_ws::NodePushAction::EnvelopeDeleted {
                guild_id,
                msg_id,
                deleted_by,
            } => {
                if let Some(pid) = self.profiles.active_session().map(|s| s.profile_id)
                    && let Ok(Some(cfg)) = self
                        .profiles
                        .storage()
                        .load_latest_guild_config(pid, &guild_id)
                        .await
                {
                    let scope_id = format!("guild:{}", guild_id.0);
                    let msg_opt = self
                        .profiles
                        .storage()
                        .get_message(pid, &msg_id)
                        .await
                        .ok()
                        .flatten();
                    let is_author = msg_opt
                        .as_ref()
                        .is_some_and(|m| m.scope_id == scope_id && m.sender_pubkey == deleted_by);
                    let is_mod = cfg.has_permission(&deleted_by, RolePermissions::DELETE_ANY);
                    if let Some(existing) = msg_opt
                        && existing.scope_id == scope_id
                        && (is_author || is_mod)
                    {
                        let _ = self
                            .profiles
                            .mark_local_message_deleted(&scope_id, existing.channel_id, msg_id)
                            .await;
                        let _ = self.events_tx.send(DaemonEvent::MessageDeleted {
                            scope_id,
                            channel_id: existing.channel_id,
                            msg_id,
                            deleted_by,
                        });
                    }
                }
            }
            crate::node_ws::NodePushAction::SyncMailbox { node } => {
                if let Ok((dms, welcomes)) = self.sync_mailbox(&node, 0, dm_chan).await {
                    for dm in dms {
                        // Group/Whisper messages already broadcast inside `handle_peer_control_event`;
                        // emit here only for `dm:` CommonDm messages so UI never receives duplicates.
                        if dm.scope_id.starts_with("dm:") {
                            let _ = self.events_tx.send(DaemonEvent::MessageReceived {
                                scope_id: dm.scope_id,
                                channel_id: dm.channel_id,
                                msg_id: dm.msg_id,
                                sender: dm.sender_pubkey,
                                privacy_level: dm.privacy_level,
                                body: dm.body,
                                created_at: dm.created_at,
                                expires_at: dm.expires_at,
                                receipt_status: None,
                            });
                        }
                    }
                    for w in welcomes {
                        let _ = self.events_tx.send(DaemonEvent::GuildWelcomeReceived {
                            sender: w.sender,
                            guild_id: w.guild_id,
                            primary_node: w.primary_node,
                            welcome_bytes: w.welcome_bytes,
                        });
                    }
                }
            }
            crate::node_ws::NodePushAction::SyncGuild { guild_id } => {
                let _ = self.sync_guild(&guild_id, 0).await;
            }
            crate::node_ws::NodePushAction::SyncVault => {
                let _ = self.sync_vault_according_to_config().await;
            }
            crate::node_ws::NodePushAction::RefreshProfile { rune_id, node } => {
                let _ = self.fetch_user_profile(&node, &rune_id).await;
            }
            crate::node_ws::NodePushAction::AccountTombstone { tombstone } => {
                if let Ok(true) = self
                    .profiles
                    .apply_incoming_account_tombstone(&tombstone)
                    .await
                {
                    self.stop_session_subsystems().await;
                    let _ = self.events_tx.send(DaemonEvent::AccountWiped {
                        reason: "verified AccountTombstone pushed via node WebSocket".into(),
                    });
                }
            }
            crate::node_ws::NodePushAction::ResyncAll { reason } => {
                let _ = self.sync_vault_according_to_config().await;
                let nodes = self.collect_known_and_guild_nodes();
                for n in nodes.into_iter().take(4) {
                    let _ = self.sync_mailbox(&n, 0, dm_chan).await;
                }
                let gids: Vec<GuildId> = self
                    .profiles
                    .active_session()
                    .map(|s| s.social_graph.guilds.keys().copied().collect())
                    .unwrap_or_default();
                for gid in gids {
                    let _ = self.sync_guild(&gid, 0).await;
                }
                self.reconcile_missing_group_sync().await;
                let _ = self.events_tx.send(DaemonEvent::ResyncRequired { reason });
            }
        }
    }

    /// Polls a connected node's strictly RAM-only ephemeral relay (`GET /v1/relay/{my_id}/poll`),
    /// verifies every sealed `PeerWireRequest` signature + replay window, processes them through
    /// the exact same P2P pipeline, and flushes any queued offline `Shadow`/`Secret` outbox items.
    pub async fn poll_ephemeral_relay(
        &mut self,
        node: &NodeEndpoint,
        dm_channel: ChannelId,
    ) -> Result<Vec<DecryptedLocalMessage>, DaemonError> {
        let (pid, my_id) = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            (s.profile_id, s.identity.rune_id())
        };
        let announce_self = !self.invisible_status;
        let res = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            let dev_hex = s.device.device_id().0.to_hex();
            self.node_client
                .poll_ephemeral_relay_with_device(
                    node,
                    &s.identity,
                    &my_id,
                    Some(&dev_hex),
                    announce_self,
                )
                .await
        };
        let packets = match self.handle_node_result(res).await {
            Ok(pkts) => pkts,
            Err(DaemonError::RemoteNode {
                status: 404 | 405 | 501,
                ..
            }) => return Ok(Vec::new()),
            Err(e) => return Err(e),
        };

        let mut verified_events = Vec::new();
        if let Some(p2p) = self.p2p.as_ref() {
            for pkt in packets {
                if let Ok(ev) = p2p
                    .verify_relayed_request(my_id, pkt.sender, &pkt.payload)
                    .await
                {
                    verified_events.push(ev);
                }
            }
        }

        let msgs = self
            .process_p2p_event_batch(verified_events, dm_channel)
            .await?;

        // Opportunistically drain queued Shadow/Secret outbox items for any peer who just came online!
        let outbox_peers: BTreeSet<RuneId> = self
            .profiles
            .storage()
            .list_outbox(pid)
            .await
            .unwrap_or_default()
            .into_iter()
            .filter(|i| matches!(i.privacy_level, PrivacyLevel::Shadow | PrivacyLevel::Secret))
            .filter_map(|i| i.recipient_pubkey)
            .collect();
        for peer in outbox_peers {
            let _ = self.drain_p2p_outbox(&peer).await;
        }

        Ok(msgs)
    }

    /// Drains incoming direct P2P messages (`Shadow`/`Secret`/`SuperSecret`, Group DMs,
    /// 1-click DM chat updates, receipts, profiles, `VoiceState`, and `BurnSuperSecret`),
    /// including any sealed `Secret` packets persisted to SQLite while the Secret layer was locked!
    pub async fn process_incoming_p2p_events(
        &mut self,
        dm_channel: ChannelId,
    ) -> Result<Vec<DecryptedLocalMessage>, DaemonError> {
        let mut drained = std::mem::take(&mut self.pending_secret_inbox);
        if let Some((pid, secret_unlocked)) = self
            .profiles
            .active_session()
            .map(|s| (s.profile_id, s.secret_key.is_some()))
            && secret_unlocked
            && let Ok(rows) = self
                .profiles
                .storage()
                .drain_pending_secret_inbox(pid)
                .await
        {
            for raw_ev in rows {
                if let Ok(ev) = postcard::from_bytes::<IncomingP2pEvent>(&raw_ev) {
                    drained.push(ev);
                }
            }
        }
        if let Some(rx) = self.p2p_rx.as_mut() {
            while let Ok(ev) = rx.try_recv() {
                drained.push(ev);
            }
        }
        self.process_p2p_event_batch(drained, dm_channel).await
    }

    pub(super) async fn process_p2p_event_batch(
        &mut self,
        events: Vec<IncomingP2pEvent>,
        dm_channel: ChannelId,
    ) -> Result<Vec<DecryptedLocalMessage>, DaemonError> {
        let mut received = Vec::new();
        for ev in events {
            match ev {
                IncomingP2pEvent::BurnSuperSecret { sender_rune_id } => {
                    let is_allowed = self.profiles.active_session().is_some_and(|s| {
                        !s.social_graph.blocked_users.contains(&sender_rune_id)
                            && (sender_rune_id == s.identity.rune_id()
                                || s.social_graph.friends.contains_key(&sender_rune_id))
                    });
                    if !is_allowed {
                        continue;
                    }
                    self.profiles.burn_super_secret_session(&sender_rune_id);
                    self.ephemeral_super_secret_chats
                        .retain(|_, rec| rec.peer != sender_rune_id);
                    self.super_secret_active_ratchet
                        .retain(|(p, _), _| p != &sender_rune_id);
                    let burn_keys: Vec<(RuneId, [u8; 16])> = self
                        .super_secret_ratchets
                        .keys()
                        .filter(|(p, _)| p == &sender_rune_id)
                        .copied()
                        .collect();
                    for k in burn_keys {
                        if let Some(mut entry) = self.super_secret_ratchets.remove(&k) {
                            entry.state.burn();
                        }
                    }
                    let _ = self.events_tx.send(DaemonEvent::SuperSecretBurned {
                        peer: sender_rune_id,
                    });
                }
                IncomingP2pEvent::ChatControl {
                    sender_rune_id,
                    control,
                } => {
                    if let Some(msg) = self
                        .handle_peer_control_event(sender_rune_id, control, unix_now())
                        .await?
                    {
                        received.push(msg);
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
                    // Drop messages from blocked users immediately!
                    let is_blocked = self
                        .profiles
                        .active_session()
                        .is_some_and(|s| s.social_graph.blocked_users.contains(&sender_rune_id));
                    if is_blocked {
                        continue;
                    }

                    // If `Secret` layer is currently locked, persist the STILL-SEALED E2EE packet
                    // to SQLite (`pending_secret_inbox`) so an app restart never loses it!
                    if privacy_level == PrivacyLevel::Secret {
                        let (pid, secret_locked) = {
                            let s = self
                                .profiles
                                .active_session()
                                .ok_or(DaemonError::ProfileLocked)?;
                            (s.profile_id, s.secret_key.is_none())
                        };
                        if secret_locked {
                            let deferred = IncomingP2pEvent::DirectMessage {
                                msg_id,
                                sender_rune_id,
                                sender_device_id,
                                privacy_level,
                                packet,
                                timestamp,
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
                            continue;
                        }
                    }

                    // Deduplicate BEFORE advancing the Double Ratchet so replayed/retried packets
                    // never fail or confuse ratchet state!
                    if privacy_level != PrivacyLevel::SuperSecret
                        && let Some(pid) = self.profiles.active_session().map(|s| s.profile_id)
                        && self.profiles.storage().has_message(pid, &msg_id).await?
                    {
                        continue;
                    }

                    // Open outer sealed box first, then decrypt Double Ratchet (`RDR3`) for FS + PCS
                    // (or accept legacy plain `DirectMessageWireBody` for backwards compatibility).
                    let outer_plain = {
                        let s = self
                            .profiles
                            .active_session()
                            .ok_or(DaemonError::ProfileLocked)?;
                        let is_friend = s.social_graph.friends.contains_key(&sender_rune_id)
                            || sender_rune_id == s.identity.rune_id();
                        if !is_friend {
                            continue;
                        }
                        let Ok(plain) = open_from_peer(&s.device, &packet, AAD_SEALED_OUTBOX) else {
                            continue;
                        };
                        plain
                    };
                    let Ok(decrypted_plain) = self
                        .ratchet_decrypt_dm_payload(
                            privacy_level,
                            &sender_rune_id,
                            &outer_plain,
                            unix_now(),
                        )
                        .await
                    else {
                        continue;
                    };

                    // Reject unsolicited P2P DMs from strangers (friends-only by Rune link!).
                    let mut created_chat_event = None;
                    let mut should_save_graph = false;
                    let (chat_level, wire_body) = {
                        let s = self
                            .profiles
                            .active_session_mut()
                            .ok_or(DaemonError::ProfileLocked)?;
                        let Some(wb) = decode_dm_wire_body(&decrypted_plain) else {
                            continue;
                        };
                        let chat_level = if let Some(cid) = wb.chat_id {
                            if self
                                .ephemeral_super_secret_chats
                                .get(&cid)
                                .is_some_and(|rec| rec.peer == sender_rune_id)
                            {
                                PrivacyLevel::SuperSecret
                            } else if let Some(rec) = s.social_graph.dm_chats.get(&cid) {
                                rec.chat_level
                            } else if privacy_level == PrivacyLevel::SuperSecret {
                                self.ephemeral_super_secret_chats.insert(
                                    cid,
                                    DmChatRecord {
                                        chat_id: cid,
                                        peer: sender_rune_id,
                                        chat_level: PrivacyLevel::SuperSecret,
                                        title: None,
                                        local_alias: None,
                                        pinned: false,
                                        sort_order: 0,
                                        created_at: timestamp,
                                    },
                                );
                                s.super_secret_sessions.entry(sender_rune_id).or_default();
                                created_chat_event = Some(DaemonEvent::DmChatCreated {
                                    chat_id: cid,
                                    peer: sender_rune_id,
                                    chat_level: PrivacyLevel::SuperSecret,
                                    title: None,
                                });
                                PrivacyLevel::SuperSecret
                            } else {
                                if s.social_graph
                                    .deleted_dm_chats
                                    .get(&cid)
                                    .is_some_and(|&dt| dt >= timestamp)
                                {
                                    continue;
                                }
                                let create_ts = s
                                    .social_graph
                                    .deleted_dm_chats
                                    .get(&cid)
                                    .map(|&dt| timestamp.max(dt.saturating_add(1)))
                                    .unwrap_or(timestamp);
                                s.social_graph.dm_chats.insert(
                                    cid,
                                    DmChatRecord {
                                        chat_id: cid,
                                        peer: sender_rune_id,
                                        chat_level: privacy_level,
                                        title: None,
                                        local_alias: None,
                                        pinned: false,
                                        sort_order: 0,
                                        created_at: create_ts,
                                    },
                                );
                                should_save_graph = true;
                                created_chat_event = Some(DaemonEvent::DmChatCreated {
                                    chat_id: cid,
                                    peer: sender_rune_id,
                                    chat_level: privacy_level,
                                    title: None,
                                });
                                privacy_level
                            }
                        } else if let Some(f) = s.social_graph.friends.get(&sender_rune_id) {
                            f.chat_level
                        } else {
                            PrivacyLevel::Shadow
                        };
                        if validate_message_level(chat_level, privacy_level).is_err() {
                            continue;
                        }
                        (chat_level, wb)
                    };
                    if should_save_graph {
                        let _ = self.profiles.save_active_social_graph(unix_now()).await;
                    }
                    if let Some(ev) = created_chat_event {
                        let _ = self.events_tx.send(ev);
                    }

                    if wire_body.expires_at.is_some_and(|exp| exp <= unix_now()) {
                        continue;
                    }
                    if privacy_level != PrivacyLevel::SuperSecret
                        && let Some(pid) = self.profiles.active_session().map(|s| s.profile_id)
                        && self.profiles.storage().has_message(pid, &msg_id).await?
                    {
                        continue;
                    }

                    let scope_id = Self::dm_scope_id(&sender_rune_id, wire_body.chat_id);
                    self.profiles
                        .record_local_message_with_ttl(
                            &scope_id,
                            dm_channel,
                            msg_id,
                            chat_level,
                            privacy_level,
                            sender_rune_id,
                            &wire_body.body,
                            if privacy_level == PrivacyLevel::SuperSecret {
                                Some(sender_rune_id)
                            } else {
                                None
                            },
                            timestamp,
                            wire_body.expires_at,
                        )
                        .await?;

                    // Send automatic DeliveryReceipt (`Delivered`, NOT `Read`) for non-SuperSecret P2P DMs
                    // via direct P2P OR ephemeral RAM relay so the sender can safely release its local Outbox!
                    if privacy_level != PrivacyLevel::SuperSecret {
                        self.send_peer_control_or_mailbox(
                            &sender_rune_id,
                            PeerChatControlKind::DeliveryReceipt {
                                scope_id: scope_id.clone(),
                                msg_id,
                                status: ReceiptStatus::Delivered,
                                at: unix_now(),
                            },
                            false,
                        )
                        .await;
                    }

                    let _ = self.events_tx.send(DaemonEvent::MessageReceived {
                        scope_id: scope_id.clone(),
                        channel_id: dm_channel,
                        msg_id,
                        sender: sender_rune_id,
                        privacy_level,
                        body: wire_body.body.clone(),
                        created_at: timestamp,
                        expires_at: wire_body.expires_at,
                        receipt_status: None,
                    });

                    received.push(DecryptedLocalMessage {
                        msg_id,
                        scope_id,
                        channel_id: dm_channel,
                        privacy_level,
                        sender_pubkey: sender_rune_id,
                        body: wire_body.body,
                        created_at: timestamp,
                        edited_at: None,
                        is_deleted: false,
                        expires_at: wire_body.expires_at,
                    });
                }
            }
        }
        Ok(received)
    }

    /// Pulls Common DMs, Guild Welcomes, Group updates, and 1-click DM chat updates from our blind Mailbox.
    /// Paginates through all available pages (>200 items), verifies signcrypted `MultiDeviceSealedEnvelope`s,
    /// rejects unsealed `GuildWelcome`s, processes `FriendHello`/`GroupConfigUpdate` before dependent
    /// `CommonDm`/`GroupEnvelope` items, and supports multi-device self-copy `CommonDm`s!
    pub async fn sync_mailbox(
        &mut self,
        node: &NodeEndpoint,
        after_seq: u64,
        dm_channel: ChannelId,
    ) -> Result<(Vec<DecryptedLocalMessage>, Vec<IncomingGuildWelcome>), DaemonError>
    {
        let (pid, my_id, my_dev_id) = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            (s.profile_id, s.identity.rune_id(), s.device.device_id())
        };
        let mb_cursor_key = format!("mailbox:{}", node.node_id.0);
        let stored_cursor = self
            .profiles
            .storage()
            .get_sync_cursor(pid, &mb_cursor_key)
            .await?;
        let mut page_after = after_seq.max(stored_cursor);

        let mut dms = Vec::new();
        let mut welcomes = Vec::new();
        let mut last_seen_seq = stored_cursor;
        const PAGE_LIMIT: u32 = 200;
        const MAX_MAILBOX_PAGES: usize = 25;

        // Collect & authenticate items across ALL fetched pages BEFORE processing so out-of-order
        // `FriendHello`/`CreateDmChat`/`GroupConfigUpdate` on page 2 still satisfies `CommonDm` or
        // `GroupEnvelope` on page 1!
        let mut priority_controls: Vec<(RuneId, i64, MailboxWirePayload)> = Vec::new();
        let mut deferred_payloads: Vec<(RuneId, i64, MailboxWirePayload)> = Vec::new();

        for _page in 0..MAX_MAILBOX_PAGES {
            let res = {
                let s = self
                    .profiles
                    .active_session()
                    .ok_or(DaemonError::ProfileLocked)?;
                self.node_client
                    .fetch_mailbox(node, &s.identity, &my_id, page_after, PAGE_LIMIT)
                    .await
            };
            let items = self.handle_node_result(res).await?;
            let batch_len = items.len();
            if batch_len == 0 {
                break;
            }

            for item in items {
                if item.seq > last_seen_seq {
                    last_seen_seq = item.seq;
                }
                let is_blocked = self
                    .profiles
                    .active_session()
                    .is_some_and(|s| s.social_graph.blocked_users.contains(&item.sender_pubkey));
                if is_blocked {
                    continue;
                }

                // STRICTLY require sender-authenticated signcrypted v2 `MultiDeviceSealedEnvelope`!
                // NEVER fall back to unauthenticated `SealedPeerPacket` or unsealed `GuildWelcome`
                // (prevents compromised nodes from forging `DowngradeDmChat` / `CommonDm` / `Welcome`!).
                let Ok(md_env) = postcard::from_bytes::<MultiDeviceSealedEnvelope>(&item.ciphertext)
                else {
                    continue;
                };
                let revoked_devs: Vec<rune_proto::DeviceId> = self
                    .profiles
                    .storage()
                    .load_user_profile(pid, &item.sender_pubkey)
                    .await
                    .ok()
                    .flatten()
                    .map(|c| {
                        c.revoked_devices
                            .into_iter()
                            .map(|r| r.device_pubkey)
                            .collect()
                    })
                    .unwrap_or_default();
                let signed_opt = {
                    let s = self
                        .profiles
                        .active_session()
                        .ok_or(DaemonError::ProfileLocked)?;
                    open_authenticated_multi_device(
                        &s.device,
                        &my_id,
                        &item.sender_pubkey,
                        AAD_COMMON_MAILBOX_DM,
                        b"mailbox-v2",
                        &md_env,
                        &revoked_devs,
                    )
                    .ok()
                };
                let Some(signed) = signed_opt else {
                    continue;
                };
                // Skip exact same-device echo envelopes so Device A doesn't reprocess its own
                // self-sync packets while Device B (`sender_device_id != my_dev_id`) applies them!
                if item.sender_pubkey == my_id && signed.sender_device_id == my_dev_id {
                    continue;
                }
                let Ok(payload) = postcard::from_bytes::<MailboxWirePayload>(&signed.payload)
                else {
                    continue;
                };

                let is_priority = matches!(
                    payload,
                    MailboxWirePayload::PeerControl {
                        control: PeerChatControlKind::FriendHello { .. }
                            | PeerChatControlKind::CreateDmChat { .. }
                            | PeerChatControlKind::DowngradeDmChat { .. }
                            | PeerChatControlKind::GroupConfigUpdate { .. }
                            | PeerChatControlKind::GroupDeviceJoinRequest { .. }
                            | PeerChatControlKind::ProfileCard(_)
                    }
                );
                if is_priority {
                    priority_controls.push((item.sender_pubkey, item.created_at, payload));
                } else {
                    deferred_payloads.push((item.sender_pubkey, item.created_at, payload));
                }
            }

            page_after = last_seen_seq;
            if batch_len < PAGE_LIMIT as usize {
                break;
            }
        }

        // Order `GroupConfigUpdate` controls by ascending `(version, has_welcome)` so sequential
        // v1 -> v2 -> v3 config updates and sibling device welcomes always apply in order!
        priority_controls.sort_by_key(|(_, _, p)| match p {
            MailboxWirePayload::PeerControl {
                control: PeerChatControlKind::FriendHello { .. },
            } => (0u8, 0u64),
            MailboxWirePayload::PeerControl {
                control: PeerChatControlKind::ProfileCard(_),
            } => (1u8, 0u64),
            MailboxWirePayload::PeerControl {
                control: PeerChatControlKind::GroupConfigUpdate { config, .. },
            } => (2u8, config.version),
            MailboxWirePayload::PeerControl {
                control: PeerChatControlKind::GroupDeviceJoinRequest { .. },
            } => (3u8, 0u64),
            _ => (4u8, 0u64),
        });

        for (sender_pubkey, item_created_at, payload) in
            priority_controls.into_iter().chain(deferred_payloads)
        {
            match payload {
                MailboxWirePayload::GuildWelcome {
                    guild_id,
                    primary_node,
                    welcome_bytes,
                } => {
                    welcomes.push(IncomingGuildWelcome {
                        sender: sender_pubkey,
                        guild_id,
                        primary_node,
                        welcome_bytes,
                    });
                }
                MailboxWirePayload::PeerControl { control } => {
                    if let Some(msg) = self
                        .handle_peer_control_event(sender_pubkey, control, item_created_at)
                        .await?
                    {
                        dms.push(msg);
                    }
                }
                MailboxWirePayload::CommonDm {
                    msg_id,
                    chat_id,
                    self_copy_peer,
                    body,
                    expires_at,
                    created_at,
                    ..
                } => {
                    if expires_at.is_some_and(|exp| exp <= unix_now()) {
                        continue;
                    }
                    // Clamp sender-supplied timestamp to [item_created_at - 300, item_created_at + 300]
                    // so malicious peers cannot pin DM messages to the year 2099!
                    let clamped_ts = created_at.clamp(
                        item_created_at.saturating_sub(300),
                        item_created_at.saturating_add(300),
                    );
                    let is_self_copy = sender_pubkey == my_id && self_copy_peer.is_some();
                    let scope_peer = if is_self_copy {
                        self_copy_peer.unwrap()
                    } else {
                        sender_pubkey
                    };
                    // Reject Common DMs from strangers & enforce shared chat_level!
                    let mut created_chat_event = None;
                    let chat_level = {
                        let s = self
                            .profiles
                            .active_session_mut()
                            .ok_or(DaemonError::ProfileLocked)?;
                        let is_friend = s.social_graph.friends.contains_key(&scope_peer)
                            || scope_peer == s.identity.rune_id();
                        if !is_friend {
                            continue;
                        }
                        if let Some(cid) = chat_id {
                            if let Some(rec) = s.social_graph.dm_chats.get(&cid) {
                                rec.chat_level
                            } else {
                                if s.social_graph
                                    .deleted_dm_chats
                                    .get(&cid)
                                    .is_some_and(|&dt| dt >= clamped_ts)
                                {
                                    continue;
                                }
                                let create_ts = s
                                    .social_graph
                                    .deleted_dm_chats
                                    .get(&cid)
                                    .map(|&dt| clamped_ts.max(dt.saturating_add(1)))
                                    .unwrap_or(clamped_ts);
                                s.social_graph.dm_chats.insert(
                                    cid,
                                    DmChatRecord {
                                        chat_id: cid,
                                        peer: scope_peer,
                                        chat_level: PrivacyLevel::Common,
                                        title: None,
                                        local_alias: None,
                                        pinned: false,
                                        sort_order: 0,
                                        created_at: create_ts,
                                    },
                                );
                                created_chat_event = Some(DaemonEvent::DmChatCreated {
                                    chat_id: cid,
                                    peer: scope_peer,
                                    chat_level: PrivacyLevel::Common,
                                    title: None,
                                });
                                PrivacyLevel::Common
                            }
                        } else if let Some(f) = s.social_graph.friends.get(&scope_peer) {
                            f.chat_level
                        } else {
                            PrivacyLevel::Common
                        }
                    };
                    if let Some(ev) = created_chat_event {
                        let _ = self.profiles.save_active_social_graph(unix_now()).await;
                        let _ = self.events_tx.send(ev);
                    }
                    if validate_message_level(chat_level, PrivacyLevel::Common).is_err() {
                        continue;
                    }
                    // Idempotent multi-node deduplication: if this `msg_id` was already received
                    // from another replica node or originated on this device, skip cleanly!
                    if self.profiles.storage().has_message(pid, &msg_id).await? {
                        continue;
                    }
                    let scope_id = Self::dm_scope_id(&scope_peer, chat_id);
                    self.profiles
                        .record_local_message_with_ttl(
                            &scope_id,
                            dm_channel,
                            msg_id,
                            chat_level,
                            PrivacyLevel::Common,
                            sender_pubkey,
                            &body,
                            None,
                            clamped_ts,
                            expires_at,
                        )
                        .await?;
                    if !is_self_copy {
                        self.send_peer_control_or_mailbox(
                            &sender_pubkey,
                            PeerChatControlKind::DeliveryReceipt {
                                scope_id: scope_id.clone(),
                                msg_id,
                                status: ReceiptStatus::Delivered,
                                at: unix_now(),
                            },
                            true,
                        )
                        .await;
                    }
                    dms.push(DecryptedLocalMessage {
                        msg_id,
                        scope_id,
                        channel_id: dm_channel,
                        privacy_level: PrivacyLevel::Common,
                        sender_pubkey,
                        body,
                        created_at: clamped_ts,
                        edited_at: None,
                        is_deleted: false,
                        expires_at,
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

        // Best-effort PARALLEL own + friend profile card refresh on this node (bounded to 1.2s total
        // instead of 6×2s = 12s sequential blocking under `Mutex<DaemonEngine>`!). Including `my_id`
        // ensures Device A automatically learns about newly linked Device B's X25519 key!
        let now = unix_now();
        let mut stale_friends: Vec<RuneId> = self
            .profiles
            .active_session()
            .map(|s| {
                s.social_graph
                    .friends
                    .keys()
                    .copied()
                    .filter(|fid| {
                        let last = self.profile_fetch_ts.get(fid).copied().unwrap_or(0);
                        now.saturating_sub(last) > 45
                    })
                    .take(6)
                    .collect()
            })
            .unwrap_or_default();
        let own_last = self.profile_fetch_ts.get(&my_id).copied().unwrap_or(0);
        if now.saturating_sub(own_last) > 30 && !stale_friends.contains(&my_id) {
            stale_friends.insert(0, my_id);
        }
        if !stale_friends.is_empty() {
            for fid in &stale_friends {
                self.profile_fetch_ts.insert(*fid, now);
            }
            let id_bytes = self
                .profiles
                .active_session()
                .map(|s| s.identity.to_secret_bytes());
            let client = self.node_client.clone();
            let node_clone = node.clone();
            let futs = stale_friends.into_iter().map(|fid| {
                let c = client.clone();
                let n = node_clone.clone();
                let id_opt = id_bytes.map(IdentityKeyPair::from_secret_bytes);
                async move {
                    let res = tokio::time::timeout(
                        Duration::from_millis(1200),
                        c.get_user_profile(&n, &fid, id_opt.as_ref(), None),
                    )
                    .await;
                    (fid, res)
                }
            });
            for (fid, outcome) in join_all(futs).await {
                if let Ok(Ok(Some(card))) = outcome
                    && card.rune_id == fid
                    && verify_user_profile_card(&card).is_ok()
                {
                    if fid == my_id {
                        self.merge_and_save_own_profile_card(card, true).await;
                    } else {
                        let prev_ts = self
                            .profiles
                            .storage()
                            .load_user_profile(pid, &fid)
                            .await
                            .ok()
                            .flatten()
                            .map(|c| c.updated_at)
                            .unwrap_or(0);
                        if card.updated_at >= prev_ts {
                            let _ = self.profiles.storage().save_user_profile(pid, &card).await;
                            self.cache_peer_profile_keys(&card);
                            if card.updated_at > prev_ts {
                                let _ = self.events_tx.send(DaemonEvent::ProfileUpdated { card });
                            }
                        }
                    }
                }
            }
        }

        Ok((dms, welcomes))
    }
}
