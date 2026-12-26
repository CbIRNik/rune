import React, { useEffect, useMemo, useRef, useState } from 'react';
import {
  AlertTriangle,
  HeadphoneOff,
  Headphones,
  LayoutGrid,
  Maximize2,
  MessageSquare,
  Mic,
  MicOff,
  Minimize2,
  MonitorUp,
  PhoneOff,
  Radio,
  Shield,
  SlidersHorizontal,
  Square,
  UserPlus,
  Video,
  VideoOff,
  Volume2,
} from 'lucide-react';
import { useI18n } from '../i18n';
import { RemotePeerMedia } from '../media/voiceRtc';
import { Contact } from '../types/rune';
import { AvatarMark } from './RuneEmblem';

export interface VoiceStageParticipant {
  id: string;
  displayName: string;
  crystalSeed: string;
  avatarUrl?: string;
  isSelf: boolean;
  muted: boolean;
  deafened: boolean;
  screenSharing: boolean;
  cameraOn: boolean;
  speaking: boolean;
  connectionState?: RTCPeerConnectionState;
}

export interface OutgoingCallInfo {
  roomKey: string;
  wireRoomId: string;
  targetIds: string[];
  targetName: string;
  targetAvatarUrl?: string;
  targetCrystalSeed: string;
  isGroup: boolean;
  startedAt: number;
}

interface StageFeed {
  key: string;
  kind: 'screen' | 'camera';
  isSelf: boolean;
  peerId: string;
  label: string;
  shortLabel: string;
  stream: MediaStream;
  mirror?: boolean;
}

interface VoiceRoomStageProps {
  roomLabel: string;
  isGuildVoiceChannel: boolean;
  outgoingCall: OutgoingCallInfo | null;
  participants: VoiceStageParticipant[];
  remoteMedia: Record<string, RemotePeerMedia>;
  localScreenStream: MediaStream | null;
  localCameraStream: MediaStream | null;
  micMuted: boolean;
  deafened: boolean;
  micAvailable: boolean;
  micError: string | null;
  screenSharing: boolean;
  cameraEnabled: boolean;
  peerVolumes: Record<string, number>;
  invitableContacts: Contact[];
  onShowChat: () => void;
  onToggleMic: () => void;
  onRetryMic: () => void;
  onToggleDeafen: () => void;
  onToggleCamera: () => void;
  onOpenScreenShare: () => void;
  onStopScreenShare: () => void;
  onUnlockAudio: () => void;
  onLeaveVoice: () => void;
  onCancelOutgoingCall: () => void;
  onSetPeerVolume: (peerId: string, volume: number) => void;
  onInviteToCall: (contact: Contact) => void;
}

const LiveVideoElement: React.FC<{
  stream: MediaStream;
  className?: string;
  muted?: boolean;
  mirror?: boolean;
  videoRefOut?: React.MutableRefObject<HTMLVideoElement | null>;
}> = ({ stream, className, muted = true, mirror = false, videoRefOut }) => {
  const internalRef = useRef<HTMLVideoElement | null>(null);

  useEffect(() => {
    const el = internalRef.current;
    if (videoRefOut) videoRefOut.current = el;
    if (!el) return;
    el.srcObject = stream;
    void el.play().catch(() => {});
    return () => {
      if (el.srcObject === stream) el.srcObject = null;
      if (videoRefOut && videoRefOut.current === el) videoRefOut.current = null;
    };
  }, [stream, videoRefOut]);

  return (
    <video
      ref={internalRef}
      className={className}
      style={mirror ? { transform: 'scaleX(-1)' } : undefined}
      autoPlay
      playsInline
      muted={muted}
    />
  );
};

function formatRingElapsed(startedAt: number, nowMs: number): string {
  const sec = Math.max(0, Math.floor((nowMs - startedAt) / 1000));
  const m = Math.floor(sec / 60);
  const s = sec % 60;
  return `${m}:${String(s).padStart(2, '0')}`;
}

export const VoiceRoomStage: React.FC<VoiceRoomStageProps> = ({
  roomLabel,
  isGuildVoiceChannel,
  outgoingCall,
  participants,
  remoteMedia,
  localScreenStream,
  localCameraStream,
  micMuted,
  deafened,
  micAvailable,
  micError,
  screenSharing,
  cameraEnabled,
  peerVolumes,
  invitableContacts,
  onShowChat,
  onToggleMic,
  onRetryMic,
  onToggleDeafen,
  onToggleCamera,
  onOpenScreenShare,
  onStopScreenShare,
  onUnlockAudio,
  onLeaveVoice,
  onCancelOutgoingCall,
  onSetPeerVolume,
  onInviteToCall,
}) => {
  const { locale } = useI18n();
  const [showInvitePopover, setShowInvitePopover] = useState(false);
  const [volumeOpenId, setVolumeOpenId] = useState<string | null>(null);
  const [focusedFeedKey, setFocusedFeedKey] = useState<string | null>(null);
  const [isStageFullscreen, setIsStageFullscreen] = useState(false);
  const [ringNow, setRingNow] = useState(() => Date.now());
  const stageRootRef = useRef<HTMLElement | null>(null);
  const focusedVideoRef = useRef<HTMLVideoElement | null>(null);
  const inviteMenuRef = useRef<HTMLDivElement | null>(null);

  useEffect(() => {
    if (!outgoingCall) return;
    setRingNow(Date.now());
    const timer = window.setInterval(() => setRingNow(Date.now()), 500);
    return () => window.clearInterval(timer);
  }, [outgoingCall]);

  useEffect(() => {
    if (!showInvitePopover) return;
    const onDown = (e: MouseEvent) => {
      if (inviteMenuRef.current && !inviteMenuRef.current.contains(e.target as Node)) {
        setShowInvitePopover(false);
      }
    };
    window.addEventListener('mousedown', onDown);
    return () => window.removeEventListener('mousedown', onDown);
  }, [showInvitePopover]);

  const peerNameMap = useMemo(
    () => new Map(participants.map((p) => [p.id, p.displayName])),
    [participants],
  );
  const selfParticipant = participants.find((p) => p.isSelf);

  // Build unified list of ALL live video feeds in the room (screens + cameras, local + remote)
  const allFeeds = useMemo<StageFeed[]>(() => {
    const list: StageFeed[] = [];

    for (const rm of Object.values(remoteMedia)) {
      const name = peerNameMap.get(rm.peerId) ?? `${rm.peerId.slice(0, 8)}…`;
      if (rm.screenStream) {
        list.push({
          key: `remote:${rm.peerId}:screen`,
          kind: 'screen',
          isSelf: false,
          peerId: rm.peerId,
          label: `${name} · ${locale === 'en' ? 'Screen' : 'Экран'}`,
          shortLabel: `${name} (${locale === 'en' ? 'Screen' : 'Экран'})`,
          stream: rm.screenStream,
        });
      }
      if (rm.cameraStream) {
        list.push({
          key: `remote:${rm.peerId}:camera`,
          kind: 'camera',
          isSelf: false,
          peerId: rm.peerId,
          label: `${name} · ${locale === 'en' ? 'Camera' : 'Камера'}`,
          shortLabel: `${name} (${locale === 'en' ? 'Cam' : 'Камера'})`,
          stream: rm.cameraStream,
        });
      }
    }

    if (localScreenStream) {
      list.push({
        key: 'local:screen',
        kind: 'screen',
        isSelf: true,
        peerId: selfParticipant?.id ?? 'self',
        label: locale === 'en' ? 'Your Screen · LIVE' : 'Ваш экран · LIVE',
        shortLabel: locale === 'en' ? 'Your Screen' : 'Ваш экран',
        stream: localScreenStream,
      });
    }

    if (localCameraStream) {
      list.push({
        key: 'local:camera',
        kind: 'camera',
        isSelf: true,
        peerId: selfParticipant?.id ?? 'self',
        label: locale === 'en' ? 'Your Camera' : 'Ваша камера',
        shortLabel: locale === 'en' ? 'Your Cam' : 'Ваша камера',
        stream: localCameraStream,
        mirror: true,
      });
    }

    return list;
  }, [localCameraStream, localScreenStream, locale, peerNameMap, remoteMedia, selfParticipant?.id]);

  // If the currently focused stream stopped, return cleanly to Room Grid
  useEffect(() => {
    if (focusedFeedKey && !allFeeds.some((f) => f.key === focusedFeedKey)) {
      setFocusedFeedKey(null);
    }
  }, [allFeeds, focusedFeedKey]);

  const focusedFeed = focusedFeedKey
    ? (allFeeds.find((f) => f.key === focusedFeedKey) ?? null)
    : null;
  const screenFeeds = allFeeds.filter((f) => f.kind === 'screen');
  const hasAnyVideo = allFeeds.length > 0;

  // Sync native OS/WebKit fullscreen changes & allow Escape to exit stage fullscreen
  useEffect(() => {
    const syncFs = () => {
      const doc = document as Document & { webkitFullscreenElement?: Element | null };
      const nativeActive = Boolean(doc.fullscreenElement || doc.webkitFullscreenElement);
      if (!nativeActive) {
        setIsStageFullscreen(false);
      }
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape' && isStageFullscreen) {
        setIsStageFullscreen(false);
      }
    };
    document.addEventListener('fullscreenchange', syncFs);
    document.addEventListener('webkitfullscreenchange', syncFs as EventListener);
    window.addEventListener('keydown', onKey);
    return () => {
      document.removeEventListener('fullscreenchange', syncFs);
      document.removeEventListener('webkitfullscreenchange', syncFs as EventListener);
      window.removeEventListener('keydown', onKey);
    };
  }, [isStageFullscreen]);

  const requestElementFullscreen = (
    el: (HTMLElement & { webkitRequestFullscreen?: () => Promise<void> | void }) | null,
  ): Promise<boolean> => {
    if (!el) return Promise.resolve(false);
    try {
      if (typeof el.requestFullscreen === 'function') {
        const res = el.requestFullscreen();
        if (res && typeof res.then === 'function') {
          return res.then(() => true).catch(() => false);
        }
        return Promise.resolve(true);
      }
      if (typeof el.webkitRequestFullscreen === 'function') {
        const res = el.webkitRequestFullscreen();
        if (res && typeof (res as Promise<void>).then === 'function') {
          return (res as Promise<void>).then(() => true).catch(() => false);
        }
        return Promise.resolve(true);
      }
    } catch {
      return Promise.resolve(false);
    }
    return Promise.resolve(false);
  };

  const toggleFullscreenStage = () => {
    const doc = document as Document & {
      webkitFullscreenElement?: Element | null;
      webkitExitFullscreen?: () => Promise<void> | void;
    };
    const nativeEl = doc.fullscreenElement || doc.webkitFullscreenElement;
    if (nativeEl) {
      if (typeof doc.exitFullscreen === 'function') {
        void doc.exitFullscreen().catch(() => {});
      } else if (typeof doc.webkitExitFullscreen === 'function') {
        void doc.webkitExitFullscreen();
      }
      setIsStageFullscreen(false);
      return;
    }
    if (isStageFullscreen) {
      setIsStageFullscreen(false);
      return;
    }
    // Always engage full-window stage mode immediately, AND also attempt native OS fullscreen
    setIsStageFullscreen(true);
    void requestElementFullscreen(
      stageRootRef.current as
        | (HTMLElement & { webkitRequestFullscreen?: () => Promise<void> | void })
        | null,
    );
  };

  const toggleFocusView = () => {
    if (focusedFeed) {
      setFocusedFeedKey(null);
    } else if (allFeeds.length > 0) {
      setFocusedFeedKey(allFeeds[0].key);
    }
  };

  const getParticipantCameraFeed = (p: VoiceStageParticipant): StageFeed | null => {
    const key = p.isSelf ? 'local:camera' : `remote:${p.id}:camera`;
    return allFeeds.find((f) => f.key === key) ?? null;
  };

  const getParticipantScreenFeed = (p: VoiceStageParticipant): StageFeed | null => {
    const key = p.isSelf ? 'local:screen' : `remote:${p.id}:screen`;
    return allFeeds.find((f) => f.key === key) ?? null;
  };

  const renderConnectionBadge = (p: VoiceStageParticipant) => {
    if (p.isSelf) return null;
    const st = p.connectionState;
    if (!st || st === 'new' || st === 'connecting') {
      return (
        <span className="voice-tile-badge" title="WebRTC ICE">
          {locale === 'en' ? 'Connecting…' : 'Подключение…'}
        </span>
      );
    }
    if (st === 'failed' || st === 'disconnected') {
      return (
        <span className="voice-tile-badge danger" title={`WebRTC: ${st}`}>
          {locale === 'en' ? 'Reconnecting…' : 'Переподключение…'}
        </span>
      );
    }
    return null;
  };

  return (
    <section
      ref={stageRootRef}
      className={`voice-full-room ${isStageFullscreen ? 'stage-fullscreen' : ''}`}
      onClick={() => onUnlockAudio()}
    >
      {/* Top Bar */}
      <header className="voice-full-topbar">
        <div className="voice-full-topbar-left">
          <Volume2 size={16} color="var(--text-secondary)" />
          <span className="voice-full-room-title">
            {outgoingCall ? outgoingCall.targetName : roomLabel}
          </span>
          <span className="stream-e2ee-chip" title="WebRTC DTLS-SRTP E2EE">
            <Shield size={10.5} />
            <span>P2P E2EE</span>
          </span>
          {!outgoingCall && (
            <span className="voice-room-stage-count">
              {participants.length}{' '}
              {locale === 'en'
                ? 'in room'
                : participants.length === 1
                  ? 'участник'
                  : 'участников'}
            </span>
          )}
          {!outgoingCall && !micAvailable && (
            <button
              type="button"
              className="voice-mic-warn-pill"
              onClick={(e) => {
                e.stopPropagation();
                onRetryMic();
              }}
              title={
                micError ||
                (locale === 'en'
                  ? 'Microphone unavailable — click to retry permission'
                  : 'Микрофон недоступен — нажмите, чтобы повторить запрос')
              }
            >
              <AlertTriangle size={11.5} />
              <span>{locale === 'en' ? 'No mic · Retry' : 'Нет микрофона · Повторить'}</span>
            </button>
          )}
        </div>

        <div className="voice-full-topbar-right">
          {!outgoingCall && hasAnyVideo && (
            <button
              type="button"
              className={`voice-chat-toggle-btn ${focusedFeed ? 'active-gold' : ''}`}
              onClick={toggleFocusView}
              title={
                focusedFeed
                  ? locale === 'en'
                    ? 'Collapse to room grid'
                    : 'Свернуть в сетку комнаты'
                  : locale === 'en'
                    ? 'Focus video'
                    : 'Развернуть видео'
              }
            >
              {focusedFeed ? <LayoutGrid size={14} /> : <Maximize2 size={14} />}
              <span>
                {focusedFeed
                  ? locale === 'en'
                    ? 'Room grid'
                    : 'Сетка комнаты'
                  : locale === 'en'
                    ? 'Focus video'
                    : 'Развернуть'}
              </span>
            </button>
          )}
        </div>
      </header>

      {/* Main Center Stage */}
      <div className="voice-full-canvas">
        {outgoingCall ? (
          <div className="voice-ringing-stage">
            <div className="voice-ringing-avatar-wrap">
              <span className="voice-ringing-pulse" aria-hidden="true" />
              <span className="voice-ringing-pulse delay" aria-hidden="true" />
              <AvatarMark
                name={outgoingCall.targetName}
                crystalSeed={outgoingCall.targetCrystalSeed}
                avatarUrl={outgoingCall.targetAvatarUrl}
                size={88}
                ringColor="var(--gold-hover)"
              />
            </div>
            <h2 className="voice-ringing-name">{outgoingCall.targetName}</h2>
            <div className="voice-ringing-sub">
              <span>
                {outgoingCall.isGroup
                  ? locale === 'en'
                    ? 'Calling group members…'
                    : 'Вызов участников группы…'
                  : locale === 'en'
                    ? 'Calling…'
                    : 'Идёт вызов…'}
              </span>
              <span className="voice-ringing-clock">
                {formatRingElapsed(outgoingCall.startedAt, ringNow)}
              </span>
            </div>
            <div className="voice-ringing-hint">
              {locale === 'en'
                ? 'Waiting for answer before opening the voice room'
                : 'Ожидание ответа собеседника…'}
            </div>
          </div>
        ) : focusedFeed ? (
          /* ==================== FOCUS STAGE VIEW ==================== */
          <>
            <div className="voice-focus-shell">
              <div className="voice-focus-head">
                <div className="voice-feed-switcher">
                  {allFeeds.map((feed) => {
                    const isSelected = feed.key === focusedFeed.key;
                    return (
                      <button
                        key={feed.key}
                        type="button"
                        className={`voice-feed-pill ${isSelected ? 'active' : ''}`}
                        onClick={() => setFocusedFeedKey(feed.key)}
                      >
                        {feed.kind === 'screen' ? (
                          <MonitorUp size={12} />
                        ) : (
                          <Video size={12} />
                        )}
                        <span>{feed.shortLabel}</span>
                      </button>
                    );
                  })}
                </div>

                <div className="voice-focus-actions">
                  {focusedFeed.key === 'local:screen' && (
                    <>
                      <button
                        type="button"
                        className="voice-focus-action-btn"
                        onClick={onOpenScreenShare}
                        title={locale === 'en' ? 'Stream quality' : 'Настройки стрима'}
                      >
                        <SlidersHorizontal size={13} />
                      </button>
                      <button
                        type="button"
                        className="voice-focus-action-btn danger"
                        onClick={onStopScreenShare}
                        title={locale === 'en' ? 'Stop screen share' : 'Остановить стрим'}
                      >
                        <Square size={11.5} />
                        <span>{locale === 'en' ? 'Stop' : 'Стоп'}</span>
                      </button>
                    </>
                  )}
                  <button
                    type="button"
                    className="voice-focus-action-btn"
                    onClick={() => setFocusedFeedKey(null)}
                    title={locale === 'en' ? 'Collapse to room grid' : 'Свернуть в комнату'}
                  >
                    <Minimize2 size={13} />
                    <span>{locale === 'en' ? 'Collapse' : 'Свернуть'}</span>
                  </button>
                  <button
                    type="button"
                    className="voice-focus-action-btn"
                    onClick={() => {
                      void requestElementFullscreen(
                        focusedVideoRef.current as
                          | (HTMLElement & { webkitRequestFullscreen?: () => Promise<void> | void })
                          | null,
                      ).then((ok) => {
                        if (!ok) setIsStageFullscreen((v) => !v);
                      });
                    }}
                    title={locale === 'en' ? 'Fullscreen video' : 'На весь экран'}
                  >
                    <Maximize2 size={13} />
                  </button>
                </div>
              </div>

              <div className="voice-focus-video-wrap">
                <LiveVideoElement
                  key={focusedFeed.key}
                  stream={focusedFeed.stream}
                  className="voice-focus-video-el"
                  mirror={focusedFeed.mirror}
                  videoRefOut={focusedVideoRef}
                />
              </div>
            </div>

            {/* Compact strip of participants & additional screens below the focused video */}
            <div className="voice-full-cards-grid compact-strip">
              {participants.map((p) => {
                const camFeed = getParticipantCameraFeed(p);
                const scrFeed = getParticipantScreenFeed(p);
                const isFocusedCam = camFeed && focusedFeed.key === camFeed.key;
                const vol = peerVolumes[p.id] ?? 100;
                const isVolOpen = !p.isSelf && volumeOpenId === p.id;
                return (
                  <div
                    key={p.id}
                    className={`voice-full-card compact ${p.speaking && !p.muted ? 'speaking' : ''} ${
                      camFeed ? 'has-video' : ''
                    } ${isFocusedCam ? 'focused-tile' : ''}`}
                    onClick={() => {
                      if (camFeed) {
                        setFocusedFeedKey(camFeed.key);
                      } else if (scrFeed) {
                        setFocusedFeedKey(scrFeed.key);
                      } else if (!p.isSelf) {
                        setVolumeOpenId((curr) => (curr === p.id ? null : p.id));
                      }
                    }}
                  >
                    {camFeed ? (
                      <LiveVideoElement
                        stream={camFeed.stream}
                        className="voice-card-bg-video"
                        mirror={camFeed.mirror}
                      />
                    ) : (
                      <div
                        className={`voice-full-card-avatar ${
                          p.speaking && !p.muted ? 'speaking' : ''
                        }`}
                      >
                        <AvatarMark
                          name={p.displayName}
                          crystalSeed={p.crystalSeed}
                          avatarUrl={p.avatarUrl}
                          size={44}
                          ringColor={p.speaking && !p.muted ? 'var(--gold-hover)' : undefined}
                        />
                      </div>
                    )}

                    <div className="voice-full-card-footer">
                      <span className="voice-full-name-pill">
                        <span>{p.displayName}</span>
                        {p.isSelf && (
                          <span className="voice-tile-self">
                            {locale === 'en' ? 'You' : 'Вы'}
                          </span>
                        )}
                      </span>
                      <span className="voice-full-status-pills">
                        {scrFeed && (
                          <button
                            type="button"
                            className={`voice-tile-badge gold clickable ${
                              focusedFeed.key === scrFeed.key ? 'active' : ''
                            }`}
                            onClick={(e) => {
                              e.stopPropagation();
                              setFocusedFeedKey(scrFeed.key);
                            }}
                            title={locale === 'en' ? 'Switch to screen' : 'Переключить на экран'}
                          >
                            <MonitorUp size={10.5} />
                          </button>
                        )}
                        {!p.isSelf && (
                          <button
                            type="button"
                            className="voice-status-icon-pill"
                            onClick={(e) => {
                              e.stopPropagation();
                              setVolumeOpenId((curr) => (curr === p.id ? null : p.id));
                            }}
                            title={locale === 'en' ? 'Volume' : 'Громкость'}
                          >
                            <Volume2 size={11.5} />
                          </button>
                        )}
                        {p.deafened ? (
                          <span className="voice-status-icon-pill danger">
                            <HeadphoneOff size={12} />
                          </span>
                        ) : p.muted ? (
                          <span className="voice-status-icon-pill muted">
                            <MicOff size={12} />
                          </span>
                        ) : (
                          <span className="voice-status-icon-pill live">
                            <Radio size={11} />
                          </span>
                        )}
                      </span>
                    </div>

                    {isVolOpen && (
                      <div
                        className="voice-full-volume-popover"
                        onClick={(e) => e.stopPropagation()}
                      >
                        <span>{vol}%</span>
                        <input
                          type="range"
                          min={0}
                          max={200}
                          step={5}
                          value={vol}
                          onChange={(e) => onSetPeerVolume(p.id, Number(e.target.value))}
                          className="rune-slider"
                        />
                      </div>
                    )}
                  </div>
                );
              })}
            </div>
          </>
        ) : (
          /* ==================== ROOM GRID VIEW (default, nothing pinned!) ==================== */
          <div
            className={`voice-full-cards-grid ${
              participants.length === 1 && screenFeeds.length === 0 && !isGuildVoiceChannel
                ? 'single-card'
                : ''
            }`}
          >
            {/* Active Screen Shares appear as collapsible/expandable cards right in the room grid */}
            {screenFeeds.map((feed) => (
              <div
                key={feed.key}
                className="voice-full-card has-video screen-grid-card"
                onClick={() => setFocusedFeedKey(feed.key)}
                title={locale === 'en' ? 'Click to focus screen' : 'Нажмите, чтобы развернуть экран'}
              >
                <LiveVideoElement
                  stream={feed.stream}
                  className="voice-card-bg-video contain"
                />
                <div className="voice-card-top-overlay">
                  <span className="stream-live-pill">
                    <span className="stream-live-dot" />
                    <span>{feed.label}</span>
                  </span>
                  <div style={{ display: 'flex', gap: 6 }}>
                    {feed.key === 'local:screen' && (
                      <button
                        type="button"
                        className="voice-focus-action-btn danger"
                        onClick={(e) => {
                          e.stopPropagation();
                          onStopScreenShare();
                        }}
                        title={locale === 'en' ? 'Stop screen share' : 'Остановить стрим'}
                      >
                        <Square size={11} />
                      </button>
                    )}
                    <button
                      type="button"
                      className="voice-focus-action-btn"
                      onClick={(e) => {
                        e.stopPropagation();
                        setFocusedFeedKey(feed.key);
                      }}
                      title={locale === 'en' ? 'Focus' : 'Развернуть'}
                    >
                      <Maximize2 size={12.5} />
                    </button>
                  </div>
                </div>
                <div className="voice-full-card-footer">
                  <span className="voice-full-name-pill">
                    <MonitorUp size={12} color="var(--gold-hover)" />
                    <span>{feed.shortLabel}</span>
                  </span>
                  <span className="voice-tile-badge gold">
                    {locale === 'en' ? 'Click to expand' : 'Развернуть'}
                  </span>
                </div>
              </div>
            ))}

            {/* Participant Cards (show live camera video when camera is ON!) */}
            {participants.map((p) => {
              const camFeed = getParticipantCameraFeed(p);
              const vol = peerVolumes[p.id] ?? 100;
              const isVolOpen = !p.isSelf && volumeOpenId === p.id;
              return (
                <div
                  key={p.id}
                  className={`voice-full-card ${p.speaking && !p.muted ? 'speaking' : ''} ${
                    camFeed ? 'has-video' : ''
                  }`}
                  onClick={() => {
                    if (camFeed) {
                      setFocusedFeedKey(camFeed.key);
                    } else if (!p.isSelf) {
                      setVolumeOpenId((curr) => (curr === p.id ? null : p.id));
                    }
                  }}
                >
                  {camFeed ? (
                    <>
                      <LiveVideoElement
                        stream={camFeed.stream}
                        className="voice-card-bg-video"
                        mirror={camFeed.mirror}
                      />
                      <div className="voice-card-top-overlay">
                        <span className="voice-tile-badge">
                          <Video size={10.5} />
                          <span>{locale === 'en' ? 'Camera' : 'Камера'}</span>
                        </span>
                        <div style={{ display: 'flex', gap: 6 }}>
                          {!p.isSelf && (
                            <button
                              type="button"
                              className="voice-focus-action-btn"
                              onClick={(e) => {
                                e.stopPropagation();
                                setVolumeOpenId((curr) => (curr === p.id ? null : p.id));
                              }}
                              title={locale === 'en' ? 'Volume' : 'Громкость'}
                            >
                              <Volume2 size={12.5} />
                            </button>
                          )}
                          <button
                            type="button"
                            className="voice-focus-action-btn"
                            onClick={(e) => {
                              e.stopPropagation();
                              setFocusedFeedKey(camFeed.key);
                            }}
                            title={locale === 'en' ? 'Focus camera' : 'Развернуть камеру'}
                          >
                            <Maximize2 size={12.5} />
                          </button>
                        </div>
                      </div>
                    </>
                  ) : (
                    <div
                      className={`voice-full-card-avatar ${
                        p.speaking && !p.muted ? 'speaking' : ''
                      }`}
                    >
                      <AvatarMark
                        name={p.displayName}
                        crystalSeed={p.crystalSeed}
                        avatarUrl={p.avatarUrl}
                        size={78}
                        ringColor={p.speaking && !p.muted ? 'var(--gold-hover)' : undefined}
                      />
                    </div>
                  )}

                  <div className="voice-full-card-footer">
                    <span className="voice-full-name-pill">
                      <span>{p.displayName}</span>
                      {p.isSelf && (
                        <span className="voice-tile-self">
                          {locale === 'en' ? 'You' : 'Вы'}
                        </span>
                      )}
                    </span>

                    <span className="voice-full-status-pills">
                      {renderConnectionBadge(p)}
                      {p.screenSharing && (
                        <span className="voice-tile-badge gold">
                          <MonitorUp size={10.5} />
                          <span>{locale === 'en' ? 'Live' : 'Стрим'}</span>
                        </span>
                      )}
                      {p.deafened ? (
                        <span className="voice-status-icon-pill danger">
                          <HeadphoneOff size={12.5} />
                        </span>
                      ) : p.muted ? (
                        <span className="voice-status-icon-pill muted">
                          <MicOff size={12.5} />
                        </span>
                      ) : (
                        <span className="voice-status-icon-pill live">
                          <Radio size={11.5} />
                        </span>
                      )}
                    </span>
                  </div>

                  {isVolOpen && (
                    <div
                      className="voice-full-volume-popover"
                      onClick={(e) => e.stopPropagation()}
                    >
                      <span>{vol}%</span>
                      <input
                        type="range"
                        min={0}
                        max={200}
                        step={5}
                        value={vol}
                        onChange={(e) => onSetPeerVolume(p.id, Number(e.target.value))}
                        className="rune-slider"
                      />
                    </div>
                  )}
                </div>
              );
            })}

            {/* Companion Invite Card when sitting alone in a Guild Voice Channel */}
            {isGuildVoiceChannel && participants.length === 1 && screenFeeds.length === 0 && (
              <div className="voice-full-card voice-full-invite-card">
                <div className="voice-invite-emblem">
                  <UserPlus size={28} color="var(--gold-hover)" strokeWidth={1.6} />
                </div>
                <div className="voice-invite-caption">
                  {locale === 'en'
                    ? 'You are alone in this voice channel'
                    : 'В голосовом канале пока никого нет'}
                </div>
                <button
                  type="button"
                  className="btn-ghost voice-invite-cta"
                  onClick={() => setShowInvitePopover(true)}
                >
                  <UserPlus size={14} color="var(--gold-hover)" />
                  <span>
                    {locale === 'en'
                      ? 'Invite to voice chat'
                      : 'Пригласить в голосовой чат'}
                  </span>
                </button>
              </div>
            )}
          </div>
        )}
      </div>

      {/* Bottom Floating Control Dock */}
      <footer className="voice-full-dock">
        <div className="voice-dock-side" ref={inviteMenuRef} style={{ position: 'relative' }}>
          {!outgoingCall && (
            <button
              type="button"
              className="voice-dock-icon-btn"
              onClick={() => setShowInvitePopover((v) => !v)}
              title={locale === 'en' ? 'Invite friend to call' : 'Пригласить в звонок'}
            >
              <UserPlus size={16} />
            </button>
          )}

          {showInvitePopover && (
            <div className="voice-dock-invite-popover">
              <div className="topbar-popover-head">
                <span>
                  {locale === 'en' ? 'Invite friend to call' : 'Пригласить в звонок'}
                </span>
              </div>
              {invitableContacts.length === 0 ? (
                <div style={{ fontSize: 12, color: 'var(--text-muted)', padding: '6px 2px' }}>
                  {locale === 'en'
                    ? 'Add friends first to invite them'
                    : 'Нет доступных друзей для приглашения'}
                </div>
              ) : (
                <div
                  style={{
                    display: 'flex',
                    flexDirection: 'column',
                    gap: 4,
                    maxHeight: 220,
                    overflowY: 'auto',
                  }}
                >
                  {invitableContacts.map((c) => (
                    <button
                      key={c.id}
                      type="button"
                      className="msg-type-item"
                      onClick={() => {
                        onInviteToCall(c);
                        setShowInvitePopover(false);
                      }}
                    >
                      <AvatarMark
                        name={c.displayName}
                        crystalSeed={c.runeId || c.id}
                        avatarUrl={c.avatarUrl}
                        size={22}
                      />
                      <span className="msg-type-item-label">
                        {c.petname || c.displayName}
                      </span>
                      <UserPlus size={12} color="var(--gold-hover)" />
                    </button>
                  ))}
                </div>
              )}
            </div>
          )}
        </div>

        <div className="voice-dock-center">
          {!outgoingCall && (
            <>
              <div className="voice-dock-pill">
                <button
                  type="button"
                  className={`voice-dock-btn ${micMuted || deafened ? 'muted' : ''}`}
                  onClick={onToggleMic}
                  title={
                    micMuted
                      ? locale === 'en'
                        ? 'Unmute'
                        : 'Включить микрофон'
                      : locale === 'en'
                        ? 'Mute'
                        : 'Выключить микрофон'
                  }
                >
                  {micMuted || deafened ? <MicOff size={17} /> : <Mic size={17} />}
                </button>
                <button
                  type="button"
                  className={`voice-dock-btn ${deafened ? 'muted' : ''}`}
                  onClick={onToggleDeafen}
                  title={
                    deafened
                      ? locale === 'en'
                        ? 'Undeafen'
                        : 'Включить звук'
                      : locale === 'en'
                        ? 'Deafen'
                        : 'Выключить звук'
                  }
                >
                  {deafened ? <HeadphoneOff size={17} /> : <Headphones size={17} />}
                </button>
              </div>

              <div className="voice-dock-pill">
                <button
                  type="button"
                  className={`voice-dock-btn ${cameraEnabled ? 'active-gold' : ''}`}
                  onClick={onToggleCamera}
                  title={
                    cameraEnabled
                      ? locale === 'en'
                        ? 'Turn off camera'
                        : 'Выключить камеру'
                      : locale === 'en'
                        ? 'Turn on camera'
                        : 'Включить камеру'
                  }
                >
                  {cameraEnabled ? <Video size={17} /> : <VideoOff size={17} />}
                </button>
                <button
                  type="button"
                  className={`voice-dock-btn ${screenSharing ? 'active-gold' : ''}`}
                  onClick={onOpenScreenShare}
                  title={locale === 'en' ? 'Screen share' : 'Демонстрация экрана'}
                >
                  <MonitorUp size={17} />
                </button>
                {hasAnyVideo && (
                  <button
                    type="button"
                    className={`voice-dock-btn ${focusedFeed ? 'active-gold' : ''}`}
                    onClick={toggleFocusView}
                    title={
                      focusedFeed
                        ? locale === 'en'
                          ? 'Room grid view'
                          : 'Свернуть в сетку комнаты'
                        : locale === 'en'
                          ? 'Focus video view'
                          : 'Развернуть видео'
                    }
                  >
                    {focusedFeed ? <LayoutGrid size={16.5} /> : <Maximize2 size={16.5} />}
                  </button>
                )}
                <button
                  type="button"
                  className="voice-dock-btn"
                  onClick={onShowChat}
                  title={locale === 'en' ? 'Show chat' : 'Показать чат'}
                >
                  <MessageSquare size={16.5} />
                </button>
              </div>
            </>
          )}

          <button
            type="button"
            className="voice-dock-hangup"
            onClick={outgoingCall ? onCancelOutgoingCall : onLeaveVoice}
            title={
              outgoingCall
                ? locale === 'en'
                  ? 'Cancel call'
                  : 'Отменить вызов'
                : locale === 'en'
                  ? 'Disconnect'
                  : 'Отключиться'
            }
          >
            <PhoneOff size={18} />
          </button>
        </div>

        <div className="voice-dock-side right">
          {!outgoingCall && (
            <button
              type="button"
              className={`voice-dock-icon-btn ${isStageFullscreen ? 'active-gold' : ''}`}
              onClick={toggleFullscreenStage}
              title={
                isStageFullscreen
                  ? locale === 'en'
                    ? 'Exit fullscreen'
                    : 'Свернуть экран'
                  : locale === 'en'
                    ? 'Fullscreen'
                    : 'На весь экран'
              }
            >
              {isStageFullscreen ? <Minimize2 size={15.5} /> : <Maximize2 size={15.5} />}
            </button>
          )}
        </div>
      </footer>
    </section>
  );
};
