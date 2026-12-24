import React, { useEffect, useRef, useState } from 'react';
import {
  ArrowDownRight,
  ArrowUp,
  Check,
  ChevronDown,
  CornerUpLeft,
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
  ShieldAlert,
  Trash2,
  X,
} from 'lucide-react';
import {
  canDowngradeChatLevel,
  ChatMessage,
  DirectChat,
  GuildChannel,
  PRIVACY_META,
  PRIVACY_RANK,
  PrivacyLevel,
  VoiceNote,
} from '../types/rune';
import { PrivacyIcon } from './PrivacyIcon';
import { AvatarMark, RuneBrandMark } from './RuneEmblem';

interface ChatHallProps {
  mode: 'guild' | 'dm';
  channel: GuildChannel;
  dmChat: DirectChat;
  messages: ChatMessage[];
  freshMessageId: string | null;
  secretUnlocked: boolean;
  antiSpyBlur: boolean;
  showMembers: boolean;
  selfRuneId?: string;
  nodeLimitMb: number;
  isPreviewMode: boolean;
  onUnlockSecretLayer: (password: string) => void;
  onLockSecretLayer: () => void;
  onToggleAntiSpyBlur: () => void;
  onForceEnableAntiSpyBlur: () => void;
  onBurnSuperSecret: (burnForBoth: boolean) => void;
  onProposeDmDowngrade: (dmId: string, newLevel: PrivacyLevel) => void;
  onAcceptPendingDmAction: (dmId: string) => void;
  onDeclinePendingDmAction: (dmId: string) => void;
  onSendMessage: (
    text: string,
    privacyLevel: PrivacyLevel,
    replyTo?: { senderName: string; excerpt: string },
  ) => void;
  onSendVoiceNote: (voiceNote: VoiceNote, privacyLevel: PrivacyLevel) => void;
  onPickFile: (
    fileInfo: { filename: string; sizeBytes: number; sizeLabel: string },
    privacyLevel: PrivacyLevel,
  ) => void;
  onEditMessage: (msgId: string, newBody: string) => void;
  onDeleteMessage: (msgId: string) => void;
  onToggleMembers: () => void;
}

function renderFormattedBody(text: string): React.ReactNode {
  const parts = text.split(/(`[^`]+`)/g);
  return parts.map((part, idx) => {
    if (part.startsWith('`') && part.endsWith('`') && part.length > 2) {
      return <code key={idx}>{part.slice(1, -1)}</code>;
    }
    return <React.Fragment key={idx}>{part}</React.Fragment>;
  });
}

function formatDuration(sec: number): string {
  const m = Math.floor(sec / 60);
  const s = sec % 60;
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

const ALL_LEVELS: PrivacyLevel[] = ['common', 'shadow', 'secret', 'super_secret'];

/** Interactive playable Voice Message card inside chat stream */
const VoiceNoteCard: React.FC<{ note: VoiceNote }> = ({ note }) => {
  const [playing, setPlaying] = useState(false);
  const [progress, setProgress] = useState(0);

  useEffect(() => {
    if (!playing) return;
    const totalMs = Math.max(note.durationSec, 2) * 1000;
    const stepMs = 80;
    const timer = window.setInterval(() => {
      setProgress((prev) => {
        const next = prev + stepMs / totalMs;
        if (next >= 1) {
          setPlaying(false);
          return 0;
        }
        return next;
      });
    }, stepMs);
    return () => window.clearInterval(timer);
  }, [playing, note.durationSec]);

  const elapsed = playing
    ? Math.min(note.durationSec, Math.floor(progress * note.durationSec))
    : note.durationSec;

  return (
    <div className="voice-note-card">
      <button
        type="button"
        className="voice-play-btn"
        onClick={() => setPlaying((p) => !p)}
        aria-label={playing ? 'Пауза' : 'Воспроизвести'}
      >
        {playing ? <Pause size={13} /> : <Play size={13} style={{ marginLeft: 1 }} />}
      </button>

      <div className="voice-waveform">
        {note.bars.map((heightPct, idx) => {
          const barRatio = idx / note.bars.length;
          const active = barRatio <= progress && (playing || progress > 0);
          return (
            <span
              key={idx}
              className={`voice-bar-stick ${active ? 'played' : ''}`}
              style={{ height: `${Math.max(20, heightPct)}%` }}
            />
          );
        })}
      </div>

      <span className="voice-note-time">{formatDuration(elapsed)}</span>
    </div>
  );
};

export const ChatHall: React.FC<ChatHallProps> = ({
  mode,
  channel,
  dmChat,
  messages,
  freshMessageId,
  secretUnlocked,
  antiSpyBlur,
  showMembers,
  selfRuneId,
  nodeLimitMb,
  isPreviewMode,
  onUnlockSecretLayer,
  onLockSecretLayer,
  onToggleAntiSpyBlur,
  onForceEnableAntiSpyBlur,
  onBurnSuperSecret,
  onProposeDmDowngrade,
  onAcceptPendingDmAction,
  onDeclinePendingDmAction,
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

  const [showTypeMenu, setShowTypeMenu] = useState(false);
  const [showPrivacyMenu, setShowPrivacyMenu] = useState(false);
  const [showBurnMenu, setShowBurnMenu] = useState(false);
  const [showAttachMenu, setShowAttachMenu] = useState(false);

  // Voice recording state
  const [isRecording, setIsRecording] = useState(false);
  const [recordSeconds, setRecordSeconds] = useState(0);
  const [recordedBars, setRecordedBars] = useState<number[]>([]);

  const pickerRef = useRef<HTMLDivElement | null>(null);
  const privacyMenuRef = useRef<HTMLDivElement | null>(null);
  const burnMenuRef = useRef<HTMLDivElement | null>(null);
  const attachMenuRef = useRef<HTMLDivElement | null>(null);
  const fileInputRef = useRef<HTMLInputElement | null>(null);

  const chatFloor: PrivacyLevel =
    mode === 'guild' ? (channel.privacyType ?? 'common') : dmChat.chatType;
  const [selectedMsgType, setSelectedMsgType] = useState<PrivacyLevel>(chatFloor);

  const scopeKey = mode === 'guild' ? `ch:${channel.id}` : `dm:${dmChat.id}`;

  useEffect(() => {
    setSelectedMsgType(chatFloor);
    setReplyTo(null);
    setEditingId(null);
    setShowTypeMenu(false);
    setShowPrivacyMenu(false);
    setShowBurnMenu(false);
    setShowAttachMenu(false);
    setIsRecording(false);
    setRecordSeconds(0);
  }, [chatFloor, scopeKey]);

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
    if (!showTypeMenu && !showPrivacyMenu && !showBurnMenu && !showAttachMenu) return;
    const handleOutside = (e: MouseEvent) => {
      const target = e.target as Node;
      if (pickerRef.current && !pickerRef.current.contains(target)) {
        setShowTypeMenu(false);
      }
      if (privacyMenuRef.current && !privacyMenuRef.current.contains(target)) {
        setShowPrivacyMenu(false);
      }
      if (burnMenuRef.current && !burnMenuRef.current.contains(target)) {
        setShowBurnMenu(false);
      }
      if (attachMenuRef.current && !attachMenuRef.current.contains(target)) {
        setShowAttachMenu(false);
      }
    };
    window.addEventListener('mousedown', handleOutside);
    return () => window.removeEventListener('mousedown', handleOutside);
  }, [showTypeMenu, showPrivacyMenu, showBurnMenu, showAttachMenu]);

  // Live timer & animated bars while recording voice message
  useEffect(() => {
    if (!isRecording) return;
    const timer = window.setInterval(() => {
      setRecordSeconds((s) => s + 1);
      setRecordedBars((prev) => {
        const nextBar = 24 + Math.floor(Math.random() * 72);
        return [...prev.slice(-23), nextBar];
      });
    }, 1000);
    return () => window.clearInterval(timer);
  }, [isRecording]);

  const scrollRef = useRef<HTMLDivElement | null>(null);
  useEffect(() => {
    if (scrollRef.current) {
      scrollRef.current.scrollTop = scrollRef.current.scrollHeight;
    }
  }, [messages.length, scopeKey]);

  const superSecretBlockedOffline =
    mode === 'dm' && selectedMsgType === 'super_secret' && dmChat.peerStatus === 'offline';

  const handleStartRecording = () => {
    if (superSecretBlockedOffline) return;
    setIsRecording(true);
    setRecordSeconds(1);
    setRecordedBars([34, 62, 48, 76, 54, 40, 68, 82]);
  };

  const handleCancelRecording = () => {
    setIsRecording(false);
    setRecordSeconds(0);
    setRecordedBars([]);
  };

  const handleFinishRecording = () => {
    const duration = Math.max(1, recordSeconds);
    const bars =
      recordedBars.length >= 16
        ? recordedBars.slice(0, 20)
        : Array.from({ length: 20 }, (_, i) => recordedBars[i % recordedBars.length] ?? 45);
    onSendVoiceNote(
      {
        id: `vn-${Date.now()}`,
        durationSec: duration,
        bars,
      },
      selectedMsgType,
    );
    setIsRecording(false);
    setRecordSeconds(0);
    setRecordedBars([]);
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
    onSendMessage(trimmed, selectedMsgType, replyTo ?? undefined);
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

  const isSecretLocked = mode === 'dm' && dmChat.chatType === 'secret' && !secretUnlocked;
  const isBlurredRoom =
    (chatFloor === 'secret' || chatFloor === 'super_secret') && antiSpyBlur;

  const activeColor = PRIVACY_META[chatFloor].colorVar;
  const downgradeTargets = ALL_LEVELS.filter((lvl) =>
    canDowngradeChatLevel(dmChat.chatType, lvl),
  );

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

      {/* Clean Top Bar */}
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
          ) : (
            <>
              <h1 className="chat-topbar-title">{dmChat.peerName}</h1>
              <span className="chat-topbar-sep" />

              {/* Unified DM Privacy Badge + Downgrade-Only Popover */}
              <div className="topbar-popover-anchor" ref={privacyMenuRef}>
                <button
                  type="button"
                  className={`dm-privacy-pill ${showPrivacyMenu ? 'open' : ''}`}
                  style={{ borderColor: `color-mix(in srgb, ${activeColor} 45%, transparent)` }}
                  onClick={() => setShowPrivacyMenu((v) => !v)}
                  title="Уровень приватности чата (можно понизить, но нельзя повысить)"
                >
                  <PrivacyIcon level={dmChat.chatType} size={12.5} />
                  <span>{PRIVACY_META[dmChat.chatType].shortTitle}</span>
                  <ChevronDown size={11.5} color="var(--text-muted)" />
                </button>

                {showPrivacyMenu && (
                  <div className="topbar-popover" role="menu">
                    <div className="topbar-popover-head">
                      <span>Приватность чата</span>
                      <span style={{ color: activeColor, fontWeight: 500 }}>
                        {PRIVACY_META[dmChat.chatType].shortTitle}
                      </span>
                    </div>

                    <p className="topbar-popover-desc">
                      Уровень единый для обоих собеседников.{' '}
                      {dmChat.chatType === 'super_secret'
                        ? 'Эфемерная сессия неизменяема и не может быть переведена в другой тип.'
                        : 'Понизить уровень можно по взаимному согласию. Повысить существующий чат нельзя — откройте новый.'}
                    </p>

                    {dmChat.chatType !== 'super_secret' && (
                      <div className="topbar-popover-list">
                        {ALL_LEVELS.filter((lvl) => lvl !== 'super_secret').map((lvl) => {
                          const isCurrent = lvl === dmChat.chatType;
                          const canLower = canDowngradeChatLevel(dmChat.chatType, lvl);
                          const isHigher = PRIVACY_RANK[lvl] > PRIVACY_RANK[dmChat.chatType];
                          const meta = PRIVACY_META[lvl];

                          return (
                            <button
                              key={lvl}
                              type="button"
                              disabled={!canLower}
                              className={`msg-type-item ${isCurrent ? 'selected' : ''} ${!canLower && !isCurrent ? 'locked' : ''}`}
                              onClick={() => {
                                if (!canLower) return;
                                onProposeDmDowngrade(dmChat.id, lvl);
                                setShowPrivacyMenu(false);
                              }}
                            >
                              <span className="msg-type-item-icon">
                                <PrivacyIcon level={lvl} size={13} />
                              </span>
                              <span className="msg-type-item-label">
                                {canLower ? `Понизить до ${meta.shortTitle}` : meta.title}
                              </span>
                              {isCurrent ? (
                                <Check size={12} color="var(--gold-hover)" />
                              ) : canLower ? (
                                <ArrowDownRight size={12.5} color="var(--gold-hover)" />
                              ) : isHigher ? (
                                <Lock size={11} color="var(--text-faint)" />
                              ) : null}
                            </button>
                          );
                        })}
                      </div>
                    )}

                    {downgradeTargets.length === 0 && dmChat.chatType === 'common' && (
                      <div className="topbar-popover-note">
                        Это минимальный уровень. Для Shadow или Secret создайте отдельный чат.
                      </div>
                    )}
                  </div>
                )}
              </div>
            </>
          )}
        </div>

        <div className="chat-topbar-right">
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

          {mode === 'dm' && dmChat.chatType === 'secret' && secretUnlocked && (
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
                    <span>Сжечь Super Secret</span>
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
                      <span>Сжечь у обоих (BurnForBoth)</span>
                    </button>
                  </div>
                </div>
              )}
            </div>
          )}

          {mode === 'guild' && (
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

      {/* Mutual Consent Banner for DM Invite or Chat Privacy Downgrade */}
      {mode === 'dm' && dmChat.pendingAction && !isSecretLocked && (
        <div className="consent-banner">
          <div className="consent-banner-inner">
            <div className="consent-banner-text">
              <PrivacyIcon
                level={
                  dmChat.pendingAction.kind === 'downgrade'
                    ? dmChat.pendingAction.toLevel
                    : dmChat.pendingAction.chatLevel
                }
                size={14}
              />
              {dmChat.pendingAction.kind === 'downgrade' ? (
                <span>
                  {dmChat.pendingAction.initiator === 'self' ? (
                    <>
                      Запрос на понижение чата:{' '}
                      <strong>{PRIVACY_META[dmChat.pendingAction.fromLevel].shortTitle}</strong> →{' '}
                      <strong>{PRIVACY_META[dmChat.pendingAction.toLevel].shortTitle}</strong>.
                      Ожидание подписи {dmChat.peerName}…
                    </>
                  ) : (
                    <>
                      <strong>{dmChat.peerName}</strong> предлагает понизить приватность чата:{' '}
                      <strong>{PRIVACY_META[dmChat.pendingAction.fromLevel].shortTitle}</strong> →{' '}
                      <strong>{PRIVACY_META[dmChat.pendingAction.toLevel].shortTitle}</strong>.
                      Старые сообщения сохранят текущий уровень.
                    </>
                  )}
                </span>
              ) : (
                <span>
                  {dmChat.pendingAction.initiator === 'self' ? (
                    <>
                      Приглашение в чат уровня{' '}
                      <strong>{PRIVACY_META[dmChat.pendingAction.chatLevel].shortTitle}</strong>{' '}
                      отправлено {dmChat.peerName}.
                    </>
                  ) : (
                    <>
                      <strong>{dmChat.peerName}</strong> приглашает открыть чат уровня{' '}
                      <strong>{PRIVACY_META[dmChat.pendingAction.chatLevel].shortTitle}</strong>.
                    </>
                  )}
                </span>
              )}
            </div>

            <div className="consent-banner-actions">
              {(dmChat.pendingAction.initiator === 'peer' || isPreviewMode) && (
                <button
                  type="button"
                  className="btn-primary"
                  style={{ height: 28, padding: '0 12px', fontSize: 12 }}
                  onClick={() => onAcceptPendingDmAction(dmChat.id)}
                >
                  <Check size={12.5} />
                  <span>
                    {dmChat.pendingAction.initiator === 'peer'
                      ? 'Принять'
                      : 'Симулировать согласие'}
                  </span>
                </button>
              )}
              <button
                type="button"
                className="btn-ghost"
                style={{ height: 28, padding: '0 10px', fontSize: 12 }}
                onClick={() => onDeclinePendingDmAction(dmChat.id)}
              >
                Отмена
              </button>
            </div>
          </div>
        </div>
      )}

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
            <p>Введите локальный пароль Secret-слоя устройства, чтобы расшифровать переписку.</p>
            <input
              type="password"
              className="field-input"
              value={secretPassword}
              onChange={(e) => setSecretPassword(e.target.value)}
              placeholder="Пароль Secret-слоя"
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
                const isOwn = msg.senderId === 'me';
                const isEditing = editingId === msg.id;
                const isFresh = msg.id === freshMessageId;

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
                        {msg.edited && <span className="msg-time">изменено</span>}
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
                                ? ' · P2P (0 байт на ноде)'
                                : msg.attachment.storageNode
                                  ? ` · ${msg.attachment.storageNode}`
                                  : ''}
                            </div>
                          </div>
                        </div>
                      )}
                    </div>

                    {/* Clean v0-style 3-icon Hover Toolbar: Reply, Edit (Pencil), Delete */}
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

          {/* Composer with ALWAYS-AVAILABLE Privacy Popup (locked lower tiers) + Real File Picker + Voice Recording */}
          <form className="composer-wrap" onSubmit={handleSubmit}>
            <div className="composer-inner">
              {superSecretBlockedOffline && (
                <div className="composer-warn-strip">
                  <ShieldAlert size={13.5} color="var(--priv-super)" />
                  <span>
                    {dmChat.peerName} не в сети — сообщения Super Secret передаются только напрямую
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
                      <div className="rec-waves">
                        {Array.from({ length: 22 }).map((_, i) => {
                          const h = recordedBars[i % recordedBars.length] ?? 30 + ((i * 19) % 55);
                          return (
                            <span
                              key={i}
                              className="rec-wave-bar"
                              style={{ height: `${h}%` }}
                            />
                          );
                        })}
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
                    {/* Attachment picker popover (real file + heavy >25MB demo) */}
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
                            Прикрепить файл (лимит ноды {nodeLimitMb} МБ)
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
                                  filename: 'rune-release-v1.bundle',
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

                    {/* Message-Type Picker: ALWAYS opens popup & lists all 4 tiers (lower ones locked!) */}
                    <div className="msg-type-picker" ref={pickerRef}>
                      <button
                        type="button"
                        className={`msg-type-trigger ${showTypeMenu ? 'open' : ''}`}
                        onClick={() => setShowTypeMenu((v) => !v)}
                        title={`Тип сообщения: ${PRIVACY_META[selectedMsgType].title}`}
                      >
                        <PrivacyIcon level={selectedMsgType} size={14} />
                      </button>

                      {showTypeMenu && (
                        <div className="msg-type-popup" role="menu">
                          <div className="msg-type-popup-title">Тип сообщения</div>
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
                            : `Написать ${dmChat.peerName}`
                      }
                    />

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
