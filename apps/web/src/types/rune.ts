export type PrivacyLevel = 'common' | 'shadow' | 'secret' | 'super_secret';

export type PresenceStatus = 'online' | 'idle' | 'dnd' | 'offline';

export type AudioQualityPreset = 'LowSurvival' | 'Standard' | 'High' | 'UltraMusic';

export type StreamQualityPreset = 'Low' | 'Medium' | 'High' | 'CrispText';
export type StreamResolution = '480p' | '720p' | '1080p' | '1440p' | 'source';
export type StreamFps = 15 | 30 | 60;
export type StreamContentHint = 'motion' | 'text';
export type CaptureSurfaceHint = 'any' | 'monitor' | 'window' | 'browser';

export interface StreamPresetMeta {
  id: StreamQualityPreset;
  label: string;
  spec: string;
  bitrateLabel: string;
  bitrateKbps: number;
  resolution: StreamResolution;
  fps: StreamFps;
  contentHint: StreamContentHint;
  desc: string;
}

export interface ScreenStreamConfig {
  preset: StreamQualityPreset | 'Custom';
  resolution: StreamResolution;
  fps: StreamFps;
  contentHint: StreamContentHint;
  surfaceHint: CaptureSurfaceHint;
  includeSystemAudio: boolean;
  showCursor: boolean;
  adaptiveBitrate: boolean;
  simulcast: boolean;
  excludeSecretWindows: boolean;
}

export interface ActiveScreenStream {
  stream: MediaStream;
  sourceKind: 'display' | 'preview';
  sourceLabel: string;
  surface: string;
  actualWidth: number;
  actualHeight: number;
  actualFps: number;
  hasAudio: boolean;
  startedAtMs: number;
  stopExtra?: () => void;
}

export const STREAM_RESOLUTION_DIMS: Record<
  Exclude<StreamResolution, 'source'>,
  { width: number; height: number }
> = {
  '480p': { width: 854, height: 480 },
  '720p': { width: 1280, height: 720 },
  '1080p': { width: 1920, height: 1080 },
  '1440p': { width: 2560, height: 1440 },
};

export type NoiseSuppressionMode = 'off' | 'standard' | 'enhanced';
export type CallAudioCodec = 'auto' | 'opus' | 'g722' | 'pcmu';
export type CallVideoCodec = 'auto' | 'h264' | 'vp8' | 'vp9' | 'av1';
export type VoiceNoteCodec = 'auto' | 'opus' | 'aac' | 'wav';

export interface MediaDeviceSettings {
  audioInputId: string;
  audioOutputId: string;
  videoInputId: string;
  noiseSuppression: NoiseSuppressionMode;
  echoCancellationInCalls: boolean;
  autoGainControl: boolean;
  callAudioCodec: CallAudioCodec;
  callVideoCodec: CallVideoCodec;
  voiceNoteCodec: VoiceNoteCodec;
  voiceNoteBitrateKbps: 64 | 96 | 128 | 192;
  /** Optional custom TURN relay URL (`turn:host:3478` / `turns:host:5349`) for strict symmetric NATs. */
  turnServerUrl?: string;
  turnUsername?: string;
  turnCredential?: string;
  /** When a custom TURN server is configured, force `iceTransportPolicy: 'relay'` to hide peer IPs in calls. */
  forceTurnRelay?: boolean;
}

export const DEFAULT_MEDIA_DEVICE_SETTINGS: MediaDeviceSettings = {
  audioInputId: 'default',
  audioOutputId: 'default',
  videoInputId: 'default',
  noiseSuppression: 'off',
  echoCancellationInCalls: false,
  autoGainControl: false,
  callAudioCodec: 'auto',
  callVideoCodec: 'auto',
  voiceNoteCodec: 'auto',
  voiceNoteBitrateKbps: 128,
  forceTurnRelay: false,
};

export const DEFAULT_SCREEN_STREAM_CONFIG: ScreenStreamConfig = {
  preset: 'Medium',
  resolution: '720p',
  fps: 30,
  contentHint: 'motion',
  surfaceHint: 'any',
  includeSystemAudio: true,
  showCursor: true,
  adaptiveBitrate: true,
  simulcast: true,
  excludeSecretWindows: true,
};

export function estimateStreamBitrateKbps(cfg: ScreenStreamConfig): number {
  if (cfg.preset === 'Low') return 500;
  if (cfg.preset === 'Medium') return 2000;
  if (cfg.preset === 'High') return 5000;
  if (cfg.preset === 'CrispText') return 800;

  const baseByRes: Record<StreamResolution, number> = {
    '480p': 650,
    '720p': 2000,
    '1080p': 3600,
    '1440p': 5400,
    source: 4800,
  };
  const fpsScale = cfg.fps === 60 ? 1.45 : cfg.fps === 15 ? 0.55 : 1;
  const contentScale = cfg.contentHint === 'text' ? 0.42 : 1;
  return Math.round((baseByRes[cfg.resolution] * fpsScale * contentScale) / 50) * 50;
}

export type VaultSyncMode = 'off' | 'manual' | 'auto' | 'auto_and_manual';

export type LargeFileStrategyChoice = 'p2p_only' | 'auto_public_node' | 'manual_node';

export type ReceiptStatus = 'sent' | 'delivered' | 'read';

export const PRIVACY_RANK: Record<PrivacyLevel, number> = {
  common: 0,
  shadow: 1,
  secret: 2,
  super_secret: 3,
};

/**
 * Matches `rune_proto::privacy::validate_chat_level_transition`:
 * - Unilateral 1-click lowering (`secret -> shadow -> common`) is ALLOWED.
 * - Raising an existing chat's privacy level is FORBIDDEN.
 * - `super_secret` is strictly immutable.
 */
export function canDowngradeChatLevel(
  current: PrivacyLevel,
  target: PrivacyLevel,
): boolean {
  if (current === target) return false;
  if (current === 'super_secret' || target === 'super_secret') return false;
  return PRIVACY_RANK[target] < PRIVACY_RANK[current];
}

/** Forwarding from Secret or Super Secret is strictly forbidden by protocol. */
export function canForwardMessage(level: PrivacyLevel): boolean {
  return level === 'common' || level === 'shadow';
}

export interface PrivacyMeta {
  level: PrivacyLevel;
  title: string;
  shortTitle: string;
  colorVar: string;
  shortDesc: string;
  fullDesc: string;
}

export const PRIVACY_META: Record<PrivacyLevel, PrivacyMeta> = {
  common: {
    level: 'common',
    title: 'Обычный',
    shortTitle: 'Обычный',
    colorVar: 'var(--priv-common)',
    shortDesc: 'Синхронизация между всеми устройствами',
    fullDesc:
      'Сквозное шифрование с автоматической синхронизацией на всех ваших устройствах и доставкой в оффлайне.',
  },
  shadow: {
    level: 'shadow',
    title: 'Теневой',
    shortTitle: 'Теневой',
    colorVar: 'var(--priv-shadow)',
    shortDesc: 'Прямой обмен между устройствами, без серверов',
    fullDesc:
      'Сообщения передаются напрямую между устройствами и никогда не попадают на узлы хранения. Хранятся только локально.',
  },
  secret: {
    level: 'secret',
    title: 'Секретный',
    shortTitle: 'Секретный',
    colorVar: 'var(--priv-secret)',
    shortDesc: 'Отдельный пароль и защита от посторонних глаз',
    fullDesc:
      'Прямой обмен между устройствами, отдельный локальный пароль для доступа и размытие текста до наведения.',
  },
  super_secret: {
    level: 'super_secret',
    title: 'Эфемерный',
    shortTitle: 'Эфемерный',
    colorVar: 'var(--priv-super)',
    shortDesc: 'Только в оперативной памяти, без записи на диск',
    fullDesc:
      'Существует только в оперативной памяти, отправляется только онлайн и мгновенно стирается при закрытии или сжигании.',
  },
};

export const STATUS_LABEL: Record<PresenceStatus, string> = {
  online: 'В сети',
  idle: 'Нет на месте',
  dnd: 'Не беспокоить',
  offline: 'Не в сети',
};

export interface AudioPresetMeta {
  id: AudioQualityPreset;
  label: string;
  bitrate: string;
  desc: string;
}

export const AUDIO_PRESETS: AudioPresetMeta[] = [
  {
    id: 'LowSurvival',
    label: 'Слабый сигнал',
    bitrate: '12 кбит/с',
    desc: 'Режим выживания при плохом соединении и потерях',
  },
  {
    id: 'Standard',
    label: 'Стандарт',
    bitrate: '32 кбит/с',
    desc: 'Сбалансированный голос для мобильной сети',
  },
  {
    id: 'High',
    label: 'Высокое',
    bitrate: '64 кбит/с',
    desc: 'Чистый голос с минимальной задержкой',
  },
  {
    id: 'UltraMusic',
    label: 'Студийное',
    bitrate: '128 кбит/с',
    desc: 'Стерео для музыки и трансляций',
  },
];

export interface TtlOption {
  label: string;
  shortLabel: string;
  secs: number | null;
}

export const TTL_OPTIONS: TtlOption[] = [
  { label: 'Без таймера', shortLabel: 'Выкл', secs: null },
  { label: '30 секунд', shortLabel: '30с', secs: 30 },
  { label: '5 минут', shortLabel: '5м', secs: 300 },
  { label: '1 час', shortLabel: '1ч', secs: 3600 },
  { label: '24 часа', shortLabel: '24ч', secs: 86400 },
];

export type ChannelKind = 'text' | 'voice' | 'forum';

export const CUSTOM_MEMBER_ROLE_ID_MIN = 100_000;

export interface GuildChannel {
  id: string;
  name: string;
  kind: ChannelKind;
  category: string;
  topic?: string;
  privacyType?: PrivacyLevel;
  isPrivate?: boolean;
  allowedRoleIds?: string[];
  unreadCount?: number;
  voicePeers?: string[];
}

/** Bitmask matching `rune_proto::guild::RolePermissions`. */
export const ROLE_PERM = {
  MANAGE_CONFIG: 1 << 0,
  MANAGE_CHANNELS: 1 << 1,
  KICK_BAN: 1 << 2,
  CREATE_INVITE: 1 << 3,
  WRITE: 1 << 4,
  SPEAK: 1 << 5,
  DELETE_ANY: 1 << 6,
  DEFAULT_MEMBER: (1 << 4) | (1 << 5),
  MODERATOR: (1 << 4) | (1 << 5) | (1 << 2) | (1 << 6) | (1 << 3),
  ADMIN: (1 << 0) | (1 << 1) | (1 << 2) | (1 << 3) | (1 << 4) | (1 << 5) | (1 << 6),
} as const;

export interface GuildRole {
  id: string;
  name: string;
  permissions?: number;
  color?: number | null;
}

export interface PairedDevice {
  id: string;
  label: string;
  runeId: string;
  activeNow: boolean;
  lastSeen: string;
  fingerprint?: string;
}

export interface GuildMember {
  id: string;
  displayName: string;
  title: string;
  /** Personal guild status/title assigned separately from role/permissions. */
  guildStatus?: string;
  bio: string;
  avatarUrl?: string;
  roleId: string;
  roleIds?: string[];
  /** Present when member has no shared guild role and uses custom per-member permissions. */
  customPermissions?: number;
  status: PresenceStatus;
  /** Devices paired to this member's identity — rendered in ProfileCard rune sockets */
  devices: PairedDevice[];
  speaking?: boolean;
  muted?: boolean;
}

export interface GuildKnockEntry {
  id: string;
  applicantId: string;
  applicantName: string;
  introText: string;
  createdAt: string;
}

export interface Guild {
  id: string;
  name: string;
  description?: string;
  avatarUrl?: string;
  memberStatuses?: Record<string, string>;
  forumChannelIds?: string[];
  defaultRoleId?: string;
  localAlias?: string;
  pinned?: boolean;
  runeSeed: string;
  mlsEpoch: number;
  primaryNode: string;
  backupNodes: string[];
  autoFailover: boolean;
  joinPolicy: 'Закрытая' | 'По заявке' | 'Открытая';
  historyVisibility: 'Strict' | 'Shared';
  isOwner?: boolean;
  unreadTotal: number;
  channels: GuildChannel[];
  roles: GuildRole[];
  members: GuildMember[];
  knockRequests?: GuildKnockEntry[];
}

export interface ExploreGuildItem {
  id: string;
  name: string;
  description: string;
  tags: string[];
  primaryNode: string;
  joinPolicy: 'Открытая' | 'По заявке';
  memberCount: number;
  runeSeed: string;
}

export interface Contact {
  id: string;
  displayName: string;
  petname?: string;
  bio?: string;
  avatarUrl?: string;
  title?: string;
  status: PresenceStatus;
  runeId?: string;
  pinned?: boolean;
  blocked?: boolean;
  /** Whether this peer has multi-tier privacy modes enabled on their profile card. */
  privacyModesEnabled?: boolean;
  devices: PairedDevice[];
}

/** Individual DM sub-chat inside a friend's expandable sub-list (`SocialGraph.dm_chats`). */
export interface DirectChat {
  id: string;
  peerId: string;
  peerName: string;
  peerAvatarUrl?: string;
  peerStatus: PresenceStatus;
  peerRuneId?: string;
  /** Mirrors the peer's `privacyModesEnabled` capability for selective per-peer privacy UX. */
  peerPrivacyModesEnabled?: boolean;
  chatType: PrivacyLevel;
  title?: string;
  localAlias?: string;
  pinned?: boolean;
  unreadCount: number;
  lastMessagePreview: string;
  lastActivity: string;
}

/** Bitmask matching `rune_proto::group::GroupPermissions`. */
export const GROUP_PERM = {
  INVITE: 1 << 0,
  KICK: 1 << 1,
  EDIT_META: 1 << 2,
  DELETE_ANY: 1 << 3,
  DOWNGRADE_PRIVACY: 1 << 4,
  OWNER_ALL: (1 << 0) | (1 << 1) | (1 << 2) | (1 << 3) | (1 << 4),
} as const;

export interface GroupChatMember {
  id: string;
  displayName: string;
  avatarUrl?: string;
  status: PresenceStatus;
  permissions: number;
  isOwner: boolean;
  devices: PairedDevice[];
}

/** Lightweight Group DM (`GroupConfig` in v2 backend). */
export interface GroupChat {
  id: string;
  name: string;
  localAlias?: string;
  pinned?: boolean;
  chatType: Exclude<PrivacyLevel, 'super_secret'>;
  ownerId: string;
  version: number;
  unreadCount: number;
  lastMessagePreview: string;
  lastActivity: string;
  members: GroupChatMember[];
}

export interface MessageAttachment {
  id: string;
  filename: string;
  sizeLabel: string;
  sizeBytes?: number;
  mimeType?: string;
  deliveryMode?: 'node' | 'p2p' | 'external_node';
  storageNode?: string;
  /** Inline base64 data URL for small attachments (embedded inside E2EE body). */
  dataUrl?: string;
  /** Serialized `ExternalBlobRef` JSON for larger encrypted blobs stored on node or P2P. */
  blobRefJson?: string;
}

export interface VoiceNote {
  id: string;
  durationSec: number;
  bars: number[];
  /** Recorded Opus/MP4/WebM audio payload encoded as a data URL inside E2EE body. */
  audioDataUrl?: string;
  /** Optional `ExternalBlobRef` JSON when long voice notes are uploaded as encrypted blobs. */
  audioBlobRefJson?: string;
}

export interface LinkPreviewCard {
  url: string;
  title: string;
  description?: string;
  siteName?: string;
}

export interface WhisperRecipientRef {
  id: string;
  name: string;
}

export interface CallLogEvent {
  kind: 'completed' | 'missed' | 'declined' | 'cancelled';
  durationSec?: number;
  callerName: string;
}

export interface ForumPostMeta {
  threadId: string;
  title?: string;
  isThreadRoot?: boolean;
}

export interface MessageReaderEntry {
  userId: string;
  readAt: number;
}

export interface ChatMessage {
  id: string;
  scopeId: string;
  senderId: string;
  senderName: string;
  senderAvatarUrl?: string;
  body: string;
  createdAt: string;
  edited?: boolean;
  isSystem?: boolean;
  privacyLevel: PrivacyLevel;
  receiptStatus?: ReceiptStatus;
  readBy?: MessageReaderEntry[];
  deliveryState?: 'sending' | 'failed';
  deliveryError?: string;
  expiresAtMs?: number;
  ttlLabel?: string;
  whisperTo?: WhisperRecipientRef[];
  callEvent?: CallLogEvent;
  forumPost?: ForumPostMeta;
  forwardedFrom?: {
    senderName: string | null;
    originalTime: string;
  };
  linkPreview?: LinkPreviewCard;
  replyTo?: {
    senderName: string;
    excerpt: string;
  };
  attachment?: MessageAttachment;
  voiceNote?: VoiceNote;
}

export interface NodeDescriptor {
  id: string;
  name: string;
  address: string;
  mode: 'private' | 'public';
  isHome?: boolean;
  isEmbedded?: boolean;
  reachable?: boolean;
  pingMs: number;
  uptime: string;
  maxBlobMb: number;
  currentGuilds?: number;
  maxGuilds?: number;
  runeLink?: string;
  lastError?: string;
  vaultStored?: boolean;
  nodeEndpoint?: {
    node_id: string;
    relay_url: string | null;
    api_url: string | null;
    direct_addrs: string[];
  };
}

export interface WipeTargetConfig {
  common_local: boolean;
  common_nodes: boolean;
  shadow_local: boolean;
  secret_local: boolean;
  revoke_device: boolean;
}

export interface WipePolicyConfig {
  max_wrong_attempts: number | null;
  on_max_attempts: WipeTargetConfig;
  on_duress_password: WipeTargetConfig;
}

export interface UserPrivacySettingsConfig {
  auto_lock_secs: number | null;
  secret_auto_lock_secs: number | null;
  send_read_receipts: boolean;
  auto_link_previews: boolean;
  peer_volumes: Record<string, number>;
}

export interface LocalProfile {
  id: string;
  displayName: string;
  title: string;
  bio: string;
  avatarUrl?: string;
  runeId: string;
  contactRuneLink?: string;
  status: PresenceStatus;
  biometricEnabled: boolean;
  isHidden?: boolean;
  secretPinConfigured?: boolean;
  duressPassword?: string;
  wipePolicy?: WipePolicyConfig;
  privacySettings: UserPrivacySettingsConfig;
  /** Paired devices of this identity (each device is a Device Rune shown in ProfileCard sockets) */
  devices: PairedDevice[];
}

export const DEFAULT_WIPE_POLICY: WipePolicyConfig = {
  max_wrong_attempts: null,
  on_max_attempts: {
    common_local: false,
    common_nodes: false,
    shadow_local: true,
    secret_local: true,
    revoke_device: false,
  },
  on_duress_password: {
    common_local: false,
    common_nodes: false,
    shadow_local: true,
    secret_local: true,
    revoke_device: false,
  },
};

export const DEFAULT_PRIVACY_SETTINGS: UserPrivacySettingsConfig = {
  auto_lock_secs: null,
  secret_auto_lock_secs: 300,
  send_read_receipts: true,
  auto_link_previews: false,
  peer_volumes: {},
};

export type UpdateSourceMode =
  | 'hybrid_github_first'
  | 'p2p_first'
  | 'p2p_only'
  | 'github_only'
  | 'disabled';

export interface UpdateSettingsState {
  mode: UpdateSourceMode;
  autoCheck: boolean;
  seedUpdatesP2p: boolean;
  customManifestUrl: string | null;
}

export interface UpdateStatusState {
  currentVersion: string;
  latestVersion: string | null;
  updateAvailable: boolean;
  changelog: string | null;
  artifactPlatform: string | null;
  artifactSizeBytes: number | null;
  artifactBlake3: string | null;
  artifactSha256: string | null;
  signingKeyId: string | null;
  sourceChannel: string | null;
  downloaded: boolean;
  stagedPath: string | null;
  checkedSources: string[];
  error: string | null;
}

export interface UpdateProgressState {
  downloadedBytes: number;
  totalBytes: number;
  verifiedChunks: number;
  totalChunks: number;
  sourceChannel: string;
}

export const DEFAULT_UPDATE_SETTINGS: UpdateSettingsState = {
  mode: 'hybrid_github_first',
  autoCheck: true,
  seedUpdatesP2p: true,
  customManifestUrl: null,
};
