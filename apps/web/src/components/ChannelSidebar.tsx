import React, { useMemo, useState } from 'react';
import {
  Hash,
  HeadphoneOff,
  Headphones,
  Lock,
  Mic,
  MicOff,
  PhoneOff,
  Plus,
  Search,
  Settings,
  Volume2,
} from 'lucide-react';
import {
  DirectChat,
  Guild,
  LocalProfile,
  PRIVACY_META,
} from '../types/rune';
import { AvatarMark } from './RuneEmblem';

interface ChannelSidebarProps {
  mode: 'guild' | 'dm';
  guild: Guild;
  activeChannelId: string;
  dmChats: DirectChat[];
  activeDmId: string;
  currentUser: LocalProfile;
  joinedVoiceChannelId: string | null;
  micMuted: boolean;
  deafened: boolean;
  onSelectChannel: (channelId: string) => void;
  onToggleVoiceChannel: (channelId: string) => void;
  onLeaveVoice: () => void;
  onToggleMic: () => void;
  onToggleDeafen: () => void;
  onSelectDm: (dmId: string) => void;
  onOpenNewChat: () => void;
  onOpenProfile: () => void;
  onOpenSettings: () => void;
}

export const ChannelSidebar: React.FC<ChannelSidebarProps> = ({
  mode,
  guild,
  activeChannelId,
  dmChats,
  activeDmId,
  currentUser,
  joinedVoiceChannelId,
  micMuted,
  deafened,
  onSelectChannel,
  onToggleVoiceChannel,
  onLeaveVoice,
  onToggleMic,
  onToggleDeafen,
  onSelectDm,
  onOpenNewChat,
  onOpenProfile,
  onOpenSettings,
}) => {
  const [query, setQuery] = useState('');

  const groupedChannels = useMemo(() => {
    const map = new Map<string, Guild['channels']>();
    for (const ch of guild.channels) {
      const list = map.get(ch.category) ?? [];
      list.push(ch);
      map.set(ch.category, list);
    }
    return Array.from(map.entries());
  }, [guild.channels]);

  const filteredChats = useMemo(() => {
    const q = query.trim().toLowerCase();
    if (!q) return dmChats;
    return dmChats.filter((c) => c.peerName.toLowerCase().includes(q));
  }, [dmChats, query]);

  const activeVoiceChannel = useMemo(() => {
    if (!joinedVoiceChannelId) return null;
    return guild.channels.find((c) => c.id === joinedVoiceChannelId) ?? null;
  }, [guild.channels, joinedVoiceChannelId]);

  const memberMap = useMemo(
    () => new Map(guild.members.map((m) => [m.id, m])),
    [guild.members],
  );

  const effectiveMicMuted = micMuted || deafened;

  return (
    <aside className="channel-sidebar">
      {mode === 'guild' ? (
        <>
          <div className="sidebar-head">
            <h2 className="sidebar-title">{guild.name}</h2>
          </div>

          <div className="sidebar-scroll" key={`guild-${guild.id}`}>
            {groupedChannels.map(([category, channels]) => (
              <div className="nav-section" key={category}>
                <div className="nav-section-title">{category}</div>

                {channels.map((ch) => {
                  if (ch.kind === 'text') {
                    const isActive = activeChannelId === ch.id;
                    const chPrivacy = ch.privacyType ?? 'common';
                    const chColor = PRIVACY_META[chPrivacy].colorVar;
                    return (
                      <button
                        type="button"
                        key={ch.id}
                        className={`nav-row ${isActive ? 'active' : ''}`}
                        onClick={() => onSelectChannel(ch.id)}
                      >
                        {isActive && (
                          <span
                            className="nav-row-accent"
                            style={{
                              backgroundColor:
                                chPrivacy === 'common' ? 'var(--gold)' : chColor,
                            }}
                          />
                        )}
                        <span className="nav-row-icon" style={{ color: chColor }}>
                          <Hash size={14} strokeWidth={1.9} />
                        </span>
                        <span className="nav-row-label">{ch.name}</span>
                        {ch.isPrivate && (
                          <Lock size={11.5} color="var(--text-faint)" />
                        )}
                        {ch.unreadCount && ch.unreadCount > 0 ? (
                          <span className="nav-unread">{ch.unreadCount}</span>
                        ) : null}
                      </button>
                    );
                  }

                  const isJoined = joinedVoiceChannelId === ch.id;
                  const peersInVoice = [
                    ...(ch.voicePeers ?? []),
                    ...(isJoined && !(ch.voicePeers ?? []).includes('me') ? ['me'] : []),
                  ];

                  return (
                    <div key={ch.id}>
                      <button
                        type="button"
                        className={`nav-row ${isJoined ? 'active' : ''}`}
                        onClick={() => onToggleVoiceChannel(ch.id)}
                      >
                        {isJoined && (
                          <span
                            className="nav-row-accent"
                            style={{ backgroundColor: 'var(--gold)' }}
                          />
                        )}
                        <span
                          className="nav-row-icon"
                          style={{ color: isJoined ? 'var(--gold)' : 'var(--text-muted)' }}
                        >
                          <Volume2 size={14} />
                        </span>
                        <span className="nav-row-label">{ch.name}</span>
                        {peersInVoice.length > 0 && (
                          <span className="nav-unread" style={{ color: 'var(--text-muted)' }}>
                            {peersInVoice.length}
                          </span>
                        )}
                      </button>

                      {peersInVoice.length > 0 && (
                        <div className="voice-members">
                          {peersInVoice.map((memberId) => {
                            const member = memberMap.get(memberId);
                            if (!member) return null;
                            const isSelf = memberId === 'me';
                            const isMemberMuted = member.muted || (isSelf && effectiveMicMuted);
                            const isSpeaking =
                              !isMemberMuted && (member.speaking || isSelf);
                            return (
                              <div className="voice-member-row" key={memberId}>
                                <div className={isSpeaking ? 'voice-speaking-wrap' : undefined}>
                                  <AvatarMark
                                    name={member.displayName}
                                    runeId={
                                      isSelf
                                        ? (currentUser.runeSlots[0] ?? undefined)
                                        : (member.runeSlots[0] ?? undefined)
                                    }
                                    size={21}
                                    ringColor={isSpeaking ? 'var(--gold)' : undefined}
                                  />
                                </div>
                                <span
                                  style={{
                                    flex: 1,
                                    color: isSpeaking ? 'var(--text-strong)' : undefined,
                                  }}
                                >
                                  {member.displayName}
                                </span>
                                {isSelf && deafened ? (
                                  <HeadphoneOff size={12} color="var(--status-dnd)" />
                                ) : isMemberMuted ? (
                                  <MicOff size={12} color="var(--text-muted)" />
                                ) : null}
                              </div>
                            );
                          })}
                        </div>
                      )}
                    </div>
                  );
                })}
              </div>
            ))}
          </div>
        </>
      ) : (
        <>
          {/* Single-row DM header: Search + Add Chat button (NO "Личные сообщения" title) */}
          <div className="sidebar-head dm-single-row">
            <div className="sidebar-search" style={{ flex: 1 }}>
              <Search size={13} />
              <input
                value={query}
                onChange={(e) => setQuery(e.target.value)}
                placeholder="Поиск..."
              />
            </div>
            <button
              type="button"
              className="icon-btn dm-add-btn"
              onClick={onOpenNewChat}
              title="Новый чат"
            >
              <Plus size={15} />
            </button>
          </div>

          {/* DM Chat cards with FULL colored privacy border */}
          <div className="sidebar-scroll" key="dm-list">
            {filteredChats.map((chat) => {
              const isActive = chat.id === activeDmId;
              const chatColor = PRIVACY_META[chat.chatType].colorVar;
              return (
                <button
                  type="button"
                  key={chat.id}
                  className={`dm-row ${isActive ? 'active' : ''}`}
                  style={{
                    borderColor: isActive
                      ? chatColor
                      : `color-mix(in srgb, ${chatColor} 42%, transparent)`,
                    boxShadow: isActive
                      ? `0 0 0 1px color-mix(in srgb, ${chatColor} 22%, transparent)`
                      : undefined,
                  }}
                  onClick={() => onSelectDm(chat.id)}
                  title={`${chat.peerName} · ${PRIVACY_META[chat.chatType].title}`}
                >
                  <div className="avatar-wrap">
                    <AvatarMark name={chat.peerName} size={34} />
                    <span className={`status-dot ${chat.peerStatus}`} />
                  </div>

                  <div className="dm-row-body">
                    <div className="dm-row-top">
                      <span className="dm-row-name">{chat.peerName}</span>
                      <span className="dm-row-time">{chat.lastActivity}</span>
                    </div>
                    <div className="dm-row-preview">{chat.lastMessagePreview}</div>
                  </div>
                </button>
              );
            })}
          </div>
        </>
      )}

      {/* Compact Voice Bar — Deafen crosses out BOTH Headphones & Mic */}
      {joinedVoiceChannelId && (
        <div className="voice-bar">
          <div style={{ minWidth: 0 }}>
            <div className="voice-bar-title">
              <span className="voice-live-dot" />
              <span>{activeVoiceChannel?.name ?? 'Голосовой зал'}</span>
            </div>
            <div className="voice-bar-sub">
              {deafened ? 'Звук и микрофон выкл.' : effectiveMicMuted ? 'Микрофон выкл.' : 'Голос подключён'}
            </div>
          </div>
          <div style={{ display: 'flex', gap: 2 }}>
            <button
              type="button"
              className={`icon-btn ${effectiveMicMuted ? 'muted-danger' : ''}`}
              onClick={onToggleMic}
              title={effectiveMicMuted ? 'Включить микрофон' : 'Выключить микрофон'}
            >
              {effectiveMicMuted ? <MicOff size={14} /> : <Mic size={14} />}
            </button>
            <button
              type="button"
              className={`icon-btn ${deafened ? 'muted-danger' : ''}`}
              onClick={onToggleDeafen}
              title={deafened ? 'Включить звук' : 'Выключить звук и микрофон'}
            >
              {deafened ? <HeadphoneOff size={14} /> : <Headphones size={14} />}
            </button>
            <button
              type="button"
              className="icon-btn"
              onClick={onLeaveVoice}
              title="Отключиться"
            >
              <PhoneOff size={14} />
            </button>
          </div>
        </div>
      )}

      {/* User Profile Bar (Single place for Settings gear + full Profile Page trigger) */}
      <div className="user-footer">
        <button
          type="button"
          className="user-footer-btn"
          onClick={onOpenProfile}
          title="Открыть страницу профиля"
        >
          <div className="avatar-wrap">
            <AvatarMark
              name={currentUser.displayName}
              runeId={currentUser.runeSlots[0] ?? undefined}
              size={34}
            />
            <span className={`status-dot ${currentUser.status}`} />
          </div>
          <div style={{ minWidth: 0 }}>
            <div className="user-footer-name">{currentUser.displayName}</div>
            <div className="user-footer-sub">{currentUser.title}</div>
          </div>
        </button>

        <button
          type="button"
          className="icon-btn"
          onClick={onOpenSettings}
          title="Настройки"
        >
          <Settings size={15} />
        </button>
      </div>
    </aside>
  );
};
