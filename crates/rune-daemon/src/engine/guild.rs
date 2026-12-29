use super::*;

impl DaemonEngine {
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
        self.create_guild_with_options(
            name,
            primary_node,
            vec![],
            false,
            join_policy,
            history_visibility,
        )
        .await
    }

    pub async fn create_guild_with_options(
        &mut self,
        name: impl Into<String>,
        primary_node: NodeEndpoint,
        backup_nodes: Vec<NodeEndpoint>,
        auto_failover: bool,
        join_policy: JoinPolicy,
        history_visibility: HistoryVisibility,
    ) -> Result<(GuildConfig, ChannelId), DaemonError> {
        let now = unix_now();
        let guild_name = name.into();
        let (_gkp, cfg) = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            create_genesis_guild_config(
                &s.identity,
                NewGuildParams {
                    name: guild_name.clone(),
                    description: String::new(),
                    primary_node: primary_node.clone(),
                    backup_nodes: backup_nodes.clone(),
                    join_policy,
                    history_visibility,
                    max_file_size_bytes: 25 * 1024 * 1024,
                    auto_failover,
                    failover_timeout_secs: if auto_failover { 60 } else { 0 },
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
                    backup_nodes,
                    local_alias: if matches!(join_policy, JoinPolicy::Private) && !guild_name.is_empty() {
                        Some(guild_name)
                    } else {
                        None
                    },
                    pinned: false,
                    sort_order: 0,
                    joined_at: now,
                },
            );
        }
        self.profiles.save_active_social_graph(now).await?;
        self.persist_mls_state().await?;
        Ok((saved_cfg, default_channel))
    }

    /// Seamlessly migrates a guild to `new_primary_node`:
    /// 1. Signs `GuildConfig` v+1 switching `primary_node` (retaining old primary in `backup_nodes`).
    /// 2. Replays the verified `GuildConfig` chain onto `new_primary_node` (and notifies old primary best-effort).
    /// 3. **Reseeds** all locally cached `envelopes` + latest MLS `GroupInfo` onto `new_primary_node`!
    pub async fn migrate_guild_node(
        &mut self,
        guild_id: &GuildId,
        new_primary_node: NodeEndpoint,
    ) -> Result<GuildConfig, DaemonError> {
        let now = unix_now();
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
        let old_primary = prev_cfg.primary_node.clone();

        let mut next_draft = prev_cfg.clone();
        next_draft.primary_node = new_primary_node.clone();
        next_draft
            .backup_nodes
            .retain(|n| n.node_id != new_primary_node.node_id);
        if old_primary.node_id != new_primary_node.node_id
            && !next_draft
                .backup_nodes
                .iter()
                .any(|n| n.node_id == old_primary.node_id)
        {
            next_draft.backup_nodes.push(old_primary.clone());
        }
        next_draft.updated_at = now;

        let next_cfg = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            sign_guild_config_update(&prev_cfg, next_draft, &s.identity)?
        };

        // Replay full GuildConfig history (v1..=v_prev) onto `new_primary_node` so it can verify
        // the entire cryptographic hash chain from genesis before accepting `next_cfg`!
        let history = self
            .profiles
            .storage()
            .load_all_guild_configs(pid, guild_id)
            .await?;
        for hist_cfg in &history {
            let _ = self
                .node_client
                .submit_guild_config(&new_primary_node, hist_cfg, None)
                .await;
        }
        let sub_res = self
            .node_client
            .submit_guild_config(&new_primary_node, &next_cfg, None)
            .await;
        let saved_cfg = self.handle_node_result(sub_res).await?;

        // Best-effort notify old primary node so peers polling it learn the new `primary_node`!
        if old_primary.node_id != new_primary_node.node_id {
            let _ = self
                .node_client
                .submit_guild_config(&old_primary, &saved_cfg, None)
                .await;
        }

        // Reseed locally cached non-tombstone envelopes onto `new_primary_node`!
        let cached = self
            .profiles
            .storage()
            .load_cached_envelopes(pid, guild_id, 0)
            .await?;
        for mut env in cached {
            if env.kind == EnvelopeKind::Tombstone || env.ciphertext.is_empty() {
                continue;
            }
            if env.expires_at.is_some_and(|exp| exp <= now) {
                continue;
            }
            env.seq = 0;
            env.prev_hash = Hash32::ZERO;
            let res = {
                let s = self
                    .profiles
                    .active_session()
                    .ok_or(DaemonError::ProfileLocked)?;
                self.node_client
                    .submit_envelope(&new_primary_node, &s.identity, &env)
                    .await
            };
            let _ = self.handle_node_result(res).await;
        }

        // Upload latest MLS GroupInfo to `new_primary_node`.
        if let (Some(mls), Some(group)) = (self.mls.as_ref(), self.mls_groups.get(guild_id))
            && let Ok(gi) = mls.export_group_info(group)
        {
            let epoch = group.epoch().as_u64();
            let gi_res = {
                let s = self
                    .profiles
                    .active_session()
                    .ok_or(DaemonError::ProfileLocked)?;
                self.node_client
                    .put_mls_group_info(&new_primary_node, &s.identity, guild_id, epoch, gi)
                    .await
            };
            let _ = self.handle_node_result(gi_res).await;
        }

        self.profiles
            .storage()
            .save_guild_config(pid, &saved_cfg)
            .await?;
        {
            let s = self
                .profiles
                .active_session_mut()
                .ok_or(DaemonError::ProfileLocked)?;
            if let Some(rec) = s.social_graph.guilds.get_mut(guild_id) {
                rec.primary_node = saved_cfg.primary_node.clone();
                rec.backup_nodes = saved_cfg.backup_nodes.clone();
            }
        }
        self.profiles.save_active_social_graph(now).await?;
        Ok(saved_cfg)
    }

    /// Checks whether a guild with `auto_failover == true` has an unreachable `primary_node`,
    /// and if so automatically migrates & reseeds it onto the first healthy `backup_node`!
    pub async fn try_auto_failover_guild(
        &mut self,
        guild_id: &GuildId,
    ) -> Result<Option<NodeEndpoint>, DaemonError> {
        let pid = self
            .profiles
            .active_session()
            .ok_or(DaemonError::ProfileLocked)?
            .profile_id;
        let cfg = self
            .profiles
            .storage()
            .load_latest_guild_config(pid, guild_id)
            .await?
            .ok_or_else(|| DaemonError::InvalidState("guild config not cached".into()))?;
        if !cfg.auto_failover || cfg.backup_nodes.is_empty() {
            return Ok(None);
        }
        if self.node_client.get_info(&cfg.primary_node).await.is_ok() {
            return Ok(None);
        }
        for backup in &cfg.backup_nodes {
            if self.node_client.get_info(backup).await.is_ok() {
                let migrated = self.migrate_guild_node(guild_id, backup.clone()).await?;
                return Ok(Some(migrated.primary_node));
            }
        }
        Ok(None)
    }

    /// Invites a member to a guild:
    /// 1. Claims their single-use MLS `KeyPackage` FIRST (prevents broken GuildConfig membership if 404).
    /// 2. Updates `GuildConfig v+1` with automatic `409 Conflict` rebase & retry.
    /// 3. Performs MLS `add_members`, publishes `MlsCommit` + updated `GroupInfo`, and delivers `Welcome`.
    pub async fn invite_member_to_guild(
        &mut self,
        guild_id: &GuildId,
        member: &RuneId,
        role_id: RoleId,
    ) -> Result<Vec<u8>, DaemonError> {
        let _ = self.refresh_latest_guild_config(guild_id).await;
        let pid = self
            .profiles
            .active_session()
            .ok_or(DaemonError::ProfileLocked)?
            .profile_id;
        let initial_cfg = self
            .profiles
            .storage()
            .load_latest_guild_config(pid, guild_id)
            .await?
            .ok_or_else(|| DaemonError::InvalidState("guild config not cached".into()))?;
        let node = initial_cfg.primary_node.clone();

        // 1. Claim member's single-use KeyPackage BEFORE mutating GuildConfig!
        let member_kp = self
            .claim_member_key_package_for_group(member, Some(&node))
            .await?;

        // 2. Update & sign GuildConfig v+1 with automatic `409 Conflict` pull-rebase-retry (up to 2 attempts).
        let mut saved_cfg_opt = None;
        for attempt in 0..2 {
            if attempt > 0 {
                let _ = self.refresh_latest_guild_config(guild_id).await;
            }
            let prev_cfg = self
                .profiles
                .storage()
                .load_latest_guild_config(pid, guild_id)
                .await?
                .ok_or_else(|| DaemonError::InvalidState("guild config not cached".into()))?;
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
            match self.handle_node_result(cfg_res).await {
                Ok(saved_cfg) => {
                    self.profiles
                        .storage()
                        .save_guild_config(pid, &saved_cfg)
                        .await?;
                    let _ = self.events_tx.send(DaemonEvent::GuildConfigUpdated {
                        guild_id: *guild_id,
                        version: saved_cfg.version,
                    });
                    saved_cfg_opt = Some(saved_cfg);
                    break;
                }
                Err(DaemonError::RemoteNode { status: 409, .. }) if attempt == 0 => {
                    continue;
                }
                Err(e) => return Err(e),
            }
        }
        let _saved_cfg = saved_cfg_opt
            .ok_or_else(|| DaemonError::Network("failed to commit guild config after conflict retry".into()))?;

        // 3. Stage MLS add_members (validating RNMC2 credential + member ownership) WITHOUT
        //    merging yet so a failed/rejected network submit NEVER forks the local MLS epoch!
        let (staged_commit_bytes, welcome_bytes, staged_new_epoch) = {
            let mls = self.mls.as_ref().ok_or(DaemonError::ProfileLocked)?;
            let group = self
                .mls_groups
                .get_mut(guild_id)
                .ok_or_else(|| DaemonError::InvalidState("MLS group not loaded".into()))?;
            let bundle =
                mls.stage_add_members_checked(group, &[(member_kp.clone(), Some(*member))], true)?;
            (
                bundle.commit_bytes,
                bundle.welcome_bytes,
                group.epoch().as_u64().saturating_add(1),
            )
        };

        // 4. Broadcast Commit envelope FIRST; merge local pending commit ONLY if the node accepts it!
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
            mls_epoch: staged_new_epoch,
            kind: EnvelopeKind::MlsCommit,
            ciphertext: staged_commit_bytes,
            created_at: unix_now(),
            expires_at: None,
        };
        let env_res = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            self.node_client.submit_envelope(&node, &s.identity, &env).await
        };
        let saved_env = match self.handle_node_result(env_res).await {
            Ok(saved) => saved,
            Err(err) => {
                if let (Some(mls), Some(group)) = (self.mls.as_ref(), self.mls_groups.get_mut(guild_id)) {
                    let _ = mls.clear_pending_commit(group);
                }
                return Err(err);
            }
        };

        let (new_epoch, fresh_gi) = {
            let mls = self.mls.as_ref().ok_or(DaemonError::ProfileLocked)?;
            let group = self
                .mls_groups
                .get_mut(guild_id)
                .ok_or_else(|| DaemonError::InvalidState("MLS group not loaded".into()))?;
            mls.merge_pending_commit(group)?;
            let gi = mls.export_group_info(group)?;
            (group.epoch().as_u64(), gi)
        };
        self.profiles.storage().cache_envelope(pid, &saved_env).await?;
        self.persist_mls_state().await?;

        let gi_res = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            self.node_client
                .put_mls_group_info(&node, &s.identity, guild_id, new_epoch, fresh_gi)
                .await
        };
        if let Err(DaemonError::AccountTombstoned) = self.handle_node_result(gi_res).await {
            return Err(DaemonError::AccountTombstoned);
        }

        // 5. Deliver Welcome via member's Mailbox — ALWAYS signcrypted (`MultiDeviceSealedEnvelope`)
        //    using all known active X25519 keys PLUS the verified X25519 key embedded in `member_kp`'s
        //    `DeviceCertificate`, eliminating plaintext `GuildWelcome` metadata leakage completely!
        let welcome_payload = MailboxWirePayload::GuildWelcome {
            guild_id: *guild_id,
            primary_node: node.clone(),
            welcome_bytes: welcome_bytes.clone(),
        };
        let raw_wire = postcard::to_allocvec(&welcome_payload)
            .map_err(|e| DaemonError::Proto(rune_proto::ProtoError::Serialization(e.to_string())))?;
        let mut x25519_keys = self
            .resolve_peer_x25519_keys(member, Some(&node))
            .await
            .unwrap_or_default();
        if let Ok(kp_x25519) = extract_certified_key_package_x25519(&member_kp, member)
            && !x25519_keys.contains(&kp_x25519)
        {
            x25519_keys.insert(0, kp_x25519);
        }
        if x25519_keys.is_empty() {
            return Err(DaemonError::InvalidState(
                "cannot seal GuildWelcome: invitee has no authenticated X25519 device key".into(),
            ));
        }
        let sealed_env = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            seal_authenticated_for_devices(
                &s.device,
                s.device_cert.clone(),
                *member,
                &x25519_keys,
                AAD_COMMON_MAILBOX_DM,
                b"mailbox-v2",
                &raw_wire,
            )?
        };
        let wire = postcard::to_allocvec(&sealed_env).map_err(|e| {
            DaemonError::Proto(rune_proto::ProtoError::Serialization(e.to_string()))
        })?;
        self.push_mailbox_replicated(member, MessageId::new(), wire, Some(&node))
            .await?;

        Ok(welcome_bytes)
    }

    /// Joins a `JoinPolicy::Public` guild via RFC 9420 External Commit without needing an invite
    /// or waiting for guild admins to be online!
    pub async fn join_public_guild_external_commit(
        &mut self,
        guild_id: &GuildId,
        primary_node: NodeEndpoint,
    ) -> Result<GuildConfig, DaemonError> {
        let cfg = self
            .fetch_and_verify_full_guild_config(&primary_node, guild_id)
            .await?;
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

        let (mut group, ext_commit_bytes) = {
            let mls = self.mls.as_ref().ok_or(DaemonError::ProfileLocked)?;
            mls.stage_join_by_external_commit(&raw_gi, true)?
        };
        let new_epoch = group.epoch().as_u64().saturating_add(1);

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
            expires_at: None,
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

        let (merged_epoch, new_gi_bytes) = {
            let mls = self.mls.as_ref().ok_or(DaemonError::ProfileLocked)?;
            mls.merge_pending_commit(&mut group)?;
            let gi = mls.export_group_info(&group)?;
            (group.epoch().as_u64(), gi)
        };
        self.profiles.storage().cache_envelope(pid, &saved_env).await?;

        let put_gi_res = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            self.node_client
                .put_mls_group_info(&primary_node, &s.identity, guild_id, merged_epoch, new_gi_bytes)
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
            let join_ts = s
                .social_graph
                .deleted_guilds
                .get(guild_id)
                .map(|&dt| now.max(dt.saturating_add(1)))
                .unwrap_or(now);
            s.social_graph.guilds.insert(
                *guild_id,
                GuildMembershipRecord {
                    guild_id: *guild_id,
                    primary_node,
                    backup_nodes: cfg.backup_nodes.clone(),
                    local_alias: None,
                    pinned: false,
                    sort_order: 0,
                    joined_at: join_ts,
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
        let cfg = self
            .fetch_and_verify_full_guild_config(&primary_node, guild_id)
            .await?;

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
            let join_ts = s
                .social_graph
                .deleted_guilds
                .get(guild_id)
                .map(|&dt| now.max(dt.saturating_add(1)))
                .unwrap_or(now);
            s.social_graph.guilds.insert(
                *guild_id,
                GuildMembershipRecord {
                    guild_id: *guild_id,
                    primary_node,
                    backup_nodes: cfg.backup_nodes.clone(),
                    local_alias: None,
                    pinned: false,
                    sort_order: 0,
                    joined_at: join_ts,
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
        let _ = self.refresh_latest_guild_config(guild_id).await;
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
        let _ = self.events_tx.send(DaemonEvent::GuildConfigUpdated {
            guild_id: *guild_id,
            version: saved_cfg.version,
        });

        let removal_bundle = {
            let mls = self.mls.as_ref().ok_or(DaemonError::ProfileLocked)?;
            let group = self
                .mls_groups
                .get_mut(guild_id)
                .ok_or_else(|| DaemonError::InvalidState("MLS group not loaded".into()))?;
            if mls.has_member_rune_id(group, target) {
                let commit = mls.stage_remove_member_by_rune_id(group, target)?;
                Some((commit, group.epoch().as_u64().saturating_add(1)))
            } else {
                // Pre-emptive ban: target had not joined MLS yet; GuildConfig ban still takes effect!
                None
            }
        };

        if let Some((remove_commit_bytes, staged_epoch)) = removal_bundle {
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
                mls_epoch: staged_epoch,
                kind: EnvelopeKind::MlsCommit,
                ciphertext: remove_commit_bytes,
                created_at: unix_now(),
                expires_at: None,
            };
            let env_res = {
                let s = self
                    .profiles
                    .active_session()
                    .ok_or(DaemonError::ProfileLocked)?;
                self.node_client.submit_envelope(&node, &s.identity, &env).await
            };
            let saved_env = match self.handle_node_result(env_res).await {
                Ok(saved) => saved,
                Err(err) => {
                    if let (Some(mls), Some(group)) =
                        (self.mls.as_ref(), self.mls_groups.get_mut(guild_id))
                    {
                        let _ = mls.clear_pending_commit(group);
                    }
                    return Err(err);
                }
            };
            let (new_epoch, new_gi_bytes) = {
                let mls = self.mls.as_ref().ok_or(DaemonError::ProfileLocked)?;
                let group = self
                    .mls_groups
                    .get_mut(guild_id)
                    .ok_or_else(|| DaemonError::InvalidState("MLS group not loaded".into()))?;
                mls.merge_pending_commit(group)?;
                let gi = mls.export_group_info(group)?;
                (group.epoch().as_u64(), gi)
            };
            self.profiles.storage().cache_envelope(pid, &saved_env).await?;
            self.persist_mls_state().await?;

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
        let _ = self.refresh_latest_guild_config(guild_id).await;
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
        next_draft.updated_at = unix_now();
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
        let _ = self.events_tx.send(DaemonEvent::GuildConfigUpdated {
            guild_id: *guild_id,
            version: saved.version,
        });
        Ok(channel_id)
    }

    /// Removes a channel from a guild (must leave at least 1 channel remaining).
    pub async fn delete_channel(
        &mut self,
        guild_id: &GuildId,
        channel_id: ChannelId,
    ) -> Result<(), DaemonError> {
        let _ = self.refresh_latest_guild_config(guild_id).await;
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
        if prev_cfg.channels.len() <= 1 {
            return Err(DaemonError::InvalidState(
                "cannot delete the last remaining channel in a guild".into(),
            ));
        }
        let node = prev_cfg.primary_node.clone();
        let mut next_draft = prev_cfg.clone();
        next_draft.updated_at = unix_now();
        next_draft.channels.remove(&channel_id);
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
        let _ = self.events_tx.send(DaemonEvent::GuildConfigUpdated {
            guild_id: *guild_id,
            version: saved.version,
        });
        Ok(())
    }

    /// Updates guild settings, custom roles, `@everyone` default permissions, or channel role ACLs.
    #[allow(clippy::too_many_arguments)]
    pub async fn update_guild_config(
        &mut self,
        guild_id: &GuildId,
        name: Option<String>,
        description: Option<String>,
        join_policy: Option<JoinPolicy>,
        history_visibility: Option<HistoryVisibility>,
        auto_failover: Option<bool>,
        roles: Option<Vec<RoleDef>>,
        default_role_permissions: Option<u32>,
        channel_allowed_roles: Option<(ChannelId, Option<Vec<RoleId>>)>,
        rename_channel: Option<(ChannelId, String)>,
    ) -> Result<GuildConfig, DaemonError> {
        let _ = self.refresh_latest_guild_config(guild_id).await;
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
        next_draft.updated_at = unix_now();

        if let Some(jp) = join_policy {
            next_draft.join_policy = jp;
        }
        if let Some(hv) = history_visibility {
            next_draft.history_visibility = hv;
        }
        if let Some(af) = auto_failover {
            next_draft.auto_failover = af;
            next_draft.failover_timeout_secs = if af { 60 } else { 0 };
        }
        if name.is_some() || description.is_some() {
            let mut meta = next_draft.public_meta.clone().unwrap_or(PublicListingMeta {
                name: self
                    .profiles
                    .active_session()
                    .and_then(|s| s.social_graph.guilds.get(guild_id))
                    .and_then(|g| g.local_alias.clone())
                    .unwrap_or_else(|| format!("Guild {}", &guild_id.0.to_hex()[..8])),
                description: String::new(),
                tags: Vec::new(),
            });
            if let Some(new_name) = name {
                let trimmed = new_name.trim().to_string();
                if !trimmed.is_empty() {
                    meta.name = trimmed;
                }
            }
            if let Some(new_desc) = description {
                meta.description = new_desc;
            }
            next_draft.public_meta = Some(meta);
        }
        if let Some(new_roles) = roles {
            let mut role_map = BTreeMap::new();
            for r in new_roles {
                role_map.insert(r.id, r);
            }
            // Guarantee the default role (`@everyone`) always exists so non-role restrictions work.
            if !role_map.contains_key(&next_draft.default_role_id)
                && let Some(existing_def) = prev_cfg.roles.get(&prev_cfg.default_role_id)
            {
                role_map.insert(existing_def.id, existing_def.clone());
            }
            // Clean up member references to deleted roles.
            for assigned in next_draft.member_roles.values_mut() {
                assigned.retain(|rid| role_map.contains_key(rid));
            }
            next_draft.roles = role_map;
        }
        if let Some(bits) = default_role_permissions
            && let Some(def_role) = next_draft.roles.get_mut(&next_draft.default_role_id)
        {
            def_role.permissions = RolePermissions::from_bits_truncate(bits);
        }
        if let Some((cid, allowed)) = channel_allowed_roles
            && let Some(ch) = next_draft.channels.get_mut(&cid)
        {
            ch.allowed_roles = allowed.map(|v| v.into_iter().collect());
        }
        if let Some((cid, new_ch_name)) = rename_channel
            && let Some(ch) = next_draft.channels.get_mut(&cid)
        {
            let trimmed = new_ch_name.trim().to_string();
            if !trimmed.is_empty() {
                ch.name = trimmed;
            }
        }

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
        if saved.public_meta.is_some() {
            if let Some(s) = self.profiles.active_session_mut()
                && let Some(rec) = s.social_graph.guilds.get_mut(guild_id)
            {
                rec.local_alias = None;
            }
            let _ = self.profiles.save_active_social_graph(unix_now()).await;
        }
        let _ = self.events_tx.send(DaemonEvent::GuildConfigUpdated {
            guild_id: *guild_id,
            version: saved.version,
        });
        Ok(saved)
    }

    /// Assigns an existing guild role to a member by signing `GuildConfig` v+1.
    pub async fn assign_role(
        &mut self,
        guild_id: &GuildId,
        member: &RuneId,
        role_id: RoleId,
    ) -> Result<(), DaemonError> {
        let _ = self.refresh_latest_guild_config(guild_id).await;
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
        next_draft.updated_at = unix_now();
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
        let _ = self.events_tx.send(DaemonEvent::GuildConfigUpdated {
            guild_id: *guild_id,
            version: saved.version,
        });
        Ok(())
    }

    /// Replaces the full role set of a guild member (an empty list leaves only `@everyone` default permissions).
    pub async fn set_member_roles(
        &mut self,
        guild_id: &GuildId,
        member: &RuneId,
        role_ids: Vec<RoleId>,
    ) -> Result<(), DaemonError> {
        let _ = self.refresh_latest_guild_config(guild_id).await;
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
        next_draft.updated_at = unix_now();
        let valid_set: BTreeSet<RoleId> = role_ids
            .into_iter()
            .filter(|rid| next_draft.roles.contains_key(rid))
            .collect();
        next_draft.member_roles.insert(*member, valid_set);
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
        let _ = self.events_tx.send(DaemonEvent::GuildConfigUpdated {
            guild_id: *guild_id,
            version: saved.version,
        });
        Ok(())
    }

    /// Sends a cryptographically private Whisper (`/w`) inside a Guild or Group ONLY to `recipients`.
    /// Never touches the shared guild MLS timeline — non-recipients and nodes are 100% blind!
    pub async fn send_whisper(
        &mut self,
        scope_id: String,
        channel_id: ChannelId,
        recipients: Vec<RuneId>,
        body: String,
        ttl_secs: Option<u64>,
    ) -> Result<MessageId, DaemonError> {
        if body.trim().is_empty() {
            return Err(DaemonError::InvalidState("whisper body must not be empty".into()));
        }
        let (my_id, preferred_node, chat_level) = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            let my_id = s.identity.rune_id();
            if let Some(hex_part) = scope_id.strip_prefix("guild:") {
                let pk = rune_proto::PublicKeyBytes::from_hex(hex_part)?;
                let node = s
                    .social_graph
                    .guilds
                    .get(&GuildId(pk))
                    .map(|g| g.primary_node.clone());
                (my_id, node, PrivacyLevel::Common)
            } else if let Some(hex_part) = scope_id.strip_prefix("group:") {
                let pk = rune_proto::PublicKeyBytes::from_hex(hex_part)
                    .map_err(|_| DaemonError::InvalidState("invalid group scope_id".into()))?;
                let rec = s.social_graph.groups.get(&GroupId(pk));
                (
                    my_id,
                    rec.and_then(|r| r.primary_node.clone()),
                    rec.map(|r| r.chat_level).unwrap_or(PrivacyLevel::Common),
                )
            } else {
                return Err(DaemonError::InvalidState(
                    "whispers are only supported in guild and group chats".into(),
                ));
            }
        };

        let mut unique_targets: Vec<RuneId> = Vec::new();
        for r in recipients {
            if r != my_id && !unique_targets.contains(&r) {
                unique_targets.push(r);
            }
        }
        if unique_targets.is_empty() {
            return Err(DaemonError::InvalidState(
                "select at least one whisper recipient".into(),
            ));
        }

        let now = unix_now();
        let expires_at = ttl_secs.map(|s| now.saturating_add(s as i64));
        let msg_id = MessageId::new();

        // Store locally for sender only (encrypted at rest).
        self.profiles
            .record_local_message_with_ttl(
                &scope_id,
                channel_id,
                msg_id,
                chat_level,
                chat_level,
                my_id,
                &body,
                None,
                now,
                expires_at,
            )
            .await?;

        let allow_mailbox = chat_level == PrivacyLevel::Common;
        let control = PeerChatControlKind::WhisperMessage {
            scope_id: scope_id.clone(),
            channel_id,
            msg_id,
            recipients: unique_targets.clone(),
            body: body.clone(),
            created_at: now,
            expires_at,
        };
        for target in &unique_targets {
            self.send_peer_control_or_mailbox_via(
                target,
                control.clone(),
                allow_mailbox,
                preferred_node.as_ref(),
            )
            .await;
        }
        Ok(msg_id)
    }

    /// Sends an E2EE text message to a guild channel via OpenMLS + blind `rune-node`.
    pub async fn send_guild_message(
        &mut self,
        guild_id: &GuildId,
        channel_id: ChannelId,
        body: impl Into<String>,
        reply_to: Option<MessageId>,
    ) -> Result<MessageId, DaemonError> {
        self.send_guild_message_full(
            guild_id,
            channel_id,
            body,
            reply_to,
            vec![],
            None,
            None,
            None,
            None,
        )
        .await
    }

    /// Sends a rich E2EE message to a guild channel (mentions, voice metadata, forwarding,
    /// sender-encrypted link preview, and optional TTL `ttl_secs`).
    #[allow(clippy::too_many_arguments)]
    pub async fn send_guild_message_full(
        &mut self,
        guild_id: &GuildId,
        channel_id: ChannelId,
        body: impl Into<String>,
        reply_to: Option<MessageId>,
        mentions: Vec<MentionTarget>,
        voice_meta: Option<VoiceMessageMeta>,
        forwarded_from: Option<ForwardMeta>,
        link_preview: Option<LinkPreview>,
        ttl_secs: Option<u64>,
    ) -> Result<MessageId, DaemonError> {
        let body = body.into();
        let now = unix_now();
        let expires_at = ttl_secs.map(|s| now.saturating_add(s as i64));
        let msg_id = MessageId::new();
        let payload = ChatPayload::MessageNew {
            msg_id,
            channel_id,
            privacy_level: PrivacyLevel::Common,
            reply_to,
            body: ContentPayload::inline_text(body.clone()),
            attachments: vec![],
            mentions,
            voice_meta: voice_meta.map(Box::new),
            forwarded_from: forwarded_from.map(Box::new),
            link_preview: link_preview.map(Box::new),
            expires_at,
            created_at: now,
        };
        self.send_guild_payload(guild_id, msg_id, &payload, expires_at)
            .await?;

        let sender = self
            .profiles
            .active_session()
            .ok_or(DaemonError::ProfileLocked)?
            .identity
            .rune_id();
        self.profiles
            .record_local_message_with_ttl(
                &format!("guild:{}", guild_id.0),
                channel_id,
                msg_id,
                PrivacyLevel::Common,
                PrivacyLevel::Common,
                sender,
                &body,
                None,
                now,
                expires_at,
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
        let body = ContentPayload::inline_text("");
        let attachments = vec![ContentPayload::ExternalRef(ext_ref.clone())];
        let payload = ChatPayload::MessageNew {
            msg_id,
            channel_id,
            privacy_level: PrivacyLevel::Common,
            reply_to: None,
            body: body.clone(),
            attachments: attachments.clone(),
            mentions: vec![],
            voice_meta: None,
            forwarded_from: None,
            link_preview: None,
            expires_at: None,
            created_at: now,
        };
        self.send_guild_payload(guild_id, msg_id, &payload, None)
            .await?;

        // Persist the sender's own file message in local SQLite so `sync_guild` skipping
        // `already_processed` envelopes NEVER causes the sender to lose their own file after restart!
        let sender = self
            .profiles
            .active_session()
            .ok_or(DaemonError::ProfileLocked)?
            .identity
            .rune_id();
        let rendered_body = render_guild_message_body(&body, &attachments);
        self.profiles
            .record_local_message_with_ttl(
                &format!("guild:{}", guild_id.0),
                channel_id,
                msg_id,
                PrivacyLevel::Common,
                PrivacyLevel::Common,
                sender,
                &rendered_body,
                None,
                now,
                None,
            )
            .await?;
        Ok((msg_id, *ext_ref))
    }

    /// Downloads and decrypts an `ExternalBlobRef` from either a `StorageNode` or directly via P2P!
    /// Never forwards signed `x-rune-*` auth headers to untrusted external URLs outside known/guild nodes.
    pub async fn fetch_and_decrypt_blob(
        &mut self,
        ext: &ExternalBlobRef,
        peer_owner: Option<&RuneId>,
    ) -> Result<Vec<u8>, DaemonError> {
        let trusted_nodes = self.collect_known_and_guild_nodes();
        for loc in ext.locations.iter().take(8) {
            match loc {
                BlobLocation::StorageNode(node) => {
                    let is_trusted_node = trusted_nodes.iter().any(|known| {
                        known.node_id == node.node_id
                            && known.api_url.is_some()
                            && known.api_url.as_deref() == node.api_url.as_deref()
                    });
                    let res = {
                        let s = self.profiles.active_session();
                        let auth_identity = if is_trusted_node {
                            s.map(|x| &x.identity)
                        } else {
                            None
                        };
                        self.node_client
                            .download_blob(node, auth_identity, &ext.blob_id, None)
                            .await
                    };
                    if let Ok(ct) = self.handle_node_result(res).await {
                        return Ok(decrypt_blob(&ext.blob_id, &ext.file_key, &ext.nonce, &ct)?);
                    }
                }
                BlobLocation::Peer(_) => {
                    if !self.hide_ip_relay_only
                        && let (Some(peer_id), Some(p2p)) = (peer_owner, self.p2p.as_ref())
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
        let (pid, my_id) = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            (s.profile_id, s.identity.rune_id())
        };
        // Enforce strict authorship BEFORE sending an MLS edit envelope!
        if let Some(existing) = self.profiles.storage().get_message(pid, &target_msg_id).await?
            && existing.sender_pubkey != my_id
        {
            return Err(DaemonError::InvalidState(
                "cannot edit another user's message".into(),
            ));
        }
        let now = unix_now();
        let payload = ChatPayload::MessageEdit {
            target_msg_id,
            channel_id,
            new_body: ContentPayload::inline_text(new_body.clone()),
            edited_at: now,
        };
        self.send_guild_payload(guild_id, MessageId::new(), &payload, None)
            .await?;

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
        self.send_guild_payload(guild_id, MessageId::new(), &payload, None)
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

    pub(super) async fn send_guild_payload(
        &mut self,
        guild_id: &GuildId,
        envelope_msg_id: MessageId,
        payload: &ChatPayload,
        expires_at: Option<i64>,
    ) -> Result<Envelope, DaemonError> {
        let (ct, epoch) = {
            let mls = self.mls.as_ref().ok_or(DaemonError::ProfileLocked)?;
            let group = self
                .mls_groups
                .get_mut(guild_id)
                .ok_or_else(|| DaemonError::InvalidState("MLS group not loaded".into()))?;
            let ct = mls.encrypt_payload(group, payload)?;
            (ct, group.epoch().as_u64())
        };
        // Write-ahead persist MLS ratchet state BEFORE transmitting ciphertext over the network
        // so an unexpected crash after send can NEVER reuse the same MLS AEAD generation/nonce!
        self.persist_mls_state().await?;

        let (pid, primary_node, backup_nodes, env) = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            let rec = s
                .social_graph
                .guilds
                .get(guild_id)
                .ok_or_else(|| DaemonError::InvalidState("not in guild".into()))?;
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
                expires_at,
            };
            (
                s.profile_id,
                rec.primary_node.clone(),
                rec.backup_nodes.clone(),
                env,
            )
        };
        let mut res = {
            let s = self.profiles.active_session().ok_or(DaemonError::ProfileLocked)?;
            self.node_client
                .submit_envelope(&primary_node, &s.identity, &env)
                .await
        };
        if matches!(res, Err(DaemonError::Network(_))) {
            for backup in &backup_nodes {
                let attempt = {
                    let s = self.profiles.active_session().ok_or(DaemonError::ProfileLocked)?;
                    self.node_client
                        .submit_envelope(backup, &s.identity, &env)
                        .await
                };
                if attempt.is_ok() {
                    res = attempt;
                    break;
                }
            }
        }
        let saved = self.handle_node_result(res).await?;
        self.profiles.storage().cache_envelope(pid, &saved).await?;
        Ok(saved)
    }

    /// Fetches the complete `GuildConfig` history starting at genesis v1 from `node` and
    /// cryptographically verifies the entire hash-chain (closing self-signed v2+ forgery!).
    pub(super) async fn fetch_and_verify_full_guild_config(
        &mut self,
        node: &NodeEndpoint,
        guild_id: &GuildId,
    ) -> Result<GuildConfig, DaemonError> {
        let hist_res = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            self.node_client
                .get_guild_config_history(node, guild_id, 0, Some(&s.identity), None)
                .await
        };
        let history = self.handle_node_result(hist_res).await?;
        verify_guild_config_history_from_genesis(guild_id, &history)
    }

    /// Fetches the latest `GuildConfig` from `primary_node` (or `backup_nodes`), verifying every
    /// intermediate version transition via `/v1/guilds/{id}/config/history` when catching up across
    /// multiple admin edits (prevents `expected version N+1, got M` errors!), and emits `GuildConfigUpdated`.
    pub(super) async fn refresh_latest_guild_config(
        &mut self,
        guild_id: &GuildId,
    ) -> Result<(GuildConfig, NodeEndpoint, bool), DaemonError> {
        let (pid, mut node, fallback_nodes) = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            let rec = s
                .social_graph
                .guilds
                .get(guild_id)
                .ok_or_else(|| DaemonError::InvalidState("not in guild".into()))?;
            let mut fallbacks = rec.backup_nodes.clone();
            for kn in &s.social_graph.known_nodes {
                if kn.node_id != rec.primary_node.node_id
                    && !is_loopback_node(kn)
                    && !fallbacks.iter().any(|b| b.node_id == kn.node_id)
                {
                    fallbacks.push(kn.clone());
                }
            }
            (s.profile_id, rec.primary_node.clone(), fallbacks)
        };

        let mut cfg_res = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            self.node_client
                .get_guild_config(&node, guild_id, Some(&s.identity), None)
                .await
        };
        if matches!(cfg_res, Err(DaemonError::Network(_))) {
            for backup in &fallback_nodes {
                let probe = {
                    let s = self
                        .profiles
                        .active_session()
                        .ok_or(DaemonError::ProfileLocked)?;
                    self.node_client
                        .get_guild_config(backup, guild_id, Some(&s.identity), None)
                        .await
                };
                if probe.is_ok() {
                    node = backup.clone();
                    cfg_res = probe;
                    break;
                }
            }
        }
        let latest_cfg = self.handle_node_result(cfg_res).await?;
        if latest_cfg.guild_id != *guild_id {
            return Err(DaemonError::InvalidState(
                "node returned GuildConfig for mismatched guild_id".into(),
            ));
        }

        let changed;
        if let Some(prev_cfg) = self
            .profiles
            .storage()
            .load_latest_guild_config(pid, guild_id)
            .await?
        {
            if latest_cfg.version > prev_cfg.version {
                if latest_cfg.version == prev_cfg.version + 1 {
                    verify_guild_config_transition(&prev_cfg, &latest_cfg)?;
                    self.profiles
                        .storage()
                        .save_guild_config(pid, &latest_cfg)
                        .await?;
                } else {
                    // Multi-version catchup (e.g. v6 -> v12): fetch & verify EVERY intermediate transition!
                    let hist_res = {
                        let s = self
                            .profiles
                            .active_session()
                            .ok_or(DaemonError::ProfileLocked)?;
                        self.node_client
                            .get_guild_config_history(
                                &node,
                                guild_id,
                                prev_cfg.version,
                                Some(&s.identity),
                                None,
                            )
                            .await
                    };
                    let steps = self.handle_node_result(hist_res).await?;
                    let verified_head = verify_guild_config_steps(&prev_cfg, &steps)?;
                    if verified_head.version < latest_cfg.version {
                        return Err(DaemonError::InvalidState(format!(
                            "incomplete GuildConfig history: reached v{}, latest is v{}",
                            verified_head.version, latest_cfg.version
                        )));
                    }
                    for step in &steps {
                        if step.version > prev_cfg.version {
                            self.profiles.storage().save_guild_config(pid, step).await?;
                        }
                    }
                }
                changed = true;
                let _ = self.events_tx.send(DaemonEvent::GuildConfigUpdated {
                    guild_id: *guild_id,
                    version: latest_cfg.version,
                });
            } else {
                return Ok((prev_cfg, node, false));
            }
        } else {
            // No locally cached config yet -> strictly verify the full chain starting at genesis v1!
            let verified_head = self
                .fetch_and_verify_full_guild_config(&node, guild_id)
                .await?;
            self.profiles
                .storage()
                .save_guild_config(pid, &verified_head)
                .await?;
            changed = true;
            let _ = self.events_tx.send(DaemonEvent::GuildConfigUpdated {
                guild_id: *guild_id,
                version: verified_head.version,
            });
            return Ok((verified_head, node, changed));
        }
        Ok((latest_cfg, node, changed))
    }

    /// Pulls new envelopes from `primary_node`, follows seamless guild migrations automatically,
    /// processes MLS Commits & Application messages, verifies edit/delete permissions, and updates SQLite.
    pub async fn sync_guild(
        &mut self,
        guild_id: &GuildId,
        after_seq: u64,
    ) -> Result<Vec<ChatPayload>, DaemonError> {
        let (pid, my_id) = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            if !s.social_graph.guilds.contains_key(guild_id) {
                return Err(DaemonError::InvalidState("not in guild".into()));
            }
            (s.profile_id, s.identity.rune_id())
        };

        let now = unix_now();
        let _ = self.profiles.storage().purge_expired_messages(pid, now).await?;
        let (latest_cfg, mut node, _cfg_changed) = self.refresh_latest_guild_config(guild_id).await?;

        // Best-effort publish own profile card + PARALLEL member profile card hydration (never stalls sync!).
        let my_last_pub = self.profile_fetch_ts.get(&my_id).copied().unwrap_or(0);
        if now.saturating_sub(my_last_pub) > 300 {
            self.profile_fetch_ts.insert(my_id, now);
            let my_card = self
                .profiles
                .storage()
                .load_user_profile(pid, &my_id)
                .await
                .ok()
                .flatten();
            let card_to_pub = match my_card {
                Some(c) => Some(c),
                None => self.profiles.active_session().and_then(|s| {
                    sign_user_profile_card(
                        &s.identity,
                        1,
                        s.display_name.clone(),
                        s.social_graph.bio.clone(),
                        s.social_graph.avatar_ref.clone(),
                        vec![s.device_cert.clone()],
                        vec![],
                        now,
                    )
                    .ok()
                }),
            };
            if let Some(c) = card_to_pub {
                let _ = self.profiles.storage().save_user_profile(pid, &c).await;
                let _ = tokio::time::timeout(
                    Duration::from_millis(1200),
                    self.node_client.put_user_profile(&node, &c, None),
                )
                .await;
            }
        }
        let mut members_to_fetch = Vec::new();
        for member in latest_cfg.member_roles.keys() {
            if *member == my_id || members_to_fetch.len() >= 8 {
                continue;
            }
            let last_ts = self.profile_fetch_ts.get(member).copied().unwrap_or(0);
            if now.saturating_sub(last_ts) > 90 {
                self.profile_fetch_ts.insert(*member, now);
                members_to_fetch.push(*member);
            }
        }
        if !members_to_fetch.is_empty() {
            let client = self.node_client.clone();
            let node_clone = node.clone();
            let id_bytes = self
                .profiles
                .active_session()
                .map(|s| s.identity.to_secret_bytes());
            let futs = members_to_fetch.into_iter().map(|member| {
                let c = client.clone();
                let n = node_clone.clone();
                let id_opt = id_bytes.map(IdentityKeyPair::from_secret_bytes);
                async move {
                    let res = tokio::time::timeout(
                        Duration::from_millis(1200),
                        c.get_user_profile(&n, &member, id_opt.as_ref(), None),
                    )
                    .await;
                    (member, res)
                }
            });
            for (_member, outcome) in join_all(futs).await {
                if let Ok(Ok(Some(card))) = outcome
                    && verify_user_profile_card(&card).is_ok()
                {
                    let _ = self.profiles.storage().save_user_profile(pid, &card).await;
                    self.cache_peer_profile_keys(&card);
                    let _ = self.events_tx.send(DaemonEvent::ProfileUpdated { card });
                }
            }
        }

        // Seamless node migration follow: if signed GuildConfig switched `primary_node`, follow it!
        let mut switched_node = false;
        if latest_cfg.primary_node.node_id != node.node_id {
            node = latest_cfg.primary_node.clone();
            switched_node = true;
            {
                let s = self
                    .profiles
                    .active_session_mut()
                    .ok_or(DaemonError::ProfileLocked)?;
                if let Some(rec) = s.social_graph.guilds.get_mut(guild_id) {
                    rec.primary_node = latest_cfg.primary_node.clone();
                    rec.backup_nodes = latest_cfg.backup_nodes.clone();
                }
            }
            self.profiles.save_active_social_graph(unix_now()).await?;
        }

        // Scope sync cursor by `(guild_id, node_id)` so migrating to a fresh node syncs cleanly from seq 0!
        let cursor_key = format!("guild:{}:{}", guild_id.0, node.node_id.0);
        let stored_cursor = self
            .profiles
            .storage()
            .get_sync_cursor(pid, &cursor_key)
            .await?;
        let effective_after = if switched_node {
            stored_cursor
        } else {
            after_seq.max(stored_cursor)
        };

        let mut received = Vec::new();
        let scope_id = format!("guild:{}", guild_id.0);
        let mut prev_verified: Option<(u64, Hash32)> = None;
        let mut last_seen_seq = stored_cursor;
        let mut page_after = effective_after;
        const PAGE_LIMIT: u32 = 200;
        const MAX_SYNC_PAGES: usize = 25;

        for _page in 0..MAX_SYNC_PAGES {
            let env_res = {
                let s = self
                    .profiles
                    .active_session()
                    .ok_or(DaemonError::ProfileLocked)?;
                self.node_client
                    .fetch_envelopes(&node, &s.identity, guild_id, page_after, PAGE_LIMIT)
                    .await
            };
            let envelopes = self.handle_node_result(env_res).await?;
            let batch_len = envelopes.len();
            if batch_len == 0 {
                break;
            }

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

                let already_processed = self
                    .profiles
                    .storage()
                    .has_cached_envelope_msg_id(pid, guild_id, &env.msg_id)
                    .await?
                    || self
                        .profiles
                        .storage()
                        .get_message(pid, &env.msg_id)
                        .await?
                        .is_some();

                self.profiles.storage().cache_envelope(pid, &env).await?;
                last_seen_seq = env.seq;
                if already_processed {
                    continue;
                }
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
                }
                // NOTE: Do NOT skip `env.sender_pubkey == my_id` here! Other linked devices of our
                // own account have distinct MLS leaves and MUST sync our sent messages, whereas the
                // originating device already skipped via `already_processed` above.
                let event = {
                    let mls = self.mls.as_ref().ok_or(DaemonError::ProfileLocked)?;
                    let group = self
                        .mls_groups
                        .get_mut(guild_id)
                        .ok_or_else(|| DaemonError::InvalidState("MLS group missing".into()))?;
                    match mls.process_incoming_with_policy(group, &env.ciphertext, true, |summary| {
                        authorize_guild_staged_commit(&latest_cfg, summary, &env.sender_pubkey)
                    }) {
                        Ok(ev) => ev,
                        Err(err) => {
                            // Never permanently wedge guild sync on a single stale-epoch, own-leaf,
                            // or rejected unauthorized envelope — log and advance cursor past it!
                            tracing::warn!(
                                guild_id = %guild_id.0,
                                seq = env.seq,
                                mls_epoch = env.mls_epoch,
                                error = %err,
                                "skipping undecryptable or unauthorized guild MLS envelope"
                            );
                            continue;
                        }
                    }
                };

                if let ProcessedMlsEvent::Application { sender, payload } = event {
                    let payload = *payload;
                    // Verify outer authenticated envelope sender matches the MLS leaf identity
                    // (except authorized MANAGE_CONFIG reseeds).
                    if sender.rune_id != env.sender_pubkey
                        && !latest_cfg.has_permission(&env.sender_pubkey, RolePermissions::MANAGE_CONFIG)
                    {
                        tracing::warn!(
                            guild_id = %guild_id.0,
                            seq = env.seq,
                            "rejected guild message with mismatched MLS sender vs envelope sender"
                        );
                        continue;
                    }
                    let is_blocked = self
                        .profiles
                        .active_session()
                        .is_some_and(|s| s.social_graph.blocked_users.contains(&sender.rune_id));
                    if latest_cfg.is_banned(&sender.rune_id) || is_blocked {
                        continue;
                    }
                    match &payload {
                        ChatPayload::MessageNew {
                            msg_id,
                            channel_id,
                            body,
                            attachments,
                            expires_at,
                            created_at,
                            ..
                        } => {
                            if expires_at.is_some_and(|exp| exp <= unix_now()) {
                                continue;
                            }
                            // Clamp client-provided timestamp to [env.created_at - 300, env.created_at + 300]
                            // so malicious peers cannot pin messages into the year 2099!
                            let clamped_ts = (*created_at)
                                .clamp(env.created_at.saturating_sub(300), env.created_at.saturating_add(300));
                            let rendered_body = render_guild_message_body(body, attachments);
                            self.profiles
                                .record_local_message_with_ttl(
                                    &scope_id,
                                    *channel_id,
                                    *msg_id,
                                    PrivacyLevel::Common,
                                    PrivacyLevel::Common,
                                    sender.rune_id,
                                    &rendered_body,
                                    None,
                                    clamped_ts,
                                    *expires_at,
                                )
                                .await?;
                            let _ = self.events_tx.send(DaemonEvent::MessageReceived {
                                scope_id: scope_id.clone(),
                                channel_id: *channel_id,
                                msg_id: *msg_id,
                                sender: sender.rune_id,
                                privacy_level: PrivacyLevel::Common,
                                body: rendered_body,
                                created_at: clamped_ts,
                                expires_at: *expires_at,
                                receipt_status: None,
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
                            let clamped_edit_ts = (*edited_at)
                                .clamp(env.created_at.saturating_sub(300), env.created_at.saturating_add(300));
                            let updated = self
                                .profiles
                                .edit_local_message(
                                    &scope_id,
                                    *channel_id,
                                    *target_msg_id,
                                    sender.rune_id,
                                    new_text,
                                    clamped_edit_ts,
                                )
                                .await?;
                            if updated {
                                let _ = self.events_tx.send(DaemonEvent::MessageEdited {
                                    scope_id: scope_id.clone(),
                                    channel_id: *channel_id,
                                    msg_id: *target_msg_id,
                                    new_body: new_text.to_string(),
                                    edited_at: clamped_edit_ts,
                                });
                            }
                        }
                        ChatPayload::MessageDelete {
                            target_msg_id,
                            channel_id,
                            ..
                        } => {
                            // O(1) single-row lookup instead of decrypting the ENTIRE channel history!
                            let is_author = self
                                .profiles
                                .storage()
                                .get_message(pid, target_msg_id)
                                .await
                                .ok()
                                .flatten()
                                .is_some_and(|m| {
                                    m.scope_id == scope_id
                                        && m.channel_id == *channel_id
                                        && m.sender_pubkey == sender.rune_id
                                });
                            let is_mod = latest_cfg
                                .has_permission(&sender.rune_id, RolePermissions::DELETE_ANY);
                            if is_author || is_mod {
                                let _ = self
                                    .profiles
                                    .mark_local_message_deleted(
                                        &scope_id,
                                        *channel_id,
                                        *target_msg_id,
                                    )
                                    .await?;
                                let _ = self.events_tx.send(DaemonEvent::MessageDeleted {
                                    scope_id: scope_id.clone(),
                                    channel_id: *channel_id,
                                    msg_id: *target_msg_id,
                                    deleted_by: sender.rune_id,
                                });
                            }
                        }
                        ChatPayload::DeliveryReceipt {
                            msg_id: target_msg_id,
                            status,
                            at,
                        } => {
                            let _ = self
                                .profiles
                                .storage()
                                .upsert_receipt(
                                    pid,
                                    &StoredReceipt {
                                        scope_id: scope_id.clone(),
                                        msg_id: *target_msg_id,
                                        by_pubkey: sender.rune_id,
                                        status: *status,
                                        updated_at: *at,
                                    },
                                )
                                .await;
                            let _ = self.events_tx.send(DaemonEvent::ReceiptUpdated {
                                scope_id: scope_id.clone(),
                                msg_id: *target_msg_id,
                                by: sender.rune_id,
                                status: *status,
                                at: *at,
                            });
                        }
                        ChatPayload::BurnSession { .. } => {}
                    }
                    received.push(payload);
                }
            }

            page_after = last_seen_seq;
            if batch_len < PAGE_LIMIT as usize {
                break;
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

}
