/**
 * Utilities for custom user/guild avatars (stored backwards-compatibly inside signed
 * `UserProfileCard.bio` / `GuildConfig.public_meta.description` without breaking `postcard`
 * binary schemas), plus configurable notification settings and subtle WebAudio chimes.
 */

import {
  AudioQualityPreset,
  DEFAULT_SCREEN_STREAM_CONFIG,
  ScreenStreamConfig,
} from '../types/rune';

const AVATAR_SENTINEL = '\u2063RUNE_AV\u2063';
const GUILD_META_SENTINEL = '\u2063RUNE_GM\u2063';

const LEGACY_UNSCOPED_STORAGE_KEYS = [
  'rune.notifications.v1',
  'rune.privacy_modes_enabled.v1',
  'rune.stream.config.v1',
  'rune.dismissed_community_node.v1',
];

/**
 * Purges legacy global plaintext `localStorage` keys that previously leaked settings
 * across accounts on the same device. All per-account preferences now live DEK-encrypted
 * inside `rune-daemon` SQLite (`profile_client_prefs`), strictly isolated per `profile_id`.
 */
export function purgeLegacyUnscopedLocalStorage(): void {
  if (typeof window === 'undefined') return;
  try {
    for (const key of LEGACY_UNSCOPED_STORAGE_KEYS) {
      window.localStorage.removeItem(key);
    }
  } catch {
    // Ignore storage access restrictions.
  }
}

export interface GuildExtendedMeta {
  text: string;
  avatarUrl?: string;
  memberStatuses: Record<string, string>;
  forumChannelIds: string[];
}

export function decodeGuildMeta(raw: string | null | undefined): GuildExtendedMeta {
  if (!raw) {
    return { text: '', memberStatuses: {}, forumChannelIds: [] };
  }
  const gmIdx = raw.indexOf(GUILD_META_SENTINEL);
  if (gmIdx >= 0) {
    const text = raw.slice(0, gmIdx).trimEnd();
    try {
      const parsed = JSON.parse(raw.slice(gmIdx + GUILD_META_SENTINEL.length)) as {
        av?: unknown;
        ms?: Record<string, unknown>;
        fc?: unknown[];
      };
      const avatarUrl =
        typeof parsed.av === 'string' && parsed.av.startsWith('data:image/')
          ? parsed.av
          : undefined;
      const memberStatuses: Record<string, string> = {};
      if (parsed.ms && typeof parsed.ms === 'object') {
        for (const [k, v] of Object.entries(parsed.ms)) {
          if (typeof v === 'string' && v.trim()) memberStatuses[k] = v.trim();
        }
      }
      const forumChannelIds = Array.isArray(parsed.fc)
        ? parsed.fc.filter((id): id is string => typeof id === 'string' && id.length > 0)
        : [];
      return { text, avatarUrl, memberStatuses, forumChannelIds };
    } catch {
      return { text, memberStatuses: {}, forumChannelIds: [] };
    }
  }
  // Backwards-compatible decode of older `RUNE_AV` guild descriptions
  const legacy = decodeBioWithAvatar(raw);
  return {
    text: legacy.text,
    avatarUrl: legacy.avatarUrl,
    memberStatuses: {},
    forumChannelIds: [],
  };
}

export function encodeGuildMeta(meta: GuildExtendedMeta): string {
  const cleanText = meta.text
    .split(GUILD_META_SENTINEL)[0]
    .split(AVATAR_SENTINEL)[0]
    .trimEnd();
  const payload: Record<string, unknown> = {};
  if (meta.avatarUrl && meta.avatarUrl.startsWith('data:image/')) {
    payload.av = meta.avatarUrl;
  }
  const cleanedStatuses: Record<string, string> = {};
  for (const [k, v] of Object.entries(meta.memberStatuses ?? {})) {
    const trimmed = v.trim();
    if (trimmed) cleanedStatuses[k] = trimmed;
  }
  if (Object.keys(cleanedStatuses).length > 0) {
    payload.ms = cleanedStatuses;
  }
  const uniqueForums = Array.from(new Set((meta.forumChannelIds ?? []).filter(Boolean)));
  if (uniqueForums.length > 0) {
    payload.fc = uniqueForums;
  }
  if (Object.keys(payload).length === 0) {
    return cleanText;
  }
  return `${cleanText}${GUILD_META_SENTINEL}${JSON.stringify(payload)}`;
}

export interface NotificationSettings {
  enabled: boolean;
  dmMessages: boolean;
  guildMessages: boolean;
  whispersAndMentions: boolean;
  incomingCalls: boolean;
  soundEnabled: boolean;
  desktopNotifications: boolean;
  mutedScopes: string[];
}

export const DEFAULT_NOTIFICATION_SETTINGS: NotificationSettings = {
  enabled: true,
  dmMessages: true,
  guildMessages: false,
  whispersAndMentions: true,
  incomingCalls: true,
  soundEnabled: true,
  desktopNotifications: true,
  mutedScopes: [],
};

export interface EncryptedClientPrefs {
  privacyModesEnabled: boolean;
  antiSpyBlurDefault: boolean;
  notificationSettings: NotificationSettings;
  streamConfig: ScreenStreamConfig;
  audioPreset: AudioQualityPreset;
  showMembers: boolean;
  dismissedCommunityNode: boolean;
}

export const DEFAULT_CLIENT_PREFS: EncryptedClientPrefs = {
  privacyModesEnabled: true,
  antiSpyBlurDefault: true,
  notificationSettings: DEFAULT_NOTIFICATION_SETTINGS,
  streamConfig: DEFAULT_SCREEN_STREAM_CONFIG,
  audioPreset: 'High',
  showMembers: true,
  dismissedCommunityNode: false,
};

export function parseEncryptedClientPrefs(
  raw: string | null | undefined,
): EncryptedClientPrefs {
  if (!raw) {
    return {
      ...DEFAULT_CLIENT_PREFS,
      notificationSettings: { ...DEFAULT_NOTIFICATION_SETTINGS, mutedScopes: [] },
      streamConfig: { ...DEFAULT_SCREEN_STREAM_CONFIG },
    };
  }
  try {
    const parsed = JSON.parse(raw) as Partial<EncryptedClientPrefs>;
    const notif = parsed.notificationSettings;
    const stream = parsed.streamConfig;
    const audioPreset: AudioQualityPreset =
      parsed.audioPreset === 'LowSurvival' ||
      parsed.audioPreset === 'Standard' ||
      parsed.audioPreset === 'High' ||
      parsed.audioPreset === 'UltraMusic'
        ? parsed.audioPreset
        : 'High';
    return {
      privacyModesEnabled:
        typeof parsed.privacyModesEnabled === 'boolean' ? parsed.privacyModesEnabled : true,
      antiSpyBlurDefault:
        typeof parsed.antiSpyBlurDefault === 'boolean' ? parsed.antiSpyBlurDefault : true,
      notificationSettings: {
        ...DEFAULT_NOTIFICATION_SETTINGS,
        ...(notif && typeof notif === 'object' ? notif : {}),
        mutedScopes: Array.isArray(notif?.mutedScopes)
          ? notif.mutedScopes.filter((s): s is string => typeof s === 'string')
          : [],
      },
      streamConfig: {
        ...DEFAULT_SCREEN_STREAM_CONFIG,
        ...(stream && typeof stream === 'object' ? stream : {}),
      },
      audioPreset,
      showMembers: typeof parsed.showMembers === 'boolean' ? parsed.showMembers : true,
      dismissedCommunityNode:
        typeof parsed.dismissedCommunityNode === 'boolean' ? parsed.dismissedCommunityNode : false,
    };
  } catch {
    return {
      ...DEFAULT_CLIENT_PREFS,
      notificationSettings: { ...DEFAULT_NOTIFICATION_SETTINGS, mutedScopes: [] },
      streamConfig: { ...DEFAULT_SCREEN_STREAM_CONFIG },
    };
  }
}

export function decodeBioWithAvatar(raw: string | null | undefined): {
  text: string;
  avatarUrl?: string;
} {
  if (!raw) return { text: '' };
  const idx = raw.indexOf(AVATAR_SENTINEL);
  if (idx < 0) return { text: raw };
  const text = raw.slice(0, idx).trimEnd();
  const payload = raw.slice(idx + AVATAR_SENTINEL.length).trim();
  const avatarUrl = payload.startsWith('data:image/') ? payload : undefined;
  return { text, avatarUrl };
}

export function encodeBioWithAvatar(text: string, avatarUrl?: string): string {
  const cleanText = text.split(AVATAR_SENTINEL)[0].trimEnd();
  if (!avatarUrl || !avatarUrl.startsWith('data:image/')) {
    return cleanText;
  }
  return `${cleanText}${AVATAR_SENTINEL}${avatarUrl}`;
}

/**
 * Resizes and compresses a user-selected image file into a compact square avatar data URL
 * (<= 18 KB) so it fits safely inside signed 64 KB `UserProfileCard` & `GuildConfig` records.
 */
export async function compressAvatarFile(file: File): Promise<string> {
  const imgUrl = URL.createObjectURL(file);
  try {
    const img = await new Promise<HTMLImageElement>((resolve, reject) => {
      const el = new Image();
      el.onload = () => resolve(el);
      el.onerror = () => reject(new Error('Invalid image file'));
      el.src = imgUrl;
    });

    const targetSize = 160;
    const canvas = document.createElement('canvas');
    canvas.width = targetSize;
    canvas.height = targetSize;
    const ctx = canvas.getContext('2d');
    if (!ctx) throw new Error('Canvas unavailable');

    const minSide = Math.min(img.naturalWidth, img.naturalHeight);
    const sx = Math.max(0, Math.floor((img.naturalWidth - minSide) / 2));
    const sy = Math.max(0, Math.floor((img.naturalHeight - minSide) / 2));
    ctx.imageSmoothingEnabled = true;
    ctx.imageSmoothingQuality = 'high';
    ctx.drawImage(img, sx, sy, minSide, minSide, 0, 0, targetSize, targetSize);

    const qualities = [0.82, 0.68, 0.54, 0.42];
    for (const q of qualities) {
      const webp = canvas.toDataURL('image/webp', q);
      if (webp.startsWith('data:image/webp') && webp.length <= 22_000) {
        return webp;
      }
      const jpeg = canvas.toDataURL('image/jpeg', q);
      if (jpeg.length <= 22_000) {
        return jpeg;
      }
    }
    return canvas.toDataURL('image/jpeg', 0.35);
  } finally {
    URL.revokeObjectURL(imgUrl);
  }
}

/** Plays a subtle obsidian-minimalist WebAudio chime (message or incoming call). */
export function playNotificationChime(kind: 'message' | 'whisper' | 'call' = 'message'): void {
  if (typeof window === 'undefined') return;
  try {
    const AudioCtx =
      window.AudioContext ||
      (window as unknown as { webkitAudioContext?: typeof AudioContext }).webkitAudioContext;
    if (!AudioCtx) return;
    const ctx = new AudioCtx();
    const now = ctx.currentTime;
    const gain = ctx.createGain();
    gain.connect(ctx.destination);

    const notes =
      kind === 'call'
        ? [523.25, 659.25, 783.99]
        : kind === 'whisper'
          ? [587.33, 493.88]
          : [523.25, 659.25];

    gain.gain.setValueAtTime(0.0001, now);
    gain.gain.exponentialRampToValueAtTime(0.065, now + 0.02);
    gain.gain.exponentialRampToValueAtTime(0.0001, now + notes.length * 0.13 + 0.12);

    notes.forEach((freq, idx) => {
      const osc = ctx.createOscillator();
      osc.type = 'sine';
      osc.frequency.setValueAtTime(freq, now + idx * 0.12);
      osc.connect(gain);
      osc.start(now + idx * 0.12);
      osc.stop(now + idx * 0.12 + 0.15);
    });

    window.setTimeout(() => {
      void ctx.close().catch(() => {});
    }, 900);
  } catch {
    // Ignore autoplay-blocked audio context errors.
  }
}

export function showOsNotification(title: string, body: string): void {
  if (typeof window === 'undefined' || typeof Notification === 'undefined') return;
  if (Notification.permission === 'granted') {
    try {
      new Notification(title, { body, silent: true });
    } catch {
      // Ignore notification restrictions in webview.
    }
  }
}

export async function requestOsNotificationPermission(): Promise<boolean> {
  if (typeof window === 'undefined' || typeof Notification === 'undefined') return false;
  if (Notification.permission === 'granted') return true;
  if (Notification.permission === 'denied') return false;
  try {
    const res = await Notification.requestPermission();
    return res === 'granted';
  } catch {
    return false;
  }
}
