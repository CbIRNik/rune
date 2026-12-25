import React, { useEffect, useRef, useState } from 'react';
import {
  HeadphoneOff,
  Headphones,
  Maximize2,
  MessageSquare,
  Mic,
  MicOff,
  MonitorUp,
  PhoneOff,
  Radio,
  Shield,
  UserPlus,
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

interface VoiceRoomStageProps {
  roomLabel: string;
  isGuildVoiceChannel: boolean;
  outgoingCall: OutgoingCallInfo | null;
  participants: VoiceStageParticipant[];
  remoteMedia: Record<string, RemotePeerMedia>;
  localScreenStream: MediaStream | null;
  micMuted: boolean;
  deafened: boolean;
  screenSharing: boolean;
  peerVolumes: Record<string, number>;
  invitableContacts: Contact[];
  onShowChat: () => void;
  onToggleMic: () => void;
  onToggleDeafen: () => void;
  onOpenScreenShare: () => void;
  onLeaveVoice: () => void;
  onCancelOutgoingCall: () => void;
  onSetPeerVolume: (peerId: string, volume: number) => void;
  onInviteToCall: (contact: Contact) => void;
}

const StageVideoTile: React.FC<{
  stream: MediaStream;
  label: string;
  muted?: boolean;
}> = ({ stream, label, muted = false }) => {
  const { locale } = useI18n();
  const videoRef = useRef<HTMLVideoElement | null>(null);

  useEffect(() => {
    const el = videoRef.current;
    if (!el) return;
    el.srcObject = stream;
    void el.play().catch(() => {});
    return () => {
      if (el.srcObject === stream) el.srcObject = null;
    };
  }, [stream]);

  return (
    <div className="voice-full-video-card">
      <div className="voice-full-video-head">
        <span className="stream-live-pill">
          <span className="stream-live-dot" />
          <span>{label}</span>
        </span>
        <button
          type="button"
          className="icon-btn"
          style={{ width: 28, height: 28 }}
          onClick={() => {
            const el = videoRef.current;
            if (el && typeof el.requestFullscreen === 'function') {
              void el.requestFullscreen().catch(() => {});
            }
          }}
          title={locale === 'en' ? 'Fullscreen' : 'На весь экран'}
        >
          <Maximize2 size={13.5} />
        </button>
      </div>
      <video
        ref={videoRef}
        className="voice-full-video-el"
        autoPlay
        playsInline
        muted={muted}
      />
    </div>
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
  micMuted,
  deafened,
  screenSharing,
  peerVolumes,
  invitableContacts,
  onShowChat,
  onToggleMic,
  onToggleDeafen,
  onOpenScreenShare,
  onLeaveVoice,
  onCancelOutgoingCall,
  onSetPeerVolume,
  onInviteToCall,
}) => {
  const { locale } = useI18n();
  const [showInvitePopover, setShowInvitePopover] = useState(false);
  const [volumeOpenId, setVolumeOpenId] = useState<string | null>(null);
  const [ringNow, setRingNow] = useState(() => Date.now());
  const stageRootRef = useRef<HTMLElement | null>(null);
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

  const remoteVideos = Object.values(remoteMedia).filter(
    (m): m is RemotePeerMedia & { videoStream: MediaStream } => Boolean(m.videoStream),
  );
  const peerNameMap = new Map(participants.map((p) => [p.id, p.displayName]));
  const hasAnyVideo = remoteVideos.length > 0 || Boolean(localScreenStream);

  const toggleFullscreenStage = () => {
    const el = stageRootRef.current;
    if (!el) return;
    if (document.fullscreenElement) {
      void document.exitFullscreen().catch(() => {});
    } else if (typeof el.requestFullscreen === 'function') {
      void el.requestFullscreen().catch(() => {});
    }
  };

  return (
    <section ref={stageRootRef} className="voice-full-room">
      {/* Top Bar: channel/call name on left, "Показать чат" toggle on right */}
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
        </div>

        <div className="voice-full-topbar-right">
          <button
            type="button"
            className="voice-chat-toggle-btn"
            onClick={onShowChat}
            title={locale === 'en' ? 'Switch to chat view' : 'Переключиться на чат'}
          >
            <MessageSquare size={14} />
            <span>{locale === 'en' ? 'Show chat' : 'Показать чат'}</span>
          </button>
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
        ) : (
          <>
            {hasAnyVideo && (
              <div className="voice-full-video-grid">
                {remoteVideos.map((rm) => (
                  <StageVideoTile
                    key={rm.peerId}
                    stream={rm.videoStream}
                    label={`${peerNameMap.get(rm.peerId) ?? rm.peerId.slice(0, 8)} · ${locale === 'en' ? 'Screen' : 'Экран'}`}
                  />
                ))}
                {localScreenStream && (
                  <StageVideoTile
                    stream={localScreenStream}
                    label={locale === 'en' ? 'Your Screen · LIVE' : 'Ваш экран · LIVE'}
                    muted
                  />
                )}
              </div>
            )}

            <div
              className={`voice-full-cards-grid ${hasAnyVideo ? 'compact-strip' : ''} ${
                participants.length === 1 && !isGuildVoiceChannel ? 'single-card' : ''
              }`}
            >
              {participants.map((p) => {
                const vol = peerVolumes[p.id] ?? 100;
                const isVolOpen = !p.isSelf && volumeOpenId === p.id;
                return (
                  <div
                    key={p.id}
                    className={`voice-full-card ${p.speaking && !p.muted ? 'speaking' : ''} ${
                      hasAnyVideo ? 'compact' : ''
                    }`}
                    onClick={() => {
                      if (!p.isSelf) {
                        setVolumeOpenId((curr) => (curr === p.id ? null : p.id));
                      }
                    }}
                  >
                    <div
                      className={`voice-full-card-avatar ${
                        p.speaking && !p.muted ? 'speaking' : ''
                      }`}
                    >
                      <AvatarMark
                        name={p.displayName}
                        crystalSeed={p.crystalSeed}
                        avatarUrl={p.avatarUrl}
                        size={hasAnyVideo ? 46 : 78}
                        ringColor={p.speaking && !p.muted ? 'var(--gold-hover)' : undefined}
                      />
                    </div>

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

              {/* Companion Invite Card when sitting alone in a Guild Voice Channel (like Discord!) */}
              {isGuildVoiceChannel && participants.length === 1 && !hasAnyVideo && (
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
          </>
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
                  className={`voice-dock-btn ${screenSharing ? 'active-gold' : ''}`}
                  onClick={onOpenScreenShare}
                  title={locale === 'en' ? 'Screen share' : 'Демонстрация экрана'}
                >
                  <MonitorUp size={17} />
                </button>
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
              className="voice-dock-icon-btn"
              onClick={toggleFullscreenStage}
              title={locale === 'en' ? 'Fullscreen' : 'На весь экран'}
            >
              <Maximize2 size={15.5} />
            </button>
          )}
        </div>
      </footer>
    </section>
  );
};
