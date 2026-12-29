/**
 * Pure UI/protocol helpers extracted from `App.tsx`.
 */

import { DEFAULT_DM_CHANNEL_ID, isHex64, isUuid } from '../api/daemonClient';
import { dmWireScopeId, groupWireScopeId, guildWireScopeId } from '../api/hydrator';
import type { Locale } from '../i18n';
import {
  CUSTOM_MEMBER_ROLE_ID_MIN,
  DEFAULT_PRIVACY_SETTINGS,
  type DirectChat,
  type GroupChat,
  type Guild,
  type LocalProfile,
} from '../types/rune';
import { isDangerousMime, triggerSafeAttachmentDownload } from '../utils/safeDownload';

export function formatNowTime(): string {
  const now = new Date();
  return `${String(now.getHours()).padStart(2, '0')}:${String(now.getMinutes()).padStart(2, '0')}`;
}

export function readFileAsDataUrl(file: File): Promise<string> {
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => {
      if (typeof reader.result === 'string') resolve(reader.result);
      else reject(new Error('Failed to read file'));
    };
    reader.onerror = () => reject(reader.error ?? new Error('File read error'));
    reader.readAsDataURL(file);
  });
}

export function dataUrlToBase64(dataUrl: string): string {
  const idx = dataUrl.indexOf(',');
  return idx >= 0 ? dataUrl.slice(idx + 1) : dataUrl;
}

export function triggerBrowserDownload(filename: string, url: string, revokeAfter = false): void {
  triggerSafeAttachmentDownload(filename, url, revokeAfter);
}

const PREVIEW_SEED_WORDS_RU = [
  'север', 'базальт', 'железо', 'очаг', 'мороз', 'руна', 'кедр', 'ледник',
  'молот', 'фьорд', 'искра', 'гранит', 'щит', 'гавань', 'фонарь', 'клинок',
  'кварц', 'ворон', 'ясень', 'маяк', 'вершина', 'долина', 'сосна', 'камень',
];

const PREVIEW_SEED_WORDS_EN = [
  'frost', 'basalt', 'iron', 'hearth', 'north', 'rune', 'cedar', 'glacier',
  'anvil', 'fjord', 'ember', 'granite', 'shield', 'harbor', 'lantern', 'blade',
  'quartz', 'raven', 'timber', 'beacon', 'summit', 'valley', 'spruce', 'stone',
];

export function generatePreviewMnemonic(count: 12 | 24, locale: Locale): string {
  const pool = [...(locale === 'en' ? PREVIEW_SEED_WORDS_EN : PREVIEW_SEED_WORDS_RU)];
  for (let i = pool.length - 1; i > 0; i -= 1) {
    const j = Math.floor(Math.random() * (i + 1));
    [pool[i], pool[j]] = [pool[j], pool[i]];
  }
  return pool.slice(0, count).join(' ');
}

export function customRoleIdForMember(memberId: string): number {
  let acc = 0;
  for (let i = 0; i < memberId.length; i += 1) {
    acc = (acc * 33 + memberId.charCodeAt(i)) >>> 0;
  }
  return CUSTOM_MEMBER_ROLE_ID_MIN + (acc % 1_900_000);
}

export function isPrivateNodeMode(relayMode: string, storageMode: string): boolean {
  const rm = (relayMode || '').trim().toLowerCase();
  const sm = (storageMode || '').trim().toLowerCase();
  return (
    rm === 'private' ||
    rm === 'invite_only' ||
    sm === 'private' ||
    sm === 'invite_only'
  );
}

export function wireScopeToUiKey(scopeId: string, channelId: string): string {
  if (scopeId.startsWith('guild:')) return channelId;
  if (scopeId.startsWith('group:')) return scopeId.slice('group:'.length);
  if (scopeId.startsWith('dm:')) {
    const parts = scopeId.split(':');
    return parts.length >= 3 ? parts[2] : parts[1];
  }
  return channelId || scopeId;
}

/**
 * Sniffs common audio container magic bytes (RIFF WAV, ISO BMFF MP4/M4A, WebM EBML, Ogg)
 * and clamps executable/dangerous MIME types to `application/octet-stream`.
 */
export function resolveSafeBlobMimeType(
  bytes: Uint8Array,
  declaredMime?: string | null,
): string {
  let resolvedMime = declaredMime || 'application/octet-stream';
  if (bytes.length >= 12) {
    if (
      bytes[0] === 0x52 &&
      bytes[1] === 0x49 &&
      bytes[2] === 0x46 &&
      bytes[3] === 0x46 &&
      bytes[8] === 0x57 &&
      bytes[9] === 0x41 &&
      bytes[10] === 0x56 &&
      bytes[11] === 0x45
    ) {
      resolvedMime = 'audio/wav';
    } else if (
      bytes[4] === 0x66 &&
      bytes[5] === 0x74 &&
      bytes[6] === 0x79 &&
      bytes[7] === 0x70
    ) {
      if (resolvedMime.startsWith('audio/') || resolvedMime === 'application/octet-stream') {
        resolvedMime = 'audio/mp4';
      }
    } else if (
      bytes[0] === 0x1a &&
      bytes[1] === 0x45 &&
      bytes[2] === 0xdf &&
      bytes[3] === 0xa3
    ) {
      if (resolvedMime.startsWith('audio/') || resolvedMime === 'application/octet-stream') {
        resolvedMime = 'audio/webm';
      }
    } else if (
      bytes[0] === 0x4f &&
      bytes[1] === 0x67 &&
      bytes[2] === 0x67 &&
      bytes[3] === 0x53
    ) {
      resolvedMime = 'audio/ogg';
    }
  }
  return isDangerousMime(resolvedMime) ? 'application/octet-stream' : resolvedMime;
}

export interface ForwardWireCommandParams {
  sourceScopeId: string;
  sourceChannelId: string;
  targetPeer: string | null;
  targetChatId: string | null;
  targetGuildId: string | null;
  targetChannelId: string | null;
  targetGroupId: string | null;
  targetPrivacyLevel: DirectChat['chatType'] | GroupChat['chatType'] | 'common';
}

/**
 * Resolves daemon wire source & target coordinates for `ClientCommand::ForwardMessage`.
 * Returns `null` if either source or target cannot be mapped to a valid daemon scope/UUID.
 */
export function resolveForwardWireEndpoints(params: {
  sourceUiScopeId: string;
  sourceMsgId: string;
  targetUiScopeId: string;
  dmChats: DirectChat[];
  groups: GroupChat[];
  guilds: Guild[];
}): ForwardWireCommandParams | null {
  const { sourceUiScopeId, sourceMsgId, targetUiScopeId, dmChats, groups, guilds } = params;
  if (!isUuid(sourceMsgId)) return null;

  const srcDm = dmChats.find((c) => c.id === sourceUiScopeId);
  const srcGroup = groups.find((g) => g.id === sourceUiScopeId);
  const srcGuild = guilds.find((g) => g.channels.some((ch) => ch.id === sourceUiScopeId));

  let sourceScopeId: string | null = null;
  let sourceChannelId = DEFAULT_DM_CHANNEL_ID;
  if (srcDm && srcDm.peerRuneId && isHex64(srcDm.peerRuneId)) {
    sourceScopeId = dmWireScopeId(srcDm.peerRuneId, isUuid(srcDm.id) ? srcDm.id : null);
  } else if (srcGroup && isHex64(srcGroup.id)) {
    sourceScopeId = groupWireScopeId(srcGroup.id);
  } else if (srcGuild && isHex64(srcGuild.id) && isUuid(sourceUiScopeId)) {
    sourceScopeId = guildWireScopeId(srcGuild.id);
    sourceChannelId = sourceUiScopeId;
  }
  if (!sourceScopeId) return null;

  const targetDm = dmChats.find((c) => c.id === targetUiScopeId);
  const targetGroup = groups.find((g) => g.id === targetUiScopeId);
  const targetGuild = guilds.find((g) => g.channels.some((ch) => ch.id === targetUiScopeId));

  if (targetDm && targetDm.peerRuneId && isHex64(targetDm.peerRuneId)) {
    return {
      sourceScopeId,
      sourceChannelId,
      targetPeer: targetDm.peerRuneId,
      targetChatId: isUuid(targetDm.id) ? targetDm.id : null,
      targetGuildId: null,
      targetChannelId: null,
      targetGroupId: null,
      targetPrivacyLevel: targetDm.chatType,
    };
  }
  if (targetGroup && isHex64(targetGroup.id)) {
    return {
      sourceScopeId,
      sourceChannelId,
      targetPeer: null,
      targetChatId: null,
      targetGuildId: null,
      targetChannelId: null,
      targetGroupId: targetGroup.id,
      targetPrivacyLevel: targetGroup.chatType,
    };
  }
  if (targetGuild && isHex64(targetGuild.id) && isUuid(targetUiScopeId)) {
    return {
      sourceScopeId,
      sourceChannelId,
      targetPeer: null,
      targetChatId: null,
      targetGuildId: targetGuild.id,
      targetChannelId: targetUiScopeId,
      targetGroupId: null,
      targetPrivacyLevel: 'common',
    };
  }
  return null;
}

export const FALLBACK_EMPTY_PROFILE: LocalProfile = {
  id: 'empty',
  displayName: 'Rune',
  title: 'Rune',
  bio: '',
  runeId: 'rune',
  status: 'online',
  biometricEnabled: false,
  privacySettings: DEFAULT_PRIVACY_SETTINGS,
  devices: [
    {
      id: 'dev-empty',
      label: 'Device',
      runeId: 'othala',
      activeNow: true,
      lastSeen: '',
    },
  ],
};
