import React, { useMemo, useState } from 'react';
import { MessageSquare, X } from 'lucide-react';
import {
  CONTACTS,
  INITIAL_DM_CHATS,
  INITIAL_GUILDS,
  INITIAL_MESSAGES,
  LOCAL_PROFILES,
  NODES,
} from './data/mockData';
import {
  ChatMessage,
  Contact,
  DirectChat,
  Guild,
  GuildMember,
  LocalProfile,
  MessageAttachment,
  PrivacyLevel,
  VoiceNote,
} from './types/rune';
import { AddServerModal } from './components/AddServerModal';
import { ChannelSidebar } from './components/ChannelSidebar';
import { ChatHall } from './components/ChatHall';
import { GuildRail } from './components/GuildRail';
import { InspectorDrawer } from './components/InspectorDrawer';
import { LockScreen } from './components/LockScreen';
import { NewChatModal } from './components/NewChatModal';
import { ProfileCard } from './components/ProfileCard';
import { ProfilePage } from './components/ProfilePage';
import { SettingsModal } from './components/SettingsModal';

function formatNowTime(): string {
  const now = new Date();
  return `${String(now.getHours()).padStart(2, '0')}:${String(now.getMinutes()).padStart(2, '0')}`;
}

export const App: React.FC = () => {
  const [locked, setLocked] = useState(false);
  const [profiles, setProfiles] = useState<LocalProfile[]>(LOCAL_PROFILES);
  const [activeProfileId, setActiveProfileId] = useState(LOCAL_PROFILES[0].id);

  const [mode, setMode] = useState<'guild' | 'dm'>('guild');
  const [guilds, setGuilds] = useState<Guild[]>(INITIAL_GUILDS);
  const [activeGuildId, setActiveGuildId] = useState(INITIAL_GUILDS[0].id);
  const [activeChannelByGuild, setActiveChannelByGuild] = useState<Record<string, string>>({
    kronverk: 'ch-hall',
    runeforge: 'ch-rf-design',
    northwatch: 'ch-nw-gate',
  });

  const [dmChats, setDmChats] = useState<DirectChat[]>(INITIAL_DM_CHATS);
  const [activeDmId, setActiveDmId] = useState(INITIAL_DM_CHATS[0].id);

  const [messagesByScope, setMessagesByScope] =
    useState<Record<string, ChatMessage[]>>(INITIAL_MESSAGES);
  const [freshMessageId, setFreshMessageId] = useState<string | null>(null);

  const [joinedVoiceChannelId, setJoinedVoiceChannelId] = useState<string | null>('vc-throne');
  const [micMuted, setMicMuted] = useState(false);
  const [deafened, setDeafened] = useState(false);
  const [micWasMutedBeforeDeafen, setMicWasMutedBeforeDeafen] = useState(false);

  const [secretUnlocked, setSecretUnlocked] = useState(false);
  const [antiSpyBlur, setAntiSpyBlur] = useState(true);
  const [showMembers, setShowMembers] = useState(true);

  const [showAddServer, setShowAddServer] = useState(false);
  const [showNewChat, setShowNewChat] = useState(false);
  const [showProfilePage, setShowProfilePage] = useState(false);
  const [showSettings, setShowSettings] = useState(false);
  const [inspectedMember, setInspectedMember] = useState<GuildMember | null>(null);

  const [toast, setToast] = useState<string | null>(null);

  const notify = (text: string) => {
    setToast(text);
    window.setTimeout(() => {
      setToast((curr) => (curr === text ? null : curr));
    }, 2600);
  };

  const currentUser = useMemo(
    () => profiles.find((p) => p.id === activeProfileId) ?? profiles[0],
    [profiles, activeProfileId],
  );

  const activeGuild = useMemo(
    () => guilds.find((g) => g.id === activeGuildId) ?? guilds[0],
    [guilds, activeGuildId],
  );

  const activeChannel = useMemo(() => {
    const chId = activeChannelByGuild[activeGuild.id];
    return (
      activeGuild.channels.find((c) => c.id === chId && c.kind === 'text') ??
      activeGuild.channels.find((c) => c.kind === 'text')!
    );
  }, [activeGuild, activeChannelByGuild]);

  const activeDm = useMemo(
    () => dmChats.find((c) => c.id === activeDmId) ?? dmChats[0],
    [dmChats, activeDmId],
  );

  const currentScopeId = mode === 'guild' ? activeChannel.id : activeDm.id;
  const currentMessages = messagesByScope[currentScopeId] ?? [];

  const dmUnreadTotal = useMemo(
    () => dmChats.reduce((acc, c) => acc + c.unreadCount, 0),
    [dmChats],
  );

  // Coordinated Deafen + Mic Mute (like Discord: deafening crosses out both!)
  const handleToggleDeafen = () => {
    if (!deafened) {
      setMicWasMutedBeforeDeafen(micMuted);
      setDeafened(true);
      setMicMuted(true);
    } else {
      setDeafened(false);
      setMicMuted(micWasMutedBeforeDeafen);
    }
  };

  const handleToggleMic = () => {
    if (deafened) {
      setDeafened(false);
      setMicMuted(false);
    } else {
      setMicMuted((m) => !m);
    }
  };

  const handleUpdateProfile = (patch: Partial<LocalProfile>) => {
    setProfiles((prev) =>
      prev.map((p) => (p.id === currentUser.id ? { ...p, ...patch } : p)),
    );
    setGuilds((prev) =>
      prev.map((g) => ({
        ...g,
        members: g.members.map((m) =>
          m.id === 'me'
            ? {
                ...m,
                displayName: patch.displayName ?? m.displayName,
                title: patch.title ?? m.title,
                bio: patch.bio ?? m.bio,
                status: patch.status ?? m.status,
                runeSlots: patch.runeSlots ?? m.runeSlots,
              }
            : m,
        ),
      })),
    );
  };

  const handleRevokeDevice = (deviceId: string) => {
    const nextDevices = currentUser.devices.filter((d) => d.id !== deviceId);
    handleUpdateProfile({
      devices: nextDevices,
      devicesCount: nextDevices.length,
    });
    notify('Руна устройства отозвана');
  };

  const handleSendMessage = (
    body: string,
    privacyLevel: PrivacyLevel,
    replyTo?: { senderName: string; excerpt: string },
    attachment?: MessageAttachment,
    voiceNote?: VoiceNote,
  ) => {
    const now = formatNowTime();
    const newMsg: ChatMessage = {
      id: `msg-${Date.now()}-${Math.random().toString(16).slice(2, 6)}`,
      scopeId: currentScopeId,
      senderId: 'me',
      senderName: currentUser.displayName,
      body,
      createdAt: now,
      privacyLevel,
      replyTo,
      attachment,
      voiceNote,
    };

    setMessagesByScope((prev) => ({
      ...prev,
      [currentScopeId]: [...(prev[currentScopeId] ?? []), newMsg],
    }));
    setFreshMessageId(newMsg.id);

    if (mode === 'dm') {
      setDmChats((prev) =>
        prev.map((c) =>
          c.id === activeDm.id
            ? {
                ...c,
                lastMessagePreview: voiceNote
                  ? 'Голосовое сообщение'
                  : attachment
                    ? attachment.filename
                    : body,
                lastActivity: now,
              }
            : c,
        ),
      );
    }
  };

  const handleAutoAttachFile = (privacyLevel: PrivacyLevel) => {
    const attachment: MessageAttachment = {
      id: `att-${Date.now()}`,
      filename: 'document-encrypted.tar.zst',
      sizeLabel: '12.4 МБ',
    };
    handleSendMessage('Отправил файл.', privacyLevel, undefined, attachment);
    notify('Файл зашифрован и отправлен автоматически');
  };

  const handleEditMessage = (msgId: string, newBody: string) => {
    setMessagesByScope((prev) => ({
      ...prev,
      [currentScopeId]: (prev[currentScopeId] ?? []).map((m) =>
        m.id === msgId ? { ...m, body: newBody, edited: true } : m,
      ),
    }));
  };

  const handleDeleteMessage = (msgId: string) => {
    setMessagesByScope((prev) => ({
      ...prev,
      [currentScopeId]: (prev[currentScopeId] ?? []).filter((m) => m.id !== msgId),
    }));
  };

  const handleCreateServer = (
    name: string,
    seed: string,
    joinPolicy: Guild['joinPolicy'],
  ) => {
    const id = `guild-${Date.now()}`;
    const chId = `ch-${id}-main`;
    const newGuild: Guild = {
      id,
      name,
      runeSeed: seed,
      mlsEpoch: 1,
      primaryNode: 'auto.rune.network',
      joinPolicy,
      unreadTotal: 0,
      roles: [{ id: 'owner', name: 'Создатель' }],
      members: [
        {
          id: 'me',
          displayName: currentUser.displayName,
          title: currentUser.title,
          bio: currentUser.bio,
          roleId: 'owner',
          status: currentUser.status,
          runeSlots: currentUser.runeSlots,
        },
      ],
      channels: [
        {
          id: chId,
          name: 'общий',
          kind: 'text',
          category: 'Текстовые',
          topic: 'Новый сервер',
          privacyType: 'common',
        },
        {
          id: `vc-${id}-voice`,
          name: 'Голос',
          kind: 'voice',
          category: 'Голосовые',
          voicePeers: [],
        },
      ],
    };
    setGuilds((prev) => [...prev, newGuild]);
    setActiveChannelByGuild((prev) => ({ ...prev, [id]: chId }));
    setActiveGuildId(id);
    setMode('guild');
    notify(`Сервер «${name}» создан`);
  };

  const handleCreateDmChat = (contact: Contact, chatType: PrivacyLevel) => {
    const existing = dmChats.find(
      (c) => c.peerId === contact.id && c.chatType === chatType,
    );
    if (existing) {
      setActiveDmId(existing.id);
      setMode('dm');
      return;
    }

    const id = `dm-${contact.id}-${chatType}-${Date.now()}`;
    const newChat: DirectChat = {
      id,
      peerId: contact.id,
      peerName: contact.displayName,
      peerStatus: contact.status,
      chatType,
      unreadCount: 0,
      lastMessagePreview: 'Новый чат',
      lastActivity: formatNowTime(),
    };

    setDmChats((prev) => [newChat, ...prev]);
    setActiveDmId(id);
    setMode('dm');
  };

  if (locked) {
    return (
      <LockScreen
        profiles={profiles}
        activeProfileId={activeProfileId}
        onUnlock={(profileId) => {
          setActiveProfileId(profileId);
          setLocked(false);
        }}
      />
    );
  }

  return (
    <div className="rune-shell">
      <GuildRail
        mode={mode}
        guilds={guilds}
        activeGuildId={activeGuild.id}
        dmUnreadTotal={dmUnreadTotal}
        onSelectDmMode={() => setMode('dm')}
        onSelectGuild={(guildId) => {
          setMode('guild');
          setActiveGuildId(guildId);
        }}
        onOpenAddServer={() => setShowAddServer(true)}
        onLockApp={() => {
          setSecretUnlocked(false);
          setLocked(true);
        }}
      />

      <ChannelSidebar
        mode={mode}
        guild={activeGuild}
        activeChannelId={activeChannel.id}
        dmChats={dmChats}
        activeDmId={activeDm.id}
        currentUser={currentUser}
        joinedVoiceChannelId={joinedVoiceChannelId}
        micMuted={micMuted}
        deafened={deafened}
        onSelectChannel={(chId) =>
          setActiveChannelByGuild((prev) => ({ ...prev, [activeGuild.id]: chId }))
        }
        onToggleVoiceChannel={(chId) =>
          setJoinedVoiceChannelId((curr) => (curr === chId ? null : chId))
        }
        onLeaveVoice={() => setJoinedVoiceChannelId(null)}
        onToggleMic={handleToggleMic}
        onToggleDeafen={handleToggleDeafen}
        onSelectDm={(dmId) => {
          setActiveDmId(dmId);
          setDmChats((prev) =>
            prev.map((c) => (c.id === dmId ? { ...c, unreadCount: 0 } : c)),
          );
        }}
        onOpenNewChat={() => setShowNewChat(true)}
        onOpenProfile={() => setShowProfilePage(true)}
        onOpenSettings={() => setShowSettings(true)}
      />

      <ChatHall
        mode={mode}
        channel={activeChannel}
        dmChat={activeDm}
        messages={currentMessages}
        freshMessageId={freshMessageId}
        secretUnlocked={secretUnlocked}
        antiSpyBlur={antiSpyBlur}
        showMembers={showMembers}
        selfRuneId={currentUser.runeSlots[0] ?? undefined}
        onUnlockSecretLayer={() => setSecretUnlocked(true)}
        onLockSecretLayer={() => setSecretUnlocked(false)}
        onToggleAntiSpyBlur={() => setAntiSpyBlur((b) => !b)}
        onBurnSuperSecret={() => {
          setMessagesByScope((prev) => ({ ...prev, [currentScopeId]: [] }));
          notify('Сессия сожжена');
        }}
        onSendMessage={(text, lvl, reply) => handleSendMessage(text, lvl, reply)}
        onSendVoiceNote={(note, lvl) => handleSendMessage('', lvl, undefined, undefined, note)}
        onAutoAttachFile={handleAutoAttachFile}
        onEditMessage={handleEditMessage}
        onDeleteMessage={handleDeleteMessage}
        onToggleMembers={() => setShowMembers((v) => !v)}
      />

      {mode === 'guild' && (
        <InspectorDrawer
          guild={activeGuild}
          open={showMembers}
          selfRuneId={currentUser.runeSlots[0] ?? undefined}
          onSelectMember={(member) => {
            if (member.id === 'me') {
              setShowProfilePage(true);
            } else {
              setInspectedMember(member);
            }
          }}
        />
      )}

      {/* Full-Screen Discord-Style Profile Page */}
      {showProfilePage && (
        <ProfilePage
          profile={currentUser}
          onClose={() => setShowProfilePage(false)}
          onUpdateProfile={handleUpdateProfile}
          onRevokeDevice={handleRevokeDevice}
          onNotify={notify}
        />
      )}

      {/* Compact Carved-Rune Profile Card Modal when clicking another member */}
      {inspectedMember && (
        <div className="modal-backdrop" onClick={() => setInspectedMember(null)}>
          <div
            style={{ position: 'relative', width: '100%', maxWidth: 400, animation: 'modalCardIn 0.24s var(--ease-out)' }}
            onClick={(e) => e.stopPropagation()}
          >
            <button
              type="button"
              className="icon-btn member-card-close"
              onClick={() => setInspectedMember(null)}
              aria-label="Закрыть"
            >
              <X size={15} />
            </button>
            <ProfileCard
              displayName={inspectedMember.displayName}
              title={inspectedMember.title}
              bio={inspectedMember.bio}
              status={inspectedMember.status}
              runeSlots={inspectedMember.runeSlots}
              footerAction={
                <button
                  type="button"
                  className="btn-primary"
                  style={{ width: '100%' }}
                  onClick={() => {
                    handleCreateDmChat(
                      {
                        id: inspectedMember.id,
                        displayName: inspectedMember.displayName,
                        status: inspectedMember.status,
                      },
                      'common',
                    );
                    setInspectedMember(null);
                  }}
                >
                  <MessageSquare size={14} />
                  <span>Написать сообщение</span>
                </button>
              }
            />
          </div>
        </div>
      )}

      {showNewChat && (
        <NewChatModal
          contacts={CONTACTS}
          onClose={() => setShowNewChat(false)}
          onCreateChat={handleCreateDmChat}
        />
      )}

      {showAddServer && (
        <AddServerModal
          onClose={() => setShowAddServer(false)}
          onCreateServer={handleCreateServer}
          onJoinInvite={() => notify('Приглашение принято, сервер подключается…')}
        />
      )}

      {showSettings && (
        <SettingsModal
          profile={currentUser}
          activeGuild={activeGuild}
          nodes={NODES}
          antiSpyDefault={antiSpyBlur}
          onToggleAntiSpyDefault={() => setAntiSpyBlur((b) => !b)}
          onClose={() => setShowSettings(false)}
          onNotify={notify}
        />
      )}

      {toast && (
        <div className="toast" role="status">
          {toast}
        </div>
      )}
    </div>
  );
};

export default App;
