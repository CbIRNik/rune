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
  musicState: MusicRoomState | null;
  isMusicHost: boolean;
  musicAllowEveryone: boolean;
  musicVolume: number;
  musicMuted: boolean;
  musicSyncHostVolume: boolean;
  musicResolving: boolean;
  musicError: string | null;
  youtubePlugin: PluginStatusWire | null;
  pluginBusy: boolean;
  onInstallYoutubePlugin: () => void;
  onAddMusicUrl: (url: string) => void;
  onAddLocalAudioFiles: (files: File[]) => void;
  onMusicTogglePlay: () => void;
  onMusicSeek: (positionMs: number) => void;
  onMusicNext: () => void;
  onMusicPrevious: () => void;
  onMusicStop: () => void;
  onMusicRemoveQueueItem: (trackId: string) => void;
  onMusicReorderQueue: (fromIndex: number, toIndex: number) => void;
  onMusicPlayQueueItem: (trackId: string) => void;
  onMusicToggleAllowEveryone: () => void;
  onSetMusicVolume: (volume: number) => void;
  onToggleMusicMute: () => void;
  onToggleSyncHostVolume: () => void;
  getMusicEqBars: (barCount: number) => number[];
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
  variant: 'compact' | 'panel' | 'stage';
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
      if (ts - lastFrameRef.current >= 42) {
        lastFrameRef.current = ts;
        const raw = getBars(barCount);
        const energy = raw.reduce((acc, v) => acc + v, 0);
        if (energy > 0.02) {
          setLevels(raw.map((v) => Math.max(0.08, Math.min(1, v))));
        } else {
          // Gentle organic motion when stream is silent/warming up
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
  musicState,
  isMusicHost,
  musicAllowEveryone,
  musicVolume,
  musicMuted,
  musicSyncHostVolume,
  musicResolving,
  musicError,
  youtubePlugin,
  pluginBusy,
  onInstallYoutubePlugin,
  onAddMusicUrl,
  onAddLocalAudioFiles,
  onMusicTogglePlay,
  onMusicSeek,
  onMusicNext,
  onMusicPrevious,
  onMusicStop,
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
  onSetPeerVolume,
  onInviteToCall,
}) => {
  const { locale } = useI18n();
  const [showInvitePopover, setShowInvitePopover] = useState(false);
  const [volumeOpenId, setVolumeOpenId] = useState<string | null>(null);
  const [focusedFeedKey, setFocusedFeedKey] = useState<string | null>(null);
  const [hideLocalScreenPreview, setHideLocalScreenPreview] = useState(false);
  const [isStageFullscreen, setIsStageFullscreen] = useState(false);
  const [showMusicPanel, setShowMusicPanel] = useState(false);
  const [musicStageExpanded, setMusicStageExpanded] = useState(false);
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

  useEffect(() => {
    if (!musicState?.current) {
      setMusicStageExpanded(false);
    }
  }, [musicState?.current]);

  useEffect(() => {
    if (!musicState?.current || !musicState.playing) return;
    setMusicClockNow(Date.now());
    const timer = window.setInterval(() => setMusicClockNow(Date.now()), 500);
    return () => window.clearInterval(timer);
  }, [musicState?.current, musicState?.playing]);

  const currentTrack = musicState?.current ?? null;
  const canControlMusic = Boolean(
    !musicState || isMusicHost || musicState.allowEveryoneControl,
  );
  const livePositionSec = useMemo(() => {
    if (!musicState?.current) return 0;
    const baseMs = musicState.positionMs;
    const elapsedMs = musicState.playing
      ? Math.max(0, musicClockNow - musicState.updatedAtMs)
      : 0;
    const rawSec = (baseMs + elapsedMs) / 1000;
    const dur = musicState.current.durationSec;
    return dur > 0 ? Math.min(dur, rawSec) : rawSec;
  }, [musicClockNow, musicState]);

  const progressPct = useMemo(() => {
    if (!currentTrack || currentTrack.durationSec <= 0) return 0;
    return Math.max(0, Math.min(100, (livePositionSec / currentTrack.durationSec) * 100));
  }, [currentTrack, livePositionSec]);

  const effectiveVolPct = musicMuted ? 0 : musicVolume;

  const handleSubmitMusicUrl = (e?: React.FormEvent) => {
    e?.preventDefault();
    const trimmed = musicUrlInput.trim();
    if (!trimmed || musicResolving) return;
    onAddMusicUrl(trimmed);
    setMusicUrlInput('');
  };

  const handleAudioFileList = (files: FileList | null) => {
    if (!files || files.length === 0) return;
    const picked = Array.from(files);
    if (picked.length > 0) {
      onAddLocalAudioFiles(picked);
    }
  };

  const handleDockMusicClick = () => {
    if (isMusicHost && currentTrack) {
      // Host clicking Music in the dock stops audio sharing cleanly (like Camera/Screen Share)
      setShowMusicPanel(false);
      setMusicStageExpanded(false);
      onMusicStop();
      return;
    }
    // Starting a new session (or listener opening queue): toggle Music panel
    setShowMusicPanel((v) => !v);
  };

  const renderQueueBlock = () => (
    <div className="ytm-queue">
      <div className="ytm-queue-head">
        <span>
          {locale === 'en' ? 'Up next' : 'Далее'}
          {musicState && musicState.queue.length > 0 ? ` · ${musicState.queue.length}` : ''}
        </span>
      </div>

      {!musicState || musicState.queue.length === 0 ? (
        <div className="ytm-queue-empty">
          {locale === 'en'
            ? 'Queue is empty — paste a YouTube link or add an audio file.'
            : 'Очередь пуста — вставьте ссылку YouTube или выберите аудиофайл.'}
        </div>
      ) : (
        <div className="ytm-queue-list">
          {musicState.queue.map((tr, idx) => (
            <div
              key={tr.id}
              className={`ytm-queue-item ${
                dragOverQueueIdx === idx && dragQueueIdx !== idx ? 'drop-target' : ''
              } ${dragQueueIdx === idx ? 'dragging' : ''}`}
              draggable={canControlMusic}
              onDragStart={() => setDragQueueIdx(idx)}
              onDragOver={(e) => {
                if (!canControlMusic || dragQueueIdx === null) return;
                e.preventDefault();
                setDragOverQueueIdx(idx);
              }}
              onDragLeave={() => {
                if (dragOverQueueIdx === idx) setDragOverQueueIdx(null);
              }}
              onDrop={(e) => {
                e.preventDefault();
                if (canControlMusic && dragQueueIdx !== null && dragQueueIdx !== idx) {
                  onMusicReorderQueue(dragQueueIdx, idx);
                }
                setDragQueueIdx(null);
                setDragOverQueueIdx(null);
              }}
              onDragEnd={() => {
                setDragQueueIdx(null);
                setDragOverQueueIdx(null);
              }}
            >
              {canControlMusic && (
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
                disabled={!canControlMusic}
                onClick={() => canControlMusic && onMusicPlayQueueItem(tr.id)}
                title={canControlMusic ? (locale === 'en' ? 'Play now' : 'Включить сейчас') : tr.title}
              >
                <div className="ytm-queue-thumb">
                  {tr.thumbnailUrl ? (
                    <img src={tr.thumbnailUrl} alt="" />
                  ) : (
                    <Music size={13} color="var(--text-muted)" />
                  )}
                </div>
                <div className="ytm-queue-meta">
                  <span className="ytm-queue-title">{tr.title}</span>
                  <span className="ytm-queue-sub">
                    {tr.author}
                    {tr.durationSec > 0 ? ` · ${formatTrackTime(tr.durationSec)}` : ''}
                  </span>
                </div>
              </button>

              {canControlMusic && (
                <div className="ytm-queue-actions">
                  {idx > 0 && (
                    <button
                      type="button"
                      className="ytm-queue-icon-btn"
                      onClick={() => onMusicReorderQueue(idx, idx - 1)}
                      title={locale === 'en' ? 'Move up' : 'Выше'}
                    >
                      <ArrowUp size={12} />
                    </button>
                  )}
                  {idx < musicState.queue.length - 1 && (
                    <button
                      type="button"
                      className="ytm-queue-icon-btn"
                      onClick={() => onMusicReorderQueue(idx, idx + 1)}
                      title={locale === 'en' ? 'Move down' : 'Ниже'}
                    >
                      <ArrowDown size={12} />
                    </button>
                  )}
                  <button
                    type="button"
                    className="ytm-queue-icon-btn danger"
                    onClick={() => onMusicRemoveQueueItem(tr.id)}
                    title={locale === 'en' ? 'Remove from queue' : 'Удалить из очереди'}
                  >
                    <Trash2 size={12} />
                  </button>
                </div>
              )}
            </div>
          ))}
        </div>
      )}
    </div>
  );

  const renderAddTrackControls = () => {
    if (!canControlMusic && musicState) {
      return (
        <div className="ytm-readonly-note">
          <Lock size={13} color="var(--gold-hover)" style={{ flexShrink: 0, marginTop: 1 }} />
          <span>
            {locale === 'en'
              ? `Hosted by ${musicState.hostDisplayName}. Only the host can edit the queue right now.`
              : `Ведущий: ${musicState.hostDisplayName}. Сейчас управлять очередью может только хост.`}
          </span>
        </div>
      );
    }

    return (
      <div className="ytm-add-section">
        <form className="ytm-url-row" onSubmit={handleSubmitMusicUrl}>
          <input
            type="url"
            className="field-input ytm-url-input"
            value={musicUrlInput}
            onChange={(e) => setMusicUrlInput(e.target.value)}
            placeholder={
              locale === 'en'
                ? 'YouTube link…'
                : 'Ссылка YouTube…'
            }
            disabled={musicResolving}
          />
          <button
            type="submit"
            className="btn-primary ytm-url-add-btn"
            disabled={!musicUrlInput.trim() || musicResolving}
            title={locale === 'en' ? 'Add to queue' : 'Добавить в очередь'}
          >
            {musicResolving ? <Loader2 size={14} className="spin" /> : <Plus size={15} />}
          </button>
        </form>

        {isMusicHost && youtubePlugin && !youtubePlugin.installed && (
          <div className="ytm-plugin-card">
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
                    ? 'Desktop uses yt-dlp (no Python). Listeners need zero plugins.'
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

        {isMusicHost && (
          <div className="ytm-host-row">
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
              className="btn-ghost ytm-file-btn"
              onClick={() => musicFileInputRef.current?.click()}
            >
              <Upload size={13} color="var(--gold-hover)" />
              <span>{locale === 'en' ? 'Local file' : 'Файл с устройства'}</span>
            </button>

            <button
              type="button"
              className={`ytm-perm-btn ${musicAllowEveryone ? 'active' : ''}`}
              onClick={onMusicToggleAllowEveryone}
              title={
                locale === 'en'
                  ? 'Who can control playback & queue'
                  : 'Кто может управлять очередью'
              }
            >
              {musicAllowEveryone ? <Unlock size={12.5} /> : <Lock size={12.5} />}
              <span>
                {musicAllowEveryone
                  ? locale === 'en'
                    ? 'Everyone'
                    : 'Все'
                  : locale === 'en'
                    ? 'Host only'
                    : 'Только я'}
              </span>
            </button>
          </div>
        )}
      </div>
    );
  };

  const renderVolumeControls = (compact = false) => (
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
      {!isMusicHost && musicState && (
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
  const watchedSet = useMemo(() => new Set(watchedStreamPeerIds), [watchedStreamPeerIds]);

  // Remote peers who currently have an active screen share (opt-in separate Discord-style window)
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

  // Build unified list of ALL live video feeds currently being watched/displayed (screens + cameras)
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

  // If the currently focused stream stopped, return cleanly to Room Grid
  useEffect(() => {
    if (focusedFeedKey && !allFeeds.some((f) => f.key === focusedFeedKey)) {
      setFocusedFeedKey(null);
    }
  }, [allFeeds, focusedFeedKey]);

  const focusedFeed = focusedFeedKey
    ? (allFeeds.find((f) => f.key === focusedFeedKey) ?? null)
    : null;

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
    setIsStageFullscreen(true);
    void requestElementFullscreen(
      stageRootRef.current as
        | (HTMLElement & { webkitRequestFullscreen?: () => Promise<void> | void })
        | null,
    );
  };

  const getParticipantCameraFeed = (p: VoiceStageParticipant): StageFeed | null => {
    const key = p.isSelf ? 'local:camera' : `remote:${p.id}:camera`;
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

  const hasScreenCards =
    remoteScreenBroadcasters.length > 0 || hasLiveVideoTrack(localScreenStream);
  const participantGridMode =
    participants.length === 1 && !hasScreenCards && !isGuildVoiceChannel
      ? 'single-card'
      : participants.length <= 2
        ? 'two-up'
        : 'multi-grid';

  return (
    <section
      ref={stageRootRef}
      className={`voice-full-room ${isStageFullscreen ? 'stage-fullscreen' : ''}`}
      onClick={() => onUnlockAudio()}
    >
      {/* Minimal Top Bar (Discord / Element Call style: room title + member count only) */}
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
      </header>

      {/* Main Stage Body: Optional Left Music Sidebar (Desktop) / Bottom Sheet (Mobile) + Center Stage */}
      <div className="voice-stage-body">
        {!outgoingCall && showMusicPanel && !musicStageExpanded && (
          <>
            <div
              className="voice-music-sheet-backdrop"
              onClick={() => setShowMusicPanel(false)}
              aria-hidden="true"
            />
            <aside
              ref={musicPanelRef}
              className={`voice-music-drawer ${musicDragOver ? 'drag-over' : ''}`}
              style={
                sheetDragY > 0 ? { transform: `translateY(${sheetDragY}px)` } : undefined
              }
              onDragOver={(e) => {
                if (!isMusicHost && musicState) return;
                e.preventDefault();
                setMusicDragOver(true);
              }}
              onDragLeave={() => setMusicDragOver(false)}
              onDrop={(e) => {
                e.preventDefault();
                setMusicDragOver(false);
                if (!isMusicHost && musicState) return;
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
                  {currentTrack && (
                    <button
                      type="button"
                      className="ytm-stage-btn"
                      onClick={() => {
                        setMusicStageExpanded(true);
                        setShowMusicPanel(false);
                      }}
                      title={locale === 'en' ? 'Open full music stage' : 'Открыть на сцене'}
                    >
                      <Maximize2 size={12.5} />
                      <span>{locale === 'en' ? 'Stage' : 'На сцену'}</span>
                    </button>
                  )}
                  <button
                    type="button"
                    className="ytm-icon-btn"
                    onClick={() => setShowMusicPanel(false)}
                    aria-label={locale === 'en' ? 'Collapse player' : 'Свернуть панель'}
                    title={locale === 'en' ? 'Collapse' : 'Свернуть'}
                  >
                    <ChevronDown size={16} />
                  </button>
                </div>
              </div>

              {currentTrack && (
                <div className="ytm-hero">
                  <div className="ytm-hero-top">
                    <div className="ytm-hero-art">
                      {currentTrack.thumbnailUrl ? (
                        <img src={currentTrack.thumbnailUrl} alt="" />
                      ) : (
                        <Music size={22} color="var(--gold-hover)" />
                      )}
                    </div>
                    <div className="ytm-hero-meta">
                      <div className="ytm-hero-title">{currentTrack.title}</div>
                      <div className="ytm-hero-sub">{currentTrack.author}</div>
                    </div>
                  </div>

                  <LiveMusicEqualizer
                    playing={Boolean(musicState?.playing)}
                    barCount={24}
                    variant="panel"
                    getBars={getMusicEqBars}
                  />

                  <div className="ytm-seek-block">
                    <input
                      type="range"
                      className="rune-slider ytm-seek-slider"
                      min={0}
                      max={Math.max(1, currentTrack.durationSec || Math.ceil(livePositionSec) || 1)}
                      step={1}
                      value={Math.min(
                        Math.max(1, currentTrack.durationSec || Math.ceil(livePositionSec) || 1),
                        Math.floor(livePositionSec),
                      )}
                      style={{ '--slider-pct': `${progressPct}%` } as React.CSSProperties}
                      disabled={!canControlMusic || currentTrack.durationSec <= 0}
                      onChange={(e) => onMusicSeek(Number(e.target.value) * 1000)}
                      aria-label={locale === 'en' ? 'Seek track' : 'Перемотка трека'}
                    />
                    <div className="ytm-seek-times">
                      <span>{formatTrackTime(livePositionSec)}</span>
                      <span>
                        {currentTrack.durationSec > 0
                          ? formatTrackTime(currentTrack.durationSec)
                          : 'LIVE'}
                      </span>
                    </div>
                  </div>

                  {canControlMusic && (
                    <div className="ytm-transport">
                      <button
                        type="button"
                        className="ytm-icon-btn"
                        onClick={onMusicPrevious}
                        title={locale === 'en' ? 'Previous' : 'Назад'}
                      >
                        <SkipBack size={16} />
                      </button>
                      <button
                        type="button"
                        className="ytm-play-circle"
                        onClick={onMusicTogglePlay}
                        title={
                          musicState?.playing
                            ? locale === 'en'
                              ? 'Pause'
                              : 'Пауза'
                            : locale === 'en'
                              ? 'Play'
                              : 'Воспроизвести'
                        }
                      >
                        {musicState?.playing ? <Pause size={17} /> : <Play size={17} />}
                      </button>
                      <button
                        type="button"
                        className="ytm-icon-btn"
                        disabled={(musicState?.queue.length ?? 0) === 0}
                        onClick={onMusicNext}
                        title={locale === 'en' ? 'Next' : 'Далее'}
                      >
                        <SkipForward size={16} />
                      </button>
                    </div>
                  )}

                  {renderVolumeControls(false)}
                </div>
              )}

              {renderAddTrackControls()}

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

      {/* Main Center Stage */}
      <div className="voice-full-canvas">
        {!outgoingCall && musicStageExpanded && currentTrack ? (
          <>
            {/* Variant C: Full-Stage Music Visualizer Scene (like focused stream!) */}
            <div className="voice-music-stage-shell">
              <div className="voice-focus-head">
                <div className="voice-feed-switcher">
                  <span className="ytm-stage-heading">
                    <AudioLines size={14} color="var(--gold-hover)" />
                    <span>{locale === 'en' ? 'Music Room' : 'Музыкальная сцена'}</span>
                  </span>
                </div>
                <div className="voice-focus-actions">
                  <button
                    type="button"
                    className="voice-focus-action-btn"
                    onClick={() => setMusicStageExpanded(false)}
                  >
                    <LayoutGrid size={13} />
                    <span>{locale === 'en' ? 'Participants' : 'К участникам'}</span>
                  </button>
                </div>
              </div>

              <div className="voice-music-stage-grid">
                <div className="voice-music-stage-player">
                  <div className="ytm-stage-art">
                    {currentTrack.thumbnailUrl ? (
                      <img src={currentTrack.thumbnailUrl} alt="" />
                    ) : (
                      <Music size={42} color="var(--gold-hover)" strokeWidth={1.5} />
                    )}
                  </div>
                  <div className="ytm-stage-track-meta">
                    <div className="ytm-stage-title">{currentTrack.title}</div>
                    <div className="ytm-stage-sub">
                      {currentTrack.author} · {musicState?.hostDisplayName}
                    </div>
                  </div>

                  <LiveMusicEqualizer
                    playing={Boolean(musicState?.playing)}
                    barCount={40}
                    variant="stage"
                    getBars={getMusicEqBars}
                  />

                  <div className="ytm-seek-block" style={{ width: '100%', maxWidth: 440 }}>
                    <input
                      type="range"
                      className="rune-slider ytm-seek-slider"
                      min={0}
                      max={Math.max(1, currentTrack.durationSec || Math.ceil(livePositionSec) || 1)}
                      step={1}
                      value={Math.min(
                        Math.max(1, currentTrack.durationSec || Math.ceil(livePositionSec) || 1),
                        Math.floor(livePositionSec),
                      )}
                      style={{ '--slider-pct': `${progressPct}%` } as React.CSSProperties}
                      disabled={!canControlMusic || currentTrack.durationSec <= 0}
                      onChange={(e) => onMusicSeek(Number(e.target.value) * 1000)}
                      aria-label={locale === 'en' ? 'Seek track' : 'Перемотка трека'}
                    />
                    <div className="ytm-seek-times">
                      <span>{formatTrackTime(livePositionSec)}</span>
                      <span>
                        {currentTrack.durationSec > 0
                          ? formatTrackTime(currentTrack.durationSec)
                          : 'LIVE'}
                      </span>
                    </div>
                  </div>

                  {canControlMusic && (
                    <div className="ytm-transport large">
                      <button
                        type="button"
                        className="ytm-icon-btn"
                        onClick={onMusicPrevious}
                        title={locale === 'en' ? 'Previous' : 'Назад'}
                      >
                        <SkipBack size={18} />
                      </button>
                      <button
                        type="button"
                        className="ytm-play-circle large"
                        onClick={onMusicTogglePlay}
                      >
                        {musicState?.playing ? <Pause size={20} /> : <Play size={20} />}
                      </button>
                      <button
                        type="button"
                        className="ytm-icon-btn"
                        disabled={(musicState?.queue.length ?? 0) === 0}
                        onClick={onMusicNext}
                        title={locale === 'en' ? 'Next' : 'Далее'}
                      >
                        <SkipForward size={18} />
                      </button>
                    </div>
                  )}

                  <div style={{ width: '100%', maxWidth: 320 }}>
                    {renderVolumeControls(false)}
                  </div>
                </div>

                <div className="voice-music-stage-sidebar">
                  {renderAddTrackControls()}
                  {musicError && (
                    <div className="voice-music-error">
                      <AlertTriangle size={13} style={{ flexShrink: 0 }} />
                      <span>{musicError}</span>
                    </div>
                  )}
                  {renderQueueBlock()}
                </div>
              </div>
            </div>

            {/* Compact participant filmstrip beneath Music Stage */}
            <div className="voice-full-cards-grid compact-strip">
              {participants.map((p) => (
                <div
                  key={p.id}
                  className={`voice-full-card compact ${p.speaking && !p.muted ? 'speaking' : ''}`}
                >
                  <div
                    className={`voice-full-card-avatar ${p.speaking && !p.muted ? 'speaking' : ''}`}
                  >
                    <AvatarMark
                      name={p.displayName}
                      crystalSeed={p.crystalSeed}
                      avatarUrl={p.avatarUrl}
                      size={42}
                      ringColor={p.speaking && !p.muted ? 'var(--gold-hover)' : undefined}
                    />
                  </div>
                  <div className="voice-full-card-footer">
                    <span className="voice-full-name-pill">
                      <span>{p.displayName}</span>
                    </span>
                  </div>
                </div>
              ))}
            </div>
          </>
        ) : outgoingCall ? (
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

            {/* Horizontal Participant Filmstrip (Discord / Element Call style) */}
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
          /* ==================== ROOM GRID VIEW (Discord / Element Call Adaptive Grid) ==================== */
          <div className={`voice-full-cards-grid ${participantGridMode}`}>
            {/* Remote Screen Shares: Separate Discord-style opt-in window in the room grid */}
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
                      <MonitorUp size={28} color="var(--gold-hover)" />
                      <div className="screen-optin-title">
                        {locale === 'en'
                          ? `Connecting to ${br.displayName}'s stream…`
                          : `Подключение к стриму ${br.displayName}…`}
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

            {/* Local Screen Share: Clean separate window without viewer count */}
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

            {/* Participant Cards: Minimal Discord/Element overlay (name + mute/deafen ONLY) */}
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
                        size={72}
                        ringColor={p.speaking && !p.muted ? 'var(--gold-hover)' : undefined}
                      />
                    </div>
                  )}

                  {renderConnectionBadge(p) && (
                    <div className="voice-card-top-overlay">{renderConnectionBadge(p)}</div>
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

            {/* Companion Invite Card when sitting alone in a Guild Voice Channel */}
            {isGuildVoiceChannel && participants.length === 1 && !hasScreenCards && (
              <div className="voice-full-card voice-full-invite-card">
                <div className="voice-invite-emblem">
                  <UserPlus size={26} color="var(--gold-hover)" strokeWidth={1.6} />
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
      </div>

      {/* YouTube Music–style Collapsed Mini-Player Bar above dock */}
      {!outgoingCall && currentTrack && !musicStageExpanded && (
        <div className="ytm-minibar">
          {/* Razor-thin 2px full-width progress bar along the top edge (YouTube Music style) */}
          <div className="ytm-minibar-progress-track">
            <div className="ytm-minibar-progress-fill" style={{ width: `${progressPct}%` }} />
            {canControlMusic && currentTrack.durationSec > 0 && (
              <input
                type="range"
                className="ytm-minibar-progress-input"
                min={0}
                max={currentTrack.durationSec}
                step={1}
                value={Math.min(currentTrack.durationSec, Math.floor(livePositionSec))}
                onChange={(e) => onMusicSeek(Number(e.target.value) * 1000)}
                aria-label={locale === 'en' ? 'Seek track' : 'Перемотка трека'}
              />
            )}
          </div>

          <div className="ytm-minibar-inner">
            <button
              type="button"
              className="ytm-minibar-info"
              onClick={() => setShowMusicPanel((v) => !v)}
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
                {currentTrack.thumbnailUrl ? (
                  <img src={currentTrack.thumbnailUrl} alt="" />
                ) : (
                  <Music size={14} color="var(--gold-hover)" />
                )}
              </div>
              <LiveMusicEqualizer
                playing={Boolean(musicState?.playing)}
                barCount={4}
                variant="compact"
                getBars={getMusicEqBars}
              />
              <div className="ytm-minibar-text">
                <div className="ytm-minibar-title">{currentTrack.title}</div>
                <div className="ytm-minibar-sub">
                  {currentTrack.author} · {formatTrackTime(livePositionSec)}
                  {currentTrack.durationSec > 0
                    ? ` / ${formatTrackTime(currentTrack.durationSec)}`
                    : ''}
                </div>
              </div>
            </button>

            {canControlMusic && (
              <div className="ytm-minibar-controls">
                <button
                  type="button"
                  className="ytm-icon-btn desktop-only-btn"
                  onClick={onMusicPrevious}
                  title={locale === 'en' ? 'Previous' : 'Назад'}
                >
                  <SkipBack size={14} />
                </button>
                <button
                  type="button"
                  className="ytm-play-circle small"
                  onClick={onMusicTogglePlay}
                  title={
                    musicState?.playing
                      ? locale === 'en'
                        ? 'Pause'
                        : 'Пауза'
                      : locale === 'en'
                        ? 'Play'
                        : 'Воспроизвести'
                  }
                >
                  {musicState?.playing ? <Pause size={13.5} /> : <Play size={13.5} />}
                </button>
                {(musicState?.queue.length ?? 0) > 0 && (
                  <button
                    type="button"
                    className="ytm-icon-btn"
                    onClick={onMusicNext}
                    title={locale === 'en' ? 'Next' : 'Далее'}
                  >
                    <SkipForward size={14} />
                  </button>
                )}
              </div>
            )}

            <div className="ytm-minibar-right">
              {renderVolumeControls(true)}
              <button
                type="button"
                className="ytm-icon-btn"
                onClick={() => setShowMusicPanel((v) => !v)}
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

      {/* Bottom Floating Control Dock (Discord / Element Call: core controls, zero duplicates) */}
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
                className={`voice-dock-btn ${showMusicPanel || Boolean(currentTrack) ? 'active-gold' : ''}`}
                onClick={handleDockMusicClick}
                title={
                  isMusicHost && currentTrack
                    ? locale === 'en'
                      ? 'Stop audio sharing'
                      : 'Остановить трансляцию музыки'
                    : locale === 'en'
                      ? 'Audio Share (Music)'
                      : 'Совместная музыка'
                }
                aria-label={
                  isMusicHost && currentTrack
                    ? locale === 'en'
                      ? 'Stop audio sharing'
                      : 'Остановить трансляцию музыки'
                    : locale === 'en'
                      ? 'Audio Share (Music)'
                      : 'Совместная музыка'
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
            </>
          )}
        </div>
      </footer>
    </section>
  );
};
