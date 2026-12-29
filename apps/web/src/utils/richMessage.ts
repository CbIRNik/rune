import {
  CallLogEvent,
  ForumPostMeta,
  MessageAttachment,
  VoiceNote,
  WhisperRecipientRef,
} from '../types/rune';
import { sanitizeAttachment } from './safeDownload';

/**
 * Invisible sentinel prefix embedded inside the E2EE encrypted message body.
 * Plain text messages without rich metadata are left untouched as raw UTF-8 strings.
 */
const RICH_PREFIX = '\u2063RUNE_RICH\u2063';

export interface RichMessagePayload {
  text?: string;
  replyTo?: {
    senderName: string;
    excerpt: string;
  };
  forwardedFrom?: {
    senderName: string | null;
    originalTime: string;
  };
  voiceNote?: VoiceNote;
  attachment?: MessageAttachment;
  whisperTo?: WhisperRecipientRef[];
  callEvent?: CallLogEvent;
  forumPost?: ForumPostMeta;
}

export interface DecodedRichMessage {
  text: string;
  replyTo?: {
    senderName: string;
    excerpt: string;
  };
  forwardedFrom?: {
    senderName: string | null;
    originalTime: string;
  };
  voiceNote?: VoiceNote;
  attachment?: MessageAttachment;
  whisperTo?: WhisperRecipientRef[];
  callEvent?: CallLogEvent;
  forumPost?: ForumPostMeta;
}

export function encodeRichMessage(payload: RichMessagePayload): string {
  const text = payload.text ?? '';
  const hasMeta = Boolean(
    payload.replyTo ||
      payload.forwardedFrom ||
      payload.voiceNote ||
      payload.attachment ||
      (payload.whisperTo && payload.whisperTo.length > 0) ||
      payload.callEvent ||
      payload.forumPost,
  );
  if (!hasMeta) {
    return text;
  }
  const compact: Record<string, unknown> = { t: text };
  if (payload.replyTo) compact.r = payload.replyTo;
  if (payload.forwardedFrom) compact.f = payload.forwardedFrom;
  if (payload.voiceNote) compact.v = payload.voiceNote;
  if (payload.attachment) compact.a = payload.attachment;
  if (payload.whisperTo && payload.whisperTo.length > 0) compact.w = payload.whisperTo;
  if (payload.callEvent) compact.c = payload.callEvent;
  if (payload.forumPost) compact.p = payload.forumPost;
  return `${RICH_PREFIX}${JSON.stringify(compact)}`;
}

export function decodeRichMessage(rawBody: string): DecodedRichMessage {
  if (!rawBody || !rawBody.startsWith(RICH_PREFIX)) {
    return { text: rawBody };
  }
  try {
    const parsed = JSON.parse(rawBody.slice(RICH_PREFIX.length)) as {
      t?: unknown;
      r?: { senderName?: unknown; excerpt?: unknown };
      f?: { senderName?: unknown; originalTime?: unknown };
      v?: VoiceNote;
      a?: MessageAttachment;
      w?: Array<{ id?: unknown; name?: unknown }>;
      c?: CallLogEvent;
      p?: ForumPostMeta;
    };
    const result: DecodedRichMessage = {
      text: typeof parsed.t === 'string' ? parsed.t : '',
    };
    if (
      parsed.r &&
      typeof parsed.r.senderName === 'string' &&
      typeof parsed.r.excerpt === 'string'
    ) {
      result.replyTo = {
        senderName: parsed.r.senderName,
        excerpt: parsed.r.excerpt,
      };
    }
    if (parsed.f && typeof parsed.f.originalTime === 'string') {
      result.forwardedFrom = {
        senderName: typeof parsed.f.senderName === 'string' ? parsed.f.senderName : null,
        originalTime: parsed.f.originalTime,
      };
    }
    if (parsed.v && typeof parsed.v.durationSec === 'number' && Array.isArray(parsed.v.bars)) {
      result.voiceNote = parsed.v;
    }
    if (parsed.a && typeof parsed.a.filename === 'string') {
      result.attachment = sanitizeAttachment(parsed.a);
    }
    if (Array.isArray(parsed.w)) {
      const valid = parsed.w
        .filter((x) => x && typeof x.id === 'string' && typeof x.name === 'string')
        .map((x) => ({ id: x.id as string, name: x.name as string }));
      if (valid.length > 0) result.whisperTo = valid;
    }
    if (parsed.c && typeof parsed.c.kind === 'string') {
      result.callEvent = parsed.c;
    }
    if (parsed.p && typeof parsed.p.threadId === 'string') {
      result.forumPost = parsed.p;
    }
    return result;
  } catch {
    return { text: rawBody };
  }
}

export function previewFromRichBody(
  rawBody: string,
  voiceLabel: string,
): string {
  const decoded = decodeRichMessage(rawBody);
  if (decoded.callEvent) {
    if (decoded.callEvent.kind === 'completed' && typeof decoded.callEvent.durationSec === 'number') {
      const s = Math.max(0, Math.floor(decoded.callEvent.durationSec));
      const m = Math.floor(s / 60);
      const sec = s % 60;
      return `📞 ${m}:${String(sec).padStart(2, '0')}`;
    }
    return decoded.callEvent.kind === 'declined' ? '📞 Отклонён' : '📞 Пропущенный звонок';
  }
  if (decoded.forumPost?.title) return decoded.forumPost.title;
  if (decoded.voiceNote) return voiceLabel;
  if (decoded.attachment) return decoded.attachment.filename;
  return decoded.text;
}
