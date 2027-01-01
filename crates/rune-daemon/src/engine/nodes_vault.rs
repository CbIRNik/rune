use super::*;

impl DaemonEngine {
    /// Registers a known public/private node in `SocialGraph` (used for `AutoPublicNode` heavy files & vaults).
    /// Validates endpoint URL against SSRF/metadata addresses and NEVER silently displaces an
    /// already-selected external primary node (index 0) unless explicitly promoted via `set_primary_node`.
    pub async fn add_known_node(&mut self, node: NodeEndpoint) -> Result<(), DaemonError> {
        validate_node_endpoint(&node)?;
        let now = unix_now();
        {
            let s = self
                .profiles
                .active_session_mut()
                .ok_or(DaemonError::ProfileLocked)?;
            let external = !is_loopback_node(&node);
            let nid = node.node_id;
            let add_ts = s
                .social_graph
                .deleted_known_nodes
                .get(&nid)
                .map(|&dt| now.max(dt.saturating_add(1)))
                .unwrap_or(now);
            s.social_graph
                .known_node_added_at
                .entry(nid)
                .and_modify(|t| *t = (*t).max(add_ts))
                .or_insert(add_ts);
            let first_is_external = s
                .social_graph
                .known_nodes
                .first()
                .is_some_and(|first| !is_loopback_node(first));
            if let Some(pos) = s
                .social_graph
                .known_nodes
                .iter()
                .position(|n| n.node_id == nid)
            {
                s.social_graph.known_nodes[pos] = node;
                if external && pos > 0 && !first_is_external {
                    let ep = s.social_graph.known_nodes.remove(pos);
                    s.social_graph.known_nodes.insert(0, ep);
                }
            } else if external && !first_is_external {
                // Only auto-promote ahead of embedded loopback; NEVER hijack an existing external primary node!
                s.social_graph.known_nodes.insert(0, node);
            } else {
                s.social_graph.known_nodes.push(node);
            }
        }
        self.profiles.save_active_social_graph(now).await?;
        self.sync_node_ws_subscriptions();
        Ok(())
    }

    pub async fn set_primary_node(&mut self, node_id: rune_proto::NodeId) -> Result<(), DaemonError> {
        {
            let s = self
                .profiles
                .active_session_mut()
                .ok_or(DaemonError::ProfileLocked)?;
            let pos = s
                .social_graph
                .known_nodes
                .iter()
                .position(|n| n.node_id == node_id)
                .ok_or_else(|| DaemonError::InvalidState("node not found in known_nodes".into()))?;
            let ep = s.social_graph.known_nodes.remove(pos);
            s.social_graph.known_nodes.insert(0, ep);
        }
        self.profiles.save_active_social_graph(unix_now()).await
    }

    pub async fn remove_known_node(&mut self, node_id: rune_proto::NodeId) -> Result<(), DaemonError> {
        let now = unix_now();
        {
            let s = self
                .profiles
                .active_session_mut()
                .ok_or(DaemonError::ProfileLocked)?;
            let prev_added = s
                .social_graph
                .known_node_added_at
                .get(&node_id)
                .copied()
                .unwrap_or(0);
            let del_ts = now.max(prev_added);
            s.social_graph
                .deleted_known_nodes
                .entry(node_id)
                .and_modify(|t| *t = (*t).max(del_ts))
                .or_insert(del_ts);
            s.social_graph.known_nodes.retain(|n| n.node_id != node_id);
            s.social_graph
                .vault_config
                .manual_nodes
                .retain(|n| n.node_id != node_id);
            for g in s.social_graph.guilds.values_mut() {
                g.backup_nodes.retain(|n| n.node_id != node_id);
            }
        }
        self.profiles.save_active_social_graph(now).await?;
        self.sync_node_ws_subscriptions();
        Ok(())
    }

    pub async fn check_node_info(
        &self,
        node: &NodeEndpoint,
    ) -> Result<(crate::node_client::RemoteNodeInfo, u32), DaemonError> {
        let start = std::time::Instant::now();
        let info = self.node_client.get_info(node).await?;
        let ping_ms = start.elapsed().as_millis().min(u32::MAX as u128) as u32;
        Ok((info, ping_ms))
    }

    /// Connects a node from `rune://node/...`, `https://.../join/node/...`, `http(s)://host:port`,
    /// or `host:port`, immediately probes `/v1/info`, and persists the node in `known_nodes`.
    pub async fn connect_node_address(
        &mut self,
        address: &str,
    ) -> Result<(NodeEndpoint, crate::node_client::RemoteNodeInfo, u32), DaemonError> {
        let trimmed = address.trim();
        if trimmed.is_empty() {
            return Err(DaemonError::InvalidState("empty node address".into()));
        }

        // Convert web invite links (`http(s)://.../join/node/<payload>`) into `rune://node/<payload>`.
        let normalized_rune = if let Some(idx) = trimmed.find("/join/node/") {
            format!("rune://node/{}", &trimmed[idx + "/join/node/".len()..])
        } else {
            trimmed.to_string()
        };

        if normalized_rune.starts_with("rune://") {
            let parsed = RuneLink::decode(&normalized_rune)?;
            let RuneLink::Node(n) = parsed else {
                return Err(DaemonError::InvalidState("expected rune://node/... link".into()));
            };
            let endpoint = n.endpoint;
            self.add_known_node(endpoint.clone()).await?;
            let (info, ping_ms) = self.check_node_info(&endpoint).await?;
            return Ok((endpoint, info, ping_ms));
        }

        // Plain HTTP(S) URL or IP:port
        let base_url = if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
            trimmed.trim_end_matches('/').to_string()
        } else if trimmed.contains(':') {
            format!("http://{}", trimmed.trim_end_matches('/'))
        } else {
            format!("http://{}:8445", trimmed.trim_end_matches('/'))
        };

        let start = std::time::Instant::now();
        let info = self.node_client.get_info_by_url(&base_url).await?;
        let ping_ms = start.elapsed().as_millis().min(u32::MAX as u128) as u32;
        let node_id = info.node_id.ok_or_else(|| {
            DaemonError::Network("node /v1/info did not return node_id".into())
        })?;
        let endpoint = NodeEndpoint {
            node_id,
            relay_url: None,
            api_url: Some(base_url),
            direct_addrs: vec![],
        };
        self.add_known_node(endpoint.clone()).await?;
        Ok((endpoint, info, ping_ms))
    }

    /// Encrypts a file blob (`XChaCha20-Poly1305`) and uploads it to a storage node (checking
    /// `max_stored_blob_bytes`) or hosts it strictly P2P on `DaemonP2p` when `p2p_only == true`.
    pub async fn upload_file_blob(
        &mut self,
        node: Option<NodeEndpoint>,
        guild_id: Option<GuildId>,
        filename: String,
        mime_type: String,
        plaintext_bytes: &[u8],
        p2p_only: bool,
    ) -> Result<(ExternalBlobRef, u64), DaemonError> {
        let (my_id, my_device_id, target_node) = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            let chosen = node
                .or_else(|| {
                    s.social_graph
                        .known_nodes
                        .iter()
                        .find(|n| !is_loopback_node(n))
                        .cloned()
                })
                .or_else(|| s.social_graph.known_nodes.first().cloned());
            (s.identity.rune_id(), s.device.device_id(), chosen)
        };

        let (max_allowed, locations) = if p2p_only {
            (u64::MAX, vec![BlobLocation::Peer(my_device_id)])
        } else {
            let target = target_node.ok_or_else(|| {
                DaemonError::Network("no storage node connected for file upload".into())
            })?;
            let info = self.node_client.get_info(&target).await?;
            (
                info.max_stored_blob_bytes,
                vec![BlobLocation::StorageNode(target)],
            )
        };

        let (content_payload, blob_opt) = prepare_content_payload(
            plaintext_bytes,
            0, // Force ExternalRef for explicit file blob upload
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
        let size_bytes = plaintext_bytes.len() as u64;

        match &locations[0] {
            BlobLocation::StorageNode(n) => {
                let effective_guild = guild_id.unwrap_or(GuildId(my_id.0));
                let up_res = {
                    let s = self
                        .profiles
                        .active_session()
                        .ok_or(DaemonError::ProfileLocked)?;
                    self.node_client
                        .upload_blob(
                            n,
                            &s.identity,
                            &effective_guild,
                            &enc_blob.blob_id,
                            enc_blob.ciphertext,
                            None,
                        )
                        .await
                };
                self.handle_node_result(up_res).await?;
            }
            BlobLocation::Peer(_) => {
                let p2p = self
                    .p2p
                    .as_ref()
                    .ok_or_else(|| DaemonError::InvalidState("P2P endpoint not running".into()))?;
                p2p.host_p2p_blob(enc_blob.blob_id, enc_blob.ciphertext)
                    .await;
            }
        }

        Ok((*ext_ref, size_bytes))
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
    /// (`Manual`, `Auto`, or `AutoAndManual`), first pulling & merging any newer vault version
    /// pushed by another linked device of the same account! Returns the number of synced replicas.
    pub async fn sync_vault_according_to_config(&mut self) -> Result<usize, DaemonError> {
        let (vault_cfg, known_nodes, id_bytes, my_id, local_ver, pid) = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            (
                s.social_graph.vault_config.clone(),
                s.social_graph.known_nodes.clone(),
                s.identity.to_secret_bytes(),
                s.identity.rune_id(),
                s.social_graph.version,
                s.profile_id,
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
            let limit = (vault_cfg.auto_replica_count as usize).max(3);
            let client = self.node_client.clone();
            let cands: Vec<NodeEndpoint> = known_nodes
                .into_iter()
                .filter(|c| !targets.iter().any(|t| t.node_id == c.node_id))
                .collect();
            let info_futs = cands.into_iter().map(|cand| {
                let c = client.clone();
                async move {
                    let info = tokio::time::timeout(Duration::from_secs(3), c.get_info(&cand)).await;
                    (cand, info)
                }
            });
            let mut auto_added = 0usize;
            for (cand, res) in join_all(info_futs).await {
                if auto_added >= limit {
                    break;
                }
                if let Ok(Ok(info)) = res
                    && info.allow_public_vaults
                {
                    targets.push(cand);
                    auto_added += 1;
                }
            }
        }

        if targets.is_empty() {
            return Ok(0);
        }

        // 1. Bidirectional CRDT-style multi-node merge: pull vaults from ALL reachable targets
        //    and merge every unseen friend, routing hint, DM chat, group, guild, node, or newer
        //    profile metadata — even when two devices concurrently bumped the same version!
        let client = self.node_client.clone();
        let pull_futs = targets.iter().cloned().map(|target| {
            let c = client.clone();
            let id_copy = IdentityKeyPair::from_secret_bytes(id_bytes);
            async move {
                tokio::time::timeout(
                    Duration::from_secs(3),
                    c.get_vault(&target, &my_id, Some(&id_copy), None),
                )
                .await
            }
        });
        let mut remote_graphs: Vec<(u64, rune_proto::SocialGraph)> = Vec::new();
        for res in join_all(pull_futs).await {
            let Ok(node_res) = res else { continue };
            match self.handle_node_result(node_res).await {
                Ok(Some(blob)) => {
                    let dec = {
                        let Some(s) = self.profiles.active_session() else {
                            return Err(DaemonError::ProfileLocked);
                        };
                        decrypt_vault_blob(&s.vault_key, &blob)
                    };
                    if let Ok(remote_graph) = dec {
                        let rver = blob.version.max(remote_graph.version);
                        remote_graphs.push((rver, remote_graph));
                    }
                }
                Ok(None) => {}
                Err(DaemonError::AccountTombstoned) => return Err(DaemonError::AccountTombstoned),
                Err(_) => {}
            }
        }

        remote_graphs.sort_by_key(|(v, _)| *v);
        let mut merged_any = false;
        let mut highest_remote_ver = local_ver;
        let mut merged_display_name: Option<String> = None;
        let mut local_diverged_from_remote = remote_graphs.len() < targets.len();

        if !remote_graphs.is_empty() {
            let s = self
                .profiles
                .active_session_mut()
                .ok_or(DaemonError::ProfileLocked)?;
            let prev_name = s.social_graph.display_name.clone();
            for (rver, remote) in remote_graphs {
                if rver > highest_remote_ver {
                    highest_remote_ver = rver;
                }
                if remote != s.social_graph {
                    local_diverged_from_remote = true;
                }
                if merge_social_graphs_crdt(&mut s.social_graph, remote) {
                    merged_any = true;
                }
            }
            if s.social_graph.display_name != prev_name {
                s.display_name = s.social_graph.display_name.clone();
                merged_display_name = Some(s.display_name.clone());
            }
            if merged_any || local_diverged_from_remote || highest_remote_ver > local_ver {
                s.social_graph.version = s
                    .social_graph
                    .version
                    .max(highest_remote_ver)
                    .saturating_add(1);
            }
        }

        if merged_any || local_diverged_from_remote || highest_remote_ver > local_ver {
            if let Some(name) = merged_display_name {
                let _ = self
                    .profiles
                    .storage()
                    .update_profile_display_name(pid, &name)
                    .await;
            }
            // Purge OpenMLS group state for any group removed by a remote `deleted_groups` tombstone!
            let active_group_ids: std::collections::HashSet<GroupId> = self
                .profiles
                .active_session()
                .map(|s| s.social_graph.groups.keys().copied().collect())
                .unwrap_or_default();
            let stale_mls_gids: Vec<GroupId> = self
                .mls_group_dms
                .keys()
                .copied()
                .filter(|gid| !active_group_ids.contains(gid))
                .collect();
            if !stale_mls_gids.is_empty() {
                for gid in stale_mls_gids {
                    if let Some(mut grp) = self.mls_group_dms.remove(&gid)
                        && let Some(mls) = self.mls.as_ref()
                    {
                        let _ = mls.delete_group(&mut grp);
                    }
                    self.group_device_join_req_ts.remove(&gid);
                }
                let _ = self.persist_mls_state().await;
            }
            self.profiles.save_active_social_graph(unix_now()).await?;
            if merged_any {
                let new_ver = self
                    .profiles
                    .active_session()
                    .map(|s| s.social_graph.version)
                    .unwrap_or(highest_remote_ver);
                let _ = self.events_tx.send(DaemonEvent::VaultMerged { version: new_ver });
            }
        } else {
            // All target replicas already match our exact local graph version — still self-heal
            // any group missing local GroupConfig / MLS state on this device!
            self.reconcile_missing_group_sync().await;
            return Ok(targets.len());
        }

        // Self-heal any group merged from Vault that is missing local GroupConfig or MLS state!
        self.reconcile_missing_group_sync().await;

        // 2. Encrypt & replicate our latest `SocialGraph` across all targets in parallel.
        let blob = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            encrypt_vault_blob(&s.identity, &s.vault_key, &s.social_graph)?
        };
        let push_futs = targets.iter().cloned().map(|target| {
            let c = client.clone();
            let b = blob.clone();
            async move {
                tokio::time::timeout(Duration::from_secs(4), c.put_vault(&target, &b, None)).await
            }
        });

        let mut synced = 0usize;
        for res in join_all(push_futs).await {
            let Ok(node_res) = res else { continue };
            match self.handle_node_result(node_res).await {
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

}
