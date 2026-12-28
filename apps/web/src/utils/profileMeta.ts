/**
 * Utilities for custom user/guild avatars (stored backwards-compatibly inside signed
 * `UserProfileCard.bio` / `GuildConfig.public_meta.description` without breaking `postcard`
 * binary schemas), plus configurable notification settings and subtle WebAudio chimes.
 */

import {
  AudioQualityPreset,
  DEFAULT_MEDIA_DEVICE_SETTINGS,
  DEFAULT_SCREEN_STREAM_CONFIG,
  MediaDeviceSettings,
  ScreenStreamConfig,
} from '../types/rune';

const AVATAR_SENTINEL = '\u2063RUNE_AV\u2063';
const GUILD_META_SENTINEL = '\u2063RUNE_GM\u2063';
/**
 * Zero-width invisible marker stored inside signed `UserProfileCard.bio` when the user enables
 * multi-tier privacy modes. Invisible on older clients and never touches avatar data URLs.
 */
const PRIVACY_MODE_ON_TAG = '\u2063\u2060\u2062\u2063';
const LEGACY_PRIVACY_MODE_ON_TAG = '\u2063RUNE_PM:1\u2063';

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
        typeof parsed.av === 'string' && isSafeRasterAvatarDataUrl(parsed.av)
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
  if (meta.avatarUrl && isSafeRasterAvatarDataUrl(meta.avatarUrl)) {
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
  advancedMode: boolean;
  privacyModesEnabled: boolean;
  hideIpViaRelay: boolean;
  invisibleStatus: boolean;
  antiSpyBlurDefault: boolean;
  notificationSettings: NotificationSettings;
  streamConfig: ScreenStreamConfig;
  mediaSettings: MediaDeviceSettings;
  audioPreset: AudioQualityPreset;
  showMembers: boolean;
  dismissedCommunityNode: boolean;
}

export const DEFAULT_CLIENT_PREFS: EncryptedClientPrefs = {
  advancedMode: false,
  privacyModesEnabled: false,
  hideIpViaRelay: true,
  invisibleStatus: false,
  antiSpyBlurDefault: true,
  notificationSettings: DEFAULT_NOTIFICATION_SETTINGS,
  streamConfig: DEFAULT_SCREEN_STREAM_CONFIG,
  mediaSettings: DEFAULT_MEDIA_DEVICE_SETTINGS,
  audioPreset: 'High',
  showMembers: true,
  dismissedCommunityNode: false,
};

export function parseEncryptedClientPrefs(
  raw: string | null | undefined,
): EncryptedClientPrefs {
  const defaultShowMembers = typeof window === 'undefined' ? true : window.innerWidth > 860;
  if (!raw) {
    return {
      ...DEFAULT_CLIENT_PREFS,
      showMembers: defaultShowMembers,
      notificationSettings: { ...DEFAULT_NOTIFICATION_SETTINGS, mutedScopes: [] },
      streamConfig: { ...DEFAULT_SCREEN_STREAM_CONFIG },
      mediaSettings: { ...DEFAULT_MEDIA_DEVICE_SETTINGS },
    };
  }
  try {
    const parsed = JSON.parse(raw) as Partial<EncryptedClientPrefs>;
    const notif = parsed.notificationSettings;
    const stream = parsed.streamConfig;
    const media = parsed.mediaSettings;
    const audioPreset: AudioQualityPreset =
      parsed.audioPreset === 'LowSurvival' ||
      parsed.audioPreset === 'Standard' ||
      parsed.audioPreset === 'High' ||
      parsed.audioPreset === 'UltraMusic'
        ? parsed.audioPreset
        : 'High';
    return {
      advancedMode:
        typeof parsed.advancedMode === 'boolean' ? parsed.advancedMode : false,
      privacyModesEnabled:
        typeof parsed.privacyModesEnabled === 'boolean' ? parsed.privacyModesEnabled : false,
      hideIpViaRelay:
        typeof parsed.hideIpViaRelay === 'boolean' ? parsed.hideIpViaRelay : true,
      invisibleStatus:
        typeof parsed.invisibleStatus === 'boolean' ? parsed.invisibleStatus : false,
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
      mediaSettings: {
        ...DEFAULT_MEDIA_DEVICE_SETTINGS,
        ...(media && typeof media === 'object' ? media : {}),
      },
      audioPreset,
      showMembers:
        typeof window !== 'undefined' && window.innerWidth <= 860
          ? false
          : typeof parsed.showMembers === 'boolean'
            ? parsed.showMembers
            : defaultShowMembers,
      dismissedCommunityNode:
        typeof parsed.dismissedCommunityNode === 'boolean' ? parsed.dismissedCommunityNode : false,
    };
  } catch {
    return {
      ...DEFAULT_CLIENT_PREFS,
      showMembers: defaultShowMembers,
      notificationSettings: { ...DEFAULT_NOTIFICATION_SETTINGS, mutedScopes: [] },
      streamConfig: { ...DEFAULT_SCREEN_STREAM_CONFIG },
      mediaSettings: { ...DEFAULT_MEDIA_DEVICE_SETTINGS },
    };
  }
}

export function isSafeRasterAvatarDataUrl(raw: string | null | undefined): boolean {
  if (!raw) return false;
  return /^data:image\/(?:png|jpe?g|webp|gif|avif|bmp);base64,[A-Za-z0-9+/=]+$/i.test(raw.trim());
}

export function decodeBioWithAvatar(raw: string | null | undefined): {
  text: string;
  avatarUrl?: string;
  privacyModesEnabled: boolean;
} {
  if (!raw) return { text: '', privacyModesEnabled: false };
  const privacyModesEnabled =
    raw.includes(PRIVACY_MODE_ON_TAG) || raw.includes(LEGACY_PRIVACY_MODE_ON_TAG);
  const cleaned = raw
    .split(PRIVACY_MODE_ON_TAG)
    .join('')
    .split(LEGACY_PRIVACY_MODE_ON_TAG)
    .join('');
  const idx = cleaned.indexOf(AVATAR_SENTINEL);
  if (idx < 0) return { text: cleaned, privacyModesEnabled };
  const text = cleaned.slice(0, idx).trimEnd();
  const payload = cleaned.slice(idx + AVATAR_SENTINEL.length).trim();
  const avatarUrl = isSafeRasterAvatarDataUrl(payload) ? payload : undefined;
  return { text, avatarUrl, privacyModesEnabled };
}

export function encodeBioWithAvatar(
  text: string,
  avatarUrl?: string,
  privacyModesEnabled = false,
): string {
  const cleanText = text
    .split(PRIVACY_MODE_ON_TAG)
    .join('')
    .split(LEGACY_PRIVACY_MODE_ON_TAG)
    .join('')
    .split(AVATAR_SENTINEL)[0]
    .trimEnd();
  const base = privacyModesEnabled ? `${cleanText}${PRIVACY_MODE_ON_TAG}` : cleanText;
  if (!avatarUrl || !isSafeRasterAvatarDataUrl(avatarUrl)) {
    return base;
  }
  return `${base}${AVATAR_SENTINEL}${avatarUrl}`;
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

let sharedVoiceSoundCtx: AudioContext | null = null;
let sharedSoundBus: GainNode | null = null;

function getVoiceSoundEngine(): { ctx: AudioContext; bus: AudioNode } | null {
  if (typeof window === 'undefined') return null;
  const AudioCtx =
    window.AudioContext ||
    (window as unknown as { webkitAudioContext?: typeof AudioContext }).webkitAudioContext;
  if (!AudioCtx) return null;
  if (!sharedVoiceSoundCtx || sharedVoiceSoundCtx.state === 'closed') {
    const ctx = new AudioCtx();
    // Warm melodic bus: gentle low-pass rounds off harsh digital beeps while high-pass keeps clarity.
    const hp = ctx.createBiquadFilter();
    hp.type = 'highpass';
    hp.frequency.value = 110;

    const lp = ctx.createBiquadFilter();
    lp.type = 'lowpass';
    lp.frequency.value = 2600;
    lp.Q.value = 0.65;

    const comp = ctx.createDynamicsCompressor();
    comp.threshold.value = -16;
    comp.knee.value = 16;
    comp.ratio.value = 3;
    comp.attack.value = 0.006;
    comp.release.value = 0.12;

    const master = ctx.createGain();
    master.gain.value = 1.0;

    master.connect(hp);
    hp.connect(lp);
    lp.connect(comp);
    comp.connect(ctx.destination);

    sharedVoiceSoundCtx = ctx;
    sharedSoundBus = master;
  }
  if (sharedVoiceSoundCtx.state === 'suspended') {
    void sharedVoiceSoundCtx.resume().catch(() => {});
  }
  return sharedSoundBus ? { ctx: sharedVoiceSoundCtx, bus: sharedSoundBus } : null;
}

interface MelodicToneStep {
  freq: number;
  endFreq?: number;
  delay: number;
  dur: number;
  gain: number;
  attack?: number;
  type?: OscillatorType;
  /** Subtle warm overtone shimmer (0..0.25) for marimba/kalimba fullness without harshness. */
  harmonic?: number;
}

function playMelodicCueSteps(steps: MelodicToneStep[]): void {
  try {
    const eng = getVoiceSoundEngine();
    if (!eng) return;
    const { ctx, bus } = eng;
    const now = ctx.currentTime;

    for (const step of steps) {
      const startAt = now + step.delay;
      const endAt = startAt + step.dur;
      const attack = Math.min(step.dur * 0.35, step.attack ?? 0.011);

      const osc = ctx.createOscillator();
      const g = ctx.createGain();
      osc.type = step.type ?? 'sine';
      osc.frequency.setValueAtTime(step.freq, startAt);
      if (step.endFreq && step.endFreq !== step.freq) {
        osc.frequency.exponentialRampToValueAtTime(step.endFreq, endAt);
      }

      g.gain.setValueAtTime(0.0001, startAt);
      g.gain.linearRampToValueAtTime(step.gain, startAt + attack);
      g.gain.exponentialRampToValueAtTime(0.0001, endAt);

      osc.connect(g);
      g.connect(bus);
      osc.start(startAt);
      osc.stop(endAt + 0.02);

      if (step.harmonic && step.harmonic > 0) {
        const overtone = ctx.createOscillator();
        const og = ctx.createGain();
        overtone.type = 'sine';
        overtone.frequency.setValueAtTime(step.freq * 2, startAt);
        if (step.endFreq && step.endFreq !== step.freq) {
          overtone.frequency.exponentialRampToValueAtTime(step.endFreq * 2, endAt);
        }
        og.gain.setValueAtTime(0.0001, startAt);
        og.gain.linearRampToValueAtTime(step.gain * step.harmonic, startAt + attack * 0.9);
        og.gain.exponentialRampToValueAtTime(0.0001, startAt + step.dur * 0.62);
        overtone.connect(og);
        og.connect(bus);
        overtone.start(startAt);
        overtone.stop(endAt + 0.02);
      }
    }
  } catch {
    // Ignore autoplay-blocked audio context errors.
  }
}

/** Plays a warm, melodic acoustic WebAudio notification chime (message, whisper, or call). */
export function playNotificationChime(kind: 'message' | 'whisper' | 'call' = 'message'): void {
  if (kind === 'call') {
    // Soft warm major-9th harp arpeggio
    playMelodicCueSteps([
      { freq: 440.0, delay: 0, dur: 0.24, gain: 0.16, attack: 0.012, harmonic: 0.15 },
      { freq: 554.37, delay: 0.09, dur: 0.24, gain: 0.17, attack: 0.012, harmonic: 0.15 },
      { freq: 659.25, delay: 0.18, dur: 0.34, gain: 0.18, attack: 0.014, harmonic: 0.12 },
    ]);
    return;
  }
  if (kind === 'whisper') {
    playMelodicCueSteps([
      { freq: 523.25, delay: 0, dur: 0.16, gain: 0.13, attack: 0.012, harmonic: 0.1 },
      { freq: 659.25, delay: 0.08, dur: 0.24, gain: 0.14, attack: 0.014, harmonic: 0.08 },
    ]);
    return;
  }
  // Gentle marimba two-note message chime (G5 -> B5)
  playMelodicCueSteps([
    { freq: 587.33, delay: 0, dur: 0.16, gain: 0.15, attack: 0.01, harmonic: 0.14 },
    { freq: 783.99, delay: 0.075, dur: 0.28, gain: 0.16, attack: 0.012, harmonic: 0.1 },
  ]);
}

/** Plays warm melodic voice-room cues + classic Discord-style mute/unmute double-pops. */
export function playVoiceSound(
  kind:
    | 'join'
    | 'leave'
    | 'peer_join'
    | 'peer_leave'
    | 'mute'
    | 'unmute'
    | 'record_start'
    | 'ring_outgoing'
    | 'ring_incoming',
): void {
  const specs: Record<typeof kind, MelodicToneStep[]> = {
    // Warm ascending major triad (C5 -> E5 -> G5)
    join: [
      { freq: 523.25, delay: 0, dur: 0.18, gain: 0.17, attack: 0.01, harmonic: 0.14 },
      { freq: 659.25, delay: 0.065, dur: 0.2, gain: 0.18, attack: 0.01, harmonic: 0.12 },
      { freq: 783.99, delay: 0.13, dur: 0.28, gain: 0.16, attack: 0.012, harmonic: 0.1 },
    ],
    // Warm descending gentle fifth (G5 -> D5 -> C5)
    leave: [
      { freq: 659.25, delay: 0, dur: 0.16, gain: 0.16, attack: 0.01, harmonic: 0.1 },
      { freq: 493.88, delay: 0.075, dur: 0.18, gain: 0.16, attack: 0.01, harmonic: 0.08 },
      { freq: 392.0, delay: 0.15, dur: 0.26, gain: 0.15, attack: 0.012, harmonic: 0.06 },
    ],
    // Soft pleasant fifth when a friend enters the voice room
    peer_join: [
      { freq: 493.88, delay: 0, dur: 0.15, gain: 0.14, attack: 0.01, harmonic: 0.12 },
      { freq: 739.99, delay: 0.075, dur: 0.24, gain: 0.15, attack: 0.012, harmonic: 0.1 },
    ],
    // Soft warm downward fourth when a friend leaves
    peer_leave: [
      { freq: 523.25, delay: 0, dur: 0.14, gain: 0.13, attack: 0.01, harmonic: 0.08 },
      { freq: 392.0, delay: 0.075, dur: 0.22, gain: 0.13, attack: 0.012, harmonic: 0.06 },
    ],
    // Classic Discord-style Mute: crisp soft low descending double-pluck (ba-dum down)
    mute: [
      { freq: 330.0, endFreq: 295.0, delay: 0, dur: 0.065, gain: 0.18, attack: 0.005, type: 'sine', harmonic: 0.08 },
      { freq: 245.0, endFreq: 205.0, delay: 0.055, dur: 0.085, gain: 0.19, attack: 0.005, type: 'sine', harmonic: 0.06 },
    ],
    // Classic Discord-style Unmute: crisp soft ascending double-pluck (da-dum up)
    unmute: [
      { freq: 262.0, endFreq: 295.0, delay: 0, dur: 0.06, gain: 0.17, attack: 0.005, type: 'sine', harmonic: 0.1 },
      { freq: 392.0, endFreq: 440.0, delay: 0.052, dur: 0.09, gain: 0.19, attack: 0.005, type: 'sine', harmonic: 0.12 },
    ],
    record_start: [
      { freq: 587.33, endFreq: 739.99, delay: 0, dur: 0.095, gain: 0.14, attack: 0.008, harmonic: 0.1 },
    ],
    // Soft warm melodic ringback
    ring_outgoing: [
      { freq: 440.0, delay: 0, dur: 0.34, gain: 0.12, attack: 0.018, harmonic: 0.1 },
      { freq: 554.37, delay: 0.22, dur: 0.42, gain: 0.12, attack: 0.02, harmonic: 0.08 },
    ],
    // Melodic warm kalimba-like incoming call phrase
    ring_incoming: [
      { freq: 440.0, delay: 0, dur: 0.22, gain: 0.17, attack: 0.012, harmonic: 0.16 },
      { freq: 554.37, delay: 0.13, dur: 0.22, gain: 0.18, attack: 0.012, harmonic: 0.16 },
      { freq: 659.25, delay: 0.26, dur: 0.24, gain: 0.19, attack: 0.012, harmonic: 0.15 },
      { freq: 880.0, delay: 0.39, dur: 0.38, gain: 0.17, attack: 0.015, harmonic: 0.12 },
      { freq: 440.0, delay: 0.85, dur: 0.22, gain: 0.15, attack: 0.012, harmonic: 0.14 },
      { freq: 554.37, delay: 0.98, dur: 0.22, gain: 0.16, attack: 0.012, harmonic: 0.14 },
      { freq: 659.25, delay: 1.11, dur: 0.24, gain: 0.17, attack: 0.012, harmonic: 0.13 },
      { freq: 880.0, delay: 1.24, dur: 0.38, gain: 0.15, attack: 0.015, harmonic: 0.1 },
    ],
  };

  playMelodicCueSteps(specs[kind]);
}

export interface RuneAndroidBridge {
  notify?: (title: string, body: string) => void;
  installApk?: (apkPath: string) => void;
  requestPermissions?: () => void;
  openExternalUrl?: (url: string) => void;
  setAudioMode?: (mode: 'idle' | 'voice' | 'music') => void;
}

export function getAndroidBridge(): RuneAndroidBridge | null {
  if (typeof window === 'undefined') return null;
  const w = window as unknown as { __RUNE_ANDROID__?: RuneAndroidBridge };
  return w.__RUNE_ANDROID__ ?? null;
}

export function showOsNotification(title: string, body: string): void {
  if (typeof window === 'undefined') return;
  const android = getAndroidBridge();
  if (android?.notify) {
    try {
      android.notify(title, body);
      return;
    } catch {
      // Fall through to Web Notification API.
    }
  }
  if (typeof Notification === 'undefined') return;
  if (Notification.permission === 'granted') {
    try {
      new Notification(title, { body, silent: true });
    } catch {
      // Ignore notification restrictions in webview.
    }
  }
}

export async function requestOsNotificationPermission(): Promise<boolean> {
  if (typeof window === 'undefined') return false;
  const android = getAndroidBridge();
  if (android) {
    try {
      android.requestPermissions?.();
    } catch {
      // Ignore bridge error.
    }
    return true;
  }
  if (typeof Notification === 'undefined') return false;
  if (Notification.permission === 'granted') return true;
  if (Notification.permission === 'denied') return false;
  try {
    const res = await Notification.requestPermission();
    return res === 'granted';
  } catch {
    return false;
  }
}
