use super::*;

impl DaemonEngine {
    // -------------------------------------------------------------------------
    // Friends, Contact Runes, and Vault Sync
    // -------------------------------------------------------------------------

    pub fn generate_contact_rune(&self, mut routing_hints: Vec<NodeEndpoint>) -> Result<String, DaemonError> {
        let s = self
            .profiles
            .active_session()
            .ok_or(DaemonError::ProfileLocked)?;
        if routing_hints.is_empty() {
            for n in s
                .social_graph
                .known_nodes
                .iter()
                .filter(|n| !is_loopback_node(n))
                .take(4)
            {
                routing_hints.push(n.clone());
            }
        }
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
        let now = unix_now();
        let (pid, my_id, my_name, my_x25519, my_hints, friend_display, peer_nodes_to_probe) = {
            let s = self
                .profiles
                .active_session_mut()
                .ok_or(DaemonError::ProfileLocked)?;
            let my_id = s.identity.rune_id();
            if friend_id == my_id {
                return Err(DaemonError::InvalidState(
                    "cannot add your own rune as a friend".into(),
                ));
            }
            // Automatically merge friend's external routing hints into known_nodes unless explicitly removed.
            for hint in &u.routing_hints {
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
            let incoming_name = u
                .display_name
                .clone()
                .unwrap_or_else(|| friend_id.short_display("user"));
            let add_ts = s
                .social_graph
                .deleted_friends
                .get(&friend_id)
                .map(|&dt| now.max(dt.saturating_add(1)))
                .unwrap_or(now);
            s.social_graph
                .friends
                .entry(friend_id)
                .and_modify(|existing| {
                    existing.x25519_pubkey = Some(u.x25519_pubkey);
                    existing.added_at = existing.added_at.max(add_ts);
                    if !incoming_name.trim().is_empty() {
                        existing.display_name = incoming_name.clone();
                    }
                    for h in &u.routing_hints {
                        if !existing.routing_hints.iter().any(|n| n.node_id == h.node_id) {
                            existing.routing_hints.push(h.clone());
                        }
                    }
                })
                .or_insert_with(|| FriendRecord {
                    rune_id: friend_id,
                    x25519_pubkey: Some(u.x25519_pubkey),
                    display_name: incoming_name.clone(),
                    petname: None,
                    routing_hints: u.routing_hints.clone(),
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
            let probe_nodes = resolve_peer_mailbox_candidates(&s.social_graph, &friend_id, None);
            (
                s.profile_id,
                my_id,
                s.display_name.clone(),
                s.device.x25519_public(),
                my_hints,
                incoming_name,
                probe_nodes,
            )
        };
        self.profiles.save_active_social_graph(now).await?;
        if !self.hide_ip_relay_only
            && let Some(addr) = peer_p2p_addr
        {
            self.peer_addrs.insert(friend_id, addr);
        }

        // Prepare our signed UserProfileCard so the peer immediately receives our avatar, bio & privacy flag.
        let my_card = self.load_or_build_own_profile_card(pid, my_id, now).await;

        // 1. Send authenticated mutual FriendHello over P2P / RAM relay + replicated multi-node Mailbox
        //    so we immediately appear in the friend's contact list on any reachable node!
        self.send_peer_control_or_mailbox(
            &friend_id,
            PeerChatControlKind::FriendHello {
                display_name: my_name,
                x25519_pubkey: my_x25519,
                routing_hints: my_hints,
                profile_card: my_card.map(Box::new),
                request_reciprocal: true,
            },
            true,
        )
        .await;
        self.announce_my_endpoint_to_peer(&friend_id).await;

        // 2. Best-effort fetch of friend's latest signed profile card across reachable nodes.
        for node in peer_nodes_to_probe.into_iter().take(3) {
            if let Ok(Ok(Some(card))) = tokio::time::timeout(
                Duration::from_secs(2),
                self.fetch_user_profile(&node, &friend_id),
            )
            .await
            {
                let _ = self.events_tx.send(DaemonEvent::ProfileUpdated { card });
                break;
            }
        }

        let _ = self.events_tx.send(DaemonEvent::FriendAdded {
            rune_id: friend_id,
            display_name: friend_display,
        });
        Ok(friend_id)
    }

    pub(super) async fn load_or_build_own_profile_card(
        &self,
        pid: Uuid,
        my_id: RuneId,
        now: i64,
    ) -> Option<UserProfileCard> {
        if let Ok(Some(card)) = self.profiles.storage().load_user_profile(pid, &my_id).await {
            return Some(card);
        }
        let s = self.profiles.active_session()?;
        let card = sign_user_profile_card(
            &s.identity,
            1,
            s.display_name.clone(),
            s.social_graph.bio.clone(),
            s.social_graph.avatar_ref.clone(),
            vec![s.device_cert.clone()],
            vec![],
            now,
        )
        .ok()?;
        let _ = self.profiles.storage().save_user_profile(pid, &card).await;
        Some(card)
    }

    /// Prepares fresh single-use MLS `KeyPackage`s synchronously inside `Mutex<DaemonEngine>` and
    /// persists MLS state ONCE, returning a lock-free batch so `IpcState` can upload them in parallel
    /// WITHOUT holding `Mutex<DaemonEngine>` across network I/O!
    pub async fn prepare_replenish_key_packages(
        &mut self,
        now: i64,
    ) -> Option<PreparedKeyPackageReplenish> {
        const KP_REPLENISH_INTERVAL_SECS: i64 = 15 * 60;
        self.mls.as_ref()?;
        self.profiles.active_session()?;
        if self.last_kp_replenish_at != 0
            && now.saturating_sub(self.last_kp_replenish_at) < KP_REPLENISH_INTERVAL_SECS
        {
            return None;
        }
        let mut nodes = self.collect_known_and_guild_nodes();
        let has_loopback = nodes.iter().any(is_loopback_node);
        if !has_loopback && nodes.is_empty() {
            nodes.push(default_community_public_node());
        }
        nodes.retain(|n| n.api_url.is_some() && (has_loopback || !is_loopback_node(n)));
        let mls = self.mls.as_ref()?;
        let mut uploads = Vec::new();
        for node in nodes.into_iter().take(4) {
            if let Ok(kp_bytes) = mls.generate_key_package() {
                uploads.push((node, kp_bytes));
            }
        }
        if uploads.is_empty() {
            return None;
        }
        self.last_kp_replenish_at = now;
        let _ = self.persist_mls_state().await;
        let (identity_secret, device_pubkey) = {
            let s = self.profiles.active_session()?;
            (s.identity.to_secret_bytes(), s.device.device_id().0)
        };
        Some(PreparedKeyPackageReplenish {
            session_epoch: self.profiles.session_epoch(),
            session_epoch_handle: self.profiles.session_epoch_handle(),
            node_client: self.node_client.clone(),
            identity_secret,
            device_pubkey,
            uploads,
        })
    }

    /// Executes a prepared lock-free KeyPackage replenish batch completely outside `Mutex<DaemonEngine>`.
    /// Aborts remaining uploads immediately if the profile session locks/switches (`session_epoch` changes).
    pub async fn execute_replenish_key_packages(prep: PreparedKeyPackageReplenish) {
        let expected_epoch = prep.session_epoch;
        let epoch_handle = Arc::clone(&prep.session_epoch_handle);
        let futs = prep.uploads.iter().map(|(node, kp)| {
            let c = prep.node_client.clone();
            let n = node.clone();
            let bytes = kp.clone();
            let id = IdentityKeyPair::from_secret_bytes(prep.identity_secret);
            let dev_pk = prep.device_pubkey;
            let ep = Arc::clone(&epoch_handle);
            async move {
                if ep.load(std::sync::atomic::Ordering::Acquire) != expected_epoch {
                    return;
                }
                let _ = tokio::time::timeout(
                    Duration::from_secs(3),
                    c.upload_key_package(&n, &id, dev_pk, bytes, None),
                )
                .await;
            }
        });
        let _ = join_all(futs).await;
    }

    /// Periodically replenishes single-use MLS `KeyPackage`s (every 15 minutes) across connected
    /// remote nodes so users never exhaust their 8 initial KeyPackages during long sessions.
    /// Prepares KeyPackages under `&mut self` and dispatches network uploads outside the engine lock.
    pub async fn replenish_key_packages_if_needed(&mut self, now: i64) {
        if let Some(prep) = self.prepare_replenish_key_packages(now).await {
            if let Ok(rt) = tokio::runtime::Handle::try_current() {
                rt.spawn(async move {
                    Self::execute_replenish_key_packages(prep).await;
                });
            } else {
                Self::execute_replenish_key_packages(prep).await;
            }
        }
    }

    /// Evaluates profile & Secret layer inactivity timers, locking automatically when due.
    pub async fn check_auto_lock(&mut self, now: i64) -> AutoLockOutcome {
        let outcome = self.profiles.check_auto_lock(now);
        match outcome {
            AutoLockOutcome::ProfileLocked => {
                self.stop_session_subsystems().await;
                let _ = self.events_tx.send(DaemonEvent::ProfileLocked);
            }
            AutoLockOutcome::SecretLayerLocked => {
                // Immediately drop the cloned SecretLayerKey from the lock-free `LocalMessageReader`!
                self.refresh_local_reader().await;
                let _ = self.events_tx.send(DaemonEvent::SecretLayerLocked);
            }
            AutoLockOutcome::None => {}
        }
        outcome
    }

    pub(super) async fn announce_my_endpoint_to_peer(&mut self, peer: &RuneId) {
        if self.hide_ip_relay_only {
            // IP-protection active: NEVER publish local or public iroh socket addresses to peers.
            return;
        }
        let Some(addr_json) = self.p2p_addr().and_then(|a| serde_json::to_string(&a).ok()) else {
            return;
        };
        self.send_peer_control_or_mailbox(
            peer,
            PeerChatControlKind::PeerEndpointAnnounce {
                endpoint_addr_json: addr_json,
            },
            true,
        )
        .await;
    }

    /// Sends a signed `PeerWireRequest` over direct `iroh` QUIC when IP-hiding relay mode is
    /// disabled; otherwise routes strictly through a shared node's RAM-only E2EE ephemeral relay
    /// (NEVER written to SQLite/disk; never reveals peer IP addresses!).
    pub(super) async fn send_peer_wire_request_direct_or_relay(
        &mut self,
        peer: &RuneId,
        req: &PeerWireRequest,
        require_online_relay: bool,
        preferred_node: Option<&NodeEndpoint>,
    ) -> Result<P2pDeliveryPath, DaemonError> {
        if !self.hide_ip_relay_only
            && let (Some(p2p), Some(addr)) = (self.p2p.as_ref(), self.peer_addrs.get(peer).cloned())
            && matches!(
                tokio::time::timeout(
                    std::time::Duration::from_millis(600),
                    p2p.send_request(addr, req),
                )
                .await,
                Ok(Ok(PeerWireResponse::Ack))
            )
        {
            return Ok(P2pDeliveryPath::DirectAck);
        }

        let relay_candidates: Vec<NodeEndpoint> = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            let mut nodes = Vec::new();
            let mut push_unique = |ep: NodeEndpoint| {
                if ep.api_url.is_some() && !nodes.iter().any(|n: &NodeEndpoint| n.node_id == ep.node_id) {
                    nodes.push(ep);
                }
            };
            if let Some(pref) = preferred_node {
                push_unique(pref.clone());
            }
            if let Some(f) = s.social_graph.friends.get(peer) {
                for n in f.routing_hints.iter().filter(|n| !is_loopback_node(n)) {
                    push_unique(n.clone());
                }
            }
            for n in s
                .social_graph
                .known_nodes
                .iter()
                .filter(|n| !is_loopback_node(n))
            {
                push_unique(n.clone());
            }
            let has_loopback = s.social_graph.known_nodes.iter().any(is_loopback_node);
            if !has_loopback {
                push_unique(default_community_public_node());
            }
            if let Some(f) = s.social_graph.friends.get(peer) {
                for n in &f.routing_hints {
                    push_unique(n.clone());
                }
            }
            for n in &s.social_graph.known_nodes {
                push_unique(n.clone());
            }
            nodes
        };

        if relay_candidates.is_empty() {
            return Err(DaemonError::PeerOffline);
        }

        let raw_req = postcard::to_allocvec(req)
            .map_err(|e| DaemonError::Proto(rune_proto::ProtoError::Serialization(e.to_string())))?;

        let id_bytes = self
            .profiles
            .active_session()
            .ok_or(DaemonError::ProfileLocked)?
            .identity
            .to_secret_bytes();
        let client = self.node_client.clone();
        let peer_copy = *peer;
        let healthy: Vec<NodeEndpoint> = relay_candidates
            .iter()
            .filter(|n| !client.is_in_backoff(n))
            .cloned()
            .collect();
        let chosen = if healthy.is_empty() {
            relay_candidates
        } else {
            healthy
        };
        let mut in_flight: futures_util::stream::FuturesUnordered<_> = chosen
            .into_iter()
            .take(4)
            .map(|node| {
                let c = client.clone();
                let raw = raw_req.clone();
                let id = IdentityKeyPair::from_secret_bytes(id_bytes);
                async move {
                    let res = tokio::time::timeout(
                        Duration::from_millis(2000),
                        c.push_ephemeral_relay(&node, &id, &peer_copy, raw, require_online_relay, None),
                    )
                    .await;
                    if res.is_err() {
                        c.note_timeout_for_node(&node);
                    }
                    res
                }
            })
            .collect();

        let mut delivered = false;
        while let Some(outcome) = in_flight.next().await {
            let Ok(res) = outcome else { continue };
            match self.handle_node_result(res).await {
                Ok(()) => {
                    delivered = true;
                    if !in_flight.is_empty() {
                        tokio::spawn(async move {
                            while in_flight.next().await.is_some() {}
                        });
                    }
                    break;
                }
                Err(DaemonError::AccountTombstoned) => return Err(DaemonError::AccountTombstoned),
                Err(_) => {}
            }
        }
        if delivered {
            Ok(P2pDeliveryPath::EphemeralRelay)
        } else {
            Err(DaemonError::PeerOffline)
        }
    }

    /// Replicates a sealed Mailbox payload across up to 3 prioritized reachable nodes in parallel
    /// (shared friend+self nodes first, then friend hints, then own external nodes) so a single
    /// unreachable or split-brain node never drops DMs, FriendHello, group invites, or controls.
    pub(super) async fn push_mailbox_replicated(
        &mut self,
        peer: &RuneId,
        msg_id: MessageId,
        sealed_bytes: Vec<u8>,
        preferred_node: Option<&NodeEndpoint>,
    ) -> Result<usize, DaemonError> {
        let (candidates, id_bytes) = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            let cands = resolve_peer_mailbox_candidates(&s.social_graph, peer, preferred_node);
            (cands, s.identity.to_secret_bytes())
        };
        if candidates.is_empty() {
            return Err(DaemonError::Network(
                "no mailbox node available for peer delivery".into(),
            ));
        }

        let client = self.node_client.clone();
        let peer_copy = *peer;
        let healthy: Vec<NodeEndpoint> = candidates
            .iter()
            .filter(|n| !client.is_in_backoff(n))
            .cloned()
            .collect();
        let ordered = if healthy.is_empty() {
            candidates
        } else {
            healthy
        };
        let primary_batch: Vec<NodeEndpoint> = ordered.iter().take(3).cloned().collect();
        let fallback_batch: Vec<NodeEndpoint> = ordered.into_iter().skip(3).collect();

        let mut delivered = 0usize;
        let mut last_err: Option<DaemonError> = None;

        for batch in [primary_batch, fallback_batch] {
            if batch.is_empty() {
                continue;
            }
            let mut in_flight: futures_util::stream::FuturesUnordered<_> = batch
                .into_iter()
                .map(|node| {
                    let c = client.clone();
                    let bytes = sealed_bytes.clone();
                    let id = IdentityKeyPair::from_secret_bytes(id_bytes);
                    async move {
                        let res = tokio::time::timeout(
                            Duration::from_millis(2500),
                            c.push_mailbox(&node, &id, &peer_copy, msg_id, bytes, None),
                        )
                        .await;
                        if res.is_err() {
                            c.note_timeout_for_node(&node);
                        }
                        res
                    }
                })
                .collect();
            while let Some(res) = in_flight.next().await {
                match res {
                    Ok(node_res) => match self.handle_node_result(node_res).await {
                        Ok(_seq) => {
                            delivered += 1;
                            // Give healthy sibling replicas a brief 250ms window to finish synchronously
                            // (deterministic multi-node replication) then detach any slow/dead node!
                            if !in_flight.is_empty() {
                                let grace_deadline =
                                    tokio::time::Instant::now() + Duration::from_millis(250);
                                while let Ok(Some(sib)) =
                                    tokio::time::timeout_at(grace_deadline, in_flight.next()).await
                                {
                                    if let Ok(Ok(_)) = sib {
                                        delivered += 1;
                                    }
                                }
                                if !in_flight.is_empty() {
                                    tokio::spawn(async move {
                                        while in_flight.next().await.is_some() {}
                                    });
                                }
                            }
                            return Ok(delivered);
                        }
                        Err(DaemonError::AccountTombstoned) => {
                            return Err(DaemonError::AccountTombstoned);
                        }
                        Err(err) => last_err = Some(err),
                    },
                    Err(_) => {
                        last_err = Some(DaemonError::Network("mailbox node timed out".into()));
                    }
                }
            }
            if delivered > 0 {
                return Ok(delivered);
            }
        }

        Err(last_err.unwrap_or_else(|| {
            DaemonError::Network("failed to deliver mailbox payload to any candidate node".into())
        }))
    }

    pub(super) async fn send_peer_chat_control(
        &mut self,
        peer: &RuneId,
        control: PeerChatControlKind,
    ) -> Result<(), DaemonError> {
        self.send_peer_chat_control_via(peer, control, None).await
    }

    pub(super) async fn send_peer_chat_control_via(
        &mut self,
        peer: &RuneId,
        control: PeerChatControlKind,
        preferred_node: Option<&NodeEndpoint>,
    ) -> Result<(), DaemonError> {
        let now = unix_now();
        let (my_id, sig) = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            (
                s.identity.rune_id(),
                sign_peer_chat_control(&s.identity, peer, &control, now)?,
            )
        };
        // Delivery/Read receipts queue in the RAM-only relay even if the sender hasn't polled yet;
        // other controls (like `GroupEnvelope`) require live online relay so offline peers fall back to Mailbox!
        let require_online = !matches!(control, PeerChatControlKind::DeliveryReceipt { .. });
        let req = PeerWireRequest::ChatControl {
            sender_rune_id: my_id,
            recipient_rune_id: *peer,
            control,
            timestamp: now,
            signature: sig,
        };
        self.send_peer_wire_request_direct_or_relay(peer, &req, require_online, preferred_node)
            .await
            .map(|_| ())
    }

    /// Sends a control message over P2P (or RAM-only ephemeral relay) first, falling back to the
    /// peer's blind Mailbox ONLY for allowed `Common` control events when a routing hint + X25519 key exist.
    pub(super) async fn send_peer_control_or_mailbox(
        &mut self,
        peer: &RuneId,
        control: PeerChatControlKind,
        allow_mailbox_fallback: bool,
    ) {
        self.send_peer_control_or_mailbox_via(peer, control, allow_mailbox_fallback, None)
            .await;
    }

    pub(super) async fn send_peer_control_or_mailbox_via(
        &mut self,
        peer: &RuneId,
        control: PeerChatControlKind,
        allow_mailbox_fallback: bool,
        preferred_node: Option<&NodeEndpoint>,
    ) {
        self.send_peer_controls_parallel(
            vec![(*peer, control)],
            allow_mailbox_fallback,
            preferred_node,
        )
        .await;
    }

    /// Concurrently fans out signed `PeerChatControlKind` packets to multiple peers in parallel.
    ///
    /// For durable state controls (`FriendHello`, `CreateDmChat`, `DowngradeDmChat`,
    /// `GroupConfigUpdate`, `ProfileCard`), fast ephemeral relay and durable multi-node Mailbox
    /// delivery run **simultaneously** (`tokio::join!`) across all peers instead of waiting
    /// sequentially on per-peer offline relay timeouts — cutting group creation / broadcast latency
    /// from O(N_peers × timeout) down to a single parallel RTT!
    pub(super) async fn send_peer_controls_parallel(
        &mut self,
        deliveries: Vec<(RuneId, PeerChatControlKind)>,
        allow_mailbox_fallback: bool,
        preferred_node: Option<&NodeEndpoint>,
    ) {
        if deliveries.is_empty() {
            return;
        }
        let now = unix_now();
        let Some((pid, my_id, id_bytes, device_ed, device_x, device_cert, hide_ip)) =
            self.profiles.active_session().map(|s| {
                let (ed, x) = s.device.to_secret_bytes();
                (
                    s.profile_id,
                    s.identity.rune_id(),
                    Zeroizing::new(s.identity.to_secret_bytes()),
                    Zeroizing::new(ed),
                    Zeroizing::new(x),
                    s.device_cert.clone(),
                    self.hide_ip_relay_only,
                )
            })
        else {
            return;
        };

        // 1. Resolve cached X25519 keys for all target peers from local SQLite + friends,
        // fetching any missing profile cards in parallel with a tight 1.5s budget.
        let mut keys_by_peer: HashMap<RuneId, Vec<rune_proto::X25519PublicKeyBytes>> =
            HashMap::new();
        if allow_mailbox_fallback {
            let unique_peers: Vec<RuneId> = {
                let mut seen = BTreeSet::new();
                deliveries
                    .iter()
                    .map(|(p, _)| *p)
                    .filter(|p| seen.insert(*p))
                    .collect()
            };
            let mut missing_profile_peers: Vec<(RuneId, Vec<NodeEndpoint>)> = Vec::new();
            let my_x25519 = self
                .profiles
                .active_session()
                .map(|s| s.device.x25519_public());
            for peer in &unique_peers {
                let mut keys: Vec<rune_proto::X25519PublicKeyBytes> = Vec::new();
                if let Ok(Some(card)) = self.profiles.storage().load_user_profile(pid, peer).await {
                    let revoked: std::collections::HashSet<_> =
                        card.revoked_devices.iter().map(|r| r.device_pubkey).collect();
                    let mut active_devs: Vec<_> = card
                        .devices
                        .iter()
                        .filter(|d| !revoked.contains(&d.device_pubkey))
                        .collect();
                    active_devs.sort_by_key(|a| std::cmp::Reverse(a.issued_at));
                    for dev in active_devs {
                        // When sealing a self-sync envelope for `my_id`, target sibling devices
                        // exclusively so we don't waste mailbox decryption work on our own echo.
                        if *peer == my_id && my_x25519 == Some(dev.device_x25519_pubkey) {
                            continue;
                        }
                        if !keys.contains(&dev.device_x25519_pubkey) {
                            keys.push(dev.device_x25519_pubkey);
                        }
                    }
                }
                let (fk, mb_cands) = self
                    .profiles
                    .active_session()
                    .map(|s| {
                        (
                            s.social_graph.friends.get(peer).and_then(|f| f.x25519_pubkey),
                            resolve_peer_mailbox_candidates(&s.social_graph, peer, preferred_node),
                        )
                    })
                    .unwrap_or_default();
                if let Some(fk) = fk
                    && *peer != my_id
                    && !keys.contains(&fk)
                {
                    keys.push(fk);
                }
                if keys.is_empty() && !mb_cands.is_empty() {
                    missing_profile_peers.push((*peer, mb_cands));
                } else if !keys.is_empty() {
                    keys_by_peer.insert(*peer, keys);
                }
            }

            if !missing_profile_peers.is_empty() {
                let client = self.node_client.clone();
                let fetch_futs = missing_profile_peers.into_iter().map(|(peer, cands)| {
                    let c = client.clone();
                    let id_raw = *id_bytes;
                    async move {
                        let id = IdentityKeyPair::from_secret_bytes(id_raw);
                        for cand in cands.into_iter().take(2) {
                            if let Ok(Ok(Some(card))) = tokio::time::timeout(
                                Duration::from_millis(1500),
                                c.get_user_profile(&cand, &peer, Some(&id), None),
                            )
                            .await
                                && rune_core::identity::verify_user_profile_card(&card).is_ok()
                                && card.rune_id == peer
                            {
                                return Some((peer, card));
                            }
                        }
                        None
                    }
                });
                let fetched_cards = futures_util::future::join_all(fetch_futs).await;
                for item in fetched_cards.into_iter().flatten() {
                    let (peer, card) = item;
                    if peer == my_id {
                        self.merge_and_save_own_profile_card(card.clone(), false)
                            .await;
                    } else {
                        let _ = self.profiles.storage().save_user_profile(pid, &card).await;
                    }
                    let revoked: std::collections::HashSet<_> =
                        card.revoked_devices.iter().map(|r| r.device_pubkey).collect();
                    let mut active_devs: Vec<_> = card
                        .devices
                        .iter()
                        .filter(|d| !revoked.contains(&d.device_pubkey))
                        .collect();
                    active_devs.sort_by_key(|a| std::cmp::Reverse(a.issued_at));
                    let mut keys = Vec::new();
                    for dev in active_devs {
                        if peer == my_id && my_x25519 == Some(dev.device_x25519_pubkey) {
                            continue;
                        }
                        if !keys.contains(&dev.device_x25519_pubkey) {
                            keys.push(dev.device_x25519_pubkey);
                        }
                    }
                    if !keys.is_empty() {
                        keys_by_peer.insert(peer, keys);
                    }
                }
            }
        }

        // 2. Pre-sign relay requests and pre-seal multi-device Mailbox envelopes for all peers.
        struct PreparedPeerControl {
            peer: RuneId,
            p2p_addr: Option<EndpointAddr>,
            wire_req: PeerWireRequest,
            raw_wire_req: Vec<u8>,
            require_online_relay: bool,
            must_persist_mailbox: bool,
            relay_nodes: Vec<NodeEndpoint>,
            mailbox_bytes: Option<Vec<u8>>,
            mailbox_nodes: Vec<NodeEndpoint>,
        }

        let mut prepared: Vec<PreparedPeerControl> = Vec::with_capacity(deliveries.len());
        let id_signer = IdentityKeyPair::from_secret_bytes(*id_bytes);
        let dev_signer = rune_core::keys::DeviceKeyPair::from_bytes(*device_ed, *device_x);

        for (peer, control) in deliveries {
            let Ok(sig) = sign_peer_chat_control(&id_signer, &peer, &control, now) else {
                continue;
            };
            let require_online_relay = !matches!(control, PeerChatControlKind::DeliveryReceipt { .. });
            let must_persist_mailbox = matches!(
                control,
                PeerChatControlKind::FriendHello { .. }
                    | PeerChatControlKind::CreateDmChat { .. }
                    | PeerChatControlKind::DowngradeDmChat { .. }
                    | PeerChatControlKind::GroupConfigUpdate { .. }
                    | PeerChatControlKind::GroupEnvelope { .. }
                    | PeerChatControlKind::GroupDeviceJoinRequest { .. }
                    | PeerChatControlKind::GroupSelfMessageCopy { .. }
                    | PeerChatControlKind::MessageEdit { .. }
                    | PeerChatControlKind::MessageDelete { .. }
                    | PeerChatControlKind::ProfileCard(_)
            );
            let wire_req = PeerWireRequest::ChatControl {
                sender_rune_id: my_id,
                recipient_rune_id: peer,
                control: control.clone(),
                timestamp: now,
                signature: sig,
            };
            let Ok(raw_wire_req) = postcard::to_allocvec(&wire_req) else {
                continue;
            };

            let (relay_nodes, mailbox_nodes) = {
                let Some(s) = self.profiles.active_session() else {
                    continue;
                };
                let mut r_nodes = Vec::new();
                let mut push_unique = |ep: NodeEndpoint| {
                    if ep.api_url.is_some()
                        && !r_nodes.iter().any(|n: &NodeEndpoint| n.node_id == ep.node_id)
                    {
                        r_nodes.push(ep);
                    }
                };
                if let Some(pref) = preferred_node {
                    push_unique(pref.clone());
                }
                if let Some(f) = s.social_graph.friends.get(&peer) {
                    for n in f.routing_hints.iter().filter(|n| !is_loopback_node(n)) {
                        push_unique(n.clone());
                    }
                }
                for n in s
                    .social_graph
                    .known_nodes
                    .iter()
                    .filter(|n| !is_loopback_node(n))
                {
                    push_unique(n.clone());
                }
                if !s.social_graph.known_nodes.iter().any(is_loopback_node) {
                    push_unique(default_community_public_node());
                }
                if let Some(f) = s.social_graph.friends.get(&peer) {
                    for n in &f.routing_hints {
                        push_unique(n.clone());
                    }
                }
                for n in &s.social_graph.known_nodes {
                    push_unique(n.clone());
                }
                let mb_nodes =
                    resolve_peer_mailbox_candidates(&s.social_graph, &peer, preferred_node);
                (r_nodes, mb_nodes)
            };

            let mailbox_bytes = if allow_mailbox_fallback
                && let Some(x_keys) = keys_by_peer.get(&peer)
                && !x_keys.is_empty()
                && let Ok(raw) = postcard::to_allocvec(&MailboxWirePayload::PeerControl { control })
                && let Ok(env) = seal_authenticated_for_devices(
                    &dev_signer,
                    device_cert.clone(),
                    peer,
                    x_keys,
                    AAD_COMMON_MAILBOX_DM,
                    b"mailbox-v2",
                    &raw,
                )
            {
                postcard::to_allocvec(&env).ok()
            } else {
                None
            };

            let p2p_addr = if !hide_ip {
                self.peer_addrs.get(&peer).cloned()
            } else {
                None
            };

            prepared.push(PreparedPeerControl {
                peer,
                p2p_addr,
                wire_req,
                raw_wire_req,
                require_online_relay,
                must_persist_mailbox,
                relay_nodes,
                mailbox_bytes,
                mailbox_nodes,
            });
        }

        // 3. Execute all peer deliveries concurrently!
        let client = self.node_client.clone();
        let p2p_opt = self.p2p.clone();
        let id_raw = *id_bytes;

        let peer_futs = prepared.into_iter().map(|item| {
            let c = client.clone();
            let p2p = p2p_opt.clone();
            async move {
                let tombstone_err: Option<DaemonError>;

                let run_relay = {
                    let c = c.clone();
                    let p2p = p2p.clone();
                    let p2p_addr = item.p2p_addr;
                    let wire_req = item.wire_req;
                    let raw_wire_req = item.raw_wire_req;
                    let peer = item.peer;
                    let require_online = item.require_online_relay;
                    let relay_nodes = item.relay_nodes;
                    async move {
                        if let (Some(ep), Some(addr)) = (p2p, p2p_addr)
                            && matches!(
                                tokio::time::timeout(
                                    Duration::from_millis(600),
                                    ep.send_request(addr, &wire_req),
                                )
                                .await,
                                Ok(Ok(PeerWireResponse::Ack))
                            )
                        {
                            return (true, None);
                        }
                        if relay_nodes.is_empty() {
                            return (false, None);
                        }
                        let healthy: Vec<NodeEndpoint> = relay_nodes
                            .iter()
                            .filter(|n| !c.is_in_backoff(n))
                            .cloned()
                            .collect();
                        let chosen = if healthy.is_empty() {
                            relay_nodes
                        } else {
                            healthy
                        };
                        let mut in_flight: futures_util::stream::FuturesUnordered<_> = chosen
                            .into_iter()
                            .take(4)
                            .map(|node| {
                                let c2 = c.clone();
                                let raw = raw_wire_req.clone();
                                let id = IdentityKeyPair::from_secret_bytes(id_raw);
                                async move {
                                    let res = tokio::time::timeout(
                                        Duration::from_millis(1800),
                                        c2.push_ephemeral_relay(
                                            &node,
                                            &id,
                                            &peer,
                                            raw,
                                            require_online,
                                            None,
                                        ),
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
                                Ok(Ok(())) => {
                                    if !in_flight.is_empty() {
                                        tokio::spawn(async move {
                                            while in_flight.next().await.is_some() {}
                                        });
                                    }
                                    return (true, None);
                                }
                                Ok(Err(e @ DaemonError::RemoteAccountDeleted(_))) => {
                                    return (false, Some(e));
                                }
                                _ => {}
                            }
                        }
                        (false, None)
                    }
                };

                let push_mailbox_fn = |bytes: Vec<u8>, mb_nodes: Vec<NodeEndpoint>| {
                    let c = c.clone();
                    let peer = item.peer;
                    async move {
                        if mb_nodes.is_empty() {
                            return None;
                        }
                        let healthy: Vec<NodeEndpoint> = mb_nodes
                            .iter()
                            .filter(|n| !c.is_in_backoff(n))
                            .cloned()
                            .collect();
                        let ordered = if healthy.is_empty() {
                            mb_nodes
                        } else {
                            healthy
                        };
                        let msg_id = MessageId::new();
                        let primary_batch: Vec<NodeEndpoint> =
                            ordered.iter().take(3).cloned().collect();
                        let fallback_batch: Vec<NodeEndpoint> =
                            ordered.into_iter().skip(3).collect();
                        for batch in [primary_batch, fallback_batch] {
                            if batch.is_empty() {
                                continue;
                            }
                            let mut in_flight: futures_util::stream::FuturesUnordered<_> = batch
                                .into_iter()
                                .map(|node| {
                                    let c2 = c.clone();
                                    let b = bytes.clone();
                                    let id = IdentityKeyPair::from_secret_bytes(id_raw);
                                    async move {
                                        let res = tokio::time::timeout(
                                            Duration::from_millis(2500),
                                            c2.push_mailbox(&node, &id, &peer, msg_id, b, None),
                                        )
                                        .await;
                                        if res.is_err() {
                                            c2.note_timeout_for_node(&node);
                                        }
                                        res
                                    }
                                })
                                .collect();
                            while let Some(res) = in_flight.next().await {
                                match res {
                                    Ok(Ok(_)) => {
                                        if !in_flight.is_empty() {
                                            let grace_deadline = tokio::time::Instant::now()
                                                + Duration::from_millis(200);
                                            while let Ok(Some(_)) = tokio::time::timeout_at(
                                                grace_deadline,
                                                in_flight.next(),
                                            )
                                            .await
                                            {}
                                            if !in_flight.is_empty() {
                                                tokio::spawn(async move {
                                                    while in_flight.next().await.is_some() {}
                                                });
                                            }
                                        }
                                        return None;
                                    }
                                    Ok(Err(e @ DaemonError::RemoteAccountDeleted(_))) => {
                                        return Some(e);
                                    }
                                    _ => {}
                                }
                            }
                        }
                        None
                    }
                };

                if item.must_persist_mailbox
                    && let Some(mb_bytes) = item.mailbox_bytes
                {
                    // Run live relay AND durable Mailbox concurrently for instant delivery!
                    let ((_, r_ts), mb_ts) =
                        tokio::join!(run_relay, push_mailbox_fn(mb_bytes, item.mailbox_nodes));
                    tombstone_err = r_ts.or(mb_ts);
                } else {
                    let (fast_ok, r_ts) = run_relay.await;
                    if !fast_ok
                        && r_ts.is_none()
                        && let Some(mb_bytes) = item.mailbox_bytes
                    {
                        tombstone_err = push_mailbox_fn(mb_bytes, item.mailbox_nodes).await;
                    } else {
                        tombstone_err = r_ts;
                    }
                }
                tombstone_err
            }
        });

        let outcomes = futures_util::future::join_all(peer_futs).await;
        for err in outcomes.into_iter().flatten() {
            let _ = self.handle_node_result::<()>(Err(err)).await;
        }
    }

    /// Creates a new DM chat under `peer` in **1 click** (no peer confirmation required!).
    /// Both participants receive the exact same `chat_id` and `chat_level`.
    pub async fn create_dm_chat(
        &mut self,
        peer: &RuneId,
        chat_level: PrivacyLevel,
        title: Option<String>,
    ) -> Result<DmChatRecord, DaemonError> {
        self.create_dm_chat_with_node(peer, chat_level, title, None)
            .await
    }

    /// Creates a new DM chat under `peer` optionally binding a chosen `primary_node` for `Common` mailbox delivery.
    pub async fn create_dm_chat_with_node(
        &mut self,
        peer: &RuneId,
        chat_level: PrivacyLevel,
        title: Option<String>,
        primary_node: Option<NodeEndpoint>,
    ) -> Result<DmChatRecord, DaemonError> {
        let now = unix_now();
        {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            if s.social_graph.blocked_users.contains(peer) {
                return Err(DaemonError::InvalidState("user is blocked".into()));
            }
            if !s.social_graph.friends.contains_key(peer) {
                return Err(DaemonError::InvalidState("friend not found".into()));
            }
            if chat_level == PrivacyLevel::Secret && s.secret_key.is_none() {
                return Err(DaemonError::SecretLayerLocked);
            }
        }

        let chat_id = ChatId::new();
        let created_ts = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            let peer_del = s.social_graph.deleted_friends.get(peer).copied().unwrap_or(0);
            let chat_del = s
                .social_graph
                .deleted_dm_chats
                .get(&chat_id)
                .copied()
                .unwrap_or(0);
            now.max(peer_del.saturating_add(1))
                .max(chat_del.saturating_add(1))
        };
        let record = DmChatRecord {
            chat_id,
            peer: *peer,
            chat_level,
            title: title.clone(),
            local_alias: None,
            pinned: false,
            sort_order: 0,
            created_at: created_ts,
        };

        if chat_level == PrivacyLevel::SuperSecret {
            // SuperSecret sub-chats live STRICTLY in RAM — never written to SQLite (bounded at 512).
            if self.ephemeral_super_secret_chats.len() >= 512
                && let Some(oldest) = self
                    .ephemeral_super_secret_chats
                    .iter()
                    .min_by_key(|(_, r)| r.created_at)
                    .map(|(k, _)| *k)
            {
                self.ephemeral_super_secret_chats.remove(&oldest);
            }
            self.ephemeral_super_secret_chats
                .insert(chat_id, record.clone());
            if let Some(s) = self.profiles.active_session_mut() {
                s.super_secret_sessions.entry(*peer).or_default();
            }
        } else {
            {
                let s = self
                    .profiles
                    .active_session_mut()
                    .ok_or(DaemonError::ProfileLocked)?;
                s.social_graph.dm_chats.insert(chat_id, record.clone());
                if let Some(ref chosen) = primary_node
                    && let Some(friend) = s.social_graph.friends.get_mut(peer)
                {
                    friend.routing_hints.retain(|n| n.node_id != chosen.node_id);
                    friend.routing_hints.insert(0, chosen.clone());
                }
            }
            self.profiles.save_active_social_graph(now).await?;
        }

        let allow_mb = chat_level == PrivacyLevel::Common;
        self.announce_my_endpoint_to_peer(peer).await;
        self.send_peer_control_or_mailbox_via(
            peer,
            PeerChatControlKind::CreateDmChat {
                chat_id,
                chat_level,
                title: title.clone(),
            },
            allow_mb,
            primary_node.as_ref(),
        )
        .await;

        let _ = self.events_tx.send(DaemonEvent::DmChatCreated {
            chat_id,
            peer: *peer,
            chat_level,
            title,
        });
        Ok(record)
    }

    /// Deletes a DM sub-chat (or clears default DM history with `peer`) locally.
    pub async fn delete_dm_chat(
        &mut self,
        peer: &RuneId,
        chat_id: Option<ChatId>,
    ) -> Result<(), DaemonError> {
        let now = unix_now();
        let pid = self
            .profiles
            .active_session()
            .ok_or(DaemonError::ProfileLocked)?
            .profile_id;
        let scope_id = Self::dm_scope_id(peer, chat_id);
        let mut graph_changed = false;

        if let Some(cid) = chat_id {
            if self.ephemeral_super_secret_chats.remove(&cid).is_some() {
                self.profiles.burn_super_secret_session(peer);
            }
            if let Some(s) = self.profiles.active_session_mut() {
                let prev_created = s
                    .social_graph
                    .dm_chats
                    .remove(&cid)
                    .map(|rec| rec.created_at);
                let removed = prev_created.is_some();
                let ts = s
                    .social_graph
                    .deleted_dm_chats
                    .get(&cid)
                    .copied()
                    .unwrap_or(0)
                    .max(prev_created.unwrap_or(0))
                    .max(now);
                s.social_graph.deleted_dm_chats.insert(cid, ts);
                if removed || ts >= now {
                    graph_changed = true;
                }
            }
        }

        self.profiles
            .storage()
            .delete_messages_for_scope(pid, &scope_id)
            .await?;

        if graph_changed {
            self.profiles.save_active_social_graph(now).await?;
        }
        let _ = self.events_tx.send(DaemonEvent::DmChatDeleted {
            peer: *peer,
            chat_id,
        });
        Ok(())
    }

    /// Leaves a guild locally, removing its membership, MLS state, and cached messages.
    pub async fn leave_guild(&mut self, guild_id: &GuildId) -> Result<(), DaemonError> {
        let now = unix_now();
        let pid = self
            .profiles
            .active_session()
            .ok_or(DaemonError::ProfileLocked)?
            .profile_id;
        let scope_id = format!("guild:{}", guild_id.0);
        self.mls_groups.remove(guild_id);
        if let Some(s) = self.profiles.active_session_mut() {
            let prev_joined = s
                .social_graph
                .guilds
                .remove(guild_id)
                .map(|g| g.joined_at)
                .unwrap_or(0);
            let ts = now.max(prev_joined);
            s.social_graph
                .deleted_guilds
                .entry(*guild_id)
                .and_modify(|t| *t = (*t).max(ts))
                .or_insert(ts);
        }
        self.profiles
            .storage()
            .delete_messages_for_scope(pid, &scope_id)
            .await?;
        self.profiles.save_active_social_graph(now).await?;
        self.persist_mls_state().await?;
        self.sync_node_ws_subscriptions();
        let _ = self.events_tx.send(DaemonEvent::GuildLeft {
            guild_id: *guild_id,
        });
        Ok(())
    }

    /// Unilaterally lowers a DM chat's privacy level (`Secret -> Shadow -> Common`) in **1 click**
    /// without peer confirmation. Raising privacy or modifying `SuperSecret` is strictly forbidden.
    pub async fn downgrade_dm_chat(
        &mut self,
        chat_id: ChatId,
        peer: &RuneId,
        new_level: PrivacyLevel,
    ) -> Result<(), DaemonError> {
        if self.ephemeral_super_secret_chats.contains_key(&chat_id) {
            validate_chat_level_transition(PrivacyLevel::SuperSecret, new_level)?;
        }
        let current = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            let chat = s
                .social_graph
                .dm_chats
                .get(&chat_id)
                .ok_or_else(|| DaemonError::InvalidState("DM chat not found".into()))?;
            if chat.peer != *peer {
                return Err(DaemonError::InvalidState(
                    "DM chat does not belong to specified peer".into(),
                ));
            }
            validate_chat_level_transition(chat.chat_level, new_level)?;
            if chat.chat_level == PrivacyLevel::Secret
                && new_level < PrivacyLevel::Secret
                && s.secret_key.is_none()
            {
                return Err(DaemonError::SecretLayerLocked);
            }
            chat.chat_level
        };
        if current == new_level {
            return Ok(());
        }

        {
            let s = self
                .profiles
                .active_session_mut()
                .ok_or(DaemonError::ProfileLocked)?;
            if let Some(chat) = s.social_graph.dm_chats.get_mut(&chat_id) {
                chat.chat_level = new_level;
            }
        }
        self.profiles.save_active_social_graph(unix_now()).await?;

        self.send_peer_control_or_mailbox(
            peer,
            PeerChatControlKind::DowngradeDmChat { chat_id, new_level },
            new_level == PrivacyLevel::Common,
        )
        .await;

        let _ = self.events_tx.send(DaemonEvent::ChatPrivacyChanged {
            chat_id: Some(chat_id),
            peer: *peer,
            new_level,
        });
        Ok(())
    }


    // -------------------------------------------------------------------------
    // Contacts, Blocking, Sidebar Layout (Pin / Reorder / Local Alias) & Settings
    // -------------------------------------------------------------------------

    pub async fn block_user(&mut self, user: RuneId) -> Result<(), DaemonError> {
        let now = unix_now();
        {
            let s = self
                .profiles
                .active_session_mut()
                .ok_or(DaemonError::ProfileLocked)?;
            let ts = s
                .social_graph
                .unblocked_at
                .get(&user)
                .map(|&ut| now.max(ut.saturating_add(1)))
                .unwrap_or(now);
            s.social_graph.blocked_users.insert(user);
            s.social_graph
                .blocked_at
                .entry(user)
                .and_modify(|t| *t = (*t).max(ts))
                .or_insert(ts);
        }
        self.profiles.save_active_social_graph(now).await
    }

    pub async fn unblock_user(&mut self, user: &RuneId) -> Result<(), DaemonError> {
        let now = unix_now();
        {
            let s = self
                .profiles
                .active_session_mut()
                .ok_or(DaemonError::ProfileLocked)?;
            let ts = s
                .social_graph
                .blocked_at
                .get(user)
                .map(|&bt| now.max(bt.saturating_add(1)))
                .unwrap_or(now);
            s.social_graph.blocked_users.remove(user);
            s.social_graph
                .unblocked_at
                .entry(*user)
                .and_modify(|t| *t = (*t).max(ts))
                .or_insert(ts);
        }
        self.profiles.save_active_social_graph(now).await
    }

    pub async fn remove_friend(&mut self, peer: &RuneId) -> Result<(), DaemonError> {
        let now = unix_now();
        self.profiles.burn_super_secret_session(peer);
        self.ephemeral_super_secret_chats
            .retain(|_, rec| rec.peer != *peer);
        let (pid, removed_chat_ids) = {
            let s = self
                .profiles
                .active_session_mut()
                .ok_or(DaemonError::ProfileLocked)?;
            let prev_added = s
                .social_graph
                .friends
                .remove(peer)
                .map(|f| f.added_at)
                .unwrap_or(0);
            let del_ts = now.max(prev_added);
            s.social_graph
                .deleted_friends
                .entry(*peer)
                .and_modify(|t| *t = (*t).max(del_ts))
                .or_insert(del_ts);
            let mut removed_cids = Vec::new();
            for (cid, rec) in &s.social_graph.dm_chats {
                if rec.peer == *peer {
                    removed_cids.push((*cid, rec.created_at));
                }
            }
            for (cid, created_at) in &removed_cids {
                s.social_graph.dm_chats.remove(cid);
                let cts = now.max(*created_at);
                s.social_graph
                    .deleted_dm_chats
                    .entry(*cid)
                    .and_modify(|t| *t = (*t).max(cts))
                    .or_insert(cts);
            }
            (
                s.profile_id,
                removed_cids.into_iter().map(|(c, _)| c).collect::<Vec<_>>(),
            )
        };
        let _ = self
            .profiles
            .storage()
            .delete_messages_for_scope(pid, &Self::dm_scope_id(peer, None))
            .await;
        for cid in removed_chat_ids {
            let _ = self
                .profiles
                .storage()
                .delete_messages_for_scope(pid, &Self::dm_scope_id(peer, Some(cid)))
                .await;
        }
        self.profiles.save_active_social_graph(now).await?;
        self.sync_node_ws_subscriptions();
        Ok(())
    }

    pub async fn pin_item(&mut self, item: SidebarItemRef, pinned: bool) -> Result<(), DaemonError> {
        {
            let s = self
                .profiles
                .active_session_mut()
                .ok_or(DaemonError::ProfileLocked)?;
            match item {
                SidebarItemRef::Friend { rune_id } => {
                    s.social_graph
                        .friends
                        .get_mut(&rune_id)
                        .ok_or_else(|| DaemonError::InvalidState("friend not found".into()))?
                        .pinned = pinned;
                }
                SidebarItemRef::DmChat { chat_id } => {
                    s.social_graph
                        .dm_chats
                        .get_mut(&chat_id)
                        .ok_or_else(|| DaemonError::InvalidState("DM chat not found".into()))?
                        .pinned = pinned;
                }
                SidebarItemRef::Group { group_id } => {
                    s.social_graph
                        .groups
                        .get_mut(&group_id)
                        .ok_or_else(|| DaemonError::InvalidState("group not found".into()))?
                        .pinned = pinned;
                }
                SidebarItemRef::Guild { guild_id } => {
                    s.social_graph
                        .guilds
                        .get_mut(&guild_id)
                        .ok_or_else(|| DaemonError::InvalidState("guild not found".into()))?
                        .pinned = pinned;
                }
            }
        }
        self.profiles.save_active_social_graph(unix_now()).await
    }

    pub async fn reorder_item(
        &mut self,
        item: SidebarItemRef,
        sort_order: u32,
    ) -> Result<(), DaemonError> {
        {
            let s = self
                .profiles
                .active_session_mut()
                .ok_or(DaemonError::ProfileLocked)?;
            match item {
                SidebarItemRef::Friend { rune_id } => {
                    s.social_graph
                        .friends
                        .get_mut(&rune_id)
                        .ok_or_else(|| DaemonError::InvalidState("friend not found".into()))?
                        .sort_order = sort_order;
                }
                SidebarItemRef::DmChat { chat_id } => {
                    s.social_graph
                        .dm_chats
                        .get_mut(&chat_id)
                        .ok_or_else(|| DaemonError::InvalidState("DM chat not found".into()))?
                        .sort_order = sort_order;
                }
                SidebarItemRef::Group { group_id } => {
                    s.social_graph
                        .groups
                        .get_mut(&group_id)
                        .ok_or_else(|| DaemonError::InvalidState("group not found".into()))?
                        .sort_order = sort_order;
                }
                SidebarItemRef::Guild { guild_id } => {
                    s.social_graph
                        .guilds
                        .get_mut(&guild_id)
                        .ok_or_else(|| DaemonError::InvalidState("guild not found".into()))?
                        .sort_order = sort_order;
                }
            }
        }
        self.profiles.save_active_social_graph(unix_now()).await
    }

    pub async fn rename_local(
        &mut self,
        item: SidebarItemRef,
        alias: Option<String>,
    ) -> Result<(), DaemonError> {
        {
            let s = self
                .profiles
                .active_session_mut()
                .ok_or(DaemonError::ProfileLocked)?;
            match item {
                SidebarItemRef::Friend { rune_id } => {
                    s.social_graph
                        .friends
                        .get_mut(&rune_id)
                        .ok_or_else(|| DaemonError::InvalidState("friend not found".into()))?
                        .petname = alias;
                }
                SidebarItemRef::DmChat { chat_id } => {
                    if let Some(ephem) = self.ephemeral_super_secret_chats.get_mut(&chat_id) {
                        ephem.local_alias = alias;
                        return Ok(());
                    }
                    s.social_graph
                        .dm_chats
                        .get_mut(&chat_id)
                        .ok_or_else(|| DaemonError::InvalidState("DM chat not found".into()))?
                        .local_alias = alias;
                }
                SidebarItemRef::Group { group_id } => {
                    s.social_graph
                        .groups
                        .get_mut(&group_id)
                        .ok_or_else(|| DaemonError::InvalidState("group not found".into()))?
                        .local_alias = alias;
                }
                SidebarItemRef::Guild { guild_id } => {
                    s.social_graph
                        .guilds
                        .get_mut(&guild_id)
                        .ok_or_else(|| DaemonError::InvalidState("guild not found".into()))?
                        .local_alias = alias;
                }
            }
        }
        self.profiles.save_active_social_graph(unix_now()).await
    }

    pub async fn update_privacy_settings(
        &mut self,
        settings: UserPrivacySettings,
    ) -> Result<(), DaemonError> {
        {
            let s = self
                .profiles
                .active_session_mut()
                .ok_or(DaemonError::ProfileLocked)?;
            s.social_graph.privacy_settings = settings;
        }
        self.profiles.save_active_social_graph(unix_now()).await
    }

    pub async fn set_peer_volume(
        &mut self,
        peer: RuneId,
        volume_percent: u16,
    ) -> Result<(), DaemonError> {
        {
            let s = self
                .profiles
                .active_session_mut()
                .ok_or(DaemonError::ProfileLocked)?;
            s.social_graph
                .privacy_settings
                .peer_volumes
                .insert(peer, volume_percent.min(200));
        }
        self.profiles.save_active_social_graph(unix_now()).await
    }

    // -------------------------------------------------------------------------
    // Signed UserProfileCards, Explore Directory, & Knock Join Requests
    // -------------------------------------------------------------------------

    pub async fn update_profile(
        &mut self,
        display_name: String,
        bio: String,
        publish_to_nodes: Vec<NodeEndpoint>,
    ) -> Result<UserProfileCard, DaemonError> {
        let now = unix_now();
        let (pid, my_id) = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            (s.profile_id, s.identity.rune_id())
        };
        let prev_card = self
            .profiles
            .storage()
            .load_user_profile(pid, &my_id)
            .await?;
        let prev_ver = prev_card.as_ref().map(|c| c.version).unwrap_or(0);
        let card = {
            let s = self
                .profiles
                .active_session_mut()
                .ok_or(DaemonError::ProfileLocked)?;
            s.display_name = display_name.clone();
            s.social_graph.display_name = display_name.clone();
            s.social_graph.bio = bio.clone();
            let mut merged_devices = prev_card
                .as_ref()
                .map(|c| c.devices.clone())
                .unwrap_or_default();
            let revoked = prev_card
                .as_ref()
                .map(|c| c.revoked_devices.clone())
                .unwrap_or_default();
            merged_devices.retain(|d| {
                d.device_pubkey != s.device_cert.device_pubkey
                    && !revoked.iter().any(|r| r.device_pubkey == d.device_pubkey)
            });
            merged_devices.push(s.device_cert.clone());
            sign_user_profile_card(
                &s.identity,
                prev_ver.saturating_add(1),
                display_name.clone(),
                bio,
                s.social_graph.avatar_ref.clone(),
                merged_devices,
                revoked,
                now,
            )?
        };
        self.profiles
            .storage()
            .update_profile_display_name(pid, &display_name)
            .await?;
        self.profiles
            .storage()
            .save_user_profile(pid, &card)
            .await?;
        self.cache_peer_profile_keys(&card);
        self.profiles.save_active_social_graph(now).await?;

        let target_nodes: Vec<NodeEndpoint> = if !publish_to_nodes.is_empty() {
            publish_to_nodes
        } else {
            self.profiles
                .active_session()
                .map(|s| {
                    let mut list: Vec<NodeEndpoint> = Vec::new();
                    let push_unique = |list: &mut Vec<NodeEndpoint>, ep: NodeEndpoint| {
                        if ep.api_url.is_some() && !list.iter().any(|n| n.node_id == ep.node_id) {
                            list.push(ep);
                        }
                    };
                    for g in s.social_graph.guilds.values() {
                        push_unique(&mut list, g.primary_node.clone());
                    }
                    for n in s.social_graph.known_nodes.iter().filter(|n| !is_loopback_node(n)) {
                        push_unique(&mut list, n.clone());
                    }
                    if list.is_empty() {
                        for n in &s.social_graph.known_nodes {
                            push_unique(&mut list, n.clone());
                        }
                    }
                    list
                })
                .unwrap_or_default()
        };
        let client = self.node_client.clone();
        let pub_futs = target_nodes.into_iter().map(|node| {
            let c = client.clone();
            let card_copy = card.clone();
            async move {
                tokio::time::timeout(
                    Duration::from_secs(3),
                    c.put_user_profile(&node, &card_copy, None),
                )
                .await
            }
        });
        for res in join_all(pub_futs).await {
            if let Ok(node_res) = res
                && let Err(DaemonError::AccountTombstoned) = self.handle_node_result(node_res).await
            {
                return Err(DaemonError::AccountTombstoned);
            }
        }

        // Propagate updated card to all friends (P2P + replicated Mailbox so offline friends
        // immediately learn new avatar, display name, and privacyModesEnabled capability).
        let friend_ids: Vec<RuneId> = self
            .profiles
            .active_session()
            .map(|s| s.social_graph.friends.keys().copied().collect())
            .unwrap_or_default();
        for fid in friend_ids {
            self.send_peer_control_or_mailbox(
                &fid,
                PeerChatControlKind::ProfileCard(Box::new(card.clone())),
                true,
            )
            .await;
        }

        let _ = self.events_tx.send(DaemonEvent::ProfileUpdated {
            card: card.clone(),
        });
        Ok(card)
    }

    pub async fn fetch_user_profile(
        &mut self,
        node: &NodeEndpoint,
        target: &RuneId,
    ) -> Result<Option<UserProfileCard>, DaemonError> {
        let (pid, res) = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            let res = self
                .node_client
                .get_user_profile(node, target, Some(&s.identity), None)
                .await;
            (s.profile_id, res)
        };
        let Some(card) = self.handle_node_result(res).await? else {
            return Ok(None);
        };
        verify_user_profile_card(&card)?;
        if card.rune_id != *target {
            return Err(DaemonError::InvalidState(
                "node returned profile card for mismatched RuneId".into(),
            ));
        }
        self.profiles
            .storage()
            .save_user_profile(pid, &card)
            .await?;
        self.cache_peer_profile_keys(&card);
        if let Some(latest_x) = latest_active_device_x25519(&card) {
            let mut updated = false;
            if let Some(s) = self.profiles.active_session_mut()
                && let Some(f) = s.social_graph.friends.get_mut(target)
                && f.x25519_pubkey != Some(latest_x)
            {
                f.x25519_pubkey = Some(latest_x);
                updated = true;
            }
            if updated {
                let _ = self.profiles.save_active_social_graph(unix_now()).await;
            }
        }
        Ok(Some(card))
    }

    pub async fn submit_knock(
        &mut self,
        guild_id: GuildId,
        primary_node: NodeEndpoint,
        intro_text: String,
    ) -> Result<KnockRequest, DaemonError> {
        let now = unix_now();
        let req = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            sign_knock_request(&s.identity, guild_id, intro_text, now)?
        };
        let res = self
            .node_client
            .submit_knock_request(&primary_node, &req, None)
            .await;
        self.handle_node_result(res).await?;
        Ok(req)
    }

    pub async fn list_knocks(&mut self, guild_id: &GuildId) -> Result<Vec<KnockRequest>, DaemonError> {
        let node = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            s.social_graph
                .guilds
                .get(guild_id)
                .ok_or_else(|| DaemonError::InvalidState("not a member of guild".into()))?
                .primary_node
                .clone()
        };
        let res = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            self.node_client
                .list_knock_requests(&node, &s.identity, guild_id)
                .await
        };
        let list = self.handle_node_result(res).await?;
        let mut verified = Vec::with_capacity(list.len());
        for k in list {
            if verify_knock_request(&k).is_ok() && k.guild_id == *guild_id {
                verified.push(k);
            }
        }
        Ok(verified)
    }

    pub async fn approve_knock(
        &mut self,
        guild_id: &GuildId,
        applicant: &RuneId,
        role_id: RoleId,
    ) -> Result<Vec<u8>, DaemonError> {
        let welcome = self
            .invite_member_to_guild(guild_id, applicant, role_id)
            .await?;
        let _ = self.reject_knock(guild_id, applicant).await;
        Ok(welcome)
    }

    pub async fn reject_knock(
        &mut self,
        guild_id: &GuildId,
        applicant: &RuneId,
    ) -> Result<(), DaemonError> {
        let node = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            s.social_graph
                .guilds
                .get(guild_id)
                .ok_or_else(|| DaemonError::InvalidState("not a member of guild".into()))?
                .primary_node
                .clone()
        };
        let res = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            self.node_client
                .delete_knock_request(&node, &s.identity, guild_id, applicant)
                .await
        };
        self.handle_node_result(res).await
    }

    pub async fn explore_guilds(
        &mut self,
        query: Option<&str>,
        tag: Option<&str>,
    ) -> Result<Vec<ExploreGuildEntry>, DaemonError> {
        let nodes: Vec<NodeEndpoint> = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            let mut all = s.social_graph.known_nodes.clone();
            for g in s.social_graph.guilds.values() {
                if !all.iter().any(|n| n.node_id == g.primary_node.node_id) {
                    all.push(g.primary_node.clone());
                }
            }
            all
        };

        let id_bytes = self
            .profiles
            .active_session()
            .ok_or(DaemonError::ProfileLocked)?
            .identity
            .to_secret_bytes();
        let client = self.node_client.clone();
        let q_owned = query.map(str::to_string);
        let t_owned = tag.map(str::to_string);
        let futs = nodes.into_iter().map(|node| {
            let c = client.clone();
            let q_ref = q_owned.clone();
            let t_ref = t_owned.clone();
            let id_copy = IdentityKeyPair::from_secret_bytes(id_bytes);
            async move {
                tokio::time::timeout(
                    Duration::from_secs(4),
                    c.explore_guilds(&node, q_ref.as_deref(), t_ref.as_deref(), 50, Some(&id_copy), None),
                )
                .await
            }
        });
        let mut seen: HashMap<GuildId, ExploreGuildEntry> = HashMap::new();
        for res in join_all(futs).await {
            let Ok(node_res) = res else { continue };
            if let Ok(entries) = self.handle_node_result(node_res).await {
                for entry in entries {
                    seen.entry(entry.guild_id)
                        .and_modify(|cur| {
                            if entry.updated_at > cur.updated_at {
                                *cur = entry.clone();
                            }
                        })
                        .or_insert(entry);
                }
            }
        }
        let mut results: Vec<ExploreGuildEntry> = seen.into_values().collect();
        results.sort_by_key(|a| std::cmp::Reverse(a.updated_at));
        let _ = self.events_tx.send(DaemonEvent::ExploreResults {
            guilds: results.clone(),
        });
        Ok(results)
    }

}
