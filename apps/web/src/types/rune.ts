export type PrivacyLevel = 'common' | 'shadow' | 'secret' | 'super_secret';

export type PresenceStatus = 'online' | 'idle' | 'dnd' | 'offline';

export type AudioQualityPreset = 'LowSurvival' | 'Standard' | 'High' | 'UltraMusic';

export type VaultSyncMode = 'off' | 'manual' | 'auto' | 'auto_and_manual';

export type LargeFileStrategyChoice = 'p2p_only' | 'auto_public_node' | 'manual_node';

export const PRIVACY_RANK: Record<PrivacyLevel, number> = {
  common: 0,
  shadow: 1,
  secret: 2,
  super_secret: 3,
};

/**
 * Matches `rune_proto::privacy::validate_chat_level_transition`:
 * - Lowering persistent chat privacy (`secret -> shadow -> common`) is ALLOWED.
 * - Raising an existing chat's privacy level is FORBIDDEN.
 * - `super_secret` is strictly immutable (cannot convert to or from it).
 */
export function canDowngradeChatLevel(
  current: PrivacyLevel,
  target: PrivacyLevel,
): boolean {
  if (current === target) return false;
  if (current === 'super_secret' || target === 'super_secret') return false;
  return PRIVACY_RANK[target] < PRIVACY_RANK[current];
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
    title: 'Обычный (Common)',
    shortTitle: 'Common',
    colorVar: 'var(--priv-common)',
    shortDesc: 'Синхронизация между всеми устройствами',
    fullDesc:
      'Сквозное шифрование с автоматической синхронизацией на всех ваших устройствах и доставкой в оффлайне.',
  },
  shadow: {
    level: 'shadow',
    title: 'Теневой (Shadow)',
    shortTitle: 'Shadow',
    colorVar: 'var(--priv-shadow)',
    shortDesc: 'Прямой P2P, без хранения на серверах',
    fullDesc:
      'Сообщения передаются напрямую между устройствами и никогда не попадают на ноды. Хранятся только локально.',
  },
  secret: {
    level: 'secret',
    title: 'Секретный (Secret)',
    shortTitle: 'Secret',
    colorVar: 'var(--priv-secret)',
    shortDesc: 'Отдельный пароль и скрытие от посторонних глаз',
    fullDesc:
      'Прямой P2P, отдельный пароль устройства для доступа и размытие текста до наведения курсора.',
  },
  super_secret: {
    level: 'super_secret',
    title: 'Эфемерный (Super Secret)',
    shortTitle: 'Super Secret',
    colorVar: 'var(--priv-super)',
    shortDesc: 'Только в памяти, без записи на диск',
    fullDesc:
      'Существует только в оперативной памяти, отправляется только онлайн и мгновенно стирается при закрытии или сжигании.',
  },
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
    bitrate: '12 kbps',
    desc: 'Режим выживания при плохом соединении и потерях',
  },
  {
    id: 'Standard',
    label: 'Стандарт',
    bitrate: '32 kbps',
    desc: 'Сбалансированный голос для мобильной сети',
  },
  {
    id: 'High',
    label: 'Высокое',
    bitrate: '64 kbps',
    desc: 'Чистый голос с низким джиттером (по умолчанию)',
  },
  {
    id: 'UltraMusic',
    label: 'Студийное',
    bitrate: '128 kbps',
    desc: 'Стерео Opus для музыки и трансляций',
  },
];

export type ChannelKind = 'text' | 'voice';

export interface GuildChannel {
  id: string;
  name: string;
  kind: ChannelKind;
  category: string;
  topic?: string;
  privacyType?: PrivacyLevel;
  isPrivate?: boolean;
  unreadCount?: number;
  voicePeers?: string[];
}

export interface GuildRole {
  id: string;
  name: string;
}

export interface GuildMember {
  id: string;
  displayName: string;
  title: string;
  bio: string;
  roleId: string;
  status: PresenceStatus;
  runeSlots: Array<string | null>;
  speaking?: boolean;
  muted?: boolean;
}

export interface Guild {
  id: string;
  name: string;
  runeSeed: string;
  mlsEpoch: number;
  primaryNode: string;
  joinPolicy: 'Закрытый' | 'По приглашению' | 'Открытый';
  historyVisibility?: 'Strict' | 'Shared';
  isOwner?: boolean;
  unreadTotal: number;
  channels: GuildChannel[];
  roles: GuildRole[];
  members: GuildMember[];
}

export interface Contact {
  id: string;
  displayName: string;
  status: PresenceStatus;
  runeId?: string;
}

export type PendingDmAction =
  | {
      kind: 'invite';
      chatLevel: PrivacyLevel;
      initiator: 'self' | 'peer';
    }
  | {
      kind: 'downgrade';
      fromLevel: PrivacyLevel;
      toLevel: PrivacyLevel;
      initiator: 'self' | 'peer';
    };

export interface DirectChat {
  id: string;
  peerId: string;
  peerName: string;
  peerStatus: PresenceStatus;
  peerRuneId?: string;
  chatType: PrivacyLevel;
  unreadCount: number;
  lastMessagePreview: string;
  lastActivity: string;
  pendingAction?: PendingDmAction;
}

export interface MessageAttachment {
  id: string;
  filename: string;
  sizeLabel: string;
  sizeBytes?: number;
  deliveryMode?: 'node' | 'p2p' | 'external_node';
  storageNode?: string;
}

export interface VoiceNote {
  id: string;
  durationSec: number;
  bars: number[];
}

export interface ChatMessage {
  id: string;
  scopeId: string;
  senderId: string;
  senderName: string;
  body: string;
  createdAt: string;
  edited?: boolean;
  privacyLevel: PrivacyLevel;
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
  pingMs: number;
  uptime: string;
  maxBlobMb: number;
  vaultStored?: boolean;
}

export interface PairedDevice {
  id: string;
  label: string;
  runeId: string;
  activeNow: boolean;
  lastSeen: string;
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

export interface LocalProfile {
  id: string;
  displayName: string;
  title: string;
  bio: string;
  runeId: string;
  status: PresenceStatus;
  devicesCount: number;
  biometricEnabled: boolean;
  isHidden?: boolean;
  secretPinConfigured?: boolean;
  duressPassword?: string;
  wipePolicy?: WipePolicyConfig;
  /** 5 carved rune sockets displayed on the profile card (slot 0 = keystone rune) */
  runeSlots: Array<string | null>;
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
