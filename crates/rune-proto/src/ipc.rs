use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{
    guild::{ChannelKind, HistoryVisibility, JoinPolicy},
    ids::{ChannelId, GuildId, MessageId, NodeEndpoint, RoleId, RuneId},
    privacy::{PrivacyLevel, WipePolicy},
};

/// IPC contract version exchanged on handshake between GUI (`apps/web`, `apps/desktop`) and `rune-daemon`.
pub const IPC_PROTOCOL_VERSION: u32 = 1;

/// Lightweight profile entry displayed on the unlock screen (hidden profiles are omitted).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalProfileSummary {
    pub profile_id: Uuid,
    pub rune_id: RuneId,
    pub display_name: String,
    pub biometric_enabled: bool,
}

/// Where a file larger than the current node's limit should be sent.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum LargeFileStrategy {
    /// Pure P2P transfer via `iroh-blobs` without storing on any node.
    P2POnly,
    /// Upload encrypted blob to a manually chosen node.
    ManualNode(NodeEndpoint),
    /// Automatically pick a public node with enough `max_stored_blob_bytes` and uptime.
    AutoPublicNode,
}

/// Commands issued by UI clients (Web UI / `gpui` / CLI) to `rune-daemon`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ClientCommand {
    Handshake {
        client_name: String,
        ipc_version: u32,
    },
    ListLocalProfiles,
    CreateAccount {
        display_name: String,
        local_password: String,
        hidden: bool,
        word_count: u8,
    },
    RecoverFromSeed {
        mnemonic: String,
        display_name: String,
        local_password: String,
        hidden: bool,
        vault_node: Option<NodeEndpoint>,
    },
    UnlockProfile {
        profile_id: Option<Uuid>,
        password: String,
    },
    LockProfile,
    ChangeLocalPassword {
        old_password: String,
        new_password: String,
    },
    UpdateWipePolicy {
        policy: WipePolicy,
    },
    DeleteAccount {
        delete_everywhere: bool,
        delete_guild_messages: bool,
        confirm_password: String,
    },
    GenerateContactRune {
        #[serde(default)]
        routing_hints: Vec<NodeEndpoint>,
    },
    ImportRuneLink {
        link: String,
    },
    CreateDmChat {
        peer: RuneId,
        chat_level: PrivacyLevel,
    },
    AcceptDmChat {
        peer: RuneId,
        chat_level: PrivacyLevel,
    },
    ProposeChatDowngrade {
        peer: RuneId,
        new_level: PrivacyLevel,
    },
    AcceptChatDowngrade {
        peer: RuneId,
        new_level: PrivacyLevel,
    },
    RegisterPeerAddr {
        peer: RuneId,
        endpoint_addr_json: String,
    },
    PublishKeyPackage {
        node: NodeEndpoint,
    },
    CreateGuild {
        name: String,
        primary_node: NodeEndpoint,
        join_policy: JoinPolicy,
        history_visibility: HistoryVisibility,
    },
    InviteMember {
        guild_id: GuildId,
        member: RuneId,
        role_id: RoleId,
    },
    JoinGuildWelcome {
        guild_id: GuildId,
        primary_node: NodeEndpoint,
        welcome_bytes: Vec<u8>,
    },
    JoinPublicGuild {
        guild_id: GuildId,
        primary_node: NodeEndpoint,
    },
    SyncGuild {
        guild_id: GuildId,
        after_seq: u64,
    },
    SyncMailbox {
        node: NodeEndpoint,
        after_seq: u64,
    },
    SyncVault,
    DrainP2pInbox,
    DrainP2pOutbox {
        peer: RuneId,
    },
    CreateChannel {
        guild_id: GuildId,
        name: String,
        kind: ChannelKind,
    },
    BanMember {
        guild_id: GuildId,
        member: RuneId,
    },
    AssignRole {
        guild_id: GuildId,
        member: RuneId,
        role_id: RoleId,
    },
    SendGuildMessage {
        guild_id: GuildId,
        channel_id: ChannelId,
        body: String,
        reply_to: Option<MessageId>,
    },
    SendDirectMessage {
        peer: RuneId,
        privacy_level: PrivacyLevel,
        body: String,
        reply_to: Option<MessageId>,
        large_file_strategy: Option<LargeFileStrategy>,
    },
    EditMessage {
        scope_id: String,
        channel_id: ChannelId,
        target_msg_id: MessageId,
        new_body: String,
    },
    DeleteMessage {
        scope_id: String,
        channel_id: ChannelId,
        target_msg_id: MessageId,
    },
    ConfigureSecretLayer {
        secret_password: String,
    },
    UnlockSecretLayer {
        secret_password: String,
    },
    LockSecretLayer,
    CloseSuperSecretSession {
        peer: RuneId,
        burn_for_both: bool,
    },
}

/// Real-time events pushed from `rune-daemon` to connected UI clients.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum DaemonEvent {
    HandshakeAck {
        daemon_version: String,
        ipc_version: u32,
        compatible: bool,
    },
    LocalProfiles {
        profiles: Vec<LocalProfileSummary>,
    },
    AccountCreated {
        profile_id: Uuid,
        rune_id: RuneId,
        /// Returned once during creation so UI can show the Master Seed (Перворуна) for backup.
        mnemonic: String,
    },
    ProfileUnlocked {
        profile_id: Uuid,
        rune_id: RuneId,
        display_name: String,
    },
    ProfileLocked,
    AccountWiped {
        reason: String,
    },
    ContactRuneGenerated {
        link: String,
    },
    GuildCreated {
        guild_id: GuildId,
        default_channel_id: ChannelId,
    },
    GuildJoined {
        guild_id: GuildId,
        default_channel_id: ChannelId,
    },
    GuildWelcomeReceived {
        sender: RuneId,
        guild_id: GuildId,
        primary_node: NodeEndpoint,
        welcome_bytes: Vec<u8>,
    },
    DmChatInviteReceived {
        peer: RuneId,
        chat_level: PrivacyLevel,
    },
    ChatDowngradeProposed {
        peer: RuneId,
        from_level: PrivacyLevel,
        to_level: PrivacyLevel,
    },
    ChatPrivacyChanged {
        peer: RuneId,
        new_level: PrivacyLevel,
    },
    CommandOk {
        command: String,
    },
    MessageReceived {
        scope_id: String,
        channel_id: ChannelId,
        msg_id: MessageId,
        sender: RuneId,
        privacy_level: PrivacyLevel,
        body: String,
        created_at: i64,
    },
    MessageEdited {
        scope_id: String,
        channel_id: ChannelId,
        msg_id: MessageId,
        new_body: String,
        edited_at: i64,
    },
    MessageDeleted {
        scope_id: String,
        channel_id: ChannelId,
        msg_id: MessageId,
        deleted_by: RuneId,
    },
    SuperSecretBurned {
        peer: RuneId,
    },
    Error {
        code: String,
        message: String,
    },
}
