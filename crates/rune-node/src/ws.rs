use std::collections::HashMap;
use std::sync::Arc;

use rune_proto::{
    AccountTombstone, CallSignalPacket, DeviceId, Envelope, GuildId, MessageId, RuneId, VoiceState,
};
use serde::{Deserialize, Serialize};
use tokio::sync::{RwLock, broadcast};

use crate::storage::MailboxEntry;

const CHANNEL_CAPACITY: usize = 256;

/// Real-time events pushed by `rune-node` over WebSocket to subscribed clients.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum NodePushEvent {
    Authenticated {
        rune_id: RuneId,
    },
    Subscribed {
        topic: String,
    },
    Unsubscribed {
        topic: String,
    },
    GuildConfigUpdated {
        guild_id: GuildId,
        version: u64,
    },
    Envelope {
        envelope: Envelope,
    },
    EnvelopeDeleted {
        guild_id: GuildId,
        msg_id: MessageId,
        deleted_by: RuneId,
        deleted_at: i64,
    },
    MailboxMessage {
        recipient: RuneId,
        seq: u64,
        msg_id: MessageId,
        sender: RuneId,
        ciphertext: Vec<u8>,
        created_at: i64,
    },
    /// Strictly RAM-only sealed P2P frame pushed immediately (zero disk persistence).
    EphemeralRelayPacket {
        sender: RuneId,
        payload: Vec<u8>,
        created_at: i64,
    },
    /// Strictly RAM-only WebRTC / call / music signal pushed immediately (`< 30 ms`).
    CallSignal {
        packet: CallSignalPacket,
    },
    /// Live RAM-only voice room state update pushed to room and guild subscribers.
    VoiceStateUpdated {
        state: VoiceState,
    },
    /// Authoritative relay notification that `(rune_id, device_id)` left `room_id` via WS drop,
    /// room switch, or account tombstone (avoids mutating signed `VoiceState` packets!).
    VoicePeerDisconnected {
        room_id: String,
        rune_id: RuneId,
        device_id: DeviceId,
        timestamp: i64,
    },
    /// Live RAM-only online/offline transition for subscribed peers (zero historical `last_seen`).
    PresenceChanged {
        rune_id: RuneId,
        online: bool,
    },
    /// Notification that a user's signed `UserProfileCard` version advanced.
    ProfileUpdated {
        rune_id: RuneId,
        version: u64,
    },
    /// Notification that a guild knock application was created or resolved.
    KnockUpdated {
        guild_id: GuildId,
        applicant: RuneId,
    },
    /// Notification that the user's encrypted ProfileVault version advanced on another device.
    VaultUpdated {
        owner: RuneId,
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
        code: String,
        message: String,
    },
}

impl From<MailboxEntry> for NodePushEvent {
    fn from(m: MailboxEntry) -> Self {
        Self::MailboxMessage {
            recipient: m.recipient_pubkey,
            seq: m.seq,
            msg_id: m.msg_id,
            sender: m.sender_pubkey,
            ciphertext: m.ciphertext,
            created_at: m.created_at,
        }
    }
}

/// Topic-scoped in-memory pub/sub hub for WebSocket push notifications.
#[derive(Clone, Default)]
pub struct EventHub {
    guilds: Arc<RwLock<HashMap<GuildId, broadcast::Sender<NodePushEvent>>>>,
    users: Arc<RwLock<HashMap<RuneId, broadcast::Sender<NodePushEvent>>>>,
    voice_rooms: Arc<RwLock<HashMap<String, broadcast::Sender<NodePushEvent>>>>,
    presence: Arc<RwLock<HashMap<RuneId, broadcast::Sender<NodePushEvent>>>>,
}

impl EventHub {
    pub fn new() -> Self {
        Self::default()
    }

    pub async fn subscribe_guild(&self, guild_id: GuildId) -> broadcast::Receiver<NodePushEvent> {
        let mut map = self.guilds.write().await;
        map.retain(|_, tx| tx.receiver_count() > 0);
        let tx = map
            .entry(guild_id)
            .or_insert_with(|| broadcast::channel(CHANNEL_CAPACITY).0);
        tx.subscribe()
    }

    pub async fn subscribe_user(&self, user_id: RuneId) -> broadcast::Receiver<NodePushEvent> {
        let mut map = self.users.write().await;
        map.retain(|_, tx| tx.receiver_count() > 0);
        let tx = map
            .entry(user_id)
            .or_insert_with(|| broadcast::channel(CHANNEL_CAPACITY).0);
        tx.subscribe()
    }

    pub async fn subscribe_voice_room(&self, room_id: String) -> broadcast::Receiver<NodePushEvent> {
        let mut map = self.voice_rooms.write().await;
        map.retain(|_, tx| tx.receiver_count() > 0);
        let tx = map
            .entry(room_id)
            .or_insert_with(|| broadcast::channel(CHANNEL_CAPACITY).0);
        tx.subscribe()
    }

    pub async fn subscribe_presence(&self, peer_id: RuneId) -> broadcast::Receiver<NodePushEvent> {
        let mut map = self.presence.write().await;
        map.retain(|_, tx| tx.receiver_count() > 0);
        let tx = map
            .entry(peer_id)
            .or_insert_with(|| broadcast::channel(CHANNEL_CAPACITY).0);
        tx.subscribe()
    }

    pub async fn publish_guild(&self, guild_id: &GuildId, event: NodePushEvent) {
        let map = self.guilds.read().await;
        if let Some(tx) = map.get(guild_id) {
            let _ = tx.send(event);
        }
    }

    pub async fn publish_user(&self, user_id: &RuneId, event: NodePushEvent) {
        let map = self.users.read().await;
        if let Some(tx) = map.get(user_id) {
            let _ = tx.send(event);
        }
    }

    pub async fn publish_voice_room(&self, room_id: &str, event: NodePushEvent) {
        let map = self.voice_rooms.read().await;
        if let Some(tx) = map.get(room_id) {
            let _ = tx.send(event);
        }
    }

    pub async fn publish_presence(&self, peer_id: &RuneId, event: NodePushEvent) {
        let map = self.presence.read().await;
        if let Some(tx) = map.get(peer_id) {
            let _ = tx.send(event);
        }
    }
}
