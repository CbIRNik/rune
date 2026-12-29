use super::*;

impl DaemonEngine {
    // -------------------------------------------------------------------------
    // Groups (Group DM: Owner full access + delegated member perms in 1 click)
    // -------------------------------------------------------------------------

    /// Claims fresh MLS `KeyPackage`s for one or more group members **concurrently** across
    /// prioritized healthy nodes (racing external nodes per peer with a tight 3.5s timeout and
    /// falling back to loopback only when needed), eliminating sequential N_peers × N_nodes stalls!
    pub(super) async fn claim_member_key_packages_parallel(
        &mut self,
        members: &[RuneId],
        group_node: Option<&NodeEndpoint>,
    ) -> Result<Vec<(Vec<u8>, Option<RuneId>)>, DaemonError> {
        if members.is_empty() {
            return Ok(Vec::new());
        }
        let (id_bytes, peer_plans) = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            let id_bytes = Zeroizing::new(s.identity.to_secret_bytes());
            let mut plans = Vec::with_capacity(members.len());
            for member in members {
                let mut ext_nodes: Vec<NodeEndpoint> = Vec::new();
                let mut lo_nodes: Vec<NodeEndpoint> = Vec::new();
                let mut push_unique = |ep: NodeEndpoint| {
                    if ep.api_url.is_none() {
                        return;
                    }
                    let target = if is_loopback_node(&ep) {
                        &mut lo_nodes
                    } else {
                        &mut ext_nodes
                    };
                    if !target.iter().any(|n| n.node_id == ep.node_id) {
                        target.push(ep);
                    }
                };
                if let Some(n) = group_node {
                    push_unique(n.clone());
                }
                if let Some(f) = s.social_graph.friends.get(member) {
                    for n in &f.routing_hints {
                        push_unique(n.clone());
                    }
                }
                for n in &s.social_graph.known_nodes {
                    push_unique(n.clone());
                }
                let label = s
                    .social_graph
                    .friends
                    .get(member)
                    .map(|f| {
                        f.petname
                            .clone()
                            .filter(|p| !p.trim().is_empty())
                            .unwrap_or_else(|| f.display_name.clone())
                    })
                    .filter(|name| !name.trim().is_empty())
                    .unwrap_or_else(|| format!("{}…", &member.to_hex()[..10]));
                plans.push((*member, ext_nodes, lo_nodes, label));
            }
            (id_bytes, plans)
        };

        let client = self.node_client.clone();
        let id_raw = *id_bytes;
        let futs = peer_plans
            .into_iter()
            .map(|(member, ext_nodes, lo_nodes, label)| {
                let c = client.clone();
                async move {
                    if ext_nodes.is_empty() && lo_nodes.is_empty() {
                        return Err(DaemonError::Network(
                            "no node available to claim member KeyPackage".into(),
                        ));
                    }
                    let mut saw_no_key_packages = false;
                    let mut last_err: Option<DaemonError> = None;

                    // Try healthy external nodes first in parallel, then backoff external, then loopback.
                    let healthy_ext: Vec<NodeEndpoint> = ext_nodes
                        .iter()
                        .filter(|n| !c.is_in_backoff(n))
                        .cloned()
                        .collect();
                    let backoff_ext: Vec<NodeEndpoint> = ext_nodes
                        .into_iter()
                        .filter(|n| c.is_in_backoff(n))
                        .collect();

                    for batch in [healthy_ext, backoff_ext, lo_nodes] {
                        if batch.is_empty() {
                            continue;
                        }
                        let mut in_flight: futures_util::stream::FuturesUnordered<_> = batch
                            .into_iter()
                            .take(4)
                            .map(|node| {
                                let c2 = c.clone();
                                let id = IdentityKeyPair::from_secret_bytes(id_raw);
                                async move {
                                    let res = tokio::time::timeout(
                                        Duration::from_millis(3500),
                                        c2.claim_key_package(&node, &id, &member, None),
                                    )
                                    .await;
                                    if res.is_err() {
                                        c2.note_timeout_for_node(&node);
                                    }
                                    res
                                }
                            })
                            .collect();
                        while let Some(outcome) = in_flight.next().await {
                            match outcome {
                                Ok(Ok(kp)) => return Ok((kp, Some(member))),
                                Ok(Err(e @ DaemonError::RemoteAccountDeleted(_))) => {
                                    return Err(e);
                                }
                                Ok(Err(DaemonError::RemoteNode { status: 404, .. })) => {
                                    saw_no_key_packages = true;
                                }
                                Ok(Err(e)) => last_err = Some(e),
                                Err(_) => {
                                    last_err = Some(DaemonError::Network(
                                        "claim KeyPackage timed out".into(),
                                    ));
                                }
                            }
                        }
                    }

                    if saw_no_key_packages {
                        return Err(DaemonError::InvalidState(format!(
                            "У участника «{label}» нет активных MLS KeyPackage на общих нодах — попросите его открыть Rune и подключить ту же ноду"
                        )));
                    }
                    Err(last_err.unwrap_or_else(|| {
                        DaemonError::Network(
                            "failed to claim member KeyPackage from any connected node".into(),
                        )
                    }))
                }
            });

        let results = futures_util::future::join_all(futs).await;
        let mut out = Vec::with_capacity(results.len());
        for res in results {
            out.push(self.handle_node_result(res).await?);
        }
        Ok(out)
    }

    pub(super) async fn claim_member_key_package_for_group(
        &mut self,
        member: &RuneId,
        group_node: Option<&NodeEndpoint>,
    ) -> Result<Vec<u8>, DaemonError> {
        let mut res = self
            .claim_member_key_packages_parallel(&[*member], group_node)
            .await?;
        res.pop()
            .map(|(kp, _)| kp)
            .ok_or_else(|| DaemonError::Network("failed to claim member KeyPackage".into()))
    }

    /// Creates a Group DM in 1 click with `Common`, `Shadow`, or `Secret` privacy.
    pub async fn create_group(
        &mut self,
        name: String,
        members: Vec<RuneId>,
        chat_level: PrivacyLevel,
        primary_node: Option<NodeEndpoint>,
    ) -> Result<GroupConfig, DaemonError> {
        let now = unix_now();
        let (pid, my_id) = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            if chat_level == PrivacyLevel::Secret && s.secret_key.is_none() {
                return Err(DaemonError::SecretLayerLocked);
            }
            (s.profile_id, s.identity.rune_id())
        };

        let mut initial_members: BTreeMap<RuneId, GroupPermissions> = BTreeMap::new();
        let mut peer_list: Vec<RuneId> = Vec::new();
        {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            for m in members {
                if m == my_id || s.social_graph.blocked_users.contains(&m) {
                    continue;
                }
                if initial_members
                    .insert(m, GroupPermissions::empty())
                    .is_none()
                {
                    peer_list.push(m);
                }
            }
        }

        let (_gkp, cfg) = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            create_genesis_group_config(
                &s.identity,
                NewGroupParams {
                    name: name.clone(),
                    avatar_ref: None,
                    chat_level,
                    primary_node: primary_node.clone(),
                    initial_members,
                    now,
                },
            )?
        };

        let mut group = self
            .mls
            .as_ref()
            .ok_or(DaemonError::ProfileLocked)?
            .create_group(cfg.group_id.0.as_bytes())?;

        let mut welcomes_by_peer: Vec<(RuneId, Vec<u8>)> = Vec::new();
        if !peer_list.is_empty() {
            let kps_with_owners = self
                .claim_member_key_packages_parallel(&peer_list, primary_node.as_ref())
                .await?;
            let mls = self.mls.as_ref().ok_or(DaemonError::ProfileLocked)?;
            let bundle = mls.stage_add_members_checked(&mut group, &kps_with_owners, true)?;
            mls.merge_pending_commit(&mut group)?;
            for peer in &peer_list {
                welcomes_by_peer.push((*peer, bundle.welcome_bytes.clone()));
            }
        }

        self.mls_group_dms.insert(cfg.group_id, group);
        self.profiles
            .storage()
            .save_group_config(pid, &cfg)
            .await?;
        {
            let s = self
                .profiles
                .active_session_mut()
                .ok_or(DaemonError::ProfileLocked)?;
            s.social_graph.groups.insert(
                cfg.group_id,
                GroupMembershipRecord {
                    group_id: cfg.group_id,
                    primary_node: primary_node.clone(),
                    chat_level,
                    local_alias: None,
                    pinned: false,
                    sort_order: 0,
                    joined_at: now,
                },
            );
        }
        self.profiles.save_active_social_graph(now).await?;
        self.persist_mls_state().await?;

        let allow_mb = chat_level == PrivacyLevel::Common;
        let welcome_deliveries: Vec<(RuneId, PeerChatControlKind)> = welcomes_by_peer
            .into_iter()
            .map(|(peer, welcome_bytes)| {
                (
                    peer,
                    PeerChatControlKind::GroupConfigUpdate {
                        config: Box::new(cfg.clone()),
                        welcome_bytes: Some(welcome_bytes),
                        commit_bytes: None,
                    },
                )
            })
            .collect();
        self.send_peer_controls_parallel(welcome_deliveries, allow_mb, cfg.primary_node.as_ref())
            .await;

        let _ = self.events_tx.send(DaemonEvent::GroupCreated {
            group_id: cfg.group_id,
            name: cfg.name.clone(),
            chat_level: cfg.chat_level,
        });
        Ok(cfg)
    }

    pub(super) async fn broadcast_group_config_update(
        &mut self,
        cfg: &GroupConfig,
        commit_bytes: Option<Vec<u8>>,
        extra_targets: &[RuneId],
    ) {
        let Some(my_id) = self.profiles.active_session().map(|s| s.identity.rune_id()) else {
            return;
        };
        let allow_mb = cfg.chat_level == PrivacyLevel::Common;
        let mut targets: BTreeSet<RuneId> = cfg.members.keys().copied().collect();
        for t in extra_targets {
            targets.insert(*t);
        }
        targets.remove(&my_id);
        let deliveries: Vec<(RuneId, PeerChatControlKind)> = targets
            .into_iter()
            .map(|peer| {
                (
                    peer,
                    PeerChatControlKind::GroupConfigUpdate {
                        config: Box::new(cfg.clone()),
                        welcome_bytes: None,
                        commit_bytes: commit_bytes.clone(),
                    },
                )
            })
            .collect();
        self.send_peer_controls_parallel(deliveries, allow_mb, cfg.primary_node.as_ref())
            .await;
    }

    pub async fn update_group_meta(
        &mut self,
        group_id: &GroupId,
        name: String,
    ) -> Result<GroupConfig, DaemonError> {
        let pid = self
            .profiles
            .active_session()
            .ok_or(DaemonError::ProfileLocked)?
            .profile_id;
        let prev = self
            .profiles
            .storage()
            .load_latest_group_config(pid, group_id)
            .await?
            .ok_or_else(|| DaemonError::InvalidState("group config not found".into()))?;
        let mut next_draft = prev.clone();
        next_draft.name = name;
        next_draft.updated_at = unix_now();
        let next = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            sign_group_config_update(&prev, next_draft, &s.identity)?
        };
        self.profiles
            .storage()
            .save_group_config(pid, &next)
            .await?;
        self.broadcast_group_config_update(&next, None, &[]).await;
        let _ = self.events_tx.send(DaemonEvent::GroupUpdated {
            group_id: *group_id,
            version: next.version,
            chat_level: next.chat_level,
        });
        Ok(next)
    }

    pub async fn set_group_member_perms(
        &mut self,
        group_id: &GroupId,
        member: &RuneId,
        permissions: GroupPermissions,
    ) -> Result<GroupConfig, DaemonError> {
        let pid = self
            .profiles
            .active_session()
            .ok_or(DaemonError::ProfileLocked)?
            .profile_id;
        let prev = self
            .profiles
            .storage()
            .load_latest_group_config(pid, group_id)
            .await?
            .ok_or_else(|| DaemonError::InvalidState("group config not found".into()))?;
        if !prev.is_member(member) {
            return Err(DaemonError::InvalidState("target is not a group member".into()));
        }
        let mut next_draft = prev.clone();
        next_draft.members.insert(*member, permissions);
        next_draft.updated_at = unix_now();
        let next = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            sign_group_config_update(&prev, next_draft, &s.identity)?
        };
        self.profiles
            .storage()
            .save_group_config(pid, &next)
            .await?;
        self.broadcast_group_config_update(&next, None, &[]).await;
        let _ = self.events_tx.send(DaemonEvent::GroupUpdated {
            group_id: *group_id,
            version: next.version,
            chat_level: next.chat_level,
        });
        Ok(next)
    }

    pub async fn invite_group_member(
        &mut self,
        group_id: &GroupId,
        member: &RuneId,
    ) -> Result<GroupConfig, DaemonError> {
        let pid = self
            .profiles
            .active_session()
            .ok_or(DaemonError::ProfileLocked)?
            .profile_id;
        let prev = self
            .profiles
            .storage()
            .load_latest_group_config(pid, group_id)
            .await?
            .ok_or_else(|| DaemonError::InvalidState("group config not found".into()))?;
        let mut next_draft = prev.clone();
        next_draft
            .members
            .insert(*member, GroupPermissions::empty());
        next_draft.updated_at = unix_now();
        let next = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            sign_group_config_update(&prev, next_draft, &s.identity)?
        };

        let kp = self
            .claim_member_key_package_for_group(member, prev.primary_node.as_ref())
            .await?;
        let bundle = {
            let mls = self.mls.as_ref().ok_or(DaemonError::ProfileLocked)?;
            let group = self
                .mls_group_dms
                .get_mut(group_id)
                .ok_or_else(|| DaemonError::InvalidState("group MLS state missing".into()))?;
            let b = mls.stage_add_members_checked(group, &[(kp, Some(*member))], true)?;
            mls.merge_pending_commit(group)?;
            b
        };
        self.profiles
            .storage()
            .save_group_config(pid, &next)
            .await?;
        self.persist_mls_state().await?;

        let allow_mb = next.chat_level == PrivacyLevel::Common;
        // Send Welcome to the new member!
        self.send_peer_control_or_mailbox(
            member,
            PeerChatControlKind::GroupConfigUpdate {
                config: Box::new(next.clone()),
                welcome_bytes: Some(bundle.welcome_bytes),
                commit_bytes: None,
            },
            allow_mb,
        )
        .await;
        // Send Commit + updated config to existing members!
        let my_id = self
            .profiles
            .active_session()
            .ok_or(DaemonError::ProfileLocked)?
            .identity
            .rune_id();
        for existing in prev.members.keys() {
            if *existing == my_id {
                continue;
            }
            self.send_peer_control_or_mailbox(
                existing,
                PeerChatControlKind::GroupConfigUpdate {
                    config: Box::new(next.clone()),
                    welcome_bytes: None,
                    commit_bytes: Some(bundle.commit_bytes.clone()),
                },
                allow_mb,
            )
            .await;
        }
        let _ = self.events_tx.send(DaemonEvent::GroupUpdated {
            group_id: *group_id,
            version: next.version,
            chat_level: next.chat_level,
        });
        Ok(next)
    }

    pub async fn kick_group_member(
        &mut self,
        group_id: &GroupId,
        member: &RuneId,
    ) -> Result<GroupConfig, DaemonError> {
        let pid = self
            .profiles
            .active_session()
            .ok_or(DaemonError::ProfileLocked)?
            .profile_id;
        let prev = self
            .profiles
            .storage()
            .load_latest_group_config(pid, group_id)
            .await?
            .ok_or_else(|| DaemonError::InvalidState("group config not found".into()))?;
        let mut next_draft = prev.clone();
        next_draft.members.remove(member);
        next_draft.updated_at = unix_now();
        let next = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            sign_group_config_update(&prev, next_draft, &s.identity)?
        };

        let commit_opt = {
            let mls = self.mls.as_ref().ok_or(DaemonError::ProfileLocked)?;
            let group = self
                .mls_group_dms
                .get_mut(group_id)
                .ok_or_else(|| DaemonError::InvalidState("group MLS state missing".into()))?;
            if mls.has_member_rune_id(group, member) {
                Some(mls.remove_member_by_rune_id(group, member)?)
            } else {
                None
            }
        };
        self.profiles
            .storage()
            .save_group_config(pid, &next)
            .await?;
        self.persist_mls_state().await?;

        self.broadcast_group_config_update(&next, commit_opt, &[*member])
            .await;
        let _ = self.events_tx.send(DaemonEvent::GroupUpdated {
            group_id: *group_id,
            version: next.version,
            chat_level: next.chat_level,
        });
        Ok(next)
    }

    pub async fn leave_group(&mut self, group_id: &GroupId) -> Result<(), DaemonError> {
        let (pid, my_id) = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            (s.profile_id, s.identity.rune_id())
        };
        let prev = self
            .profiles
            .storage()
            .load_latest_group_config(pid, group_id)
            .await?
            .ok_or_else(|| DaemonError::InvalidState("group config not found".into()))?;
        let mut next_draft = prev.clone();
        next_draft.members.remove(&my_id);
        next_draft.updated_at = unix_now();
        let next = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            sign_group_config_update(&prev, next_draft, &s.identity)?
        };
        self.broadcast_group_config_update(&next, None, &[]).await;
        self.mls_group_dms.remove(group_id);
        let now = unix_now();
        {
            let s = self
                .profiles
                .active_session_mut()
                .ok_or(DaemonError::ProfileLocked)?;
            let prev_joined = s
                .social_graph
                .groups
                .remove(group_id)
                .map(|g| g.joined_at)
                .unwrap_or(0);
            let ts = now.max(prev_joined);
            s.social_graph
                .deleted_groups
                .entry(*group_id)
                .and_modify(|t| *t = (*t).max(ts))
                .or_insert(ts);
        }
        self.profiles.save_active_social_graph(now).await?;
        let _ = self.events_tx.send(DaemonEvent::GroupUpdated {
            group_id: *group_id,
            version: next.version,
            chat_level: next.chat_level,
        });
        Ok(())
    }

    pub async fn downgrade_group_privacy(
        &mut self,
        group_id: &GroupId,
        new_level: PrivacyLevel,
    ) -> Result<GroupConfig, DaemonError> {
        let pid = self
            .profiles
            .active_session()
            .ok_or(DaemonError::ProfileLocked)?
            .profile_id;
        let prev = self
            .profiles
            .storage()
            .load_latest_group_config(pid, group_id)
            .await?
            .ok_or_else(|| DaemonError::InvalidState("group config not found".into()))?;
        if prev.chat_level == PrivacyLevel::Secret && new_level < PrivacyLevel::Secret {
            let secret_locked = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?
                .secret_key
                .is_none();
            if secret_locked {
                return Err(DaemonError::SecretLayerLocked);
            }
        }
        let mut next_draft = prev.clone();
        next_draft.chat_level = new_level;
        next_draft.updated_at = unix_now();
        let next = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            sign_group_config_update(&prev, next_draft, &s.identity)?
        };
        self.profiles
            .storage()
            .save_group_config(pid, &next)
            .await?;
        {
            let s = self
                .profiles
                .active_session_mut()
                .ok_or(DaemonError::ProfileLocked)?;
            if let Some(rec) = s.social_graph.groups.get_mut(group_id) {
                rec.chat_level = new_level;
            }
        }
        self.profiles.save_active_social_graph(unix_now()).await?;
        self.broadcast_group_config_update(&next, None, &[]).await;
        let _ = self.events_tx.send(DaemonEvent::GroupUpdated {
            group_id: *group_id,
            version: next.version,
            chat_level: next.chat_level,
        });
        Ok(next)
    }

    pub async fn send_group_message(
        &mut self,
        group_id: &GroupId,
        body: impl Into<String>,
        ttl_secs: Option<u64>,
    ) -> Result<MessageId, DaemonError> {
        let body = body.into();
        let now = unix_now();
        let expires_at = ttl_secs.map(|s| now.saturating_add(s as i64));
        let msg_id = MessageId::new();

        let (pid, my_id) = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            (s.profile_id, s.identity.rune_id())
        };
        let cfg = self
            .profiles
            .storage()
            .load_latest_group_config(pid, group_id)
            .await?
            .ok_or_else(|| DaemonError::InvalidState("group config not found".into()))?;
        if !cfg.is_member(&my_id) {
            return Err(DaemonError::InvalidState("not a member of group".into()));
        }

        let payload = ChatPayload::MessageNew {
            msg_id,
            channel_id: DEFAULT_GROUP_CHANNEL_ID,
            privacy_level: cfg.chat_level,
            reply_to: None,
            body: ContentPayload::inline_text(body.clone()),
            attachments: vec![],
            mentions: vec![],
            voice_meta: None,
            forwarded_from: None,
            link_preview: None,
            expires_at,
            created_at: now,
        };

        let scope_id = format!("group:{}", group_id.0);
        // Record locally first (verifies SecretLayerKey is unlocked if group is Secret!).
        self.profiles
            .record_local_message_with_ttl(
                &scope_id,
                DEFAULT_GROUP_CHANNEL_ID,
                msg_id,
                cfg.chat_level,
                cfg.chat_level,
                my_id,
                &body,
                None,
                now,
                expires_at,
            )
            .await?;

        let (ct, epoch) = {
            let mls = self.mls.as_ref().ok_or(DaemonError::ProfileLocked)?;
            let group = self
                .mls_group_dms
                .get_mut(group_id)
                .ok_or_else(|| DaemonError::InvalidState("group MLS state missing".into()))?;
            let ct = mls.encrypt_payload(group, &payload)?;
            (ct, group.epoch().as_u64())
        };
        self.persist_mls_state().await?;

        let allow_mb = cfg.chat_level == PrivacyLevel::Common;
        let deliveries: Vec<(RuneId, PeerChatControlKind)> = cfg
            .members
            .keys()
            .copied()
            .filter(|peer| *peer != my_id)
            .map(|peer| {
                (
                    peer,
                    PeerChatControlKind::GroupEnvelope {
                        group_id: *group_id,
                        msg_id,
                        mls_epoch: epoch,
                        ciphertext: ct.clone(),
                        expires_at,
                    },
                )
            })
            .collect();
        self.send_peer_controls_parallel(deliveries, allow_mb, cfg.primary_node.as_ref())
            .await;
        Ok(msg_id)
    }

}
