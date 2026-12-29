use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{
    group::{GroupConfig, GroupPermissions},
    guild::{
        ChannelDef, ChannelKind, ExploreGuildEntry, HistoryVisibility, JoinPolicy, KnockRequest,
        RoleDef,
    },
    identity::{
        DeviceCertificate, SocialGraph, UserPrivacySettings, UserProfileCard, VaultConfig,
    },
    ids::{ChannelId, ChatId, GroupId, GuildId, MessageId, NodeEndpoint, NodeId, RoleId, RuneId},
    message::{ForwardMeta, LinkPreview, MentionTarget, ReceiptStatus, VoiceMessageMeta},
    privacy::{PrivacyLevel, WipePolicy},
    voice::{IceServerCredential, VoiceState},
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

/// Target item for local pin / reorder / alias operations in the sidebar.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SidebarItemRef {
    Friend { rune_id: RuneId },
    DmChat { chat_id: ChatId },
    Group { group_id: GroupId },
    Guild { guild_id: GuildId },
}

/// Lightweight search result returned by local `SearchMessages`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchHit {
    pub msg_id: MessageId,
    pub scope_id: String,
    pub channel_id: ChannelId,
    pub privacy_level: PrivacyLevel,
    pub sender: RuneId,
    pub body: String,
    pub created_at: i64,
}

/// Per-member receipt entry hydrated alongside each message so groups & DMs can display
/// exactly who read a message and when.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MessageReadReceipt {
    pub by: RuneId,
    pub status: ReceiptStatus,
    pub at: i64,
}

/// Decrypted local message returned by `ListMessages` for UI hydration.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HydratedMessage {
    pub msg_id: MessageId,
    pub scope_id: String,
    pub channel_id: ChannelId,
    pub privacy_level: PrivacyLevel,
    pub sender: RuneId,
    pub body: String,
    pub created_at: i64,
    pub edited_at: Option<i64>,
    pub is_deleted: bool,
    #[serde(default)]
    pub expires_at: Option<i64>,
    #[serde(default)]
    pub receipt_status: Option<ReceiptStatus>,
    #[serde(default)]
    pub read_by: Vec<MessageReadReceipt>,
}

/// Guild member + assigned roles in JSON-safe snapshot form.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GuildMemberSnapshot {
    pub rune_id: RuneId,
    pub role_ids: Vec<RoleId>,
}

/// JSON-safe hydrated guild view returned inside `WorkspaceSnapshot`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GuildSnapshot {
    pub guild_id: GuildId,
    pub name: String,
    #[serde(default)]
    pub description: String,
    pub local_alias: Option<String>,
    pub pinned: bool,
    pub version: u64,
    pub owner_pubkey: RuneId,
    pub default_role_id: RoleId,
    pub join_policy: JoinPolicy,
    pub history_visibility: HistoryVisibility,
    pub primary_node: NodeEndpoint,
    pub backup_nodes: Vec<NodeEndpoint>,
    pub auto_failover: bool,
    pub roles: Vec<RoleDef>,
    pub channels: Vec<ChannelDef>,
    pub members: Vec<GuildMemberSnapshot>,
}

/// Strictly RAM-only WebRTC SDP/ICE or call-invite packet relayed between online call peers.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CallSignalPacket {
    pub sender: RuneId,
    pub room_id: String,
    pub signal_json: String,
    pub created_at: i64,
}

/// Status and metadata of a platform Rune plugin (e.g. `youtube-ytdlp` on Desktop, `youtube-newpipe` on Android).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PluginStatusWire {
    pub id: String,
    pub name: String,
    pub engine: String,
    pub platform: String,
    pub capabilities: Vec<String>,
    pub installed: bool,
    #[serde(default)]
    pub version: Option<String>,
    #[serde(default)]
    pub sha256: Option<String>,
    #[serde(default)]
    pub installed_at: Option<i64>,
    #[serde(default)]
    pub last_updated_at: Option<i64>,
    pub auto_update: bool,
    pub supported_on_platform: bool,
    pub description: String,
    #[serde(default)]
    pub error: Option<String>,
}

/// Resolved remote audio track proxied over local loopback for zero-CORS WebRTC stereo streaming.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResolvedAudioTrackWire {
    pub track_id: String,
    pub source_url: String,
    pub proxy_path: String,
    pub title: String,
    pub author: String,
    pub duration_sec: u64,
    #[serde(default)]
    pub thumbnail_url: Option<String>,
    pub mime_type: String,
    pub source: String,
    pub plugin_id: String,
}

/// Complete hydrated snapshot of the unlocked local profile returned by `GetWorkspaceSnapshot`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceSnapshot {
    pub profile_id: Uuid,
    pub rune_id: RuneId,
    pub display_name: String,
    pub bio: String,
    pub device_cert: DeviceCertificate,
    pub contact_rune_link: String,
    pub p2p_addr_json: Option<String>,
    pub secret_layer_configured: bool,
    pub secret_layer_unlocked: bool,
    pub wipe_policy: WipePolicy,
    pub social_graph: SocialGraph,
    pub guilds: Vec<GuildSnapshot>,
    pub group_configs: Vec<GroupConfig>,
    pub user_profiles: Vec<UserProfileCard>,
    /// DEK-encrypted per-profile UI preferences JSON (strictly isolated per `profile_id`).
    #[serde(default)]
    pub client_prefs_json: Option<String>,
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
        #[serde(default)]
        display_name: String,
        local_password: String,
        hidden: bool,
        vault_node: Option<NodeEndpoint>,
        #[serde(default)]
        vault_address: Option<String>,
    },
    /// Imports a portable password-encrypted `.rune-profile` backup file onto this device.
    ImportProfileBackup {
        bytes_b64: String,
        backup_password: String,
        local_password: String,
        #[serde(default)]
        hidden: bool,
    },
    /// Deletes a local profile from this device on the login screen (never touches remote nodes).
    DeleteLocalProfile {
        profile_id: Uuid,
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
    /// Creates a new DM chat under a friend in 1 click (no peer confirmation required).
    CreateDmChat {
        peer: RuneId,
        chat_level: PrivacyLevel,
        #[serde(default)]
        title: Option<String>,
        #[serde(default)]
        primary_node: Option<NodeEndpoint>,
    },
    /// Unilaterally lowers a DM chat's privacy level (`Secret -> Shadow -> Common`) in 1 click.
    DowngradeDmChat {
        chat_id: ChatId,
        peer: RuneId,
        new_level: PrivacyLevel,
    },
    /// Deletes a DM sub-chat (or clears default DM history with `peer`) locally.
    DeleteDmChat {
        peer: RuneId,
        #[serde(default)]
        chat_id: Option<ChatId>,
    },
    /// Leaves a guild locally and wipes its local cached messages & MLS state.
    LeaveGuild {
        guild_id: GuildId,
    },
    /// Creates a lightweight Group DM in 1 click (owner has full access; members get assigned perms).
    CreateGroup {
        name: String,
        members: Vec<RuneId>,
        chat_level: PrivacyLevel,
        #[serde(default)]
        primary_node: Option<NodeEndpoint>,
    },
    UpdateGroupMeta {
        group_id: GroupId,
        name: String,
    },
    SetGroupMemberPerms {
        group_id: GroupId,
        member: RuneId,
        permissions: GroupPermissions,
    },
    InviteGroupMember {
        group_id: GroupId,
        member: RuneId,
    },
    KickGroupMember {
        group_id: GroupId,
        member: RuneId,
    },
    LeaveGroup {
        group_id: GroupId,
    },
    DowngradeGroupPrivacy {
        group_id: GroupId,
        new_level: PrivacyLevel,
    },
    SendGroupMessage {
        group_id: GroupId,
        body: String,
        #[serde(default)]
        ttl_secs: Option<u64>,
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
        #[serde(default)]
        backup_nodes: Vec<NodeEndpoint>,
        #[serde(default)]
        auto_failover: bool,
        join_policy: JoinPolicy,
        history_visibility: HistoryVisibility,
    },
    MigrateGuildNode {
        guild_id: GuildId,
        new_primary_node: NodeEndpoint,
    },
    SubmitKnock {
        guild_id: GuildId,
        primary_node: NodeEndpoint,
        intro_text: String,
    },
    ApproveKnock {
        guild_id: GuildId,
        applicant: RuneId,
        role_id: RoleId,
    },
    RejectKnock {
        guild_id: GuildId,
        applicant: RuneId,
    },
    ExploreGuilds {
        #[serde(default)]
        query: Option<String>,
        #[serde(default)]
        tag: Option<String>,
    },
    UpdateProfile {
        display_name: String,
        bio: String,
        #[serde(default)]
        publish_to_nodes: Vec<NodeEndpoint>,
    },
    BlockUser {
        user: RuneId,
    },
    UnblockUser {
        user: RuneId,
    },
    RemoveFriend {
        peer: RuneId,
    },
    PinItem {
        item: SidebarItemRef,
        pinned: bool,
    },
    ReorderItem {
        item: SidebarItemRef,
        sort_order: u32,
    },
    RenameLocal {
        item: SidebarItemRef,
        alias: Option<String>,
    },
    UpdatePrivacySettings {
        settings: UserPrivacySettings,
    },
    SetPeerVolume {
        peer: RuneId,
        /// Playback gain 0..=200 (100 = normal).
        volume_percent: u16,
    },
    SearchMessages {
        query: String,
        #[serde(default)]
        include_secret: bool,
        #[serde(default)]
        limit: u32,
    },
    MarkRead {
        scope_id: String,
        peer: Option<RuneId>,
        msg_id: MessageId,
    },
    ForwardMessage {
        source_scope_id: String,
        source_channel_id: ChannelId,
        source_msg_id: MessageId,
        target_peer: Option<RuneId>,
        target_chat_id: Option<ChatId>,
        target_guild_id: Option<GuildId>,
        target_channel_id: Option<ChannelId>,
        #[serde(default)]
        target_group_id: Option<GroupId>,
        #[serde(default)]
        hide_original_sender: bool,
        #[serde(default)]
        forwarded_sender_name: Option<String>,
        #[serde(default)]
        forwarded_original_time: Option<String>,
    },
    JoinVoice {
        room_id: String,
        #[serde(default)]
        muted: bool,
        #[serde(default)]
        deafened: bool,
    },
    UpdateVoiceState {
        room_id: String,
        muted: bool,
        deafened: bool,
        screen_sharing: bool,
    },
    LeaveVoice {
        room_id: String,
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
    DeleteChannel {
        guild_id: GuildId,
        channel_id: ChannelId,
    },
    UpdateGuildConfig {
        guild_id: GuildId,
        #[serde(default)]
        name: Option<String>,
        #[serde(default)]
        description: Option<String>,
        #[serde(default)]
        join_policy: Option<JoinPolicy>,
        #[serde(default)]
        history_visibility: Option<HistoryVisibility>,
        #[serde(default)]
        auto_failover: Option<bool>,
        #[serde(default)]
        roles: Option<Vec<RoleDef>>,
        #[serde(default)]
        default_role_permissions: Option<u32>,
        #[serde(default)]
        channel_allowed_roles: Option<(ChannelId, Option<Vec<RoleId>>)>,
        #[serde(default)]
        rename_channel: Option<(ChannelId, String)>,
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
    SetMemberRoles {
        guild_id: GuildId,
        member: RuneId,
        role_ids: Vec<RoleId>,
    },
    /// Sends a cryptographically private Whisper (`/w`) inside a Guild or Group ONLY to `recipients`.
    SendWhisper {
        scope_id: String,
        channel_id: ChannelId,
        recipients: Vec<RuneId>,
        body: String,
        #[serde(default)]
        ttl_secs: Option<u64>,
    },
    /// Fetches live RAM-only voice room participants across all voice channels of a guild.
    SyncGuildVoiceStates {
        guild_id: GuildId,
    },
    /// Fetches live RAM-only participants inside a single DM/Group/Guild voice room.
    SyncRoomVoiceStates {
        room_id: String,
        #[serde(default)]
        node: Option<NodeEndpoint>,
    },
    /// Relays an ephemeral WebRTC SDP/ICE or call-invite packet strictly in RAM.
    SendCallSignal {
        room_id: String,
        target: RuneId,
        signal_json: String,
        #[serde(default)]
        node: Option<NodeEndpoint>,
    },
    /// Polls ephemeral WebRTC SDP/ICE and incoming call-invite packets strictly from RAM.
    PollCallSignals {
        #[serde(default)]
        room_id: Option<String>,
        #[serde(default)]
        node: Option<NodeEndpoint>,
    },
    /// Fetches ephemeral STUN/TURN ICE server credentials from connected `rune-node`s.
    GetVoiceIceServers {
        #[serde(default)]
        room_id: Option<String>,
        #[serde(default)]
        node: Option<NodeEndpoint>,
    },
    SendGuildMessage {
        guild_id: GuildId,
        channel_id: ChannelId,
        body: String,
        reply_to: Option<MessageId>,
        #[serde(default)]
        mentions: Vec<MentionTarget>,
        #[serde(default)]
        voice_meta: Option<VoiceMessageMeta>,
        #[serde(default)]
        link_preview: Option<LinkPreview>,
        #[serde(default)]
        ttl_secs: Option<u64>,
    },
    SendDirectMessage {
        peer: RuneId,
        #[serde(default)]
        chat_id: Option<ChatId>,
        privacy_level: PrivacyLevel,
        body: String,
        reply_to: Option<MessageId>,
        large_file_strategy: Option<LargeFileStrategy>,
        #[serde(default)]
        voice_meta: Option<VoiceMessageMeta>,
        #[serde(default)]
        link_preview: Option<LinkPreview>,
        #[serde(default)]
        ttl_secs: Option<u64>,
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
    /// Returns the full unlocked workspace snapshot (profile, social graph, guilds, groups, policies).
    GetWorkspaceSnapshot,
    /// Returns decrypted local messages for a guild channel, DM scope, or group scope.
    ListMessages {
        scope_id: String,
        channel_id: ChannelId,
        #[serde(default)]
        include_secret: bool,
        #[serde(default)]
        limit: Option<u32>,
        #[serde(default)]
        before_ts: Option<i64>,
    },
    /// Sets a decoy duress password requiring the current primary local password.
    SetDuressPassword {
        primary_password: String,
        duress_password: String,
    },
    /// Registers a known node endpoint in the active profile's encrypted social graph.
    AddKnownNode {
        node: NodeEndpoint,
    },
    /// Moves a known node to position 0 (default primary node for new guilds, DMs, and groups).
    SetPrimaryNode {
        node_id: NodeId,
    },
    /// Removes a known node from the active profile's encrypted social graph.
    RemoveKnownNode {
        node_id: NodeId,
    },
    /// Probes live status, ping, and storage limits of a node via `rune-daemon` (bypasses browser CORS).
    CheckNodeInfo {
        node: NodeEndpoint,
    },
    /// Connects a node from `rune://node/...`, `http(s)://host:port`, or `host:port` and immediately probes `/v1/info`.
    ConnectNodeUrl {
        address: String,
    },
    /// Polls a connected node's strictly RAM-only ephemeral relay for sealed P2P packets (`Shadow`/`Secret`/`SuperSecret`, receipts, endpoint announcements).
    PollEphemeralRelay {
        node: NodeEndpoint,
    },
    /// Queries connected nodes' strictly RAM-only presence tables for which peers are currently online.
    QueryPeerPresence {
        peers: Vec<RuneId>,
    },
    /// Encrypts and uploads a file blob to a storage node (or hosts it pure P2P when `p2p_only == true`).
    UploadFileBlob {
        #[serde(default)]
        node: Option<NodeEndpoint>,
        #[serde(default)]
        guild_id: Option<GuildId>,
        filename: String,
        mime_type: String,
        data_b64: String,
        #[serde(default)]
        p2p_only: bool,
    },
    /// Downloads and decrypts an `ExternalBlobRef` from a storage node or directly over P2P.
    DownloadFileBlob {
        blob_ref_json: String,
        #[serde(default)]
        peer_owner: Option<RuneId>,
    },
    /// Updates encrypted vault replication settings (`Disabled` / `Manual` / `Auto` / `AutoAndManual`).
    UpdateVaultConfig {
        config: VaultConfig,
    },
    /// Saves DEK-encrypted per-profile UI preferences JSON (never stored in shared plaintext localStorage).
    SaveClientPrefs {
        prefs_json: String,
    },
    /// Exports a password-encrypted `.rune-profile` backup encoded in Base64.
    ExportProfileBackup {
        backup_password: String,
    },
    /// Returns current hybrid auto-update preferences (`ARCHITECTURE.md §11.2`).
    GetUpdateSettings,
    /// Updates hybrid auto-update channel mode, auto-check, P2P seeding, and optional custom mirror URL.
    UpdateUpdateSettings {
        mode: String,
        auto_check: bool,
        seed_updates_p2p: bool,
        #[serde(default)]
        custom_manifest_url: Option<String>,
    },
    /// Checks GitHub Releases + connected `rune-node`s + online P2P peers for a signed newer release.
    CheckForUpdates,
    /// Downloads & cryptographically verifies (`Ed25519` + per-chunk `BLAKE3` + `SHA-256`) the update artifact.
    DownloadUpdate,
    /// Backs up SQLite DB (`daemon.db.pre-<ver>.bak`), checkpoints WAL, and launches atomic `rune apply-update`.
    ApplyUpdate,
    /// Lists available & installed Rune platform plugins (`youtube-ytdlp` on Desktop).
    ListPlugins,
    /// Installs a Rune platform plugin in 1 click (downloads official artifact + verifies SHA-256).
    InstallPlugin {
        plugin_id: String,
    },
    /// Updates an installed Rune platform plugin to the latest SHA-256 verified release.
    UpdatePlugin {
        plugin_id: String,
    },
    /// Removes an installed Rune platform plugin from `<data_dir>/plugins/<plugin_id>`.
    RemovePlugin {
        plugin_id: String,
    },
    /// Resolves a remote audio URL (e.g. YouTube) via the installed platform plugin and creates
    /// a temporary loopback audio proxy endpoint with a single-purpose stream token.
    ResolveAudioUrl {
        url: String,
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
    LocalProfileDeleted {
        profile_id: Uuid,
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
    SecretLayerLocked,
    ResyncRequired {
        reason: String,
    },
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
    GuildConfigUpdated {
        guild_id: GuildId,
        version: u64,
    },
    GuildVoiceStates {
        guild_id: GuildId,
        states: Vec<VoiceState>,
    },
    RoomVoiceStates {
        room_id: String,
        states: Vec<VoiceState>,
    },
    CallSignals {
        room_id: Option<String>,
        signals: Vec<CallSignalPacket>,
    },
    VoiceIceServers {
        servers: Vec<IceServerCredential>,
    },
    GuildWelcomeReceived {
        sender: RuneId,
        guild_id: GuildId,
        primary_node: NodeEndpoint,
        welcome_bytes: Vec<u8>,
    },
    DmChatCreated {
        chat_id: ChatId,
        peer: RuneId,
        chat_level: PrivacyLevel,
        title: Option<String>,
    },
    DmChatDeleted {
        peer: RuneId,
        chat_id: Option<ChatId>,
    },
    GuildLeft {
        guild_id: GuildId,
    },
    GroupCreated {
        group_id: GroupId,
        name: String,
        chat_level: PrivacyLevel,
    },
    GroupUpdated {
        group_id: GroupId,
        version: u64,
        chat_level: PrivacyLevel,
    },
    ChatPrivacyChanged {
        chat_id: Option<ChatId>,
        peer: RuneId,
        new_level: PrivacyLevel,
    },
    ReceiptUpdated {
        scope_id: String,
        msg_id: MessageId,
        by: RuneId,
        status: ReceiptStatus,
        at: i64,
    },
    SearchResults {
        hits: Vec<SearchHit>,
    },
    ExploreResults {
        guilds: Vec<ExploreGuildEntry>,
    },
    KnockReceived {
        request: KnockRequest,
    },
    ProfileUpdated {
        card: UserProfileCard,
    },
    FriendAdded {
        rune_id: RuneId,
        display_name: String,
    },
    VaultMerged {
        version: u64,
    },
    VoiceStateUpdated {
        state: VoiceState,
        /// `true` when this update superseded another device of the same `RuneId`.
        transferred_from_other_device: bool,
    },
    MessageForwarded {
        msg_id: MessageId,
        forwarded_from: ForwardMeta,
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
        #[serde(default)]
        expires_at: Option<i64>,
        #[serde(default)]
        receipt_status: Option<ReceiptStatus>,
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
    WorkspaceSnapshot(Box<WorkspaceSnapshot>),
    MessageHistory {
        scope_id: String,
        channel_id: ChannelId,
        messages: Vec<HydratedMessage>,
    },
    ProfileBackupExported {
        filename: String,
        bytes_b64: String,
    },
    NodeInfo {
        node_id: NodeId,
        reachable: bool,
        ping_ms: Option<u32>,
        max_blob_bytes: u64,
        allow_public_vaults: bool,
        accepting_new_guilds: bool,
        relay_mode: String,
        storage_mode: String,
        current_guilds: u32,
        max_guilds: u32,
        rune_link: String,
        #[serde(default)]
        error: Option<String>,
    },
    FileBlobUploaded {
        blob_ref_json: String,
        size_bytes: u64,
    },
    FileBlobDownloaded {
        filename: Option<String>,
        mime_type: String,
        data_b64: String,
    },
    UpdateSettings {
        mode: String,
        auto_check: bool,
        seed_updates_p2p: bool,
        custom_manifest_url: Option<String>,
    },
    UpdateStatus {
        current_version: String,
        latest_version: Option<String>,
        update_available: bool,
        changelog: Option<String>,
        artifact_platform: Option<String>,
        artifact_size_bytes: Option<u64>,
        artifact_blake3: Option<String>,
        artifact_sha256: Option<String>,
        signing_key_id: Option<String>,
        source_channel: Option<String>,
        downloaded: bool,
        staged_path: Option<String>,
        checked_sources: Vec<String>,
        error: Option<String>,
    },
    UpdateProgress {
        downloaded_bytes: u64,
        total_bytes: u64,
        verified_chunks: usize,
        total_chunks: usize,
        source_channel: String,
    },
    UpdateApplying {
        version: String,
        mode: String,
        detail: String,
    },
    /// Live RAM-only online subset of queried `RuneId` peers (zero disk / zero historical `last_seen`).
    PeerPresence {
        online: Vec<RuneId>,
    },
    PluginsList {
        plugins: Vec<PluginStatusWire>,
    },
    PluginUpdated {
        plugin: PluginStatusWire,
    },
    AudioTrackResolved {
        track: ResolvedAudioTrackWire,
    },
    Error {
        code: String,
        message: String,
    },
}
