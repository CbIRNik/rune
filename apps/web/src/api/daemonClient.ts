import { PrivacyLevel, UserPrivacySettingsConfig, WipePolicyConfig } from '../types/rune';

/**
 * Typed IPC client for local `rune-daemon` v2 (`crates/rune-proto/src/ipc.rs`).
 *
 * Security invariants:
 * - In native desktop (`Rune.app`), `window.__RUNE_DESKTOP_IPC__` supplies the ephemeral
 *   loopback URL, random 32-byte Bearer token, and embedded local `rune-node` descriptor.
 * - In standalone browser mode, the Bearer token is kept strictly in `sessionStorage`
 *   (cleared on tab close), NEVER in `localStorage` and NEVER in URL query strings.
 * - HTTP calls use `Authorization: Bearer <token>`.
 * - WebSocket calls use `Sec-WebSocket-Protocol: ['rune-ipc.v1', 'rune-bearer.<token>']`
 *   followed by mandatory `Handshake { ipc_version: 1 }`.
 */

export const IPC_PROTOCOL_VERSION = 1;
export const DEFAULT_DAEMON_URL = 'http://127.0.0.1:17890';
export const DEFAULT_DM_CHANNEL_ID = '00000000-0000-0000-0000-000000000000';

const SESSION_STORAGE_KEY = 'rune.ipc.session.v1';

export type WirePrivacyLevel = 'Common' | 'Shadow' | 'Secret' | 'SuperSecret';
export type WireChannelKind = 'Text' | 'Voice';
export type WireJoinPolicy = 'Private' | 'Knock' | 'Public';
export type WireHistoryVisibility = 'Strict' | 'Shared';
export type WireReceiptStatus = 'Delivered' | 'Read';
export type WireVaultSyncMode = 'Disabled' | 'Manual' | 'Auto' | 'AutoAndManual';

export function toWirePrivacy(level: PrivacyLevel): WirePrivacyLevel {
  switch (level) {
    case 'common':
      return 'Common';
    case 'shadow':
      return 'Shadow';
    case 'secret':
      return 'Secret';
    case 'super_secret':
      return 'SuperSecret';
  }
}

export function fromWirePrivacy(level: WirePrivacyLevel): PrivacyLevel {
  switch (level) {
    case 'Common':
      return 'common';
    case 'Shadow':
      return 'shadow';
    case 'Secret':
      return 'secret';
    case 'SuperSecret':
      return 'super_secret';
  }
}

export function isHex64(value: string): boolean {
  return /^[0-9a-fA-F]{64}$/.test(value);
}

export function isUuid(value: string): boolean {
  return /^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$/.test(
    value,
  );
}

export interface NodeEndpointWire {
  node_id: string;
  relay_url: string | null;
  api_url: string | null;
  direct_addrs: string[];
}

export interface DesktopIpcBootstrap {
  baseUrl: string;
  token: string;
  embeddedNode?: NodeEndpointWire;
  appVersion?: string;
}

declare global {
  interface Window {
    __RUNE_DESKTOP_IPC__?: DesktopIpcBootstrap;
  }
}

export function getDesktopBootstrap(): DesktopIpcBootstrap | null {
  if (typeof window === 'undefined') return null;
  const boot = window.__RUNE_DESKTOP_IPC__;
  if (boot && typeof boot.baseUrl === 'string' && typeof boot.token === 'string' && boot.token) {
    return boot;
  }
  return null;
}

/**
 * Demo/mockup mode is ONLY enabled when explicitly requested via `?demo=1` in a browser
 * without a native desktop bootstrap. Production desktop and standard web launches NEVER
 * load mock accounts, guilds, friends, or messages.
 */
export function isDemoMode(): boolean {
  if (typeof window === 'undefined') return false;
  if (getDesktopBootstrap()) return false;
  try {
    return new URLSearchParams(window.location.search).get('demo') === '1';
  } catch {
    return false;
  }
}

export type LargeFileStrategyWire =
  | 'P2POnly'
  | 'AutoPublicNode'
  | { ManualNode: NodeEndpointWire };

export type SidebarItemRefWire =
  | { kind: 'friend'; rune_id: string }
  | { kind: 'dm_chat'; chat_id: string }
  | { kind: 'group'; group_id: string }
  | { kind: 'guild'; guild_id: string };

export interface VoiceMessageMetaWire {
  duration_ms: number;
  waveform: number[];
}

export type MentionTargetWire =
  | { User: string }
  | { Role: number }
  | 'Everyone';

export interface LinkPreviewWire {
  url: string;
  title: string | null;
  description: string | null;
  site_name: string | null;
  image: null;
}

export interface SearchHitWire {
  msg_id: string;
  scope_id: string;
  channel_id: string;
  privacy_level: WirePrivacyLevel;
  sender: string;
  body: string;
  created_at: number;
}

export interface ExploreGuildEntryWire {
  guild_id: string;
  primary_node: NodeEndpointWire;
  meta: {
    name: string;
    description: string;
    tags: string[];
  };
  join_policy: WireJoinPolicy;
  member_count: number;
  updated_at: number;
}

export interface KnockRequestWire {
  guild_id: string;
  applicant: string;
  intro_text: string;
  created_at: number;
  signature: string;
}

export interface VoiceStateWire {
  room_id: string;
  rune_id: string;
  device_id: string;
  session_seq: number;
  active: boolean;
  muted: boolean;
  deafened: boolean;
  screen_sharing: boolean;
  timestamp: number;
}

export interface LocalProfileSummaryWire {
  profile_id: string;
  rune_id: string;
  display_name: string;
  biometric_enabled: boolean;
}

export interface VaultConfigWire {
  mode: WireVaultSyncMode;
  manual_nodes: NodeEndpointWire[];
  auto_replica_count: number;
}

export interface DeviceCertificateWire {
  identity_pubkey: string;
  device_pubkey: string;
  device_x25519_pubkey: string;
  label: string;
  issued_at: number;
  signature: string;
}

export interface FriendRecordWire {
  rune_id: string;
  x25519_pubkey: string | null;
  display_name: string;
  petname: string | null;
  routing_hints: NodeEndpointWire[];
  chat_level: WirePrivacyLevel;
  pinned: boolean;
  sort_order: number;
  added_at: number;
}

export interface DmChatRecordWire {
  chat_id: string;
  peer: string;
  chat_level: WirePrivacyLevel;
  title: string | null;
  local_alias: string | null;
  pinned: boolean;
  sort_order: number;
  created_at: number;
}

export interface GroupMembershipRecordWire {
  group_id: string;
  primary_node: NodeEndpointWire | null;
  chat_level: WirePrivacyLevel;
  local_alias: string | null;
  pinned: boolean;
  sort_order: number;
  joined_at: number;
}

export interface GuildMembershipRecordWire {
  guild_id: string;
  primary_node: NodeEndpointWire;
  backup_nodes: NodeEndpointWire[];
  local_alias: string | null;
  pinned: boolean;
  sort_order: number;
  joined_at: number;
}

export interface SocialGraphWire {
  version: number;
  display_name: string;
  bio: string;
  avatar_ref: unknown | null;
  friends: Record<string, FriendRecordWire>;
  dm_chats: Record<string, DmChatRecordWire>;
  groups: Record<string, GroupMembershipRecordWire>;
  guilds: Record<string, GuildMembershipRecordWire>;
  blocked_users: string[];
  known_nodes: NodeEndpointWire[];
  vault_config: VaultConfigWire;
  privacy_settings: UserPrivacySettingsConfig;
  updated_at: number;
}

export interface RoleDefWire {
  id: number;
  name: string;
  permissions: number;
  color: number | null;
}

export interface ChannelDefWire {
  id: string;
  name: string;
  kind: WireChannelKind;
  allowed_roles: number[] | null;
  max_audio_preset: string | null;
}

export interface GuildMemberSnapshotWire {
  rune_id: string;
  role_ids: number[];
}

export interface CallSignalPacketWire {
  sender: string;
  room_id: string;
  signal_json: string;
  created_at: number;
}

export interface IceServerCredentialWire {
  urls: string[];
  username?: string | null;
  credential?: string | null;
  ttl_secs?: number;
  node_id?: string | null;
}

export interface PluginStatusWire {
  id: string;
  name: string;
  engine: string;
  platform: string;
  capabilities: string[];
  installed: boolean;
  version: string | null;
  sha256: string | null;
  installed_at: number | null;
  last_updated_at: number | null;
  auto_update: boolean;
  supported_on_platform: boolean;
  description: string;
  error?: string | null;
}

export interface ResolvedAudioTrackWire {
  track_id: string;
  source_url: string;
  proxy_path: string;
  title: string;
  author: string;
  duration_sec: number;
  thumbnail_url: string | null;
  mime_type: string;
  source: string;
  plugin_id: string;
}

export interface GuildSnapshotWire {
  guild_id: string;
  name: string;
  description?: string;
  local_alias: string | null;
  pinned: boolean;
  version: number;
  owner_pubkey: string;
  default_role_id: number;
  join_policy: WireJoinPolicy;
  history_visibility: WireHistoryVisibility;
  primary_node: NodeEndpointWire;
  backup_nodes: NodeEndpointWire[];
  auto_failover: boolean;
  roles: RoleDefWire[];
  channels: ChannelDefWire[];
  members: GuildMemberSnapshotWire[];
}

export interface GroupConfigWire {
  group_id: string;
  version: number;
  prev_hash: string;
  owner_pubkey: string;
  name: string;
  avatar_ref: unknown | null;
  chat_level: WirePrivacyLevel;
  primary_node: NodeEndpointWire | null;
  members: Record<string, number>;
  updated_at: number;
  signed_by: string;
  signature: string;
}

export interface UserProfileCardWire {
  rune_id: string;
  display_name: string;
  bio: string;
  avatar_ref: unknown | null;
  devices?: DeviceCertificateWire[];
  updated_at: number;
  signature: string;
}

export interface HydratedMessageWire {
  msg_id: string;
  scope_id: string;
  channel_id: string;
  privacy_level: WirePrivacyLevel;
  sender: string;
  body: string;
  created_at: number;
  edited_at: number | null;
  is_deleted: boolean;
  expires_at?: number | null;
  receipt_status?: WireReceiptStatus | null;
  read_by?: Array<{ by: string; status: WireReceiptStatus; at: number }>;
}

export interface WorkspaceSnapshotWire {
  profile_id: string;
  rune_id: string;
  display_name: string;
  bio: string;
  device_cert: DeviceCertificateWire;
  contact_rune_link: string;
  p2p_addr_json: string | null;
  secret_layer_configured: boolean;
  secret_layer_unlocked: boolean;
  wipe_policy: WipePolicyConfig;
  social_graph: SocialGraphWire;
  guilds: GuildSnapshotWire[];
  group_configs: GroupConfigWire[];
  user_profiles: UserProfileCardWire[];
  client_prefs_json?: string | null;
}

export type ClientCommand =
  | { type: 'handshake'; client_name: string; ipc_version: number }
  | { type: 'list_local_profiles' }
  | {
      type: 'create_account';
      display_name: string;
      local_password: string;
      hidden: boolean;
      word_count: 12 | 24;
    }
  | {
      type: 'recover_from_seed';
      mnemonic: string;
      display_name: string;
      local_password: string;
      hidden: boolean;
      vault_node: NodeEndpointWire | null;
      vault_address?: string | null;
    }
  | {
      type: 'import_profile_backup';
      bytes_b64: string;
      backup_password: string;
      local_password: string;
      hidden: boolean;
    }
  | { type: 'delete_local_profile'; profile_id: string }
  | { type: 'unlock_profile'; profile_id: string | null; password: string }
  | { type: 'lock_profile' }
  | { type: 'change_local_password'; old_password: string; new_password: string }
  | { type: 'update_wipe_policy'; policy: WipePolicyConfig }
  | {
      type: 'delete_account';
      delete_everywhere: boolean;
      delete_guild_messages: boolean;
      confirm_password: string;
    }
  | { type: 'generate_contact_rune'; routing_hints: NodeEndpointWire[] }
  | { type: 'import_rune_link'; link: string }
  | {
      type: 'create_dm_chat';
      peer: string;
      chat_level: WirePrivacyLevel;
      title: string | null;
      primary_node?: NodeEndpointWire | null;
    }
  | { type: 'downgrade_dm_chat'; chat_id: string; peer: string; new_level: WirePrivacyLevel }
  | { type: 'delete_dm_chat'; peer: string; chat_id: string | null }
  | { type: 'leave_guild'; guild_id: string }
  | {
      type: 'create_group';
      name: string;
      members: string[];
      chat_level: WirePrivacyLevel;
      primary_node: NodeEndpointWire | null;
    }
  | { type: 'update_group_meta'; group_id: string; name: string }
  | { type: 'set_group_member_perms'; group_id: string; member: string; permissions: number }
  | { type: 'invite_group_member'; group_id: string; member: string }
  | { type: 'kick_group_member'; group_id: string; member: string }
  | { type: 'leave_group'; group_id: string }
  | { type: 'downgrade_group_privacy'; group_id: string; new_level: WirePrivacyLevel }
  | { type: 'send_group_message'; group_id: string; body: string; ttl_secs: number | null }
  | { type: 'register_peer_addr'; peer: string; endpoint_addr_json: string }
  | { type: 'publish_key_package'; node: NodeEndpointWire }
  | {
      type: 'create_guild';
      name: string;
      primary_node: NodeEndpointWire;
      backup_nodes: NodeEndpointWire[];
      auto_failover: boolean;
      join_policy: WireJoinPolicy;
      history_visibility: WireHistoryVisibility;
    }
  | { type: 'migrate_guild_node'; guild_id: string; new_primary_node: NodeEndpointWire }
  | {
      type: 'submit_knock';
      guild_id: string;
      primary_node: NodeEndpointWire;
      intro_text: string;
    }
  | { type: 'approve_knock'; guild_id: string; applicant: string; role_id: number }
  | { type: 'reject_knock'; guild_id: string; applicant: string }
  | { type: 'explore_guilds'; query: string | null; tag: string | null }
  | {
      type: 'update_profile';
      display_name: string;
      bio: string;
      publish_to_nodes: NodeEndpointWire[];
    }
  | { type: 'block_user'; user: string }
  | { type: 'unblock_user'; user: string }
  | { type: 'remove_friend'; peer: string }
  | { type: 'pin_item'; item: SidebarItemRefWire; pinned: boolean }
  | { type: 'reorder_item'; item: SidebarItemRefWire; sort_order: number }
  | { type: 'rename_local'; item: SidebarItemRefWire; alias: string | null }
  | { type: 'update_privacy_settings'; settings: UserPrivacySettingsConfig }
  | { type: 'set_peer_volume'; peer: string; volume_percent: number }
  | { type: 'search_messages'; query: string; include_secret: boolean; limit: number }
  | { type: 'mark_read'; scope_id: string; peer: string | null; msg_id: string }
  | {
      type: 'forward_message';
      source_scope_id: string;
      source_channel_id: string;
      source_msg_id: string;
      target_peer: string | null;
      target_chat_id: string | null;
      target_guild_id: string | null;
      target_channel_id: string | null;
      target_group_id?: string | null;
      hide_original_sender: boolean;
      forwarded_sender_name?: string | null;
      forwarded_original_time?: string | null;
    }
  | { type: 'join_voice'; room_id: string; muted: boolean; deafened: boolean }
  | {
      type: 'update_voice_state';
      room_id: string;
      muted: boolean;
      deafened: boolean;
      screen_sharing: boolean;
    }
  | { type: 'leave_voice'; room_id: string }
  | { type: 'invite_member'; guild_id: string; member: string; role_id: number }
  | {
      type: 'join_guild_welcome';
      guild_id: string;
      primary_node: NodeEndpointWire;
      welcome_bytes: number[];
    }
  | { type: 'join_public_guild'; guild_id: string; primary_node: NodeEndpointWire }
  | { type: 'sync_guild'; guild_id: string; after_seq: number }
  | { type: 'sync_mailbox'; node: NodeEndpointWire; after_seq: number }
  | { type: 'sync_vault' }
  | { type: 'drain_p2p_inbox' }
  | { type: 'drain_p2p_outbox'; peer: string }
  | { type: 'create_channel'; guild_id: string; name: string; kind: WireChannelKind }
  | { type: 'delete_channel'; guild_id: string; channel_id: string }
  | {
      type: 'update_guild_config';
      guild_id: string;
      name?: string | null;
      description?: string | null;
      join_policy?: WireJoinPolicy | null;
      history_visibility?: WireHistoryVisibility | null;
      auto_failover?: boolean | null;
      roles?: RoleDefWire[] | null;
      default_role_permissions?: number | null;
      channel_allowed_roles?: [string, number[] | null] | null;
      rename_channel?: [string, string] | null;
    }
  | { type: 'ban_member'; guild_id: string; member: string }
  | { type: 'assign_role'; guild_id: string; member: string; role_id: number }
  | { type: 'set_member_roles'; guild_id: string; member: string; role_ids: number[] }
  | {
      type: 'send_whisper';
      scope_id: string;
      channel_id: string;
      recipients: string[];
      body: string;
      ttl_secs: number | null;
    }
  | { type: 'sync_guild_voice_states'; guild_id: string }
  | { type: 'sync_room_voice_states'; room_id: string; node?: NodeEndpointWire | null }
  | {
      type: 'send_call_signal';
      room_id: string;
      target: string;
      signal_json: string;
      node?: NodeEndpointWire | null;
    }
  | { type: 'poll_call_signals'; room_id?: string | null; node?: NodeEndpointWire | null }
  | { type: 'get_voice_ice_servers'; room_id?: string | null; node?: NodeEndpointWire | null }
  | {
      type: 'send_guild_message';
      guild_id: string;
      channel_id: string;
      body: string;
      reply_to: string | null;
      mentions: MentionTargetWire[];
      voice_meta: VoiceMessageMetaWire | null;
      link_preview: LinkPreviewWire | null;
      ttl_secs: number | null;
    }
  | {
      type: 'send_direct_message';
      peer: string;
      chat_id: string | null;
      privacy_level: WirePrivacyLevel;
      body: string;
      reply_to: string | null;
      large_file_strategy: LargeFileStrategyWire | null;
      voice_meta: VoiceMessageMetaWire | null;
      link_preview: LinkPreviewWire | null;
      ttl_secs: number | null;
    }
  | {
      type: 'edit_message';
      scope_id: string;
      channel_id: string;
      target_msg_id: string;
      new_body: string;
    }
  | {
      type: 'delete_message';
      scope_id: string;
      channel_id: string;
      target_msg_id: string;
    }
  | { type: 'configure_secret_layer'; secret_password: string }
  | { type: 'unlock_secret_layer'; secret_password: string }
  | { type: 'lock_secret_layer' }
  | { type: 'close_super_secret_session'; peer: string; burn_for_both: boolean }
  | { type: 'get_workspace_snapshot' }
  | {
      type: 'list_messages';
      scope_id: string;
      channel_id: string;
      include_secret: boolean;
      limit?: number | null;
      before_ts?: number | null;
    }
  | { type: 'set_duress_password'; primary_password: string; duress_password: string }
  | { type: 'add_known_node'; node: NodeEndpointWire }
  | { type: 'set_primary_node'; node_id: string }
  | { type: 'remove_known_node'; node_id: string }
  | { type: 'check_node_info'; node: NodeEndpointWire }
  | { type: 'connect_node_url'; address: string }
  | { type: 'poll_ephemeral_relay'; node: NodeEndpointWire }
  | { type: 'query_peer_presence'; peers: string[] }
  | {
      type: 'upload_file_blob';
      node: NodeEndpointWire | null;
      guild_id: string | null;
      filename: string;
      mime_type: string;
      data_b64: string;
      p2p_only: boolean;
    }
  | {
      type: 'download_file_blob';
      blob_ref_json: string;
      peer_owner: string | null;
    }
  | { type: 'update_vault_config'; config: VaultConfigWire }
  | { type: 'save_client_prefs'; prefs_json: string }
  | { type: 'export_profile_backup'; backup_password: string }
  | { type: 'get_update_settings' }
  | {
      type: 'update_update_settings';
      mode: string;
      auto_check: boolean;
      seed_updates_p2p: boolean;
      custom_manifest_url: string | null;
    }
  | { type: 'check_for_updates' }
  | { type: 'download_update' }
  | { type: 'apply_update' }
  | { type: 'list_plugins' }
  | { type: 'install_plugin'; plugin_id: string }
  | { type: 'update_plugin'; plugin_id: string }
  | { type: 'remove_plugin'; plugin_id: string }
  | { type: 'resolve_audio_url'; url: string };

export type DaemonEvent =
  | {
      type: 'handshake_ack';
      daemon_version: string;
      ipc_version: number;
      compatible: boolean;
    }
  | { type: 'local_profiles'; profiles: LocalProfileSummaryWire[] }
  | { type: 'local_profile_deleted'; profile_id: string }
  | { type: 'account_created'; profile_id: string; rune_id: string; mnemonic: string }
  | { type: 'profile_unlocked'; profile_id: string; rune_id: string; display_name: string }
  | { type: 'profile_locked' }
  | { type: 'secret_layer_locked' }
  | { type: 'resync_required'; reason: string }
  | { type: 'account_wiped'; reason: string }
  | { type: 'contact_rune_generated'; link: string }
  | { type: 'guild_created'; guild_id: string; default_channel_id: string }
  | { type: 'guild_joined'; guild_id: string; default_channel_id: string }
  | { type: 'guild_config_updated'; guild_id: string; version: number }
  | { type: 'guild_voice_states'; guild_id: string; states: VoiceStateWire[] }
  | { type: 'room_voice_states'; room_id: string; states: VoiceStateWire[] }
  | { type: 'call_signals'; room_id: string | null; signals: CallSignalPacketWire[] }
  | { type: 'voice_ice_servers'; servers: IceServerCredentialWire[] }
  | {
      type: 'guild_welcome_received';
      sender: string;
      guild_id: string;
      primary_node: NodeEndpointWire;
      welcome_bytes: number[];
    }
  | {
      type: 'dm_chat_created';
      chat_id: string;
      peer: string;
      chat_level: WirePrivacyLevel;
      title: string | null;
    }
  | { type: 'dm_chat_deleted'; peer: string; chat_id: string | null }
  | { type: 'guild_left'; guild_id: string }
  | {
      type: 'group_created';
      group_id: string;
      name: string;
      chat_level: WirePrivacyLevel;
    }
  | {
      type: 'group_updated';
      group_id: string;
      version: number;
      chat_level: WirePrivacyLevel;
    }
  | {
      type: 'chat_privacy_changed';
      chat_id: string | null;
      peer: string;
      new_level: WirePrivacyLevel;
    }
  | {
      type: 'receipt_updated';
      scope_id: string;
      msg_id: string;
      by: string;
      status: WireReceiptStatus;
      at: number;
    }
  | { type: 'search_results'; hits: SearchHitWire[] }
  | { type: 'explore_results'; guilds: ExploreGuildEntryWire[] }
  | { type: 'knock_received'; request: KnockRequestWire }
  | { type: 'profile_updated'; card: UserProfileCardWire }
  | { type: 'friend_added'; rune_id: string; display_name: string }
  | { type: 'vault_merged'; version: number }
  | {
      type: 'voice_state_updated';
      state: VoiceStateWire;
      transferred_from_other_device: boolean;
    }
  | { type: 'command_ok'; command: string }
  | {
      type: 'message_received';
      scope_id: string;
      channel_id: string;
      msg_id: string;
      sender: string;
      privacy_level: WirePrivacyLevel;
      body: string;
      created_at: number;
      expires_at?: number | null;
      receipt_status?: WireReceiptStatus | null;
    }
  | {
      type: 'message_edited';
      scope_id: string;
      channel_id: string;
      msg_id: string;
      new_body: string;
      edited_at: number;
    }
  | {
      type: 'message_deleted';
      scope_id: string;
      channel_id: string;
      msg_id: string;
      deleted_by: string;
    }
  | { type: 'super_secret_burned'; peer: string }
  | ({ type: 'workspace_snapshot' } & WorkspaceSnapshotWire)
  | {
      type: 'message_history';
      scope_id: string;
      channel_id: string;
      messages: HydratedMessageWire[];
    }
  | { type: 'profile_backup_exported'; filename: string; bytes_b64: string }
  | {
      type: 'node_info';
      node_id: string;
      reachable: boolean;
      ping_ms: number | null;
      max_blob_bytes: number;
      allow_public_vaults: boolean;
      accepting_new_guilds: boolean;
      relay_mode: string;
      storage_mode: string;
      current_guilds: number;
      max_guilds: number;
      rune_link: string;
      error?: string | null;
    }
  | { type: 'file_blob_uploaded'; blob_ref_json: string; size_bytes: number }
  | {
      type: 'message_forwarded';
      msg_id: string;
      forwarded_from: {
        original_sender: string | null;
        original_created_at: number;
      };
    }
  | {
      type: 'file_blob_downloaded';
      filename: string | null;
      mime_type: string;
      data_b64: string;
    }
  | {
      type: 'update_settings';
      mode: string;
      auto_check: boolean;
      seed_updates_p2p: boolean;
      custom_manifest_url: string | null;
    }
  | {
      type: 'update_status';
      current_version: string;
      latest_version: string | null;
      update_available: boolean;
      changelog: string | null;
      artifact_platform: string | null;
      artifact_size_bytes: number | null;
      artifact_blake3: string | null;
      artifact_sha256: string | null;
      signing_key_id: string | null;
      source_channel: string | null;
      downloaded: boolean;
      staged_path: string | null;
      checked_sources: string[];
      error: string | null;
    }
  | {
      type: 'update_progress';
      downloaded_bytes: number;
      total_bytes: number;
      verified_chunks: number;
      total_chunks: number;
      source_channel: string;
    }
  | {
      type: 'update_applying';
      version: string;
      mode: string;
      detail: string;
    }
  | {
      type: 'peer_presence';
      online: string[];
    }
  | { type: 'plugins_list'; plugins: PluginStatusWire[] }
  | { type: 'plugin_updated'; plugin: PluginStatusWire }
  | { type: 'audio_track_resolved'; track: ResolvedAudioTrackWire }
  | { type: 'error'; code: string; message: string };

export interface IpcHealthResponse {
  status: string;
  daemon_version: string;
  ipc_version: number;
  unlocked: boolean;
  p2p_addr: unknown | null;
}

export interface DaemonConnectionConfig {
  baseUrl: string;
  token: string;
}

export type DaemonConnectionStatus = 'preview' | 'connecting' | 'connected' | 'error';

export function loadSessionDaemonConfig(): DaemonConnectionConfig {
  const desktop = getDesktopBootstrap();
  if (desktop) {
    return { baseUrl: desktop.baseUrl, token: desktop.token };
  }
  try {
    const raw = window.sessionStorage.getItem(SESSION_STORAGE_KEY);
    if (!raw) return { baseUrl: DEFAULT_DAEMON_URL, token: '' };
    const parsed = JSON.parse(raw) as Partial<DaemonConnectionConfig>;
    return {
      baseUrl:
        typeof parsed.baseUrl === 'string' && parsed.baseUrl
          ? parsed.baseUrl
          : DEFAULT_DAEMON_URL,
      token: typeof parsed.token === 'string' ? parsed.token : '',
    };
  } catch {
    return { baseUrl: DEFAULT_DAEMON_URL, token: '' };
  }
}

export function saveSessionDaemonConfig(config: DaemonConnectionConfig): void {
  if (getDesktopBootstrap()) return;
  try {
    window.sessionStorage.setItem(SESSION_STORAGE_KEY, JSON.stringify(config));
  } catch {
    // Ignore restricted contexts.
  }
}

export function clearSessionDaemonConfig(): void {
  try {
    window.sessionStorage.removeItem(SESSION_STORAGE_KEY);
  } catch {
    // Ignore.
  }
}

function normalizeBaseUrl(raw: string): string {
  return raw.trim().replace(/\/+$/, '');
}

function toWsUrl(httpBaseUrl: string): string {
  const clean = normalizeBaseUrl(httpBaseUrl);
  if (clean.startsWith('https://')) {
    return `wss://${clean.slice('https://'.length)}/v1/ws`;
  }
  if (clean.startsWith('http://')) {
    return `ws://${clean.slice('http://'.length)}/v1/ws`;
  }
  return `ws://${clean}/v1/ws`;
}

const WS_BROADCAST_DEDUP_TYPES = new Set<DaemonEvent['type']>([
  'receipt_updated',
  'guild_config_updated',
  'friend_added',
  'super_secret_burned',
  'profile_locked',
  'secret_layer_locked',
]);

export class RuneDaemonClient {
  private config: DaemonConnectionConfig;
  private ws: WebSocket | null = null;
  private wsOpen = false;
  private hasOpenedWsOnce = false;
  private intentionalDisconnect = false;
  private reconnectTimer: number | null = null;
  private reconnectAttempt = 0;
  private connectEpoch = 0;
  private eventListeners = new Set<(event: DaemonEvent) => void>();
  private statusListeners = new Set<(status: DaemonConnectionStatus, detail?: string) => void>();
  private status: DaemonConnectionStatus = 'preview';

  constructor(initialConfig?: DaemonConnectionConfig) {
    this.config = initialConfig ?? loadSessionDaemonConfig();
  }

  getConfig(): DaemonConnectionConfig {
    return { ...this.config };
  }

  getStatus(): DaemonConnectionStatus {
    return this.status;
  }

  isConnected(): boolean {
    return this.status === 'connected';
  }

  isWsOpen(): boolean {
    return this.wsOpen;
  }

  onEvent(listener: (event: DaemonEvent) => void): () => void {
    this.eventListeners.add(listener);
    return () => this.eventListeners.delete(listener);
  }

  onStatusChange(listener: (status: DaemonConnectionStatus, detail?: string) => void): () => void {
    this.statusListeners.add(listener);
    return () => this.statusListeners.delete(listener);
  }

  private setStatus(next: DaemonConnectionStatus, detail?: string): void {
    this.status = next;
    for (const fn of this.statusListeners) {
      fn(next, detail);
    }
  }

  private emitEvent(event: DaemonEvent): void {
    for (const fn of this.eventListeners) {
      fn(event);
    }
  }

  async checkHealth(configOverride?: DaemonConnectionConfig): Promise<IpcHealthResponse> {
    const cfg = configOverride ?? this.config;
    const base = normalizeBaseUrl(cfg.baseUrl);
    if (!cfg.token.trim()) {
      throw new Error('Укажите токен локального демона');
    }
    const resp = await fetch(`${base}/v1/health`, {
      method: 'GET',
      headers: {
        Authorization: `Bearer ${cfg.token.trim()}`,
      },
    });
    if (resp.status === 401 || resp.status === 403) {
      throw new Error('Неверный токен или запрещённый источник запроса');
    }
    if (!resp.ok) {
      throw new Error(`Ошибка ответа демона (${resp.status})`);
    }
    return (await resp.json()) as IpcHealthResponse;
  }

  async connect(config: DaemonConnectionConfig): Promise<IpcHealthResponse> {
    this.disconnect(false);
    const myEpoch = ++this.connectEpoch;
    this.config = {
      baseUrl: normalizeBaseUrl(config.baseUrl) || DEFAULT_DAEMON_URL,
      token: config.token.trim(),
    };
    this.setStatus('connecting');

    try {
      const health = await this.checkHealth(this.config);
      if (myEpoch !== this.connectEpoch) {
        return health;
      }
      if (health.ipc_version !== IPC_PROTOCOL_VERSION) {
        throw new Error(
          `Несовместимая версия протокола: демон v${health.ipc_version}, клиент v${IPC_PROTOCOL_VERSION}`,
        );
      }
      saveSessionDaemonConfig(this.config);
      this.intentionalDisconnect = false;
      this.hasOpenedWsOnce = false;
      this.reconnectAttempt = 0;
      this.openWebSocket(myEpoch);
      this.setStatus('connected', `v${health.daemon_version}`);
      return health;
    } catch (err) {
      if (myEpoch === this.connectEpoch) {
        const msg = err instanceof Error ? err.message : 'Не удалось подключиться к демону';
        this.setStatus('error', msg);
      }
      throw err;
    }
  }

  disconnect(resetToPreview = true): void {
    this.connectEpoch += 1;
    this.intentionalDisconnect = true;
    this.wsOpen = false;
    if (this.reconnectTimer !== null) {
      window.clearTimeout(this.reconnectTimer);
      this.reconnectTimer = null;
    }
    if (this.ws) {
      const old = this.ws;
      this.ws = null;
      try {
        old.close(1000, 'client disconnect');
      } catch {
        // Ignore close race.
      }
    }
    if (resetToPreview) {
      this.setStatus('preview');
    }
  }

  private scheduleWsReconnect(expectedEpoch: number): void {
    if (
      this.intentionalDisconnect ||
      this.reconnectTimer !== null ||
      !this.config.token ||
      expectedEpoch !== this.connectEpoch
    ) {
      return;
    }
    const delayMs = Math.min(5000, 500 * Math.pow(2, Math.min(this.reconnectAttempt, 4)));
    this.reconnectAttempt += 1;
    this.reconnectTimer = window.setTimeout(() => {
      this.reconnectTimer = null;
      if (!this.intentionalDisconnect && !this.ws && expectedEpoch === this.connectEpoch) {
        this.openWebSocket(expectedEpoch);
      }
    }, delayMs);
  }

  private openWebSocket(expectedEpoch = this.connectEpoch): void {
    if (expectedEpoch !== this.connectEpoch) return;
    if (this.ws) {
      const stale = this.ws;
      this.ws = null;
      try {
        stale.close(1000, 'superseded');
      } catch {
        // Ignore close race.
      }
    }
    const wsUrl = toWsUrl(this.config.baseUrl);
    const socket = new WebSocket(wsUrl, ['rune-ipc.v1', `rune-bearer.${this.config.token}`]);
    this.ws = socket;

    socket.onopen = () => {
      if (this.ws !== socket || expectedEpoch !== this.connectEpoch) {
        try {
          socket.close(1000, 'stale socket');
        } catch {
          // Ignore.
        }
        return;
      }
      this.wsOpen = true;
      this.reconnectAttempt = 0;
      const handshake: ClientCommand = {
        type: 'handshake',
        client_name: getDesktopBootstrap() ? 'rune-desktop' : 'rune-web',
        ipc_version: IPC_PROTOCOL_VERSION,
      };
      socket.send(JSON.stringify(handshake));
      if (this.status !== 'connected') {
        this.setStatus('connected');
      }
      if (this.hasOpenedWsOnce) {
        this.emitEvent({ type: 'resync_required', reason: 'ws_reconnected' });
      }
      this.hasOpenedWsOnce = true;
    };

    socket.onmessage = (evt) => {
      if (this.ws !== socket || expectedEpoch !== this.connectEpoch) return;
      try {
        const parsed = JSON.parse(String(evt.data)) as DaemonEvent;
        this.emitEvent(parsed);
      } catch {
        // Ignore malformed frame.
      }
    };

    socket.onerror = () => {
      // Transient error handled cleanly by `onclose` auto-reconnect.
    };

    socket.onclose = () => {
      if (this.ws === socket) {
        this.ws = null;
        this.wsOpen = false;
        if (!this.intentionalDisconnect && expectedEpoch === this.connectEpoch) {
          this.scheduleWsReconnect(expectedEpoch);
        }
      }
    };
  }

  /** Fetches the MLS-derived 32-byte base64 SFrame media key for a guild/group voice room (if available). */
  async getVoiceSframeKey(roomId: string): Promise<string | null> {
    if (!this.isConnected() || !this.config.token) return null;
    try {
      const base = normalizeBaseUrl(this.config.baseUrl);
      const resp = await fetch(
        `${base}/v1/voice/sframe-key?room_id=${encodeURIComponent(roomId)}`,
        {
          method: 'GET',
          headers: { Authorization: `Bearer ${this.config.token}` },
        },
      );
      if (!resp.ok) return null;
      const body = (await resp.json()) as { ok?: boolean; key_b64?: string | null };
      return body.ok && typeof body.key_b64 === 'string' && body.key_b64.length > 0
        ? body.key_b64
        : null;
    } catch {
      return null;
    }
  }

  async sendCommand(
    cmd: ClientCommand,
    opts?: { silent?: boolean; timeoutMs?: number },
  ): Promise<DaemonEvent[]> {
    const base = normalizeBaseUrl(this.config.baseUrl);
    const defaultTimeoutMs =
      cmd.type === 'download_update'
        ? 300_000
        : cmd.type === 'install_plugin' || cmd.type === 'update_plugin'
          ? 150_000
          : cmd.type === 'resolve_audio_url'
            ? 35_000
            : cmd.type === 'check_for_updates'
              ? 12_000
              : cmd.type === 'sync_mailbox' ||
                  cmd.type === 'poll_ephemeral_relay' ||
                  cmd.type === 'poll_call_signals' ||
                  cmd.type === 'get_voice_ice_servers' ||
                  cmd.type === 'sync_guild_voice_states' ||
                  cmd.type === 'sync_room_voice_states' ||
                  cmd.type === 'query_peer_presence' ||
                  cmd.type === 'drain_p2p_inbox'
                ? 8_000
                : 25_000;
    const timeoutMs = opts?.timeoutMs ?? defaultTimeoutMs;
    const controller = new AbortController();
    const timer = window.setTimeout(() => controller.abort(), timeoutMs);

    let resp: Response;
    try {
      resp = await fetch(`${base}/v1/command`, {
        method: 'POST',
        headers: {
          Authorization: `Bearer ${this.config.token}`,
          'Content-Type': 'application/json',
        },
        body: JSON.stringify(cmd),
        signal: controller.signal,
      });
    } catch (err) {
      if (err instanceof DOMException && err.name === 'AbortError') {
        throw new Error(`Таймаут запроса (${Math.round(timeoutMs / 1000)} с)`);
      }
      throw err;
    } finally {
      window.clearTimeout(timer);
    }

    if (resp.status === 401 || resp.status === 403) {
      throw new Error('Ошибка авторизации локального моста (401/403)');
    }

    const events = (await resp.json()) as DaemonEvent[];
    for (const ev of events) {
      if (opts?.silent && ev.type === 'error') {
        continue;
      }
      // When live WS is open, skip re-emitting broadcast events already delivered via WS to prevent double-handling.
      if (this.wsOpen && WS_BROADCAST_DEDUP_TYPES.has(ev.type)) {
        continue;
      }
      this.emitEvent(ev);
    }
    return events;
  }

  async getBiometricStatus(
    profileId?: string | null,
  ): Promise<{ supported: boolean; enrolled: boolean; label: string }> {
    const androidBio = getAndroidBiometricBridge();
    if (androidBio) {
      try {
        const raw = androidBio.biometricStatus(profileId ?? '');
        const parsed = JSON.parse(raw) as {
          supported?: boolean;
          enrolled?: boolean;
          label?: string;
        };
        return {
          supported: Boolean(parsed.supported),
          enrolled: Boolean(parsed.enrolled),
          label: parsed.label || 'Touch ID / Биометрия',
        };
      } catch {
        return { supported: false, enrolled: false, label: 'Touch ID' };
      }
    }
    if (!this.isConnected()) {
      return { supported: false, enrolled: false, label: 'Touch ID' };
    }
    try {
      const base = normalizeBaseUrl(this.config.baseUrl);
      const q = profileId ? `?profile_id=${encodeURIComponent(profileId)}` : '';
      const resp = await fetch(`${base}/v1/biometric/status${q}`, {
        method: 'GET',
        headers: { Authorization: `Bearer ${this.config.token}` },
      });
      if (!resp.ok) {
        return { supported: false, enrolled: false, label: 'Touch ID' };
      }
      return (await resp.json()) as { supported: boolean; enrolled: boolean; label: string };
    } catch {
      return { supported: false, enrolled: false, label: 'Touch ID' };
    }
  }

  async enrollBiometric(
    profileId: string,
    password: string,
  ): Promise<{ ok: boolean; error?: string }> {
    const androidBio = getAndroidBiometricBridge();
    if (androidBio) {
      return callAndroidBiometricAsync((cbId) =>
        androidBio.enrollBiometric(cbId, profileId, password),
      );
    }
    const base = normalizeBaseUrl(this.config.baseUrl);
    const resp = await fetch(`${base}/v1/biometric/enroll`, {
      method: 'POST',
      headers: {
        Authorization: `Bearer ${this.config.token}`,
        'Content-Type': 'application/json',
      },
      body: JSON.stringify({ profile_id: profileId, password }),
    });
    const body = (await resp.json().catch(() => ({}))) as { ok?: boolean; error?: string };
    if (!resp.ok || !body.ok) {
      return { ok: false, error: body.error ?? `HTTP ${resp.status}` };
    }
    return { ok: true };
  }

  async disableBiometric(profileId: string): Promise<{ ok: boolean; error?: string }> {
    const androidBio = getAndroidBiometricBridge();
    if (androidBio) {
      return callAndroidBiometricAsync((cbId) => androidBio.disableBiometric(cbId, profileId));
    }
    const base = normalizeBaseUrl(this.config.baseUrl);
    const resp = await fetch(`${base}/v1/biometric/disable`, {
      method: 'POST',
      headers: {
        Authorization: `Bearer ${this.config.token}`,
        'Content-Type': 'application/json',
      },
      body: JSON.stringify({ profile_id: profileId }),
    });
    const body = (await resp.json().catch(() => ({}))) as { ok?: boolean; error?: string };
    if (!resp.ok || !body.ok) {
      return { ok: false, error: body.error ?? `HTTP ${resp.status}` };
    }
    return { ok: true };
  }

  async unlockBiometric(
    profileId: string,
  ): Promise<{ ok: boolean; profile_id?: string; rune_id?: string; error?: string }> {
    const androidBio = getAndroidBiometricBridge();
    if (androidBio) {
      return callAndroidBiometricAsync<{
        ok: boolean;
        profile_id?: string;
        rune_id?: string;
        error?: string;
      }>((cbId) => androidBio.unlockBiometric(cbId, profileId));
    }
    const base = normalizeBaseUrl(this.config.baseUrl);
    const resp = await fetch(`${base}/v1/biometric/unlock`, {
      method: 'POST',
      headers: {
        Authorization: `Bearer ${this.config.token}`,
        'Content-Type': 'application/json',
      },
      body: JSON.stringify({ profile_id: profileId }),
    });
    const body = (await resp.json().catch(() => ({}))) as {
      ok?: boolean;
      profile_id?: string;
      rune_id?: string;
      error?: string;
    };
    if (!resp.ok || !body.ok) {
      return { ok: false, error: body.error ?? `HTTP ${resp.status}` };
    }
    return { ok: true, profile_id: body.profile_id, rune_id: body.rune_id };
  }

  resolveAudioProxyFullUrl(proxyPath: string): string {
    if (proxyPath.startsWith('http://') || proxyPath.startsWith('https://')) {
      return proxyPath;
    }
    const cleanPath = proxyPath.startsWith('/') ? proxyPath : `/${proxyPath}`;
    // Inside native Desktop & Android shells, `/v1/audio-share/proxy/{id}` is mounted
    // SAME-ORIGIN on the WebView UI server so WebKit/WKWebView never silences
    // `MediaElementAudioSourceNode` -> WebRTC!
    if (
      typeof window !== 'undefined' &&
      getDesktopBootstrap() &&
      window.location.origin.startsWith('http://127.0.0.1:')
    ) {
      return `${window.location.origin}${cleanPath}`;
    }
    const base = normalizeBaseUrl(this.config.baseUrl);
    return `${base}${cleanPath}`;
  }

  async listPlugins(): Promise<PluginStatusWire[]> {
    const androidPlug = getAndroidPluginBridge();
    if (androidPlug) {
      try {
        const parsed = JSON.parse(androidPlug.listPlugins()) as PluginStatusWire[];
        return Array.isArray(parsed) ? parsed : [];
      } catch {
        return [];
      }
    }
    if (!this.isConnected()) {
      return [getPreviewDefaultYoutubePlugin()];
    }
    const events = await this.sendCommand({ type: 'list_plugins' }, { silent: true });
    const ev = events.find((e) => e.type === 'plugins_list');
    return ev && ev.type === 'plugins_list' ? ev.plugins : [];
  }

  async installPlugin(pluginId: string): Promise<PluginStatusWire> {
    const androidPlug = getAndroidPluginBridge();
    if (androidPlug) {
      const res = await callAndroidPluginAsync<{
        ok: boolean;
        plugin?: PluginStatusWire;
        error?: string;
      }>((cbId) => androidPlug.installPlugin(cbId, pluginId));
      if (!res.ok || !res.plugin) {
        throw new Error(res.error || 'Не удалось установить плагин');
      }
      return res.plugin;
    }
    if (!this.isConnected()) {
      return {
        ...getPreviewDefaultYoutubePlugin(),
        installed: true,
        version: '2026.03.17',
        installed_at: Math.floor(Date.now() / 1000),
        last_updated_at: Math.floor(Date.now() / 1000),
      };
    }
    const events = await this.sendCommand({ type: 'install_plugin', plugin_id: pluginId });
    const err = events.find((e) => e.type === 'error');
    if (err && err.type === 'error') throw new Error(err.message);
    const ev = events.find((e) => e.type === 'plugin_updated');
    if (ev && ev.type === 'plugin_updated') return ev.plugin;
    throw new Error('Демон не вернул статус установленного плагина');
  }

  async updatePlugin(pluginId: string): Promise<PluginStatusWire> {
    const androidPlug = getAndroidPluginBridge();
    if (androidPlug) {
      const res = await callAndroidPluginAsync<{
        ok: boolean;
        plugin?: PluginStatusWire;
        error?: string;
      }>((cbId) => androidPlug.updatePlugin(cbId, pluginId));
      if (!res.ok || !res.plugin) {
        throw new Error(res.error || 'Не удалось обновить плагин');
      }
      return res.plugin;
    }
    if (!this.isConnected()) {
      return {
        ...getPreviewDefaultYoutubePlugin(),
        installed: true,
        version: '2026.03.17',
        last_updated_at: Math.floor(Date.now() / 1000),
      };
    }
    const events = await this.sendCommand({ type: 'update_plugin', plugin_id: pluginId });
    const err = events.find((e) => e.type === 'error');
    if (err && err.type === 'error') throw new Error(err.message);
    const ev = events.find((e) => e.type === 'plugin_updated');
    if (ev && ev.type === 'plugin_updated') return ev.plugin;
    throw new Error('Демон не вернул статус обновлённого плагина');
  }

  async removePlugin(pluginId: string): Promise<PluginStatusWire> {
    const androidPlug = getAndroidPluginBridge();
    if (androidPlug) {
      const res = await callAndroidPluginAsync<{
        ok: boolean;
        plugin?: PluginStatusWire;
        error?: string;
      }>((cbId) => androidPlug.removePlugin(cbId, pluginId));
      if (!res.ok || !res.plugin) {
        throw new Error(res.error || 'Не удалось удалить плагин');
      }
      return res.plugin;
    }
    if (!this.isConnected()) {
      return getPreviewDefaultYoutubePlugin();
    }
    const events = await this.sendCommand({ type: 'remove_plugin', plugin_id: pluginId });
    const err = events.find((e) => e.type === 'error');
    if (err && err.type === 'error') throw new Error(err.message);
    const ev = events.find((e) => e.type === 'plugin_updated');
    if (ev && ev.type === 'plugin_updated') return ev.plugin;
    throw new Error('Демон не вернул статус удалённого плагина');
  }

  async resolveAudioUrl(url: string): Promise<ResolvedAudioTrackWire> {
    const androidPlug = getAndroidPluginBridge();
    if (androidPlug) {
      const res = await callAndroidPluginAsync<{
        ok: boolean;
        track?: ResolvedAudioTrackWire;
        error?: string;
      }>((cbId) => androidPlug.resolveAudioUrl(cbId, url), 40_000);
      if (!res.ok || !res.track) {
        throw new Error(res.error || 'Не удалось получить аудиопоток с YouTube');
      }
      return res.track;
    }
    if (!this.isConnected()) {
      throw new Error(
        'В preview-режиме без rune-daemon YouTube-прокси недоступен. Попробуйте локальный аудиофайл или подключите демон.',
      );
    }
    const events = await this.sendCommand({ type: 'resolve_audio_url', url });
    const err = events.find((e) => e.type === 'error');
    if (err && err.type === 'error') throw new Error(err.message);
    const ev = events.find((e) => e.type === 'audio_track_resolved');
    if (ev && ev.type === 'audio_track_resolved') return ev.track;
    throw new Error('Не удалось получить аудиопоток');
  }
}

export function isAndroidHostShell(): boolean {
  return Boolean(getAndroidPluginBridge());
}

function getPreviewDefaultYoutubePlugin(): PluginStatusWire {
  return {
    id: 'youtube-ytdlp',
    name: 'YouTube Audio',
    engine: 'yt-dlp',
    platform: 'desktop',
    capabilities: ['audio_resolver:youtube'],
    installed: false,
    version: null,
    sha256: null,
    installed_at: null,
    last_updated_at: null,
    auto_update: true,
    supported_on_platform: true,
    description:
      'Стриминг аудио с YouTube в звонках (Desktop · yt-dlp standalone, без Python, SHA-256 верификация)',
    error: null,
  };
}

interface AndroidPluginBridge {
  listPlugins: () => string;
  installPlugin: (callbackId: string, pluginId: string) => void;
  updatePlugin: (callbackId: string, pluginId: string) => void;
  removePlugin: (callbackId: string, pluginId: string) => void;
  resolveAudioUrl: (callbackId: string, url: string) => void;
}

const pendingAndroidPluginCallbacks = new Map<string, (rawJson: string) => void>();

function getAndroidPluginBridge(): AndroidPluginBridge | null {
  if (typeof window === 'undefined') return null;
  const w = window as unknown as {
    __RUNE_ANDROID__?: Partial<AndroidPluginBridge>;
    __runeAndroidPluginCallback?: (callbackId: string, rawJson: string) => void;
  };
  const b = w.__RUNE_ANDROID__;
  if (
    b &&
    typeof b.listPlugins === 'function' &&
    typeof b.installPlugin === 'function' &&
    typeof b.updatePlugin === 'function' &&
    typeof b.removePlugin === 'function' &&
    typeof b.resolveAudioUrl === 'function'
  ) {
    if (!w.__runeAndroidPluginCallback) {
      w.__runeAndroidPluginCallback = (cbId: string, rawJson: string) => {
        const resolver = pendingAndroidPluginCallbacks.get(cbId);
        if (resolver) {
          pendingAndroidPluginCallbacks.delete(cbId);
          resolver(rawJson);
        }
      };
    }
    return b as AndroidPluginBridge;
  }
  return null;
}

function callAndroidPluginAsync<T extends { ok: boolean; error?: string }>(
  invoke: (callbackId: string) => void,
  timeoutMs = 30_000,
): Promise<T> {
  return new Promise<T>((resolve) => {
    const cbId = `plg-${Date.now()}-${Math.random().toString(16).slice(2, 8)}`;
    const timer = window.setTimeout(() => {
      pendingAndroidPluginCallbacks.delete(cbId);
      resolve({ ok: false, error: 'Таймаут ответа Android-плагина' } as T);
    }, timeoutMs);
    pendingAndroidPluginCallbacks.set(cbId, (rawJson) => {
      window.clearTimeout(timer);
      try {
        resolve(JSON.parse(rawJson) as T);
      } catch {
        resolve({ ok: false, error: 'Некорректный ответ Android-плагина' } as T);
      }
    });
    invoke(cbId);
  });
}

interface AndroidBiometricBridge {
  biometricStatus: (profileId: string) => string;
  enrollBiometric: (callbackId: string, profileId: string, password: string) => void;
  disableBiometric: (callbackId: string, profileId: string) => void;
  unlockBiometric: (callbackId: string, profileId: string) => void;
}

const pendingAndroidBioCallbacks = new Map<string, (rawJson: string) => void>();

function getAndroidBiometricBridge(): AndroidBiometricBridge | null {
  if (typeof window === 'undefined') return null;
  const w = window as unknown as {
    __RUNE_ANDROID__?: Partial<AndroidBiometricBridge>;
    __runeAndroidBioCallback?: (callbackId: string, rawJson: string) => void;
  };
  const b = w.__RUNE_ANDROID__;
  if (
    b &&
    typeof b.biometricStatus === 'function' &&
    typeof b.enrollBiometric === 'function' &&
    typeof b.disableBiometric === 'function' &&
    typeof b.unlockBiometric === 'function'
  ) {
    if (!w.__runeAndroidBioCallback) {
      w.__runeAndroidBioCallback = (cbId: string, rawJson: string) => {
        const resolver = pendingAndroidBioCallbacks.get(cbId);
        if (resolver) {
          pendingAndroidBioCallbacks.delete(cbId);
          resolver(rawJson);
        }
      };
    }
    return b as AndroidBiometricBridge;
  }
  return null;
}

function callAndroidBiometricAsync<T extends { ok: boolean; error?: string }>(
  invoke: (callbackId: string) => void,
): Promise<T> {
  return new Promise<T>((resolve) => {
    const cbId = `bio-${Date.now()}-${Math.random().toString(16).slice(2, 8)}`;
    const timer = window.setTimeout(() => {
      pendingAndroidBioCallbacks.delete(cbId);
      resolve({ ok: false, error: 'Biometric prompt timed out' } as T);
    }, 65_000);
    pendingAndroidBioCallbacks.set(cbId, (rawJson) => {
      window.clearTimeout(timer);
      try {
        resolve(JSON.parse(rawJson) as T);
      } catch {
        resolve({ ok: false, error: 'Invalid biometric response' } as T);
      }
    });
    invoke(cbId);
  });
}

export const daemonClient = new RuneDaemonClient();
