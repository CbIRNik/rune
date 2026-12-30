use super::*;

impl DaemonEngine {
    // -------------------------------------------------------------------------
    // Multi-Device Voice Signaling (`VoiceState`: strictly 1 active device/RuneId)
    // -------------------------------------------------------------------------

    pub async fn join_voice(
        &mut self,
        room_id: String,
        muted: bool,
        deafened: bool,
    ) -> Result<(VoiceState, bool), DaemonError> {
        self.publish_local_voice_state(room_id, true, muted, deafened, false)
            .await
    }

    pub async fn update_voice_state(
        &mut self,
        room_id: String,
        muted: bool,
        deafened: bool,
        screen_sharing: bool,
    ) -> Result<(VoiceState, bool), DaemonError> {
        self.publish_local_voice_state(room_id, true, muted, deafened, screen_sharing)
            .await
    }

    pub async fn leave_voice(&mut self, room_id: String) -> Result<VoiceState, DaemonError> {
        let (st, _) = self
            .publish_local_voice_state(room_id, false, false, false, false)
            .await?;
        Ok(st)
    }

    /// Leaves whichever voice room the active profile is currently in (if any) and broadcasts
    /// both `VoiceState { active: false }` and immediate `call_leave` signals to peers.
    pub async fn leave_active_voice_now(&mut self) -> bool {
        let active_room = self.profiles.active_session().and_then(|s| {
            let my_id = s.identity.rune_id();
            self.voice_tracker
                .latest_for_user(&my_id)
                .filter(|st| st.active)
                .map(|st| st.room_id.clone())
        });
        let Some(room_id) = active_room else {
            return false;
        };
        let _ = self.leave_voice(room_id).await;
        true
    }

    pub(super) async fn publish_local_voice_state(
        &mut self,
        room_id: String,
        active: bool,
        muted: bool,
        deafened: bool,
        screen_sharing: bool,
    ) -> Result<(VoiceState, bool), DaemonError> {
        let now = unix_now();
        let (my_id, next_seq) = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            let my_id = s.identity.rune_id();
            let known_max = self
                .voice_tracker
                .latest_for_user(&my_id)
                .map(|v| v.session_seq)
                .unwrap_or(0);
            (my_id, self.voice_session_seq.max(known_max).saturating_add(1))
        };
        // Snapshot peers currently in this room BEFORE applying `active = false` so we can
        // immediately notify them with a `call_leave` signal even on abrupt app close!
        let mut notify_leave_peers: BTreeSet<RuneId> = BTreeSet::new();
        if !active {
            for st in self.voice_tracker.active_in_room(&room_id) {
                if st.rune_id != my_id {
                    notify_leave_peers.insert(st.rune_id);
                }
            }
            if let Some(rest) = room_id.strip_prefix("voice:dm:") {
                for part in rest.split(':') {
                    if let Ok(pk) = rune_proto::PublicKeyBytes::from_hex(part) {
                        let candidate = RuneId(pk);
                        if candidate != my_id {
                            notify_leave_peers.insert(candidate);
                        }
                    }
                }
            }
        }

        self.voice_session_seq = next_seq;
        let state = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            sign_voice_state(
                &s.device,
                s.device_cert.clone(),
                room_id,
                next_seq,
                active,
                muted,
                deafened,
                screen_sharing,
                now,
            )?
        };
        let outcome = self.voice_tracker.apply(state.clone())?;
        let transferred = outcome == VoiceStateOutcome::TransferredFromOtherDevice;

        // 1. Publish signed VoiceState (and instant `call_leave` signals on disconnect) in
        //    parallel across all candidate voice signaling nodes FIRST so slow/offline QUIC peers
        //    NEVER stall or time out call exit during window close!
        let voice_nodes_all = self.resolve_voice_nodes(&state.room_id);
        let voice_nodes_healthy: Vec<NodeEndpoint> = voice_nodes_all
            .iter()
            .filter(|n| !self.node_client.is_in_backoff(n))
            .cloned()
            .collect();
        let voice_nodes = if voice_nodes_healthy.is_empty() {
            voice_nodes_all
        } else {
            voice_nodes_healthy
        };
        if !voice_nodes.is_empty()
            && let Some(id_bytes) = self
                .profiles
                .active_session()
                .map(|s| s.identity.to_secret_bytes())
        {
            let client = self.node_client.clone();
            let st_clone = state.clone();
            let state_futs = voice_nodes.iter().cloned().map(|node| {
                let c = client.clone();
                let st = st_clone.clone();
                let id_copy = IdentityKeyPair::from_secret_bytes(id_bytes);
                async move {
                    let res = tokio::time::timeout(
                        Duration::from_millis(1600),
                        c.post_voice_state(&node, &id_copy, &st, None),
                    )
                    .await;
                    if res.is_err() {
                        c.note_timeout_for_node(&node);
                    }
                    res
                }
            });

            let leave_signal_plain = r#"{"kind":"call_leave"}"#;
            let mut signal_futs = Vec::new();
            if !active && !notify_leave_peers.is_empty() {
                for peer in &notify_leave_peers {
                    let target_keys = self.cached_peer_x25519_keys_sync(peer);
                    let Ok(sealed_leave) = self.encrypt_call_signal_required(
                        &state.room_id,
                        peer,
                        &target_keys,
                        leave_signal_plain,
                    ) else {
                        continue;
                    };
                    for node in &voice_nodes {
                        let c = client.clone();
                        let n = node.clone();
                        let rid = state.room_id.clone();
                        let target = *peer;
                        let sig_wire = sealed_leave.clone();
                        let id_copy = IdentityKeyPair::from_secret_bytes(id_bytes);
                        signal_futs.push(async move {
                            let _ = tokio::time::timeout(
                                Duration::from_millis(1500),
                                c.post_call_signal(&n, &id_copy, &rid, &target, &sig_wire),
                            )
                            .await;
                        });
                    }
                }
            }

            let (state_results, _) = tokio::join!(join_all(state_futs), join_all(signal_futs));
            for res in state_results {
                let Ok(node_res) = res else { continue };
                if let Err(DaemonError::AccountTombstoned) =
                    self.handle_node_result(node_res).await
                {
                    return Err(DaemonError::AccountTombstoned);
                }
            }
        }

        // 2. Best-effort direct P2P broadcast ONLY when IP-protection relay-only mode is disabled.
        if !self.hide_ip_relay_only {
            let peers: Vec<RuneId> = self.peer_addrs.keys().copied().collect();
            if !peers.is_empty() {
                let _ = tokio::time::timeout(Duration::from_millis(450), async {
                    for peer in peers {
                        let _ = self
                            .send_peer_chat_control(
                                &peer,
                                PeerChatControlKind::VoiceStateUpdate(Box::new(state.clone())),
                            )
                            .await;
                    }
                })
                .await;
            }
        }

        if active {
            self.active_voice_room = Some(state.room_id.clone());
        } else if self.active_voice_room.as_deref() == Some(state.room_id.as_str()) {
            self.active_voice_room = None;
        }
        self.sync_node_ws_subscriptions();

        let _ = self.events_tx.send(DaemonEvent::VoiceStateUpdated {
            state: state.clone(),
            transferred_from_other_device: transferred,
        });
        Ok((state, transferred))
    }

    pub(super) fn resolve_voice_nodes(&self, room_id: &str) -> Vec<NodeEndpoint> {
        let Some(s) = self.profiles.active_session() else {
            return Vec::new();
        };
        let has_loopback_test_node = s.social_graph.known_nodes.iter().any(is_loopback_node);
        let mut nodes = Vec::new();
        let mut push_unique = |ep: NodeEndpoint| {
            if !nodes.iter().any(|n: &NodeEndpoint| n.node_id == ep.node_id) {
                nodes.push(ep);
            }
        };
        if let Some(rest) = room_id.strip_prefix("voice:guild:")
            && let Some((guild_hex, _)) = rest.split_once(':')
            && let Ok(pk) = rune_proto::PublicKeyBytes::from_hex(guild_hex)
            && let Some(rec) = s.social_graph.guilds.get(&GuildId(pk))
        {
            push_unique(rec.primary_node.clone());
            for b in &rec.backup_nodes {
                push_unique(b.clone());
            }
        }
        if let Some(rest) = room_id.strip_prefix("voice:group:")
            && let Ok(pk) = rune_proto::PublicKeyBytes::from_hex(rest)
            && let Some(rec) = s.social_graph.groups.get(&GroupId(pk))
            && let Some(ep) = &rec.primary_node
        {
            push_unique(ep.clone());
        }
        if let Some(rest) = room_id.strip_prefix("voice:dm:") {
            // Include specific friend routing hints ONLY when the DM room ID explicitly identifies
            // a peer or chat_id (NEVER spray random `voice:dm:call-<hex>` rooms to unrelated friends!).
            for part in rest.split(':') {
                if let Ok(pk) = rune_proto::PublicKeyBytes::from_hex(part) {
                    let rid = RuneId(pk);
                    if let Some(f) = s.social_graph.friends.get(&rid) {
                        for h in &f.routing_hints {
                            push_unique(h.clone());
                        }
                    }
                } else if let Ok(cid) = Uuid::parse_str(part)
                    && let Some(dm) = s.social_graph.dm_chats.get(&ChatId(cid))
                    && let Some(f) = s.social_graph.friends.get(&dm.peer)
                {
                    for h in &f.routing_hints {
                        push_unique(h.clone());
                    }
                }
            }
        }
        for n in s.social_graph.known_nodes.iter().filter(|n| !is_loopback_node(n)) {
            push_unique(n.clone());
        }
        drop(push_unique);
        if !has_loopback_test_node && nodes.is_empty() {
            // Zero-config fallback ONLY when no private/external nodes are configured.
            nodes.push(default_community_public_node());
        }
        if nodes.is_empty() {
            for n in &s.social_graph.known_nodes {
                if !nodes.iter().any(|x| x.node_id == n.node_id) {
                    nodes.push(n.clone());
                }
            }
        }
        nodes
    }

    /// Fetches all active verified `VoiceState` participants across all voice channels of `guild_id`.
    pub async fn sync_guild_voice_states(
        &mut self,
        guild_id: &GuildId,
    ) -> Result<Vec<VoiceState>, DaemonError> {
        let node = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            s.social_graph
                .guilds
                .get(guild_id)
                .map(|g| g.primary_node.clone())
                .ok_or_else(|| DaemonError::InvalidState("not in guild".into()))?
        };
        let res = {
            let s = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?;
            self.node_client
                .get_guild_voice_states(&node, &s.identity, guild_id)
                .await
        };
        let raw_states = match self.handle_node_result(res).await {
            Ok(states) => states,
            Err(DaemonError::RemoteNode {
                status: 404 | 405 | 501,
                ..
            }) => return Ok(Vec::new()),
            Err(e) => return Err(e),
        };
        let mut verified = Vec::with_capacity(raw_states.len());
        for st in raw_states {
            if verify_voice_state(&st).is_ok() {
                let _ = self.voice_tracker.apply(st.clone());
                verified.push(st);
            }
        }
        Ok(verified)
    }

    /// Fetches all active verified `VoiceState` participants inside a specific room (`voice:dm:...` / `voice:group:...` / `voice:guild:...`).
    pub async fn sync_room_voice_states(
        &mut self,
        room_id: &str,
        preferred_node: Option<NodeEndpoint>,
    ) -> Result<Vec<VoiceState>, DaemonError> {
        let mut nodes = Vec::new();
        if let Some(n) = preferred_node {
            nodes.push(n);
        }
        for n in self.resolve_voice_nodes(room_id) {
            if !nodes.iter().any(|x| x.node_id == n.node_id) {
                nodes.push(n);
            }
        }
        let id_bytes = self
            .profiles
            .active_session()
            .ok_or(DaemonError::ProfileLocked)?
            .identity
            .to_secret_bytes();
        let client = self.node_client.clone();
        let room_owned = room_id.to_string();
        let futs = nodes.into_iter().map(|node| {
            let c = client.clone();
            let rid = room_owned.clone();
            let id_copy = IdentityKeyPair::from_secret_bytes(id_bytes);
            async move {
                tokio::time::timeout(
                    Duration::from_secs(3),
                    c.get_room_voice_states(&node, &id_copy, &rid),
                )
                .await
            }
        });
        let mut by_user: HashMap<RuneId, VoiceState> = HashMap::new();
        for res in join_all(futs).await {
            let Ok(node_res) = res else { continue };
            match self.handle_node_result(node_res).await {
                Ok(list) => {
                    for st in list {
                        if verify_voice_state(&st).is_ok() {
                            let _ = self.voice_tracker.apply(st.clone());
                            by_user
                                .entry(st.rune_id)
                                .and_modify(|cur| {
                                    if st.session_seq >= cur.session_seq {
                                        *cur = st.clone();
                                    }
                                })
                                .or_insert(st);
                        }
                    }
                }
                Err(DaemonError::AccountTombstoned) => return Err(DaemonError::AccountTombstoned),
                Err(_) => continue,
            }
        }
        Ok(by_user.into_values().collect())
    }

    /// Sends an ephemeral WebRTC SDP/ICE or call-invite packet strictly via RAM-only node signaling
    /// (fanned out in parallel across all shared/routing-hint/fallback nodes!).
    pub async fn send_call_signal(
        &mut self,
        room_id: String,
        target: RuneId,
        signal_json: String,
        preferred_node: Option<NodeEndpoint>,
    ) -> Result<(), DaemonError> {
        let mut nodes = Vec::new();
        if let Some(n) = preferred_node {
            nodes.push(n);
        }
        for n in self.resolve_voice_nodes(&room_id) {
            if !nodes.iter().any(|x| x.node_id == n.node_id) {
                nodes.push(n);
            }
        }
        if let Some(s) = self.profiles.active_session()
            && let Some(f) = s.social_graph.friends.get(&target)
        {
            for h in &f.routing_hints {
                if !nodes.iter().any(|x| x.node_id == h.node_id) {
                    nodes.push(h.clone());
                }
            }
        }
        if nodes.is_empty() {
            return Err(DaemonError::Network("no connected node available for call signaling".into()));
        }
        let mut target_keys = self.cached_peer_x25519_keys_sync(&target);
        if target_keys.is_empty() {
            // Resolve verified target X25519 device keys from `UserProfileCard` or live `VoiceState`
            // so even non-friend guild voice calls are ALWAYS strictly E2EE!
            for n in nodes.iter().take(4) {
                if let Ok(Ok(Some(card))) = tokio::time::timeout(
                    Duration::from_millis(1200),
                    self.fetch_user_profile(n, &target),
                )
                .await
                {
                    self.cache_peer_profile_keys(&card);
                    target_keys = self.cached_peer_x25519_keys_sync(&target);
                    if !target_keys.is_empty() {
                        break;
                    }
                }
            }
        }
        if target_keys.is_empty() {
            let id_bytes_probe = self
                .profiles
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?
                .identity
                .to_secret_bytes();
            for n in nodes.iter().take(4) {
                let id_copy = IdentityKeyPair::from_secret_bytes(id_bytes_probe);
                if let Ok(Ok(states)) = tokio::time::timeout(
                    Duration::from_millis(1200),
                    self.node_client.get_room_voice_states(n, &id_copy, &room_id),
                )
                .await
                {
                    for st in states {
                        if verify_voice_state(&st).is_ok() {
                            self.cache_voice_state_key(&st);
                        }
                    }
                    target_keys = self.cached_peer_x25519_keys_sync(&target);
                    if !target_keys.is_empty() {
                        break;
                    }
                }
            }
        }
        let wire_signal_json =
            self.encrypt_call_signal_required(&room_id, &target, &target_keys, &signal_json)?;
        let id_bytes = self
            .profiles
            .active_session()
            .ok_or(DaemonError::ProfileLocked)?
            .identity
            .to_secret_bytes();
        let client = self.node_client.clone();
        let futs = nodes.into_iter().map(|node| {
            let c = client.clone();
            let rid = room_id.clone();
            let sig = wire_signal_json.clone();
            let id_copy = IdentityKeyPair::from_secret_bytes(id_bytes);
            async move {
                tokio::time::timeout(
                    Duration::from_secs(3),
                    c.post_call_signal(&node, &id_copy, &rid, &target, &sig),
                )
                .await
            }
        });
        let mut delivered_any = false;
        let mut last_err = None;
        for res in join_all(futs).await {
            let Ok(node_res) = res else { continue };
            match self.handle_node_result(node_res).await {
                Ok(()) => delivered_any = true,
                Err(DaemonError::AccountTombstoned) => return Err(DaemonError::AccountTombstoned),
                Err(e) => last_err = Some(e),
            }
        }
        if delivered_any {
            return Ok(());
        }
        Err(last_err.unwrap_or_else(|| DaemonError::Network("failed to deliver call signal".into())))
    }

    /// Fetches ephemeral STUN/TURN ICE server credentials from reachable `rune-node`s using a
    /// fast `FuturesUnordered` race (so one dead/unreachable node NEVER stalls calls), falls back
    /// to the community public node if no non-loopback TURN was found, and sorts publicly routable
    /// TURN servers ahead of RFC1918 / Tailscale (`100.64.0.0/10`) relays.
    pub async fn fetch_voice_ice_servers_fast(
        prep: PreparedCallSignalPoll,
    ) -> Vec<IceServerCredential> {
        use futures_util::stream::{FuturesUnordered, StreamExt};

        fn is_turn_cred(entry: &IceServerCredential) -> bool {
            entry.urls.iter().any(|u| {
                let lower = u.to_ascii_lowercase();
                lower.starts_with("turn:") || lower.starts_with("turns:")
            })
        }

        fn is_private_ice_entry(entry: &IceServerCredential) -> bool {
            let Some(first) = entry.urls.first() else {
                return false;
            };
            let after_scheme = first
                .split_once(':')
                .map(|(_, rest)| rest)
                .unwrap_or(first.as_str());
            let host_port = after_scheme.split('?').next().unwrap_or(after_scheme);
            let host = if let Some(rest) = host_port.strip_prefix('[') {
                rest.split(']').next().unwrap_or(rest)
            } else {
                host_port.split(':').next().unwrap_or(host_port)
            };
            let Ok(ip) = host.parse::<std::net::IpAddr>() else {
                return false;
            };
            match ip.to_canonical() {
                std::net::IpAddr::V4(v4) => {
                    let [a, b, _, _] = v4.octets();
                    let is_cgnat = a == 100 && (b & 0b1100_0000) == 64;
                    v4.is_private() || v4.is_loopback() || v4.is_link_local() || is_cgnat
                }
                std::net::IpAddr::V6(v6) => {
                    let seg0 = v6.segments()[0];
                    let is_ula = (seg0 & 0xfe00) == 0xfc00;
                    v6.is_loopback() || is_ula
                }
            }
        }

        let has_loopback_test_node = prep.nodes.iter().any(is_loopback_node);
        let active_nodes: Vec<_> = prep
            .nodes
            .iter()
            .filter(|n| !prep.node_client.is_in_backoff(n))
            .cloned()
            .collect();
        let target_nodes = if active_nodes.is_empty() {
            prep.nodes.clone()
        } else {
            active_nodes
        };
        let queried_ids: BTreeSet<_> = target_nodes.iter().map(|n| n.node_id).collect();

        let mut in_flight: FuturesUnordered<_> = target_nodes
            .into_iter()
            .map(|n| {
                let c = prep.node_client.clone();
                let rid = prep.room_id.clone();
                let id_copy = IdentityKeyPair::from_secret_bytes(prep.identity_secret);
                async move {
                    let res = tokio::time::timeout(
                        Duration::from_millis(1200),
                        c.get_voice_ice_servers(&n, &id_copy, rid.as_deref(), None),
                    )
                    .await;
                    if res.is_err() {
                        c.note_timeout_for_node(&n);
                    }
                    res
                }
            })
            .collect();

        let mut servers = Vec::new();
        let mut seen = BTreeSet::new();
        let mut first_turn_deadline: Option<tokio::time::Instant> = None;

        loop {
            let next_res = if let Some(deadline) = first_turn_deadline {
                match tokio::time::timeout_at(deadline, in_flight.next()).await {
                    Ok(Some(res)) => res,
                    Ok(None) | Err(_) => break,
                }
            } else {
                match in_flight.next().await {
                    Some(res) => res,
                    None => break,
                }
            };
            if let Ok(Ok(list)) = next_res {
                for entry in list {
                    let key = entry.urls.join(",");
                    if !key.is_empty() && seen.insert(key) {
                        if first_turn_deadline.is_none() && is_turn_cred(&entry) {
                            // Once a working TURN server responded, wait at most 350ms for faster
                            // peers so one unreachable/dead node NEVER stalls call setup!
                            first_turn_deadline =
                                Some(tokio::time::Instant::now() + Duration::from_millis(350));
                        }
                        servers.push(entry);
                    }
                }
            }
        }
        // Drain any remaining slow futures in the background so backoff notes still apply cleanly.
        if !in_flight.is_empty() {
            tokio::spawn(async move {
                while in_flight.next().await.is_some() {}
            });
        }

        // If no TURN relay was returned by configured nodes (e.g. private LAN/Tailscale node has
        // TURN disabled or unreachable over Wi-Fi), fall back to the public community TURN node.
        let has_any_turn = servers.iter().any(is_turn_cred);
        if !has_any_turn && !has_loopback_test_node {
            let comm = default_community_public_node();
            if !queried_ids.contains(&comm.node_id) {
                let id_copy = IdentityKeyPair::from_secret_bytes(prep.identity_secret);
                if let Ok(Ok(list)) = tokio::time::timeout(
                    Duration::from_millis(1200),
                    prep.node_client
                        .get_voice_ice_servers(&comm, &id_copy, prep.room_id.as_deref(), None),
                )
                .await
                {
                    for entry in list {
                        let key = entry.urls.join(",");
                        if !key.is_empty() && seen.insert(key) {
                            servers.push(entry);
                        }
                    }
                }
            }
        }

        // Prioritize publicly routable STUN/TURN servers ahead of RFC1918/Tailscale addresses
        // so internet Wi-Fi NAT calls always allocate on a mutually reachable public TURN first.
        servers.sort_by_key(|entry| (is_private_ice_entry(entry), !is_turn_cred(entry)));
        servers
    }

    /// Fetches ephemeral STUN/TURN ICE server credentials from all reachable `rune-node`s in parallel.
    pub async fn get_voice_ice_servers(
        &self,
        room_id: Option<&str>,
        preferred_node: Option<NodeEndpoint>,
    ) -> Result<Vec<IceServerCredential>, DaemonError> {
        let prep = self.prepare_poll_call_signals(room_id.map(str::to_string), preferred_node)?;
        Ok(Self::fetch_voice_ice_servers_fast(prep).await)
    }

    pub async fn poll_call_signals(
        &mut self,
        room_id: Option<&str>,
        preferred_node: Option<NodeEndpoint>,
    ) -> Result<Vec<CallSignalPacket>, DaemonError> {
        let mut nodes = Vec::new();
        if let Some(n) = preferred_node {
            nodes.push(n);
        }
        if let Some(rid) = room_id {
            for n in self.resolve_voice_nodes(rid) {
                if !nodes.iter().any(|x| x.node_id == n.node_id) {
                    nodes.push(n);
                }
            }
        }
        if let Some(s) = self.profiles.active_session() {
            let has_loopback_test_node = s.social_graph.known_nodes.iter().any(is_loopback_node);
            for g in s.social_graph.guilds.values() {
                if !nodes.iter().any(|x| x.node_id == g.primary_node.node_id) {
                    nodes.push(g.primary_node.clone());
                }
            }
            for f in s.social_graph.friends.values() {
                for h in f.routing_hints.iter().filter(|h| !is_loopback_node(h)) {
                    if !nodes.iter().any(|x| x.node_id == h.node_id) {
                        nodes.push(h.clone());
                    }
                }
            }
            for n in s.social_graph.known_nodes.iter().filter(|n| !is_loopback_node(n)) {
                if !nodes.iter().any(|x| x.node_id == n.node_id) {
                    nodes.push(n.clone());
                }
            }
            if !has_loopback_test_node {
                let comm = default_community_public_node();
                if !nodes.iter().any(|x| x.node_id == comm.node_id) {
                    nodes.push(comm);
                }
            }
            if nodes.is_empty() {
                for n in &s.social_graph.known_nodes {
                    if !nodes.iter().any(|x| x.node_id == n.node_id) {
                        nodes.push(n.clone());
                    }
                }
            }
        }
        let id_bytes = self
            .profiles
            .active_session()
            .ok_or(DaemonError::ProfileLocked)?
            .identity
            .to_secret_bytes();
        let client = self.node_client.clone();
        let room_owned = room_id.map(str::to_string);
        let futs = nodes.into_iter().map(|node| {
            let c = client.clone();
            let rid = room_owned.clone();
            let id_copy = IdentityKeyPair::from_secret_bytes(id_bytes);
            async move {
                tokio::time::timeout(
                    Duration::from_secs(3),
                    c.poll_call_signals(&node, &id_copy, rid.as_deref()),
                )
                .await
            }
        });
        let mut out = Vec::new();
        for res in join_all(futs).await {
            let Ok(node_res) = res else { continue };
            match self.handle_node_result(node_res).await {
                Ok(list) => {
                    for pkt in list {
                        if let Some(opened) = self.decrypt_call_signal_packet(pkt) {
                            out.push(opened);
                        }
                    }
                }
                Err(DaemonError::AccountTombstoned) => return Err(DaemonError::AccountTombstoned),
                Err(_) => continue,
            }
        }
        Ok(out)
    }

    /// Verifies and applies a remote `VoiceState` update (e.g. from another device of our own
    /// account or a room peer), enforcing strictly 1 active device per `RuneId`.
    pub fn apply_remote_voice_state(
        &mut self,
        state: VoiceState,
    ) -> Result<VoiceStateOutcome, DaemonError> {
        let outcome = self.voice_tracker.apply(state.clone())?;
        self.cache_voice_state_key(&state);
        if outcome != VoiceStateOutcome::StaleIgnored {
            let _ = self.events_tx.send(DaemonEvent::VoiceStateUpdated {
                state,
                transferred_from_other_device: outcome
                    == VoiceStateOutcome::TransferredFromOtherDevice,
            });
        }
        Ok(outcome)
    }

    /// Applies an authoritative `VoicePeerDisconnected` notification from `rune-node` (on WS drop,
    /// room switch, or account tombstone) without needing to forge a mutated `VoiceState` signature!
    pub fn apply_voice_peer_disconnected(
        &mut self,
        room_id: &str,
        rune_id: &RuneId,
        device_id: &rune_proto::DeviceId,
        timestamp: i64,
    ) {
        if let Some(inactive_state) =
            self.voice_tracker
                .mark_disconnected(room_id, rune_id, device_id, timestamp)
        {
            let _ = self.events_tx.send(DaemonEvent::VoiceStateUpdated {
                state: inactive_state,
                transferred_from_other_device: false,
            });
        }
    }

}
