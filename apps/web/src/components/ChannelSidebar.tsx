import React, { useEffect, useMemo, useRef, useState } from 'react';
import { createPortal } from 'react-dom';
import {
  Ban,
  Check,
  ChevronDown,
  ChevronRight,
  Copy,
  Edit3,
  Hash,
  HeadphoneOff,
  Headphones,
  Lock,
  LogOut,
  Maximize2,
  MessageCircle,
  MessageSquare,
  MessagesSquare,
  Mic,
  MicOff,
  Minimize2,
  MonitorUp,
  MoreHorizontal,
  Music,
  PhoneOff,
  Pin,
  Plus,
  Search,
  Settings,
  Signal,
  SlidersHorizontal,
  Trash2,
  User,
  UserMinus,
  UserPlus,
  Users,
  Video,
  VideoOff,
  Volume2,
  X,
} from 'lucide-react';
import { useI18n } from '../i18n';
import {
  AudioQualityPreset,
  ChannelKind,
  Contact,
  DirectChat,
  GroupChat,
  Guild,
  GuildChannel,
  LocalProfile,
  ScreenStreamConfig,
  StreamQualityPreset,
} from '../types/rune';
import { ActiveChatMode } from './ChatHall';
import { ContextMenu, ContextMenuState } from './ContextMenu';
import { PrivacyIcon } from './PrivacyIcon';
import { RuneCrystal3D } from './RuneCrystal3D';
import { AvatarMark } from './RuneEmblem';

interface ChannelSidebarProps {
  mode: ActiveChatMode;
  guild: Guild | null;
  activeChannelId: string | null;
  contacts: Contact[];
  dmChats: DirectChat[];
  activeDmId: string | null;
  groups: GroupChat[];
  activeGroupId: string | null;
  currentUser: LocalProfile;
  privacyModesEnabled: boolean;
  joinedVoiceChannelId: string | null;
  activeVoiceLabel?: string;
  micMuted: boolean;
  deafened: boolean;
  cameraEnabled: boolean;
  screenSharing: boolean;
  musicActive?: boolean;
  invisibleStatus?: boolean;
  audioPreset: AudioQualityPreset;
  streamConfig: ScreenStreamConfig;
  peerVolumes: Record<string, number>;
  onChangeAudioPreset: (preset: AudioQualityPreset) => void;
  onChangeStreamPreset: (preset: StreamQualityPreset) => void;
  onSetPeerVolume: (peerId: string, volume: number) => void;
  onToggleCamera: () => void;
  onOpenScreenShareModal: () => void;
  onOpenMusicInRoom?: () => void;
  onToggleInvisibleStatus?: (invisible: boolean) => void;
  onCopyOwnRuneId?: () => void;
  onTransferVoiceToThisDevice: () => void;
  onSelectChannel: (channelId: string) => void;
  onToggleVoiceChannel: (channelId: string) => void;
  onOpenVoiceChannelChat: (channelId: string) => void;
  onInviteToChannel: (channel: GuildChannel) => void;
  onOpenChannelSettings: (channel: GuildChannel) => void;
  onOpenVoiceRoom: () => void;
  isVoiceFullscreen?: boolean;
  onToggleVoiceFullscreen?: () => void;
  onLeaveVoice: () => void;
  onToggleMic: () => void;
  onToggleDeafen: () => void;
  onSelectDm: (dmId: string) => void;
  onOpenFlatFriendDm: (contact: Contact) => void;
  onRenameDmChat: (chat: DirectChat) => void;
  onDeleteDmChat: (chat: DirectChat) => void;
  onInspectFriend: (contact: Contact) => void;
  onSelectGroup: (groupId: string) => void;
  onLeaveGroup: (groupId: string) => void;
  onOpenNewChat: (preselectedPeerId?: string) => void;
  onOpenCreateGroup: () => void;
  onOpenAddServer: () => void;
  onPinFriend: (peerId: string) => void;
  onRenameFriendLocal: (peerId: string, currentName: string) => void;
  onBlockFriend: (peerId: string) => void;
  onRemoveFriend: (peerId: string) => void;
  onPinGroup: (groupId: string) => void;
  onOpenCreateChannel: (kind: ChannelKind) => void;
  onOpenGuildManage: () => void;
  onOpenProfile: () => void;
  onOpenSettings: () => void;
  onOpenMediaSettings?: () => void;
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
  privacyModesEnabled,
  joinedVoiceChannelId,
  activeVoiceLabel,
  micMuted,
  deafened,
  cameraEnabled,
  screenSharing,
  musicActive = false,
  invisibleStatus = false,
  audioPreset,
  streamConfig,
  peerVolumes,
  onChangeAudioPreset,
  onChangeStreamPreset,
  onSetPeerVolume,
  onToggleCamera,
  onOpenScreenShareModal,
  onOpenMusicInRoom,
  onToggleInvisibleStatus,
  onCopyOwnRuneId,
  onTransferVoiceToThisDevice: _onTransferVoiceToThisDevice,
  onSelectChannel,
  onToggleVoiceChannel,
  onOpenVoiceChannelChat,
  onInviteToChannel,
  onOpenChannelSettings,
  onOpenVoiceRoom,
  isVoiceFullscreen = false,
  onToggleVoiceFullscreen,
  onLeaveVoice,
  onToggleMic,
  onToggleDeafen,
  onSelectDm,
  onOpenFlatFriendDm,
  onRenameDmChat,
  onDeleteDmChat,
  onInspectFriend,
  onSelectGroup,
  onLeaveGroup,
  onOpenNewChat,
  onOpenCreateGroup,
  onOpenAddServer,
  onPinFriend,
  onRenameFriendLocal,
  onBlockFriend,
  onRemoveFriend,
  onPinGroup,
  onOpenCreateChannel,
  onOpenGuildManage,
  onOpenProfile,
  onOpenSettings,
  onOpenMediaSettings,
}) => {
  const { locale, t, privacyMeta, audioPresets, streamPresets } = useI18n();
  const [query, setQuery] = useState('');
  const [showQosPopover, setShowQosPopover] = useState(false);
  const [showMiniProfile, setShowMiniProfile] = useState(false);
  const [copiedId, setCopiedId] = useState(false);
  const [volumePeerId, setVolumePeerId] = useState<string | null>(null);
  const [friendMenuId, setFriendMenuId] = useState<string | null>(null);
  const [ctxMenu, setCtxMenu] = useState<ContextMenuState | null>(null);
  const [collapsedCats, setCollapsedCats] = useState<Record<string, boolean>>({});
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
      if (qosRef.current && !qosRef.current.contains(target)) setShowQosPopover(false);
      if (friendMenuRef.current && !friendMenuRef.current.contains(target)) setFriendMenuId(null);
    };
    window.addEventListener('mousedown', onDown);
    return () => window.removeEventListener('mousedown', onDown);
  }, [showQosPopover, friendMenuId, volumePeerId]);

  useEffect(() => {
    if (!showMiniProfile) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') setShowMiniProfile(false);
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [showMiniProfile]);

  const groupedChannels = useMemo(() => {
    const textChs = (guild?.channels ?? []).filter((c) => c.kind === 'text');
    const forumChs = (guild?.channels ?? []).filter((c) => c.kind === 'forum');
    const voiceChs = (guild?.channels ?? []).filter((c) => c.kind === 'voice');
    return [
      { key: 'text' as ChannelKind, label: locale === 'en' ? 'Text Channels' : 'Текстовые каналы', channels: textChs },
      { key: 'forum' as ChannelKind, label: locale === 'en' ? 'Forums' : 'Форумы', channels: forumChs },
      { key: 'voice' as ChannelKind, label: locale === 'en' ? 'Voice Channels' : 'Голосовые каналы', channels: voiceChs },
    ];
  }, [guild, locale]);

  const visibleFriendsWithChats = useMemo(() => {
    const q = query.trim().toLowerCase();
    const activeContacts = contacts.filter((c) => !c.blocked);
    return activeContacts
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
  }, [contacts, dmChats, query]);

  const visibleGroups = useMemo(() => {
    const q = query.trim().toLowerCase();
    return [...groups]
      .filter((g) => !q || (g.localAlias || g.name).toLowerCase().includes(q))
      .sort((a, b) => (Boolean(a.pinned) === Boolean(b.pinned) ? 0 : a.pinned ? -1 : 1));
  }, [groups, query]);

  const activeVoiceChannel = useMemo(() => {
    if (!joinedVoiceChannelId || !guild) return null;
    return guild.channels.find((c) => c.id === joinedVoiceChannelId) ?? null;
  }, [guild, joinedVoiceChannelId]);

  const memberMap = useMemo(
    () => new Map((guild?.members ?? []).map((m) => [m.id, m])),
    [guild],
  );

  const effectiveMicMuted = micMuted || deafened;
  const knockCount = guild?.knockRequests?.length ?? 0;

  return (
    <aside className="channel-sidebar">
      {mode === 'guild' && guild ? (
        <>
          <div className="sidebar-head">
            <h2 className="sidebar-title">{guild.localAlias || guild.name}</h2>
            <button
              type="button"
              className="icon-btn"
              style={{ position: 'relative' }}
              onClick={onOpenGuildManage}
              title={t('guildManageTitle')}
            >
              <Settings size={14.5} />
              {knockCount > 0 && <span className="mini-dot-badge" />}
            </button>
          </div>

          <div className="sidebar-scroll" key={`guild-${guild.id}`}>
            {groupedChannels.map(({ key: sectionKind, label: localizedCat, channels }) => {
              const isCollapsed = Boolean(collapsedCats[sectionKind]);

              return (
                <div className="nav-section" key={sectionKind}>
                  <div className="nav-section-head">
                    <button
                      type="button"
                      className="nav-section-collapse-btn"
                      onClick={() =>
                        setCollapsedCats((prev) => ({ ...prev, [sectionKind]: !prev[sectionKind] }))
                      }
                    >
                      <span className="nav-section-title" style={{ padding: 0 }}>
                        {localizedCat}
                      </span>
                      {isCollapsed ? <ChevronRight size={12.5} /> : <ChevronDown size={12.5} />}
                    </button>
                    <button
                      type="button"
                      className="nav-section-add prominent"
                      onClick={() => onOpenCreateChannel(sectionKind)}
                      title={
                        sectionKind === 'voice'
                          ? t('createVoiceChannelTitle')
                          : sectionKind === 'forum'
                            ? locale === 'en'
                              ? 'Create forum channel'
                              : 'Создать форум'
                            : t('createTextChannelTitle')
                      }
                    >
                      <Plus size={15} strokeWidth={2.2} />
                    </button>
                  </div>

                  {!isCollapsed &&
                    channels.map((ch) => {
                      if (ch.kind === 'text' || ch.kind === 'forum') {
                        const isActive = activeChannelId === ch.id;
                        const chPrivacy = privacyModesEnabled ? (ch.privacyType ?? 'common') : 'common';
                        const chColor =
                          chPrivacy === 'common'
                            ? isActive
                              ? 'var(--text-strong)'
                              : 'var(--text-muted)'
                            : privacyMeta[chPrivacy].colorVar;
                        return (
                          <div
                            key={ch.id}
                            className={`channel-row-shell ${isActive ? 'active' : ''}`}
                          >
                            <button
                              type="button"
                              className={`nav-row channel-row-main ${isActive ? 'active' : ''}`}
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
                                {ch.kind === 'forum' ? (
                                  <MessagesSquare size={14.5} strokeWidth={1.85} />
                                ) : (
                                  <Hash size={14.5} strokeWidth={1.9} />
                                )}
                              </span>
                              <span className="nav-row-label">{ch.name}</span>
                              {ch.isPrivate && <Lock size={11.5} color="var(--text-faint)" />}
                              {ch.unreadCount && ch.unreadCount > 0 ? (
                                <span className="nav-unread">{ch.unreadCount}</span>
                              ) : null}
                            </button>

                            <div className="channel-row-actions">
                              <button
                                type="button"
                                className="channel-action-icon"
                                onClick={(e) => {
                                  e.stopPropagation();
                                  onInviteToChannel(ch);
                                }}
                                title={locale === 'en' ? 'Invite to channel' : 'Пригласить в канал'}
                              >
                                <UserPlus size={13.5} />
                              </button>
                              <button
                                type="button"
                                className="channel-action-icon"
                                onClick={(e) => {
                                  e.stopPropagation();
                                  onOpenChannelSettings(ch);
                                }}
                                title={locale === 'en' ? 'Channel settings' : 'Настройки канала'}
                              >
                                <Settings size={13.5} />
                              </button>
                            </div>
                          </div>
                        );
                      }

                      const isJoined = joinedVoiceChannelId === ch.id;
                      const isViewingChat = activeChannelId === ch.id;
                      const peersInVoice = [
                        ...(ch.voicePeers ?? []),
                        ...(isJoined && !(ch.voicePeers ?? []).includes('me') ? ['me'] : []),
                      ];

                      return (
                        <div key={ch.id}>
                          <div
                            className={`channel-row-shell ${isJoined || isViewingChat ? 'active' : ''}`}
                          >
                            <button
                              type="button"
                              className={`nav-row channel-row-main ${isJoined || isViewingChat ? 'active' : ''}`}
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
                                style={{
                                  color: isJoined
                                    ? 'var(--gold)'
                                    : isViewingChat
                                      ? 'var(--text-strong)'
                                      : 'var(--text-muted)',
                                }}
                              >
                                <Volume2 size={15} />
                              </span>
                              <span className="nav-row-label">{ch.name}</span>
                              {peersInVoice.length > 0 && (
                                <span className="nav-unread" style={{ color: 'var(--text-muted)' }}>
                                  {peersInVoice.length}
                                </span>
                              )}
                            </button>

                            <div className="channel-row-actions">
                              <button
                                type="button"
                                className="channel-action-icon"
                                onClick={(e) => {
                                  e.stopPropagation();
                                  onOpenVoiceChannelChat(ch.id);
                                }}
                                title={locale === 'en' ? 'Open channel chat' : 'Открыть чат канала'}
                              >
                                <MessageCircle size={13.5} />
                              </button>
                              <button
                                type="button"
                                className="channel-action-icon"
                                onClick={(e) => {
                                  e.stopPropagation();
                                  onInviteToChannel(ch);
                                }}
                                title={locale === 'en' ? 'Invite to voice channel' : 'Пригласить в канал'}
                              >
                                <UserPlus size={13.5} />
                              </button>
                              <button
                                type="button"
                                className="channel-action-icon"
                                onClick={(e) => {
                                  e.stopPropagation();
                                  onOpenChannelSettings(ch);
                                }}
                                title={locale === 'en' ? 'Channel settings' : 'Настройки канала'}
                              >
                                <Settings size={13.5} />
                              </button>
                            </div>
                          </div>

                          {peersInVoice.length > 0 && (
                            <div className="voice-members">
                              {peersInVoice.map((memberId) => {
                                const member = memberMap.get(memberId);
                                if (!member) return null;
                                const isSelf = memberId === 'me';
                                const isMemberMuted = member.muted || (isSelf && effectiveMicMuted);
                                const isSpeaking = !isMemberMuted && (member.speaking || isSelf);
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
                                          ? t('inVoiceSelfTitle')
                                          : `${t('adjustVolumeTitle')} (${vol}%)`
                                      }
                                    >
                                      <div className={isSpeaking ? 'voice-speaking-wrap' : undefined}>
                                        <AvatarMark
                                          name={member.displayName}
                                          crystalSeed={isSelf ? currentUser.runeId : member.id}
                                          avatarUrl={isSelf ? currentUser.avatarUrl : member.avatarUrl}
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

                                    {showVol && (
                                      <div
                                        className="peer-volume-inline"
                                        onClick={(e) => e.stopPropagation()}
                                      >
                                        <div className="peer-volume-head">
                                          <span>{t('volumeLabel')}</span>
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
      ) : mode === 'guild' && !guild ? (
        <>
          <div className="sidebar-head">
            <h2 className="sidebar-title">{locale === 'en' ? 'Guilds' : 'Гильдии'}</h2>
            <button
              type="button"
              className="icon-btn"
              onClick={onOpenAddServer}
              title={t('addServerTitle')}
            >
              <Plus size={15} />
            </button>
          </div>
          <div
            className="sidebar-scroll"
            style={{
              display: 'flex',
              flexDirection: 'column',
              alignItems: 'center',
              justifyContent: 'center',
              textAlign: 'center',
              padding: '28px 18px',
              gap: 12,
            }}
          >
            <div style={{ fontSize: 12.5, color: 'var(--text-muted)', lineHeight: 1.5 }}>
              {locale === 'en'
                ? 'No guilds yet. Create a private E2EE guild or join via rune link.'
                : 'Гильдий пока нет. Создайте закрытую гильдию или войдите по руне.'}
            </div>
            <button
              type="button"
              className="btn-primary"
              style={{ height: 32, padding: '0 14px', fontSize: 12 }}
              onClick={onOpenAddServer}
            >
              <Plus size={13} />
              <span>{t('createGuildBtn')}</span>
            </button>
          </div>
        </>
      ) : (
        <>
          <div className="sidebar-head dm-single-row">
            <div className="sidebar-search" style={{ flex: 1 }}>
              <Search size={13} />
              <input
                value={query}
                onChange={(e) => setQuery(e.target.value)}
                placeholder={t('searchPlaceholder')}
              />
            </div>
            <button
              type="button"
              className="icon-btn dm-add-btn"
              onClick={onOpenCreateGroup}
              title={t('newGroupTitle')}
            >
              <Users size={14} />
            </button>
            <button
              type="button"
              className="icon-btn dm-add-btn"
              onClick={() => onOpenNewChat()}
              title={t('newChatTitle')}
            >
              <Plus size={15} />
            </button>
          </div>

          <div className="sidebar-scroll" key="dm-list">
            {visibleGroups.length > 0 && (
              <div className="nav-section" style={{ marginBottom: 14 }}>
                <div className="nav-section-head">
                  <span className="nav-section-title" style={{ paddingBottom: 0 }}>
                    {t('groupsHeading')}
                  </span>
                </div>

                {visibleGroups.map((grp) => {
                  const isActive = mode === 'group' && activeGroupId === grp.id;
                  const color = privacyModesEnabled
                    ? privacyMeta[grp.chatType].colorVar
                    : 'var(--border-strong)';
                  return (
                    <div key={grp.id} className="group-row-wrap">
                      <button
                        type="button"
                        className={`dm-row ${isActive ? 'active' : ''}`}
                        style={
                          privacyModesEnabled
                            ? {
                                borderColor: isActive
                                  ? color
                                  : `color-mix(in srgb, ${color} 40%, transparent)`,
                                boxShadow: isActive
                                  ? `0 0 0 1px color-mix(in srgb, ${color} 22%, transparent)`
                                  : undefined,
                              }
                            : undefined
                        }
                        onClick={() => onSelectGroup(grp.id)}
                        onContextMenu={(e) => {
                          e.preventDefault();
                          setCtxMenu({
                            x: e.clientX,
                            y: e.clientY,
                            items: [
                              {
                                id: 'open-grp',
                                label: locale === 'en' ? 'Open group' : 'Открыть группу',
                                icon: <MessageSquare size={13} />,
                                onClick: () => onSelectGroup(grp.id),
                              },
                              {
                                id: 'pin-grp',
                                label: grp.pinned ? t('unpinGroup') : t('pinGroup'),
                                icon: <Pin size={13} color="var(--gold-hover)" />,
                                onClick: () => onPinGroup(grp.id),
                              },
                              {
                                id: 'leave-grp',
                                label: locale === 'en' ? 'Leave group' : 'Покинуть группу',
                                icon: <LogOut size={13} />,
                                danger: true,
                                dividerBefore: true,
                                onClick: () => onLeaveGroup(grp.id),
                              },
                            ],
                          });
                        }}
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
                        title={grp.pinned ? t('unpinGroup') : t('pinGroup')}
                      >
                        <Pin size={11} color={grp.pinned ? 'var(--gold-hover)' : undefined} />
                      </button>
                    </div>
                  );
                })}
              </div>
            )}

            <div className="nav-section" style={{ marginBottom: 4 }}>
              <div className="nav-section-head">
                <span className="nav-section-title" style={{ paddingBottom: 0 }}>
                  {t('friendsAndChatsHeading')}
                </span>
              </div>

              {visibleFriendsWithChats.length === 0 && (
                <div
                  style={{
                    padding: '18px 10px',
                    textAlign: 'center',
                    display: 'flex',
                    flexDirection: 'column',
                    alignItems: 'center',
                    gap: 10,
                  }}
                >
                  <div style={{ fontSize: 12, color: 'var(--text-faint)', lineHeight: 1.45 }}>
                    {locale === 'en'
                      ? 'Add a friend via their personal rune link to start an E2EE chat.'
                      : 'Добавьте друга по личной руне, чтобы начать зашифрованный чат.'}
                  </div>
                  <button
                    type="button"
                    className="btn-ghost"
                    style={{ height: 29, padding: '0 12px', fontSize: 11.5 }}
                    onClick={() => onOpenNewChat()}
                  >
                    <Plus size={12} />
                    <span>{t('addByRuneBtn')}</span>
                  </button>
                </div>
              )}

              {visibleFriendsWithChats.map(({ contact, display, chats }) => {
                // Selective per-peer privacy:
                // Multi-tier sub-chats only activate when BOTH we and this friend enabled privacy modes.
                // Otherwise render a clean flat Discord-like single Common E2EE chat row.
                const peerPrivacyActive = Boolean(
                  privacyModesEnabled && contact.privacyModesEnabled,
                );
                if (!peerPrivacyActive) {
                  const commonChat =
                    chats.find((c) => c.chatType === 'common') ?? chats[0] ?? null;
                  const isActive = Boolean(
                    mode === 'dm' && commonChat && commonChat.id === activeDmId,
                  );
                  return (
                    <button
                      key={contact.id}
                      type="button"
                      className={`dm-row flat-discord-dm ${isActive ? 'active' : ''}`}
                      onClick={() => onOpenFlatFriendDm(contact)}
                      onContextMenu={(e) => {
                        e.preventDefault();
                        const items = [
                          {
                            id: 'profile-f',
                            label: locale === 'en' ? 'View profile' : 'Профиль друга',
                            icon: <User size={13} color="var(--gold-hover)" />,
                            onClick: () => onInspectFriend(contact),
                          },
                          {
                            id: 'pin-f',
                            label: contact.pinned ? t('unpin') : t('pinTop'),
                            icon: <Pin size={13} />,
                            onClick: () => onPinFriend(contact.id),
                          },
                          {
                            id: 'rename-f',
                            label: t('renameLocal'),
                            icon: <Edit3 size={13} />,
                            onClick: () => onRenameFriendLocal(contact.id, display),
                          },
                          ...(commonChat
                            ? [
                                {
                                  id: 'del-dm',
                                  label: locale === 'en' ? 'Delete chat' : 'Удалить чат',
                                  icon: <Trash2 size={13} />,
                                  danger: true,
                                  dividerBefore: true,
                                  onClick: () => onDeleteDmChat(commonChat),
                                },
                              ]
                            : []),
                          {
                            id: 'block-f',
                            label: t('addToBlacklist'),
                            icon: <Ban size={13} />,
                            danger: true,
                            dividerBefore: !commonChat,
                            onClick: () => onBlockFriend(contact.id),
                          },
                          {
                            id: 'remove-f',
                            label: t('removeFriend'),
                            icon: <UserMinus size={13} />,
                            danger: true,
                            onClick: () => onRemoveFriend(contact.id),
                          },
                        ];
                        setCtxMenu({ x: e.clientX, y: e.clientY, items });
                      }}
                    >
                      <div className="avatar-wrap">
                        <AvatarMark
                          name={contact.displayName}
                          crystalSeed={contact.runeId || contact.id}
                          avatarUrl={contact.avatarUrl}
                          size={30}
                        />
                        <span
                          className={`status-dot ${contact.status}`}
                          style={{ width: 9, height: 9 }}
                        />
                      </div>
                      <div className="dm-row-body">
                        <div className="dm-row-top">
                          <span className="dm-row-name">
                            {contact.pinned && (
                              <Pin
                                size={10}
                                color="var(--gold)"
                                style={{ marginRight: 4, verticalAlign: '-1px' }}
                              />
                            )}
                            {display}
                          </span>
                          {commonChat?.lastActivity && (
                            <span className="dm-row-time">{commonChat.lastActivity}</span>
                          )}
                        </div>
                        <div className="dm-row-preview">
                          {commonChat?.lastMessagePreview ||
                            (locale === 'en' ? 'Start a conversation' : 'Написать сообщение')}
                        </div>
                      </div>
                    </button>
                  );
                }

                const isExpanded = expandedPeers[contact.id] ?? true;
                const hasMultiple = chats.length > 1;
                const hasActiveChat = mode === 'dm' && chats.some((c) => c.id === activeDmId);
                const isMenuOpen = friendMenuId === contact.id;

                return (
                  <div className="friend-tree-group" key={contact.id}>
                    <div
                      className={`friend-header-row ${!isExpanded && hasActiveChat ? 'has-active-collapsed' : ''}`}
                      onContextMenu={(e) => {
                        e.preventDefault();
                        setCtxMenu({
                          x: e.clientX,
                          y: e.clientY,
                          items: [
                            {
                              id: 'profile-f',
                              label: locale === 'en' ? 'View profile' : 'Профиль друга',
                              icon: <User size={13} color="var(--gold-hover)" />,
                              onClick: () => onInspectFriend(contact),
                            },
                            {
                              id: 'new-dm',
                              label: `${t('newChatWith')} ${display}`,
                              icon: <Plus size={13} />,
                              onClick: () => onOpenNewChat(contact.id),
                            },
                            {
                              id: 'pin-f',
                              label: contact.pinned ? t('unpin') : t('pinTop'),
                              icon: <Pin size={13} />,
                              onClick: () => onPinFriend(contact.id),
                            },
                            {
                              id: 'rename-f',
                              label: t('renameLocal'),
                              icon: <Edit3 size={13} />,
                              onClick: () => onRenameFriendLocal(contact.id, display),
                            },
                            {
                              id: 'block-f',
                              label: t('addToBlacklist'),
                              icon: <Ban size={13} />,
                              danger: true,
                              dividerBefore: true,
                              onClick: () => onBlockFriend(contact.id),
                            },
                            {
                              id: 'remove-f',
                              label: t('removeFriend'),
                              icon: <UserMinus size={13} />,
                              danger: true,
                              onClick: () => onRemoveFriend(contact.id),
                            },
                          ],
                        });
                      }}
                    >
                      <button
                        type="button"
                        className="friend-header-main"
                        aria-expanded={chats.length > 0 ? isExpanded : undefined}
                        onClick={() => {
                          if (chats.length > 0) {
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
                            crystalSeed={contact.runeId || contact.id}
                            avatarUrl={contact.avatarUrl}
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
                        {chats.length > 0 && (!isExpanded || hasMultiple) && (
                          <span
                            className={`friend-chat-count ${!isExpanded && hasActiveChat ? 'active' : ''}`}
                          >
                            {chats.length}
                          </span>
                        )}
                      </button>

                      <div className="friend-header-actions">
                        <button
                          type="button"
                          className="friend-mini-btn"
                          onClick={() => onOpenNewChat(contact.id)}
                          title={`${t('newChatWith')} ${display}`}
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
                          title={t('contactActions')}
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
                              onInspectFriend(contact);
                              setFriendMenuId(null);
                            }}
                          >
                            <User size={12.5} color="var(--gold-hover)" />
                            <span className="msg-type-item-label">
                              {locale === 'en' ? 'View profile' : 'Профиль друга'}
                            </span>
                          </button>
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
                              {contact.pinned ? t('unpin') : t('pinTop')}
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
                            <span className="msg-type-item-label">{t('renameLocal')}</span>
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
                              {t('addToBlacklist')}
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
                            <span className="msg-type-item-label">{t('removeFriend')}</span>
                          </button>
                        </div>
                      )}
                    </div>

                    {isExpanded && chats.length > 0 && (
                      <div className="friend-subchats">
                        {chats.map((chat, chatIdx) => {
                          const isActive = mode === 'dm' && chat.id === activeDmId;
                          const chatColor = privacyMeta[chat.chatType].colorVar;
                          const rawTitle = chat.localAlias || chat.title;
                          const isGenericTierTitle =
                            !rawTitle ||
                            rawTitle === 'Обычный' ||
                            rawTitle === 'Теневой' ||
                            rawTitle === 'Секретный' ||
                            rawTitle === 'Эфемерный' ||
                            rawTitle === 'Common' ||
                            rawTitle === 'Shadow' ||
                            rawTitle === 'Secret' ||
                            rawTitle === 'Ephemeral';
                          const displayChatTitle = isGenericTierTitle
                            ? chatIdx === 0
                              ? locale === 'en'
                                ? 'Main'
                                : 'Основной'
                              : locale === 'en'
                                ? `Chat #${chatIdx + 1}`
                                : `Чат #${chatIdx + 1}`
                            : rawTitle;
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
                              onContextMenu={(e) => {
                                e.preventDefault();
                                setCtxMenu({
                                  x: e.clientX,
                                  y: e.clientY,
                                  items: [
                                    {
                                      id: 'open-dm',
                                      label: locale === 'en' ? 'Open chat' : 'Открыть чат',
                                      icon: <MessageSquare size={13} />,
                                      onClick: () => onSelectDm(chat.id),
                                    },
                                    {
                                      id: 'rename-dm',
                                      label: locale === 'en' ? 'Rename chat' : 'Переименовать чат',
                                      icon: <Edit3 size={13} color="var(--gold-hover)" />,
                                      onClick: () => onRenameDmChat(chat),
                                    },
                                    {
                                      id: 'new-peer-dm',
                                      label: `${t('newChatWith')} ${display}`,
                                      icon: <Plus size={13} />,
                                      onClick: () => onOpenNewChat(contact.id),
                                    },
                                    {
                                      id: 'del-dm',
                                      label: locale === 'en' ? 'Delete chat' : 'Удалить чат',
                                      icon: <Trash2 size={13} />,
                                      danger: true,
                                      dividerBefore: true,
                                      onClick: () => onDeleteDmChat(chat),
                                    },
                                  ],
                                });
                              }}
                              title={`${display} · ${displayChatTitle} (${privacyMeta[chat.chatType].title})`}
                            >
                              <span className="dm-subrow-icon">
                                <PrivacyIcon level={chat.chatType} size={12.5} />
                              </span>
                              <div className="dm-row-body">
                                <div className="dm-row-top">
                                  <span className="dm-subrow-title">{displayChatTitle}</span>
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

      {/* Minimalist Seamless Voice Connection + Flush 58px User Profile Footer */}
      <div className="sidebar-bottom-dock">
        {joinedVoiceChannelId && (
          <div className="voice-dock-card" ref={qosRef}>
            <div className="voice-dock-card-head">
              <button
                type="button"
                className="voice-dock-card-info"
                onClick={onOpenVoiceRoom}
                title={locale === 'en' ? 'Open voice room' : 'Открыть голосовую комнату'}
              >
                <Signal size={14} color="var(--status-online)" style={{ flexShrink: 0 }} />
                <div className="voice-dock-card-text">
                  <div className="voice-dock-card-status">
                    {locale === 'en' ? 'Voice Connected' : 'Голосовая связь'}
                  </div>
                  <div className="voice-dock-card-sub">
                    {activeVoiceLabel ?? activeVoiceChannel?.name ?? t('voiceHallDefault')}
                    {mode === 'guild' && guild ? ` / ${guild.localAlias || guild.name}` : ''}
                  </div>
                </div>
              </button>

              <div className="voice-dock-card-head-actions">
                <button
                  type="button"
                  className={`voice-dock-mini-btn ${showQosPopover ? 'active' : ''}`}
                  onClick={() => setShowQosPopover((v) => !v)}
                  title={
                    locale === 'en'
                      ? 'Connection & audio quality'
                      : 'Настройки подключения и качества'
                  }
                >
                  <SlidersHorizontal size={14} />
                </button>
                <button
                  type="button"
                  className="voice-dock-mini-btn danger"
                  onClick={onLeaveVoice}
                  title={locale === 'en' ? 'Disconnect' : 'Отключиться'}
                >
                  <PhoneOff size={14} />
                </button>
              </div>
            </div>

            <div className="voice-dock-card-actions-grid">
              <button
                type="button"
                className={`voice-dock-action-tile ${cameraEnabled ? 'active' : ''}`}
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
                {cameraEnabled ? <Video size={15} /> : <VideoOff size={15} />}
              </button>
              <button
                type="button"
                className={`voice-dock-action-tile ${screenSharing ? 'active' : ''}`}
                onClick={onOpenScreenShareModal}
                title={locale === 'en' ? 'Screen share' : 'Демонстрация экрана'}
              >
                <MonitorUp size={15} />
              </button>
              <button
                type="button"
                className={`voice-dock-action-tile ${musicActive ? 'active' : ''}`}
                onClick={() => {
                  onOpenVoiceRoom();
                  onOpenMusicInRoom?.();
                }}
                title={locale === 'en' ? 'Music & queue' : 'Музыка и очередь'}
              >
                <Music size={15} />
              </button>
              <button
                type="button"
                className={`voice-dock-action-tile ${isVoiceFullscreen ? 'active' : ''}`}
                onClick={() => {
                  if (onToggleVoiceFullscreen) {
                    onToggleVoiceFullscreen();
                  } else {
                    onOpenVoiceRoom();
                  }
                }}
                title={
                  isVoiceFullscreen
                    ? locale === 'en'
                      ? 'Exit fullscreen'
                      : 'Свернуть экран'
                    : locale === 'en'
                      ? 'Fullscreen voice room'
                      : 'Комната на весь экран'
                }
              >
                {isVoiceFullscreen ? <Minimize2 size={14.5} /> : <Maximize2 size={14.5} />}
              </button>
            </div>

            {showQosPopover && (
              <div className="voice-qos-popover" role="menu">
                <div className="topbar-popover-head">
                  <span style={{ whiteSpace: 'nowrap' }}>{t('qosTitle')}</span>
                  <span
                    style={{
                      fontFamily: 'var(--font-mono)',
                      color: 'var(--status-online)',
                      whiteSpace: 'nowrap',
                    }}
                  >
                    {t('qosDirect')}
                  </span>
                </div>
                <div className="qos-metrics-row">
                  <span>{t('qosLoss')}</span>
                  <span>{t('qosOneDevice')}</span>
                </div>

                {onOpenMediaSettings && (
                  <button
                    type="button"
                    className="btn-ghost"
                    style={{ width: '100%', height: 32, fontSize: 12, marginBottom: 8 }}
                    onClick={() => {
                      setShowQosPopover(false);
                      onOpenMediaSettings();
                    }}
                  >
                    <SlidersHorizontal size={12.5} color="var(--gold-hover)" />
                    <span>
                      {locale === 'en' ? 'Mic, Camera & Codecs' : 'Микрофон, камера и кодеки'}
                    </span>
                  </button>
                )}

                <div className="nav-section-title" style={{ padding: '4px 4px 6px' }}>
                  {t('voiceQualityHeading')}
                </div>
                <div style={{ display: 'flex', flexDirection: 'column', gap: 2 }}>
                  {audioPresets.map((preset) => {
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

                <div className="popup-divider" />
                <div className="qos-stream-head">
                  <span
                    className="nav-section-title"
                    style={{ padding: 0, whiteSpace: 'nowrap' }}
                  >
                    {t('streamQualityShort')}
                  </span>
                  <button
                    type="button"
                    className="qos-stream-cfg-link"
                    onClick={() => {
                      setShowQosPopover(false);
                      onOpenScreenShareModal();
                    }}
                  >
                    <SlidersHorizontal size={11} />
                    <span>{t('streamConfigureShort')}</span>
                  </button>
                </div>
                <div className="qos-stream-chips">
                  {streamPresets.map((preset) => {
                    const selected = streamConfig.preset === preset.id;
                    const shortTag =
                      preset.id === 'CrispText'
                        ? 'IDE 1440p'
                        : `${preset.resolution} · ${preset.fps}`;
                    return (
                      <button
                        key={preset.id}
                        type="button"
                        className={`qos-stream-chip ${selected ? 'active' : ''}`}
                        onClick={() => {
                          onChangeStreamPreset(preset.id);
                        }}
                        title={`${preset.label} (${preset.spec}, ${preset.bitrateLabel})`}
                      >
                        {shortTag}
                      </button>
                    );
                  })}
                </div>
              </div>
            )}
          </div>
        )}

        <div className="user-footer">
          <button
            type="button"
            className={`user-footer-btn ${showMiniProfile ? 'active' : ''}`}
            onClick={() => setShowMiniProfile(true)}
            title={t('openProfileTitle')}
          >
            <div className="avatar-wrap">
              <AvatarMark
                name={currentUser.displayName}
                crystalSeed={currentUser.runeId}
                avatarUrl={currentUser.avatarUrl}
                size={32}
              />
              <span className={`status-dot ${invisibleStatus ? 'offline' : currentUser.status}`} />
            </div>
            <div style={{ minWidth: 0, flex: 1 }}>
              <div className="user-footer-name">{currentUser.displayName}</div>
              <div className="user-footer-sub">
                {invisibleStatus
                  ? locale === 'en'
                    ? 'Invisible'
                    : 'Невидимый'
                  : currentUser.title || t('onlineShort')}
              </div>
            </div>
          </button>

          <div className="user-footer-controls">
            {joinedVoiceChannelId && (
              <>
                <button
                  type="button"
                  className={`user-dock-icon-btn ${effectiveMicMuted ? 'muted' : ''}`}
                  onClick={onToggleMic}
                  title={
                    effectiveMicMuted
                      ? locale === 'en'
                        ? 'Unmute microphone'
                        : 'Включить микрофон'
                      : locale === 'en'
                        ? 'Mute microphone'
                        : 'Выключить микрофон'
                  }
                >
                  {effectiveMicMuted ? <MicOff size={15} /> : <Mic size={15} />}
                </button>
                <button
                  type="button"
                  className={`user-dock-icon-btn ${deafened ? 'muted' : ''}`}
                  onClick={onToggleDeafen}
                  title={
                    deafened
                      ? locale === 'en'
                        ? 'Undeafen audio'
                        : 'Включить звук'
                      : locale === 'en'
                        ? 'Deafen audio'
                        : 'Выключить звук'
                  }
                >
                  {deafened ? <HeadphoneOff size={15} /> : <Headphones size={15} />}
                </button>
              </>
            )}
            <button
              type="button"
              className="user-dock-icon-btn"
              onClick={() => {
                setShowMiniProfile(false);
                onOpenSettings();
              }}
              title={t('settingsTitle')}
            >
              <Settings size={15} />
            </button>
          </div>
        </div>
      </div>

      {showMiniProfile &&
        typeof document !== 'undefined' &&
        createPortal(
          <div
            className="modal-backdrop mini-profile-backdrop"
            onClick={() => setShowMiniProfile(false)}
          >
            <div
              className="mini-profile-modal"
              role="dialog"
              aria-modal="true"
              aria-label={t('openProfileTitle')}
              onClick={(e) => e.stopPropagation()}
            >
              <div className="mini-profile-banner">
                <div className="mini-profile-crystal">
                  <RuneCrystal3D
                    seed={currentUser.runeId}
                    cameraDistance={10.2}
                    minDistance={8.4}
                    interactive
                    ariaLabel={`${t('crystalPersonalRelicTag')} — ${currentUser.displayName}`}
                  />
                </div>
                <button
                  type="button"
                  className="mini-profile-close-btn"
                  onClick={() => setShowMiniProfile(false)}
                  aria-label={locale === 'en' ? 'Close' : 'Закрыть'}
                >
                  <X size={15} />
                </button>
                <div className="mini-profile-avatar-anchor">
                  <div className="avatar-wrap">
                    <AvatarMark
                      name={currentUser.displayName}
                      crystalSeed={currentUser.runeId}
                      avatarUrl={currentUser.avatarUrl}
                      size={64}
                      ringColor="rgba(160, 132, 71, 0.42)"
                    />
                    <span
                      className={`status-dot ${invisibleStatus ? 'offline' : currentUser.status}`}
                      style={{ width: 13, height: 13, borderWidth: 2.5 }}
                    />
                  </div>
                </div>
              </div>

              <div className="mini-profile-body">
                <div className="mini-profile-ident">
                  <div className="mini-profile-name">{currentUser.displayName}</div>
                  <div className="mini-profile-subline">
                    {currentUser.title && <span>{currentUser.title}</span>}
                    {currentUser.title && <span>·</span>}
                    <span>
                      {invisibleStatus
                        ? locale === 'en'
                          ? 'Invisible'
                          : 'Невидимый'
                        : t('onlineShort')}
                    </span>
                    {currentUser.devices.length > 0 && (
                      <>
                        <span>·</span>
                        <span>
                          {locale === 'en'
                            ? `${currentUser.devices.length} device${currentUser.devices.length === 1 ? '' : 's'}`
                            : `Устройств: ${currentUser.devices.length}`}
                        </span>
                      </>
                    )}
                  </div>
                </div>

                {currentUser.bio && <p className="mini-profile-bio">{currentUser.bio}</p>}

                <div className="mini-profile-id-block">
                  <div className="mini-profile-field-label">Rune ID</div>
                  <div className="mini-profile-id-row">
                    <code className="mini-profile-id-code">{currentUser.runeId}</code>
                    <button
                      type="button"
                      className="btn-ghost mini-profile-copy-btn"
                      onClick={() => {
                        onCopyOwnRuneId?.();
                        setCopiedId(true);
                        window.setTimeout(() => setCopiedId(false), 1400);
                      }}
                      title={locale === 'en' ? 'Copy personal rune link' : 'Копировать ссылку-руну'}
                    >
                      {copiedId ? (
                        <Check size={13.5} color="var(--gold-hover)" />
                      ) : (
                        <Copy size={13.5} />
                      )}
                      <span>
                        {copiedId
                          ? locale === 'en'
                            ? 'Copied'
                            : 'Скопировано'
                          : locale === 'en'
                            ? 'Copy'
                            : 'Копировать'}
                      </span>
                    </button>
                  </div>
                </div>

                <div className="mini-profile-status-row">
                  <button
                    type="button"
                    className={`mini-status-opt ${!invisibleStatus ? 'active' : ''}`}
                    onClick={() => onToggleInvisibleStatus?.(false)}
                  >
                    <span className="status-dot-inline online" />
                    <span>{locale === 'en' ? 'Online' : 'В сети'}</span>
                  </button>
                  <button
                    type="button"
                    className={`mini-status-opt ${invisibleStatus ? 'active' : ''}`}
                    onClick={() => onToggleInvisibleStatus?.(true)}
                  >
                    <span className="status-dot-inline offline" />
                    <span>{locale === 'en' ? 'Invisible' : 'Невидимый'}</span>
                  </button>
                </div>

                <div className="mini-profile-footer">
                  <button
                    type="button"
                    className="btn-primary mini-profile-action-btn"
                    onClick={() => {
                      setShowMiniProfile(false);
                      onOpenProfile();
                    }}
                  >
                    <User size={14} />
                    <span>
                      {locale === 'en' ? 'Profile & Settings' : 'Открыть профиль и настройки'}
                    </span>
                  </button>
                </div>
              </div>
            </div>
          </div>,
          document.body,
        )}
      <ContextMenu menu={ctxMenu} onClose={() => setCtxMenu(null)} />
    </aside>
  );
};
