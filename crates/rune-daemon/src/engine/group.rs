use super::*;

impl DaemonEngine {
    // -------------------------------------------------------------------------
    // Groups (Group DM: Owner full access + delegated member perms in 1 click)
    // -------------------------------------------------------------------------

    /// Monotonically merges a verified remote `UserProfileCard` for our own account with local
    /// device certificates and revocations, re-signing with `s.identity` whenever the merged device
    /// list differs from `remote_card` so locally persisted cards ALWAYS carry valid signatures.
    pub(super) async fn merge_and_save_own_profile_card(
        &mut self,
        remote_card: UserProfileCard,
        publish_if_missing_self: bool,
    ) {
        let Some((pid, my_id, my_cert, id_bytes, nodes)) = self.profiles.active_session().map(|s| {
            let mut cands: Vec<NodeEndpoint> = s
                .social_graph
                .known_nodes
                .iter()
                .filter(|n| n.api_url.is_some() && !is_loopback_node(n))
                .cloned()
                .collect();
            if cands.is_empty() {
                cands = s
                    .social_graph
                    .known_nodes
                    .iter()
                    .filter(|n| n.api_url.is_some())
                    .cloned()
                    .collect();
            }
            (
                s.profile_id,
                s.identity.rune_id(),
                s.device_cert.clone(),
                Zeroizing::new(s.identity.to_secret_bytes()),
                cands,
            )
        }) else {
            return;
        };
        if remote_card.rune_id != my_id
            || rune_core::identity::verify_user_profile_card(&remote_card).is_err()
        {
            return;
        }
        let local_card = self
            .profiles
            .storage()
            .load_user_profile(pid, &my_id)
            .await
            .ok()
            .flatten();

        let mut merged_revoked = local_card
            .as_ref()
            .map(|c| c.revoked_devices.clone())
            .unwrap_or_default();
        for rev in &remote_card.revoked_devices {
            if !merged_revoked
                .iter()
                .any(|r| r.device_pubkey == rev.device_pubkey)
            {
                merged_revoked.push(rev.clone());
            }
        }
        let revoked_set: std::collections::HashSet<_> =
            merged_revoked.iter().map(|r| r.device_pubkey).collect();

        let mut merged_devices = Vec::new();
        for dev in remote_card
            .devices
            .iter()
            .chain(local_card.iter().flat_map(|c| c.devices.iter()))
            .chain(std::iter::once(&my_cert))
        {
            if !revoked_set.contains(&dev.device_pubkey)
                && !merged_devices
                    .iter()
                    .any(|d: &rune_proto::DeviceCertificate| d.device_pubkey == dev.device_pubkey)
            {
                merged_devices.push(dev.clone());
            }
        }

        let remote_has_all_devices = merged_devices.iter().all(|d| {
            remote_card
                .devices
                .iter()
                .any(|rd| rd.device_pubkey == d.device_pubkey)
        }) && merged_revoked.len() == remote_card.revoked_devices.len();
        let remote_missing_self = !remote_card
            .devices
            .iter()
            .any(|d| d.device_pubkey == my_cert.device_pubkey);
        let local_ver = local_card.as_ref().map(|c| c.version).unwrap_or(0);
        let local_ts = local_card.as_ref().map(|c| c.updated_at).unwrap_or(0);

        let final_card = if remote_has_all_devices
            && remote_card.version >= local_ver
            && remote_card.updated_at >= local_ts
        {
            remote_card
        } else {
            let base = match local_card.as_ref() {
                Some(loc) if loc.updated_at > remote_card.updated_at => loc,
                _ => &remote_card,
            };
            let next_ver = local_ver.max(remote_card.version).saturating_add(1);
            let now = unix_now().max(local_ts).max(remote_card.updated_at);
            let id_kp = IdentityKeyPair::from_secret_bytes(*id_bytes);
            match sign_user_profile_card(
                &id_kp,
                next_ver,
                base.display_name.clone(),
                base.bio.clone(),
                base.avatar_ref.clone(),
                merged_devices,
                merged_revoked,
                now,
            ) {
                Ok(signed) => signed,
                Err(_) => return,
            }
        };

        let _ = self
            .profiles
            .storage()
            .save_user_profile(pid, &final_card)
            .await;
        self.cache_peer_profile_keys(&final_card);

        if publish_if_missing_self && remote_missing_self && !nodes.is_empty() {
            let client = self.node_client.clone();
            let card_c = final_card.clone();
            let futs = nodes.into_iter().take(3).map(|node| {
                let c = client.clone();
                let cc = card_c.clone();
                async move {
                    let _ = tokio::time::timeout(
                        Duration::from_millis(1500),
                        c.put_user_profile(&node, &cc, None),
                    )
                    .await;
                }
            });
            let _ = futures_util::future::join_all(futs).await;
        }
    }

    /// Refreshes our own signed `UserProfileCard` from reachable nodes and merges any newly linked
    /// sibling devices (preserving our local `device_cert` and monotonic `revoked_devices`), so
    /// Device A always discovers Device B's X25519 key & DeviceId for multi-device group sync.
    pub(super) async fn sync_own_profile_card_from_nodes(
        &mut self,
    ) -> Vec<(rune_proto::DeviceId, rune_proto::X25519PublicKeyBytes)> {
        let Some((pid, my_id, my_dev_id, id_bytes, nodes)) = self.profiles.active_session().map(|s| {
            let mut cands: Vec<NodeEndpoint> = s
                .social_graph
                .known_nodes
                .iter()
                .filter(|n| n.api_url.is_some() && !is_loopback_node(n))
                .cloned()
                .collect();
            if cands.is_empty() {
                cands = s
                    .social_graph
                    .known_nodes
                    .iter()
                    .filter(|n| n.api_url.is_some())
                    .cloned()
                    .collect();
            }
            (
                s.profile_id,
                s.identity.rune_id(),
                s.device.device_id(),
                Zeroizing::new(s.identity.to_secret_bytes()),
                cands,
            )
        }) else {
            return Vec::new();
        };

        let now = unix_now();
        let should_fetch = self
            .profile_fetch_ts
            .get(&my_id)
            .copied()
            .is_none_or(|ts| now.saturating_sub(ts) >= 15);
        if should_fetch && !nodes.is_empty() {
            self.profile_fetch_ts.insert(my_id, now);
            let client = self.node_client.clone();
            let id_raw = *id_bytes;
            let futs = nodes.into_iter().take(3).map(|node| {
                let c = client.clone();
                let id = IdentityKeyPair::from_secret_bytes(id_raw);
                async move {
                    tokio::time::timeout(
                        Duration::from_millis(1500),
                        c.get_user_profile(&node, &my_id, Some(&id), None),
                    )
                    .await
                }
            });
            let mut best_remote: Option<UserProfileCard> = None;
            for outcome in futures_util::future::join_all(futs).await {
                if let Ok(Ok(Some(card))) = outcome
                    && card.rune_id == my_id
                    && rune_core::identity::verify_user_profile_card(&card).is_ok()
                {
                    let is_newer = best_remote.as_ref().is_none_or(|cur| {
                        card.updated_at > cur.updated_at
                            || card.devices.len() > cur.devices.len()
                    });
                    if is_newer {
                        best_remote = Some(card);
                    }
                }
            }
            if let Some(remote_card) = best_remote {
                self.merge_and_save_own_profile_card(remote_card, true).await;
            }
        }

        let Ok(Some(card)) = self.profiles.storage().load_user_profile(pid, &my_id).await else {
            return Vec::new();
        };
        let revoked: std::collections::HashSet<_> = card
            .revoked_devices
            .iter()
            .map(|r| r.device_pubkey)
            .collect();
        let mut out = Vec::new();
        for dev in card.devices {
            if dev.device_pubkey != my_dev_id
                && !revoked.contains(&dev.device_pubkey)
                && !out.iter().any(|(d, _)| *d == dev.device_pubkey)
            {
                out.push((dev.device_pubkey, dev.device_x25519_pubkey));
            }
        }
        out
    }

    /// Best-effort parallel claim of fresh single-use MLS `KeyPackage`s for our own sibling devices
    /// so newly created groups immediately include all linked devices in the same MLS epoch!
    pub(super) async fn claim_own_sibling_key_packages(
        &mut self,
        sibling_devices: &[rune_proto::DeviceId],
        group_node: Option<&NodeEndpoint>,
    ) -> Vec<(Vec<u8>, Option<RuneId>)> {
        if sibling_devices.is_empty() {
            return Vec::new();
        }
        let Some((my_id, id_bytes, nodes)) = self.profiles.active_session().map(|s| {
            let mut cands = Vec::new();
            if let Some(n) = group_node
                && n.api_url.is_some()
            {
                cands.push(n.clone());
            }
            for n in &s.social_graph.known_nodes {
                if n.api_url.is_some() && !cands.iter().any(|x| x.node_id == n.node_id) {
                    cands.push(n.clone());
                }
            }
            (
                s.identity.rune_id(),
                Zeroizing::new(s.identity.to_secret_bytes()),
                cands,
            )
        }) else {
            return Vec::new();
        };
        if nodes.is_empty() {
            return Vec::new();
        }

        let client = self.node_client.clone();
        let id_raw = *id_bytes;
        let futs = sibling_devices.iter().copied().map(|dev_id| {
            let c = client.clone();
            let cands = nodes.clone();
            async move {
                let mut in_flight: futures_util::stream::FuturesUnordered<_> = cands
                    .into_iter()
                    .take(3)
                    .map(|node| {
                        let c2 = c.clone();
                        let id = IdentityKeyPair::from_secret_bytes(id_raw);
                        async move {
                            tokio::time::timeout(
                                Duration::from_millis(1500),
                                c2.claim_key_package_for_device(
                                    &node,
                                    &id,
                                    &my_id,
                                    Some(&dev_id),
                                    None,
                                ),
                            )
                            .await
                        }
                    })
                    .collect();
                while let Some(res) = in_flight.next().await {
                    if let Ok(Ok(kp)) = res {
                        // Verify the claimed KeyPackage truly belongs to `dev_id` (protects against
                        // older nodes that ignore `?device_id=...` and return another device's KP!).
                        if rune_core::mls::validate_key_package_bytes(&kp, Some(&my_id), true)
                            .is_ok_and(|ident| ident.device_id == dev_id)
                        {
                            return Some((kp, Some(my_id)));
                        }
                    }
                }
                None
            }
        });

        futures_util::future::join_all(futs)
            .await
            .into_iter()
            .flatten()
            .collect()
    }

    /// Sends a control packet to our own sibling devices (`peer == my_id`) via relay + durable
    /// Mailbox whenever our `UserProfileCard` lists at least one other active device.
    pub(super) async fn send_self_device_control(
        &mut self,
        control: PeerChatControlKind,
        preferred_node: Option<&NodeEndpoint>,
    ) {
        let Some(my_id) = self.profiles.active_session().map(|s| s.identity.rune_id()) else {
            return;
        };
        let mut other_keys = self.resolve_other_own_x25519_keys().await;
        if other_keys.is_empty() {
            let siblings = self.sync_own_profile_card_from_nodes().await;
            other_keys = siblings.into_iter().map(|(_, x)| x).collect();
        }
        if other_keys.is_empty() {
            return;
        }
        self.send_peer_controls_parallel(vec![(my_id, control)], true, preferred_node)
            .await;
    }

    /// Requests an active sibling device of our account to add this device to `group_id`'s MLS
    /// tree and send back the latest `GroupConfig` + `Welcome` (rate-limited per group).
    pub(super) async fn request_group_device_join(
        &mut self,
        group_id: &GroupId,
        preferred_node: Option<&NodeEndpoint>,
        force: bool,
    ) {
        let now = unix_now();
        if !force
            && self
                .group_device_join_req_ts
                .get(group_id)
                .copied()
                .is_some_and(|ts| now.saturating_sub(ts) < 20)
        {
            return;
        }
        let Some(my_dev_id) = self
            .profiles
            .active_session()
            .map(|s| s.device.device_id())
        else {
            return;
        };
        let mut other_keys = self.resolve_other_own_x25519_keys().await;
        if other_keys.is_empty() {
            let siblings = self.sync_own_profile_card_from_nodes().await;
            other_keys = siblings.into_iter().map(|(_, x)| x).collect();
        }
        if other_keys.is_empty() {
            return;
        }
        let Ok(kp) = self
            .mls
            .as_ref()
            .ok_or(DaemonError::ProfileLocked)
            .and_then(|mls| mls.generate_key_package().map_err(Into::into))
        else {
            return;
        };
        // Persist the generated KeyPackage's private init key immediately so a restart before the
        // sibling device replies with `Welcome` never loses the ability to join!
        let _ = self.persist_mls_state().await;
        self.group_device_join_req_ts.insert(*group_id, now);
        self.send_self_device_control(
            PeerChatControlKind::GroupDeviceJoinRequest {
                group_id: *group_id,
                device_id: my_dev_id,
                key_package_bytes: kp,
            },
            preferred_node,
        )
        .await;
    }

    /// Scans all groups recorded in `SocialGraph.groups` and automatically requests multi-device
    /// MLS + `GroupConfig` onboarding from sibling devices for any group missing local config or
    /// MLS state (self-heals already-desynced groups across linked devices!).
    pub async fn reconcile_missing_group_sync(&mut self) {
        let Some((pid, groups)) = self.profiles.active_session().map(|s| {
            (
                s.profile_id,
                s.social_graph
                    .groups
                    .values()
                    .map(|g| (g.group_id, g.primary_node.clone()))
                    .collect::<Vec<_>>(),
            )
        }) else {
            return;
        };
        for (gid, primary_node) in groups {
            let has_cfg = self
                .profiles
                .storage()
                .load_latest_group_config(pid, &gid)
                .await
                .ok()
                .flatten()
                .is_some();
            let has_mls = self.mls_group_dms.contains_key(&gid);
            if !has_cfg || !has_mls {
                self.request_group_device_join(&gid, primary_node.as_ref(), false)
                    .await;
            }
        }
    }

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

    /// Creates a Group DM in 1 click with `Common`, `Shadow`, or `Secret` privacy,
    /// immediately onboarding both invited peers AND any linked sibling devices of our account!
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

        // Discover sibling devices of our account and best-effort claim their KeyPackages so they
        // join in the exact same initial MLS epoch (with zero extra commit roundtrip!).
        let own_siblings = self.sync_own_profile_card_from_nodes().await;
        let sibling_dev_ids: Vec<_> = own_siblings.iter().map(|(d, _)| *d).collect();
        let sibling_kps = self
            .claim_own_sibling_key_packages(&sibling_dev_ids, primary_node.as_ref())
            .await;
        let added_siblings_to_mls = !sibling_kps.is_empty();

        let mut all_kps = if !peer_list.is_empty() {
            self.claim_member_key_packages_parallel(&peer_list, primary_node.as_ref())
                .await?
        } else {
            Vec::new()
        };
        all_kps.extend(sibling_kps);

        let mut welcome_bytes_opt: Option<Vec<u8>> = None;
        if !all_kps.is_empty() {
            let mls = self.mls.as_ref().ok_or(DaemonError::ProfileLocked)?;
            let bundle = mls.stage_add_members_checked(&mut group, &all_kps, true)?;
            mls.merge_pending_commit(&mut group)?;
            welcome_bytes_opt = Some(bundle.welcome_bytes);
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
            let join_ts = s
                .social_graph
                .deleted_groups
                .get(&cfg.group_id)
                .map(|&dt| now.max(dt.saturating_add(1)))
                .unwrap_or(now);
            s.social_graph.groups.insert(
                cfg.group_id,
                GroupMembershipRecord {
                    group_id: cfg.group_id,
                    primary_node: primary_node.clone(),
                    chat_level,
                    local_alias: None,
                    pinned: false,
                    sort_order: 0,
                    joined_at: join_ts,
                },
            );
        }
        self.profiles.save_active_social_graph(now).await?;
        self.persist_mls_state().await?;

        let allow_mb = chat_level == PrivacyLevel::Common;
        let mut deliveries: Vec<(RuneId, PeerChatControlKind)> = peer_list
            .into_iter()
            .map(|peer| {
                (
                    peer,
                    PeerChatControlKind::GroupConfigUpdate {
                        config: Box::new(cfg.clone()),
                        welcome_bytes: welcome_bytes_opt.clone(),
                        commit_bytes: None,
                    },
                )
            })
            .collect();
        // Multi-device self-sync: deliver `GroupConfig` (+ `Welcome` if sibling KPs were claimed)
        // to our own linked devices immediately!
        if !own_siblings.is_empty() {
            deliveries.push((
                my_id,
                PeerChatControlKind::GroupConfigUpdate {
                    config: Box::new(cfg.clone()),
                    welcome_bytes: if added_siblings_to_mls {
                        welcome_bytes_opt
                    } else {
                        None
                    },
                    commit_bytes: None,
                },
            ));
        }
        self.send_peer_controls_parallel(deliveries, allow_mb, cfg.primary_node.as_ref())
            .await;

        if self.push_driver_active {
            self.sync_queue
                .push(crate::node_ws::NodePushAction::SyncVault)
                .await;
        }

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
        let mut deliveries: Vec<(RuneId, PeerChatControlKind)> = targets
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
        // Propagate group config updates (renames, perms, kicks, leaves, privacy downgrades)
        // to our own sibling devices too so multi-device views never drift!
        let mut other_own = self.resolve_other_own_x25519_keys().await;
        if other_own.is_empty() {
            let siblings = self.sync_own_profile_card_from_nodes().await;
            other_own = siblings.into_iter().map(|(_, x)| x).collect();
        }
        if !other_own.is_empty() {
            deliveries.push((
                my_id,
                PeerChatControlKind::GroupConfigUpdate {
                    config: Box::new(cfg.clone()),
                    welcome_bytes: None,
                    commit_bytes,
                },
            ));
        }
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
        if prev.is_member(member) {
            return Ok(prev);
        }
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
        let mut deliveries: Vec<(RuneId, PeerChatControlKind)> = Vec::new();
        // Send Welcome to the new member!
        deliveries.push((
            *member,
            PeerChatControlKind::GroupConfigUpdate {
                config: Box::new(next.clone()),
                welcome_bytes: Some(bundle.welcome_bytes),
                commit_bytes: None,
            },
        ));
        // Send Commit + updated config to existing members in parallel!
        for existing in prev.members.keys() {
            if *existing == my_id {
                continue;
            }
            deliveries.push((
                *existing,
                PeerChatControlKind::GroupConfigUpdate {
                    config: Box::new(next.clone()),
                    welcome_bytes: None,
                    commit_bytes: Some(bundle.commit_bytes.clone()),
                },
            ));
        }
        // Also deliver Commit + updated config to our own sibling devices!
        let mut other_own = self.resolve_other_own_x25519_keys().await;
        if other_own.is_empty() {
            let siblings = self.sync_own_profile_card_from_nodes().await;
            other_own = siblings.into_iter().map(|(_, x)| x).collect();
        }
        if !other_own.is_empty() {
            deliveries.push((
                my_id,
                PeerChatControlKind::GroupConfigUpdate {
                    config: Box::new(next.clone()),
                    welcome_bytes: None,
                    commit_bytes: Some(bundle.commit_bytes),
                },
            ));
        }
        self.send_peer_controls_parallel(deliveries, allow_mb, next.primary_node.as_ref())
            .await;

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

    /// Leaves a Group DM cleanly for BOTH regular members and the group owner:
    /// - If the owner leaves while other members remain, ownership is deterministically handed
    ///   over to the highest-privileged remaining member (`GroupPermissions::OWNER_ALL`) before
    ///   signing and broadcasting the next `GroupConfig`.
    /// - If the owner is the last remaining member (or local `GroupConfig` is missing due to a
    ///   prior desync), the group is dissolved cleanly locally and tombstoned in `deleted_groups`.
    /// - Permanently deletes OpenMLS group state, persists MLS snapshot, notifies sibling devices,
    ///   and enqueues `ProfileVault` replication so linked devices remove the group immediately!
    pub async fn leave_group(&mut self, group_id: &GroupId) -> Result<(), DaemonError> {
        let now = unix_now();
        let (pid, my_id) = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            (s.profile_id, s.identity.rune_id())
        };
        let prev_opt = self
            .profiles
            .storage()
            .load_latest_group_config(pid, group_id)
            .await?;

        let mut next_version = 0u64;
        let mut next_level = PrivacyLevel::Common;

        if let Some(prev) = prev_opt {
            next_version = prev.version;
            next_level = prev.chat_level;
            if prev.is_member(&my_id) {
                let mut next_draft = prev.clone();
                next_draft.members.remove(&my_id);
                next_draft.updated_at = now;
                if !next_draft.members.is_empty() {
                    if prev.owner_pubkey == my_id {
                        // Deterministically transfer ownership to the most-privileged remaining member
                        // (falling back to lowest RuneId in the BTreeMap).
                        let successor = next_draft
                            .members
                            .iter()
                            .max_by(|(id_a, p_a), (id_b, p_b)| {
                                p_a.bits()
                                    .count_ones()
                                    .cmp(&p_b.bits().count_ones())
                                    .then_with(|| id_b.cmp(id_a))
                            })
                            .map(|(id, _)| *id);
                        if let Some(new_owner) = successor {
                            next_draft.owner_pubkey = new_owner;
                            next_draft
                                .members
                                .insert(new_owner, GroupPermissions::OWNER_ALL);
                        }
                    }
                    let next = {
                        let s = self
                            .profiles
                            .active_session()
                            .ok_or(DaemonError::ProfileLocked)?;
                        sign_group_config_update(&prev, next_draft, &s.identity)?
                    };
                    next_version = next.version;
                    next_level = next.chat_level;
                    self.profiles
                        .storage()
                        .save_group_config(pid, &next)
                        .await?;
                    self.broadcast_group_config_update(&next, None, &[]).await;
                }
            }
        }

        if let Some(mut grp) = self.mls_group_dms.remove(group_id)
            && let Some(mls) = self.mls.as_ref()
        {
            let _ = mls.delete_group(&mut grp);
        }
        self.group_device_join_req_ts.remove(group_id);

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
        self.persist_mls_state().await?;

        if self.push_driver_active {
            self.sync_queue
                .push(crate::node_ws::NodePushAction::SyncVault)
                .await;
        }

        let _ = self.events_tx.send(DaemonEvent::GroupUpdated {
            group_id: *group_id,
            version: next_version,
            chat_level: next_level,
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
        if self.push_driver_active {
            self.sync_queue
                .push(crate::node_ws::NodePushAction::SyncVault)
                .await;
        }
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

        // Ensure this device has joined the MLS tree BEFORE persisting a local message row,
        // otherwise a pending multi-device sync would leave an unsent ghost message in SQLite!
        if !self.mls_group_dms.contains_key(group_id) {
            self.request_group_device_join(group_id, cfg.primary_node.as_ref(), true)
                .await;
            return Err(DaemonError::InvalidState(
                "Группа ещё синхронизирует ключи шифрования с другим вашим устройством — откройте оба устройства онлайн на пару секунд".into(),
            ));
        }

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
        let mut deliveries: Vec<(RuneId, PeerChatControlKind)> = cfg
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

        // Multi-device own-message sync: also deliver an authenticated `GroupSelfMessageCopy`
        // to our sibling devices so outbound messages show up on all linked devices!
        let mut other_own = self.resolve_other_own_x25519_keys().await;
        if other_own.is_empty() {
            let siblings = self.sync_own_profile_card_from_nodes().await;
            other_own = siblings.into_iter().map(|(_, x)| x).collect();
        }
        if !other_own.is_empty() {
            deliveries.push((
                my_id,
                PeerChatControlKind::GroupSelfMessageCopy {
                    group_id: *group_id,
                    channel_id: DEFAULT_GROUP_CHANNEL_ID,
                    msg_id,
                    privacy_level: cfg.chat_level,
                    body,
                    expires_at,
                    created_at: now,
                },
            ));
        }

        self.send_peer_controls_parallel(deliveries, allow_mb, cfg.primary_node.as_ref())
            .await;
        Ok(msg_id)
    }

}
