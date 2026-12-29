import React, { useEffect, useMemo, useRef, useState } from 'react';
import {
  AlertTriangle,
  ArrowDown,
  ArrowLeft,
  ArrowUp,
  AudioLines,
  ChevronDown,
  ChevronUp,
  Eye,
  EyeOff,
  GripVertical,
  HeadphoneOff,
  Headphones,
  LayoutGrid,
  Link2,
  Loader2,
  Lock,
  Maximize2,
  MessageSquare,
  Mic,
  MicOff,
  Minimize2,
  MonitorUp,
  Music,
  Pause,
  PhoneOff,
  Play,
  Plus,
  Radio,
  SkipBack,
  SkipForward,
  SlidersHorizontal,
  Square,
  Trash2,
  Unlock,
  Upload,
  UserPlus,
  Video,
  VideoOff,
  Volume2,
  VolumeX,
  X,
} from 'lucide-react';
import { PluginStatusWire } from '../api/daemonClient';
import { useI18n } from '../i18n';
import { MusicRoomState, RemotePeerMedia } from '../media/voiceRtc';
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

export interface GroupRingingPeer {
  peerId: string;
  displayName: string;
  avatarUrl?: string;
  crystalSeed: string;
  startedAt: number;
}

export interface OutgoingCallInfo {
  callId: string;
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
  ringingPeers?: GroupRingingPeer[];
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
  watchedStreamPeerIds: string[];
  selfRuneId: string;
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
  isStageFullscreen: boolean;
  onToggleStageFullscreen: () => void;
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
  onWatchStream: (peerId: string) => void;
  onStopWatchingStream: (peerId: string) => void;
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
  onCancelRingingPeer?: (peerId: string) => void;
  onSetPeerVolume: (peerId: string, volume: number) => void;
  onInviteToCall: (contact: Contact) => void;
}

function hasLiveVideoTrack(stream: MediaStream | null | undefined): stream is MediaStream {
  if (!stream) return false;
  return stream.getVideoTracks().some((t) => t.readyState === 'live');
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
    const tryPlay = () => {
      void el.play().catch(() => {});
    };
    tryPlay();
    const tracks = stream.getVideoTracks();
    for (const tr of tracks) {
      tr.addEventListener('unmute', tryPlay);
    }
    const onVisibility = () => {
      if (document.visibilityState === 'visible') tryPlay();
    };
    stream.addEventListener('addtrack', tryPlay);
    el.addEventListener('loadedmetadata', tryPlay);
    document.addEventListener('visibilitychange', onVisibility);
    return () => {
      for (const tr of tracks) {
        tr.removeEventListener('unmute', tryPlay);
      }
      stream.removeEventListener('addtrack', tryPlay);
      el.removeEventListener('loadedmetadata', tryPlay);
      document.removeEventListener('visibilitychange', onVisibility);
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

function formatTrackTime(totalSec: number): string {
  const safe = Math.max(0, Math.floor(totalSec));
  const h = Math.floor(safe / 3600);
  const m = Math.floor((safe % 3600) / 60);
  const s = safe % 60;
  if (h > 0) {
    return `${h}:${String(m).padStart(2, '0')}:${String(s).padStart(2, '0')}`;
  }
  return `${m}:${String(s).padStart(2, '0')}`;
}

/** Real-time audio-reactive equalizer driven by `AnalyserNode` (works for both host & listeners). */
const LiveMusicEqualizer: React.FC<{
  playing: boolean;
  barCount: number;
  variant: 'compact' | 'panel';
  getBars: (count: number) => number[];
}> = ({ playing, barCount, variant, getBars }) => {
  const [levels, setLevels] = useState<number[]>(() => new Array<number>(barCount).fill(0.08));
  const rafRef = useRef<number | null>(null);
  const lastFrameRef = useRef<number>(0);

  useEffect(() => {
    if (!playing) {
      setLevels(new Array<number>(barCount).fill(0.06));
      return;
    }
    let active = true;
    const tick = (ts: number) => {
      if (!active) return;
      if (ts - lastFrameRef.current >= 65) {
        lastFrameRef.current = ts;
        const raw = getBars(barCount);
        const energy = raw.reduce((acc, v) => acc + v, 0);
        if (energy > 0.02) {
          setLevels(raw.map((v) => Math.max(0.08, Math.min(1, v))));
        } else {
          const t = ts * 0.0042;
          setLevels(
            Array.from({ length: barCount }, (_, i) => {
              const wave =
                0.24 +
                0.22 * Math.sin(t + i * 0.55) +
                0.14 * Math.cos(t * 1.4 - i * 0.35);
              return Math.max(0.08, Math.min(0.68, wave));
            }),
          );
        }
      }
      rafRef.current = window.requestAnimationFrame(tick);
    };
    rafRef.current = window.requestAnimationFrame(tick);
    return () => {
      active = false;
      if (rafRef.current !== null) {
        window.cancelAnimationFrame(rafRef.current);
        rafRef.current = null;
      }
    };
  }, [barCount, getBars, playing]);

  return (
    <div className={`music-eq music-eq-${variant}`} aria-hidden="true">
      {levels.map((lvl, idx) => (
        <span
          key={idx}
          className="music-eq-bar"
          style={{ height: `${Math.round(lvl * 100)}%` }}
        />
      ))}
    </div>
  );
};

export const VoiceRoomStage: React.FC<VoiceRoomStageProps> = ({
  roomLabel,
  isGuildVoiceChannel,
  outgoingCall,
  ringingPeers = [],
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
  watchedStreamPeerIds,
  selfRuneId,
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
  isStageFullscreen,
  onToggleStageFullscreen,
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
  onWatchStream,
  onStopWatchingStream,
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
  onCancelRingingPeer,
  onSetPeerVolume,
  onInviteToCall,
}) => {
  const { locale } = useI18n();
  const [showInvitePopover, setShowInvitePopover] = useState(false);
  const [volumeOpenId, setVolumeOpenId] = useState<string | null>(null);
  const [focusedFeedKey, setFocusedFeedKey] = useState<string | null>(null);
  const [hideLocalScreenPreview, setHideLocalScreenPreview] = useState(false);
  const [showMusicPanel, setShowMusicPanel] = useState(false);
  const [showAddTrackModal, setShowAddTrackModal] = useState(false);
  const [selectedDrawerHostId, setSelectedDrawerHostId] = useState<string>(selfRuneId);
  const [musicUrlInput, setMusicUrlInput] = useState('');
  const [musicDragOver, setMusicDragOver] = useState(false);
  const [dragQueueIdx, setDragQueueIdx] = useState<number | null>(null);
  const [dragOverQueueIdx, setDragOverQueueIdx] = useState<number | null>(null);
  const [sheetDragY, setSheetDragY] = useState(0);
  const sheetTouchStartYRef = useRef<number | null>(null);
  const [musicClockNow, setMusicClockNow] = useState(() => Date.now());
  const [ringNow, setRingNow] = useState(() => Date.now());
  const stageRootRef = useRef<HTMLElement | null>(null);
  const focusedVideoRef = useRef<HTMLVideoElement | null>(null);
  const inviteMenuRef = useRef<HTMLDivElement | null>(null);
  const musicPanelRef = useRef<HTMLDivElement | null>(null);
  const musicFileInputRef = useRef<HTMLInputElement | null>(null);

  // External trigger from Discord-style sidebar music button opens the drawer cleanly
  useEffect(() => {
    if (openMusicDrawerSignal && openMusicDrawerSignal > 0) {
      setShowMusicPanel(true);
    }
  }, [openMusicDrawerSignal]);

  // All active remote sessions (with at least 1 track)
  const activeRemoteSessions = useMemo(
    () =>
      Object.values(remoteMusicSessions).filter(
        (s) => Boolean(s.current) || s.queue.length > 0,
      ),
    [remoteMusicSessions],
  );

  // Keep selected drawer host valid when streams start/stop or when user opts in to a remote host
  useEffect(() => {
    if (listenedMusicHostId && remoteMusicSessions[listenedMusicHostId]) {
      setSelectedDrawerHostId(listenedMusicHostId);
    } else if (
      selectedDrawerHostId !== selfRuneId &&
      !remoteMusicSessions[selectedDrawerHostId]
    ) {
      setSelectedDrawerHostId(
        localMusicState?.current
          ? selfRuneId
          : activeRemoteSessions[0]?.hostPeerId ?? selfRuneId,
      );
    }
  }, [
    activeRemoteSessions,
    listenedMusicHostId,
    localMusicState?.current,
    remoteMusicSessions,
    selectedDrawerHostId,
    selfRuneId,
  ]);

  const viewedHostId = selectedDrawerHostId || selfRuneId;
  const isViewingSelfStream = viewedHostId === selfRuneId;
  const viewedSession: MusicRoomState | null = isViewingSelfStream
    ? localMusicState
    : (remoteMusicSessions[viewedHostId] ?? null);

  // Active audible session for the collapsed bottom mini-player:
  // Either the remote host we opted in to listen to, or our own local broadcast.
  const audibleSession: MusicRoomState | null = useMemo(() => {
    if (listenedMusicHostId && remoteMusicSessions[listenedMusicHostId]?.current) {
      return remoteMusicSessions[listenedMusicHostId];
    }
    if (localMusicState?.current) return localMusicState;
    return null;
  }, [listenedMusicHostId, localMusicState, remoteMusicSessions]);

  const anyPlaying = Boolean(
    (viewedSession?.playing && !viewedSession?.loading) ||
      (audibleSession?.playing && !audibleSession?.loading) ||
      (localMusicState?.playing && !localMusicState?.loading),
  );

  useEffect(() => {
    if (!anyPlaying) return;
    setMusicClockNow(Date.now());
    const timer = window.setInterval(() => setMusicClockNow(Date.now()), 500);
    return () => window.clearInterval(timer);
  }, [anyPlaying]);

  const computeLivePosSec = (sess: MusicRoomState | null): number => {
    if (!sess?.current) return 0;
    // Never advance the visual clock while the track is still downloading/buffering!
    const elapsedMs =
      sess.playing && !sess.loading ? Math.max(0, musicClockNow - sess.updatedAtMs) : 0;
    const rawSec = (sess.positionMs + elapsedMs) / 1000;
    const dur = sess.current.durationSec;
    return dur > 0 ? Math.min(dur, rawSec) : rawSec;
  };

  const viewedTrack = viewedSession?.current ?? null;
  const viewedPosSec = computeLivePosSec(viewedSession);
  const viewedProgressPct =
    viewedTrack && viewedTrack.durationSec > 0
      ? Math.max(0, Math.min(100, (viewedPosSec / viewedTrack.durationSec) * 100))
      : 0;

  const audibleTrack = audibleSession?.current ?? null;
  const audibleHostId = audibleSession?.hostPeerId ?? selfRuneId;
  const audibleIsLocal = audibleHostId === selfRuneId;
  const audibleCanControl = Boolean(
    audibleSession && (audibleIsLocal || audibleSession.allowEveryoneControl),
  );
  const audiblePosSec = computeLivePosSec(audibleSession);
  const audibleProgressPct =
    audibleTrack && audibleTrack.durationSec > 0
      ? Math.max(0, Math.min(100, (audiblePosSec / audibleTrack.durationSec) * 100))
      : 0;

  const canControlViewed = Boolean(
    isViewingSelfStream || (viewedSession && viewedSession.allowEveryoneControl),
  );
  const isListeningViewedRemote =
    !isViewingSelfStream && listenedMusicHostId === viewedHostId;

  const effectiveVolPct = musicMuted ? 0 : musicVolume;

  const handleSubmitMusicUrl = (e?: React.FormEvent) => {
    e?.preventDefault();
    const trimmed = musicUrlInput.trim();
    if (!trimmed) return;
    onAddMusicUrl(viewedHostId, trimmed);
    setMusicUrlInput('');
    setShowAddTrackModal(false);
  };

  const handleAudioFileList = (files: FileList | null) => {
    if (!files || files.length === 0) return;
    const picked = Array.from(files);
    if (picked.length > 0) {
      setSelectedDrawerHostId(selfRuneId);
      onAddLocalAudioFiles(picked);
      setShowAddTrackModal(false);
    }
  };

  const handleDockMusicClick = () => {
    const hasLocalTracks = Boolean(
      localMusicState?.current || (localMusicState?.queue.length ?? 0) > 0,
    );
    if (hasLocalTracks && !showMusicPanel && !listenedMusicHostId) {
      setShowMusicPanel(false);
      onMusicStopLocal();
      return;
    }
    if (!showMusicPanel) {
      if (listenedMusicHostId && remoteMusicSessions[listenedMusicHostId]) {
        setSelectedDrawerHostId(listenedMusicHostId);
      } else if (hasLocalTracks) {
        setSelectedDrawerHostId(selfRuneId);
      } else if (activeRemoteSessions.length > 0) {
        setSelectedDrawerHostId(activeRemoteSessions[0].hostPeerId);
      } else {
        setSelectedDrawerHostId(selfRuneId);
      }
    }
    setShowMusicPanel((v) => !v);
  };

  const renderVolumeControls = (compact = false, forRemoteListener = false) => (
    <div className={`ytm-vol-wrap ${compact ? 'compact' : ''}`}>
      <button
        type="button"
        className={`ytm-icon-btn ${musicMuted || musicVolume === 0 ? 'muted' : ''}`}
        onClick={onToggleMusicMute}
        title={
          musicMuted
            ? locale === 'en'
              ? 'Unmute music'
              : 'Включить музыку'
            : locale === 'en'
              ? 'Mute music'
              : 'Выключить музыку'
        }
      >
        {musicMuted || musicVolume === 0 ? <VolumeX size={14} /> : <Volume2 size={14} />}
      </button>
      <input
        type="range"
        className="rune-slider ytm-vol-slider"
        min={0}
        max={100}
        step={1}
        value={effectiveVolPct}
        style={{ '--slider-pct': `${effectiveVolPct}%` } as React.CSSProperties}
        onChange={(e) => onSetMusicVolume(Number(e.target.value))}
        aria-label={locale === 'en' ? 'Music volume' : 'Громкость музыки'}
      />
      {forRemoteListener && (
        <button
          type="button"
          className={`ytm-sync-btn ${musicSyncHostVolume ? 'active' : ''}`}
          onClick={onToggleSyncHostVolume}
          title={
            musicSyncHostVolume
              ? locale === 'en'
                ? 'Synced with host volume (click to customize)'
                : 'Громкость синхронизирована с хостом'
              : locale === 'en'
                ? 'Sync volume with host'
                : 'Синхронизировать громкость с хостом'
          }
        >
          <Link2 size={12.5} />
          {!compact && <span>{locale === 'en' ? 'Host' : 'С хостом'}</span>}
        </button>
      )}
    </div>
  );

  const renderQueueBlock = () => {
    const queueList = viewedSession?.queue ?? [];
    const activeIdx = viewedSession?.currentIndex ?? -1;

    return (
      <div className="ytm-queue">
        <div className="ytm-queue-head">
          <span>
            {locale === 'en' ? 'Queue' : 'Очередь'}
            {queueList.length > 0 ? ` · ${queueList.length}` : ''}
          </span>
          {canControlViewed && queueList.length > 0 && (
            <button
              type="button"
              className="ytm-add-trigger-btn"
              onClick={() => setShowAddTrackModal(true)}
            >
              <Plus size={13.5} />
              <span>{locale === 'en' ? 'Add' : 'Добавить'}</span>
            </button>
          )}
        </div>

        {queueList.length === 0 ? (
          <div className="ytm-queue-empty">
            <div className="ytm-queue-empty-title">
              {locale === 'en' ? 'Queue is empty' : 'Очередь пуста'}
            </div>
            <div className="ytm-queue-empty-sub">
              {isViewingSelfStream
                ? locale === 'en'
                  ? 'Add a YouTube link or audio file to play together.'
                  : 'Добавьте ссылку YouTube или аудиофайл для совместного прослушивания.'
                : locale === 'en'
                  ? 'No tracks in this stream yet.'
                  : 'В этой трансляции пока нет треков.'}
            </div>
            {canControlViewed && (
              <button
                type="button"
                className="btn-primary ytm-queue-empty-cta"
                onClick={() => setShowAddTrackModal(true)}
              >
                <Plus size={14} />
                <span>{locale === 'en' ? 'Add track' : 'Добавить трек'}</span>
              </button>
            )}
          </div>
        ) : (
          <div className="ytm-queue-list">
            {queueList.map((tr, idx) => {
              const isCurrent =
                !tr.resolving &&
                (idx === activeIdx || (activeIdx < 0 && viewedTrack?.id === tr.id));
              return (
                <div
                  key={tr.id}
                  className={`ytm-queue-item ${isCurrent ? 'playing-now' : ''} ${
                    tr.resolving ? 'resolving' : ''
                  } ${
                    dragOverQueueIdx === idx && dragQueueIdx !== idx ? 'drop-target' : ''
                  } ${dragQueueIdx === idx ? 'dragging' : ''}`}
                  draggable={canControlViewed && !tr.resolving}
                  onDragStart={() => setDragQueueIdx(idx)}
                  onDragOver={(e) => {
                    if (!canControlViewed || dragQueueIdx === null) return;
                    e.preventDefault();
                    setDragOverQueueIdx(idx);
                  }}
                  onDragLeave={() => {
                    if (dragOverQueueIdx === idx) setDragOverQueueIdx(null);
                  }}
                  onDrop={(e) => {
                    e.preventDefault();
                    if (canControlViewed && dragQueueIdx !== null && dragQueueIdx !== idx) {
                      onMusicReorderQueue(viewedHostId, dragQueueIdx, idx);
                    }
                    setDragQueueIdx(null);
                    setDragOverQueueIdx(null);
                  }}
                  onDragEnd={() => {
                    setDragQueueIdx(null);
                    setDragOverQueueIdx(null);
                  }}
                >
                  {canControlViewed && (
                    <span
                      className="ytm-queue-grip"
                      title={locale === 'en' ? 'Drag to reorder' : 'Перетащите для смены порядка'}
                    >
                      <GripVertical size={13} />
                    </span>
                  )}

                  <button
                    type="button"
                    className="ytm-queue-main-btn"
                    disabled={!canControlViewed || Boolean(tr.resolving)}
                    onClick={() =>
                      canControlViewed && !tr.resolving && onMusicPlayQueueItem(viewedHostId, tr.id)
                    }
                    title={
                      tr.resolving
                        ? locale === 'en'
                          ? 'Loading track…'
                          : 'Загрузка трека…'
                        : canControlViewed
                          ? locale === 'en'
                            ? 'Play now'
                            : 'Включить сейчас'
                          : tr.title
                    }
                  >
                    <div className="ytm-queue-thumb">
                      {tr.resolving ? (
                        <Loader2 size={13} className="spin" color="var(--gold-hover)" />
                      ) : tr.thumbnailUrl ? (
                        <img src={tr.thumbnailUrl} alt="" />
                      ) : (
                        <Music
                          size={13}
                          color={isCurrent ? 'var(--gold-hover)' : 'var(--text-muted)'}
                        />
                      )}
                      {isCurrent && viewedSession?.playing && (
                        <span className="ytm-queue-playing-overlay" aria-hidden="true">
                          <span />
                          <span />
                          <span />
                        </span>
                      )}
                    </div>
                    <div className="ytm-queue-meta">
                      <span className="ytm-queue-title">{tr.title}</span>
                      <span className="ytm-queue-sub">
                        {tr.resolving
                          ? locale === 'en'
                            ? 'Loading…'
                            : 'Загрузка…'
                          : `${tr.author}${tr.durationSec > 0 ? ` · ${formatTrackTime(tr.durationSec)}` : ''}`}
                      </span>
                    </div>
                  </button>

                  {canControlViewed && (
                    <div className="ytm-queue-actions">
                      {idx > 0 && (
                        <button
                          type="button"
                          className="ytm-queue-icon-btn"
                          onClick={() => onMusicReorderQueue(viewedHostId, idx, idx - 1)}
                          title={locale === 'en' ? 'Move up' : 'Выше'}
                        >
                          <ArrowUp size={12} />
                        </button>
                      )}
                      {idx < queueList.length - 1 && (
                        <button
                          type="button"
                          className="ytm-queue-icon-btn"
                          onClick={() => onMusicReorderQueue(viewedHostId, idx, idx + 1)}
                          title={locale === 'en' ? 'Move down' : 'Ниже'}
                        >
                          <ArrowDown size={12} />
                        </button>
                      )}
                      <button
                        type="button"
                        className="ytm-queue-icon-btn danger"
                        onClick={() => onMusicRemoveQueueItem(viewedHostId, tr.id)}
                        title={locale === 'en' ? 'Remove from queue' : 'Удалить из очереди'}
                      >
                        <Trash2 size={12} />
                      </button>
                    </div>
                  )}
                </div>
              );
            })}
          </div>
        )}
      </div>
    );
  };

  const activeRingingPeers = useMemo(() => {
    if (!ringingPeers || ringingPeers.length === 0) return [];
    const joinedIds = new Set(participants.map((p) => p.id));
    return ringingPeers.filter((rp) => !joinedIds.has(rp.peerId));
  }, [ringingPeers, participants]);

  useEffect(() => {
    if (!outgoingCall && activeRingingPeers.length === 0) return;
    setRingNow(Date.now());
    const timer = window.setInterval(() => setRingNow(Date.now()), 500);
    return () => window.clearInterval(timer);
  }, [outgoingCall, activeRingingPeers.length]);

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
  const watchedSet = useMemo(() => new Set(watchedStreamPeerIds), [watchedStreamPeerIds]);

  const remoteScreenBroadcasters = useMemo(() => {
    const out: Array<{
      peerId: string;
      displayName: string;
      crystalSeed: string;
      avatarUrl?: string;
      watching: boolean;
      stream: MediaStream | null;
      hasAudio: boolean;
    }> = [];
    const seen = new Set<string>();
    for (const p of participants) {
      if (p.isSelf) continue;
      const rm = remoteMedia[p.id];
      const liveStream = hasLiveVideoTrack(rm?.screenStream) ? rm!.screenStream : null;
      const live = Boolean(p.screenSharing || rm?.remoteScreenAvailable || liveStream);
      if (!live) continue;
      seen.add(p.id);
      out.push({
        peerId: p.id,
        displayName: p.displayName,
        crystalSeed: p.crystalSeed,
        avatarUrl: p.avatarUrl,
        watching: watchedSet.has(p.id),
        stream: liveStream,
        hasAudio: Boolean(rm?.screenAudioStream),
      });
    }
    for (const rm of Object.values(remoteMedia)) {
      if (seen.has(rm.peerId)) continue;
      const liveStream = hasLiveVideoTrack(rm.screenStream) ? rm.screenStream : null;
      if (!rm.remoteScreenAvailable && !liveStream) continue;
      out.push({
        peerId: rm.peerId,
        displayName: peerNameMap.get(rm.peerId) ?? `${rm.peerId.slice(0, 8)}…`,
        crystalSeed: rm.peerId,
        watching: watchedSet.has(rm.peerId),
        stream: liveStream,
        hasAudio: Boolean(rm.screenAudioStream),
      });
    }
    return out;
  }, [participants, peerNameMap, remoteMedia, watchedSet]);

  const allFeeds = useMemo<StageFeed[]>(() => {
    const list: StageFeed[] = [];

    for (const rm of Object.values(remoteMedia)) {
      const name = peerNameMap.get(rm.peerId) ?? `${rm.peerId.slice(0, 8)}…`;
      if (hasLiveVideoTrack(rm.screenStream) && watchedSet.has(rm.peerId)) {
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
      if (hasLiveVideoTrack(rm.cameraStream)) {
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

    if (hasLiveVideoTrack(localScreenStream)) {
      list.push({
        key: 'local:screen',
        kind: 'screen',
        isSelf: true,
        peerId: selfParticipant?.id ?? 'self',
        label: locale === 'en' ? 'Your Screen' : 'Ваш экран',
        shortLabel: locale === 'en' ? 'Your Screen' : 'Ваш экран',
        stream: localScreenStream,
      });
    }

    if (hasLiveVideoTrack(localCameraStream)) {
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
  }, [
    localCameraStream,
    localScreenStream,
    locale,
    peerNameMap,
    remoteMedia,
    selfParticipant?.id,
    watchedSet,
  ]);

  useEffect(() => {
    if (focusedFeedKey && !allFeeds.some((f) => f.key === focusedFeedKey)) {
      setFocusedFeedKey(null);
    }
  }, [allFeeds, focusedFeedKey]);

  const focusedFeed = focusedFeedKey
    ? (allFeeds.find((f) => f.key === focusedFeedKey) ?? null)
    : null;

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') {
        if (showAddTrackModal) {
          setShowAddTrackModal(false);
        } else if (isStageFullscreen) {
          onToggleStageFullscreen();
        }
      }
    };
    window.addEventListener('keydown', onKey);
    return () => {
      window.removeEventListener('keydown', onKey);
    };
  }, [isStageFullscreen, onToggleStageFullscreen, showAddTrackModal]);

  const getParticipantCameraFeed = (p: VoiceStageParticipant): StageFeed | null => {
    const key = p.isSelf ? 'local:camera' : `remote:${p.id}:camera`;
    return allFeeds.find((f) => f.key === key) ?? null;
  };

  const getPeerConnectionPhase = (
    p: VoiceStageParticipant,
  ): 'connected' | 'connecting' | 'reconnecting' => {
    if (p.isSelf) return 'connected';
    const st = p.connectionState;
    if (st === 'connected') return 'connected';
    if (st === 'failed' || st === 'disconnected') return 'reconnecting';
    return 'connecting';
  };

  const hasScreenCards =
    remoteScreenBroadcasters.length > 0 || hasLiveVideoTrack(localScreenStream);
  const screenCardCount =
    remoteScreenBroadcasters.length + (hasLiveVideoTrack(localScreenStream) ? 1 : 0);
  const totalGridTiles =
    participants.length +
    activeRingingPeers.length +
    screenCardCount +
    (isGuildVoiceChannel && participants.length === 1 && !hasScreenCards && activeRingingPeers.length === 0
      ? 1
      : 0);
  const participantGridMode =
    totalGridTiles <= 1
      ? 'single-card'
      : totalGridTiles === 2
        ? 'two-up'
        : 'multi-grid';

  return (
    <section
      ref={stageRootRef}
      className={`voice-full-room ${isStageFullscreen ? 'stage-fullscreen' : ''}`}
      onClick={() => onUnlockAudio()}
    >
      {/* Top Bar */}
      <header className="voice-full-topbar">
        <div className="voice-full-topbar-left">
          <button
            type="button"
            className="icon-btn mobile-back-btn"
            onClick={onShowChat}
            aria-label={locale === 'en' ? 'Back to chat' : 'Назад в чат'}
            title={locale === 'en' ? 'Show chat' : 'Показать чат'}
          >
            <ArrowLeft size={16} />
          </button>
          <Volume2 size={15} color="var(--text-secondary)" style={{ flexShrink: 0 }} />
          <span className="voice-full-room-title">
            {outgoingCall ? outgoingCall.targetName : roomLabel}
          </span>
          {!outgoingCall && (
            <span className="voice-room-stage-count">
              {participants.length}{' '}
              {locale === 'en'
                ? 'in room'
                : participants.length === 1
                  ? 'участник'
                  : participants.length >= 2 && participants.length <= 4
                    ? 'участника'
                    : 'участников'}
              {activeRingingPeers.length > 0
                ? locale === 'en'
                  ? ` · calling ${activeRingingPeers.length}`
                  : ` · вызов ${activeRingingPeers.length}`
                : ''}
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
      </header>

      {/* Main Stage Body: Center Stage + Animated Right Music Drawer (Desktop) / Bottom Sheet (Mobile) */}
      <div className="voice-stage-body">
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
            /* ==================== FOCUS / HERO VIEW ==================== */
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
                    {!focusedFeed.isSelf && focusedFeed.kind === 'screen' && (
                      <button
                        type="button"
                        className="voice-focus-action-btn danger"
                        onClick={() => {
                          onStopWatchingStream(focusedFeed.peerId);
                          setFocusedFeedKey(null);
                        }}
                        title={locale === 'en' ? 'Leave stream' : 'Закрыть просмотр'}
                      >
                        <EyeOff size={13} />
                        <span>{locale === 'en' ? 'Leave' : 'Выйти'}</span>
                      </button>
                    )}
                    <button
                      type="button"
                      className="voice-focus-action-btn"
                      onClick={() => setFocusedFeedKey(null)}
                      title={locale === 'en' ? 'Back to room grid' : 'Вернуться в сетку'}
                    >
                      <LayoutGrid size={13} />
                      <span>{locale === 'en' ? 'Grid' : 'Сетка'}</span>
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

              <div className="voice-full-cards-grid compact-strip">
                {participants.map((p) => {
                  const camFeed = getParticipantCameraFeed(p);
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
                            size={40}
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
                        {(p.deafened || p.muted) && (
                          <span className="voice-full-status-pills">
                            {p.deafened ? (
                              <span className="voice-status-icon-pill danger">
                                <HeadphoneOff size={12} />
                              </span>
                            ) : (
                              <span className="voice-status-icon-pill muted">
                                <MicOff size={12} />
                              </span>
                            )}
                          </span>
                        )}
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
                            style={{ '--slider-pct': `${Math.min(100, vol / 2)}%` } as React.CSSProperties}
                            onChange={(e) => onSetPeerVolume(p.id, Number(e.target.value))}
                            className="rune-slider"
                          />
                        </div>
                      )}
                    </div>
                  );
                })}
                {activeRingingPeers.map((rp) => (
                  <div
                    key={`ring-compact:${rp.peerId}`}
                    className="voice-full-card compact voice-ringing-tile"
                  >
                    <div className="voice-ringing-tile-avatar-wrap compact">
                      <span className="voice-ringing-pulse" aria-hidden="true" />
                      <span className="voice-ringing-pulse delay" aria-hidden="true" />
                      <AvatarMark
                        name={rp.displayName}
                        crystalSeed={rp.crystalSeed}
                        avatarUrl={rp.avatarUrl}
                        size={40}
                        ringColor="var(--gold-hover)"
                      />
                    </div>
                    <div className="voice-full-card-footer">
                      <span className="voice-full-name-pill">{rp.displayName}</span>
                      <span className="voice-ringing-badge">
                        {locale === 'en' ? 'Calling…' : 'Вызов…'}
                      </span>
                    </div>
                  </div>
                ))}
              </div>
            </>
          ) : (
            /* ==================== ROOM GRID VIEW ==================== */
            <div className={`voice-full-cards-grid ${participantGridMode}`}>
              {/* Remote Screen Shares: Separate Discord-style opt-in window */}
              {remoteScreenBroadcasters.map((br) => {
                const feedKey = `remote:${br.peerId}:screen`;
                if (!br.watching) {
                  return (
                    <div
                      key={feedKey}
                      className="voice-full-card screen-optin-card span-full-mobile"
                      onClick={() => onWatchStream(br.peerId)}
                    >
                      <div className="voice-card-top-overlay">
                        <span className="stream-live-pill">
                          <span className="stream-live-dot" />
                          <span>LIVE</span>
                        </span>
                      </div>
                      <div className="screen-optin-center">
                        <AvatarMark
                          name={br.displayName}
                          crystalSeed={br.crystalSeed}
                          avatarUrl={br.avatarUrl}
                          size={52}
                          ringColor="var(--gold-hover)"
                        />
                        <div className="screen-optin-title">
                          {br.displayName}{' '}
                          {locale === 'en' ? 'is sharing their screen' : 'ведёт стрим экрана'}
                        </div>
                        <button
                          type="button"
                          className="btn-primary screen-watch-cta"
                          onClick={(e) => {
                            e.stopPropagation();
                            onWatchStream(br.peerId);
                          }}
                        >
                          <Eye size={14} />
                          <span>{locale === 'en' ? 'Watch Stream' : 'Смотреть стрим'}</span>
                        </button>
                      </div>
                    </div>
                  );
                }

                return (
                  <div
                    key={feedKey}
                    className={`voice-full-card screen-grid-card span-full-mobile ${br.stream ? 'has-video' : ''}`}
                    onClick={() => {
                      if (br.stream) setFocusedFeedKey(feedKey);
                    }}
                  >
                    {br.stream ? (
                      <LiveVideoElement
                        stream={br.stream}
                        className="voice-card-bg-video contain"
                      />
                    ) : (
                      <div className="screen-optin-center">
                        <div className="voice-connecting-orb" aria-hidden="true">
                          <MonitorUp size={24} color="var(--gold-hover)" />
                        </div>
                        <div className="voice-connecting-dots" aria-label="Connecting">
                          <span />
                          <span />
                          <span />
                        </div>
                      </div>
                    )}
                    <div className="voice-card-top-overlay">
                      <span className="stream-live-pill">
                        <span className="stream-live-dot" />
                        <span>{br.displayName}</span>
                      </span>
                      <button
                        type="button"
                        className="voice-focus-action-btn danger"
                        onClick={(e) => {
                          e.stopPropagation();
                          onStopWatchingStream(br.peerId);
                        }}
                        title={locale === 'en' ? 'Stop watching' : 'Закрыть просмотр'}
                      >
                        <EyeOff size={12.5} />
                      </button>
                    </div>
                  </div>
                );
              })}

              {/* Local Screen Share */}
              {hasLiveVideoTrack(localScreenStream) && (
                <div
                  key="local:screen"
                  className={`voice-full-card screen-grid-card span-full-mobile ${!hideLocalScreenPreview ? 'has-video' : ''}`}
                  onClick={() => {
                    if (!hideLocalScreenPreview) setFocusedFeedKey('local:screen');
                  }}
                >
                  {!hideLocalScreenPreview ? (
                    <LiveVideoElement
                      stream={localScreenStream}
                      className="voice-card-bg-video contain"
                    />
                  ) : (
                    <div className="screen-optin-center">
                      <MonitorUp size={26} color="var(--gold-hover)" />
                      <div className="screen-optin-title">
                        {locale === 'en'
                          ? 'Screen is live (preview hidden)'
                          : 'Экран транслируется (превью скрыто)'}
                      </div>
                      <button
                        type="button"
                        className="btn-ghost"
                        style={{ height: 32, fontSize: 12 }}
                        onClick={(e) => {
                          e.stopPropagation();
                          setHideLocalScreenPreview(false);
                        }}
                      >
                        <Eye size={13} />
                        <span>{locale === 'en' ? 'Show preview' : 'Показать превью'}</span>
                      </button>
                    </div>
                  )}
                  <div className="voice-card-top-overlay">
                    <span className="stream-live-pill">
                      <span className="stream-live-dot" />
                      <span>{locale === 'en' ? 'Your Screen' : 'Ваш экран'}</span>
                    </span>
                    <div style={{ display: 'flex', gap: 6 }}>
                      <button
                        type="button"
                        className="voice-focus-action-btn"
                        onClick={(e) => {
                          e.stopPropagation();
                          setHideLocalScreenPreview((v) => !v);
                        }}
                        title={
                          hideLocalScreenPreview
                            ? locale === 'en'
                              ? 'Show preview'
                              : 'Показать превью'
                            : locale === 'en'
                              ? 'Hide preview'
                              : 'Скрыть превью'
                        }
                      >
                        {hideLocalScreenPreview ? <Eye size={12.5} /> : <EyeOff size={12.5} />}
                      </button>
                      <button
                        type="button"
                        className="voice-focus-action-btn"
                        onClick={(e) => {
                          e.stopPropagation();
                          onOpenScreenShare();
                        }}
                        title={locale === 'en' ? 'Stream quality' : 'Качество стрима'}
                      >
                        <SlidersHorizontal size={12.5} />
                      </button>
                      <button
                        type="button"
                        className="voice-focus-action-btn danger"
                        onClick={(e) => {
                          e.stopPropagation();
                          onStopScreenShare();
                        }}
                        title={locale === 'en' ? 'Stop screen share' : 'Остановить стрим'}
                      >
                        <Square size={11.5} />
                      </button>
                    </div>
                  </div>
                </div>
              )}

              {/* Participant Cards */}
              {participants.map((p) => {
                const camFeed = getParticipantCameraFeed(p);
                const vol = peerVolumes[p.id] ?? 100;
                const isVolOpen = !p.isSelf && volumeOpenId === p.id;
                const connPhase = getPeerConnectionPhase(p);
                const peerMusic = p.isSelf ? localMusicState : remoteMusicSessions[p.id];
                const peerHasMusic = Boolean(peerMusic?.current);
                const isListeningThisPeer = !p.isSelf && listenedMusicHostId === p.id;

                return (
                  <div
                    key={p.id}
                    className={`voice-full-card ${p.speaking && !p.muted ? 'speaking' : ''} ${
                      camFeed ? 'has-video' : ''
                    } ${connPhase !== 'connected' ? `phase-${connPhase}` : ''}`}
                    onClick={() => {
                      if (camFeed) {
                        setFocusedFeedKey(camFeed.key);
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
                        } ${connPhase !== 'connected' ? `is-${connPhase}` : ''}`}
                      >
                        {connPhase !== 'connected' && (
                          <span
                            className={`voice-avatar-connecting-ring ${connPhase}`}
                            aria-hidden="true"
                          />
                        )}
                        <AvatarMark
                          name={p.displayName}
                          crystalSeed={p.crystalSeed}
                          avatarUrl={p.avatarUrl}
                          size={72}
                          ringColor={p.speaking && !p.muted ? 'var(--gold-hover)' : undefined}
                        />
                        {connPhase !== 'connected' && (
                          <span
                            className={`voice-connecting-dots floating ${connPhase}`}
                            title={
                              connPhase === 'reconnecting'
                                ? locale === 'en'
                                  ? 'Reconnecting'
                                  : 'Переподключение'
                                : locale === 'en'
                                  ? 'Connecting'
                                  : 'Подключение'
                            }
                          >
                            <span />
                            <span />
                            <span />
                          </span>
                        )}
                      </div>
                    )}

                    {/* Top-right opt-in Music Share badge on participant's tile (like Stream Watch!) */}
                    {peerHasMusic && (
                      <div className="voice-card-top-overlay right-align">
                        {p.isSelf ? (
                          <button
                            type="button"
                            className="voice-tile-music-pill active"
                            onClick={(e) => {
                              e.stopPropagation();
                              setSelectedDrawerHostId(selfRuneId);
                              setShowMusicPanel(true);
                            }}
                            title={peerMusic?.current?.title}
                          >
                            <AudioLines size={12} />
                            <span>{locale === 'en' ? 'Sharing music' : 'Музыка'}</span>
                          </button>
                        ) : isListeningThisPeer ? (
                          <button
                            type="button"
                            className="voice-tile-music-pill active"
                            onClick={(e) => {
                              e.stopPropagation();
                              setSelectedDrawerHostId(p.id);
                              setShowMusicPanel(true);
                            }}
                            title={peerMusic?.current?.title}
                          >
                            <AudioLines size={12} />
                            <span>{locale === 'en' ? 'Listening' : 'Слушаю'}</span>
                          </button>
                        ) : (
                          <button
                            type="button"
                            className="voice-tile-music-pill"
                            onClick={(e) => {
                              e.stopPropagation();
                              onListenMusicHost(p.id);
                              setSelectedDrawerHostId(p.id);
                            }}
                            title={`${locale === 'en' ? 'Listen to' : 'Слушать'} ${peerMusic?.current?.title ?? ''}`}
                          >
                            <Headphones size={12} />
                            <span>{locale === 'en' ? 'Listen' : 'Слушать'}</span>
                          </button>
                        )}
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

                      {(p.deafened || p.muted) && (
                        <span className="voice-full-status-pills">
                          {p.deafened ? (
                            <span
                              className="voice-status-icon-pill danger"
                              title={locale === 'en' ? 'Deafened' : 'Звук выключен'}
                            >
                              <HeadphoneOff size={12.5} />
                            </span>
                          ) : (
                            <span
                              className="voice-status-icon-pill muted"
                              title={locale === 'en' ? 'Muted' : 'Микрофон выключен'}
                            >
                              <MicOff size={12.5} />
                            </span>
                          )}
                        </span>
                      )}
                    </div>

                    {isVolOpen && (
                      <div
                        className="voice-full-volume-popover"
                        onClick={(e) => e.stopPropagation()}
                      >
                        <Volume2 size={12} color="var(--gold-hover)" />
                        <span>{vol}%</span>
                        <input
                          type="range"
                          min={0}
                          max={200}
                          step={5}
                          value={vol}
                          style={{ '--slider-pct': `${Math.min(100, vol / 2)}%` } as React.CSSProperties}
                          onChange={(e) => onSetPeerVolume(p.id, Number(e.target.value))}
                          className="rune-slider"
                        />
                      </div>
                    )}
                  </div>
                );
              })}

              {/* Per-Participant Group Ringing Cards (independent per member while others connect/decline!) */}
              {activeRingingPeers.map((rp) => (
                <div
                  key={`ring:${rp.peerId}`}
                  className="voice-full-card voice-ringing-tile"
                >
                  {onCancelRingingPeer && (
                    <div className="voice-card-top-overlay right-align">
                      <button
                        type="button"
                        className="voice-focus-action-btn"
                        onClick={(e) => {
                          e.stopPropagation();
                          onCancelRingingPeer(rp.peerId);
                        }}
                        title={
                          locale === 'en'
                            ? `Stop calling ${rp.displayName}`
                            : `Отменить вызов: ${rp.displayName}`
                        }
                      >
                        <X size={12.5} />
                      </button>
                    </div>
                  )}

                  <div className="voice-ringing-tile-avatar-wrap">
                    <span className="voice-ringing-pulse" aria-hidden="true" />
                    <span className="voice-ringing-pulse delay" aria-hidden="true" />
                    <AvatarMark
                      name={rp.displayName}
                      crystalSeed={rp.crystalSeed}
                      avatarUrl={rp.avatarUrl}
                      size={72}
                      ringColor="var(--gold-hover)"
                    />
                  </div>

                  <div className="voice-ringing-tile-status">
                    <span className="voice-ringing-badge">
                      {locale === 'en' ? 'Calling…' : 'Вызов…'}
                    </span>
                    <span className="voice-ringing-clock">
                      {formatRingElapsed(rp.startedAt, ringNow)}
                    </span>
                  </div>

                  <div className="voice-full-card-footer">
                    <span className="voice-full-name-pill">
                      <span>{rp.displayName}</span>
                    </span>
                  </div>
                </div>
              ))}

              {/* Companion Invite Card when sitting alone in a Guild Voice Channel */}
              {isGuildVoiceChannel &&
                participants.length === 1 &&
                activeRingingPeers.length === 0 &&
                !hasScreenCards && (
                <div className="voice-full-card voice-full-invite-card">
                  <UserPlus size={22} color="var(--text-muted)" strokeWidth={1.5} />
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
                    <UserPlus size={14} color="var(--gold-hover)" style={{ flexShrink: 0 }} />
                    <span>{locale === 'en' ? 'Invite' : 'Пригласить'}</span>
                  </button>
                </div>
              )}
            </div>
          )}
        </div>

        {/* Animated Right-Side Music Drawer (Desktop) / Bottom Sheet (Mobile) — always mounted for smooth open/close! */}
        {!outgoingCall && (
          <>
            <div
              className={`voice-music-sheet-backdrop ${showMusicPanel ? 'open' : ''}`}
              onClick={() => setShowMusicPanel(false)}
              aria-hidden={!showMusicPanel}
            />
            <aside
              ref={musicPanelRef}
              className={`voice-music-drawer right-side ${showMusicPanel ? 'open' : ''} ${
                musicDragOver ? 'drag-over' : ''
              }`}
              style={
                showMusicPanel && sheetDragY > 0
                  ? { transform: `translateY(${sheetDragY}px)`, transition: 'none' }
                  : undefined
              }
              aria-hidden={!showMusicPanel}
              onDragOver={(e) => {
                if (!isViewingSelfStream) return;
                e.preventDefault();
                setMusicDragOver(true);
              }}
              onDragLeave={() => setMusicDragOver(false)}
              onDrop={(e) => {
                e.preventDefault();
                setMusicDragOver(false);
                if (!isViewingSelfStream) return;
                handleAudioFileList(e.dataTransfer.files);
              }}
            >
              {/* Mobile Swipe-Down Handle */}
              <div
                className="voice-music-sheet-handle-zone"
                onTouchStart={(e) => {
                  sheetTouchStartYRef.current = e.touches[0]?.clientY ?? null;
                }}
                onTouchMove={(e) => {
                  if (sheetTouchStartYRef.current === null) return;
                  const dy = (e.touches[0]?.clientY ?? 0) - sheetTouchStartYRef.current;
                  setSheetDragY(Math.max(0, dy));
                }}
                onTouchEnd={() => {
                  if (sheetDragY > 64) {
                    setShowMusicPanel(false);
                  }
                  setSheetDragY(0);
                  sheetTouchStartYRef.current = null;
                }}
                onClick={() => setShowMusicPanel(false)}
              >
                <span className="voice-music-sheet-handle" />
              </div>

              <div className="ytm-drawer-head">
                <div className="ytm-drawer-title-wrap">
                  <AudioLines size={15} color="var(--gold-hover)" />
                  <span className="ytm-drawer-title">
                    {locale === 'en' ? 'Music' : 'Музыка'}
                  </span>
                </div>
                <div className="ytm-drawer-head-actions">
                  {isViewingSelfStream && (
                    <button
                      type="button"
                      className={`ytm-perm-btn compact ${musicAllowEveryone ? 'active' : ''}`}
                      onClick={onMusicToggleAllowEveryone}
                      title={
                        locale === 'en'
                          ? 'Who can control your music queue'
                          : 'Кто может управлять вашей очередью'
                      }
                    >
                      {musicAllowEveryone ? <Unlock size={12} /> : <Lock size={12} />}
                      <span>
                        {musicAllowEveryone
                          ? locale === 'en'
                            ? 'All'
                            : 'Все'
                          : locale === 'en'
                            ? 'Only me'
                            : 'Только я'}
                      </span>
                    </button>
                  )}
                  <button
                    type="button"
                    className="ytm-icon-btn"
                    onClick={() => setShowMusicPanel(false)}
                    aria-label={locale === 'en' ? 'Close music panel' : 'Свернуть панель'}
                    title={locale === 'en' ? 'Collapse' : 'Свернуть'}
                  >
                    <X size={15} />
                  </button>
                </div>
              </div>

              {/* Multi-Host Stream Switcher: lets multiple users broadcast music & lets listeners pick any stream! */}
              {activeRemoteSessions.length > 0 && (
                <div className="ytm-host-tabs">
                  <button
                    type="button"
                    className={`ytm-host-tab ${isViewingSelfStream ? 'active' : ''}`}
                    onClick={() => setSelectedDrawerHostId(selfRuneId)}
                  >
                    <Radio size={12} />
                    <span>
                      {localMusicState?.current
                        ? locale === 'en'
                          ? 'My stream'
                          : 'Моя музыка'
                        : locale === 'en'
                          ? 'Start mine'
                          : 'Запустить свою'}
                    </span>
                  </button>
                  {activeRemoteSessions.map((sess) => {
                    const isTabActive = viewedHostId === sess.hostPeerId;
                    const isListening = listenedMusicHostId === sess.hostPeerId;
                    return (
                      <button
                        key={sess.hostPeerId}
                        type="button"
                        className={`ytm-host-tab ${isTabActive ? 'active' : ''} ${
                          isListening ? 'listening' : ''
                        }`}
                        onClick={() => setSelectedDrawerHostId(sess.hostPeerId)}
                      >
                        <Headphones size={12} />
                        <span>{sess.hostDisplayName}</span>
                      </button>
                    );
                  })}
                </div>
              )}

              {/* Opt-In Listen / Disconnect Banner for Remote Music Streams */}
              {!isViewingSelfStream && viewedSession && (
                <div className={`ytm-listen-banner ${isListeningViewedRemote ? 'active' : ''}`}>
                  <div className="ytm-listen-banner-copy">
                    <div className="ytm-listen-banner-title">
                      {isListeningViewedRemote
                        ? locale === 'en'
                          ? `Listening to ${viewedSession.hostDisplayName}`
                          : `Вы слушаете ${viewedSession.hostDisplayName}`
                        : locale === 'en'
                          ? `${viewedSession.hostDisplayName} is sharing music`
                          : `${viewedSession.hostDisplayName} транслирует музыку`}
                    </div>
                  </div>
                  {isListeningViewedRemote ? (
                    <button
                      type="button"
                      className="btn-ghost ytm-listen-btn danger"
                      onClick={() => onListenMusicHost(null)}
                    >
                      <VolumeX size={13} />
                      <span>{locale === 'en' ? 'Leave' : 'Отключиться'}</span>
                    </button>
                  ) : (
                    <button
                      type="button"
                      className="btn-primary ytm-listen-btn"
                      onClick={() => onListenMusicHost(viewedHostId)}
                    >
                      <Headphones size={13} />
                      <span>{locale === 'en' ? 'Listen' : 'Слушать'}</span>
                    </button>
                  )}
                </div>
              )}

              {/* Compact Now-Playing Hero */}
              {viewedTrack && (
                <div className="ytm-hero">
                  <div className="ytm-hero-top">
                    <div className="ytm-hero-art">
                      {viewedTrack.thumbnailUrl ? (
                        <img src={viewedTrack.thumbnailUrl} alt="" />
                      ) : (
                        <Music size={22} color="var(--gold-hover)" />
                      )}
                    </div>
                    <div className="ytm-hero-meta">
                      <div className="ytm-hero-title">{viewedTrack.title}</div>
                      <div className="ytm-hero-sub">{viewedTrack.author}</div>
                    </div>
                  </div>

                  <LiveMusicEqualizer
                    playing={Boolean(
                      viewedSession?.playing &&
                        !viewedSession?.loading &&
                        (isViewingSelfStream || isListeningViewedRemote),
                    )}
                    barCount={24}
                    variant="panel"
                    getBars={(c) => getMusicEqBars(viewedHostId, c)}
                  />

                  <div className="ytm-seek-block">
                    <input
                      type="range"
                      className="rune-slider ytm-seek-slider"
                      min={0}
                      max={Math.max(1, viewedTrack.durationSec || Math.ceil(viewedPosSec) || 1)}
                      step={1}
                      value={Math.min(
                        Math.max(1, viewedTrack.durationSec || Math.ceil(viewedPosSec) || 1),
                        Math.floor(viewedPosSec),
                      )}
                      style={{ '--slider-pct': `${viewedProgressPct}%` } as React.CSSProperties}
                      disabled={
                        !canControlViewed ||
                        Boolean(viewedSession?.loading) ||
                        viewedTrack.durationSec <= 0
                      }
                      onChange={(e) => onMusicSeek(viewedHostId, Number(e.target.value) * 1000)}
                      aria-label={locale === 'en' ? 'Seek track' : 'Перемотка трека'}
                    />
                    <div className="ytm-seek-times">
                      <span>
                        {viewedSession?.loading
                          ? locale === 'en'
                            ? 'Loading…'
                            : 'Загрузка…'
                          : formatTrackTime(viewedPosSec)}
                      </span>
                      <span>
                        {viewedTrack.durationSec > 0
                          ? formatTrackTime(viewedTrack.durationSec)
                          : 'LIVE'}
                      </span>
                    </div>
                  </div>

                  {canControlViewed && (
                    <div className="ytm-transport">
                      <button
                        type="button"
                        className="ytm-icon-btn"
                        onClick={() => onMusicPrevious(viewedHostId)}
                        title={locale === 'en' ? 'Previous' : 'Назад'}
                      >
                        <SkipBack size={16} />
                      </button>
                      <button
                        type="button"
                        className="ytm-play-circle"
                        onClick={() => onMusicTogglePlay(viewedHostId)}
                        title={
                          viewedSession?.loading
                            ? locale === 'en'
                              ? 'Loading (click to pause)'
                              : 'Загрузка (нажмите для паузы)'
                            : viewedSession?.playing
                              ? locale === 'en'
                                ? 'Pause'
                                : 'Пауза'
                              : locale === 'en'
                                ? 'Play'
                                : 'Воспроизвести'
                        }
                      >
                        {viewedSession?.loading ? (
                          <Loader2 size={17} className="spin" />
                        ) : viewedSession?.playing ? (
                          <Pause size={17} />
                        ) : (
                          <Play size={17} />
                        )}
                      </button>
                      <button
                        type="button"
                        className="ytm-icon-btn"
                        disabled={(viewedSession?.queue.length ?? 0) <= 1}
                        onClick={() => onMusicNext(viewedHostId)}
                        title={locale === 'en' ? 'Next' : 'Далее'}
                      >
                        <SkipForward size={16} />
                      </button>
                    </div>
                  )}

                  {(isViewingSelfStream || isListeningViewedRemote) &&
                    renderVolumeControls(false, isListeningViewedRemote)}
                </div>
              )}

              {musicError && (
                <div className="voice-music-error">
                  <AlertTriangle size={13} style={{ flexShrink: 0 }} />
                  <span>{musicError}</span>
                </div>
              )}

              {renderQueueBlock()}
            </aside>
          </>
        )}
      </div>

      {/* Add-to-Queue Modal Dialog (YouTube link or Local audio file) */}
      {showAddTrackModal && (
        <div
          className="modal-backdrop ytm-add-modal-backdrop"
          onClick={() => setShowAddTrackModal(false)}
        >
          <div
            className="modal-card ytm-add-modal"
            onClick={(e) => e.stopPropagation()}
            role="dialog"
            aria-modal="true"
            aria-label={locale === 'en' ? 'Add to queue' : 'Добавить в очередь'}
          >
            <div className="modal-head">
              <div style={{ display: 'flex', alignItems: 'center', gap: 8 }}>
                <AudioLines size={16} color="var(--gold-hover)" />
                <h3 style={{ margin: 0, fontSize: 15, color: 'var(--text-strong)' }}>
                  {locale === 'en' ? 'Add to queue' : 'Добавить в очередь'}
                </h3>
              </div>
              <button
                type="button"
                className="icon-btn"
                onClick={() => setShowAddTrackModal(false)}
              >
                <X size={15} />
              </button>
            </div>

            <div className="ytm-add-modal-body">
              <div className="ytm-add-option-block">
                <div className="ytm-add-option-label">
                  {locale === 'en' ? 'YouTube link' : 'Ссылка YouTube'}
                </div>
                <form className="ytm-url-row" onSubmit={handleSubmitMusicUrl}>
                  <input
                    type="url"
                    className="field-input ytm-url-input"
                    autoFocus
                    value={musicUrlInput}
                    onChange={(e) => setMusicUrlInput(e.target.value)}
                    placeholder="https://youtube.com/watch?v=…"
                  />
                  <button
                    type="submit"
                    className="btn-primary ytm-url-add-btn"
                    disabled={!musicUrlInput.trim()}
                  >
                    <Plus size={15} />
                    <span>{locale === 'en' ? 'Add' : 'Добавить'}</span>
                  </button>
                </form>

                {isViewingSelfStream && youtubePlugin && !youtubePlugin.installed && (
                  <div className="ytm-plugin-card" style={{ marginTop: 10 }}>
                    <div className="ytm-plugin-copy">
                      <div className="ytm-plugin-title">
                        {locale === 'en'
                          ? `YouTube plugin (${youtubePlugin.engine})`
                          : `Плагин YouTube (${youtubePlugin.engine})`}
                      </div>
                      <div className="ytm-plugin-desc">
                        {youtubePlugin.platform === 'android'
                          ? locale === 'en'
                            ? 'Android uses NewPipeExtractor. Listeners need zero plugins.'
                            : 'На Android используется NewPipeExtractor. Слушателям плагин не нужен.'
                          : locale === 'en'
                            ? 'Desktop uses yt-dlp. Listeners need zero plugins.'
                            : 'На Desktop используется yt-dlp. Слушателям плагин не нужен.'}
                      </div>
                    </div>
                    <button
                      type="button"
                      className="btn-primary ytm-plugin-btn"
                      disabled={pluginBusy}
                      onClick={onInstallYoutubePlugin}
                    >
                      {pluginBusy ? <Loader2 size={13} className="spin" /> : <Plus size={13} />}
                      <span>
                        {pluginBusy
                          ? locale === 'en'
                            ? 'Installing…'
                            : 'Установка…'
                          : locale === 'en'
                            ? 'Install'
                            : 'Установить'}
                      </span>
                    </button>
                  </div>
                )}
              </div>

              {isViewingSelfStream && (
                <>
                  <div className="ytm-modal-divider">
                    <span>{locale === 'en' ? 'or' : 'или'}</span>
                  </div>
                  <div className="ytm-add-option-block">
                    <input
                      ref={musicFileInputRef}
                      type="file"
                      accept="audio/*,.mp3,.flac,.ogg,.opus,.wav,.m4a"
                      multiple
                      hidden
                      onChange={(e) => {
                        handleAudioFileList(e.target.files);
                        e.target.value = '';
                      }}
                    />
                    <button
                      type="button"
                      className="btn-ghost ytm-modal-file-btn"
                      onClick={() => musicFileInputRef.current?.click()}
                    >
                      <Upload size={15} color="var(--gold-hover)" />
                      <span>
                        {locale === 'en'
                          ? 'Choose audio files from device (MP3, FLAC, WAV, M4A)'
                          : 'Выбрать аудиофайлы с устройства (MP3, FLAC, WAV, M4A)'}
                      </span>
                    </button>
                  </div>
                </>
              )}
            </div>
          </div>
        </div>
      )}

      {/* YouTube Music–style Collapsed Mini-Player Bar (shown when hosting OR actively listening) */}
      {!outgoingCall && audibleTrack && (
        <div className="ytm-minibar">
          <div className="ytm-minibar-progress-track">
            <div className="ytm-minibar-progress-fill" style={{ width: `${audibleProgressPct}%` }} />
            {audibleCanControl && audibleTrack.durationSec > 0 && (
              <input
                type="range"
                className="ytm-minibar-progress-input"
                min={0}
                max={audibleTrack.durationSec}
                step={1}
                value={Math.min(audibleTrack.durationSec, Math.floor(audiblePosSec))}
                onChange={(e) => onMusicSeek(audibleHostId, Number(e.target.value) * 1000)}
                aria-label={locale === 'en' ? 'Seek track' : 'Перемотка трека'}
              />
            )}
          </div>

          <div className="ytm-minibar-inner">
            <button
              type="button"
              className="ytm-minibar-info"
              onClick={() => {
                setSelectedDrawerHostId(audibleHostId);
                setShowMusicPanel((v) => !v);
              }}
              title={
                showMusicPanel
                  ? locale === 'en'
                    ? 'Collapse music panel'
                    : 'Свернуть панель'
                  : locale === 'en'
                    ? 'Expand music player & queue'
                    : 'Развернуть плеер и очередь'
              }
            >
              <div className="ytm-minibar-art">
                {audibleTrack.thumbnailUrl ? (
                  <img src={audibleTrack.thumbnailUrl} alt="" />
                ) : (
                  <Music size={14} color="var(--gold-hover)" />
                )}
              </div>
              <LiveMusicEqualizer
                playing={Boolean(audibleSession?.playing && !audibleSession?.loading)}
                barCount={4}
                variant="compact"
                getBars={(c) => getMusicEqBars(audibleHostId, c)}
              />
              <div className="ytm-minibar-text">
                <div className="ytm-minibar-title">{audibleTrack.title}</div>
                <div className="ytm-minibar-sub">
                  {audibleSession?.loading
                    ? `${audibleTrack.author} · ${locale === 'en' ? 'Loading…' : 'Загрузка…'}`
                    : `${audibleTrack.author} · ${formatTrackTime(audiblePosSec)}${
                        audibleTrack.durationSec > 0
                          ? ` / ${formatTrackTime(audibleTrack.durationSec)}`
                          : ''
                      }`}
                </div>
              </div>
            </button>

            {audibleCanControl && (
              <div className="ytm-minibar-controls">
                <button
                  type="button"
                  className="ytm-icon-btn desktop-only-btn"
                  onClick={() => onMusicPrevious(audibleHostId)}
                  title={locale === 'en' ? 'Previous' : 'Назад'}
                >
                  <SkipBack size={14} />
                </button>
                <button
                  type="button"
                  className="ytm-play-circle small"
                  onClick={() => onMusicTogglePlay(audibleHostId)}
                  title={
                    audibleSession?.loading
                      ? locale === 'en'
                        ? 'Loading (click to pause)'
                        : 'Загрузка (нажмите для паузы)'
                      : audibleSession?.playing
                        ? locale === 'en'
                          ? 'Pause'
                          : 'Пауза'
                        : locale === 'en'
                          ? 'Play'
                          : 'Воспроизвести'
                  }
                >
                  {audibleSession?.loading ? (
                    <Loader2 size={13.5} className="spin" />
                  ) : audibleSession?.playing ? (
                    <Pause size={13.5} />
                  ) : (
                    <Play size={13.5} />
                  )}
                </button>
                {(audibleSession?.queue.length ?? 0) > 1 && (
                  <button
                    type="button"
                    className="ytm-icon-btn"
                    onClick={() => onMusicNext(audibleHostId)}
                    title={locale === 'en' ? 'Next' : 'Далее'}
                  >
                    <SkipForward size={14} />
                  </button>
                )}
              </div>
            )}

            <div className="ytm-minibar-right">
              {renderVolumeControls(true, !audibleIsLocal)}
              {!audibleIsLocal && (
                <button
                  type="button"
                  className="ytm-icon-btn muted"
                  onClick={() => onListenMusicHost(null)}
                  title={locale === 'en' ? 'Stop listening' : 'Отключиться от музыки'}
                >
                  <X size={14} />
                </button>
              )}
              <button
                type="button"
                className="ytm-icon-btn"
                onClick={() => {
                  setSelectedDrawerHostId(audibleHostId);
                  setShowMusicPanel((v) => !v);
                }}
                aria-label={
                  showMusicPanel
                    ? locale === 'en'
                      ? 'Collapse music panel'
                      : 'Свернуть панель музыки'
                    : locale === 'en'
                      ? 'Expand music panel'
                      : 'Развернуть панель музыки'
                }
              >
                {showMusicPanel ? <ChevronDown size={15} /> : <ChevronUp size={15} />}
              </button>
            </div>
          </div>
        </div>
      )}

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
              <button
                type="button"
                className={`voice-dock-btn ${
                  showMusicPanel || Boolean(localMusicState?.current) || Boolean(listenedMusicHostId)
                    ? 'active-gold'
                    : ''
                }`}
                onClick={handleDockMusicClick}
                title={
                  localMusicState?.current && !showMusicPanel && !listenedMusicHostId
                    ? locale === 'en'
                      ? 'Stop audio sharing'
                      : 'Остановить трансляцию музыки'
                    : locale === 'en'
                      ? 'Music queue & streams'
                      : 'Музыка и очередь'
                }
              >
                <Music size={17} />
              </button>
            </div>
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

        <div className="voice-dock-side right" style={{ gap: 6 }}>
          {!outgoingCall && (
            <>
              <button
                type="button"
                className="voice-dock-icon-btn"
                onClick={onShowChat}
                title={locale === 'en' ? 'Show chat' : 'Показать чат'}
              >
                <MessageSquare size={15.5} />
              </button>
              <button
                type="button"
                className={`voice-dock-icon-btn desktop-only-btn ${isStageFullscreen ? 'active-gold' : ''}`}
                onClick={onToggleStageFullscreen}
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
            </>
          )}
        </div>
      </footer>
    </section>
  );
};
