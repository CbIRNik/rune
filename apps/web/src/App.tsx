import React, { useCallback, useEffect, useMemo, useState } from 'react';
import { MessageSquare, Shield, UserMinus, X } from 'lucide-react';
import {
  clearSessionDaemonConfig,
  daemonClient,
  DaemonConnectionConfig,
  DaemonConnectionStatus,
  DaemonEvent,
  fromWirePrivacy,
  isHex64,
  loadSessionDaemonConfig,
  toWirePrivacy,
} from './api/daemonClient';
import {
  CONTACTS as INITIAL_CONTACTS,
  INITIAL_DM_CHATS,
  INITIAL_GUILDS,
  INITIAL_MESSAGES,
  LOCAL_PROFILES,
  NODES,
} from './data/mockData';
import {
  AudioQualityPreset,
  canDowngradeChatLevel,
  ChannelKind,
  ChatMessage,
  Contact,
  DEFAULT_WIPE_POLICY,
  DirectChat,
  Guild,
  GuildMember,
  LargeFileStrategyChoice,
  LocalProfile,
  MessageAttachment,
  NodeDescriptor,
  PRIVACY_META,
  PrivacyLevel,
  VaultSyncMode,
  VoiceNote,
  WipePolicyConfig,
} from './types/rune';
import { AddServerModal } from './components/AddServerModal';
import { ChannelSidebar } from './components/ChannelSidebar';
import { ChatHall } from './components/ChatHall';
import {
  CreateChannelModal,
  GuildInviteModal,
  LargeFileModal,
} from './components/GuildModals';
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

const PREVIEW_BIP39_WORDS = [
  'frost', 'basalt', 'iron', 'hearth', 'north', 'rune', 'timber', 'glacier',
  'anvil', 'fjord', 'ember', 'granite', 'cipher', 'harbor', 'lantern', 'shield',
  'quartz', 'raven', 'cedar', 'beacon', 'summit', 'hollow', 'valley', 'spruce',
];

function generatePreviewMnemonic(count: 12 | 24): string {
  const pool = [...PREVIEW_BIP39_WORDS];
  for (let i = pool.length - 1; i > 0; i -= 1) {
    const j = Math.floor(Math.random() * (i + 1));
    [pool[i], pool[j]] = [pool[j], pool[i]];
  }
  return pool.slice(0, count).join(' ');
}

export const App: React.FC = () => {
  const [locked, setLocked] = useState(false);
  const [profiles, setProfiles] = useState<LocalProfile[]>(LOCAL_PROFILES);
  const [activeProfileId, setActiveProfileId] = useState(LOCAL_PROFILES[0].id);

  // Live rune-daemon IPC connection state
  const [daemonStatus, setDaemonStatus] = useState<DaemonConnectionStatus>('preview');
  const [daemonDetail, setDaemonDetail] = useState<string | undefined>(undefined);
  const [daemonConfig, setDaemonConfig] = useState<DaemonConnectionConfig>(() =>
    loadSessionDaemonConfig(),
  );

  const [mode, setMode] = useState<'guild' | 'dm'>('guild');
  const [guilds, setGuilds] = useState<Guild[]>(INITIAL_GUILDS);
  const [activeGuildId, setActiveGuildId] = useState(INITIAL_GUILDS[0].id);
  const [activeChannelByGuild, setActiveChannelByGuild] = useState<Record<string, string>>({
    kronverk: 'ch-hall',
    runeforge: 'ch-rf-design',
    northwatch: 'ch-nw-gate',
  });

  const [contacts, setContacts] = useState<Contact[]>(INITIAL_CONTACTS);
  const [dmChats, setDmChats] = useState<DirectChat[]>(INITIAL_DM_CHATS);
  const [activeDmId, setActiveDmId] = useState(INITIAL_DM_CHATS[0].id);

  const [messagesByScope, setMessagesByScope] =
    useState<Record<string, ChatMessage[]>>(INITIAL_MESSAGES);
  const [freshMessageId, setFreshMessageId] = useState<string | null>(null);

  const [joinedVoiceChannelId, setJoinedVoiceChannelId] = useState<string | null>('vc-throne');
  const [micMuted, setMicMuted] = useState(false);
  const [deafened, setDeafened] = useState(false);
  const [micWasMutedBeforeDeafen, setMicWasMutedBeforeDeafen] = useState(false);
  const [audioPreset, setAudioPreset] = useState<AudioQualityPreset>('High');

  const [secretUnlocked, setSecretUnlocked] = useState(false);
  const [antiSpyBlur, setAntiSpyBlur] = useState(true);
  const [showMembers, setShowMembers] = useState(true);
  const [vaultMode, setVaultMode] = useState<VaultSyncMode>('auto');

  const [showAddServer, setShowAddServer] = useState(false);
  const [showNewChat, setShowNewChat] = useState(false);
  const [showProfilePage, setShowProfilePage] = useState(false);
  const [showSettings, setShowSettings] = useState(false);
  const [showGuildInvite, setShowGuildInvite] = useState(false);
  const [createChannelKind, setCreateChannelKind] = useState<ChannelKind | null>(null);
  const [inspectedMember, setInspectedMember] = useState<GuildMember | null>(null);

  // Pending large file modal (> active node maxBlobMb)
  const [pendingLargeFile, setPendingLargeFile] = useState<{
    filename: string;
    sizeBytes: number;
    sizeLabel: string;
    sizeMb: number;
    privacyLevel: PrivacyLevel;
  } | null>(null);

  const [toast, setToast] = useState<string | null>(null);

  const notify = useCallback((text: string) => {
    setToast(text);
    window.setTimeout(() => {
      setToast((curr) => (curr === text ? null : curr));
    }, 2800);
  }, []);

  // Subscribe to daemon IPC status & live push events
  useEffect(() => {
    const offStatus = daemonClient.onStatusChange((status, detail) => {
      setDaemonStatus(status);
      setDaemonDetail(detail);
    });

    const offEvents = daemonClient.onEvent((ev: DaemonEvent) => {
      switch (ev.type) {
        case 'profile_locked':
          setSecretUnlocked(false);
          setLocked(true);
          break;
        case 'account_wiped':
          setSecretUnlocked(false);
          setLocked(true);
          notify(`Аварийное стирание выполнено: ${ev.reason}`);
          break;
        case 'dm_chat_invite_received': {
          const level = fromWirePrivacy(ev.chat_level);
          setDmChats((prev) => {
            const exists = prev.find((c) => c.peerRuneId === ev.peer || c.peerId === ev.peer);
            if (exists) {
              return prev.map((c) =>
                c.id === exists.id
                  ? { ...c, pendingAction: { kind: 'invite', chatLevel: level, initiator: 'peer' } }
                  : c,
              );
            }
            const id = `dm-live-${ev.peer.slice(0, 8)}-${Date.now()}`;
            return [
              {
                id,
                peerId: ev.peer,
                peerRuneId: ev.peer,
                peerName: `Контакт ${ev.peer.slice(0, 6)}`,
                peerStatus: 'online',
                chatType: level,
                unreadCount: 1,
                lastMessagePreview: 'Приглашение в личный чат',
                lastActivity: formatNowTime(),
                pendingAction: { kind: 'invite', chatLevel: level, initiator: 'peer' },
              },
              ...prev,
            ];
          });
          notify('Входящее приглашение в личный чат');
          break;
        }
        case 'chat_downgrade_proposed': {
          const fromLvl = fromWirePrivacy(ev.from_level);
          const toLvl = fromWirePrivacy(ev.to_level);
          setDmChats((prev) =>
            prev.map((c) =>
              c.peerRuneId === ev.peer || c.peerId === ev.peer
                ? {
                    ...c,
                    pendingAction: {
                      kind: 'downgrade',
                      fromLevel: fromLvl,
                      toLevel: toLvl,
                      initiator: 'peer',
                    },
                  }
                : c,
            ),
          );
          notify(`Предложено понижение чата до ${PRIVACY_META[toLvl].shortTitle}`);
          break;
        }
        case 'chat_privacy_changed': {
          const newLvl = fromWirePrivacy(ev.new_level);
          setDmChats((prev) =>
            prev.map((c) =>
              c.peerRuneId === ev.peer || c.peerId === ev.peer
                ? { ...c, chatType: newLvl, pendingAction: undefined }
                : c,
            ),
          );
          notify(`Уровень приватности чата изменён: ${PRIVACY_META[newLvl].shortTitle}`);
          break;
        }
        case 'super_secret_burned':
          setDmChats((prev) => {
            const match = prev.find((c) => c.peerRuneId === ev.peer || c.peerId === ev.peer);
            if (match) {
              setMessagesByScope((m) => ({ ...m, [match.id]: [] }));
            }
            return prev;
          });
          notify('Эфемерная сессия сожжена');
          break;
        case 'message_received': {
          const scopeKey = ev.scope_id.startsWith('dm:')
            ? (dmChats.find((c) => `dm:${c.peerRuneId ?? c.peerId}` === ev.scope_id)?.id ?? ev.scope_id)
            : ev.channel_id;
          const incomingMsg: ChatMessage = {
            id: ev.msg_id,
            scopeId: scopeKey,
            senderId: ev.sender,
            senderName: ev.sender.slice(0, 8),
            body: ev.body,
            createdAt: formatNowTime(),
            privacyLevel: fromWirePrivacy(ev.privacy_level),
          };
          setMessagesByScope((prev) => {
            const existing = prev[scopeKey] ?? [];
            if (existing.some((m) => m.id === incomingMsg.id)) return prev;
            return { ...prev, [scopeKey]: [...existing, incomingMsg] };
          });
          break;
        }
        case 'error':
          notify(`Ошибка: ${ev.message}`);
          break;
        default:
          break;
      }
    });

    return () => {
      offStatus();
      offEvents();
    };
  }, [dmChats, notify]);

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
  const homeNodeLimitMb = NODES.find((n) => n.isHome)?.maxBlobMb ?? 25;

  const dmUnreadTotal = useMemo(
    () => dmChats.reduce((acc, c) => acc + c.unreadCount, 0),
    [dmChats],
  );

  const handleConnectDaemon = async (cfg: DaemonConnectionConfig) => {
    setDaemonConfig(cfg);
    const health = await daemonClient.connect(cfg);
    notify(`Подключено к rune-daemon v${health.daemon_version}`);
    try {
      const evs = await daemonClient.sendCommand({ type: 'list_local_profiles' });
      const listEv = evs.find((e) => e.type === 'local_profiles');
      if (listEv && listEv.type === 'local_profiles' && listEv.profiles.length > 0) {
        setProfiles((prev) => {
          const mapped: LocalProfile[] = listEv.profiles.map((p) => ({
            id: p.profile_id,
            displayName: p.display_name,
            title: 'Профиль rune-daemon',
            bio: 'Связано с локальным демоном Rune.',
            runeId: p.rune_id,
            status: 'online',
            devicesCount: 1,
            biometricEnabled: p.biometric_enabled,
            runeSlots: ['othala', 'algiz', null, null, null],
            devices: [
              {
                id: 'dev-daemon-local',
                label: 'Текущее устройство (rune-daemon)',
                runeId: 'othala',
                activeNow: true,
                lastSeen: 'Сейчас в сети',
              },
            ],
          }));
          return mapped.length > 0 ? mapped : prev;
        });
      }
    } catch {
      // Keep existing profiles if listing failed.
    }
  };

  const handleDisconnectDaemon = () => {
    daemonClient.disconnect(true);
    clearSessionDaemonConfig();
    setDaemonConfig({ baseUrl: daemonConfig.baseUrl, token: '' });
    notify('Переключено в режим автономного превью');
  };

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
      if (daemonClient.isConnected() && activeDm.peerRuneId && isHex64(activeDm.peerRuneId)) {
        void daemonClient.sendCommand({
          type: 'send_direct_message',
          peer: activeDm.peerRuneId,
          privacy_level: toWirePrivacy(privacyLevel),
          body,
          reply_to: null,
          large_file_strategy: attachment?.deliveryMode === 'p2p' ? 'P2POnly' : null,
        });
      }
    }
  };

  const handlePickFile = (
    fileInfo: { filename: string; sizeBytes: number; sizeLabel: string },
    privacyLevel: PrivacyLevel,
  ) => {
    const sizeMb = fileInfo.sizeBytes / (1024 * 1024);
    if (sizeMb > homeNodeLimitMb && privacyLevel === 'common') {
      setPendingLargeFile({
        ...fileInfo,
        sizeMb,
        privacyLevel,
      });
      return;
    }

    const attachment: MessageAttachment = {
      id: `att-${Date.now()}`,
      filename: fileInfo.filename,
      sizeLabel: fileInfo.sizeLabel,
      sizeBytes: fileInfo.sizeBytes,
      deliveryMode: privacyLevel === 'common' ? 'node' : 'p2p',
      storageNode: privacyLevel === 'common' ? activeGuild.primaryNode : undefined,
    };
    handleSendMessage('', privacyLevel, undefined, attachment);
    notify(
      privacyLevel === 'common'
        ? `Файл «${fileInfo.filename}» зашифрован и отправлен`
        : `Файл «${fileInfo.filename}» отправлен напрямую по P2P`,
    );
  };

  const handleConfirmLargeFile = (
    strategy: LargeFileStrategyChoice,
    selectedNode?: NodeDescriptor,
  ) => {
    if (!pendingLargeFile) return;
    const deliveryMode = strategy === 'p2p_only' ? 'p2p' : 'external_node';
    const storageNode =
      strategy === 'manual_node'
        ? selectedNode?.name
        : strategy === 'auto_public_node'
          ? 'Публичный узел #01 (авто)'
          : undefined;

    const attachment: MessageAttachment = {
      id: `att-${Date.now()}`,
      filename: pendingLargeFile.filename,
      sizeLabel: pendingLargeFile.sizeLabel,
      sizeBytes: pendingLargeFile.sizeBytes,
      deliveryMode,
      storageNode,
    };

    handleSendMessage('', pendingLargeFile.privacyLevel, undefined, attachment);
    setPendingLargeFile(null);
    notify(
      strategy === 'p2p_only'
        ? 'Файл отправляется напрямую по P2P (0 байт на ноде)'
        : `Blob зашифрован и размещён на: ${storageNode}`,
    );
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
    historyVisibility: 'Strict' | 'Shared',
  ) => {
    const id = `guild-${Date.now()}`;
    const chId = `ch-${id}-main`;
    const newGuild: Guild = {
      id,
      name,
      runeSeed: seed,
      mlsEpoch: 1,
      primaryNode: 'frost.rune.local',
      joinPolicy,
      historyVisibility,
      isOwner: true,
      unreadTotal: 0,
      roles: [
        { id: 'owner', name: 'Хранители' },
        { id: 'member', name: 'Участники' },
      ],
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
          topic: 'Общий зал гильдии',
          privacyType: 'common',
        },
        {
          id: `vc-${id}-voice`,
          name: 'Голосовой зал',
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
    notify(`Гильдия «${name}» создана (MLS epoch #1)`);
  };

  const handleCreateChannel = (
    name: string,
    kind: ChannelKind,
    privacyType: PrivacyLevel,
  ) => {
    const chId = `${kind === 'voice' ? 'vc' : 'ch'}-${Date.now()}`;
    setGuilds((prev) =>
      prev.map((g) =>
        g.id === activeGuild.id
          ? {
              ...g,
              channels: [
                ...g.channels,
                {
                  id: chId,
                  name,
                  kind,
                  category: kind === 'voice' ? 'Голосовые' : 'Текстовые',
                  topic: kind === 'text' ? `Канал уровня ${PRIVACY_META[privacyType].shortTitle}` : undefined,
                  privacyType: kind === 'text' ? privacyType : undefined,
                  voicePeers: kind === 'voice' ? [] : undefined,
                },
              ],
            }
          : g,
      ),
    );
    if (kind === 'text') {
      setActiveChannelByGuild((prev) => ({ ...prev, [activeGuild.id]: chId }));
    }
    notify(`Канал «${name}» создан`);
  };

  const handleJoinInvite = (inviteCode: string) => {
    if (daemonClient.isConnected()) {
      void daemonClient.sendCommand({ type: 'import_rune_link', link: inviteCode });
    }
    notify('Руна приглашения принята — синхронизация гильдии…');
  };

  const handleImportContactRune = (link: string): Contact | null => {
    const cleaned = link.trim();
    if (!cleaned) return null;
    if (daemonClient.isConnected() && cleaned.startsWith('rune://')) {
      void daemonClient.sendCommand({ type: 'import_rune_link', link: cleaned });
    }
    const labelRaw = cleaned
      .replace(/^rune:\/\/user\//i, '')
      .split(/[@/?]/)[0]
      .slice(0, 18);
    const displayName = labelRaw
      ? labelRaw.charAt(0).toUpperCase() + labelRaw.slice(1)
      : 'Новый контакт';
    const newContact: Contact = {
      id: `contact-${Date.now()}`,
      displayName,
      status: 'online',
      runeId: cleaned,
    };
    setContacts((prev) => [newContact, ...prev]);
    notify(`Контакт «${displayName}» добавлен по личной руне`);
    return newContact;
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
      peerRuneId: contact.runeId,
      peerName: contact.displayName,
      peerStatus: contact.status,
      chatType,
      unreadCount: 0,
      lastMessagePreview: `Уровень: ${PRIVACY_META[chatType].shortTitle}`,
      lastActivity: formatNowTime(),
      pendingAction: {
        kind: 'invite',
        chatLevel: chatType,
        initiator: 'self',
      },
    };

    setDmChats((prev) => [newChat, ...prev]);
    setActiveDmId(id);
    setMode('dm');

    if (daemonClient.isConnected() && contact.runeId && isHex64(contact.runeId)) {
      void daemonClient.sendCommand({
        type: 'create_dm_chat',
        peer: contact.runeId,
        chat_level: toWirePrivacy(chatType),
      });
    }
    notify(`Чат с ${contact.displayName} (${PRIVACY_META[chatType].shortTitle}) создан`);
  };

  const handleProposeDmDowngrade = (dmId: string, newLevel: PrivacyLevel) => {
    const targetChat = dmChats.find((c) => c.id === dmId);
    if (!targetChat || !canDowngradeChatLevel(targetChat.chatType, newLevel)) return;

    setDmChats((prev) =>
      prev.map((c) =>
        c.id === dmId
          ? {
              ...c,
              pendingAction: {
                kind: 'downgrade',
                fromLevel: c.chatType,
                toLevel: newLevel,
                initiator: 'self',
              },
            }
          : c,
      ),
    );

    if (daemonClient.isConnected() && targetChat.peerRuneId && isHex64(targetChat.peerRuneId)) {
      void daemonClient.sendCommand({
        type: 'propose_chat_downgrade',
        peer: targetChat.peerRuneId,
        new_level: toWirePrivacy(newLevel),
      });
    }
    notify(`Запрос на понижение чата до ${PRIVACY_META[newLevel].shortTitle} отправлен`);
  };

  const handleAcceptPendingDmAction = (dmId: string) => {
    const chat = dmChats.find((c) => c.id === dmId);
    if (!chat?.pendingAction) return;
    const action = chat.pendingAction;

    if (action.kind === 'downgrade') {
      setDmChats((prev) =>
        prev.map((c) =>
          c.id === dmId
            ? { ...c, chatType: action.toLevel, pendingAction: undefined }
            : c,
        ),
      );
      if (daemonClient.isConnected() && chat.peerRuneId && isHex64(chat.peerRuneId)) {
        void daemonClient.sendCommand({
          type: 'accept_chat_downgrade',
          peer: chat.peerRuneId,
          new_level: toWirePrivacy(action.toLevel),
        });
      }
      notify(`Уровень чата понижен до ${PRIVACY_META[action.toLevel].shortTitle}`);
    } else {
      setDmChats((prev) =>
        prev.map((c) => (c.id === dmId ? { ...c, pendingAction: undefined } : c)),
      );
      if (daemonClient.isConnected() && chat.peerRuneId && isHex64(chat.peerRuneId)) {
        void daemonClient.sendCommand({
          type: 'accept_dm_chat',
          peer: chat.peerRuneId,
          chat_level: toWirePrivacy(action.chatLevel),
        });
      }
      notify(`Согласие подтверждено — чат уровня ${PRIVACY_META[action.chatLevel].shortTitle} активен`);
    }
  };

  const handleDeclinePendingDmAction = (dmId: string) => {
    setDmChats((prev) =>
      prev.map((c) => (c.id === dmId ? { ...c, pendingAction: undefined } : c)),
    );
    notify('Запрос отменён');
  };

  const handleBanMember = (member: GuildMember) => {
    setGuilds((prev) =>
      prev.map((g) =>
        g.id === activeGuild.id
          ? {
              ...g,
              mlsEpoch: g.mlsEpoch + 1,
              members: g.members.filter((m) => m.id !== member.id),
            }
          : g,
      ),
    );
    setInspectedMember(null);
    notify(`${member.displayName} исключён · ключи MLS обновлены (epoch #${activeGuild.mlsEpoch + 1})`);
  };

  const handleCycleMemberRole = (member: GuildMember) => {
    const roles = activeGuild.roles;
    if (roles.length < 2) return;
    const currIdx = roles.findIndex((r) => r.id === member.roleId);
    const nextRole = roles[(currIdx + 1) % roles.length];
    setGuilds((prev) =>
      prev.map((g) =>
        g.id === activeGuild.id
          ? {
              ...g,
              members: g.members.map((m) =>
                m.id === member.id ? { ...m, roleId: nextRole.id } : m,
              ),
            }
          : g,
      ),
    );
    setInspectedMember({ ...member, roleId: nextRole.id });
    notify(`Роль ${member.displayName}: ${nextRole.name}`);
  };

  // Auth / Security actions
  const handleUnlock = async (
    profileId: string | null,
    password: string,
  ): Promise<{ ok: boolean; error?: string }> => {
    if (daemonClient.isConnected()) {
      const evs = await daemonClient.sendCommand({
        type: 'unlock_profile',
        profile_id: profileId,
        password,
      });
      const errEv = evs.find((e) => e.type === 'error');
      if (errEv && errEv.type === 'error') {
        return { ok: false, error: errEv.message };
      }
      const unlockedEv = evs.find((e) => e.type === 'profile_unlocked');
      if (unlockedEv && unlockedEv.type === 'profile_unlocked') {
        setActiveProfileId(unlockedEv.profile_id);
        setLocked(false);
        return { ok: true };
      }
      const wipedEv = evs.find((e) => e.type === 'account_wiped');
      if (wipedEv && wipedEv.type === 'account_wiped') {
        return { ok: false, error: `Сработало стирание: ${wipedEv.reason}` };
      }
    }

    // Preview mode: check if user entered their configured Duress password
    const target =
      (profileId ? profiles.find((p) => p.id === profileId) : profiles.find((p) => p.isHidden)) ??
      profiles[0];
    if (target?.duressPassword && password && password === target.duressPassword) {
      const policy = target.wipePolicy?.on_duress_password ?? DEFAULT_WIPE_POLICY.on_duress_password;
      setMessagesByScope((prev) => {
        const next: Record<string, ChatMessage[]> = {};
        for (const [scope, list] of Object.entries(prev)) {
          next[scope] = list.filter((m) => {
            if (policy.secret_local && m.privacyLevel === 'secret') return false;
            if (policy.shadow_local && m.privacyLevel === 'shadow') return false;
            if (policy.common_local && m.privacyLevel === 'common') return false;
            return true;
          });
        }
        return next;
      });
      setActiveProfileId(target.id);
      setLocked(false);
      notify('Сработал тревожный пароль — защищённые чаты очищены');
      return { ok: true };
    }

    if (target) {
      setActiveProfileId(target.id);
    }
    setLocked(false);
    return { ok: true };
  };

  const handleCreateAccount = async (params: {
    displayName: string;
    password: string;
    hidden: boolean;
    wordCount: 12 | 24;
  }) => {
    if (daemonClient.isConnected()) {
      const evs = await daemonClient.sendCommand({
        type: 'create_account',
        display_name: params.displayName,
        local_password: params.password,
        hidden: params.hidden,
        word_count: params.wordCount,
      });
      const errEv = evs.find((e) => e.type === 'error');
      if (errEv && errEv.type === 'error') {
        throw new Error(errEv.message);
      }
      const createdEv = evs.find((e) => e.type === 'account_created');
      if (createdEv && createdEv.type === 'account_created') {
        const createdProfile: LocalProfile = {
          id: createdEv.profile_id,
          displayName: params.displayName,
          title: 'Новая личность',
          bio: 'Ключи сгенерированы локально в rune-daemon.',
          runeId: createdEv.rune_id,
          status: 'online',
          devicesCount: 1,
          biometricEnabled: false,
          isHidden: params.hidden,
          runeSlots: ['othala', null, null, null, null],
          devices: [
            {
              id: `dev-${Date.now()}`,
              label: 'Текущее устройство',
              runeId: 'othala',
              activeNow: true,
              lastSeen: 'Сейчас в сети',
            },
          ],
        };
        setProfiles((prev) => [...prev, createdProfile]);
        return {
          profileId: createdEv.profile_id,
          mnemonic: createdEv.mnemonic,
          runeId: createdEv.rune_id,
        };
      }
    }

    const id = `prof-${Date.now()}`;
    const tag = Math.random().toString(36).slice(2, 6);
    const slug = params.displayName.toLowerCase().replace(/\s+/g, '').slice(0, 10) || 'rune';
    const runeId = `${slug}#${tag}`;
    const mnemonic = generatePreviewMnemonic(params.wordCount);
    const newProfile: LocalProfile = {
      id,
      displayName: params.displayName,
      title: 'Путник Севера',
      bio: 'Новая личность Rune.',
      runeId,
      status: 'online',
      devicesCount: 1,
      biometricEnabled: true,
      isHidden: params.hidden,
      runeSlots: ['othala', 'algiz', null, null, null],
      devices: [
        {
          id: `dev-${Date.now()}`,
          label: 'Текущее устройство',
          runeId: 'othala',
          activeNow: true,
          lastSeen: 'Сейчас в сети',
        },
      ],
    };
    setProfiles((prev) => [...prev, newProfile]);
    return { profileId: id, mnemonic, runeId };
  };

  const handleRecoverAccount = async (params: {
    mode: 'seed' | 'file' | 'qr';
    displayName: string;
    password: string;
    mnemonic?: string;
    vaultNode?: string;
    pairingCode?: string;
    hidden: boolean;
  }): Promise<{ ok: boolean; error?: string }> => {
    if (daemonClient.isConnected() && params.mode === 'seed' && params.mnemonic) {
      const evs = await daemonClient.sendCommand({
        type: 'recover_from_seed',
        mnemonic: params.mnemonic,
        display_name: params.displayName,
        local_password: params.password,
        hidden: params.hidden,
        vault_node: null,
      });
      const errEv = evs.find((e) => e.type === 'error');
      if (errEv && errEv.type === 'error') {
        return { ok: false, error: errEv.message };
      }
      const unlocked = evs.find((e) => e.type === 'profile_unlocked');
      if (unlocked && unlocked.type === 'profile_unlocked') {
        setActiveProfileId(unlocked.profile_id);
        setLocked(false);
        notify('Профиль восстановлен по Перворуне');
        return { ok: true };
      }
    }

    const id = `rec-${Date.now()}`;
    const recovered: LocalProfile = {
      id,
      displayName: params.displayName,
      title: params.mode === 'qr' ? 'Сопряжённое устройство' : 'Восстановлен из сейфа',
      bio: 'Личность и социальный граф восстановлены.',
      runeId: `${params.displayName.toLowerCase().slice(0, 8)}#r9v2`,
      status: 'online',
      devicesCount: 2,
      biometricEnabled: true,
      runeSlots: ['ingwaz', 'algiz', 'othala', null, null],
      devices: [
        {
          id: `dev-${Date.now()}`,
          label: 'Текущее устройство',
          runeId: 'ingwaz',
          activeNow: true,
          lastSeen: 'Сейчас в сети',
        },
      ],
    };
    setProfiles((prev) => [...prev, recovered]);
    setActiveProfileId(id);
    setLocked(false);
    notify(
      params.mode === 'file'
        ? 'Профиль импортирован из .rune-profile'
        : params.mode === 'qr'
          ? 'Устройство успешно сопряжено'
          : 'Профиль восстановлен по Перворуне',
    );
    return { ok: true };
  };

  const handleExportProfileFile = () => {
    const payload = {
      format: 'rune-profile-v1',
      exported_at: new Date().toISOString(),
      rune_id: currentUser.runeId,
      display_name: currentUser.displayName,
      vault_mode: vaultMode,
      guilds_count: guilds.length,
      contacts_count: contacts.length,
      note: 'Encrypted SocialGraph + Device key backup bundle',
    };
    const blob = new Blob([JSON.stringify(payload, null, 2)], { type: 'application/json' });
    const url = URL.createObjectURL(blob);
    const a = document.createElement('a');
    a.href = url;
    a.download = `${currentUser.displayName.toLowerCase()}.rune-profile`;
    a.click();
    URL.revokeObjectURL(url);
    notify('Резервная копия .rune-profile сохранена');
  };

  if (locked) {
    return (
      <LockScreen
        profiles={profiles}
        activeProfileId={activeProfileId}
        daemonStatus={daemonStatus}
        daemonConfig={daemonConfig}
        daemonDetail={daemonDetail}
        onUnlock={handleUnlock}
        onCreateAccount={handleCreateAccount}
        onRecoverAccount={handleRecoverAccount}
        onConnectDaemon={handleConnectDaemon}
        onDisconnectDaemon={handleDisconnectDaemon}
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
          if (daemonClient.isConnected()) {
            void daemonClient.sendCommand({ type: 'lock_profile' });
          }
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
        audioPreset={audioPreset}
        onChangeAudioPreset={(preset) => {
          setAudioPreset(preset);
          notify(`Качество голоса Opus: ${preset}`);
        }}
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
        onOpenCreateChannel={(kind) => setCreateChannelKind(kind)}
        onOpenGuildInvite={() => setShowGuildInvite(true)}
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
        nodeLimitMb={homeNodeLimitMb}
        isPreviewMode={daemonStatus !== 'connected'}
        onUnlockSecretLayer={(pwd) => {
          if (daemonClient.isConnected()) {
            void daemonClient.sendCommand({
              type: 'unlock_secret_layer',
              secret_password: pwd,
            });
          }
          setSecretUnlocked(true);
        }}
        onLockSecretLayer={() => {
          if (daemonClient.isConnected()) {
            void daemonClient.sendCommand({ type: 'lock_secret_layer' });
          }
          setSecretUnlocked(false);
        }}
        onToggleAntiSpyBlur={() => setAntiSpyBlur((b) => !b)}
        onForceEnableAntiSpyBlur={() => setAntiSpyBlur(true)}
        onBurnSuperSecret={(burnForBoth) => {
          if (daemonClient.isConnected() && activeDm.peerRuneId && isHex64(activeDm.peerRuneId)) {
            void daemonClient.sendCommand({
              type: 'close_super_secret_session',
              peer: activeDm.peerRuneId,
              burn_for_both: burnForBoth,
            });
          }
          setMessagesByScope((prev) => ({ ...prev, [currentScopeId]: [] }));
          notify(
            burnForBoth
              ? 'Эфемерная сессия сожжена у обоих участников'
              : 'Эфемерная сессия сожжена локально',
          );
        }}
        onProposeDmDowngrade={handleProposeDmDowngrade}
        onAcceptPendingDmAction={handleAcceptPendingDmAction}
        onDeclinePendingDmAction={handleDeclinePendingDmAction}
        onSendMessage={(text, lvl, reply) => handleSendMessage(text, lvl, reply)}
        onSendVoiceNote={(note, lvl) => handleSendMessage('', lvl, undefined, undefined, note)}
        onPickFile={handlePickFile}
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
            style={{
              position: 'relative',
              width: '100%',
              maxWidth: 408,
              animation: 'modalCardIn 0.24s var(--ease-out)',
            }}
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
                <div style={{ display: 'flex', flexDirection: 'column', gap: 8 }}>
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

                  {activeGuild.isOwner && (
                    <div className="member-mod-row">
                      <button
                        type="button"
                        className="btn-ghost"
                        style={{ flex: 1, height: 32, fontSize: 12 }}
                        onClick={() => handleCycleMemberRole(inspectedMember)}
                      >
                        <Shield size={12.5} />
                        <span>Сменить роль</span>
                      </button>
                      <button
                        type="button"
                        className="btn-danger"
                        style={{ height: 32, fontSize: 12, padding: '0 12px' }}
                        onClick={() => handleBanMember(inspectedMember)}
                        title="Исключить и обновить эпоху MLS"
                      >
                        <UserMinus size={12.5} />
                        <span>Бан</span>
                      </button>
                    </div>
                  )}
                </div>
              }
            />
          </div>
        </div>
      )}

      {showNewChat && (
        <NewChatModal
          contacts={contacts}
          onClose={() => setShowNewChat(false)}
          onCreateChat={handleCreateDmChat}
          onImportContactRune={handleImportContactRune}
        />
      )}

      {showAddServer && (
        <AddServerModal
          onClose={() => setShowAddServer(false)}
          onCreateServer={handleCreateServer}
          onJoinInvite={handleJoinInvite}
        />
      )}

      {createChannelKind && (
        <CreateChannelModal
          guildName={activeGuild.name}
          initialKind={createChannelKind}
          onClose={() => setCreateChannelKind(null)}
          onCreateChannel={handleCreateChannel}
        />
      )}

      {showGuildInvite && (
        <GuildInviteModal
          guild={activeGuild}
          contacts={contacts}
          onClose={() => setShowGuildInvite(false)}
          onInviteContact={(contact) => {
            notify(`MLS Welcome приглашение отправлено: ${contact.displayName}`);
          }}
          onNotify={notify}
        />
      )}

      {pendingLargeFile && (
        <LargeFileModal
          filename={pendingLargeFile.filename}
          sizeLabel={pendingLargeFile.sizeLabel}
          sizeMb={pendingLargeFile.sizeMb}
          nodeLimitMb={homeNodeLimitMb}
          nodes={NODES}
          onClose={() => setPendingLargeFile(null)}
          onConfirm={handleConfirmLargeFile}
        />
      )}

      {showSettings && (
        <SettingsModal
          profile={currentUser}
          activeGuild={activeGuild}
          nodes={NODES}
          antiSpyDefault={antiSpyBlur}
          vaultMode={vaultMode}
          daemonStatus={daemonStatus}
          daemonConfig={daemonConfig}
          daemonDetail={daemonDetail}
          onToggleAntiSpyDefault={() => setAntiSpyBlur((b) => !b)}
          onChangeVaultMode={(m) => {
            setVaultMode(m);
            notify(`Режим сейфа Vault: ${m}`);
          }}
          onSyncVaultNow={() => {
            if (daemonClient.isConnected()) {
              void daemonClient.sendCommand({ type: 'sync_vault' });
            }
            notify('Зашифрованный сейф синхронизирован');
          }}
          onExportProfileFile={handleExportProfileFile}
          onConfigureSecretPin={(pin) => {
            if (daemonClient.isConnected()) {
              void daemonClient.sendCommand({
                type: 'configure_secret_layer',
                secret_password: pin,
              });
            }
            handleUpdateProfile({ secretPinConfigured: true });
            notify('Локальный пароль Secret-слоя обновлён');
          }}
          onChangeLocalPassword={async (oldPassword, newPassword) => {
            if (daemonClient.isConnected()) {
              await daemonClient.sendCommand({
                type: 'change_local_password',
                old_password: oldPassword,
                new_password: newPassword,
              });
            }
            notify('Локальный пароль устройства изменён мгновенно (DEK перешифрован)');
          }}
          onSaveWipePolicy={async (policy: WipePolicyConfig, duressPassword?: string) => {
            if (daemonClient.isConnected()) {
              await daemonClient.sendCommand({
                type: 'update_wipe_policy',
                policy,
              });
            }
            handleUpdateProfile({ wipePolicy: policy, duressPassword });
            notify('Политика экстренного стирания и Duress сохранена');
          }}
          onDeleteAccount={async (deleteEverywhere, confirmPassword) => {
            if (daemonClient.isConnected()) {
              await daemonClient.sendCommand({
                type: 'delete_account',
                delete_everywhere: deleteEverywhere,
                delete_guild_messages: deleteEverywhere,
                confirm_password: confirmPassword,
              });
            }
            setShowSettings(false);
            setSecretUnlocked(false);
            setLocked(true);
            notify(
              deleteEverywhere
                ? 'AccountTombstone опубликован — аккаунт удалён на всех устройствах'
                : 'Локальный профиль удалён с этого устройства',
            );
          }}
          onConnectDaemon={handleConnectDaemon}
          onDisconnectDaemon={handleDisconnectDaemon}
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
