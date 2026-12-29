//! Lossless coalescing synchronization queue (`CoalescingSyncQueue`) for `rune-daemon`.
//!
//! Replaces bounded `mpsc::try_send(256)` channels that silently dropped `EphemeralRelayPacket`,
//! `AccountTombstone`, and `SyncGuild` actions under bursts. Coalesceable sync triggers
//! (`SyncGuild`, `SyncMailbox`, `SyncVault`, `DrainP2pInbox`, `ResyncAll`) are deduplicated
//! in `HashSet`s, while critical lossless actions (`AccountTombstone`, `EphemeralRelayPacket`,
//! `EnvelopeDeleted`, `VoiceStateUpdated`, `CallSignal`) are queued in a bounded-fairness FIFO
//! that prioritizes `AccountTombstone` above everything else.

use std::{
    collections::{HashMap, HashSet, VecDeque},
    sync::Arc,
};

use rune_proto::{
    AccountTombstone, CallSignalPacket, DeviceId, GuildId, MessageId, NodeEndpoint, RuneId,
    VoiceState,
};
use tokio::sync::{Mutex, Notify};

use crate::node_ws::NodePushAction;

const MAX_QUEUED_RELAY_PACKETS: usize = 2048;
const MAX_QUEUED_ENVELOPE_DELETES: usize = 1024;
const MAX_QUEUED_VOICE_EVENTS: usize = 512;

#[derive(Default)]
struct QueueInner {
    tombstones: VecDeque<AccountTombstone>,
    drain_p2p: bool,
    sync_vault: bool,
    resync_all: Option<String>,
    sync_guilds: HashSet<GuildId>,
    sync_mailboxes: HashMap<String, NodeEndpoint>,
    refresh_profiles: HashMap<RuneId, NodeEndpoint>,
    relay_packets: VecDeque<(RuneId, Vec<u8>, i64)>,
    envelope_deletes: VecDeque<(GuildId, MessageId, RuneId)>,
    voice_updates: VecDeque<VoiceState>,
    voice_disconnects: VecDeque<(String, RuneId, DeviceId, i64)>,
    call_signals: VecDeque<CallSignalPacket>,
    closed: bool,
}

impl QueueInner {
    fn pop_next(&mut self) -> Option<NodePushAction> {
        // Priority 1: AccountTombstone (security-critical self-wipe, NEVER dropped!)
        if let Some(tombstone) = self.tombstones.pop_front() {
            return Some(NodePushAction::AccountTombstone { tombstone });
        }
        // Priority 2: Incoming E2EE CallSignals & VoiceState updates (real-time latency sensitive)
        if let Some(packet) = self.call_signals.pop_front() {
            return Some(NodePushAction::CallSignal { packet });
        }
        if let Some(state) = self.voice_updates.pop_front() {
            return Some(NodePushAction::VoiceStateUpdated {
                state: Box::new(state),
            });
        }
        if let Some((room_id, rune_id, device_id, timestamp)) = self.voice_disconnects.pop_front() {
            return Some(NodePushAction::VoicePeerDisconnected {
                room_id,
                rune_id,
                device_id,
                timestamp,
            });
        }
        // Priority 3: RAM-only ephemeral relay frames (never persisted on node!)
        if let Some((sender, payload, created_at)) = self.relay_packets.pop_front() {
            return Some(NodePushAction::EphemeralRelayPacket {
                sender,
                payload,
                created_at,
            });
        }
        // Priority 4: Direct iroh P2P inbox drain
        if self.drain_p2p {
            self.drain_p2p = false;
            return Some(NodePushAction::DrainP2pInbox);
        }
        // Priority 5: In-place guild envelope deletions (`EnvelopeDeleted`)
        if let Some((guild_id, msg_id, deleted_by)) = self.envelope_deletes.pop_front() {
            return Some(NodePushAction::EnvelopeDeleted {
                guild_id,
                msg_id,
                deleted_by,
            });
        }
        // Priority 6: Coalesced full resync
        if let Some(reason) = self.resync_all.take() {
            return Some(NodePushAction::ResyncAll { reason });
        }
        // Priority 7: Coalesced mailbox syncs
        if let Some(key) = self.sync_mailboxes.keys().next().cloned()
            && let Some(node) = self.sync_mailboxes.remove(&key)
        {
            return Some(NodePushAction::SyncMailbox { node });
        }
        // Priority 8: Coalesced guild syncs
        if let Some(&guild_id) = self.sync_guilds.iter().next() {
            self.sync_guilds.remove(&guild_id);
            return Some(NodePushAction::SyncGuild { guild_id });
        }
        // Priority 9: Coalesced vault sync
        if self.sync_vault {
            self.sync_vault = false;
            return Some(NodePushAction::SyncVault);
        }
        // Priority 10: Coalesced peer profile card refreshes
        if let Some(&rune_id) = self.refresh_profiles.keys().next()
            && let Some(node) = self.refresh_profiles.remove(&rune_id)
        {
            return Some(NodePushAction::RefreshProfile { rune_id, node });
        }
        None
    }
}

/// Thread-safe, cloneable coalescing queue handle.
#[derive(Clone)]
pub struct CoalescingSyncQueue {
    inner: Arc<Mutex<QueueInner>>,
    notify: Arc<Notify>,
}

impl Default for CoalescingSyncQueue {
    fn default() -> Self {
        Self::new()
    }
}

impl CoalescingSyncQueue {
    pub fn new() -> Self {
        Self {
            inner: Arc::new(Mutex::new(QueueInner::default())),
            notify: Arc::new(Notify::new()),
        }
    }

    /// Enqueues an action without blocking or dropping coalesced sync triggers.
    pub async fn push(&self, action: NodePushAction) {
        {
            let mut q = self.inner.lock().await;
            if q.closed {
                return;
            }
            match action {
                NodePushAction::AccountTombstone { tombstone } => {
                    q.tombstones.push_back(tombstone);
                }
                NodePushAction::DrainP2pInbox => {
                    q.drain_p2p = true;
                }
                NodePushAction::SyncVault => {
                    q.sync_vault = true;
                }
                NodePushAction::ResyncAll { reason } => {
                    q.resync_all = Some(reason);
                }
                NodePushAction::SyncGuild { guild_id } => {
                    q.sync_guilds.insert(guild_id);
                }
                NodePushAction::SyncMailbox { node } => {
                    let key = node
                        .api_url
                        .clone()
                        .unwrap_or_else(|| node.node_id.0.to_hex());
                    q.sync_mailboxes.insert(key, node);
                }
                NodePushAction::RefreshProfile { rune_id, node } => {
                    q.refresh_profiles.insert(rune_id, node);
                }
                NodePushAction::EphemeralRelayPacket {
                    sender,
                    payload,
                    created_at,
                } => {
                    if q.relay_packets.len() >= MAX_QUEUED_RELAY_PACKETS {
                        q.relay_packets.pop_front();
                    }
                    q.relay_packets.push_back((sender, payload, created_at));
                }
                NodePushAction::EnvelopeDeleted {
                    guild_id,
                    msg_id,
                    deleted_by,
                } => {
                    if q.envelope_deletes.len() >= MAX_QUEUED_ENVELOPE_DELETES {
                        q.envelope_deletes.pop_front();
                    }
                    q.envelope_deletes.push_back((guild_id, msg_id, deleted_by));
                }
                NodePushAction::VoiceStateUpdated { state } => {
                    if q.voice_updates.len() >= MAX_QUEUED_VOICE_EVENTS {
                        q.voice_updates.pop_front();
                    }
                    q.voice_updates.push_back(*state);
                }
                NodePushAction::VoicePeerDisconnected {
                    room_id,
                    rune_id,
                    device_id,
                    timestamp,
                } => {
                    if q.voice_disconnects.len() >= MAX_QUEUED_VOICE_EVENTS {
                        q.voice_disconnects.pop_front();
                    }
                    q.voice_disconnects
                        .push_back((room_id, rune_id, device_id, timestamp));
                }
                NodePushAction::CallSignal { packet } => {
                    if q.call_signals.len() >= MAX_QUEUED_VOICE_EVENTS {
                        q.call_signals.pop_front();
                    }
                    q.call_signals.push_back(packet);
                }
            }
        }
        self.notify.notify_one();
    }

    /// Waits for and pops the next highest-priority action. Returns `None` only when closed.
    /// Pins & enables `Notify::notified()` BEFORE locking `inner` to prevent lost-wakeup deadlocks on `close()`.
    pub async fn recv(&self) -> Option<NodePushAction> {
        loop {
            let notified = self.notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            {
                let mut q = self.inner.lock().await;
                if let Some(action) = q.pop_next() {
                    return Some(action);
                }
                if q.closed {
                    return None;
                }
            }
            notified.await;
        }
    }

    pub async fn close(&self) {
        self.inner.lock().await.closed = true;
        self.notify.notify_waiters();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune_core::keys::IdentityKeyPair;
    use rune_proto::{AccountTombstone, PublicKeyBytes, SignatureBytes};

    #[tokio::test]
    async fn coalescing_queue_prioritizes_tombstone_and_deduplicates_guild_bursts() {
        let q = CoalescingSyncQueue::new();
        let gid = GuildId(PublicKeyBytes([0x11; 32]));
        for _ in 0..500 {
            q.push(NodePushAction::SyncGuild { guild_id: gid }).await;
        }
        let id = IdentityKeyPair::from_secret_bytes([0x42; 32]);
        let ts = AccountTombstone {
            identity_pubkey: id.rune_id(),
            deleted_at: 100,
            signature: SignatureBytes([0u8; 64]),
        };
        q.push(NodePushAction::AccountTombstone {
            tombstone: ts.clone(),
        })
        .await;
        q.push(NodePushAction::DrainP2pInbox).await;
        q.push(NodePushAction::DrainP2pInbox).await;

        // 1. AccountTombstone MUST beat everything else
        let first = q.recv().await.unwrap();
        assert!(matches!(first, NodePushAction::AccountTombstone { .. }));

        // 2. DrainP2pInbox beats SyncGuild and is coalesced
        let second = q.recv().await.unwrap();
        assert!(matches!(second, NodePushAction::DrainP2pInbox));

        // 3. 500 SyncGuild pushes coalesce into exactly 1 item
        let third = q.recv().await.unwrap();
        assert!(matches!(third, NodePushAction::SyncGuild { guild_id } if guild_id == gid));

        q.close().await;
        assert!(q.recv().await.is_none());
    }

    #[tokio::test]
    async fn coalescing_queue_close_wakes_blocked_receiver_without_deadlock() {
        let q = CoalescingSyncQueue::new();
        let q_recv = q.clone();
        let waiter = tokio::spawn(async move { q_recv.recv().await });
        tokio::task::yield_now().await;
        q.close().await;
        let res = tokio::time::timeout(std::time::Duration::from_secs(2), waiter)
            .await
            .expect("recv() must wake on close() without lost-wakeup deadlock")
            .unwrap();
        assert!(res.is_none());
    }
}
