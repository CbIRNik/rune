import React, { Suspense, lazy, useCallback, useEffect, useMemo, useRef, useState } from 'react';
import {
  AlertCircle,
  ArrowDownRight,
  ArrowLeft,
  ArrowUp,
  Check,
  CheckCheck,
  Clock,
  Copy,
  Download,
  Edit3,
  ExternalLink,
  Eye,
  EyeOff,
  FileArchive,
  FileUp,
  Flame,
  Forward,
  Hash,
  Image as ImageIcon,
  KeyRound,
  Lock,
  MessageSquareReply,
  MessagesSquare,
  Mic,
  PanelRight,
  Paperclip,
  Pause,
  Pencil,
  Phone,
  PhoneCall,
  PhoneMissed,
  PhoneOff,
  Play,
  Plus,
  Radio,
  RotateCcw,
  Search,
  Server,
  Trash2,
  Upload,
  UserPlus,
  Users,
  Volume2,
  X,
} from 'lucide-react';
import { PluginStatusWire } from '../api/daemonClient';
import { useI18n } from '../i18n';
import { MusicRoomState, RemotePeerMedia } from '../media/voiceRtc';
import {
  ActiveScreenStream,
  canDowngradeChatLevel,
  canForwardMessage,
  ChatMessage,
  Contact,
  DirectChat,
  ForumPostMeta,
  GroupChat,
  GuildChannel,
  LocalProfile,
  MediaDeviceSettings,
  MessageAttachment,
  PRIVACY_RANK,
  PrivacyLevel,
  ScreenStreamConfig,
  StreamQualityPreset,
  VoiceNote,
  WhisperRecipientRef,
} from '../types/rune';
import { playVoiceSound } from '../utils/profileMeta';
import { RuneVoiceRecorder } from '../utils/voiceRecorder';
import { ContextMenu, ContextMenuItem, ContextMenuState } from './ContextMenu';
import { PrivacyIcon } from './PrivacyIcon';
import { RuneCrystal3D } from './RuneCrystal3D';
import { AvatarMark, RuneBrandMark } from './RuneEmblem';
import type {
  GroupRingingPeer,
  OutgoingCallInfo,
  VoiceStageParticipant,
} from './VoiceRoomStage';

const LazyVoiceRoomStage = lazy(() =>
  import('./VoiceRoomStage').then((m) => ({ default: m.VoiceRoomStage })),
);
const LazyScreenStreamStage = lazy(() =>
  import('./ScreenStreamStage').then((m) => ({ default: m.ScreenStreamStage })),
);

interface PendingAttachment {
  id: string;
  file: File;
  previewUrl?: string;
  filename: string;
  sizeBytes: number;
  sizeLabel: string;
  mimeType: string;
  isImage: boolean;
}

export type ActiveChatMode = 'guild' | 'dm' | 'group';

export interface WhisperCandidate {
  id: string;
  displayName: string;
  avatarUrl?: string;
}

export interface RecentCallBannerInfo {
  roomKey: string;
  wireRoomId: string;
  label: string;
  peerStillInRoom: boolean;
  expiresAt: number;
}

interface ChatHallProps {
  mode: ActiveChatMode;
  currentUser: LocalProfile;
  channel: GuildChannel | null;
  dmChat: DirectChat | null;
  groupChat: GroupChat | null;
  messages: ChatMessage[];
  privacyModesEnabled: boolean;
  freshMessageId: string | null;
  secretPinConfigured: boolean;
  secretUnlocked: boolean;
  antiSpyBlur: boolean;
  showMembers: boolean;
  selfRuneId?: string;
  nodeLimitMb: number;
  mentionCandidates: string[];
  whisperCandidates: WhisperCandidate[];
  canDeleteAny: boolean;
  canDowngradeActiveGroup: boolean;
  isInActiveCall: boolean;
  activeVoiceRoomId: string | null;
  voiceViewMode: 'room' | 'chat';
  isGuildVoiceChannel: boolean;
  outgoingCall: OutgoingCallInfo | null;
  ringingGroupPeers?: GroupRingingPeer[];
  voiceStageParticipants: VoiceStageParticipant[];
  remoteVoiceMedia: Record<string, RemotePeerMedia>;
  voiceInvitableContacts: Contact[];
  micMuted: boolean;
  deafened: boolean;
  micAvailable: boolean;
  micError: string | null;
  cameraEnabled: boolean;
  localCameraStream: MediaStream | null;
  peerVolumes: Record<string, number>;
  activeScreenStream: ActiveScreenStream | null;
  streamConfig: ScreenStreamConfig;
  mediaSettings: MediaDeviceSettings;
  watchedStreamPeerIds: string[];
  localMusicState: MusicRoomState | null;
  remoteMusicSessions: Record<string, MusicRoomState>;
  listenedMusicHostId: string | null;
  musicAllowEveryone: boolean;
  musicVolume: number;
  musicMuted: boolean;
  musicSyncHostVolume: boolean;
  musicError: string | null;
  youtubePlugin: PluginStatusWire | null;
  pluginBusy: boolean;
  openMusicDrawerSignal?: number;
  isVoiceFullscreen: boolean;
  onToggleVoiceFullscreen: () => void;
  onInstallYoutubePlugin: () => void;
  onAddMusicUrl: (hostPeerId: string, url: string) => void;
  onAddLocalAudioFiles: (files: File[]) => void;
  onMusicTogglePlay: (hostPeerId: string) => void;
  onMusicSeek: (hostPeerId: string, positionMs: number) => void;
  onMusicNext: (hostPeerId: string) => void;
  onMusicPrevious: (hostPeerId: string) => void;
  onMusicStopLocal: () => void;
  onListenMusicHost: (hostPeerId: string | null) => void;
  onMusicRemoveQueueItem: (hostPeerId: string, trackId: string) => void;
  onMusicReorderQueue: (hostPeerId: string, fromIndex: number, toIndex: number) => void;
  onMusicPlayQueueItem: (hostPeerId: string, trackId: string) => void;
  onMusicToggleAllowEveryone: () => void;
  onSetMusicVolume: (volume: number) => void;
  onToggleMusicMute: () => void;
  onToggleSyncHostVolume: () => void;
  getMusicEqBars: (hostPeerId: string, barCount: number) => number[];
  recentCallBanner: RecentCallBannerInfo | null;
  activeVoiceChannelName: string;
  voiceSframeActive?: boolean;
  onSetVoiceViewMode: (next: 'room' | 'chat') => void;
  onCancelOutgoingCall: () => void;
  onCancelRingingPeer?: (peerId: string) => void;
  onWatchStream: (peerId: string) => void;
  onStopWatchingStream: (peerId: string) => void;
  onReconnectCall: () => void;
  onDismissRecentCall: () => void;
  onSelectStreamPresetLive: (preset: StreamQualityPreset) => void;
  onOpenStreamSettings: () => void;
  onStopScreenStream: () => void;
  onToggleCamera: () => void;
  onRetryMic: () => void;
  onUnlockAudio: () => void;
  onToggleCall: () => void;
  onToggleMic: () => void;
  onToggleDeafen: () => void;
  onLeaveVoice: () => void;
  onSetPeerVolume: (peerId: string, volume: number) => void;
  onInviteToCall: (contact: Contact) => void;
  onInspectPeerProfile?: () => void;
  onAddPeerToGroup?: () => void;
  onRenameActiveDmChat?: () => void;
  onConfigureSecretPin: (password: string) => void;
  onUnlockSecretLayer: (password: string) => void;
  onLockSecretLayer: () => void;
  onToggleAntiSpyBlur: () => void;
  onForceEnableAntiSpyBlur: () => void;
  onBurnSuperSecret: (burnForBoth: boolean) => void;
  onDowngradeChatPrivacy: (newLevel: PrivacyLevel) => void;
  onDeleteActiveDmChat?: () => void;
  onOpenSearch: () => void;
  onOpenAddServer: () => void;
  onOpenNewChat: () => void;
  onOpenNodes?: () => void;
  onCopyContactRune: () => void;
  onForwardMessage: (msg: ChatMessage) => void;
  onSendMessage: (
    text: string,
    privacyLevel: PrivacyLevel,
    replyTo?: { senderName: string; excerpt: string },
    ttlSecs?: number | null,
    forumPost?: ForumPostMeta,
  ) => void;
  onSendWhisper: (
    recipients: WhisperRecipientRef[],
    text: string,
    ttlSecs?: number | null,
  ) => void;
  onSendVoiceNote: (
    voiceNote: VoiceNote,
    privacyLevel: PrivacyLevel,
    ttlSecs?: number | null,
  ) => void;
  onPickFile: (
    fileInfo: {
      filename: string;
      sizeBytes: number;
      sizeLabel: string;
      mimeType: string;
      file?: File;
      caption?: string;
    },
    privacyLevel: PrivacyLevel,
  ) => void;
  onDownloadAttachment: (attachment: MessageAttachment, senderId: string) => void;
  onResolveAttachmentUrl: (
    attachment: { id: string; dataUrl?: string; blobRefJson?: string; mimeType?: string },
    senderId: string,
  ) => Promise<string | null>;
  onEditMessage: (msgId: string, newBody: string) => void;
  onDeleteMessage: (msgId: string) => void;
  onRetryMessage?: (msgId: string) => void;
  onDismissFailedMessage?: (msgId: string) => void;
  onToggleMembers: () => void;
  onMobileBack?: () => void;
  onNotify: (msg: string) => void;
}

function formatDuration(sec: number): string {
  const safe = Math.max(0, Math.floor(sec));
  const m = Math.floor(safe / 60);
  const s = safe % 60;
  return `${m}:${String(s).padStart(2, '0')}`;
}

function formatCallDurationHuman(sec: number, locale: 'ru' | 'en'): string {
  const safe = Math.max(0, Math.floor(sec));
  const h = Math.floor(safe / 3600);
  const m = Math.floor((safe % 3600) / 60);
  const s = safe % 60;
  if (locale === 'en') {
    if (h > 0) return `${h}h ${m}m ${s}s`;
    if (m > 0) return `${m}m ${s}s`;
    return `${s}s`;
  }
  if (h > 0) return `${h} ч ${m} мин`;
  if (m > 0) return `${m} мин ${s} сек`;
  return `${s} сек`;
}

const ALL_LEVELS: PrivacyLevel[] = ['common', 'shadow', 'secret', 'super_secret'];

const SpoilerChip: React.FC<{ text: string }> = ({ text }) => {
  const { t } = useI18n();
  const [revealed, setRevealed] = useState(false);
  return (
    <button
      type="button"
      className={`msg-spoiler ${revealed ? 'revealed' : ''}`}
      onClick={() => setRevealed((v) => !v)}
      title={revealed ? t('spoilerHide') : t('spoilerShow')}
    >
      {text}
    </button>
  );
};

function renderFormattedBody(text: string): React.ReactNode {
  const blockParts = text.split(/(```[\s\S]*?```)/g);
  return blockParts.map((block, bIdx) => {
    if (block.startsWith('```') && block.endsWith('```') && block.length >= 6) {
      const inner = block.slice(3, -3).replace(/^\w+\n/, '').trim();
      return (
        <pre key={`pre-${bIdx}`} className="msg-code-block">
          <code>{inner}</code>
        </pre>
      );
    }

    const tokenRegex = /(`[^`]+`|\|\|[^|]+\|\||\*\*[^*]+\*\*|@[A-Za-zА-Яа-яЁё0-9_-]+)/g;
    const tokens = block.split(tokenRegex);
    return (
      <React.Fragment key={`blk-${bIdx}`}>
        {tokens.map((tok, idx) => {
          if (!tok) return null;
          if (tok.startsWith('`') && tok.endsWith('`') && tok.length > 2) {
            return <code key={idx}>{tok.slice(1, -1)}</code>;
          }
          if (tok.startsWith('||') && tok.endsWith('||') && tok.length > 4) {
            return <SpoilerChip key={idx} text={tok.slice(2, -2)} />;
          }
          if (tok.startsWith('**') && tok.endsWith('**') && tok.length > 4) {
            return (
              <strong key={idx} style={{ color: 'var(--text-strong)' }}>
                {tok.slice(2, -2)}
              </strong>
            );
          }
          if (tok.startsWith('@') && tok.length > 1) {
            return (
              <span key={idx} className="msg-mention">
                {tok}
              </span>
            );
          }
          return <React.Fragment key={idx}>{tok}</React.Fragment>;
        })}
      </React.Fragment>
    );
  });
}

const SAFE_RASTER_IMAGE_DATA_URL_RE = /^data:image\/(?:png|jpe?g|webp|gif|bmp|avif);base64,/i;

function sanitizeExternalHttpUrl(raw: string | undefined | null): string | null {
  if (!raw) return null;
  try {
    const parsed = new URL(raw.trim());
    if (parsed.protocol === 'https:' || parsed.protocol === 'http:') {
      return parsed.toString();
    }
  } catch {
    // Reject malformed or non-HTTP(S) URLs (e.g. javascript:, data:, file:)
  }
  return null;
}

function sanitizeImageSrcUrl(raw: string | undefined | null): string | null {
  if (!raw) return null;
  const trimmed = raw.trim();
  if (trimmed.startsWith('blob:')) return trimmed;
  if (SAFE_RASTER_IMAGE_DATA_URL_RE.test(trimmed)) return trimmed;
  return null;
}

function isImageAttachment(att: MessageAttachment): boolean {
  if (att.mimeType) {
    const m = att.mimeType.toLowerCase();
    // Explicitly exclude SVG from inline image rendering (prevents embedded script/XSS vectors).
    if (m.startsWith('image/') && !m.includes('svg')) return true;
  }
  return /\.(png|jpe?g|webp|gif|bmp|avif)$/i.test(att.filename);
}

const ImageAttachmentCard: React.FC<{
  attachment: MessageAttachment;
  senderId: string;
  blurred: boolean;
  onResolveUrl: ChatHallProps['onResolveAttachmentUrl'];
  onDownload: () => void;
  onPreview: (url: string, filename: string) => void;
}> = React.memo(({ attachment, senderId, blurred, onResolveUrl, onDownload, onPreview }) => {
  const { locale } = useI18n();
  const [resolvedUrl, setResolvedUrl] = useState<string | null>(
    sanitizeImageSrcUrl(attachment.dataUrl),
  );
  const [loading, setLoading] = useState(false);

  useEffect(() => {
    if (attachment.dataUrl) {
      setResolvedUrl(sanitizeImageSrcUrl(attachment.dataUrl));
      return;
    }
    if (!attachment.blobRefJson) return;
    let cancelled = false;
    setLoading(true);
    void onResolveUrl(attachment, senderId)
      .then((url) => {
        if (!cancelled && url) setResolvedUrl(sanitizeImageSrcUrl(url));
      })
      .finally(() => {
        if (!cancelled) setLoading(false);
      });
    return () => {
      cancelled = true;
    };
  }, [attachment, senderId, onResolveUrl]);

  if (!resolvedUrl) {
    return (
      <div className="file-card">
        <div className="file-icon">
          <ImageIcon size={15} color="var(--gold-hover)" />
        </div>
        <div style={{ minWidth: 0, flex: 1 }}>
          <div className="file-name">{attachment.filename}</div>
          <div className="file-size">
            {loading
              ? locale === 'en'
                ? 'Decrypting image…'
                : 'Расшифровка изображения…'
              : attachment.sizeLabel}
          </div>
        </div>
        <button
          type="button"
          className="icon-btn"
          style={{ width: 28, height: 28, flexShrink: 0 }}
          onClick={onDownload}
          title={locale === 'en' ? 'Download image' : 'Скачать изображение'}
        >
          <Download size={13.5} />
        </button>
      </div>
    );
  }

  return (
    <div className={`msg-inline-image-wrap ${blurred ? 'blurred' : ''}`}>
      <button
        type="button"
        className="msg-inline-image-btn"
        onClick={() => onPreview(resolvedUrl, attachment.filename)}
        title={attachment.filename}
      >
        <img src={resolvedUrl} alt={attachment.filename} className="msg-inline-image" />
      </button>
      <div className="msg-inline-image-bar">
        <span className="msg-inline-image-name">
          {attachment.filename} · {attachment.sizeLabel}
        </span>
        <button
          type="button"
          className="icon-btn"
          style={{ width: 24, height: 24 }}
          onClick={onDownload}
          title={locale === 'en' ? 'Download image' : 'Скачать'}
        >
          <Download size={12.5} />
        </button>
      </div>
    </div>
  );
});

const VoiceNoteCard: React.FC<{
  note: VoiceNote;
  senderId: string;
  onResolveUrl: ChatHallProps['onResolveAttachmentUrl'];
}> = ({ note, senderId, onResolveUrl }) => {
  const { t } = useI18n();
  const [playing, setPlaying] = useState(false);
  const [progress, setProgress] = useState(0);
  const [speed, setSpeed] = useState<1 | 1.5 | 2>(1);
  const [isScrubbing, setIsScrubbing] = useState(false);
  const [hoverRatio, setHoverRatio] = useState<number | null>(null);
  const [eqTick, setEqTick] = useState(0);
  const [actualDuration, setActualDuration] = useState<number>(note.durationSec);
  const [resolvedAudioUrl, setResolvedAudioUrl] = useState<string | undefined>(note.audioDataUrl);
  const waveRef = useRef<HTMLDivElement | null>(null);
  const audioRef = useRef<HTMLAudioElement | null>(null);
  const pendingPlayRef = useRef(false);
  const resolvingRef = useRef(false);
  const lastTimeSampleRef = useRef<{ time: number; at: number }>({ time: 0, at: 0 });

  const resolveBlobIfNeeded = useCallback(async (): Promise<string | undefined> => {
    if (note.audioDataUrl) {
      setResolvedAudioUrl(note.audioDataUrl);
      return note.audioDataUrl;
    }
    if (resolvedAudioUrl) return resolvedAudioUrl;
    if (!note.audioBlobRefJson || resolvingRef.current) return undefined;
    resolvingRef.current = true;
    try {
      const url = await onResolveUrl(
        {
          id: note.id,
          blobRefJson: note.audioBlobRefJson,
          mimeType: undefined,
        },
        senderId,
      );
      if (url) {
        setResolvedAudioUrl(url);
        return url;
      }
      return undefined;
    } finally {
      resolvingRef.current = false;
    }
  }, [note.audioBlobRefJson, note.audioDataUrl, note.id, onResolveUrl, resolvedAudioUrl, senderId]);

  useEffect(() => {
    if (note.audioDataUrl) {
      setResolvedAudioUrl(note.audioDataUrl);
      return;
    }
    if (!note.audioBlobRefJson) return;
    let cancelled = false;
    void resolveBlobIfNeeded().then((url) => {
      if (!cancelled && url) setResolvedAudioUrl(url);
    });
    return () => {
      cancelled = true;
    };
  }, [note.audioBlobRefJson, note.audioDataUrl, resolveBlobIfNeeded]);

  const normalizedBars = useMemo(() => {
    const target = 36;
    if (note.bars.length === target) return note.bars;
    return Array.from({ length: target }, (_, i) => {
      const srcIdx = Math.floor((i / target) * note.bars.length);
      const base = note.bars[srcIdx] ?? 42;
      const waveMod = Math.sin(i * 0.85) * 8;
      return Math.max(14, Math.min(96, Math.round(base + waveMod)));
    });
  }, [note.bars]);

  const stopAndResetAudio = useCallback((audio: HTMLAudioElement | null) => {
    pendingPlayRef.current = false;
    if (audio) {
      try {
        audio.pause();
        audio.currentTime = 0;
      } catch {
        // Ignore reset race.
      }
    }
    setPlaying(false);
    setProgress(0);
    lastTimeSampleRef.current = { time: 0, at: 0 };
  }, []);

  // Pause this note automatically when another voice note starts playing
  useEffect(() => {
    const onOtherPlay = (ev: Event) => {
      const otherId = (ev as CustomEvent<string>).detail;
      if (otherId !== note.id && audioRef.current && !audioRef.current.paused) {
        audioRef.current.pause();
        setPlaying(false);
      }
    };
    window.addEventListener('rune-voice-note-play', onOtherPlay);
    return () => window.removeEventListener('rune-voice-note-play', onOtherPlay);
  }, [note.id]);

  const startAudioElement = useCallback(
    async (audio: HTMLAudioElement) => {
      window.dispatchEvent(new CustomEvent('rune-voice-note-play', { detail: note.id }));
      if (audio.ended || (Number.isFinite(audio.duration) && audio.duration > 0 && audio.currentTime >= audio.duration - 0.08)) {
        try {
          audio.currentTime = 0;
        } catch {
          // ignore
        }
        setProgress(0);
      }
      audio.playbackRate = speed;

      const tryPlay = async (): Promise<boolean> => {
        try {
          await audio.play();
          lastTimeSampleRef.current = { time: audio.currentTime, at: Date.now() };
          setPlaying(true);
          return true;
        } catch {
          return false;
        }
      };

      if (await tryPlay()) return;

      // On first click in WKWebView, the blob/data URL may still be decoding metadata —
      // wait cleanly for `canplay` and start playback once ready.
      await new Promise<void>((resolve) => {
        let done = false;
        const finish = () => {
          if (done) return;
          done = true;
          audio.removeEventListener('canplay', finish);
          audio.removeEventListener('loadeddata', finish);
          audio.removeEventListener('error', finish);
          resolve();
        };
        audio.addEventListener('canplay', finish, { once: true });
        audio.addEventListener('loadeddata', finish, { once: true });
        audio.addEventListener('error', finish, { once: true });
        if (audio.readyState === 0) {
          try {
            audio.load();
          } catch {
            // ignore
          }
        }
        window.setTimeout(finish, 1800);
      });

      if (!(await tryPlay())) {
        stopAndResetAudio(audio);
      }
    },
    [note.id, speed, stopAndResetAudio],
  );

  // Sync mounted `<audio>` src & auto-start if the user clicked Play while blob was downloading
  useEffect(() => {
    const audio = audioRef.current;
    if (!audio || !resolvedAudioUrl) return;
    if (audio.src !== resolvedAudioUrl) {
      audio.src = resolvedAudioUrl;
      audio.load();
    }
    if (pendingPlayRef.current) {
      pendingPlayRef.current = false;
      void startAudioElement(audio);
    }
  }, [resolvedAudioUrl, startAudioElement]);

  useEffect(() => {
    const audio = audioRef.current;
    if (audio) {
      audio.playbackRate = speed;
    }
  }, [speed]);

  useEffect(() => {
    if (!playing || isScrubbing) return;
    const audio = audioRef.current;
    if (audio && resolvedAudioUrl) {
      lastTimeSampleRef.current = { time: audio.currentTime, at: Date.now() };
      const timer = window.setInterval(() => {
        const isFiniteDur = Number.isFinite(audio.duration) && audio.duration > 0;
        const dur = isFiniteDur ? audio.duration : Math.max(actualDuration || note.durationSec, 1);

        if (audio.ended) {
          stopAndResetAudio(audio);
          return;
        }
        if (isFiniteDur && audio.currentTime >= dur - 0.05) {
          stopAndResetAudio(audio);
          return;
        }
        // WebM MediaRecorder blobs can report `duration === Infinity` and stall at EOF in WKWebView.
        const now = Date.now();
        if (Math.abs(audio.currentTime - lastTimeSampleRef.current.time) > 0.01) {
          lastTimeSampleRef.current = { time: audio.currentTime, at: now };
        } else if (
          !isFiniteDur &&
          audio.currentTime >= Math.max(0.4, dur - 0.35) &&
          now - lastTimeSampleRef.current.at >= 450
        ) {
          stopAndResetAudio(audio);
          return;
        }

        setProgress(Math.min(1, Math.max(0, audio.currentTime / dur)));
        setEqTick((tick) => tick + 1);
      }, 60);
      return () => window.clearInterval(timer);
    }
    if (!note.audioBlobRefJson && !note.audioDataUrl) {
      // Demo-mode synthetic playback fallback ONLY when no real audio payload exists
      const totalMs = Math.max(note.durationSec, 1) * 1000;
      const stepMs = 60;
      const timer = window.setInterval(() => {
        setEqTick((tick) => tick + 1);
        setProgress((prev) => {
          const next = prev + (stepMs * speed) / totalMs;
          if (next >= 1) {
            setPlaying(false);
            return 0;
          }
          return next;
        });
      }, stepMs);
      return () => window.clearInterval(timer);
    }
  }, [
    playing,
    isScrubbing,
    resolvedAudioUrl,
    note.audioBlobRefJson,
    note.audioDataUrl,
    note.durationSec,
    actualDuration,
    speed,
    stopAndResetAudio,
  ]);

  const togglePlayback = () => {
    const audio = audioRef.current;
    if (playing) {
      pendingPlayRef.current = false;
      audio?.pause();
      setPlaying(false);
      return;
    }
    if (resolvedAudioUrl && audio) {
      void startAudioElement(audio);
      return;
    }
    if (note.audioBlobRefJson) {
      pendingPlayRef.current = true;
      void resolveBlobIfNeeded();
      return;
    }
    setPlaying(true);
  };

  const seekToRatio = (ratio: number) => {
    const clamped = Math.max(0, Math.min(1, ratio));
    setProgress(clamped);
    const audio = audioRef.current;
    if (audio) {
      const dur =
        Number.isFinite(audio.duration) && audio.duration > 0
          ? audio.duration
          : Math.max(actualDuration, 1);
      try {
        audio.currentTime = clamped * dur;
      } catch {
        // Ignore seek errors before metadata loads.
      }
    }
  };

  const computeRatio = (clientX: number): number => {
    const el = waveRef.current;
    if (!el) return 0;
    const rect = el.getBoundingClientRect();
    if (rect.width <= 0) return 0;
    return Math.max(0, Math.min(1, (clientX - rect.left) / rect.width));
  };

  const handlePointerDown = (e: React.PointerEvent<HTMLDivElement>) => {
    e.currentTarget.setPointerCapture(e.pointerId);
    setIsScrubbing(true);
    seekToRatio(computeRatio(e.clientX));
  };

  const handlePointerMove = (e: React.PointerEvent<HTMLDivElement>) => {
    const r = computeRatio(e.clientX);
    setHoverRatio(r);
    if (isScrubbing) {
      seekToRatio(r);
    }
  };

  const handlePointerUp = (e: React.PointerEvent<HTMLDivElement>) => {
    if (isScrubbing) {
      seekToRatio(computeRatio(e.clientX));
      setIsScrubbing(false);
      e.currentTarget.releasePointerCapture(e.pointerId);
    }
  };

  const displayDuration = Math.max(1, Math.round(actualDuration || note.durationSec));
  const currentSec = Math.round(progress * displayDuration);
  const timeDisplay =
    playing || progress > 0
      ? `${formatDuration(currentSec)} / ${formatDuration(displayDuration)}`
      : formatDuration(displayDuration);

  return (
    <div className={`voice-note-card ${playing ? 'playing' : ''}`}>
      <audio
        ref={audioRef}
        src={resolvedAudioUrl}
        preload="auto"
        playsInline
        style={{ display: 'none' }}
        onLoadedMetadata={(e) => {
          const d = e.currentTarget.duration;
          if (Number.isFinite(d) && d > 0) setActualDuration(d);
        }}
        onDurationChange={(e) => {
          const d = e.currentTarget.duration;
          if (Number.isFinite(d) && d > 0) setActualDuration(d);
        }}
        onTimeUpdate={(e) => {
          const a = e.currentTarget;
          const isFiniteDur = Number.isFinite(a.duration) && a.duration > 0;
          const dur = isFiniteDur ? a.duration : Math.max(actualDuration || note.durationSec, 1);
          if (a.ended || (isFiniteDur && a.currentTime >= dur - 0.05)) {
            stopAndResetAudio(a);
            return;
          }
          setProgress(Math.min(1, Math.max(0, a.currentTime / dur)));
        }}
        onEnded={(e) => stopAndResetAudio(e.currentTarget)}
        onPause={(e) => {
          if (e.currentTarget.ended) stopAndResetAudio(e.currentTarget);
          else setPlaying(false);
        }}
        onError={(e) => stopAndResetAudio(e.currentTarget)}
      />
      <button
        type="button"
        className="voice-play-btn"
        onClick={togglePlayback}
        aria-label={playing ? t('voicePause') : t('voicePlay')}
      >
        {playing ? <Pause size={13} /> : <Play size={13} style={{ marginLeft: 1 }} />}
      </button>

      <div
        ref={waveRef}
        className="voice-waveform scrubbable"
        role="slider"
        aria-label={t('voiceSeekAria')}
        aria-valuemin={0}
        aria-valuemax={displayDuration}
        aria-valuenow={currentSec}
        tabIndex={0}
        onPointerDown={handlePointerDown}
        onPointerMove={handlePointerMove}
        onPointerUp={handlePointerUp}
        onPointerLeave={() => {
          if (!isScrubbing) setHoverRatio(null);
        }}
        onKeyDown={(e) => {
          if (e.key === 'ArrowRight') {
            seekToRatio(progress + 0.1);
          } else if (e.key === 'ArrowLeft') {
            seekToRatio(progress - 0.1);
          }
        }}
      >
        {normalizedBars.map((baseHeight, idx) => {
          const barRatio = (idx + 0.5) / normalizedBars.length;
          const isPlayed = barRatio <= progress && (playing || progress > 0);
          const isHovered = hoverRatio !== null && barRatio <= hoverRatio && !isPlayed;
          const distFromHead = Math.abs(barRatio - progress);

          let dynamicHeight = baseHeight;
          if (playing && distFromHead < 0.22) {
            const energy = Math.max(0, 1 - distFromHead / 0.22);
            const harmonic =
              Math.sin(eqTick * 0.72 + idx * 1.15) * 18 +
              Math.cos(eqTick * 0.45 - idx * 0.6) * 10;
            dynamicHeight = Math.max(18, Math.min(100, baseHeight + harmonic * energy));
          }

          return (
            <span
              key={idx}
              className={`voice-bar-stick ${isPlayed ? 'played' : ''} ${isHovered ? 'hovered' : ''}`}
              style={{ height: `${dynamicHeight}%` }}
            />
          );
        })}

        {(playing || progress > 0 || isScrubbing) && (
          <span
            className="voice-playhead"
            style={{ left: `${Math.min(100, Math.max(0, progress * 100))}%` }}
          />
        )}

        {hoverRatio !== null && (
          <span
            className="voice-hover-tip"
            style={{ left: `${Math.min(92, Math.max(8, hoverRatio * 100))}%` }}
          >
            {formatDuration(Math.round(hoverRatio * displayDuration))}
          </span>
        )}
      </div>

      <span className="voice-note-time">{timeDisplay}</span>

      <button
        type="button"
        className="voice-speed-btn"
        onClick={() => setSpeed((s) => (s === 1 ? 1.5 : s === 1.5 ? 2 : 1))}
        title={t('voiceSpeedTitle')}
      >
        {speed}×
      </button>
    </div>
  );
};

export const ChatHall: React.FC<ChatHallProps> = React.memo(({
  mode,
  currentUser,
  channel,
  dmChat,
  groupChat,
  messages,
  privacyModesEnabled,
  freshMessageId,
  secretPinConfigured,
  secretUnlocked,
  antiSpyBlur,
  showMembers,
  selfRuneId,
  nodeLimitMb,
  mentionCandidates,
  whisperCandidates,
  canDeleteAny,
  canDowngradeActiveGroup,
  isInActiveCall,
  activeVoiceRoomId,
  voiceViewMode,
  isGuildVoiceChannel,
  outgoingCall,
  ringingGroupPeers = [],
  voiceStageParticipants,
  remoteVoiceMedia,
  voiceInvitableContacts,
  micMuted,
  deafened,
  micAvailable,
  micError,
  cameraEnabled,
  localCameraStream,
  peerVolumes,
  activeScreenStream,
  streamConfig,
  mediaSettings,
  watchedStreamPeerIds,
  localMusicState,
  remoteMusicSessions,
  listenedMusicHostId,
  musicAllowEveryone,
  musicVolume,
  musicMuted,
  musicSyncHostVolume,
  musicError,
  youtubePlugin,
  pluginBusy,
  openMusicDrawerSignal,
  isVoiceFullscreen,
  onToggleVoiceFullscreen,
  onInstallYoutubePlugin,
  onAddMusicUrl,
  onAddLocalAudioFiles,
  onMusicTogglePlay,
  onMusicSeek,
  onMusicNext,
  onMusicPrevious,
  onMusicStopLocal,
  onListenMusicHost,
  onMusicRemoveQueueItem,
  onMusicReorderQueue,
  onMusicPlayQueueItem,
  onMusicToggleAllowEveryone,
  onSetMusicVolume,
  onToggleMusicMute,
  onToggleSyncHostVolume,
  getMusicEqBars,
  recentCallBanner,
  activeVoiceChannelName,
  voiceSframeActive = false,
  onSetVoiceViewMode,
  onCancelOutgoingCall,
  onCancelRingingPeer,
  onWatchStream,
  onStopWatchingStream,
  onReconnectCall,
  onDismissRecentCall,
  onSelectStreamPresetLive,
  onOpenStreamSettings,
  onStopScreenStream,
  onToggleCamera,
  onRetryMic,
  onUnlockAudio,
  onToggleCall,
  onToggleMic,
  onToggleDeafen,
  onLeaveVoice,
  onSetPeerVolume,
  onInviteToCall,
  onInspectPeerProfile,
  onAddPeerToGroup,
  onRenameActiveDmChat,
  onConfigureSecretPin,
  onUnlockSecretLayer,
  onLockSecretLayer,
  onToggleAntiSpyBlur,
  onForceEnableAntiSpyBlur,
  onBurnSuperSecret,
  onDowngradeChatPrivacy,
  onOpenSearch,
  onOpenAddServer,
  onOpenNewChat,
  onOpenNodes,
  onCopyContactRune,
  onForwardMessage,
  onSendMessage,
  onSendWhisper,
  onSendVoiceNote,
  onPickFile,
  onDownloadAttachment,
  onResolveAttachmentUrl,
  onEditMessage,
  onDeleteMessage,
  onRetryMessage,
  onDismissFailedMessage,
  onToggleMembers,
  onMobileBack,
  onNotify,
}) => {
  const { locale, t, privacyMeta, statusLabel, ttlOptions, formatBytes, formatRemainingTtl } =
    useI18n();

  const [draft, setDraft] = useState('');
  const [replyTo, setReplyTo] = useState<{ senderName: string; excerpt: string } | null>(null);
  const [editingId, setEditingId] = useState<string | null>(null);
  const [editDraft, setEditDraft] = useState('');
  const [secretPassword, setSecretPassword] = useState('');
  const [isBurning, setIsBurning] = useState(false);
  const [ttlSecs, setTtlSecs] = useState<number | null>(null);
  const [nowTick, setNowTick] = useState(() => Date.now());
  const [whisperRecipients, setWhisperRecipients] = useState<WhisperRecipientRef[]>([]);
  const [whisperPickerOpen, setWhisperPickerOpen] = useState(false);
  const [forumActiveThreadId, setForumActiveThreadId] = useState<string | null>(null);
  const [forumSearch, setForumSearch] = useState('');
  const [showNewThreadForm, setShowNewThreadForm] = useState(false);
  const [newThreadTitle, setNewThreadTitle] = useState('');
  const [newThreadBody, setNewThreadBody] = useState('');
  const [pendingAttachments, setPendingAttachments] = useState<PendingAttachment[]>([]);
  const pendingAttachmentsRef = useRef<PendingAttachment[]>([]);
  const [isDraggingOver, setIsDraggingOver] = useState(false);
  const dragCounterRef = useRef(0);
  const [lightboxImage, setLightboxImage] = useState<{ url: string; filename: string } | null>(null);

  const [showTypeMenu, setShowTypeMenu] = useState(false);
  const [showBurnMenu, setShowBurnMenu] = useState(false);
  const [showAttachMenu, setShowAttachMenu] = useState(false);
  const [showTtlMenu, setShowTtlMenu] = useState(false);

  const [isRecording, setIsRecording] = useState(false);
  const [recordSeconds, setRecordSeconds] = useState(0);
  const [liveEqBars, setLiveEqBars] = useState<number[]>([]);
  const [msgContextMenu, setMsgContextMenu] = useState<ContextMenuState | null>(null);
  const [touchActiveMsgId, setTouchActiveMsgId] = useState<string | null>(null);
  const [openReadersMsgId, setOpenReadersMsgId] = useState<string | null>(null);
  const readersPopoverRef = useRef<HTMLDivElement | null>(null);
  const capturedWaveformRef = useRef<number[]>([]);
  const voiceRecorderRef = useRef<RuneVoiceRecorder | null>(null);
  const isStartingRecordRef = useRef(false);
  const recordStartedAtRef = useRef<number>(0);

  const pickerRef = useRef<HTMLDivElement | null>(null);
  const burnMenuRef = useRef<HTMLDivElement | null>(null);
  const attachMenuRef = useRef<HTMLDivElement | null>(null);
  const ttlMenuRef = useRef<HTMLDivElement | null>(null);
  const fileInputRef = useRef<HTMLInputElement | null>(null);
  const composerInputRef = useRef<HTMLInputElement | null>(null);

  useEffect(() => {
    pendingAttachmentsRef.current = pendingAttachments;
  }, [pendingAttachments]);

  const clearPendingAttachments = () => {
    for (const item of pendingAttachmentsRef.current) {
      if (item.previewUrl) URL.revokeObjectURL(item.previewUrl);
    }
    pendingAttachmentsRef.current = [];
    setPendingAttachments([]);
  };

  /**
   * Restores the blinking text caret cleanly in macOS WKWebView after clipboard image
   * paste or DOM layout shifts above `.composer-bar`.
   */
  const restoreComposerCaret = () => {
    window.requestAnimationFrame(() => {
      const el = composerInputRef.current;
      if (!el) return;
      const pos = el.selectionStart ?? el.value.length;
      if (document.activeElement === el) {
        el.blur();
      }
      el.focus();
      try {
        el.setSelectionRange(pos, pos);
      } catch {
        // Ignore selection errors on unsupported input states.
      }
    });
  };

  const cleanupAudioRecorder = () => {
    voiceRecorderRef.current?.cancel();
    voiceRecorderRef.current = null;
    isStartingRecordRef.current = false;
  };

  useEffect(() => {
    return () => {
      cleanupAudioRecorder();
      for (const item of pendingAttachmentsRef.current) {
        if (item.previewUrl) URL.revokeObjectURL(item.previewUrl);
      }
    };
  }, []);

  const chatFloor: PrivacyLevel = !privacyModesEnabled
    ? 'common'
    : mode === 'guild'
      ? (channel?.privacyType ?? 'common')
      : mode === 'group' && groupChat
        ? groupChat.chatType
        : (dmChat?.chatType ?? 'common');
  const [selectedMsgType, setSelectedMsgType] = useState<PrivacyLevel>(chatFloor);

  const scopeKey =
    mode === 'guild'
      ? `ch:${channel?.id ?? 'empty'}`
      : mode === 'group' && groupChat
        ? `grp:${groupChat.id}`
        : `dm:${dmChat?.id ?? 'empty'}`;

  useEffect(() => {
    setSelectedMsgType(chatFloor);
    setReplyTo(null);
    setEditingId(null);
    setShowTypeMenu(false);
    setShowBurnMenu(false);
    setShowAttachMenu(false);
    setShowTtlMenu(false);
    setMsgContextMenu(null);
    setWhisperRecipients([]);
    setWhisperPickerOpen(false);
    setForumActiveThreadId(null);
    setShowNewThreadForm(false);
    setNewThreadTitle('');
    setNewThreadBody('');
    clearPendingAttachments();
    setIsDraggingOver(false);
    dragCounterRef.current = 0;
    cleanupAudioRecorder();
    setIsRecording(false);
    setRecordSeconds(0);
  }, [chatFloor, scopeKey]);

  const hasTtlMessages = messages.some((m) => typeof m.expiresAtMs === 'number');
  useEffect(() => {
    if (!hasTtlMessages) return;
    const timer = window.setInterval(() => setNowTick(Date.now()), 1000);
    return () => window.clearInterval(timer);
  }, [hasTtlMessages]);

  useEffect(() => {
    if (chatFloor !== 'secret' && chatFloor !== 'super_secret') return;
    const handleBlur = () => onForceEnableAntiSpyBlur();
    const handleVisibility = () => {
      if (document.hidden) onForceEnableAntiSpyBlur();
    };
    window.addEventListener('blur', handleBlur);
    document.addEventListener('visibilitychange', handleVisibility);
    return () => {
      window.removeEventListener('blur', handleBlur);
      document.removeEventListener('visibilitychange', handleVisibility);
    };
  }, [chatFloor, onForceEnableAntiSpyBlur]);

  useEffect(() => {
    if (!showTypeMenu && !showBurnMenu && !showAttachMenu && !showTtlMenu) return;
    const handleOutside = (e: MouseEvent) => {
      const target = e.target as Node;
      if (pickerRef.current && !pickerRef.current.contains(target)) setShowTypeMenu(false);
      if (burnMenuRef.current && !burnMenuRef.current.contains(target)) setShowBurnMenu(false);
      if (attachMenuRef.current && !attachMenuRef.current.contains(target)) setShowAttachMenu(false);
      if (ttlMenuRef.current && !ttlMenuRef.current.contains(target)) setShowTtlMenu(false);
    };
    window.addEventListener('mousedown', handleOutside);
    return () => window.removeEventListener('mousedown', handleOutside);
  }, [showTypeMenu, showBurnMenu, showAttachMenu, showTtlMenu]);

  useEffect(() => {
    if (!isRecording) return;
    const secTimer = window.setInterval(() => {
      const elapsed = Math.max(1, Math.round((Date.now() - recordStartedAtRef.current) / 1000));
      setRecordSeconds(elapsed);
    }, 300);
    return () => {
      window.clearInterval(secTimer);
    };
  }, [isRecording]);

  const scrollRef = useRef<HTMLDivElement | null>(null);
  useEffect(() => {
    setOpenReadersMsgId(null);
  }, [scopeKey]);

  useEffect(() => {
    if (!openReadersMsgId) return;
    const onOutside = (e: MouseEvent) => {
      if (readersPopoverRef.current && !readersPopoverRef.current.contains(e.target as Node)) {
        setOpenReadersMsgId(null);
      }
    };
    document.addEventListener('mousedown', onOutside);
    return () => document.removeEventListener('mousedown', onOutside);
  }, [openReadersMsgId]);

  // Compute per-message group readers (explicit + cumulative read watermark in chronological order)
  const groupReadersByMsgId = useMemo(() => {
    const result = new Map<
      string,
      Array<{ userId: string; displayName: string; avatarUrl?: string; readAt: number }>
    >();
    if (mode !== 'group' || !groupChat) return result;
    const memberMap = new Map(
      groupChat.members.map((m) => [m.id, { displayName: m.displayName, avatarUrl: m.avatarUrl }]),
    );
    // Walk newest -> oldest so anyone who read a newer message is also counted as having read older ones.
    const latestReaderAt = new Map<string, number>();
    for (let i = messages.length - 1; i >= 0; i -= 1) {
      const m = messages[i];
      if (m.isSystem || m.callEvent) continue;
      if (m.readBy && m.readBy.length > 0) {
        for (const r of m.readBy) {
          if (!r.userId || r.userId === currentUser.runeId || r.userId === 'me') continue;
          const prevAt = latestReaderAt.get(r.userId);
          // Prefer exact message read timestamp if earlier/available
          if (prevAt === undefined || r.readAt < prevAt) {
            latestReaderAt.set(r.userId, r.readAt);
          }
        }
      }
      const readers: Array<{
        userId: string;
        displayName: string;
        avatarUrl?: string;
        readAt: number;
      }> = [];
      for (const [uid, readAt] of latestReaderAt.entries()) {
        if (uid === m.senderId || uid === currentUser.runeId) continue;
        const explicit = m.readBy?.find((r) => r.userId === uid);
        const info = memberMap.get(uid);
        readers.push({
          userId: uid,
          displayName: info?.displayName || `${uid.slice(0, 8)}…`,
          avatarUrl: info?.avatarUrl,
          readAt: explicit ? explicit.readAt : readAt,
        });
      }
      readers.sort((a, b) => a.readAt - b.readAt);
      result.set(m.id, readers);
    }
    return result;
  }, [mode, groupChat, messages, currentUser.runeId]);

  useEffect(() => {
    if (scrollRef.current) {
      scrollRef.current.scrollTop = scrollRef.current.scrollHeight;
    }
  }, [messages.length, scopeKey]);

  const mentionMatch = draft.match(/(?:^|\s)@([A-Za-zА-Яа-яЁё0-9_-]*)$/);
  const matchingMentions = useMemo(() => {
    if (!mentionMatch) return [];
    const q = mentionMatch[1].toLowerCase();
    return [t('everyoneMention'), ...mentionCandidates]
      .filter((name) => name.toLowerCase().startsWith(q))
      .slice(0, 5);
  }, [mentionMatch, mentionCandidates, t]);

  const insertMention = (name: string) => {
    setDraft((prev) => prev.replace(/@([A-Za-zА-Яа-яЁё0-9_-]*)$/, `@${name} `));
  };

  // Whisper `/w <nick>` live member autocomplete (Guild & Group chats)
  const whisperSupported = mode === 'guild' || mode === 'group';
  const whisperCommandMatch = whisperSupported ? draft.match(/^\/w(?:\s+(.*))?$/i) : null;
  const whisperQuery = whisperCommandMatch ? (whisperCommandMatch[1] ?? '').trim() : '';
  const showWhisperMenu =
    whisperSupported &&
    !isRecording &&
    (Boolean(whisperCommandMatch) || whisperPickerOpen) &&
    whisperCandidates.length > 0;

  const matchingWhisperMembers = useMemo(() => {
    if (!showWhisperMenu) return [];
    const q = whisperQuery.toLowerCase();
    const chosenIds = new Set(whisperRecipients.map((r) => r.id));
    return whisperCandidates.filter((c) => {
      if (chosenIds.has(c.id)) return false;
      if (!q) return true;
      return (
        c.displayName.toLowerCase().includes(q) ||
        c.id.toLowerCase().includes(q)
      );
    });
  }, [showWhisperMenu, whisperQuery, whisperCandidates, whisperRecipients]);

  const duplicateNickSet = useMemo(() => {
    const counts = new Map<string, number>();
    for (const c of whisperCandidates) {
      const k = c.displayName.trim().toLowerCase();
      counts.set(k, (counts.get(k) ?? 0) + 1);
    }
    const dups = new Set<string>();
    for (const [k, v] of counts.entries()) {
      if (v > 1) dups.add(k);
    }
    return dups;
  }, [whisperCandidates]);

  const addWhisperRecipient = (candidate: WhisperCandidate) => {
    setWhisperRecipients((prev) =>
      prev.some((r) => r.id === candidate.id)
        ? prev
        : [...prev, { id: candidate.id, name: candidate.displayName }],
    );
    setDraft('');
    setWhisperPickerOpen(false);
    restoreComposerCaret();
  };

  const enqueueFiles = (files: File[], source: 'paste' | 'drop') => {
    if (files.length === 0) return;
    const nowTag = new Date().toISOString().replace(/[:.]/g, '-').slice(0, 19);
    const added: PendingAttachment[] = [];
    files.forEach((rawFile, idx) => {
      const mime = rawFile.type || 'application/octet-stream';
      const isImg =
        mime.toLowerCase().startsWith('image/') ||
        /\.(png|jpe?g|webp|gif|bmp|avif)$/i.test(rawFile.name);
      const ext = (mime.split('/')[1] || 'png').replace('jpeg', 'jpg');
      const needsGeneratedName =
        source === 'paste' && (!rawFile.name || rawFile.name === 'image.png');
      const filename = needsGeneratedName
        ? `clipboard_${nowTag}_${idx + 1}.${ext}`
        : rawFile.name || `attachment_${nowTag}_${idx + 1}`;
      const normalizedFile =
        rawFile.name === filename
          ? rawFile
          : new File([rawFile], filename, { type: mime });
      added.push({
        id: `pa-${Date.now()}-${idx}-${Math.random().toString(16).slice(2, 6)}`,
        file: normalizedFile,
        previewUrl: isImg ? URL.createObjectURL(normalizedFile) : undefined,
        filename,
        sizeBytes: normalizedFile.size,
        sizeLabel: formatBytes(normalizedFile.size),
        mimeType: mime,
        isImage: isImg,
      });
    });
    if (added.length > 0) {
      setPendingAttachments((prev) => [...prev, ...added]);
      restoreComposerCaret();
    }
  };

  const removePendingAttachment = (id: string) => {
    setPendingAttachments((prev) => {
      const target = prev.find((item) => item.id === id);
      if (target?.previewUrl) URL.revokeObjectURL(target.previewUrl);
      return prev.filter((item) => item.id !== id);
    });
    restoreComposerCaret();
  };

  const handlePasteClipboard = (e: React.ClipboardEvent<HTMLInputElement>) => {
    const dt = e.clipboardData;
    if (!dt) return;
    const collected: File[] = [];
    if (dt.items && dt.items.length > 0) {
      for (let i = 0; i < dt.items.length; i += 1) {
        const item = dt.items[i];
        if (item.kind === 'file') {
          const f = item.getAsFile();
          if (f) collected.push(f);
        }
      }
    } else if (dt.files && dt.files.length > 0) {
      for (let i = 0; i < dt.files.length; i += 1) {
        collected.push(dt.files[i]);
      }
    }
    if (collected.length > 0) {
      e.preventDefault();
      enqueueFiles(collected, 'paste');
    }
  };

  // Allow Cmd+V / Ctrl+V image pasting even if focus isn't inside `.composer-input`
  useEffect(() => {
    const onWindowPaste = (e: ClipboardEvent) => {
      if (voiceViewMode === 'room') return;
      const activeEl = document.activeElement;
      if (
        activeEl &&
        (activeEl === composerInputRef.current ||
          activeEl.tagName === 'INPUT' ||
          activeEl.tagName === 'TEXTAREA' ||
          (activeEl as HTMLElement).isContentEditable)
      ) {
        return;
      }
      const dt = e.clipboardData;
      if (!dt) return;
      const collected: File[] = [];
      if (dt.items && dt.items.length > 0) {
        for (let i = 0; i < dt.items.length; i += 1) {
          const item = dt.items[i];
          if (item.kind === 'file' && item.type.startsWith('image/')) {
            const f = item.getAsFile();
            if (f) collected.push(f);
          }
        }
      }
      if (collected.length > 0) {
        e.preventDefault();
        enqueueFiles(collected, 'paste');
      }
    };
    window.addEventListener('paste', onWindowPaste);
    return () => window.removeEventListener('paste', onWindowPaste);
  }, [voiceViewMode]);

  const handleDragEnter = (e: React.DragEvent<HTMLElement>) => {
    if (!e.dataTransfer?.types?.includes('Files')) return;
    e.preventDefault();
    e.stopPropagation();
    dragCounterRef.current += 1;
    setIsDraggingOver(true);
  };

  const handleDragOver = (e: React.DragEvent<HTMLElement>) => {
    if (!e.dataTransfer?.types?.includes('Files')) return;
    e.preventDefault();
    e.stopPropagation();
    e.dataTransfer.dropEffect = 'copy';
  };

  const handleDragLeave = (e: React.DragEvent<HTMLElement>) => {
    if (!e.dataTransfer?.types?.includes('Files')) return;
    e.preventDefault();
    e.stopPropagation();
    dragCounterRef.current = Math.max(0, dragCounterRef.current - 1);
    if (dragCounterRef.current === 0) {
      setIsDraggingOver(false);
    }
  };

  const handleDropFiles = (e: React.DragEvent<HTMLElement>) => {
    e.preventDefault();
    e.stopPropagation();
    dragCounterRef.current = 0;
    setIsDraggingOver(false);
    const files = Array.from(e.dataTransfer?.files ?? []);
    if (files.length > 0) {
      enqueueFiles(files, 'drop');
    }
  };

  const handleStartRecording = async () => {
    if (isRecording || isStartingRecordRef.current) return;
    isStartingRecordRef.current = true;
    capturedWaveformRef.current = [];
    const rec = new RuneVoiceRecorder();
    voiceRecorderRef.current = rec;
    try {
      await rec.start(mediaSettings, {
        onLevelBars: (bars, avg) => {
          setLiveEqBars(bars);
          capturedWaveformRef.current.push(avg);
        },
      });
      if (voiceRecorderRef.current !== rec) {
        rec.cancel();
        return;
      }
      playVoiceSound('record_start');
      recordStartedAtRef.current = Date.now();
      setIsRecording(true);
      setRecordSeconds(1);
      setLiveEqBars(Array.from({ length: 28 }, () => 18));
    } catch {
      cleanupAudioRecorder();
      onNotify(
        locale === 'en'
          ? 'Microphone permission denied — allow access in System Settings'
          : 'Нет доступа к микрофону — разрешите доступ в настройках системы',
      );
    } finally {
      isStartingRecordRef.current = false;
    }
  };

  const handleCancelRecording = () => {
    cleanupAudioRecorder();
    setIsRecording(false);
    setRecordSeconds(0);
    setLiveEqBars([]);
    capturedWaveformRef.current = [];
  };

  const handleFinishRecording = async () => {
    const rec = voiceRecorderRef.current;
    voiceRecorderRef.current = null;
    const raw = [...capturedWaveformRef.current];
    const bars = Array.from({ length: 36 }, (_, i) => {
      if (raw.length >= 4) {
        const idx = Math.floor((i / 36) * raw.length);
        return Math.max(14, Math.min(96, raw[idx] ?? 36));
      }
      return Math.max(16, Math.min(92, Math.round(28 + Math.sin(i * 0.55) * 34 + ((i * 17) % 24))));
    });
    const sendLevel = selectedMsgType;
    const sendTtl = ttlSecs;

    setIsRecording(false);
    setRecordSeconds(0);
    setLiveEqBars([]);
    capturedWaveformRef.current = [];

    if (!rec) return;
    const result = await rec.stop();
    if (!result || result.blob.size === 0) {
      onNotify(locale === 'en' ? 'Empty recording discarded' : 'Пустая запись отменена');
      return;
    }

    const reader = new FileReader();
    reader.onloadend = () => {
      const audioDataUrl = typeof reader.result === 'string' ? reader.result : undefined;
      onSendVoiceNote(
        { id: `vn-${Date.now()}`, durationSec: result.durationSec, bars, audioDataUrl },
        sendLevel,
        sendTtl,
      );
    };
    reader.readAsDataURL(result.blob);
  };

  const handleSubmit = (e: React.FormEvent) => {
    e.preventDefault();
    if (isRecording) {
      void handleFinishRecording();
      return;
    }
    const trimmed = draft.trim();
    if (pendingAttachments.length > 0) {
      const queued = [...pendingAttachments];
      clearPendingAttachments();
      setDraft('');
      queued.forEach((att, idx) => {
        onPickFile(
          {
            filename: att.filename,
            sizeBytes: att.sizeBytes,
            sizeLabel: att.sizeLabel,
            mimeType: att.mimeType || 'application/octet-stream',
            file: att.file,
            caption: idx === 0 ? trimmed || undefined : undefined,
          },
          selectedMsgType,
        );
      });
      restoreComposerCaret();
      return;
    }
    // If user typed `/w <exact_name>` without clicking a candidate yet:
    if (whisperSupported && whisperCommandMatch) {
      const exactMatches = matchingWhisperMembers.filter(
        (m) => m.displayName.toLowerCase() === whisperQuery.toLowerCase(),
      );
      if (exactMatches.length === 1 && !duplicateNickSet.has(whisperQuery.toLowerCase())) {
        addWhisperRecipient(exactMatches[0]);
      } else {
        onNotify(
          locale === 'en'
            ? 'Pick recipient(s) from the list by ID'
            : 'Выберите получателя (или нескольких) из списка по ID',
        );
      }
      return;
    }
    if (!trimmed) return;
    if (whisperSupported && whisperRecipients.length > 0) {
      onSendWhisper(whisperRecipients, trimmed, ttlSecs);
      setDraft('');
      return;
    }
    onSendMessage(
      trimmed,
      privacyModesEnabled ? selectedMsgType : 'common',
      replyTo ?? undefined,
      ttlSecs,
      isForumChannel && forumActiveThreadId
        ? { threadId: forumActiveThreadId }
        : undefined,
    );
    setDraft('');
    setReplyTo(null);
  };

  const isForumChannel = mode === 'guild' && channel?.kind === 'forum';

  const forumThreads = useMemo(() => {
    if (!isForumChannel) return [];
    const byId = new Map<
      string,
      { threadId: string; title: string; rootMsg: ChatMessage; replies: ChatMessage[] }
    >();
    for (const m of messages) {
      const tid = m.forumPost?.threadId ?? m.id;
      const existing = byId.get(tid);
      if (!existing) {
        const fallbackTitle =
          m.forumPost?.title ||
          (m.body.length > 60 ? `${m.body.slice(0, 60)}…` : m.body || (locale === 'en' ? 'Untitled topic' : 'Без названия'));
        byId.set(tid, {
          threadId: tid,
          title: fallbackTitle,
          rootMsg: m,
          replies: [],
        });
      } else {
        existing.replies.push(m);
      }
    }
    const q = forumSearch.trim().toLowerCase();
    return Array.from(byId.values())
      .reverse()
      .filter((th) => {
        if (!q) return true;
        return (
          th.title.toLowerCase().includes(q) ||
          th.rootMsg.body.toLowerCase().includes(q) ||
          th.rootMsg.senderName.toLowerCase().includes(q)
        );
      });
  }, [isForumChannel, messages, forumSearch, locale]);

  const activeForumThread = useMemo(
    () => (forumActiveThreadId ? forumThreads.find((th) => th.threadId === forumActiveThreadId) ?? null : null),
    [forumActiveThreadId, forumThreads],
  );

  const visibleMessages = useMemo(() => {
    if (!isForumChannel) return messages;
    if (!activeForumThread) return [];
    return [activeForumThread.rootMsg, ...activeForumThread.replies];
  }, [isForumChannel, activeForumThread, messages]);

  const handleCreateForumThread = (e: React.FormEvent) => {
    e.preventDefault();
    const title = newThreadTitle.trim();
    const body = newThreadBody.trim();
    if (!title || !body) return;
    const threadId = `th-${Date.now()}-${Math.random().toString(16).slice(2, 7)}`;
    onSendMessage(body, 'common', undefined, null, {
      threadId,
      title,
      isThreadRoot: true,
    });
    setNewThreadTitle('');
    setNewThreadBody('');
    setShowNewThreadForm(false);
    setForumActiveThreadId(threadId);
  };

  const handleBurn = (burnForBoth: boolean) => {
    setShowBurnMenu(false);
    setIsBurning(true);
    window.setTimeout(() => {
      onBurnSuperSecret(burnForBoth);
      setIsBurning(false);
    }, 500);
  };

  // Full-Height Discord-Style Voice Room View (replaces the chat canvas until "Показать чат" is clicked)
  if (voiceViewMode === 'room' && (activeVoiceRoomId || outgoingCall)) {
    return (
      <main className="chat-main voice-room-full">
        <Suspense fallback={<div className="voice-stage-loading" />}>
          <LazyVoiceRoomStage
          roomLabel={activeVoiceChannelName}
          isGuildVoiceChannel={isGuildVoiceChannel}
          outgoingCall={outgoingCall}
          ringingPeers={ringingGroupPeers}
          participants={voiceStageParticipants}
          remoteMedia={remoteVoiceMedia}
          localScreenStream={activeScreenStream?.stream ?? null}
          localCameraStream={localCameraStream}
          micMuted={micMuted}
          deafened={deafened}
          micAvailable={micAvailable}
          micError={micError}
          screenSharing={Boolean(activeScreenStream)}
          cameraEnabled={cameraEnabled}
          peerVolumes={peerVolumes}
          watchedStreamPeerIds={watchedStreamPeerIds}
          selfRuneId={selfRuneId ?? currentUser.runeId}
          localMusicState={localMusicState}
          remoteMusicSessions={remoteMusicSessions}
          listenedMusicHostId={listenedMusicHostId}
          musicAllowEveryone={musicAllowEveryone}
          musicVolume={musicVolume}
          musicMuted={musicMuted}
          musicSyncHostVolume={musicSyncHostVolume}
          musicError={musicError}
          youtubePlugin={youtubePlugin}
          pluginBusy={pluginBusy}
          openMusicDrawerSignal={openMusicDrawerSignal}
          isStageFullscreen={isVoiceFullscreen}
          onToggleStageFullscreen={onToggleVoiceFullscreen}
          onInstallYoutubePlugin={onInstallYoutubePlugin}
          onAddMusicUrl={onAddMusicUrl}
          onAddLocalAudioFiles={onAddLocalAudioFiles}
          onMusicTogglePlay={onMusicTogglePlay}
          onMusicSeek={onMusicSeek}
          onMusicNext={onMusicNext}
          onMusicPrevious={onMusicPrevious}
          onMusicStopLocal={onMusicStopLocal}
          onListenMusicHost={onListenMusicHost}
          onMusicRemoveQueueItem={onMusicRemoveQueueItem}
          onMusicReorderQueue={onMusicReorderQueue}
          onMusicPlayQueueItem={onMusicPlayQueueItem}
          onMusicToggleAllowEveryone={onMusicToggleAllowEveryone}
          onSetMusicVolume={onSetMusicVolume}
          onToggleMusicMute={onToggleMusicMute}
          onToggleSyncHostVolume={onToggleSyncHostVolume}
          getMusicEqBars={getMusicEqBars}
          invitableContacts={voiceInvitableContacts}
          onShowChat={() => onSetVoiceViewMode('chat')}
          onToggleMic={onToggleMic}
          onRetryMic={onRetryMic}
          onToggleDeafen={onToggleDeafen}
          onToggleCamera={onToggleCamera}
          onOpenScreenShare={onOpenStreamSettings}
          onStopScreenShare={onStopScreenStream}
          onWatchStream={onWatchStream}
          onStopWatchingStream={onStopWatchingStream}
          onUnlockAudio={onUnlockAudio}
          onLeaveVoice={onLeaveVoice}
          onCancelOutgoingCall={onCancelOutgoingCall}
          onCancelRingingPeer={onCancelRingingPeer}
          onSetPeerVolume={onSetPeerVolume}
          onInviteToCall={onInviteToCall}
        />
        </Suspense>
      </main>
    );
  }

  const isEmptySanctuary =
    (mode === 'guild' && !channel) ||
    (mode === 'dm' && !dmChat) ||
    (mode === 'group' && !groupChat);

  if (isEmptySanctuary) {
    const contactLink = currentUser.contactRuneLink || `rune://user/${currentUser.runeId}`;
    return (
      <main className="chat-main">
        <div
          style={{
            flex: 1,
            display: 'flex',
            flexDirection: 'column',
            alignItems: 'center',
            justifyContent: 'center',
            padding: '32px 24px',
            textAlign: 'center',
            gap: 18,
          }}
        >
          <div style={{ width: 'min(360px, 44vh)', height: 'min(360px, 44vh)', maxWidth: '80vw' }}>
            <RuneCrystal3D
              seed={currentUser.runeId}
              cameraDistance={10.8}
              minDistance={8.6}
              interactive
              ariaLabel={currentUser.displayName}
            />
          </div>

          <div>
            <h1
              style={{
                margin: 0,
                fontSize: 20,
                fontWeight: 600,
                letterSpacing: '-0.02em',
                color: 'var(--text-strong)',
              }}
            >
              {currentUser.displayName}
            </h1>
            <p
              style={{
                margin: '6px 0 0',
                fontSize: 13,
                color: 'var(--text-muted)',
                maxWidth: 420,
                lineHeight: 1.5,
              }}
            >
              {locale === 'en'
                ? 'Your end-to-end encrypted identity is active. Create a guild or share your personal rune with a friend.'
                : 'Сквозное шифрование активно. Создайте гильдию или передайте личную руну другу, чтобы начать общение.'}
            </p>
          </div>

          <div className="mono-copy-strip" style={{ maxWidth: 440, width: '100%' }}>
            <span className="mono-copy-text">{contactLink}</span>
            <button
              type="button"
              className="btn-ghost"
              style={{ height: 28, padding: '0 11px', fontSize: 12 }}
              onClick={onCopyContactRune}
            >
              <Copy size={12.5} />
              <span>{t('copy')}</span>
            </button>
          </div>

          <div style={{ display: 'flex', gap: 10, flexWrap: 'wrap', justifyContent: 'center' }}>
            <button type="button" className="btn-primary" onClick={onOpenAddServer}>
              <Plus size={14} />
              <span>{t('createGuildBtn')}</span>
            </button>
            <button type="button" className="btn-ghost" onClick={onOpenNewChat}>
              <UserPlus size={14} />
              <span>{t('addByRuneBtn')}</span>
            </button>
            {onOpenNodes && (
              <button type="button" className="btn-ghost" onClick={onOpenNodes}>
                <Server size={14} />
                <span>{locale === 'en' ? 'Connect Node' : 'Подключить ноду'}</span>
              </button>
            )}
          </div>
        </div>
      </main>
    );
  }

  // When privacy modes feature is disabled, keep all chats cleanly in standard Common mode
  // (no Secret lock screen, no Anti-Spy blur overlay, no Burn buttons).
  const isSecretLocked =
    privacyModesEnabled &&
    ((mode === 'dm' && dmChat?.chatType === 'secret') ||
      (mode === 'group' && groupChat?.chatType === 'secret')) &&
    !secretUnlocked;
  const isBlurredRoom =
    privacyModesEnabled &&
    (chatFloor === 'secret' || chatFloor === 'super_secret') &&
    antiSpyBlur;

  const activeColor = privacyMeta[chatFloor].colorVar;
  const canShowChatDowngrade =
    privacyModesEnabled &&
    (mode === 'dm' || (mode === 'group' && Boolean(groupChat) && canDowngradeActiveGroup));
  const downgradeTargets = ALL_LEVELS.filter((lvl) => canDowngradeChatLevel(chatFloor, lvl));
  const activeTtlMeta = ttlOptions.find((opt) => opt.secs === ttlSecs) ?? ttlOptions[0];

  const groupOnlineCount = groupChat
    ? groupChat.members.filter((m) => m.status !== 'offline').length
    : 0;

  const showCustomDmTopic =
    Boolean(dmChat?.localAlias) ||
    (Boolean(dmChat?.title) &&
      dmChat != null &&
      dmChat.title !== privacyMeta[dmChat.chatType].title &&
      dmChat.title !== 'Секретный' &&
      dmChat.title !== 'Обычный' &&
      dmChat.title !== 'Основной' &&
      dmChat.title !== 'Common' &&
      dmChat.title !== 'Secret');

  return (
    <main
      className={`chat-main ${isDraggingOver ? 'dragging-files' : ''}`}
      onDragEnter={handleDragEnter}
      onDragOver={handleDragOver}
      onDragLeave={handleDragLeave}
      onDrop={handleDropFiles}
    >
      {isDraggingOver && (
        <div className="chat-drop-overlay" aria-hidden="true">
          <div className="chat-drop-overlay-card">
            <Upload size={26} color="var(--gold-hover)" />
            <div className="chat-drop-overlay-title">
              {locale === 'en' ? 'Drop files to attach' : 'Отпустите файлы, чтобы прикрепить'}
            </div>
            <div className="chat-drop-overlay-sub">
              {locale === 'en'
                ? 'Images and files will be encrypted end-to-end before sending'
                : 'Картинки и файлы будут зашифрованы сквозным шифрованием перед отправкой'}
            </div>
          </div>
        </div>
      )}

      <input
        ref={fileInputRef}
        type="file"
        multiple
        style={{ display: 'none' }}
        onChange={(e) => {
          const picked = Array.from(e.target.files ?? []);
          if (picked.length === 1) {
            const file = picked[0];
            onPickFile(
              {
                filename: file.name,
                sizeBytes: file.size,
                sizeLabel: formatBytes(file.size),
                mimeType: file.type || 'application/octet-stream',
                file,
              },
              selectedMsgType,
            );
          } else if (picked.length > 1) {
            enqueueFiles(picked, 'drop');
          }
          e.target.value = '';
        }}
      />

      <header
        className="chat-topbar"
        style={
          privacyModesEnabled && chatFloor !== 'common'
            ? { boxShadow: `inset 0 -1px 0 ${activeColor}40` }
            : undefined
        }
      >
        <div className="chat-topbar-left">
          {onMobileBack && (
            <button
              type="button"
              className="icon-btn mobile-back-btn"
              onClick={onMobileBack}
              aria-label={locale === 'en' ? 'Back to chats' : 'Назад к чатам'}
            >
              <ArrowLeft size={17} />
            </button>
          )}
          {mode === 'guild' && channel ? (
            <>
              {isForumChannel && activeForumThread && (
                <button
                  type="button"
                  className="icon-btn"
                  style={{ width: 28, height: 28, marginRight: 2 }}
                  onClick={() => setForumActiveThreadId(null)}
                  title={locale === 'en' ? 'Back to topics' : 'Все темы форума'}
                >
                  <ArrowLeft size={14.5} />
                </button>
              )}
              <span
                style={{
                  color: privacyModesEnabled && chatFloor !== 'common' ? activeColor : 'var(--text-muted)',
                  display: 'inline-flex',
                }}
              >
                {channel.kind === 'voice' ? (
                  <Volume2 size={15} strokeWidth={1.9} />
                ) : channel.kind === 'forum' ? (
                  <MessagesSquare size={15} strokeWidth={1.9} />
                ) : (
                  <Hash size={15} strokeWidth={1.9} />
                )}
              </span>
              <h1 className="chat-topbar-title">
                {isForumChannel && activeForumThread ? activeForumThread.title : channel.name}
              </h1>
              {channel.topic && !activeForumThread && (
                <>
                  <span className="chat-topbar-sep" />
                  <span className="chat-topbar-topic">{channel.topic}</span>
                </>
              )}
            </>
          ) : mode === 'group' && groupChat ? (
            <>
              <span style={{ color: activeColor, display: 'inline-flex' }}>
                <Users size={15} strokeWidth={1.8} />
              </span>
              <h1 className="chat-topbar-title">{groupChat.localAlias || groupChat.name}</h1>
              <span className="chat-topbar-sep" />
              <span className="topbar-presence-status">
                <span className="inline-status-dot online" />
                <span>
                  {groupChat.members.length} {t('membersShort')} · {groupOnlineCount}{' '}
                  {t('onlineShort')}
                </span>
              </span>
            </>
          ) : dmChat ? (
            <>
              <button
                type="button"
                className="topbar-peer-btn"
                onClick={onInspectPeerProfile}
                title={locale === 'en' ? 'View friend profile' : 'Открыть профиль друга'}
              >
                <AvatarMark
                  name={dmChat.peerName}
                  crystalSeed={dmChat.peerRuneId || dmChat.peerId}
                  avatarUrl={dmChat.peerAvatarUrl}
                  size={24}
                />
                <h1 className="chat-topbar-title">{dmChat.peerName}</h1>
              </button>
              <span className="chat-topbar-sep" />
              <span className="topbar-presence-status">
                <span className={`inline-status-dot ${dmChat.peerStatus}`} />
                <span>{statusLabel[dmChat.peerStatus]}</span>
              </span>
              {showCustomDmTopic ? (
                <>
                  <span className="chat-topbar-sep" />
                  <button
                    type="button"
                    className="topbar-topic-btn"
                    onClick={onRenameActiveDmChat}
                    title={locale === 'en' ? 'Rename chat' : 'Переименовать чат'}
                  >
                    <span className="chat-topbar-topic">{dmChat.localAlias || dmChat.title}</span>
                    <Edit3 size={11.5} />
                  </button>
                </>
              ) : (
                onRenameActiveDmChat &&
                privacyModesEnabled && (
                  <>
                    <span className="chat-topbar-sep" />
                    <button
                      type="button"
                      className="topbar-topic-btn"
                      onClick={onRenameActiveDmChat}
                      title={locale === 'en' ? 'Rename chat' : 'Переименовать чат'}
                    >
                      <span className="chat-topbar-topic">
                        {dmChat.title || (locale === 'en' ? 'Main' : 'Основной')}
                      </span>
                      <Edit3 size={11.5} />
                    </button>
                  </>
                )
              )}
            </>
          ) : null}
        </div>

        <div className="chat-topbar-right">
          {mode === 'dm' && dmChat && onAddPeerToGroup && (
            <button
              type="button"
              className="icon-btn mobile-hide-topbar-action"
              onClick={onAddPeerToGroup}
              title={locale === 'en' ? 'Add friend to group' : 'Добавить в группу'}
            >
              <UserPlus size={14.5} />
            </button>
          )}

          {(activeVoiceRoomId || outgoingCall) && (
            <button
              type="button"
              className="voice-return-room-pill"
              onClick={() => onSetVoiceViewMode('room')}
              title={locale === 'en' ? 'Return to voice room' : 'Вернуться в голосовую комнату'}
            >
              <span className="voice-live-dot" />
              <Volume2 size={13} />
              <span>{locale === 'en' ? 'Room' : 'В комнату'}</span>
            </button>
          )}

          {(mode === 'dm' || mode === 'group') && !activeVoiceRoomId && !isInActiveCall && !outgoingCall && (
            <button
              type="button"
              className="icon-btn"
              onClick={onToggleCall}
              title={locale === 'en' ? 'Start voice call' : 'Позвонить'}
            >
              <Phone size={14.5} />
            </button>
          )}

          <button
            type="button"
            className="icon-btn"
            onClick={onOpenSearch}
            title={t('searchShortcutTitle')}
          >
            <Search size={14.5} />
          </button>

          {privacyModesEnabled &&
            (chatFloor === 'secret' || chatFloor === 'super_secret') &&
            !isSecretLocked && (
              <button
                type="button"
                className="icon-btn"
                onClick={onToggleAntiSpyBlur}
                title={antiSpyBlur ? t('showTextTitle') : t('hideTextTitle')}
              >
                {antiSpyBlur ? <EyeOff size={15} /> : <Eye size={15} />}
              </button>
            )}

          {privacyModesEnabled &&
            (mode === 'dm' || mode === 'group') &&
            chatFloor === 'secret' &&
            secretUnlocked && (
              <button
                type="button"
                className="icon-btn"
                onClick={onLockSecretLayer}
                title={t('lockSecretTitle')}
              >
                <Lock size={14} />
              </button>
            )}

          {privacyModesEnabled && chatFloor === 'super_secret' && (
            <div className="topbar-popover-anchor" ref={burnMenuRef}>
              <button
                type="button"
                className="icon-btn"
                onClick={() => setShowBurnMenu((v) => !v)}
                title={t('burnSessionTitle')}
                style={{ color: 'var(--priv-super)' }}
              >
                <Flame size={15} />
              </button>

              {showBurnMenu && (
                <div className="topbar-popover align-right" role="menu">
                  <div className="topbar-popover-head">
                    <span>{t('burnSessionTitle')}</span>
                  </div>
                  <p className="topbar-popover-desc">{t('burnSessionDesc')}</p>
                  <div style={{ display: 'flex', flexDirection: 'column', gap: 6 }}>
                    <button
                      type="button"
                      className="btn-ghost"
                      style={{ height: 32, justifyContent: 'flex-start', borderRadius: 9 }}
                      onClick={() => handleBurn(false)}
                    >
                      <Flame size={13} color="var(--priv-super)" />
                      <span>{t('burnLocalOnly')}</span>
                    </button>
                    <button
                      type="button"
                      className="btn-danger"
                      style={{ height: 32, justifyContent: 'flex-start', borderRadius: 9 }}
                      onClick={() => handleBurn(true)}
                    >
                      <Flame size={13} />
                      <span>{t('burnForBoth')}</span>
                    </button>
                  </div>
                </div>
              )}
            </div>
          )}

          {(mode === 'guild' || mode === 'group') && (
            <button
              type="button"
              className={`icon-btn ${showMembers ? 'active' : ''}`}
              onClick={onToggleMembers}
              title={showMembers ? t('hideMembers') : t('showMembers')}
            >
              <PanelRight size={15} />
            </button>
          )}
        </div>
      </header>

      {recentCallBanner && !activeVoiceRoomId && !outgoingCall && (
        <div className="call-reconnect-banner" role="status">
          <div className="call-reconnect-info">
            <span className="call-reconnect-dot" />
            <div>
              <div className="call-reconnect-title">
                {locale === 'en'
                  ? `Disconnected from call · ${recentCallBanner.label}`
                  : `Вы отключились от звонка · ${recentCallBanner.label}`}
              </div>
              <div className="call-reconnect-sub">
                {recentCallBanner.peerStillInRoom
                  ? locale === 'en'
                    ? 'Participant is still in the room — reconnect without ringing'
                    : 'Собеседник ещё в комнате — можно мгновенно вернуться без повторного вызова'
                  : locale === 'en'
                    ? 'Quick reconnect is open for 60 seconds'
                    : 'Быстрое переподключение открыто в течение минуты'}
              </div>
            </div>
          </div>
          <div className="call-reconnect-actions">
            <button
              type="button"
              className="btn-primary"
              style={{ height: 30, padding: '0 13px', fontSize: 12 }}
              onClick={onReconnectCall}
            >
              <PhoneCall size={13} />
              <span>{locale === 'en' ? 'Reconnect' : 'Переподключиться'}</span>
            </button>
            <button
              type="button"
              className="btn-ghost"
              style={{ height: 30, padding: '0 10px', fontSize: 12 }}
              onClick={onDismissRecentCall}
              title={locale === 'en' ? 'End call' : 'Завершить звонок'}
            >
              <X size={13} />
            </button>
          </div>
        </div>
      )}

      {activeScreenStream && !activeVoiceRoomId && (
        <Suspense fallback={null}>
          <LazyScreenStreamStage
            activeStream={activeScreenStream}
            config={streamConfig}
            channelName={activeVoiceChannelName}
            sframeActive={voiceSframeActive}
            onSelectPresetLive={onSelectStreamPresetLive}
            onOpenStreamSettings={onOpenStreamSettings}
            onStopStream={onStopScreenStream}
          />
        </Suspense>
      )}

      {isSecretLocked ? (
        <div className="secret-gate">
          <form
            className="secret-gate-card"
            onSubmit={(e) => {
              e.preventDefault();
              const pwd = secretPassword.trim();
              if (!pwd) return;
              if (!secretPinConfigured) {
                onConfigureSecretPin(pwd);
              } else {
                onUnlockSecretLayer(pwd);
              }
              setSecretPassword('');
            }}
          >
            <div style={{ display: 'flex', justifyContent: 'center' }}>
              <RuneBrandMark size={30} />
            </div>
            <h3>
              {!secretPinConfigured
                ? locale === 'en'
                  ? 'Set Secret Layer PIN'
                  : 'Задайте пароль секретного слоя'
                : t('secretChatHeading')}
            </h3>
            <p>
              {!secretPinConfigured
                ? locale === 'en'
                  ? 'Secret chats are encrypted with a separate RAM-only local password.'
                  : 'Секретные чаты шифруются отдельным локальным паролем, который хранится только в оперативной памяти.'
                : t('secretChatPrompt')}
            </p>
            <input
              type="password"
              className="field-input"
              value={secretPassword}
              onChange={(e) => setSecretPassword(e.target.value)}
              placeholder={
                !secretPinConfigured ? t('newPasswordPlaceholder') : t('secretLayerPlaceholder')
              }
              autoFocus
            />
            <button
              type="submit"
              className="btn-primary"
              style={{ width: '100%', marginTop: 12 }}
              disabled={!secretPassword.trim()}
            >
              <KeyRound size={14} />
              <span>
                {!secretPinConfigured
                  ? locale === 'en'
                    ? 'Set PIN & Open'
                    : 'Задать пароль и открыть'
                  : t('openBtn')}
              </span>
            </button>
          </form>
        </div>
      ) : isForumChannel && !activeForumThread ? (
        <div className="forum-board-scroll">
          <div className="forum-board-inner">
            <div className="forum-board-toolbar">
              <div className="sidebar-search" style={{ flex: 1, height: 36 }}>
                <Search size={13.5} />
                <input
                  value={forumSearch}
                  onChange={(e) => setForumSearch(e.target.value)}
                  placeholder={locale === 'en' ? 'Search forum topics…' : 'Поиск по темам форума…'}
                />
              </div>
              <button
                type="button"
                className="btn-primary"
                style={{ height: 36, padding: '0 14px', fontSize: 12.5, whiteSpace: 'nowrap' }}
                onClick={() => setShowNewThreadForm((v) => !v)}
              >
                <Plus size={14} />
                <span>{locale === 'en' ? 'New topic' : 'Новая тема'}</span>
              </button>
            </div>

            {showNewThreadForm && (
              <form onSubmit={handleCreateForumThread} className="forum-new-thread-card">
                <input
                  className="field-input"
                  value={newThreadTitle}
                  onChange={(e) => setNewThreadTitle(e.target.value)}
                  placeholder={locale === 'en' ? 'Topic title…' : 'Заголовок темы…'}
                  autoFocus
                />
                <textarea
                  className="field-textarea"
                  rows={3}
                  value={newThreadBody}
                  onChange={(e) => setNewThreadBody(e.target.value)}
                  placeholder={
                    locale === 'en'
                      ? 'Write the opening message for this discussion…'
                      : 'Напишите первое сообщение темы…'
                  }
                />
                <div style={{ display: 'flex', justifyContent: 'flex-end', gap: 8 }}>
                  <button
                    type="button"
                    className="btn-ghost"
                    style={{ height: 32, fontSize: 12 }}
                    onClick={() => setShowNewThreadForm(false)}
                  >
                    {t('cancel')}
                  </button>
                  <button
                    type="submit"
                    className="btn-primary"
                    style={{ height: 32, fontSize: 12 }}
                    disabled={!newThreadTitle.trim() || !newThreadBody.trim()}
                  >
                    <span>{locale === 'en' ? 'Publish topic' : 'Опубликовать тему'}</span>
                  </button>
                </div>
              </form>
            )}

            {forumThreads.length === 0 ? (
              <div style={{ padding: '56px 0', textAlign: 'center', fontSize: 13, color: 'var(--text-faint)' }}>
                {locale === 'en'
                  ? 'No forum topics yet. Create the first topic above!'
                  : 'Тем пока нет — создайте первое обсуждение кнопкой «Новая тема».'}
              </div>
            ) : (
              <div className="forum-thread-list">
                {forumThreads.map((th) => (
                  <button
                    key={th.threadId}
                    type="button"
                    className="forum-thread-card"
                    onClick={() => setForumActiveThreadId(th.threadId)}
                  >
                    <div className="forum-thread-head">
                      <span className="forum-thread-title">{th.title}</span>
                      <span className="forum-thread-replies">
                        <MessagesSquare size={12} />
                        <span>{th.replies.length}</span>
                      </span>
                    </div>
                    <p className="forum-thread-excerpt">{th.rootMsg.body}</p>
                    <div className="forum-thread-meta">
                      <AvatarMark
                        name={th.rootMsg.senderName}
                        crystalSeed={th.rootMsg.senderId === 'me' ? currentUser.runeId : th.rootMsg.senderId}
                        avatarUrl={th.rootMsg.senderId === 'me' ? currentUser.avatarUrl : th.rootMsg.senderAvatarUrl}
                        size={18}
                      />
                      <span>{th.rootMsg.senderName}</span>
                      <span>·</span>
                      <span>{th.rootMsg.createdAt}</span>
                    </div>
                  </button>
                ))}
              </div>
            )}
          </div>
        </div>
      ) : (
        <>
          <div ref={scrollRef} className={`messages-scroll ${isBurning ? 'burning' : ''}`}>
            <div className="messages-inner" key={`${scopeKey}-${forumActiveThreadId ?? 'root'}`}>
              {visibleMessages.length === 0 && (
                <div
                  style={{
                    padding: '64px 0',
                    textAlign: 'center',
                    fontSize: 13,
                    color: 'var(--text-faint)',
                  }}
                >
                  {chatFloor === 'super_secret' ? t('emptySuperSecret') : t('emptyMessages')}
                </div>
              )}

              {visibleMessages.map((msg) => {
                if (msg.callEvent) {
                  const ce = msg.callEvent;
                  const isCompleted = ce.kind === 'completed';
                  const isDeclined = ce.kind === 'declined';
                  const title = isCompleted
                    ? locale === 'en'
                      ? 'Voice call'
                      : 'Голосовой звонок'
                    : isDeclined
                      ? locale === 'en'
                        ? 'Call declined'
                        : 'Звонок отклонён'
                      : locale === 'en'
                        ? 'Missed call'
                        : 'Пропущенный звонок';
                  return (
                    <div
                      key={msg.id}
                      className={`call-log-card ${isCompleted ? 'completed' : 'missed'}`}
                    >
                      <span className={`call-log-icon ${isCompleted ? 'completed' : 'missed'}`}>
                        {isCompleted ? (
                          <PhoneCall size={14} />
                        ) : isDeclined ? (
                          <PhoneOff size={14} />
                        ) : (
                          <PhoneMissed size={14} />
                        )}
                      </span>
                      <div className="call-log-info">
                        <span className="call-log-title">{title}</span>
                        <span className="call-log-sub">
                          {ce.callerName}
                          {isCompleted && typeof ce.durationSec === 'number'
                            ? ` · ${formatCallDurationHuman(ce.durationSec, locale)}`
                            : ''}
                        </span>
                      </div>
                      <div className="call-log-right">
                        {privacyModesEnabled && (
                          <span title={privacyMeta[msg.privacyLevel].title}>
                            <PrivacyIcon level={msg.privacyLevel} size={11.5} />
                          </span>
                        )}
                        <span className="msg-time">{msg.createdAt}</span>
                      </div>
                    </div>
                  );
                }

                if (msg.isSystem) {
                  return (
                    <div key={msg.id} className="msg-system-line">
                      {privacyModesEnabled && <PrivacyIcon level={msg.privacyLevel} size={12} />}
                      <span>{msg.body}</span>
                      <span className="msg-time">{msg.createdAt}</span>
                    </div>
                  );
                }

                const isOwn = msg.senderId === 'me';
                const isEditing = editingId === msg.id;
                const isFresh = msg.id === freshMessageId;
                const isWhisper = Boolean(msg.whisperTo && msg.whisperTo.length > 0);
                // Strictly forbid forwarding own messages AND forbid forwarding Secret/SuperSecret/Whisper!
                const forwardAllowed = !isOwn && !isWhisper && canForwardMessage(msg.privacyLevel);
                const deleteAllowed = isOwn || canDeleteAny;
                const hasTtl = typeof msg.expiresAtMs === 'number';
                const groupReaders = mode === 'group' ? (groupReadersByMsgId.get(msg.id) ?? []) : [];
                const effectiveReceiptStatus =
                  mode === 'group' && groupReaders.length > 0
                    ? 'read'
                    : msg.receiptStatus;

                const openMsgContextMenu = (e: React.MouseEvent) => {
                  e.preventDefault();
                  const items: ContextMenuItem[] = [
                    {
                      id: 'reply',
                      label: t('replyTitle'),
                      icon: <MessageSquareReply size={13} />,
                      onClick: () =>
                        setReplyTo({
                          senderName: msg.senderName,
                          excerpt: msg.voiceNote
                            ? `${t('voiceMessageLabel')} (${formatDuration(msg.voiceNote.durationSec)})`
                            : msg.attachment
                              ? msg.attachment.filename
                              : msg.body.length > 56
                                ? `${msg.body.slice(0, 56)}…`
                                : msg.body,
                        }),
                    },
                  ];
                  if (mode === 'group') {
                    items.push({
                      id: 'read-by',
                      label:
                        locale === 'en'
                          ? `Read by (${groupReaders.length})`
                          : `Кто прочитал (${groupReaders.length})`,
                      icon: <Eye size={13} color="var(--gold-hover)" />,
                      onClick: () =>
                        setOpenReadersMsgId((curr) => (curr === msg.id ? null : msg.id)),
                    });
                  }
                  if (!isOwn && !isWhisper) {
                    items.push({
                      id: 'forward',
                      label: t('forwardTitle'),
                      icon: <Forward size={13} />,
                      disabled: !forwardAllowed,
                      onClick: () => {
                        if (forwardAllowed) onForwardMessage(msg);
                      },
                    });
                  }
                  if (msg.body) {
                    items.push({
                      id: 'copy',
                      label: t('copy'),
                      icon: <Copy size={13} />,
                      onClick: () => {
                        navigator.clipboard?.writeText(msg.body).catch(() => {});
                        onNotify(t('copied'));
                      },
                    });
                  }
                  if (isOwn && msg.body) {
                    items.push({
                      id: 'edit',
                      label: t('editTitle'),
                      icon: <Pencil size={13} />,
                      dividerBefore: true,
                      onClick: () => {
                        setEditingId(msg.id);
                        setEditDraft(msg.body);
                      },
                    });
                  }
                  if (deleteAllowed) {
                    items.push({
                      id: 'delete',
                      label: t('deleteTitle'),
                      icon: <Trash2 size={13} />,
                      danger: true,
                      dividerBefore: !(isOwn && msg.body),
                      onClick: () => onDeleteMessage(msg.id),
                    });
                  }
                  setMsgContextMenu({ x: e.clientX, y: e.clientY, items });
                };

                return (
                  <article
                    key={msg.id}
                    className={`msg-row ${isFresh ? 'fresh' : ''} ${isEditing ? 'editing' : ''} ${hasTtl ? 'ttl-message' : ''} ${isWhisper ? 'whisper-message' : ''} ${touchActiveMsgId === msg.id ? 'touch-active' : ''}`}
                    onContextMenu={openMsgContextMenu}
                    onClick={() => {
                      if (window.innerWidth <= 860) {
                        setTouchActiveMsgId((cur) => (cur === msg.id ? null : msg.id));
                      }
                    }}
                  >
                    <AvatarMark
                      name={msg.senderName}
                      crystalSeed={isOwn ? currentUser.runeId : msg.senderId !== 'system' ? msg.senderId : undefined}
                      avatarUrl={isOwn ? currentUser.avatarUrl : msg.senderAvatarUrl}
                      runeId={isOwn ? selfRuneId : undefined}
                      size={36}
                    />

                    <div className="msg-col">
                      {isWhisper && msg.whisperTo && (
                        <div className="msg-whisper-badge">
                          <EyeOff size={11} />
                          <span>
                            {locale === 'en' ? 'Whisper →' : 'Шёпот →'}{' '}
                            {msg.whisperTo.map((r) => r.name).join(', ')}
                          </span>
                          <span className="msg-whisper-hint">
                            · {locale === 'en' ? 'visible only to recipients' : 'видно только получателям'}
                          </span>
                        </div>
                      )}
                      {msg.forwardedFrom && (
                        <div className="msg-forwarded-tag">
                          <Forward size={11.5} />
                          <span>
                            {msg.forwardedFrom.senderName
                              ? `${t('forwardedFrom')} ${msg.forwardedFrom.senderName}`
                              : t('forwardedHidden')}
                          </span>
                        </div>
                      )}

                      {msg.replyTo && (
                        <div className="msg-reply">
                          <strong>{msg.replyTo.senderName}</strong>
                          <span>{msg.replyTo.excerpt}</span>
                        </div>
                      )}

                      <div className="msg-head">
                        <span className="msg-author">{msg.senderName}</span>
                        <span className="msg-time">{msg.createdAt}</span>
                        {privacyModesEnabled && (
                          <span
                            className="msg-type-icon"
                            title={privacyMeta[msg.privacyLevel].title}
                          >
                            <PrivacyIcon level={msg.privacyLevel} size={11.5} />
                          </span>
                        )}
                        {msg.expiresAtMs && (
                          <span className="msg-ttl-pill" title={t('ttlBadgeTitle')}>
                            <Clock size={10} />
                            <span>{formatRemainingTtl(msg.expiresAtMs, nowTick)}</span>
                          </span>
                        )}
                        {msg.edited && <span className="msg-time">{t('edited')}</span>}
                        {isOwn && msg.deliveryState === 'sending' && (
                          <span
                            className="msg-receipt sending"
                            title={locale === 'en' ? 'Sending…' : 'Отправляется…'}
                          >
                            <Clock size={11.5} />
                          </span>
                        )}
                        {isOwn && msg.deliveryState === 'failed' && (
                          <span
                            className="msg-receipt failed"
                            title={msg.deliveryError || (locale === 'en' ? 'Failed to send' : 'Не отправлено')}
                          >
                            <AlertCircle size={12.5} />
                          </span>
                        )}
                        {!msg.deliveryState &&
                          (mode === 'group' ? isOwn || groupReaders.length > 0 : isOwn && Boolean(effectiveReceiptStatus)) && (
                            <span
                              className="msg-readers-anchor"
                              ref={openReadersMsgId === msg.id ? readersPopoverRef : undefined}
                            >
                              {mode === 'group' ? (
                                <button
                                  type="button"
                                  className={`msg-receipt msg-receipt-btn ${
                                    effectiveReceiptStatus === 'read' || groupReaders.length > 0
                                      ? 'read'
                                      : ''
                                  }`}
                                  onClick={(e) => {
                                    e.stopPropagation();
                                    setOpenReadersMsgId((curr) =>
                                      curr === msg.id ? null : msg.id,
                                    );
                                  }}
                                  title={
                                    groupReaders.length > 0
                                      ? `${locale === 'en' ? 'Read by' : 'Прочитали'}: ${groupReaders
                                          .map((r) => r.displayName)
                                          .join(', ')}`
                                      : locale === 'en'
                                        ? 'Not read yet — click to view'
                                        : 'Пока никто не прочитал'
                                  }
                                >
                                  {effectiveReceiptStatus === 'sent' && groupReaders.length === 0 ? (
                                    <Check size={12} />
                                  ) : (
                                    <CheckCheck size={12.5} />
                                  )}
                                  {groupReaders.length > 0 && (
                                    <span className="msg-receipt-count">{groupReaders.length}</span>
                                  )}
                                </button>
                              ) : (
                                <span
                                  className={`msg-receipt ${effectiveReceiptStatus === 'read' ? 'read' : ''}`}
                                  title={
                                    effectiveReceiptStatus === 'read'
                                      ? t('receiptRead')
                                      : effectiveReceiptStatus === 'delivered'
                                        ? t('receiptDelivered')
                                        : t('receiptSent')
                                  }
                                >
                                  {effectiveReceiptStatus === 'sent' ? (
                                    <Check size={12} />
                                  ) : (
                                    <CheckCheck size={12.5} />
                                  )}
                                </span>
                              )}

                              {mode === 'group' && openReadersMsgId === msg.id && (
                                <div
                                  className="msg-readers-popover"
                                  onClick={(e) => e.stopPropagation()}
                                >
                                  <div className="msg-readers-popover-head">
                                    <Eye size={12} color="var(--gold-hover)" />
                                    <span>
                                      {locale === 'en'
                                        ? `Read by (${groupReaders.length})`
                                        : `Прочитали (${groupReaders.length})`}
                                    </span>
                                  </div>
                                  {groupReaders.length === 0 ? (
                                    <div className="msg-readers-empty">
                                      {locale === 'en'
                                        ? 'No one has read this yet'
                                        : 'Пока никто не прочитал'}
                                    </div>
                                  ) : (
                                    <div className="msg-readers-list">
                                      {groupReaders.map((reader) => {
                                        const dt = new Date(reader.readAt * 1000);
                                        const timeStr = Number.isFinite(dt.getTime())
                                          ? `${String(dt.getHours()).padStart(2, '0')}:${String(dt.getMinutes()).padStart(2, '0')}`
                                          : '';
                                        return (
                                          <div key={reader.userId} className="msg-readers-row">
                                            <AvatarMark
                                              name={reader.displayName}
                                              crystalSeed={reader.userId}
                                              avatarUrl={reader.avatarUrl}
                                              size={20}
                                            />
                                            <span className="msg-readers-name">
                                              {reader.displayName}
                                            </span>
                                            {timeStr && (
                                              <span className="msg-readers-time">{timeStr}</span>
                                            )}
                                          </div>
                                        );
                                      })}
                                    </div>
                                  )}
                                </div>
                              )}
                            </span>
                          )}
                      </div>

                      {isEditing ? (
                        <div className="msg-edit-box">
                          <textarea
                            className="msg-edit-input"
                            rows={2}
                            value={editDraft}
                            onChange={(e) => setEditDraft(e.target.value)}
                            onKeyDown={(e) => {
                              if (e.key === 'Enter' && !e.shiftKey) {
                                e.preventDefault();
                                if (editDraft.trim()) {
                                  onEditMessage(msg.id, editDraft.trim());
                                  setEditingId(null);
                                }
                              } else if (e.key === 'Escape') {
                                setEditingId(null);
                              }
                            }}
                            autoFocus
                          />
                          <div className="msg-edit-footer">
                            <button
                              type="button"
                              className="btn-ghost"
                              style={{ height: 28, padding: '0 11px', fontSize: 12 }}
                              onClick={() => setEditingId(null)}
                            >
                              {t('cancel')}
                            </button>
                            <button
                              type="button"
                              className="btn-primary"
                              style={{ height: 28, padding: '0 12px', fontSize: 12 }}
                              disabled={!editDraft.trim()}
                              onClick={() => {
                                if (editDraft.trim()) {
                                  onEditMessage(msg.id, editDraft.trim());
                                }
                                setEditingId(null);
                              }}
                            >
                              <Check size={13} />
                              <span>{t('save')}</span>
                            </button>
                          </div>
                        </div>
                      ) : msg.body ? (
                        <div className={`msg-text ${isBlurredRoom ? 'blurred' : ''}`}>
                          {renderFormattedBody(msg.body)}
                        </div>
                      ) : null}

                      {msg.voiceNote && (
                        <VoiceNoteCard
                          note={msg.voiceNote}
                          senderId={msg.senderId}
                          onResolveUrl={onResolveAttachmentUrl}
                        />
                      )}

                      {msg.deliveryState === 'failed' && (
                        <div className="msg-failed-bar">
                          <AlertCircle size={12.5} />
                          <span
                            className="msg-failed-text"
                            title={msg.deliveryError}
                          >
                            {locale === 'en' ? 'Failed to send' : 'Не отправлено'}
                          </span>
                          {onRetryMessage && (
                            <button
                              type="button"
                              className="msg-failed-retry-btn"
                              onClick={() => onRetryMessage(msg.id)}
                            >
                              <RotateCcw size={11.5} />
                              <span>{locale === 'en' ? 'Retry' : 'Повторить'}</span>
                            </button>
                          )}
                          {onDismissFailedMessage && (
                            <button
                              type="button"
                              className="msg-failed-dismiss-btn"
                              onClick={() => onDismissFailedMessage(msg.id)}
                              title={locale === 'en' ? 'Delete' : 'Удалить'}
                            >
                              <X size={12} />
                            </button>
                          )}
                        </div>
                      )}

                      {msg.linkPreview && !isBlurredRoom && sanitizeExternalHttpUrl(msg.linkPreview.url) && (
                        <a
                          href={sanitizeExternalHttpUrl(msg.linkPreview.url)!}
                          target="_blank"
                          rel="noopener noreferrer"
                          className="link-preview-card"
                        >
                          <div className="link-preview-site">
                            <span>{msg.linkPreview.siteName ?? t('encryptedPreviewFallback')}</span>
                            <ExternalLink size={11} />
                          </div>
                          <div className="link-preview-title">{msg.linkPreview.title}</div>
                          {msg.linkPreview.description && (
                            <div className="link-preview-desc">{msg.linkPreview.description}</div>
                          )}
                        </a>
                      )}

                      {msg.attachment &&
                        (isImageAttachment(msg.attachment) ? (
                          <ImageAttachmentCard
                            attachment={msg.attachment}
                            senderId={msg.senderId}
                            blurred={isBlurredRoom}
                            onResolveUrl={onResolveAttachmentUrl}
                            onDownload={() => onDownloadAttachment(msg.attachment!, msg.senderId)}
                            onPreview={(url, filename) => setLightboxImage({ url, filename })}
                          />
                        ) : (
                          <div className="file-card">
                            <div className="file-icon">
                              {msg.attachment.deliveryMode === 'p2p' ? (
                                <Radio size={15} color="var(--priv-shadow)" />
                              ) : (
                                <FileArchive size={15} />
                              )}
                            </div>
                            <div style={{ minWidth: 0, flex: 1 }}>
                              <div className="file-name">{msg.attachment.filename}</div>
                              <div className="file-size">
                                {msg.attachment.sizeLabel}
                                {msg.attachment.deliveryMode === 'p2p'
                                  ? ` · ${t('directNoNode')}`
                                  : msg.attachment.storageNode
                                    ? ` · ${msg.attachment.storageNode}`
                                    : ''}
                              </div>
                            </div>
                            {(msg.attachment.dataUrl || msg.attachment.blobRefJson) && (
                              <button
                                type="button"
                                className="icon-btn"
                                style={{ width: 28, height: 28, flexShrink: 0 }}
                                title={locale === 'en' ? 'Download file' : 'Скачать файл'}
                                onClick={() => onDownloadAttachment(msg.attachment!, msg.senderId)}
                              >
                                <Download size={13.5} />
                              </button>
                            )}
                          </div>
                        ))}
                    </div>

                    {!isEditing && (
                      <div className="msg-actions">
                        <button
                          type="button"
                          className="msg-action-btn labeled"
                          title={t('replyTitle')}
                          onClick={() =>
                            setReplyTo({
                              senderName: msg.senderName,
                              excerpt: msg.voiceNote
                                ? `${t('voiceMessageLabel')} (${formatDuration(msg.voiceNote.durationSec)})`
                                : msg.attachment
                                  ? msg.attachment.filename
                                  : msg.body.length > 56
                                    ? `${msg.body.slice(0, 56)}…`
                                    : msg.body,
                            })
                          }
                        >
                          <MessageSquareReply size={13} strokeWidth={1.8} />
                          <span>{t('replyTitle')}</span>
                        </button>

                        {!isOwn && !isWhisper && (
                          <button
                            type="button"
                            className="msg-action-btn labeled"
                            disabled={!forwardAllowed}
                            style={{
                              opacity: forwardAllowed ? 1 : 0.34,
                              cursor: forwardAllowed ? 'pointer' : 'not-allowed',
                            }}
                            title={forwardAllowed ? t('forwardTitle') : t('forwardForbiddenTitle')}
                            onClick={() => {
                              if (forwardAllowed) onForwardMessage(msg);
                            }}
                          >
                            <Forward size={13.5} strokeWidth={1.8} />
                            <span>{t('forwardTitle')}</span>
                          </button>
                        )}

                        {((isOwn && msg.body) || deleteAllowed) && (
                          <span className="msg-actions-sep" aria-hidden="true" />
                        )}

                        {isOwn && msg.body && (
                          <button
                            type="button"
                            className="msg-action-btn"
                            title={t('editTitle')}
                            onClick={() => {
                              setEditingId(msg.id);
                              setEditDraft(msg.body);
                            }}
                          >
                            <Pencil size={13.5} strokeWidth={1.7} />
                          </button>
                        )}

                        {deleteAllowed && (
                          <button
                            type="button"
                            className="msg-action-btn danger"
                            title={t('deleteTitle')}
                            onClick={() => onDeleteMessage(msg.id)}
                          >
                            <Trash2 size={13.5} strokeWidth={1.7} />
                          </button>
                        )}
                      </div>
                    )}
                  </article>
                );
              })}
            </div>
          </div>

          <form className="composer-wrap" onSubmit={handleSubmit}>
            <div className="composer-inner">
              {showWhisperMenu && (
                <div className="whisper-popup" role="listbox">
                  <div className="whisper-popup-head">
                    <EyeOff size={12} color="var(--gold-hover)" />
                    <span>
                      {locale === 'en'
                        ? 'Whisper (/w) — pick one or more recipients by ID'
                        : 'Шёпот (/w) — выберите одного или нескольких по ID'}
                    </span>
                  </div>
                  {matchingWhisperMembers.length === 0 ? (
                    <div style={{ padding: '8px 10px', fontSize: 12, color: 'var(--text-muted)' }}>
                      {locale === 'en' ? 'No matching members' : 'Подходящих участников нет'}
                    </div>
                  ) : (
                    matchingWhisperMembers.map((cand) => {
                      const isDup = duplicateNickSet.has(cand.displayName.trim().toLowerCase());
                      return (
                        <button
                          type="button"
                          key={cand.id}
                          className="whisper-popup-item"
                          onClick={() => addWhisperRecipient(cand)}
                        >
                          <AvatarMark
                            name={cand.displayName}
                            crystalSeed={cand.id}
                            avatarUrl={cand.avatarUrl}
                            size={22}
                          />
                          <span className="whisper-popup-name">{cand.displayName}</span>
                          <span className={`whisper-popup-id ${isDup ? 'dup' : ''}`}>
                            #{cand.id.slice(0, 8)}
                          </span>
                        </button>
                      );
                    })
                  )}
                </div>
              )}

              {matchingMentions.length > 0 && !isRecording && !showWhisperMenu && (
                <div className="mention-popup">
                  {matchingMentions.map((name) => (
                    <button
                      type="button"
                      key={name}
                      className="mention-popup-item"
                      onClick={() => insertMention(name)}
                    >
                      <span className="msg-mention">@{name}</span>
                    </button>
                  ))}
                </div>
              )}

              {whisperSupported && whisperRecipients.length > 0 && (
                <div className="whisper-chips-bar">
                  <span className="whisper-chips-label">
                    <EyeOff size={12} />
                    <span>{locale === 'en' ? 'Whisper to:' : 'Шёпот →'}</span>
                  </span>
                  {whisperRecipients.map((r) => (
                    <span key={r.id} className="whisper-chip">
                      <span>{r.name}</span>
                      <span className="whisper-chip-id">#{r.id.slice(0, 6)}</span>
                      <button
                        type="button"
                        className="whisper-chip-remove"
                        onClick={() =>
                          setWhisperRecipients((prev) => prev.filter((x) => x.id !== r.id))
                        }
                      >
                        <X size={11} />
                      </button>
                    </span>
                  ))}
                  {whisperCandidates.length > whisperRecipients.length && (
                    <button
                      type="button"
                      className="whisper-add-more-btn"
                      onClick={() => setWhisperPickerOpen((v) => !v)}
                    >
                      <Plus size={11.5} />
                      <span>{locale === 'en' ? 'Add' : 'Ещё'}</span>
                    </button>
                  )}
                  <button
                    type="button"
                    className="icon-btn"
                    style={{ width: 22, height: 22, marginLeft: 'auto' }}
                    onClick={() => {
                      setWhisperRecipients([]);
                      setWhisperPickerOpen(false);
                    }}
                    title={locale === 'en' ? 'Cancel whisper' : 'Выйти из режима шёпота'}
                  >
                    <X size={12.5} />
                  </button>
                </div>
              )}

              {pendingAttachments.length > 0 && (
                <div className="paste-preview-strip multi">
                  <div className="paste-preview-items">
                    {pendingAttachments.map((att) => (
                      <div key={att.id} className="paste-preview-card">
                        {att.isImage && att.previewUrl ? (
                          <img
                            src={att.previewUrl}
                            alt={att.filename}
                            className="paste-preview-thumb"
                          />
                        ) : (
                          <div className="paste-preview-file-icon">
                            <FileArchive size={16} color="var(--gold-hover)" />
                          </div>
                        )}
                        <div className="paste-preview-meta">
                          <div className="paste-preview-name" title={att.filename}>
                            {att.filename}
                          </div>
                          <div className="paste-preview-size">{att.sizeLabel}</div>
                        </div>
                        <button
                          type="button"
                          className="paste-preview-remove"
                          onClick={() => removePendingAttachment(att.id)}
                          aria-label={locale === 'en' ? 'Remove attachment' : 'Убрать вложение'}
                        >
                          <X size={11.5} />
                        </button>
                      </div>
                    ))}
                  </div>
                  <div className="paste-preview-footer">
                    <span>
                      {pendingAttachments.length}{' '}
                      {locale === 'en'
                        ? pendingAttachments.length === 1
                          ? 'attachment · paste more (⌘V) or press Enter'
                          : 'attachments · paste more (⌘V) or press Enter'
                        : pendingAttachments.length === 1
                          ? 'вложение · можно вставить ещё (⌘V) или Enter'
                          : 'вложений · можно вставить ещё (⌘V) или Enter'}
                    </span>
                    <button
                      type="button"
                      className="lock-link-btn"
                      onClick={() => {
                        clearPendingAttachments();
                        restoreComposerCaret();
                      }}
                    >
                      {locale === 'en' ? 'Clear all' : 'Очистить'}
                    </button>
                  </div>
                </div>
              )}

              {replyTo && (
                <div className="composer-reply-strip">
                  <span>
                    {t('replyPrefix')}{' '}
                    <strong style={{ color: 'var(--text-strong)' }}>{replyTo.senderName}</strong>:{' '}
                    {replyTo.excerpt}
                  </span>
                  <button
                    type="button"
                    className="icon-btn"
                    style={{ width: 22, height: 22 }}
                    onClick={() => setReplyTo(null)}
                  >
                    <X size={13} />
                  </button>
                </div>
              )}

              <div className={`composer-bar ${isRecording ? 'recording' : ''}`}>
                {isRecording ? (
                  <>
                    <button
                      type="button"
                      className="icon-btn muted-danger"
                      style={{ width: 34, height: 34 }}
                      onClick={handleCancelRecording}
                      title={t('cancelRecording')}
                    >
                      <Trash2 size={15} />
                    </button>

                    <div className="recording-strip">
                      <span className="rec-dot" />
                      <span className="rec-timer">{formatDuration(recordSeconds)}</span>
                      <div className="rec-waves live-eq">
                        {liveEqBars.map((h, i) => (
                          <span key={i} className="rec-wave-bar" style={{ height: `${h}%` }} />
                        ))}
                      </div>
                    </div>

                    <button type="submit" className="send-circle-btn" title={t('sendVoiceTitle')}>
                      <ArrowUp size={16} strokeWidth={1.85} />
                    </button>
                  </>
                ) : (
                  <>
                    <div className="msg-type-picker" ref={attachMenuRef}>
                      <button
                        type="button"
                        className={`icon-btn ${showAttachMenu ? 'active' : ''}`}
                        style={{ width: 34, height: 34 }}
                        onClick={() => setShowAttachMenu((v) => !v)}
                        title={t('attachFileTitle')}
                      >
                        <Paperclip size={15} />
                      </button>

                      {showAttachMenu && (
                        <div className="msg-type-popup" style={{ minWidth: 256 }} role="menu">
                          <div className="msg-type-popup-title">
                            {t('attachPopupTitle')} {nodeLimitMb} {t('mbUnit')})
                          </div>
                          <button
                            type="button"
                            className="msg-type-item"
                            onClick={() => {
                              setShowAttachMenu(false);
                              fileInputRef.current?.click();
                            }}
                          >
                            <span className="msg-type-item-icon">
                              <FileUp size={13.5} color="var(--gold-hover)" />
                            </span>
                            <span className="msg-type-item-label">{t('pickFromDisk')}</span>
                          </button>
                        </div>
                      )}
                    </div>

                    {privacyModesEnabled && (
                      <div className="msg-type-picker" ref={pickerRef}>
                        <button
                          type="button"
                          className={`msg-type-trigger ${showTypeMenu ? 'open' : ''}`}
                          onClick={() => setShowTypeMenu((v) => !v)}
                          title={`${t('msgLevelHeading')}: ${privacyMeta[selectedMsgType].title}`}
                        >
                          <PrivacyIcon level={selectedMsgType} size={14} />
                        </button>

                        {showTypeMenu && (
                          <div className="msg-type-popup" style={{ minWidth: 274 }} role="menu">
                            <div className="msg-type-popup-title">{t('msgLevelHeading')}</div>
                            {ALL_LEVELS.map((lvl) => {
                              const lockedTier = PRIVACY_RANK[lvl] < PRIVACY_RANK[chatFloor];
                              const selected = selectedMsgType === lvl;
                              const meta = privacyMeta[lvl];
                              return (
                                <button
                                  type="button"
                                  key={lvl}
                                  disabled={lockedTier}
                                  className={`msg-type-item ${selected ? 'selected' : ''} ${lockedTier ? 'locked' : ''}`}
                                  onClick={() => {
                                    if (lockedTier) return;
                                    setSelectedMsgType(lvl);
                                    setShowTypeMenu(false);
                                  }}
                                  title={lockedTier ? t('msgLevelLockedTitle') : meta.shortDesc}
                                >
                                  <span className="msg-type-item-icon">
                                    <PrivacyIcon level={lvl} size={13.5} />
                                  </span>
                                  <span className="msg-type-item-label">{meta.title}</span>
                                  {lockedTier ? (
                                    <Lock size={11.5} color="var(--text-faint)" />
                                  ) : selected ? (
                                    <Check size={12.5} color="var(--gold-hover)" />
                                  ) : null}
                                </button>
                              );
                            })}

                            {canShowChatDowngrade && (
                              <>
                                <div className="popup-divider" />
                                <div className="msg-type-popup-title">
                                  {t('chatLevelHeading')} · {privacyMeta[chatFloor].title}
                                </div>

                                {chatFloor === 'super_secret' ? (
                                  <div className="popup-caption">{t('ephemeralImmutableNote')}</div>
                                ) : downgradeTargets.length > 0 ? (
                                  <>
                                    {downgradeTargets.map((lvl) => (
                                      <button
                                        type="button"
                                        key={`down-${lvl}`}
                                        className="msg-type-item"
                                        onClick={() => {
                                          onDowngradeChatPrivacy(lvl);
                                          setShowTypeMenu(false);
                                        }}
                                      >
                                        <span className="msg-type-item-icon">
                                          <PrivacyIcon level={lvl} size={13.5} />
                                        </span>
                                        <span className="msg-type-item-label">
                                          {t('downgradeChatTo')}{' '}
                                          {locale === 'ru'
                                            ? `«${privacyMeta[lvl].title}»`
                                            : privacyMeta[lvl].title}
                                        </span>
                                        <ArrowDownRight size={12.5} color="var(--gold-hover)" />
                                      </button>
                                    ))}
                                    <div className="popup-caption">{t('downgradeImmediateNote')}</div>
                                  </>
                                ) : (
                                  <div className="popup-caption">{t('raiseForbiddenNote')}</div>
                                )}
                              </>
                            )}
                          </div>
                        )}
                      </div>
                    )}

                    <input
                      ref={composerInputRef}
                      className="composer-input"
                      value={draft}
                      onChange={(e) => setDraft(e.target.value)}
                      onPaste={handlePasteClipboard}
                      placeholder={
                        whisperRecipients.length > 0
                          ? locale === 'en'
                            ? `Whisper to ${whisperRecipients.map((r) => r.name).join(', ')}…`
                            : `Шепнуть ${whisperRecipients.map((r) => r.name).join(', ')}…`
                          : mode === 'guild'
                            ? `${t('writeInChannel')} #${channel?.name ?? ''} (${locale === 'en' ? '/w to whisper' : '/w чтобы шепнуть'})`
                            : mode === 'group' && groupChat
                              ? `${t('writeInGroup')} ${groupChat.localAlias || groupChat.name} (/w)`
                              : `${t('writeToPeer')} ${dmChat?.peerName ?? ''}`
                      }
                    />

                    {privacyModesEnabled && (
                      <div className="msg-type-picker" ref={ttlMenuRef}>
                        <button
                          type="button"
                          className={`icon-btn ${ttlSecs ? 'active' : ''}`}
                          style={{
                            width: ttlSecs ? 'auto' : 34,
                            height: 34,
                            padding: ttlSecs ? '0 9px' : 0,
                            gap: 4,
                            fontSize: 11,
                            fontFamily: 'var(--font-mono)',
                          }}
                          onClick={() => setShowTtlMenu((v) => !v)}
                          title={t('ttlBtnTitle')}
                        >
                          <Clock size={14} />
                          {ttlSecs && <span>{activeTtlMeta.shortLabel}</span>}
                        </button>

                        {showTtlMenu && (
                          <div className="msg-type-popup align-right-popup" style={{ minWidth: 204 }} role="menu">
                            <div className="msg-type-popup-title">{t('ttlMenuTitle')}</div>
                            {ttlOptions.map((opt) => {
                              const active = opt.secs === ttlSecs;
                              return (
                                <button
                                  type="button"
                                  key={opt.label}
                                  className={`msg-type-item ${active ? 'selected' : ''}`}
                                  onClick={() => {
                                    setTtlSecs(opt.secs);
                                    setShowTtlMenu(false);
                                  }}
                                >
                                  <span className="msg-type-item-label">{opt.label}</span>
                                  {active && <Check size={12} color="var(--gold-hover)" />}
                                </button>
                              );
                            })}
                          </div>
                        )}
                      </div>
                    )}

                    <button
                      type="button"
                      className={`icon-btn composer-mic-btn ${draft.trim() || pendingAttachments.length > 0 ? 'mobile-hide-when-typing' : ''}`}
                      style={{ width: 34, height: 34 }}
                      onClick={() => void handleStartRecording()}
                      title={t('recordVoiceTitle')}
                    >
                      <Mic size={15} />
                    </button>

                    <button
                      type="submit"
                      className={`send-circle-btn ${!draft.trim() && pendingAttachments.length === 0 ? 'mobile-hide-when-empty' : ''}`}
                      disabled={!draft.trim() && pendingAttachments.length === 0}
                      title={t('sendTitle')}
                    >
                      <ArrowUp size={16} strokeWidth={1.85} />
                    </button>
                  </>
                )}
              </div>
            </div>
          </form>
        </>
      )}

      {lightboxImage && sanitizeImageSrcUrl(lightboxImage.url) && (
        <div
          className="image-lightbox-overlay"
          onClick={() => setLightboxImage(null)}
        >
          <div className="image-lightbox-card" onClick={(e) => e.stopPropagation()}>
            <div className="image-lightbox-head">
              <span>{lightboxImage.filename}</span>
              <div style={{ display: 'flex', gap: 6 }}>
                <a
                  href={sanitizeImageSrcUrl(lightboxImage.url)!}
                  download={lightboxImage.filename}
                  className="icon-btn"
                  style={{ width: 28, height: 28 }}
                  title={locale === 'en' ? 'Download' : 'Скачать'}
                >
                  <Download size={14} />
                </a>
                <button
                  type="button"
                  className="icon-btn"
                  style={{ width: 28, height: 28 }}
                  onClick={() => setLightboxImage(null)}
                >
                  <X size={15} />
                </button>
              </div>
            </div>
            <img src={sanitizeImageSrcUrl(lightboxImage.url)!} alt={lightboxImage.filename} className="image-lightbox-img" />
          </div>
        </div>
      )}

      <ContextMenu menu={msgContextMenu} onClose={() => setMsgContextMenu(null)} />
    </main>
  );
});
