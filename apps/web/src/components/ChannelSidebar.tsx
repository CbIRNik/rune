import React, { useEffect, useMemo, useRef, useState } from 'react';
import {
  Ban,
  Check,
  ChevronDown,
  ChevronRight,
  Edit3,
  Hash,
  HeadphoneOff,
  Headphones,
  Lock,
  Mic,
  MicOff,
  MonitorUp,
  MoreHorizontal,
  PhoneOff,
  Pin,
  Plus,
  Search,
  Settings,
  Signal,
  Smartphone,
  UserMinus,
  UserPlus,
  Users,
  Volume2,
} from 'lucide-react';
import {
  AUDIO_PRESETS,
  AudioQualityPreset,
  ChannelKind,
  Contact,
  DirectChat,
  GroupChat,
  Guild,
  LocalProfile,
  PRIVACY_META,
} from '../types/rune';
import { ActiveChatMode } from './ChatHall';
import { PrivacyIcon } from './PrivacyIcon';
import { AvatarMark } from './RuneEmblem';

interface ChannelSidebarProps {
  mode: ActiveChatMode;
  guild: Guild;
  activeChannelId: string;
  contacts: Contact[];
  dmChats: DirectChat[];
  activeDmId: string;
  groups: GroupChat[];
  activeGroupId: string | null;
  currentUser: LocalProfile;
  joinedVoiceChannelId: string | null;
  micMuted: boolean;
  deafened: boolean;
  screenSharing: boolean;
  audioPreset: AudioQualityPreset;
  peerVolumes: Record<string, number>;
  onChangeAudioPreset: (preset: AudioQualityPreset) => void;
  onSetPeerVolume: (peerId: string, volume: number) => void;
  onToggleScreenShare: () => void;
  onTransferVoiceToThisDevice: () => void;
  onSelectChannel: (channelId: string) => void;
  onToggleVoiceChannel: (channelId: string) => void;
  onLeaveVoice: () => void;
  onToggleMic: () => void;
  onToggleDeafen: () => void;
  onSelectDm: (dmId: string) => void;
  onSelectGroup: (groupId: string) => void;
  onOpenNewChat: (preselectedPeerId?: string) => void;
  onOpenCreateGroup: () => void;
  onPinFriend: (peerId: string) => void;
  onRenameFriendLocal: (peerId: string, currentName: string) => void;
  onBlockFriend: (peerId: string) => void;
  onRemoveFriend: (peerId: string) => void;
  onPinGroup: (groupId: string) => void;
  onOpenCreateChannel: (kind: ChannelKind) => void;
  onOpenGuildManage: () => void;
  onOpenProfile: () => void;
  onOpenSettings: () => void;
}

export const ChannelSidebar: React.FC<ChannelSidebarProps> = ({
  mode,
  guild,
  activeChannelId,
  contacts,
  dmChats,
  activeDmId,
  groups,
  activeGroupId,
  currentUser,
  joinedVoiceChannelId,
  micMuted,
  deafened,
  screenSharing,
  audioPreset,
  peerVolumes,
  onChangeAudioPreset,
  onSetPeerVolume,
  onToggleScreenShare,
  onTransferVoiceToThisDevice,
  onSelectChannel,
  onToggleVoiceChannel,
  onLeaveVoice,
  onToggleMic,
  onToggleDeafen,
  onSelectDm,
  onSelectGroup,
  onOpenNewChat,
  onOpenCreateGroup,
  onPinFriend,
  onRenameFriendLocal,
  onBlockFriend,
  onRemoveFriend,
  onPinGroup,
  onOpenCreateChannel,
  onOpenGuildManage,
  onOpenProfile,
  onOpenSettings,
}) => {
  const [query, setQuery] = useState('');
  const [showQosPopover, setShowQosPopover] = useState(false);
  const [volumePeerId, setVolumePeerId] = useState<string | null>(null);
  const [friendMenuId, setFriendMenuId] = useState<string | null>(null);
  const [expandedPeers, setExpandedPeers] = useState<Record<string, boolean>>({
    tormund: true,
    freya: true,
    sigurd: true,
    astrid: true,
  });

  const qosRef = useRef<HTMLDivElement | null>(null);
  const friendMenuRef = useRef<HTMLDivElement | null>(null);

  useEffect(() => {
    if (!showQosPopover && !friendMenuId && !volumePeerId) return;
    const onDown = (e: MouseEvent) => {
      const target = e.target as Node;
      if (qosRef.current && !qosRef.current.contains(target)) {
        setShowQosPopover(false);
      }
      if (friendMenuRef.current && !friendMenuRef.current.contains(target)) {
        setFriendMenuId(null);
      }
    };
    window.addEventListener('mousedown', onDown);
    return () => window.removeEventListener('mousedown', onDown);
  }, [showQosPopover, friendMenuId, volumePeerId]);

  const groupedChannels = useMemo(() => {
    const map = new Map<string, Guild['channels']>();
    for (const ch of guild.channels) {
      const list = map.get(ch.category) ?? [];
      list.push(ch);
      map.set(ch.category, list);
    }
    return Array.from(map.entries());
  }, [guild.channels]);

  const visibleFriendsWithChats = useMemo(() => {
    const q = query.trim().toLowerCase();
    const activeContacts = contacts.filter((c) => !c.blocked);
    const items = activeContacts
      .map((contact) => {
        const chats = dmChats.filter((c) => c.peerId === contact.id);
        const display = contact.petname || contact.displayName;
        return { contact, display, chats };
      })
      .filter(({ display, chats }) => {
        if (!q) return true;
        if (display.toLowerCase().includes(q)) return true;
        return chats.some(
          (ch) =>
            (ch.title ?? '').toLowerCase().includes(q) ||
            ch.lastMessagePreview.toLowerCase().includes(q),
        );
      })
      .sort((a, b) => {
        if (Boolean(a.contact.pinned) !== Boolean(b.contact.pinned)) {
          return a.contact.pinned ? -1 : 1;
        }
        return b.chats.length - a.chats.length;
      });
    return items;
  }, [contacts, dmChats, query]);

  const visibleGroups = useMemo(() => {
    const q = query.trim().toLowerCase();
    return [...groups]
      .filter((g) => {
        if (!q) return true;
        return (g.localAlias || g.name).toLowerCase().includes(q);
      })
      .sort((a, b) => (Boolean(a.pinned) === Boolean(b.pinned) ? 0 : a.pinned ? -1 : 1));
  }, [groups, query]);

  const activeVoiceChannel = useMemo(() => {
    if (!joinedVoiceChannelId) return null;
    return guild.channels.find((c) => c.id === joinedVoiceChannelId) ?? null;
  }, [guild.channels, joinedVoiceChannelId]);

  const memberMap = useMemo(
    () => new Map(guild.members.map((m) => [m.id, m])),
    [guild.members],
  );

  const effectiveMicMuted = micMuted || deafened;
  const knockCount = guild.knockRequests?.length ?? 0;

  return (
    <aside className="channel-sidebar">
      {mode === 'guild' ? (
        <>
          <div className="sidebar-head">
            <h2 className="sidebar-title">{guild.localAlias || guild.name}</h2>
            <button
              type="button"
              className="icon-btn"
              style={{ position: 'relative' }}
              onClick={onOpenGuildManage}
              title="Управление гильдией: приглашения, заявки и узлы"
            >
              <UserPlus size={14.5} />
              {knockCount > 0 && <span className="mini-dot-badge" />}
            </button>
          </div>

          <div className="sidebar-scroll" key={`guild-${guild.id}`}>
            {groupedChannels.map(([category, channels]) => {
              const sectionKind: ChannelKind =
                channels[0]?.kind === 'voice' || category.toLowerCase().includes('голос')
                  ? 'voice'
                  : 'text';
              return (
                <div className="nav-section" key={category}>
                  <div className="nav-section-head">
                    <span className="nav-section-title" style={{ paddingBottom: 0 }}>
                      {category}
                    </span>
                    <button
                      type="button"
                      className="nav-section-add"
                      onClick={() => onOpenCreateChannel(sectionKind)}
                      title={`Создать ${sectionKind === 'voice' ? 'голосовой' : 'текстовый'} канал`}
                    >
                      <Plus size={12.5} />
                    </button>
                  </div>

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
                              const vol = peerVolumes[memberId] ?? 100;
                              const showVol = !isSelf && volumePeerId === memberId;

                              return (
                                <div key={memberId} style={{ position: 'relative' }}>
                                  <div
                                    className="voice-member-row"
                                    style={{ cursor: isSelf ? 'default' : 'pointer' }}
                                    onClick={() => {
                                      if (!isSelf) {
                                        setVolumePeerId((curr) =>
                                          curr === memberId ? null : memberId,
                                        );
                                      }
                                    }}
                                    title={
                                      isSelf
                                        ? 'Вы в голосовом зале'
                                        : `Нажмите, чтобы настроить громкость (${vol}%)`
                                    }
                                  >
                                    <div className={isSpeaking ? 'voice-speaking-wrap' : undefined}>
                                      <AvatarMark
                                        name={member.displayName}
                                        runeId={
                                          isSelf
                                            ? currentUser.devices[0]?.runeId
                                            : member.devices[0]?.runeId
                                        }
                                        size={21}
                                        ringColor={isSpeaking ? 'var(--gold)' : undefined}
                                      />
                                    </div>
                                    <span
                                      style={{
                                        flex: 1,
                                        color: isSpeaking ? 'var(--text-strong)' : undefined,
                                        overflow: 'hidden',
                                        textOverflow: 'ellipsis',
                                        whiteSpace: 'nowrap',
                                      }}
                                    >
                                      {member.displayName}
                                    </span>
                                    {!isSelf && vol !== 100 && (
                                      <span className="vol-tiny-tag">{vol}%</span>
                                    )}
                                    {isSelf && screenSharing && (
                                      <MonitorUp size={11.5} color="var(--gold-hover)" />
                                    )}
                                    {isSelf && deafened ? (
                                      <HeadphoneOff size={12} color="var(--status-dnd)" />
                                    ) : isMemberMuted ? (
                                      <MicOff size={12} color="var(--text-muted)" />
                                    ) : null}
                                  </div>

                                  {/* Per-peer local volume slider (0..200%, backend v2 SetPeerVolume) */}
                                  {showVol && (
                                    <div
                                      className="peer-volume-inline"
                                      onClick={(e) => e.stopPropagation()}
                                    >
                                      <div className="peer-volume-head">
                                        <span>Громкость</span>
                                        <span style={{ fontFamily: 'var(--font-mono)', color: 'var(--gold-hover)' }}>
                                          {vol}%
                                        </span>
                                      </div>
                                      <input
                                        type="range"
                                        min={0}
                                        max={200}
                                        step={5}
                                        value={vol}
                                        onChange={(e) =>
                                          onSetPeerVolume(memberId, Number(e.target.value))
                                        }
                                        className="rune-slider"
                                      />
                                    </div>
                                  )}
                                </div>
                              );
                            })}
                          </div>
                        )}
                      </div>
                    );
                  })}
                </div>
              );
            })}
          </div>
        </>
      ) : (
        <>
          {/* Single-row DM header: Search + New Group + New Chat */}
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
              onClick={onOpenCreateGroup}
              title="Новая группа"
            >
              <Users size={14} />
            </button>
            <button
              type="button"
              className="icon-btn dm-add-btn"
              onClick={() => onOpenNewChat()}
              title="Новый чат"
            >
              <Plus size={15} />
            </button>
          </div>

          <div className="sidebar-scroll" key="dm-list">
            {/* Group DMs section (v2 GroupConfig) */}
            {visibleGroups.length > 0 && (
              <div className="nav-section" style={{ marginBottom: 14 }}>
                <div className="nav-section-head">
                  <span className="nav-section-title" style={{ paddingBottom: 0 }}>
                    Группы
                  </span>
                  <button
                    type="button"
                    className="nav-section-add"
                    onClick={onOpenCreateGroup}
                    title="Создать группу"
                  >
                    <Plus size={12.5} />
                  </button>
                </div>

                {visibleGroups.map((grp) => {
                  const isActive = mode === 'group' && activeGroupId === grp.id;
                  const color = PRIVACY_META[grp.chatType].colorVar;
                  return (
                    <div key={grp.id} className="group-row-wrap">
                      <button
                        type="button"
                        className={`dm-row ${isActive ? 'active' : ''}`}
                        style={{
                          borderColor: isActive
                            ? color
                            : `color-mix(in srgb, ${color} 40%, transparent)`,
                          boxShadow: isActive
                            ? `0 0 0 1px color-mix(in srgb, ${color} 22%, transparent)`
                            : undefined,
                        }}
                        onClick={() => onSelectGroup(grp.id)}
                      >
                        <div className="group-avatar-badge" style={{ borderColor: color }}>
                          <Users size={14} color={color} />
                        </div>
                        <div className="dm-row-body">
                          <div className="dm-row-top">
                            <span className="dm-row-name">
                              {grp.pinned && (
                                <Pin
                                  size={10}
                                  color="var(--gold)"
                                  style={{ marginRight: 5, verticalAlign: '-1px' }}
                                />
                              )}
                              {grp.localAlias || grp.name}
                            </span>
                            <span className="dm-row-time">{grp.lastActivity}</span>
                          </div>
                          <div className="dm-row-preview">{grp.lastMessagePreview}</div>
                        </div>
                      </button>
                      <button
                        type="button"
                        className="group-pin-quick"
                        onClick={() => onPinGroup(grp.id)}
                        title={grp.pinned ? 'Открепить группу' : 'Закрепить группу'}
                      >
                        <Pin size={11} color={grp.pinned ? 'var(--gold-hover)' : undefined} />
                      </button>
                    </div>
                  );
                })}
              </div>
            )}

            {/* Friends -> Expandable Sub-Lists of DM Chats (v2 §6.1) */}
            <div className="nav-section" style={{ marginBottom: 4 }}>
              <div className="nav-section-head">
                <span className="nav-section-title" style={{ paddingBottom: 0 }}>
                  Друзья и чаты
                </span>
                <button
                  type="button"
                  className="nav-section-add"
                  onClick={() => onOpenNewChat()}
                  title="Новый личный чат"
                >
                  <Plus size={12.5} />
                </button>
              </div>

              {visibleFriendsWithChats.map(({ contact, display, chats }) => {
                const isExpanded = expandedPeers[contact.id] ?? true;
                const hasMultiple = chats.length > 1;
                const isMenuOpen = friendMenuId === contact.id;

                return (
                  <div className="friend-tree-group" key={contact.id}>
                    <div className="friend-header-row">
                      <button
                        type="button"
                        className="friend-header-main"
                        onClick={() => {
                          if (chats.length === 1) {
                            onSelectDm(chats[0].id);
                          } else if (chats.length > 1) {
                            setExpandedPeers((prev) => ({
                              ...prev,
                              [contact.id]: !(prev[contact.id] ?? true),
                            }));
                          } else {
                            onOpenNewChat(contact.id);
                          }
                        }}
                      >
                        <span className="friend-chevron">
                          {chats.length > 0 ? (
                            isExpanded ? (
                              <ChevronDown size={12} />
                            ) : (
                              <ChevronRight size={12} />
                            )
                          ) : null}
                        </span>
                        <div className="avatar-wrap">
                          <AvatarMark
                            name={contact.displayName}
                            runeId={contact.devices[0]?.runeId}
                            size={26}
                          />
                          <span
                            className={`status-dot ${contact.status}`}
                            style={{ width: 8, height: 8 }}
                          />
                        </div>
                        <span className="friend-header-name">
                          {contact.pinned && (
                            <Pin
                              size={10}
                              color="var(--gold)"
                              style={{ marginRight: 4, verticalAlign: '-1px' }}
                            />
                          )}
                          {display}
                        </span>
                        {hasMultiple && (
                          <span className="friend-chat-count">{chats.length}</span>
                        )}
                      </button>

                      <div className="friend-header-actions">
                        <button
                          type="button"
                          className="friend-mini-btn"
                          onClick={() => onOpenNewChat(contact.id)}
                          title={`Новый чат с ${display}`}
                        >
                          <Plus size={12} />
                        </button>
                        <button
                          type="button"
                          className="friend-mini-btn"
                          onClick={() =>
                            setFriendMenuId((curr) =>
                              curr === contact.id ? null : contact.id,
                            )
                          }
                          title="Действия с контактом"
                        >
                          <MoreHorizontal size={12.5} />
                        </button>
                      </div>

                      {isMenuOpen && (
                        <div className="friend-context-menu" ref={friendMenuRef}>
                          <button
                            type="button"
                            className="msg-type-item"
                            onClick={() => {
                              onPinFriend(contact.id);
                              setFriendMenuId(null);
                            }}
                          >
                            <Pin size={12.5} color="var(--gold-hover)" />
                            <span className="msg-type-item-label">
                              {contact.pinned ? 'Открепить' : 'Закрепить сверху'}
                            </span>
                          </button>
                          <button
                            type="button"
                            className="msg-type-item"
                            onClick={() => {
                              onRenameFriendLocal(contact.id, display);
                              setFriendMenuId(null);
                            }}
                          >
                            <Edit3 size={12.5} />
                            <span className="msg-type-item-label">Переименовать для себя</span>
                          </button>
                          <button
                            type="button"
                            className="msg-type-item"
                            onClick={() => {
                              onBlockFriend(contact.id);
                              setFriendMenuId(null);
                            }}
                          >
                            <Ban size={12.5} color="var(--priv-super)" />
                            <span className="msg-type-item-label" style={{ color: '#e0847c' }}>
                              В чёрный список
                            </span>
                          </button>
                          <button
                            type="button"
                            className="msg-type-item"
                            onClick={() => {
                              onRemoveFriend(contact.id);
                              setFriendMenuId(null);
                            }}
                          >
                            <UserMinus size={12.5} color="var(--text-muted)" />
                            <span className="msg-type-item-label">Удалить из друзей</span>
                          </button>
                        </div>
                      )}
                    </div>

                    {/* Expandable Sub-List of Colored Privacy Chats for this Friend */}
                    {isExpanded && chats.length > 0 && (
                      <div className="friend-subchats">
                        {chats.map((chat) => {
                          const isActive = mode === 'dm' && chat.id === activeDmId;
                          const chatColor = PRIVACY_META[chat.chatType].colorVar;
                          return (
                            <button
                              type="button"
                              key={chat.id}
                              className={`dm-subrow ${isActive ? 'active' : ''}`}
                              style={{
                                borderColor: isActive
                                  ? chatColor
                                  : `color-mix(in srgb, ${chatColor} 42%, transparent)`,
                                boxShadow: isActive
                                  ? `0 0 0 1px color-mix(in srgb, ${chatColor} 22%, transparent)`
                                  : undefined,
                              }}
                              onClick={() => onSelectDm(chat.id)}
                              title={`${display} · ${PRIVACY_META[chat.chatType].title}`}
                            >
                              <span className="dm-subrow-icon">
                                <PrivacyIcon level={chat.chatType} size={12.5} />
                              </span>
                              <div className="dm-row-body">
                                <div className="dm-row-top">
                                  <span className="dm-subrow-title">
                                    {chat.localAlias || chat.title || PRIVACY_META[chat.chatType].title}
                                  </span>
                                  <span className="dm-row-time">{chat.lastActivity}</span>
                                </div>
                                <div className="dm-row-preview">{chat.lastMessagePreview}</div>
                              </div>
                            </button>
                          );
                        })}
                      </div>
                    )}
                  </div>
                );
              })}
            </div>
          </div>
        </>
      )}

      {/* Compact Voice Bar — QoS + Opus Preset + Multi-Device Transfer + Screen Share + Deafen/Mic */}
      {joinedVoiceChannelId && (
        <div className="voice-bar" ref={qosRef} style={{ position: 'relative' }}>
          <button
            type="button"
            className="voice-qos-trigger"
            onClick={() => setShowQosPopover((v) => !v)}
            title="Качество сигнала, звук и перенос звонка"
          >
            <div className="voice-bar-title">
              <span className="voice-live-dot" />
              <span
                style={{
                  overflow: 'hidden',
                  textOverflow: 'ellipsis',
                  whiteSpace: 'nowrap',
                }}
              >
                {activeVoiceChannel?.name ?? 'Голосовой зал'}
              </span>
            </div>
            <div className="voice-bar-sub" style={{ display: 'flex', alignItems: 'center', gap: 5 }}>
              <Signal size={11} color="var(--status-online)" style={{ flexShrink: 0 }} />
              <span
                style={{
                  overflow: 'hidden',
                  textOverflow: 'ellipsis',
                  whiteSpace: 'nowrap',
                }}
              >
                {deafened
                  ? 'Звук выключен'
                  : effectiveMicMuted
                    ? 'Микрофон выкл.'
                    : `14 мс · Прямой`}
              </span>
            </div>
          </button>

          {showQosPopover && (
            <div className="voice-qos-popover" role="menu">
              <div className="topbar-popover-head">
                <span style={{ whiteSpace: 'nowrap' }}>Качество связи</span>
                <span
                  style={{
                    fontFamily: 'var(--font-mono)',
                    color: 'var(--status-online)',
                    whiteSpace: 'nowrap',
                  }}
                >
                  14 мс · Прямой
                </span>
              </div>
              <div className="qos-metrics-row">
                <span>Потери: 0.0%</span>
                <span>Активно: 1 устр.</span>
              </div>

              <button
                type="button"
                className="btn-ghost"
                style={{ width: '100%', height: 30, fontSize: 11.5, marginBottom: 8, borderRadius: 8 }}
                onClick={() => {
                  onTransferVoiceToThisDevice();
                  setShowQosPopover(false);
                }}
              >
                <Smartphone size={12.5} color="var(--gold-hover)" />
                <span>Перенести звонок на это устройство</span>
              </button>

              <div className="nav-section-title" style={{ padding: '4px 4px 6px' }}>
                Качество голоса
              </div>
              <div style={{ display: 'flex', flexDirection: 'column', gap: 2 }}>
                {AUDIO_PRESETS.map((preset) => {
                  const selected = preset.id === audioPreset;
                  return (
                    <button
                      type="button"
                      key={preset.id}
                      className={`msg-type-item ${selected ? 'selected' : ''}`}
                      onClick={() => {
                        onChangeAudioPreset(preset.id);
                        setShowQosPopover(false);
                      }}
                    >
                      <div style={{ flex: 1, minWidth: 0 }}>
                        <div style={{ fontSize: 12.5, color: 'var(--text-strong)' }}>
                          {preset.label}{' '}
                          <span
                            style={{
                              fontFamily: 'var(--font-mono)',
                              fontSize: 11,
                              color: 'var(--text-muted)',
                            }}
                          >
                            ({preset.bitrate})
                          </span>
                        </div>
                        <div style={{ fontSize: 11, color: 'var(--text-muted)' }}>
                          {preset.desc}
                        </div>
                      </div>
                      {selected && <Check size={12.5} color="var(--gold-hover)" />}
                    </button>
                  );
                })}
              </div>
            </div>
          )}

          <div style={{ display: 'flex', gap: 1, flexShrink: 0 }}>
            <button
              type="button"
              className={`icon-btn ${screenSharing ? 'active' : ''}`}
              style={{ width: 27, height: 27 }}
              onClick={onToggleScreenShare}
              title={screenSharing ? 'Остановить показ экрана' : 'Показать экран'}
            >
              <MonitorUp size={13.5} />
            </button>
            <button
              type="button"
              className={`icon-btn ${effectiveMicMuted ? 'muted-danger' : ''}`}
              style={{ width: 27, height: 27 }}
              onClick={onToggleMic}
              title={effectiveMicMuted ? 'Включить микрофон' : 'Выключить микрофон'}
            >
              {effectiveMicMuted ? <MicOff size={13.5} /> : <Mic size={13.5} />}
            </button>
            <button
              type="button"
              className={`icon-btn ${deafened ? 'muted-danger' : ''}`}
              style={{ width: 27, height: 27 }}
              onClick={onToggleDeafen}
              title={deafened ? 'Включить звук' : 'Выключить звук и микрофон'}
            >
              {deafened ? <HeadphoneOff size={13.5} /> : <Headphones size={13.5} />}
            </button>
            <button
              type="button"
              className="icon-btn"
              style={{ width: 27, height: 27 }}
              onClick={onLeaveVoice}
              title="Отключиться"
            >
              <PhoneOff size={13.5} />
            </button>
          </div>
        </div>
      )}

      {/* User Profile Bar */}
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
              runeId={currentUser.devices[0]?.runeId}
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
