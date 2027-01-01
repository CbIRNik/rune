use super::*;

impl DaemonEngine {
    // -------------------------------------------------------------------------
    // Profile Lifecycle
    // -------------------------------------------------------------------------

    /// Lists ALL local profile IDs (both visible and hidden) from SQLite.
    /// Used by native desktop biometric cleanup to purge orphaned OS Keychain items on account wipe.
    pub async fn list_all_profile_ids(&self) -> Result<Vec<Uuid>, DaemonError> {
        let rows = self.profiles.storage().list_profiles(true).await?;
        Ok(rows.into_iter().map(|r| r.profile_id).collect())
    }

    /// Lists local profile IDs (both visible and hidden) that currently have OS biometrics enabled.
    /// Used alongside `list_all_profile_ids` to purge Keychain entries even on selective duress wipes
    /// (`revoke_device: false`) where the profile row remains in SQLite with `biometric_enabled = 0`.
    pub async fn list_biometric_enabled_profile_ids(&self) -> Result<Vec<Uuid>, DaemonError> {
        let rows = self.profiles.storage().list_profiles(true).await?;
        Ok(rows
            .into_iter()
            .filter(|r| r.biometric_enabled)
            .map(|r| r.profile_id)
            .collect())
    }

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
        if let Err(err) = self.start_session_subsystems().await {
            self.profiles.lock_profile();
            self.stop_session_subsystems().await;
            return Err(err);
        }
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
        let (pid, rune_id, _resolved_name) = self
            .recover_from_seed_full(
                mnemonic,
                display_name.into(),
                local_password,
                hidden,
                device_label.into(),
                vault_node.cloned(),
                None,
                vault_node.is_none(),
            )
            .await?;
        Ok((pid, rune_id))
    }

    /// Full cross-device seed-phrase sign-in:
    /// 1. Derives root `IdentityKey` + `VaultKey` and forges a fresh Device Rune for this device.
    /// 2. Automatically queries explicit/custom/community public nodes for the latest E2EE `ProfileVaultBlob`
    ///    and signed `UserProfileCard`, restoring display name, bio, avatar, friends, chats, groups,
    ///    guilds, and private nodes without requiring manual node URLs.
    /// 3. Appends this new device's `DeviceCertificate` to the user's signed `UserProfileCard` and
    ///    publishes it so existing devices immediately see the newly linked Device Rune.
    #[allow(clippy::too_many_arguments)]
    pub async fn recover_from_seed_full(
        &mut self,
        mnemonic: &str,
        display_name: String,
        local_password: &str,
        hidden: bool,
        device_label: String,
        vault_node: Option<NodeEndpoint>,
        vault_address: Option<String>,
        auto_probe_community_node: bool,
    ) -> Result<(Uuid, RuneId, String), DaemonError> {
        let user_supplied_name = display_name.trim().to_string();
        let initial_name = if user_supplied_name.is_empty() {
            "Rune".to_string()
        } else {
            user_supplied_name.clone()
        };

        let (pid, rune_id, _cert) = self
            .profiles
            .recover_from_seed(
                mnemonic,
                initial_name,
                local_password,
                hidden,
                device_label,
                unix_now(),
            )
            .await?;
        if let Err(err) = self.start_session_subsystems().await {
            self.profiles.lock_profile();
            self.stop_session_subsystems().await;
            return Err(err);
        }

        let mut candidate_nodes: Vec<NodeEndpoint> = Vec::new();
        if let Some(node) = vault_node {
            candidate_nodes.push(node);
        }
        if let Some(addr) = vault_address.as_deref().map(str::trim).filter(|s| !s.is_empty())
            && let Ok(Ok((ep, _, _))) = tokio::time::timeout(
                Duration::from_secs(4),
                self.connect_node_address(addr),
            )
            .await
            && !candidate_nodes.iter().any(|n| n.node_id == ep.node_id)
        {
            candidate_nodes.push(ep);
        }
        if auto_probe_community_node {
            let comm = default_community_public_node();
            if !candidate_nodes.iter().any(|n| n.node_id == comm.node_id) {
                candidate_nodes.push(comm);
            }
        }

        // 1. Pull the newest verified E2EE Vault across all candidate nodes in parallel (best-effort).
        let mut best_vault: Option<(u64, rune_proto::SocialGraph, NodeEndpoint)> = None;
        if !candidate_nodes.is_empty() {
            let (id_bytes, my_id) = {
                let s = self
                    .profiles
                    .active_session()
                    .ok_or(DaemonError::ProfileLocked)?;
                (s.identity.to_secret_bytes(), s.identity.rune_id())
            };
            let client = self.node_client.clone();
            let futs = candidate_nodes.iter().cloned().map(|node| {
                let c = client.clone();
                let id_copy = IdentityKeyPair::from_secret_bytes(id_bytes);
                async move {
                    let res = tokio::time::timeout(
                        Duration::from_secs(4),
                        c.get_vault(&node, &my_id, Some(&id_copy), None),
                    )
                    .await;
                    (node, res)
                }
            });
            let results = join_all(futs).await;
            for (node, res) in results {
                let Ok(node_res) = res else { continue };
                match self.handle_node_result(node_res).await {
                    Ok(Some(blob)) => {
                        let dec = {
                            let Some(s) = self.profiles.active_session() else {
                                return Err(DaemonError::ProfileLocked);
                            };
                            decrypt_vault_blob(&s.vault_key, &blob)
                        };
                        if let Ok(graph) = dec {
                            let ver = blob.version.max(graph.version);
                            if best_vault.as_ref().is_none_or(|(bver, _, _)| ver > *bver) {
                                best_vault = Some((ver, graph, node));
                            }
                        }
                    }
                    Ok(None) => {}
                    Err(DaemonError::AccountTombstoned) => return Err(DaemonError::AccountTombstoned),
                    Err(_) => {}
                }
            }
        }

        let mut restored_from_vault = false;
        if let Some((_ver, mut graph, source_node)) = best_vault {
            restored_from_vault = true;
            if !graph
                .known_nodes
                .iter()
                .any(|n| n.node_id == source_node.node_id)
            {
                graph.known_nodes.push(source_node);
            }
            // Ensure any newly supplied custom node is preserved too.
            for cn in &candidate_nodes {
                if !is_loopback_node(cn)
                    && !graph.known_nodes.iter().any(|n| n.node_id == cn.node_id)
                {
                    graph.known_nodes.push(cn.clone());
                }
            }
            if let Some(s) = self.profiles.active_session_mut() {
                s.social_graph = graph;
            }
        } else if auto_probe_community_node {
            // Ensure default public node is known so this new device can immediately talk/sync.
            let comm = default_community_public_node();
            if let Some(s) = self.profiles.active_session_mut()
                && !s.social_graph.known_nodes.iter().any(|n| n.node_id == comm.node_id)
            {
                s.social_graph.known_nodes.push(comm);
            }
        }

        // 2. Fetch existing signed `UserProfileCard` to recover real nickname/bio/avatar + existing Device Runes!
        let mut profile_nodes = candidate_nodes.clone();
        if let Some(s) = self.profiles.active_session() {
            for n in &s.social_graph.known_nodes {
                if !profile_nodes.iter().any(|x| x.node_id == n.node_id) {
                    profile_nodes.push(n.clone());
                }
            }
        }
        let mut latest_card: Option<UserProfileCard> = None;
        if !profile_nodes.is_empty() {
            let (id_bytes, my_id) = {
                let s = self
                    .profiles
                    .active_session()
                    .ok_or(DaemonError::ProfileLocked)?;
                (s.identity.to_secret_bytes(), s.identity.rune_id())
            };
            let client = self.node_client.clone();
            let futs = profile_nodes.iter().cloned().map(|node| {
                let c = client.clone();
                let id_copy = IdentityKeyPair::from_secret_bytes(id_bytes);
                async move {
                    tokio::time::timeout(
                        Duration::from_secs(3),
                        c.get_user_profile(&node, &my_id, Some(&id_copy), None),
                    )
                    .await
                }
            });
            for res in join_all(futs).await {
                let Ok(node_res) = res else { continue };
                match self.handle_node_result(node_res).await {
                    Ok(Some(card)) => {
                        if card.rune_id == my_id
                            && verify_user_profile_card(&card).is_ok()
                            && latest_card
                                .as_ref()
                                .is_none_or(|cur| card.version > cur.version)
                        {
                            latest_card = Some(card);
                        }
                    }
                    Ok(None) => {}
                    Err(DaemonError::AccountTombstoned) => return Err(DaemonError::AccountTombstoned),
                    Err(_) => {}
                }
            }
        }

        // 3. Resolve real display name (never fall back to "Восстановленный профиль"!).
        let is_placeholder_name = |name: &str| {
            let t = name.trim();
            t.is_empty()
                || t.eq_ignore_ascii_case("rune")
                || t.eq_ignore_ascii_case("recovered profile")
                || t == "Восстановленный профиль"
        };

        let resolved_name = {
            let s = self
                .profiles
                .active_session_mut()
                .ok_or(DaemonError::ProfileLocked)?;

            if let Some(card) = &latest_card
                && (!restored_from_vault || is_placeholder_name(&s.social_graph.display_name))
            {
                if !is_placeholder_name(&card.display_name) {
                    s.social_graph.display_name = card.display_name.clone();
                }
                if s.social_graph.bio.is_empty() && !card.bio.is_empty() {
                    s.social_graph.bio = card.bio.clone();
                }
                if s.social_graph.avatar_ref.is_none() && card.avatar_ref.is_some() {
                    s.social_graph.avatar_ref = card.avatar_ref.clone();
                }
            }

            if is_placeholder_name(&s.social_graph.display_name) {
                if !is_placeholder_name(&user_supplied_name) {
                    s.social_graph.display_name = user_supplied_name.clone();
                } else {
                    s.social_graph.display_name = rune_id.short_display("rune");
                }
            }

            s.display_name = s.social_graph.display_name.clone();
            s.display_name.clone()
        };

        let now = unix_now();
        self.profiles
            .storage()
            .update_profile_display_name(pid, &resolved_name)
            .await?;
        self.profiles.save_active_social_graph(now).await?;

        // 4. Register this device's new `DeviceCertificate` into `UserProfileCard` (preserving
        //    all previously linked devices!) and publish to known nodes best-effort.
        let updated_card = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            let mut merged_devices = latest_card
                .as_ref()
                .map(|c| c.devices.clone())
                .unwrap_or_default();
            let revoked = latest_card
                .as_ref()
                .map(|c| c.revoked_devices.clone())
                .unwrap_or_default();
            merged_devices.retain(|d| {
                d.device_pubkey != s.device_cert.device_pubkey
                    && !revoked.iter().any(|r| r.device_pubkey == d.device_pubkey)
            });
            merged_devices.push(s.device_cert.clone());
            let next_ver = latest_card.as_ref().map(|c| c.version).unwrap_or(0).saturating_add(1);
            sign_user_profile_card(
                &s.identity,
                next_ver,
                s.social_graph.display_name.clone(),
                s.social_graph.bio.clone(),
                s.social_graph.avatar_ref.clone(),
                merged_devices,
                revoked,
                now,
            )?
        };
        self.profiles
            .storage()
            .save_user_profile(pid, &updated_card)
            .await?;

        if !profile_nodes.is_empty() {
            let client = self.node_client.clone();
            let card_clone = updated_card.clone();
            let futs = profile_nodes.into_iter().map(|node| {
                let c = client.clone();
                let card_ref = card_clone.clone();
                async move {
                    let _ = tokio::time::timeout(
                        Duration::from_secs(3),
                        c.put_user_profile(&node, &card_ref, None),
                    )
                    .await;
                }
            });
            let _ = join_all(futs).await;
        }

        // 5. Best-effort hydrate guild configs for restored guilds, auto-join Public guilds via
        //    MLS External Commit so `sync_guild` never stalls with "MLS group missing", and
        //    immediately replenish certified KeyPackages so existing devices/admins can Welcome us!
        let restored_guild_ids: Vec<GuildId> = self
            .profiles
            .active_session()
            .map(|s| s.social_graph.guilds.keys().copied().collect())
            .unwrap_or_default();
        for gid in restored_guild_ids {
            if let Ok(Ok((cfg, node, _))) = tokio::time::timeout(
                Duration::from_secs(3),
                self.refresh_latest_guild_config(&gid),
            )
            .await
                && !self.mls_groups.contains_key(&gid)
                && matches!(cfg.join_policy, JoinPolicy::Public)
            {
                let _ = tokio::time::timeout(
                    Duration::from_secs(3),
                    self.join_public_guild_external_commit(&gid, node),
                )
                .await;
            }
        }
        if let Some(prep) = self.prepare_replenish_key_packages(unix_now()).await {
            // Execute KeyPackage HTTP uploads in the background so `Mutex<DaemonEngine>` is NEVER
            // held across multi-node network I/O during account recovery.
            tokio::spawn(async move {
                Self::execute_replenish_key_packages(prep).await;
            });
        }
        // Automatically request MLS onboarding from sibling devices for any groups restored via
        // `ProfileVault` that do not yet have local `GroupConfig` / MLS group state.
        self.reconcile_missing_group_sync().await;

        Ok((pid, rune_id, resolved_name))
    }

    /// Imports an encrypted `.rune-profile` backup file onto this device and signs straight in.
    pub async fn import_profile_backup_b64(
        &mut self,
        bytes_b64: &str,
        backup_password: &str,
        local_password: &str,
        hidden: bool,
        device_label: impl Into<String>,
    ) -> Result<(Uuid, RuneId, String), DaemonError> {
        let raw = base64::engine::general_purpose::STANDARD
            .decode(bytes_b64.trim())
            .map_err(|e| DaemonError::InvalidState(format!("invalid backup base64: {e}")))?;
        let backup: rune_proto::EncryptedProfileBackup = serde_json::from_slice(&raw)
            .or_else(|_| postcard::from_bytes(&raw))
            .map_err(|e| DaemonError::InvalidState(format!("invalid .rune-profile file: {e}")))?;
        let (pid, rune_id, _cert) = self
            .profiles
            .import_backup_file(
                &backup,
                backup_password,
                local_password,
                hidden,
                device_label,
                unix_now(),
            )
            .await?;
        if let Err(err) = self.start_session_subsystems().await {
            self.profiles.lock_profile();
            self.stop_session_subsystems().await;
            return Err(err);
        }
        let display_name = self
            .profiles
            .active_session()
            .map(|s| s.display_name.clone())
            .unwrap_or_else(|| rune_id.short_display("rune"));
        Ok((pid, rune_id, display_name))
    }

    /// Deletes a local profile from THIS device without unlocking (login screen removal).
    pub async fn delete_local_profile(&mut self, profile_id: Uuid) -> Result<bool, DaemonError> {
        let was_active = self
            .profiles
            .active_session()
            .is_some_and(|s| s.profile_id == profile_id);
        let deleted = self
            .profiles
            .delete_local_profile_unauthenticated(profile_id)
            .await?;
        if was_active {
            self.stop_session_subsystems().await;
        }
        if deleted {
            let _ = self
                .events_tx
                .send(DaemonEvent::LocalProfileDeleted { profile_id });
        }
        Ok(deleted)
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
                if let Err(err) = self.start_session_subsystems().await {
                    // Roll back half-unlocked state so keys do NOT stay active without MLS/P2P!
                    self.profiles.lock_profile();
                    self.stop_session_subsystems().await;
                    return Err(err);
                }
                let _ = self.events_tx.send(DaemonEvent::ProfileUnlocked {
                    profile_id: *profile_id,
                    rune_id: *rune_id,
                    display_name: display_name.clone(),
                });
            }
            ProfileUnlockResult::DuressWiped { .. } => {
                self.stop_session_subsystems().await;
                // Neutral reason preserves plausible deniability on duress trigger.
                let _ = self.events_tx.send(DaemonEvent::AccountWiped {
                    reason: "profile reset".into(),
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
        // Leave any active voice room & notify peers immediately before wiping keys so peers never see a ghost user.
        let _ = tokio::time::timeout(
            std::time::Duration::from_millis(2000),
            self.leave_active_voice_now(),
        )
        .await;
        // Best-effort immediate RAM-only offline signal so friends see us go offline at once.
        let clear_ctx = self.profiles.active_session().and_then(|s| {
            let my_id = s.identity.rune_id();
            let mut nodes: Vec<NodeEndpoint> = s
                .social_graph
                .known_nodes
                .iter()
                .filter(|n| !is_loopback_node(n) && n.api_url.is_some())
                .cloned()
                .collect();
            if nodes.is_empty() {
                nodes = s
                    .social_graph
                    .known_nodes
                    .iter()
                    .filter(|n| n.api_url.is_some())
                    .cloned()
                    .collect();
            }
            if nodes.is_empty() {
                return None;
            }
            NodeHttpClient::prepare_clear_presence(&s.identity, &my_id)
                .ok()
                .map(|(path, headers)| (nodes, self.node_client.clone(), path, headers))
        });
        if let Some((nodes, client, path, headers)) = clear_ctx {
            let futs = nodes.into_iter().map(|node| {
                let c = client.clone();
                let p = path.clone();
                let h = headers.clone();
                async move {
                    let _ = c.clear_presence_presigned(&node, &p, h).await;
                }
            });
            let _ = tokio::time::timeout(
                std::time::Duration::from_millis(1200),
                futures_util::future::join_all(futs),
            )
            .await;
        }
        self.profiles.lock_profile();
        self.stop_session_subsystems().await;
        let _ = self.events_tx.send(DaemonEvent::ProfileLocked);
    }

    pub async fn delete_from_this_device(
        &mut self,
        confirm_password: &str,
    ) -> Result<(), DaemonError> {
        // Snapshot node list + profile metadata + identity (zeroized!) before local wipe so once
        // `confirm_password` succeeds we publish the signed `DeviceRevocation` in `UserProfileCard`!
        let rev_pub_ctx = if let Some(s) = self.profiles.active_session() {
            let pid = s.profile_id;
            let my_id = s.identity.rune_id();
            let prev_card = self
                .profiles
                .storage()
                .load_user_profile(pid, &my_id)
                .await
                .ok()
                .flatten();
            let nodes = self.collect_known_and_guild_nodes();
            Some((
                Zeroizing::new(s.identity.to_secret_bytes()),
                s.display_name.clone(),
                s.social_graph.bio.clone(),
                s.social_graph.avatar_ref.clone(),
                s.device_cert.device_pubkey,
                prev_card,
                nodes,
            ))
        } else {
            None
        };

        let now = unix_now();
        let rev = self
            .profiles
            .delete_from_this_device(confirm_password, now)
            .await?;
        self.stop_session_subsystems().await;

        // Best-effort broadcast of the signed `DeviceRevocation` inside `UserProfileCard` so
        // peers immediately stop encrypting to this wiped device!
        if let Some((id_secret, display_name, bio, avatar_ref, my_dev_pk, prev_card, nodes)) =
            rev_pub_ctx
            && !nodes.is_empty()
        {
            let id_kp = IdentityKeyPair::from_secret_bytes(*id_secret);
            let mut devices = prev_card
                .as_ref()
                .map(|c| c.devices.clone())
                .unwrap_or_default();
            devices.retain(|d| d.device_pubkey != my_dev_pk);
            let mut revoked = prev_card
                .as_ref()
                .map(|c| c.revoked_devices.clone())
                .unwrap_or_default();
            if !revoked.iter().any(|r| r.device_pubkey == rev.device_pubkey) {
                revoked.push(rev);
            }
            let next_ver = prev_card.as_ref().map(|c| c.version).unwrap_or(0).saturating_add(1);
            if let Ok(card) = sign_user_profile_card(
                &id_kp,
                next_ver,
                display_name,
                bio,
                avatar_ref,
                devices,
                revoked,
                now,
            ) {
                let client = self.node_client.clone();
                let futs = nodes.into_iter().map(|node| {
                    let c = client.clone();
                    let card_c = card.clone();
                    async move {
                        let _ = tokio::time::timeout(
                            Duration::from_millis(2000),
                            c.put_user_profile(&node, &card_c, None),
                        )
                        .await;
                    }
                });
                let _ = join_all(futs).await;
            }
        }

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
        self.delete_account_everywhere_with_options(confirm_password, nodes_to_notify, false)
            .await
    }

    pub async fn delete_account_everywhere_with_options(
        &mut self,
        confirm_password: &str,
        nodes_to_notify: &[NodeEndpoint],
        delete_guild_messages: bool,
    ) -> Result<(), DaemonError> {
        // Optional best-effort deletion of user's own cached guild envelopes BEFORE wiping local DB.
        let guild_deletes: Vec<(NodeEndpoint, rune_proto::EnvelopeDelete)> = if delete_guild_messages
            && let Some(s) = self.profiles.active_session()
        {
            let pid = s.profile_id;
            let my_id = s.identity.rune_id();
            let now = unix_now();
            let mut ops = Vec::new();
            let guild_nodes: Vec<(GuildId, NodeEndpoint)> = s
                .social_graph
                .guilds
                .iter()
                .map(|(gid, rec)| (*gid, rec.primary_node.clone()))
                .collect();
            if let Ok(all_msgs) = self.profiles.storage().list_all_active_messages(pid).await {
                for m in all_msgs {
                    if m.sender_pubkey != my_id {
                        continue;
                    }
                    if let Some(hex_gid) = m.scope_id.strip_prefix("guild:")
                        && let Ok(pk) = rune_proto::PublicKeyBytes::from_hex(hex_gid)
                    {
                        let gid = GuildId(pk);
                        if let Some((_, node)) = guild_nodes.iter().find(|(g, _)| *g == gid)
                            && let Ok(del) = sign_envelope_delete(&s.identity, gid, m.msg_id, now)
                        {
                            ops.push((node.clone(), del));
                        }
                    }
                }
            }
            ops
        } else {
            Vec::new()
        };

        let tombstone = self
            .profiles
            .delete_account_everywhere(confirm_password, unix_now())
            .await?;
        self.stop_session_subsystems().await;

        let client = self.node_client.clone();
        if !guild_deletes.is_empty() {
            let del_futs = guild_deletes.into_iter().take(200).map(|(node, del)| {
                let c = client.clone();
                async move {
                    let _ = tokio::time::timeout(
                        Duration::from_millis(1500),
                        c.delete_envelope(&node, &del),
                    )
                    .await;
                }
            });
            let _ = join_all(del_futs).await;
        }

        // Notify all nodes in parallel with a strict 2.5s timeout so unreachable/dead nodes
        // NEVER hang account deletion or exceed the UI IPC command timeout!
        let futs = nodes_to_notify.iter().cloned().map(|node| {
            let c = client.clone();
            let ts = tombstone.clone();
            async move {
                let _ = tokio::time::timeout(
                    Duration::from_millis(2500),
                    c.submit_tombstone(&node, &ts),
                )
                .await;
            }
        });
        let _ = join_all(futs).await;
        let _ = self.events_tx.send(DaemonEvent::AccountWiped {
            reason: "account deleted globally".into(),
        });
        Ok(())
    }

}
