import React, { useEffect, useRef, useState } from 'react';
import {
  ChevronDown,
  ChevronUp,
  HeadphoneOff,
  Headphones,
  Maximize2,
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

interface VoiceRoomStageProps {
  roomLabel: string;
  participants: VoiceStageParticipant[];
  remoteMedia: Record<string, RemotePeerMedia>;
  localScreenStream: MediaStream | null;
  micMuted: boolean;
  deafened: boolean;
  screenSharing: boolean;
  peerVolumes: Record<string, number>;
  invitableContacts: Contact[];
  onToggleMic: () => void;
  onToggleDeafen: () => void;
  onOpenScreenShare: () => void;
  onLeaveVoice: () => void;
  onSetPeerVolume: (peerId: string, volume: number) => void;
  onInviteToCall: (contact: Contact) => void;
}

const RemoteVideoTile: React.FC<{
  stream: MediaStream;
  label: string;
}> = ({ stream, label }) => {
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
    <div className="voice-remote-video-card">
      <div className="voice-remote-video-head">
        <span className="stream-live-pill">
          <span className="stream-live-dot" />
          <span>{label}</span>
        </span>
        <button
          type="button"
          className="icon-btn"
          style={{ width: 26, height: 26 }}
          onClick={() => {
            const el = videoRef.current;
            if (el && typeof el.requestFullscreen === 'function') {
              void el.requestFullscreen().catch(() => {});
            }
          }}
          title={locale === 'en' ? 'Fullscreen' : 'На весь экран'}
        >
          <Maximize2 size={13} />
        </button>
      </div>
      <video ref={videoRef} className="voice-remote-video-el" autoPlay playsInline />
    </div>
  );
};

export const VoiceRoomStage: React.FC<VoiceRoomStageProps> = ({
  roomLabel,
  participants,
  remoteMedia,
  localScreenStream,
  micMuted,
  deafened,
  screenSharing,
  peerVolumes,
  invitableContacts,
  onToggleMic,
  onToggleDeafen,
  onOpenScreenShare,
  onLeaveVoice,
  onSetPeerVolume,
  onInviteToCall,
}) => {
  const { locale } = useI18n();
  const [collapsed, setCollapsed] = useState(false);
  const [showInvitePopover, setShowInvitePopover] = useState(false);
  const [volumeOpenId, setVolumeOpenId] = useState<string | null>(null);

  const remoteVideos = Object.values(remoteMedia).filter(
    (m): m is RemotePeerMedia & { videoStream: MediaStream } => Boolean(m.videoStream),
  );
  const peerNameMap = new Map(participants.map((p) => [p.id, p.displayName]));

  return (
    <section className={`voice-room-stage ${collapsed ? 'collapsed' : ''}`}>
      <div className="voice-room-stage-bar">
        <div className="voice-room-stage-info">
          <span className="voice-live-dot" />
          <Volume2 size={14} color="var(--gold-hover)" />
          <span className="voice-room-stage-name">{roomLabel}</span>
          <span className="voice-room-stage-count">
            {participants.length}{' '}
            {locale === 'en' ? 'in room' : participants.length === 1 ? 'участник' : 'участников'}
          </span>
          <span className="stream-e2ee-chip" title="WebRTC DTLS-SRTP E2EE">
            <Shield size={10.5} />
            <span>P2P E2EE</span>
          </span>
        </div>

        <div className="voice-room-stage-actions">
          <div style={{ position: 'relative' }}>
            <button
              type="button"
              className="btn-ghost"
              style={{ height: 28, padding: '0 10px', fontSize: 11.5 }}
              onClick={() => setShowInvitePopover((v) => !v)}
            >
              <UserPlus size={12.5} color="var(--gold-hover)" />
              <span>{locale === 'en' ? 'Invite to call' : 'Пригласить в звонок'}</span>
            </button>

            {showInvitePopover && (
              <div className="topbar-popover align-right" style={{ minWidth: 236, zIndex: 40 }}>
                <div className="topbar-popover-head">
                  <span>{locale === 'en' ? 'Invite friend to call' : 'Пригласить в звонок'}</span>
                </div>
                {invitableContacts.length === 0 ? (
                  <div style={{ fontSize: 12, color: 'var(--text-muted)', padding: '6px 2px' }}>
                    {locale === 'en'
                      ? 'Add friends first to invite them'
                      : 'Нет доступных друзей для приглашения'}
                  </div>
                ) : (
                  <div style={{ display: 'flex', flexDirection: 'column', gap: 4, maxHeight: 220, overflowY: 'auto' }}>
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
                        <span className="msg-type-item-label">{c.petname || c.displayName}</span>
                        <UserPlus size={12} color="var(--gold-hover)" />
                      </button>
                    ))}
                  </div>
                )}
              </div>
            )}
          </div>

          <button
            type="button"
            className={`icon-btn ${micMuted || deafened ? 'muted-danger' : ''}`}
            style={{ width: 28, height: 28 }}
            onClick={onToggleMic}
            title={micMuted ? (locale === 'en' ? 'Unmute' : 'Включить микрофон') : (locale === 'en' ? 'Mute' : 'Выключить микрофон')}
          >
            {micMuted || deafened ? <MicOff size={13.5} /> : <Mic size={13.5} />}
          </button>

          <button
            type="button"
            className={`icon-btn ${deafened ? 'muted-danger' : ''}`}
            style={{ width: 28, height: 28 }}
            onClick={onToggleDeafen}
            title={deafened ? (locale === 'en' ? 'Undeafen' : 'Включить звук') : (locale === 'en' ? 'Deafen' : 'Выключить звук')}
          >
            {deafened ? <HeadphoneOff size={13.5} /> : <Headphones size={13.5} />}
          </button>

          <button
            type="button"
            className={`icon-btn ${screenSharing ? 'active stream-live-icon' : ''}`}
            style={{ width: 28, height: 28 }}
            onClick={onOpenScreenShare}
            title={locale === 'en' ? 'Screen share' : 'Демонстрация экрана'}
          >
            <MonitorUp size={13.5} />
          </button>

          <button
            type="button"
            className="icon-btn muted-danger"
            style={{ width: 28, height: 28 }}
            onClick={onLeaveVoice}
            title={locale === 'en' ? 'Disconnect' : 'Выйти из комнаты'}
          >
            <PhoneOff size={13.5} />
          </button>

          <button
            type="button"
            className="icon-btn"
            style={{ width: 28, height: 28 }}
            onClick={() => setCollapsed((v) => !v)}
            title={collapsed ? (locale === 'en' ? 'Expand room' : 'Развернуть комнату') : (locale === 'en' ? 'Collapse room' : 'Свернуть комнату')}
          >
            {collapsed ? <ChevronDown size={14} /> : <ChevronUp size={14} />}
          </button>
        </div>
      </div>

      {!collapsed && (
        <div className="voice-room-stage-body">
          {remoteVideos.length > 0 && (
            <div className="voice-remote-videos-grid">
              {remoteVideos.map((rm) => (
                <RemoteVideoTile
                  key={rm.peerId}
                  stream={rm.videoStream}
                  label={`${peerNameMap.get(rm.peerId) ?? rm.peerId.slice(0, 8)} · ${locale === 'en' ? 'Screen' : 'Экран'}`}
                />
              ))}
            </div>
          )}

          <div className="voice-participants-grid">
            {participants.map((p) => {
              const vol = peerVolumes[p.id] ?? 100;
              const isVolOpen = !p.isSelf && volumeOpenId === p.id;
              return (
                <div
                  key={p.id}
                  className={`voice-participant-tile ${p.speaking && !p.muted ? 'speaking' : ''}`}
                  onClick={() => {
                    if (!p.isSelf) {
                      setVolumeOpenId((curr) => (curr === p.id ? null : p.id));
                    }
                  }}
                >
                  <div className={`voice-tile-avatar ${p.speaking && !p.muted ? 'speaking' : ''}`}>
                    <AvatarMark
                      name={p.displayName}
                      crystalSeed={p.crystalSeed}
                      avatarUrl={p.avatarUrl}
                      size={44}
                      ringColor={p.speaking && !p.muted ? 'var(--gold-hover)' : undefined}
                    />
                  </div>
                  <div className="voice-tile-name">
                    <span>{p.displayName}</span>
                    {p.isSelf && (
                      <span className="voice-tile-self">
                        {locale === 'en' ? 'You' : 'Вы'}
                      </span>
                    )}
                  </div>
                  <div className="voice-tile-badges">
                    {p.screenSharing && (
                      <span className="voice-tile-badge gold">
                        <MonitorUp size={10.5} />
                        <span>{locale === 'en' ? 'Live' : 'Стрим'}</span>
                      </span>
                    )}
                    {p.deafened ? (
                      <HeadphoneOff size={12} color="var(--status-dnd)" />
                    ) : p.muted ? (
                      <MicOff size={12} color="var(--text-muted)" />
                    ) : (
                      <Radio
                        size={11}
                        color={
                          p.connectionState === 'connected' || p.isSelf
                            ? 'var(--status-online)'
                            : 'var(--text-faint)'
                        }
                      />
                    )}
                  </div>

                  {isVolOpen && (
                    <div
                      className="voice-tile-volume"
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

          {localScreenStream && remoteVideos.length === 0 && (
            <div style={{ fontSize: 11.5, color: 'var(--text-muted)', padding: '2px 2px 0' }}>
              {locale === 'en'
                ? 'Your screen stream is broadcasting to all participants in this room.'
                : 'Ваша демонстрация экрана транслируется всем участникам этой комнаты.'}
            </div>
          )}
        </div>
      )}
    </section>
  );
};
