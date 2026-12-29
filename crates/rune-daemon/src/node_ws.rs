//! Persistent WebSocket Push Pool (`NodeWsPool`) connecting `rune-daemon` to every active
//! remote `rune-node` `/v1/ws` endpoint.
//!
//! Hardened against:
//! - Watch-channel profile switch worker death (`active_identity` tracking + `is_finished()` pruning)
//! - Secret leakage in `Debug` / RAM (`Zeroize` on drop + redacted `Debug`)
//! - WS auth replay (v2 `nonce` signed under `DOMAIN_NODE_AUTH_V2`)
//! - Dropped bursts (`CoalescingSyncQueue` replaces `try_send(256)`)
//! - Unverified `VoiceStateUpdated` & plaintext `CallSignal` bypass (routed through engine verification/E2EE)

use std::{
    collections::{HashMap, HashSet},
    fmt,
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use futures_util::{SinkExt, StreamExt};
use rune_core::keys::IdentityKeyPair;
use rune_proto::{
    AccountTombstone, CallSignalPacket, DaemonEvent, DeviceId, GuildId, MessageId, NodeEndpoint,
    PublicKeyBytes, RuneId, SignatureBytes, VoiceState,
};
use serde::{Deserialize, Serialize};
use tokio::sync::{RwLock, broadcast, watch};
use tokio_tungstenite::{connect_async, tungstenite::Message as WsMessage};
use zeroize::Zeroize;

use crate::sync_queue::CoalescingSyncQueue;

const DOMAIN_NODE_AUTH_V2: &[u8] = b"rune:v2:node-auth:";
const WS_PING_INTERVAL: Duration = Duration::from_secs(25);
const WS_CONNECT_TIMEOUT: Duration = Duration::from_secs(6);

/// State snapshot watched by every node WebSocket worker so subscriptions stay dynamically synced.
/// Secret key material is redacted in `Debug` and zeroized on drop.
#[derive(Clone, Default)]
pub struct NodeWsDesiredState {
    pub active: bool,
    pub identity_secret: Option<[u8; 32]>,
    pub device_id: String,
    pub invisible: bool,
    pub nodes: Vec<NodeEndpoint>,
    /// Guild IDs grouped by normalized node URL (or subscribed on every node that hosts them).
    pub guilds_by_node: HashMap<String, Vec<GuildId>>,
    /// Peer `RuneId`s whose live online presence & profile updates we subscribe to.
    pub presence_peers: Vec<RuneId>,
    /// Currently joined voice room wire ID (if any).
    pub active_voice_room: Option<String>,
    /// Optional base64url-encoded `NodeAccessTicket` per normalized node URL (for `InviteOnly` nodes).
    pub access_tickets_by_node: HashMap<String, String>,
}

impl fmt::Debug for NodeWsDesiredState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NodeWsDesiredState")
            .field("active", &self.active)
            .field(
                "identity_secret",
                &self.identity_secret.as_ref().map(|_| "[REDACTED]"),
            )
            .field("device_id", &self.device_id)
            .field("invisible", &self.invisible)
            .field("nodes_count", &self.nodes.len())
            .field("active_voice_room", &self.active_voice_room)
            .finish()
    }
}

impl Drop for NodeWsDesiredState {
    fn drop(&mut self) {
        if let Some(ref mut sec) = self.identity_secret {
            sec.zeroize();
        }
    }
}

/// Actions sent from `NodeWsPool` to the background `DaemonEngine` consumer via `CoalescingSyncQueue`.
#[derive(Clone, Debug)]
pub enum NodePushAction {
    DrainP2pInbox,
    EphemeralRelayPacket {
        sender: RuneId,
        payload: Vec<u8>,
        created_at: i64,
    },
    SyncMailbox {
        node: NodeEndpoint,
    },
    SyncGuild {
        guild_id: GuildId,
    },
    EnvelopeDeleted {
        guild_id: GuildId,
        msg_id: MessageId,
        deleted_by: RuneId,
    },
    VoiceStateUpdated {
        state: Box<VoiceState>,
    },
    VoicePeerDisconnected {
        room_id: String,
        rune_id: RuneId,
        device_id: DeviceId,
        timestamp: i64,
    },
    CallSignal {
        packet: CallSignalPacket,
    },
    SyncVault,
    RefreshProfile {
        rune_id: RuneId,
        node: NodeEndpoint,
    },
    AccountTombstone {
        tombstone: AccountTombstone,
    },
    ResyncAll {
        reason: String,
    },
}

#[derive(Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum WsOutMsg {
    Auth {
        pubkey: PublicKeyBytes,
        timestamp: i64,
        nonce: String,
        signature: SignatureBytes,
        #[serde(skip_serializing_if = "Option::is_none")]
        access_ticket: Option<String>,
        device_id: String,
        invisible: bool,
    },
    SubscribeMailbox,
    SubscribeGuild {
        guild_id: GuildId,
    },
    UnsubscribeGuild {
        guild_id: GuildId,
    },
    SubscribeVoiceRoom {
        room_id: String,
    },
    UnsubscribeVoiceRoom {
        room_id: String,
    },
    SubscribePresence {
        peers: Vec<RuneId>,
    },
    SetPresence {
        invisible: bool,
    },
    Ping,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum WsInEvent {
    Authenticated {
        #[allow(dead_code)]
        rune_id: RuneId,
    },
    Subscribed {
        #[allow(dead_code)]
        topic: String,
    },
    Unsubscribed {
        #[allow(dead_code)]
        topic: String,
    },
    GuildConfigUpdated {
        guild_id: GuildId,
        #[allow(dead_code)]
        version: u64,
    },
    Envelope {
        envelope: rune_proto::Envelope,
    },
    EnvelopeDeleted {
        guild_id: GuildId,
        msg_id: MessageId,
        deleted_by: RuneId,
    },
    MailboxMessage {
        #[allow(dead_code)]
        recipient: RuneId,
    },
    EphemeralRelayPacket {
        sender: RuneId,
        payload: Vec<u8>,
        created_at: i64,
    },
    CallSignal {
        packet: CallSignalPacket,
    },
    VoiceStateUpdated {
        state: Box<VoiceState>,
    },
    VoicePeerDisconnected {
        room_id: String,
        rune_id: RuneId,
        device_id: DeviceId,
        timestamp: i64,
    },
    PresenceChanged {
        rune_id: RuneId,
        online: bool,
    },
    ProfileUpdated {
        rune_id: RuneId,
        #[allow(dead_code)]
        version: u64,
    },
    KnockUpdated {
        guild_id: GuildId,
        #[allow(dead_code)]
        applicant: RuneId,
    },
    VaultUpdated {
        #[allow(dead_code)]
        owner: RuneId,
        #[allow(dead_code)]
        version: u64,
    },
    AccountTombstone {
        tombstone: AccountTombstone,
    },
    ResyncRequired {
        topic: String,
    },
    Pong,
    Error {
        #[allow(dead_code)]
        code: String,
        #[allow(dead_code)]
        message: String,
    },
}

/// Lock-free manager of persistent per-node WebSocket push workers.
#[derive(Clone)]
pub struct NodeWsPool {
    state_tx: watch::Sender<NodeWsDesiredState>,
    online_by_node: Arc<RwLock<HashMap<String, HashSet<RuneId>>>>,
    connected_nodes: Arc<RwLock<HashSet<String>>>,
}

impl NodeWsPool {
    pub fn spawn(
        events_tx: broadcast::Sender<DaemonEvent>,
        sync_queue: CoalescingSyncQueue,
    ) -> Self {
        let (state_tx, state_rx) = watch::channel(NodeWsDesiredState::default());
        let online_by_node: Arc<RwLock<HashMap<String, HashSet<RuneId>>>> =
            Arc::new(RwLock::new(HashMap::new()));
        let connected_nodes: Arc<RwLock<HashSet<String>>> = Arc::new(RwLock::new(HashSet::new()));

        let online_clone = Arc::clone(&online_by_node);
        let conn_clone = Arc::clone(&connected_nodes);
        tokio::spawn(async move {
            supervisor_loop(state_rx, events_tx, sync_queue, online_clone, conn_clone).await;
        });

        Self {
            state_tx,
            online_by_node,
            connected_nodes,
        }
    }

    pub fn update_state(&self, next: NodeWsDesiredState) {
        let _ = self.state_tx.send(next);
    }

    pub async fn clear(&self) {
        let _ = self.state_tx.send(NodeWsDesiredState::default());
        self.online_by_node.write().await.clear();
        self.connected_nodes.write().await.clear();
    }

    /// Returns `true` if at least one remote node WebSocket push stream is currently connected.
    pub async fn has_active_connection(&self) -> bool {
        !self.connected_nodes.read().await.is_empty()
    }

    /// Lock-free union of all peers currently reported online across connected node WebSockets.
    pub async fn online_peers_snapshot(&self) -> Vec<RuneId> {
        let map = self.online_by_node.read().await;
        let mut out: HashSet<RuneId> = HashSet::new();
        for set in map.values() {
            out.extend(set.iter().copied());
        }
        out.into_iter().collect()
    }
}

pub fn normalize_node_url(raw: &str) -> String {
    raw.trim().trim_end_matches('/').to_ascii_lowercase()
}

fn to_ws_url(api_url: &str) -> Option<String> {
    let trimmed = api_url.trim().trim_end_matches('/');
    if let Some(rest) = trimmed.strip_prefix("https://") {
        Some(format!("wss://{rest}/v1/ws"))
    } else {
        trimmed
            .strip_prefix("http://")
            .map(|rest| format!("ws://{rest}/v1/ws"))
    }
}

fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn build_ws_auth_msg(
    secret: &[u8; 32],
    device_id: String,
    invisible: bool,
    access_ticket: Option<String>,
) -> WsOutMsg {
    let identity = IdentityKeyPair::from_secret_bytes(*secret);
    let ts = unix_now();
    let nonce = uuid::Uuid::new_v4().simple().to_string();
    let body_hash = rune_proto::Hash32::blake3(&[]);
    let mut msg = Vec::with_capacity(DOMAIN_NODE_AUTH_V2.len() + nonce.len() + 64);
    msg.extend_from_slice(DOMAIN_NODE_AUTH_V2);
    msg.extend_from_slice(b"WS\n/v1/ws\n");
    msg.extend_from_slice(&ts.to_le_bytes());
    msg.push(b'\n');
    msg.extend_from_slice(nonce.as_bytes());
    msg.push(b'\n');
    msg.extend_from_slice(body_hash.as_bytes());
    let signature = identity.sign(&msg);
    WsOutMsg::Auth {
        pubkey: identity.public_key(),
        timestamp: ts,
        nonce,
        signature,
        access_ticket,
        device_id,
        invisible,
    }
}

async fn supervisor_loop(
    mut state_rx: watch::Receiver<NodeWsDesiredState>,
    events_tx: broadcast::Sender<DaemonEvent>,
    sync_queue: CoalescingSyncQueue,
    online_by_node: Arc<RwLock<HashMap<String, HashSet<RuneId>>>>,
    connected_nodes: Arc<RwLock<HashSet<String>>>,
) {
    let mut workers: HashMap<String, tokio::task::JoinHandle<()>> = HashMap::new();
    let mut active_identity: Option<[u8; 32]> = None;

    loop {
        let snapshot = state_rx.borrow_and_update().clone();
        let next_identity = if snapshot.active {
            snapshot.identity_secret
        } else {
            None
        };

        // If profile switched or locked, IMMEDIATELY abort every existing worker so we never keep
        // dead or previous-account handles alive when `watch` collapses lock -> unlock transitions!
        if next_identity != active_identity {
            for (_, h) in workers.drain() {
                h.abort();
            }
            online_by_node.write().await.clear();
            connected_nodes.write().await.clear();
            if let Some(ref mut old_sec) = active_identity {
                old_sec.zeroize();
            }
            active_identity = next_identity;
        }

        // Prune any worker that exited early so it is respawned cleanly.
        workers.retain(|_, h| !h.is_finished());

        let desired_nodes: HashMap<String, NodeEndpoint> = if snapshot.active
            && snapshot.identity_secret.is_some()
        {
            snapshot
                .nodes
                .iter()
                .filter_map(|ep| {
                    let raw = ep.api_url.as_deref()?;
                    let norm = normalize_node_url(raw);
                    if norm.is_empty() || to_ws_url(raw).is_none() {
                        return None;
                    }
                    Some((norm, ep.clone()))
                })
                .collect()
        } else {
            HashMap::new()
        };

        // Abort workers for removed nodes or locked session.
        let to_stop: Vec<String> = workers
            .keys()
            .filter(|k| !desired_nodes.contains_key(*k))
            .cloned()
            .collect();
        for norm in to_stop {
            if let Some(h) = workers.remove(&norm) {
                h.abort();
            }
            online_by_node.write().await.remove(&norm);
            connected_nodes.write().await.remove(&norm);
        }

        // Spawn workers for newly added nodes (or ones whose previous handle finished).
        for (norm, ep) in desired_nodes {
            if workers.contains_key(&norm) {
                continue;
            }
            let rx = state_rx.clone();
            let ev_tx = events_tx.clone();
            let queue = sync_queue.clone();
            let online_ref = Arc::clone(&online_by_node);
            let conn_ref = Arc::clone(&connected_nodes);
            let norm_clone = norm.clone();
            let handle = tokio::spawn(async move {
                node_ws_worker(norm_clone, ep, rx, ev_tx, queue, online_ref, conn_ref).await;
            });
            workers.insert(norm, handle);
        }

        if state_rx.changed().await.is_err() {
            break;
        }
    }

    if let Some(ref mut old_sec) = active_identity {
        old_sec.zeroize();
    }
    for (_, h) in workers {
        h.abort();
    }
}

async fn emit_presence_union(
    online_by_node: &Arc<RwLock<HashMap<String, HashSet<RuneId>>>>,
    events_tx: &broadcast::Sender<DaemonEvent>,
) {
    let map = online_by_node.read().await;
    let mut union: HashSet<RuneId> = HashSet::new();
    for set in map.values() {
        union.extend(set.iter().copied());
    }
    let _ = events_tx.send(DaemonEvent::PeerPresence {
        online: union.into_iter().collect(),
    });
}

async fn interruptible_backoff(
    backoff_ms: u64,
    state_rx: &mut watch::Receiver<NodeWsDesiredState>,
    expected_secret: &[u8; 32],
) -> bool {
    tokio::select! {
        _ = tokio::time::sleep(Duration::from_millis(backoff_ms)) => true,
        res = state_rx.changed() => {
            if res.is_err() {
                return false;
            }
            let s = state_rx.borrow();
            s.active && s.identity_secret.as_ref() == Some(expected_secret)
        }
    }
}

async fn node_ws_worker(
    norm_url: String,
    node: NodeEndpoint,
    mut state_rx: watch::Receiver<NodeWsDesiredState>,
    events_tx: broadcast::Sender<DaemonEvent>,
    sync_queue: CoalescingSyncQueue,
    online_by_node: Arc<RwLock<HashMap<String, HashSet<RuneId>>>>,
    connected_nodes: Arc<RwLock<HashSet<String>>>,
) {
    let Some(ws_url) = node.api_url.as_deref().and_then(to_ws_url) else {
        return;
    };

    let mut backoff_ms: u64 = 1000;
    let mut has_connected_before = false;

    loop {
        let initial = state_rx.borrow().clone();
        let Some(secret) = initial.identity_secret else {
            return;
        };
        if !initial.active {
            return;
        }

        let conn_res = tokio::time::timeout(WS_CONNECT_TIMEOUT, connect_async(&ws_url)).await;
        let Ok(Ok((ws_stream, _))) = conn_res else {
            connected_nodes.write().await.remove(&norm_url);
            if !interruptible_backoff(backoff_ms, &mut state_rx, &secret).await {
                return;
            }
            backoff_ms = (backoff_ms.saturating_mul(2)).min(15_000);
            continue;
        };

        backoff_ms = 1000;
        let (mut ws_tx, mut ws_rx) = ws_stream.split();

        // 1. Authenticate immediately with replay-protected v2 WS auth (+ optional InviteOnly access_ticket)
        let ticket_opt = initial.access_tickets_by_node.get(&norm_url).cloned();
        let auth_msg = build_ws_auth_msg(
            &secret,
            initial.device_id.clone(),
            initial.invisible,
            ticket_opt,
        );
        let Ok(auth_txt) = serde_json::to_string(&auth_msg) else {
            return;
        };
        if ws_tx.send(WsMessage::Text(auth_txt.into())).await.is_err() {
            continue;
        }

        // Wait up to 5s for `Authenticated` (also honor `AccountTombstone` during handshake!)
        let authed = match tokio::time::timeout(Duration::from_secs(5), ws_rx.next()).await {
            Ok(Some(Ok(WsMessage::Text(txt)))) => match serde_json::from_str::<WsInEvent>(&txt) {
                Ok(WsInEvent::Authenticated { .. }) => true,
                Ok(WsInEvent::AccountTombstone { tombstone }) => {
                    sync_queue
                        .push(NodePushAction::AccountTombstone { tombstone })
                        .await;
                    return;
                }
                _ => false,
            },
            _ => false,
        };
        if !authed {
            if !interruptible_backoff(backoff_ms, &mut state_rx, &secret).await {
                return;
            }
            backoff_ms = (backoff_ms.saturating_mul(2)).min(15_000);
            continue;
        }

        connected_nodes.write().await.insert(norm_url.clone());

        // Subscribe to personal mailbox + relay + call signals immediately
        if let Ok(t) = serde_json::to_string(&WsOutMsg::SubscribeMailbox) {
            let _ = ws_tx.send(WsMessage::Text(t.into())).await;
        }

        // Track active subscriptions on this socket so we only send deltas on state updates!
        let mut sub_guilds: HashSet<GuildId> = HashSet::new();
        let mut sub_voice_room: Option<String> = None;
        let mut sub_peers: Vec<RuneId> = Vec::new();
        let mut cur_invisible = initial.invisible;

        let sync_subs = |desired: &NodeWsDesiredState,
                         sub_guilds: &mut HashSet<GuildId>,
                         sub_voice_room: &mut Option<String>,
                         sub_peers: &mut Vec<RuneId>,
                         cur_invisible: &mut bool|
         -> Vec<WsOutMsg> {
            let mut out = Vec::new();
            if desired.invisible != *cur_invisible {
                *cur_invisible = desired.invisible;
                out.push(WsOutMsg::SetPresence {
                    invisible: desired.invisible,
                });
            }
            let want_guilds: HashSet<GuildId> = desired
                .guilds_by_node
                .get(&norm_url)
                .map(|v| v.iter().copied().collect())
                .unwrap_or_default();
            for g in sub_guilds.difference(&want_guilds).copied().collect::<Vec<_>>() {
                sub_guilds.remove(&g);
                out.push(WsOutMsg::UnsubscribeGuild { guild_id: g });
            }
            for g in want_guilds.difference(sub_guilds).copied().collect::<Vec<_>>() {
                sub_guilds.insert(g);
                out.push(WsOutMsg::SubscribeGuild { guild_id: g });
            }
            if desired.active_voice_room != *sub_voice_room {
                if let Some(old_r) = sub_voice_room.take() {
                    out.push(WsOutMsg::UnsubscribeVoiceRoom { room_id: old_r });
                }
                if let Some(new_r) = desired.active_voice_room.clone() {
                    *sub_voice_room = Some(new_r.clone());
                    out.push(WsOutMsg::SubscribeVoiceRoom { room_id: new_r });
                }
            }
            if desired.presence_peers != *sub_peers {
                *sub_peers = desired.presence_peers.clone();
                out.push(WsOutMsg::SubscribePresence {
                    peers: sub_peers.clone(),
                });
            }
            out
        };

        for m in sync_subs(
            &initial,
            &mut sub_guilds,
            &mut sub_voice_room,
            &mut sub_peers,
            &mut cur_invisible,
        ) {
            if let Ok(t) = serde_json::to_string(&m) {
                let _ = ws_tx.send(WsMessage::Text(t.into())).await;
            }
        }

        // On reconnect (after first connect), trigger a lossless catch-up reconcile!
        if has_connected_before {
            sync_queue
                .push(NodePushAction::SyncMailbox { node: node.clone() })
                .await;
            for gid in &sub_guilds {
                sync_queue.push(NodePushAction::SyncGuild { guild_id: *gid }).await;
            }
        }
        has_connected_before = true;

        let mut ping_iv = tokio::time::interval(WS_PING_INTERVAL);
        ping_iv.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        ping_iv.tick().await;

        'conn: loop {
            tokio::select! {
                _ = ping_iv.tick() => {
                    if let Ok(t) = serde_json::to_string(&WsOutMsg::Ping)
                        && ws_tx.send(WsMessage::Text(t.into())).await.is_err()
                    {
                        break 'conn;
                    }
                }
                changed = state_rx.changed() => {
                    if changed.is_err() {
                        return;
                    }
                    let next = state_rx.borrow().clone();
                    if !next.active || next.identity_secret != Some(secret) {
                        let _ = ws_tx.close().await;
                        return;
                    }
                    for m in sync_subs(&next, &mut sub_guilds, &mut sub_voice_room, &mut sub_peers, &mut cur_invisible) {
                        if let Ok(t) = serde_json::to_string(&m)
                            && ws_tx.send(WsMessage::Text(t.into())).await.is_err()
                        {
                            break 'conn;
                        }
                    }
                }
                frame_opt = ws_rx.next() => {
                    let Some(Ok(frame)) = frame_opt else {
                        break 'conn;
                    };
                    match frame {
                        WsMessage::Ping(payload) => {
                            let _ = ws_tx.send(WsMessage::Pong(payload)).await;
                        }
                        WsMessage::Close(_) => break 'conn,
                        WsMessage::Text(txt) => {
                            let Ok(ev) = serde_json::from_str::<WsInEvent>(&txt) else {
                                continue;
                            };
                            match ev {
                                // Route CallSignal & VoiceStateUpdated through DaemonEngine for
                                // E2EE decryption, signature verification & multi-device transfer!
                                WsInEvent::CallSignal { packet } => {
                                    sync_queue.push(NodePushAction::CallSignal { packet }).await;
                                }
                                WsInEvent::VoiceStateUpdated { state } => {
                                    sync_queue
                                        .push(NodePushAction::VoiceStateUpdated { state })
                                        .await;
                                }
                                WsInEvent::VoicePeerDisconnected {
                                    room_id,
                                    rune_id,
                                    device_id,
                                    timestamp,
                                } => {
                                    sync_queue
                                        .push(NodePushAction::VoicePeerDisconnected {
                                            room_id,
                                            rune_id,
                                            device_id,
                                            timestamp,
                                        })
                                        .await;
                                }
                                WsInEvent::PresenceChanged { rune_id, online } => {
                                    {
                                        let mut map = online_by_node.write().await;
                                        let entry = map.entry(norm_url.clone()).or_default();
                                        if online {
                                            entry.insert(rune_id);
                                        } else {
                                            entry.remove(&rune_id);
                                        }
                                    }
                                    emit_presence_union(&online_by_node, &events_tx).await;
                                }
                                WsInEvent::EphemeralRelayPacket { sender, payload, created_at } => {
                                    sync_queue.push(NodePushAction::EphemeralRelayPacket {
                                        sender,
                                        payload,
                                        created_at,
                                    }).await;
                                }
                                WsInEvent::MailboxMessage { .. } => {
                                    sync_queue.push(NodePushAction::SyncMailbox {
                                        node: node.clone(),
                                    }).await;
                                }
                                WsInEvent::Envelope { envelope } => {
                                    sync_queue.push(NodePushAction::SyncGuild {
                                        guild_id: envelope.guild_id,
                                    }).await;
                                }
                                WsInEvent::EnvelopeDeleted { guild_id, msg_id, deleted_by } => {
                                    sync_queue.push(NodePushAction::EnvelopeDeleted {
                                        guild_id,
                                        msg_id,
                                        deleted_by,
                                    }).await;
                                }
                                WsInEvent::GuildConfigUpdated { guild_id, .. }
                                | WsInEvent::KnockUpdated { guild_id, .. } => {
                                    sync_queue.push(NodePushAction::SyncGuild { guild_id }).await;
                                }
                                WsInEvent::VaultUpdated { .. } => {
                                    sync_queue.push(NodePushAction::SyncVault).await;
                                }
                                WsInEvent::ProfileUpdated { rune_id, .. } => {
                                    sync_queue.push(NodePushAction::RefreshProfile {
                                        rune_id,
                                        node: node.clone(),
                                    }).await;
                                }
                                WsInEvent::AccountTombstone { tombstone } => {
                                    sync_queue.push(NodePushAction::AccountTombstone { tombstone }).await;
                                }
                                WsInEvent::ResyncRequired { topic } => {
                                    sync_queue.push(NodePushAction::ResyncAll {
                                        reason: format!("node ws lag on {topic}"),
                                    }).await;
                                }
                                WsInEvent::Authenticated { .. }
                                | WsInEvent::Subscribed { .. }
                                | WsInEvent::Unsubscribed { .. }
                                | WsInEvent::Pong
                                | WsInEvent::Error { .. } => {}
                            }
                        }
                        _ => {}
                    }
                }
            }
        }

        connected_nodes.write().await.remove(&norm_url);
        online_by_node.write().await.remove(&norm_url);
        emit_presence_union(&online_by_node, &events_tx).await;
        if !interruptible_backoff(backoff_ms, &mut state_rx, &secret).await {
            return;
        }
        backoff_ms = (backoff_ms.saturating_mul(2)).min(15_000);
    }
}
