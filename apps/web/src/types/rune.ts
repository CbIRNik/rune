export type PrivacyLevel = 'common' | 'shadow' | 'secret' | 'super_secret';

export type PresenceStatus = 'online' | 'idle' | 'dnd' | 'offline';

export const PRIVACY_RANK: Record<PrivacyLevel, number> = {
  common: 0,
  shadow: 1,
  secret: 2,
  super_secret: 3,
};

export interface PrivacyMeta {
  level: PrivacyLevel;
  title: string;
  colorVar: string;
  shortDesc: string;
  fullDesc: string;
}

export const PRIVACY_META: Record<PrivacyLevel, PrivacyMeta> = {
  common: {
    level: 'common',
    title: 'Обычный (Common)',
    colorVar: 'var(--priv-common)',
    shortDesc: 'Синхронизация между всеми устройствами',
    fullDesc:
      'Сквозное шифрование с автоматической синхронизацией на всех ваших устройствах и доставкой в оффлайне.',
  },
  shadow: {
    level: 'shadow',
    title: 'Теневой (Shadow)',
    colorVar: 'var(--priv-shadow)',
    shortDesc: 'Прямой P2P, без хранения на серверах',
    fullDesc:
      'Сообщения передаются напрямую между устройствами и никогда не попадают на ноды. Хранятся только локально.',
  },
  secret: {
    level: 'secret',
    title: 'Секретный (Secret)',
    colorVar: 'var(--priv-secret)',
    shortDesc: 'Отдельный пароль и скрытие от посторонних глаз',
    fullDesc:
      'Прямой P2P, отдельный пароль устройства для доступа и размытие текста до наведения курсора.',
  },
  super_secret: {
    level: 'super_secret',
    title: 'Эфемерный (Super Secret)',
    colorVar: 'var(--priv-super)',
    shortDesc: 'Только в памяти, без записи на диск',
    fullDesc:
      'Существует только в оперативной памяти, отправляется только онлайн и мгновенно стирается при закрытии или сжигании.',
  },
};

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
  unreadTotal: number;
  channels: GuildChannel[];
  roles: GuildRole[];
  members: GuildMember[];
}

export interface Contact {
  id: string;
  displayName: string;
  status: PresenceStatus;
}

export interface DirectChat {
  id: string;
  peerId: string;
  peerName: string;
  peerStatus: PresenceStatus;
  chatType: PrivacyLevel;
  unreadCount: number;
  lastMessagePreview: string;
  lastActivity: string;
}

export interface MessageAttachment {
  id: string;
  filename: string;
  sizeLabel: string;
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

export interface LocalProfile {
  id: string;
  displayName: string;
  title: string;
  bio: string;
  runeId: string;
  status: PresenceStatus;
  devicesCount: number;
  biometricEnabled: boolean;
  /** 5 carved rune sockets displayed on the profile card (slot 0 = keystone rune) */
  runeSlots: Array<string | null>;
  devices: PairedDevice[];
}
