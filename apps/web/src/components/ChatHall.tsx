import React, { useEffect, useMemo, useRef, useState } from 'react';
import {
  ArrowDownRight,
  ArrowUp,
  Check,
  CheckCheck,
  Clock,
  CornerUpLeft,
  CornerUpRight,
  ExternalLink,
  Eye,
  EyeOff,
  FileArchive,
  FileUp,
  Flame,
  HardDriveUpload,
  Hash,
  KeyRound,
  Lock,
  Mic,
  PanelRight,
  Paperclip,
  Pause,
  Pencil,
  Play,
  Radio,
  Search,
  ShieldAlert,
  Trash2,
  Users,
  X,
} from 'lucide-react';
import {
  canDowngradeChatLevel,
  canForwardMessage,
  ChatMessage,
  DirectChat,
  GroupChat,
  GuildChannel,
  PRIVACY_META,
  PRIVACY_RANK,
  PrivacyLevel,
  STATUS_LABEL,
  TTL_OPTIONS,
  VoiceNote,
} from '../types/rune';
import { PrivacyIcon } from './PrivacyIcon';
import { AvatarMark, RuneBrandMark } from './RuneEmblem';

export type ActiveChatMode = 'guild' | 'dm' | 'group';

interface ChatHallProps {
  mode: ActiveChatMode;
  channel: GuildChannel;
  dmChat: DirectChat;
  groupChat: GroupChat | null;
  messages: ChatMessage[];
  freshMessageId: string | null;
  secretUnlocked: boolean;
  antiSpyBlur: boolean;
  showMembers: boolean;
  selfRuneId?: string;
  nodeLimitMb: number;
  mentionCandidates: string[];
  canDowngradeActiveGroup: boolean;
  onUnlockSecretLayer: (password: string) => void;
  onLockSecretLayer: () => void;
  onToggleAntiSpyBlur: () => void;
  onForceEnableAntiSpyBlur: () => void;
  onBurnSuperSecret: (burnForBoth: boolean) => void;
  onDowngradeChatPrivacy: (newLevel: PrivacyLevel) => void;
  onOpenSearch: () => void;
  onForwardMessage: (msg: ChatMessage) => void;
  onSendMessage: (
    text: string,
    privacyLevel: PrivacyLevel,
    replyTo?: { senderName: string; excerpt: string },
    ttlSecs?: number | null,
  ) => void;
  onSendVoiceNote: (
    voiceNote: VoiceNote,
    privacyLevel: PrivacyLevel,
    ttlSecs?: number | null,
  ) => void;
  onPickFile: (
    fileInfo: { filename: string; sizeBytes: number; sizeLabel: string },
    privacyLevel: PrivacyLevel,
  ) => void;
  onEditMessage: (msgId: string, newBody: string) => void;
  onDeleteMessage: (msgId: string) => void;
  onToggleMembers: () => void;
}

function formatDuration(sec: number): string {
  const safe = Math.max(0, Math.floor(sec));
  const m = Math.floor(safe / 60);
  const s = safe % 60;
  return `${m}:${String(s).padStart(2, '0')}`;
}

function formatBytes(bytes: number): string {
  if (bytes >= 1024 * 1024 * 1024) {
    return `${(bytes / (1024 * 1024 * 1024)).toFixed(1)} ГБ`;
  }
  if (bytes >= 1024 * 1024) {
    return `${(bytes / (1024 * 1024)).toFixed(1)} МБ`;
  }
  return `${Math.max(1, Math.round(bytes / 1024))} КБ`;
}

function formatRemainingTtl(expiresAtMs: number, nowMs: number): string {
  const rem = Math.max(0, Math.ceil((expiresAtMs - nowMs) / 1000));
  if (rem >= 3600) return `${Math.ceil(rem / 3600)}ч`;
  if (rem >= 60) return `${Math.ceil(rem / 60)}м`;
  return `${rem}с`;
}

const ALL_LEVELS: PrivacyLevel[] = ['common', 'shadow', 'secret', 'super_secret'];

/** Interactive click-to-reveal Spoiler span (`||text||`) */
const SpoilerChip: React.FC<{ text: string }> = ({ text }) => {
  const [revealed, setRevealed] = useState(false);
  return (
    <button
      type="button"
      className={`msg-spoiler ${revealed ? 'revealed' : ''}`}
      onClick={() => setRevealed((v) => !v)}
      title={revealed ? 'Скрыть спойлер' : 'Показать скрытый текст'}
    >
      {text}
    </button>
  );
};

/** Renders inline code, fenced code blocks, spoilers ||...||, bold, and @mentions */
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
            return <strong key={idx} style={{ color: 'var(--text-strong)' }}>{tok.slice(2, -2)}</strong>;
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

/**
 * Realistic Voice Message Player with pointer-drag scrubbing/seeking,
 * reactive live equalizer dynamics while playing, hover seek time, and speed toggle.
 */
const VoiceNoteCard: React.FC<{ note: VoiceNote }> = ({ note }) => {
  const [playing, setPlaying] = useState(false);
  const [progress, setProgress] = useState(0);
  const [speed, setSpeed] = useState<1 | 1.5 | 2>(1);
  const [isScrubbing, setIsScrubbing] = useState(false);
  const [hoverRatio, setHoverRatio] = useState<number | null>(null);
  const [eqTick, setEqTick] = useState(0);
  const waveRef = useRef<HTMLDivElement | null>(null);

  const normalizedBars = useMemo(() => {
    const target = 36;
    if (note.bars.length === target) return note.bars;
    return Array.from({ length: target }, (_, i) => {
      const srcIdx = Math.floor((i / target) * note.bars.length);
      const base = note.bars[srcIdx] ?? 42;
      // Add natural micro-dynamics between neighboring bars
      const waveMod = Math.sin(i * 0.85) * 8;
      return Math.max(14, Math.min(96, Math.round(base + waveMod)));
    });
  }, [note.bars]);

  useEffect(() => {
    if (!playing || isScrubbing) return;
    const totalMs = Math.max(note.durationSec, 1) * 1000;
    const stepMs = 60;
    const timer = window.setInterval(() => {
      setEqTick((t) => t + 1);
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
  }, [playing, isScrubbing, note.durationSec, speed]);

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
    setProgress(computeRatio(e.clientX));
  };

  const handlePointerMove = (e: React.PointerEvent<HTMLDivElement>) => {
    const r = computeRatio(e.clientX);
    setHoverRatio(r);
    if (isScrubbing) {
      setProgress(r);
    }
  };

  const handlePointerUp = (e: React.PointerEvent<HTMLDivElement>) => {
    if (isScrubbing) {
      setProgress(computeRatio(e.clientX));
      setIsScrubbing(false);
      e.currentTarget.releasePointerCapture(e.pointerId);
    }
  };

  const displayRatio = isScrubbing ? progress : progress;
  const currentSec = Math.round(displayRatio * note.durationSec);
  const timeDisplay =
    playing || progress > 0
      ? `${formatDuration(currentSec)} / ${formatDuration(note.durationSec)}`
      : formatDuration(note.durationSec);

  const cycleSpeed = () => {
    setSpeed((s) => (s === 1 ? 1.5 : s === 1.5 ? 2 : 1));
  };

  return (
    <div className={`voice-note-card ${playing ? 'playing' : ''}`}>
      <button
        type="button"
        className="voice-play-btn"
        onClick={() => setPlaying((p) => !p)}
        aria-label={playing ? 'Пауза' : 'Воспроизвести'}
      >
        {playing ? <Pause size={13} /> : <Play size={13} style={{ marginLeft: 1 }} />}
      </button>

      <div
        ref={waveRef}
        className="voice-waveform scrubbable"
        role="slider"
        aria-label="Перемотка голосового сообщения"
        aria-valuemin={0}
        aria-valuemax={note.durationSec}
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
            setProgress((p) => Math.min(1, p + 0.1));
          } else if (e.key === 'ArrowLeft') {
            setProgress((p) => Math.max(0, p - 0.1));
          }
        }}
      >
        {normalizedBars.map((baseHeight, idx) => {
          const barRatio = (idx + 0.5) / normalizedBars.length;
          const isPlayed = barRatio <= displayRatio && (playing || displayRatio > 0);
          const isHovered = hoverRatio !== null && barRatio <= hoverRatio && !isPlayed;
          const distFromHead = Math.abs(barRatio - displayRatio);

          // Live organic equalizer bounce near the active playhead when playing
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

        {/* Gold seek playhead needle */}
        {(playing || displayRatio > 0 || isScrubbing) && (
          <span
            className="voice-playhead"
            style={{ left: `${Math.min(100, Math.max(0, displayRatio * 100))}%` }}
          />
        )}

        {/* Hover seek timestamp pill */}
        {hoverRatio !== null && (
          <span
            className="voice-hover-tip"
            style={{ left: `${Math.min(92, Math.max(8, hoverRatio * 100))}%` }}
          >
            {formatDuration(Math.round(hoverRatio * note.durationSec))}
          </span>
        )}
      </div>

      <span className="voice-note-time">{timeDisplay}</span>

      <button
        type="button"
        className="voice-speed-btn"
        onClick={cycleSpeed}
        title="Скорость воспроизведения"
      >
        {speed}×
      </button>
    </div>
  );
};

export const ChatHall: React.FC<ChatHallProps> = ({
  mode,
  channel,
  dmChat,
  groupChat,
  messages,
  freshMessageId,
  secretUnlocked,
  antiSpyBlur,
  showMembers,
  selfRuneId,
  nodeLimitMb,
  mentionCandidates,
  canDowngradeActiveGroup,
  onUnlockSecretLayer,
  onLockSecretLayer,
  onToggleAntiSpyBlur,
  onForceEnableAntiSpyBlur,
  onBurnSuperSecret,
  onDowngradeChatPrivacy,
  onOpenSearch,
  onForwardMessage,
  onSendMessage,
  onSendVoiceNote,
  onPickFile,
  onEditMessage,
  onDeleteMessage,
  onToggleMembers,
}) => {
  const [draft, setDraft] = useState('');
  const [replyTo, setReplyTo] = useState<{ senderName: string; excerpt: string } | null>(null);
  const [editingId, setEditingId] = useState<string | null>(null);
  const [editDraft, setEditDraft] = useState('');
  const [secretPassword, setSecretPassword] = useState('');
  const [isBurning, setIsBurning] = useState(false);
  const [ttlSecs, setTtlSecs] = useState<number | null>(null);
  const [nowTick, setNowTick] = useState(() => Date.now());

  const [showTypeMenu, setShowTypeMenu] = useState(false);
  const [showBurnMenu, setShowBurnMenu] = useState(false);
  const [showAttachMenu, setShowAttachMenu] = useState(false);
  const [showTtlMenu, setShowTtlMenu] = useState(false);

  // Voice recording state with realistic multi-band live equalizer
  const [isRecording, setIsRecording] = useState(false);
  const [recordSeconds, setRecordSeconds] = useState(0);
  const [liveEqBars, setLiveEqBars] = useState<number[]>([]);
  const capturedWaveformRef = useRef<number[]>([]);

  const pickerRef = useRef<HTMLDivElement | null>(null);
  const burnMenuRef = useRef<HTMLDivElement | null>(null);
  const attachMenuRef = useRef<HTMLDivElement | null>(null);
  const ttlMenuRef = useRef<HTMLDivElement | null>(null);
  const fileInputRef = useRef<HTMLInputElement | null>(null);

  const chatFloor: PrivacyLevel =
    mode === 'guild'
      ? (channel.privacyType ?? 'common')
      : mode === 'group' && groupChat
        ? groupChat.chatType
        : dmChat.chatType;
  const [selectedMsgType, setSelectedMsgType] = useState<PrivacyLevel>(chatFloor);

  const scopeKey =
    mode === 'guild'
      ? `ch:${channel.id}`
      : mode === 'group' && groupChat
        ? `grp:${groupChat.id}`
        : `dm:${dmChat.id}`;

  useEffect(() => {
    setSelectedMsgType(chatFloor);
    setReplyTo(null);
    setEditingId(null);
    setShowTypeMenu(false);
    setShowBurnMenu(false);
    setShowAttachMenu(false);
    setShowTtlMenu(false);
    setIsRecording(false);
    setRecordSeconds(0);
  }, [chatFloor, scopeKey]);

  // Refresh TTL countdown badges every second when active TTL messages exist
  const hasTtlMessages = messages.some((m) => typeof m.expiresAtMs === 'number');
  useEffect(() => {
    if (!hasTtlMessages) return;
    const t = window.setInterval(() => setNowTick(Date.now()), 1000);
    return () => window.clearInterval(t);
  }, [hasTtlMessages]);

  // Automatic anti-spy re-blur when window loses focus or tab becomes hidden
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

  // Close popovers on outside click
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

  // Live reactive 28-band equalizer during recording (updates smoothly every 120ms)
  useEffect(() => {
    if (!isRecording) return;
    const secTimer = window.setInterval(() => {
      setRecordSeconds((s) => s + 1);
    }, 1000);
    let phase = 0;
    const eqTimer = window.setInterval(() => {
      phase += 0.45;
      const speechPulse = 0.55 + 0.45 * Math.sin(phase * 0.7) * Math.cos(phase * 0.31);
      const nextBars = Array.from({ length: 28 }, (_, i) => {
        const envelope = Math.sin(((i + 1) / 29) * Math.PI);
        const ripple = 0.5 + 0.5 * Math.sin(phase * 1.4 + i * 0.55);
        const val = Math.round(14 + 80 * envelope * (0.35 + 0.65 * speechPulse * ripple));
        return Math.max(14, Math.min(96, val));
      });
      setLiveEqBars(nextBars);
      capturedWaveformRef.current.push(nextBars[14]);
    }, 120);
    return () => {
      window.clearInterval(secTimer);
      window.clearInterval(eqTimer);
    };
  }, [isRecording]);

  const scrollRef = useRef<HTMLDivElement | null>(null);
  useEffect(() => {
    if (scrollRef.current) {
      scrollRef.current.scrollTop = scrollRef.current.scrollHeight;
    }
  }, [messages.length, scopeKey]);

  // @mention autocomplete helper
  const mentionMatch = draft.match(/(?:^|\s)@([A-Za-zА-Яа-яЁё0-9_-]*)$/);
  const matchingMentions = useMemo(() => {
    if (!mentionMatch) return [];
    const q = mentionMatch[1].toLowerCase();
    return ['всем', ...mentionCandidates]
      .filter((name) => name.toLowerCase().startsWith(q))
      .slice(0, 5);
  }, [mentionMatch, mentionCandidates]);

  const insertMention = (name: string) => {
    setDraft((prev) => prev.replace(/@([A-Za-zА-Яа-яЁё0-9_-]*)$/, `@${name} `));
  };

  const superSecretBlockedOffline =
    mode === 'dm' && selectedMsgType === 'super_secret' && dmChat.peerStatus === 'offline';

  const handleStartRecording = () => {
    if (superSecretBlockedOffline) return;
    capturedWaveformRef.current = [];
    setIsRecording(true);
    setRecordSeconds(1);
    setLiveEqBars(Array.from({ length: 28 }, (_, i) => 22 + Math.round(Math.sin(i * 0.4) * 32 + 24)));
  };

  const handleCancelRecording = () => {
    setIsRecording(false);
    setRecordSeconds(0);
    setLiveEqBars([]);
    capturedWaveformRef.current = [];
  };

  const handleFinishRecording = () => {
    const duration = Math.max(1, recordSeconds);
    const raw = capturedWaveformRef.current;
    const bars = Array.from({ length: 36 }, (_, i) => {
      if (raw.length >= 6) {
        const idx = Math.floor((i / 36) * raw.length);
        return raw[idx] ?? 42;
      }
      return Math.max(16, Math.min(92, Math.round(28 + Math.sin(i * 0.55) * 34 + ((i * 17) % 24))));
    });
    onSendVoiceNote(
      {
        id: `vn-${Date.now()}`,
        durationSec: duration,
        bars,
      },
      selectedMsgType,
      ttlSecs,
    );
    setIsRecording(false);
    setRecordSeconds(0);
    setLiveEqBars([]);
    capturedWaveformRef.current = [];
  };

  const handleSubmit = (e: React.FormEvent) => {
    e.preventDefault();
    if (superSecretBlockedOffline) return;
    if (isRecording) {
      handleFinishRecording();
      return;
    }
    const trimmed = draft.trim();
    if (!trimmed) return;
    onSendMessage(trimmed, selectedMsgType, replyTo ?? undefined, ttlSecs);
    setDraft('');
    setReplyTo(null);
  };

  const handleBurn = (burnForBoth: boolean) => {
    setShowBurnMenu(false);
    setIsBurning(true);
    window.setTimeout(() => {
      onBurnSuperSecret(burnForBoth);
      setIsBurning(false);
    }, 500);
  };

  const isSecretLocked =
    ((mode === 'dm' && dmChat.chatType === 'secret') ||
      (mode === 'group' && groupChat?.chatType === 'secret')) &&
    !secretUnlocked;
  const isBlurredRoom =
    (chatFloor === 'secret' || chatFloor === 'super_secret') && antiSpyBlur;

  const activeColor = PRIVACY_META[chatFloor].colorVar;
  const canShowChatDowngrade =
    mode === 'dm' || (mode === 'group' && Boolean(groupChat) && canDowngradeActiveGroup);
  const downgradeTargets = ALL_LEVELS.filter((lvl) => canDowngradeChatLevel(chatFloor, lvl));
  const activeTtlMeta = TTL_OPTIONS.find((t) => t.secs === ttlSecs) ?? TTL_OPTIONS[0];

  const groupOnlineCount = groupChat
    ? groupChat.members.filter((m) => m.status !== 'offline').length
    : 0;

  return (
    <main className="chat-main">
      {/* Hidden native file input */}
      <input
        ref={fileInputRef}
        type="file"
        style={{ display: 'none' }}
        onChange={(e) => {
          const file = e.target.files?.[0];
          if (file) {
            onPickFile(
              {
                filename: file.name,
                sizeBytes: file.size,
                sizeLabel: formatBytes(file.size),
              },
              selectedMsgType,
            );
          }
          e.target.value = '';
        }}
      />

      {/* Clean Top Bar: Guild channel / DM Peer + Presence Status / Group Chat + Online Count */}
      <header
        className="chat-topbar"
        style={
          chatFloor !== 'common'
            ? { boxShadow: `inset 0 -1px 0 ${activeColor}40` }
            : undefined
        }
      >
        <div className="chat-topbar-left">
          {mode === 'guild' ? (
            <>
              <span style={{ color: activeColor, display: 'inline-flex' }}>
                <Hash size={15} strokeWidth={1.9} />
              </span>
              <h1 className="chat-topbar-title">{channel.name}</h1>
              {channel.topic && (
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
                  {groupChat.members.length} участн. · {groupOnlineCount} в сети
                </span>
              </span>
            </>
          ) : (
            <>
              <h1 className="chat-topbar-title">{dmChat.peerName}</h1>
              <span className="chat-topbar-sep" />
              {/* Replaced privacy pill with Peer Presence Status per review comment! */}
              <span className="topbar-presence-status">
                <span className={`inline-status-dot ${dmChat.peerStatus}`} />
                <span>{STATUS_LABEL[dmChat.peerStatus]}</span>
              </span>
              {(dmChat.localAlias ||
                (dmChat.title &&
                  dmChat.title !== PRIVACY_META[dmChat.chatType].title &&
                  dmChat.title !== 'Основной')) && (
                <>
                  <span className="chat-topbar-sep" />
                  <span className="chat-topbar-topic">{dmChat.localAlias || dmChat.title}</span>
                </>
              )}
            </>
          )}
        </div>

        <div className="chat-topbar-right">
          <button
            type="button"
            className="icon-btn"
            onClick={onOpenSearch}
            title="Поиск по сообщениям (⌘K)"
          >
            <Search size={14.5} />
          </button>

          {(chatFloor === 'secret' || chatFloor === 'super_secret') && !isSecretLocked && (
            <button
              type="button"
              className="icon-btn"
              onClick={onToggleAntiSpyBlur}
              title={antiSpyBlur ? 'Показать текст' : 'Скрыть текст (антишпион)'}
            >
              {antiSpyBlur ? <EyeOff size={15} /> : <Eye size={15} />}
            </button>
          )}

          {(mode === 'dm' || mode === 'group') && chatFloor === 'secret' && secretUnlocked && (
            <button
              type="button"
              className="icon-btn"
              onClick={onLockSecretLayer}
              title="Запереть секретный слой"
            >
              <Lock size={14} />
            </button>
          )}

          {chatFloor === 'super_secret' && (
            <div className="topbar-popover-anchor" ref={burnMenuRef}>
              <button
                type="button"
                className="icon-btn"
                onClick={() => setShowBurnMenu((v) => !v)}
                disabled={messages.length === 0}
                title="Сжечь эфемерную сессию"
                style={{ color: messages.length > 0 ? 'var(--priv-super)' : undefined }}
              >
                <Flame size={15} />
              </button>

              {showBurnMenu && (
                <div className="topbar-popover align-right" role="menu">
                  <div className="topbar-popover-head">
                    <span>Сжечь эфемерную сессию</span>
                  </div>
                  <p className="topbar-popover-desc">
                    Ключи сессии и переписка в оперативной памяти будут обнулены безвозвратно.
                  </p>
                  <div style={{ display: 'flex', flexDirection: 'column', gap: 6 }}>
                    <button
                      type="button"
                      className="btn-ghost"
                      style={{ height: 32, justifyContent: 'flex-start', borderRadius: 9 }}
                      onClick={() => handleBurn(false)}
                    >
                      <Flame size={13} color="var(--priv-super)" />
                      <span>Сжечь только у себя</span>
                    </button>
                    <button
                      type="button"
                      className="btn-danger"
                      style={{ height: 32, justifyContent: 'flex-start', borderRadius: 9 }}
                      onClick={() => handleBurn(true)}
                    >
                      <Flame size={13} />
                      <span>Сжечь у обоих</span>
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
              title={showMembers ? 'Скрыть участников' : 'Показать участников'}
            >
              <PanelRight size={15} />
            </button>
          )}
        </div>
      </header>

      {/* Secret Gate OR Messages */}
      {isSecretLocked ? (
        <div className="secret-gate">
          <form
            className="secret-gate-card"
            onSubmit={(e) => {
              e.preventDefault();
              onUnlockSecretLayer(secretPassword || 'unlock');
              setSecretPassword('');
            }}
          >
            <div style={{ display: 'flex', justifyContent: 'center' }}>
              <RuneBrandMark size={30} />
            </div>
            <h3>Секретный чат</h3>
            <p>Введите локальный пароль секретного слоя устройства, чтобы расшифровать переписку.</p>
            <input
              type="password"
              className="field-input"
              value={secretPassword}
              onChange={(e) => setSecretPassword(e.target.value)}
              placeholder="Пароль секретного слоя"
              autoFocus
            />
            <button
              type="submit"
              className="btn-primary"
              style={{ width: '100%', marginTop: 12 }}
            >
              <KeyRound size={14} />
              <span>Открыть</span>
            </button>
          </form>
        </div>
      ) : (
        <>
          <div
            ref={scrollRef}
            className={`messages-scroll ${isBurning ? 'burning' : ''}`}
          >
            <div className="messages-inner" key={scopeKey}>
              {messages.length === 0 && (
                <div
                  style={{
                    padding: '64px 0',
                    textAlign: 'center',
                    fontSize: 13,
                    color: 'var(--text-faint)',
                  }}
                >
                  {chatFloor === 'super_secret'
                    ? 'Эфемерная сессия пуста — история не записывается на диск'
                    : 'Сообщений пока нет'}
                </div>
              )}

              {messages.map((msg) => {
                if (msg.isSystem) {
                  return (
                    <div key={msg.id} className="msg-system-line">
                      <PrivacyIcon level={msg.privacyLevel} size={12} />
                      <span>{msg.body}</span>
                      <span className="msg-time">{msg.createdAt}</span>
                    </div>
                  );
                }

                const isOwn = msg.senderId === 'me';
                const isEditing = editingId === msg.id;
                const isFresh = msg.id === freshMessageId;
                const forwardAllowed = canForwardMessage(msg.privacyLevel);

                return (
                  <article
                    key={msg.id}
                    className={`msg-row ${isFresh ? 'fresh' : ''} ${isEditing ? 'editing' : ''}`}
                  >
                    <AvatarMark
                      name={msg.senderName}
                      runeId={isOwn ? selfRuneId : undefined}
                      size={36}
                    />

                    <div className="msg-col">
                      {msg.forwardedFrom && (
                        <div className="msg-forwarded-tag">
                          <CornerUpRight size={11} />
                          <span>
                            Переслано
                            {msg.forwardedFrom.senderName
                              ? ` от ${msg.forwardedFrom.senderName}`
                              : ' (автор скрыт)'}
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
                        <span
                          className="msg-type-icon"
                          title={PRIVACY_META[msg.privacyLevel].title}
                        >
                          <PrivacyIcon level={msg.privacyLevel} size={11.5} />
                        </span>
                        {msg.expiresAtMs && (
                          <span className="msg-ttl-pill" title="Самоуничтожение по таймеру">
                            <Clock size={10} />
                            <span>{formatRemainingTtl(msg.expiresAtMs, nowTick)}</span>
                          </span>
                        )}
                        {msg.edited && <span className="msg-time">изменено</span>}
                        {isOwn && msg.receiptStatus && (
                          <span
                            className={`msg-receipt ${msg.receiptStatus === 'read' ? 'read' : ''}`}
                            title={
                              msg.receiptStatus === 'read'
                                ? 'Прочитано'
                                : msg.receiptStatus === 'delivered'
                                  ? 'Доставлено'
                                  : 'Отправлено'
                            }
                          >
                            {msg.receiptStatus === 'sent' ? (
                              <Check size={12} />
                            ) : (
                              <CheckCheck size={12.5} />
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
                              Отмена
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
                              <span>Сохранить</span>
                            </button>
                          </div>
                        </div>
                      ) : msg.body ? (
                        <div className={`msg-text ${isBlurredRoom ? 'blurred' : ''}`}>
                          {renderFormattedBody(msg.body)}
                        </div>
                      ) : null}

                      {msg.voiceNote && <VoiceNoteCard note={msg.voiceNote} />}

                      {msg.linkPreview && !isBlurredRoom && (
                        <a
                          href={msg.linkPreview.url}
                          target="_blank"
                          rel="noreferrer"
                          className="link-preview-card"
                        >
                          <div className="link-preview-site">
                            <span>{msg.linkPreview.siteName ?? 'Зашифрованное превью'}</span>
                            <ExternalLink size={11} />
                          </div>
                          <div className="link-preview-title">{msg.linkPreview.title}</div>
                          {msg.linkPreview.description && (
                            <div className="link-preview-desc">{msg.linkPreview.description}</div>
                          )}
                        </a>
                      )}

                      {msg.attachment && (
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
                                ? ' · Напрямую без узла'
                                : msg.attachment.storageNode
                                  ? ` · ${msg.attachment.storageNode}`
                                  : ''}
                            </div>
                          </div>
                        </div>
                      )}
                    </div>

                    {/* Clean Hover Toolbar: Reply, Forward (blocked on Secret/SuperSecret), Edit, Delete */}
                    {!isEditing && (
                      <div className="msg-actions">
                        <button
                          type="button"
                          className="msg-action-btn"
                          title="Ответить"
                          onClick={() =>
                            setReplyTo({
                              senderName: msg.senderName,
                              excerpt: msg.voiceNote
                                ? `Голосовое сообщение (${formatDuration(msg.voiceNote.durationSec)})`
                                : msg.body.length > 56
                                  ? `${msg.body.slice(0, 56)}…`
                                  : msg.body,
                            })
                          }
                        >
                          <CornerUpLeft size={14} strokeWidth={1.7} />
                        </button>

                        <button
                          type="button"
                          className="msg-action-btn"
                          disabled={!forwardAllowed}
                          style={{ opacity: forwardAllowed ? 1 : 0.3, cursor: forwardAllowed ? 'pointer' : 'not-allowed' }}
                          title={
                            forwardAllowed
                              ? 'Переслать'
                              : 'Пересылка запрещена для Секретных и Эфемерных сообщений'
                          }
                          onClick={() => {
                            if (forwardAllowed) onForwardMessage(msg);
                          }}
                        >
                          <CornerUpRight size={14} strokeWidth={1.7} />
                        </button>

                        {isOwn && msg.body && (
                          <button
                            type="button"
                            className="msg-action-btn"
                            title="Изменить"
                            onClick={() => {
                              setEditingId(msg.id);
                              setEditDraft(msg.body);
                            }}
                          >
                            <Pencil size={13.5} strokeWidth={1.7} />
                          </button>
                        )}

                        <button
                          type="button"
                          className="msg-action-btn danger"
                          title="Удалить"
                          onClick={() => onDeleteMessage(msg.id)}
                        >
                          <Trash2 size={13.5} strokeWidth={1.7} />
                        </button>
                      </div>
                    )}
                  </article>
                );
              })}
            </div>
          </div>

          {/* Composer: File Picker + Privacy Switcher (Message Tier + 1-Click Chat Downgrade) + TTL + @Mentions + Voice Equalizer */}
          <form className="composer-wrap" onSubmit={handleSubmit}>
            <div className="composer-inner">
              {matchingMentions.length > 0 && !isRecording && (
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

              {superSecretBlockedOffline && (
                <div className="composer-warn-strip">
                  <ShieldAlert size={13.5} color="var(--priv-super)" />
                  <span>
                    {dmChat.peerName} не в сети — эфемерные сообщения передаются только напрямую
                    онлайн и не сохраняются в очередь.
                  </span>
                </div>
              )}

              {replyTo && (
                <div className="composer-reply-strip">
                  <span>
                    Ответ <strong style={{ color: 'var(--text-strong)' }}>{replyTo.senderName}</strong>:{' '}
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
                      title="Отменить запись"
                    >
                      <Trash2 size={15} />
                    </button>

                    <div className="recording-strip">
                      <span className="rec-dot" />
                      <span className="rec-timer">{formatDuration(recordSeconds)}</span>
                      <div className="rec-waves live-eq">
                        {liveEqBars.map((h, i) => (
                          <span
                            key={i}
                            className="rec-wave-bar"
                            style={{ height: `${h}%` }}
                          />
                        ))}
                      </div>
                    </div>

                    <button
                      type="submit"
                      className="send-circle-btn"
                      title="Отправить голосовое"
                    >
                      <ArrowUp size={16} strokeWidth={1.85} />
                    </button>
                  </>
                ) : (
                  <>
                    {/* Attachment picker */}
                    <div className="msg-type-picker" ref={attachMenuRef}>
                      <button
                        type="button"
                        className={`icon-btn ${showAttachMenu ? 'active' : ''}`}
                        style={{ width: 34, height: 34 }}
                        onClick={() => setShowAttachMenu((v) => !v)}
                        title="Прикрепить файл"
                      >
                        <Paperclip size={15} />
                      </button>

                      {showAttachMenu && (
                        <div className="msg-type-popup" style={{ minWidth: 248 }} role="menu">
                          <div className="msg-type-popup-title">
                            Прикрепить файл (лимит узла {nodeLimitMb} МБ)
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
                            <span className="msg-type-item-label">Выбрать файл с диска…</span>
                          </button>
                          <button
                            type="button"
                            className="msg-type-item"
                            onClick={() => {
                              setShowAttachMenu(false);
                              onPickFile(
                                {
                                  filename: 'rune-release-v2.bundle',
                                  sizeBytes: 84 * 1024 * 1024,
                                  sizeLabel: '84.0 МБ',
                                },
                                selectedMsgType,
                              );
                            }}
                          >
                            <span className="msg-type-item-icon">
                              <HardDriveUpload size={13.5} color="var(--priv-shadow)" />
                            </span>
                            <span className="msg-type-item-label">
                              Тест тяжёлого файла (84 МБ)
                            </span>
                          </button>
                        </div>
                      )}
                    </div>

                    {/* UNIFIED Privacy Switcher in Composer (Message Tier + 1-Click Chat Downgrade per comment #3!) */}
                    <div className="msg-type-picker" ref={pickerRef}>
                      <button
                        type="button"
                        className={`msg-type-trigger ${showTypeMenu ? 'open' : ''}`}
                        onClick={() => setShowTypeMenu((v) => !v)}
                        title={`Уровень приватности: ${PRIVACY_META[selectedMsgType].title}`}
                      >
                        <PrivacyIcon level={selectedMsgType} size={14} />
                      </button>

                      {showTypeMenu && (
                        <div className="msg-type-popup" style={{ minWidth: 274 }} role="menu">
                          <div className="msg-type-popup-title">Уровень сообщения</div>
                          {ALL_LEVELS.map((lvl) => {
                            const lockedTier = PRIVACY_RANK[lvl] < PRIVACY_RANK[chatFloor];
                            const selected = selectedMsgType === lvl;
                            const meta = PRIVACY_META[lvl];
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
                                title={
                                  lockedTier
                                    ? 'Недоступно: уровень приватности чата выше'
                                    : meta.shortDesc
                                }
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

                          {/* 1-click Chat Privacy Downgrade right here in the composer menu */}
                          {canShowChatDowngrade && (
                            <>
                              <div className="popup-divider" />
                              <div className="msg-type-popup-title">
                                Уровень чата · {PRIVACY_META[chatFloor].title}
                              </div>

                              {chatFloor === 'super_secret' ? (
                                <div className="popup-caption">
                                  Эфемерная сессия неизменяема и не переводится в другой уровень.
                                </div>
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
                                        Понизить чат до «{PRIVACY_META[lvl].title}»
                                      </span>
                                      <ArrowDownRight size={12.5} color="var(--gold-hover)" />
                                    </button>
                                  ))}
                                  <div className="popup-caption">
                                    Понижение срабатывает сразу. Старые сообщения сохраняют прежнюю защиту.
                                  </div>
                                </>
                              ) : (
                                <div className="popup-caption">
                                  Повысить существующий чат нельзя — откройте новый чат нужного уровня.
                                </div>
                              )}
                            </>
                          )}
                        </div>
                      )}
                    </div>

                    <input
                      className="composer-input"
                      value={draft}
                      disabled={superSecretBlockedOffline}
                      onChange={(e) => setDraft(e.target.value)}
                      placeholder={
                        superSecretBlockedOffline
                          ? 'Ожидание выхода собеседника в сеть…'
                          : mode === 'guild'
                            ? `Написать в #${channel.name}`
                            : mode === 'group' && groupChat
                              ? `Написать в «${groupChat.localAlias || groupChat.name}»`
                              : `Написать ${dmChat.peerName}`
                      }
                    />

                    {/* Self-Destruct TTL Picker */}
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
                        title="Таймер самоуничтожения сообщения"
                      >
                        <Clock size={14} />
                        {ttlSecs && <span>{activeTtlMeta.shortLabel}</span>}
                      </button>

                      {showTtlMenu && (
                        <div className="msg-type-popup align-right-popup" style={{ minWidth: 204 }} role="menu">
                          <div className="msg-type-popup-title">Самоуничтожение</div>
                          {TTL_OPTIONS.map((opt) => {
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

                    {/* Voice Message Recording Button */}
                    <button
                      type="button"
                      className="icon-btn"
                      style={{ width: 34, height: 34 }}
                      disabled={superSecretBlockedOffline}
                      onClick={handleStartRecording}
                      title="Записать голосовое сообщение"
                    >
                      <Mic size={15} />
                    </button>

                    <button
                      type="submit"
                      className="send-circle-btn"
                      disabled={!draft.trim() || superSecretBlockedOffline}
                      title="Отправить"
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
    </main>
  );
};
