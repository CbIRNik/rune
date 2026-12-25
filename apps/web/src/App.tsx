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
  EXPLORE_GUILDS,
  INITIAL_DM_CHATS,
  INITIAL_GROUPS,
  INITIAL_GUILDS,
  INITIAL_MESSAGES,
  LOCAL_PROFILES,
  NODES,
} from './data/mockData';
import {
  AudioQualityPreset,
  canDowngradeChatLevel,
  canForwardMessage,
  ChannelKind,
  ChatMessage,
  Contact,
  DEFAULT_PRIVACY_SETTINGS,
  DEFAULT_WIPE_POLICY,
  DirectChat,
  ExploreGuildItem,
  GROUP_PERM,
  GroupChat,
  Guild,
  GuildMember,
  LargeFileStrategyChoice,
  LocalProfile,
  MessageAttachment,
  NodeDescriptor,
  PairedDevice,
  PRIVACY_META,
  PrivacyLevel,
  UserPrivacySettingsConfig,
  VaultSyncMode,
  VoiceNote,
  WipePolicyConfig,
} from './types/rune';
import { AddServerModal } from './components/AddServerModal';
import { ChannelSidebar } from './components/ChannelSidebar';
import { ActiveChatMode, ChatHall } from './components/ChatHall';
import {
  CreateGroupModal,
  ForwardModal,
  SearchDestination,
  SearchModal,
} from './components/GroupAndSearchModals';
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

const PREVIEW_SEED_WORDS = [
  'север', 'базальт', 'железо', 'очаг', 'мороз', 'руна', 'кедр', 'ледник',
  'молот', 'фьорд', 'искра', 'гранит', 'щит', 'гавань', 'фонарь', 'клинок',
  'кварц', 'ворон', 'ясень', 'маяк', 'вершина', 'долина', 'сосна', 'камень',
];

function generatePreviewMnemonic(count: 12 | 24): string {
  const pool = [...PREVIEW_SEED_WORDS];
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

  const [mode, setMode] = useState<ActiveChatMode>('guild');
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

  const [groups, setGroups] = useState<GroupChat[]>(INITIAL_GROUPS);
  const [activeGroupId, setActiveGroupId] = useState<string | null>(INITIAL_GROUPS[0]?.id ?? null);

  const [messagesByScope, setMessagesByScope] =
    useState<Record<string, ChatMessage[]>>(INITIAL_MESSAGES);
  const [freshMessageId, setFreshMessageId] = useState<string | null>(null);

  const [joinedVoiceChannelId, setJoinedVoiceChannelId] = useState<string | null>('vc-throne');
  const [micMuted, setMicMuted] = useState(false);
  const [deafened, setDeafened] = useState(false);
  const [screenSharing, setScreenSharing] = useState(false);
  const [micWasMutedBeforeDeafen, setMicWasMutedBeforeDeafen] = useState(false);
  const [audioPreset, setAudioPreset] = useState<AudioQualityPreset>('High');

  const [secretUnlocked, setSecretUnlocked] = useState(false);
  const [antiSpyBlur, setAntiSpyBlur] = useState(true);
  const [showMembers, setShowMembers] = useState(true);
  const [vaultMode, setVaultMode] = useState<VaultSyncMode>('auto');

  const [showAddServer, setShowAddServer] = useState(false);
  const [newChatPeerId, setNewChatPeerId] = useState<string | null | undefined>(undefined);
  const [showCreateGroup, setShowCreateGroup] = useState(false);
  const [showSearchModal, setShowSearchModal] = useState(false);
  const [forwardMessage, setForwardMessage] = useState<ChatMessage | null>(null);
  const [showProfilePage, setShowProfilePage] = useState(false);
  const [showSettings, setShowSettings] = useState(false);
  const [showGuildManage, setShowGuildManage] = useState(false);
  const [createChannelKind, setCreateChannelKind] = useState<ChannelKind | null>(null);
  const [inspectedMember, setInspectedMember] = useState<GuildMember | null>(null);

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

  // Global Cmd/Ctrl+K shortcut for Local RAM Search + Escape closes open modals
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === 'k' && !locked) {
        e.preventDefault();
        setShowSearchModal((v) => !v);
      } else if (e.key === 'Escape' && !locked) {
        setShowAddServer(false);
        setNewChatPeerId(undefined);
        setShowCreateGroup(false);
        setShowSearchModal(false);
        setForwardMessage(null);
        setShowSettings(false);
        setShowGuildManage(false);
        setCreateChannelKind(null);
        setInspectedMember(null);
        setPendingLargeFile(null);
      }
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [locked]);

  // Automatic local TTL expiration sweeper (removes expired messages cleanly)
  useEffect(() => {
    const timer = window.setInterval(() => {
      const now = Date.now();
      setMessagesByScope((prev) => {
        let changed = false;
        const next: Record<string, ChatMessage[]> = {};
        for (const [scope, list] of Object.entries(prev)) {
          const filtered = list.filter((m) => !m.expiresAtMs || m.expiresAtMs > now);
          if (filtered.length !== list.length) changed = true;
          next[scope] = filtered;
        }
        return changed ? next : prev;
      });
    }, 1000);
    return () => window.clearInterval(timer);
  }, []);

  // Subscribe to daemon IPC status & live v2 push events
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
        case 'dm_chat_created': {
          const level = fromWirePrivacy(ev.chat_level);
          setDmChats((prev) => {
            if (prev.some((c) => c.id === ev.chat_id)) return prev;
            return [
              {
                id: ev.chat_id,
                peerId: ev.peer,
                peerRuneId: ev.peer,
                peerName: `Контакт ${ev.peer.slice(0, 6)}`,
                peerStatus: 'online',
                chatType: level,
                title: ev.title ?? undefined,
                unreadCount: 1,
                lastMessagePreview: `Создан чат (${PRIVACY_META[level].title})`,
                lastActivity: formatNowTime(),
              },
              ...prev,
            ];
          });
          break;
        }
        case 'chat_privacy_changed': {
          const newLvl = fromWirePrivacy(ev.new_level);
          setDmChats((prev) =>
            prev.map((c) =>
              (ev.chat_id && c.id === ev.chat_id) || c.peerRuneId === ev.peer
                ? { ...c, chatType: newLvl }
                : c,
            ),
          );
          notify(`Уровень приватности чата изменён: ${PRIVACY_META[newLvl].title}`);
          break;
        }
        case 'voice_state_updated':
          if (ev.transferred_from_other_device) {
            notify('Голосовой звонок перенесён на активное устройство');
          }
          break;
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
  }, [notify]);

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

  const activeDm = useMemo(() => {
    const raw = dmChats.find((c) => c.id === activeDmId) ?? dmChats[0];
    const contact = contacts.find((c) => c.id === raw.peerId);
    if (!contact) return raw;
    return {
      ...raw,
      peerName: contact.petname || contact.displayName,
      peerStatus: contact.status,
    };
  }, [dmChats, activeDmId, contacts]);

  const activeGroup = useMemo(
    () => groups.find((g) => g.id === activeGroupId) ?? null,
    [groups, activeGroupId],
  );

  const currentScopeId =
    mode === 'guild'
      ? activeChannel.id
      : mode === 'group' && activeGroup
        ? activeGroup.id
        : activeDm.id;
  const currentMessages = messagesByScope[currentScopeId] ?? [];
  const homeNodeLimitMb = NODES.find((n) => n.isHome)?.maxBlobMb ?? 25;

  const dmUnreadTotal = useMemo(
    () =>
      dmChats.reduce((acc, c) => acc + c.unreadCount, 0) +
      groups.reduce((acc, g) => acc + g.unreadCount, 0),
    [dmChats, groups],
  );

  const mentionCandidates = useMemo(() => {
    if (mode === 'guild') {
      return activeGuild.members.map((m) => m.displayName);
    }
    if (mode === 'group' && activeGroup) {
      return activeGroup.members.map((m) => m.displayName);
    }
    return [activeDm.peerName];
  }, [mode, activeGuild, activeGroup, activeDm]);

  const searchDestinations = useMemo(() => {
    const map: Record<string, SearchDestination> = {};
    for (const g of guilds) {
      for (const ch of g.channels) {
        if (ch.kind === 'text') {
          map[ch.id] = {
            scopeId: ch.id,
            label: `${g.name} / #${ch.name}`,
            kind: 'guild',
            guildId: g.id,
          };
        }
      }
    }
    for (const c of dmChats) {
      const peer = contacts.find((x) => x.id === c.peerId);
      const name = peer?.petname || c.peerName;
      map[c.id] = {
        scopeId: c.id,
        label: `${name} (${c.title || PRIVACY_META[c.chatType].title})`,
        kind: 'dm',
      };
    }
    for (const grp of groups) {
      map[grp.id] = {
        scopeId: grp.id,
        label: `Группа «${grp.localAlias || grp.name}»`,
        kind: 'group',
      };
    }
    return map;
  }, [guilds, dmChats, contacts, groups]);

  const canDowngradeActiveGroup = useMemo(() => {
    if (!activeGroup) return false;
    if (activeGroup.ownerId === 'me') return true;
    const me = activeGroup.members.find((m) => m.id === 'me');
    return Boolean((me?.permissions ?? 0) & GROUP_PERM.DOWNGRADE_PRIVACY);
  }, [activeGroup]);

  const handleConnectDaemon = async (cfg: DaemonConnectionConfig) => {
    setDaemonConfig(cfg);
    const health = await daemonClient.connect(cfg);
    notify(`Подключено к локальному демону v${health.daemon_version}`);
    try {
      const evs = await daemonClient.sendCommand({ type: 'list_local_profiles' });
      const listEv = evs.find((e) => e.type === 'local_profiles');
      if (listEv && listEv.type === 'local_profiles' && listEv.profiles.length > 0) {
        setProfiles((prev) => {
          const mapped: LocalProfile[] = listEv.profiles.map((p) => ({
            id: p.profile_id,
            displayName: p.display_name,
            title: 'Профиль локального демона',
            bio: 'Связано с локальным демоном Rune.',
            runeId: p.rune_id,
            status: 'online',
            biometricEnabled: p.biometric_enabled,
            privacySettings: DEFAULT_PRIVACY_SETTINGS,
            devices: [
              {
                id: 'dev-daemon-local',
                label: 'Текущее устройство',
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
                devices: patch.devices ?? m.devices,
              }
            : m,
        ),
      })),
    );
  };

  const handleUpdatePrivacySettings = (patch: Partial<UserPrivacySettingsConfig>) => {
    const merged: UserPrivacySettingsConfig = {
      ...currentUser.privacySettings,
      ...patch,
    };
    handleUpdateProfile({ privacySettings: merged });
    if (daemonClient.isConnected()) {
      void daemonClient.sendCommand({
        type: 'update_privacy_settings',
        settings: merged,
      });
    }
    notify('Настройки приватности обновлены');
  };

  const handleSetPeerVolume = (peerId: string, volume: number) => {
    const nextVols = { ...currentUser.privacySettings.peer_volumes, [peerId]: volume };
    handleUpdateProfile({
      privacySettings: { ...currentUser.privacySettings, peer_volumes: nextVols },
    });
    if (daemonClient.isConnected() && isHex64(peerId)) {
      void daemonClient.sendCommand({
        type: 'set_peer_volume',
        peer: peerId,
        volume_percent: volume,
      });
    }
  };

  const handleAddDevice = (label: string, runeId: string) => {
    const newDev: PairedDevice = {
      id: `dev-${Date.now()}`,
      label,
      runeId,
      activeNow: false,
      lastSeen: 'Привязано только что',
      fingerprint: `ed25519:${Math.random().toString(16).slice(2, 6)}…${Math.random().toString(16).slice(2, 6)}`,
    };
    handleUpdateProfile({ devices: [...currentUser.devices, newDev] });
    notify(`Руна устройства «${label}» высечена и добавлена в профиль`);
  };

  const handleRevokeDevice = (deviceId: string) => {
    const nextDevices = currentUser.devices.filter((d) => d.id !== deviceId);
    handleUpdateProfile({ devices: nextDevices });
    notify('Руна устройства разбита и отозвана из всех групп');
  };

  const handleSendMessage = (
    body: string,
    privacyLevel: PrivacyLevel,
    replyTo?: { senderName: string; excerpt: string },
    attachment?: MessageAttachment,
    voiceNote?: VoiceNote,
    ttlSecs?: number | null,
  ) => {
    const now = formatNowTime();
    const expiresAtMs = ttlSecs ? Date.now() + ttlSecs * 1000 : undefined;

    // Auto-generate encrypted sender-side link preview when enabled and not Secret/SuperSecret
    let linkPreview: ChatMessage['linkPreview'];
    if (
      currentUser.privacySettings.auto_link_previews &&
      privacyLevel !== 'secret' &&
      privacyLevel !== 'super_secret'
    ) {
      const urlMatch = body.match(/https?:\/\/[^\s]+/i);
      if (urlMatch) {
        const url = urlMatch[0];
        const host = url.replace(/^https?:\/\//i, '').split('/')[0];
        linkPreview = {
          url,
          siteName: host,
          title: `Предпросмотр ссылки (${host})`,
          description: 'Превью собрано и зашифровано отправителем — получатель не делает внешних запросов.',
        };
      }
    }

    const newMsg: ChatMessage = {
      id: `msg-${Date.now()}-${Math.random().toString(16).slice(2, 6)}`,
      scopeId: currentScopeId,
      senderId: 'me',
      senderName: currentUser.displayName,
      body,
      createdAt: now,
      privacyLevel,
      receiptStatus: currentUser.privacySettings.send_read_receipts ? 'delivered' : 'sent',
      expiresAtMs,
      replyTo,
      attachment,
      voiceNote,
      linkPreview,
    };

    setMessagesByScope((prev) => ({
      ...prev,
      [currentScopeId]: [...(prev[currentScopeId] ?? []), newMsg],
    }));
    setFreshMessageId(newMsg.id);

    const previewText = voiceNote
      ? 'Голосовое сообщение'
      : attachment
        ? attachment.filename
        : body;

    if (mode === 'dm') {
      setDmChats((prev) =>
        prev.map((c) =>
          c.id === activeDm.id
            ? { ...c, lastMessagePreview: previewText, lastActivity: now }
            : c,
        ),
      );
      if (daemonClient.isConnected() && activeDm.peerRuneId && isHex64(activeDm.peerRuneId)) {
        void daemonClient.sendCommand({
          type: 'send_direct_message',
          peer: activeDm.peerRuneId,
          chat_id: null,
          privacy_level: toWirePrivacy(privacyLevel),
          body,
          reply_to: null,
          large_file_strategy: attachment?.deliveryMode === 'p2p' ? 'P2POnly' : null,
          voice_meta: voiceNote
            ? { duration_ms: voiceNote.durationSec * 1000, waveform: voiceNote.bars }
            : null,
          link_preview: null,
          ttl_secs: ttlSecs ?? null,
        });
      }
    } else if (mode === 'group' && activeGroup) {
      setGroups((prev) =>
        prev.map((g) =>
          g.id === activeGroup.id
            ? {
                ...g,
                lastMessagePreview: `${currentUser.displayName}: ${previewText}`,
                lastActivity: now,
              }
            : g,
        ),
      );
    }
  };

  /** v2 Unilateral 1-click chat privacy downgrade (from composer privacy button) */
  const handleDowngradeActiveChat = (newLevel: PrivacyLevel) => {
    const now = formatNowTime();
    if (mode === 'dm') {
      const fromLevel = activeDm.chatType;
      if (!canDowngradeChatLevel(fromLevel, newLevel)) return;
      if (fromLevel === 'secret' && !secretUnlocked) {
        notify('Сначала разблокируйте секретный слой паролем');
        return;
      }
      setDmChats((prev) =>
        prev.map((c) => (c.id === activeDm.id ? { ...c, chatType: newLevel } : c)),
      );
      setMessagesByScope((prev) => ({
        ...prev,
        [activeDm.id]: [
          ...(prev[activeDm.id] ?? []),
          {
            id: `sys-${Date.now()}`,
            scopeId: activeDm.id,
            senderId: 'system',
            senderName: 'Система',
            isSystem: true,
            privacyLevel: newLevel,
            createdAt: now,
            body: `Уровень чата понижен: ${PRIVACY_META[fromLevel].title} → ${PRIVACY_META[newLevel].title}. Старые сообщения сохранили исходную защиту.`,
          },
        ],
      }));
      notify(`Уровень чата понижен до «${PRIVACY_META[newLevel].title}»`);
    } else if (mode === 'group' && activeGroup) {
      const fromLevel = activeGroup.chatType;
      if (!canDowngradeChatLevel(fromLevel, newLevel) || newLevel === 'super_secret') return;
      if (!canDowngradeActiveGroup) {
        notify('Нет права на понижение приватности этой группы');
        return;
      }
      setGroups((prev) =>
        prev.map((g) =>
          g.id === activeGroup.id
            ? { ...g, chatType: newLevel, version: g.version + 1 }
            : g,
        ),
      );
      setMessagesByScope((prev) => ({
        ...prev,
        [activeGroup.id]: [
          ...(prev[activeGroup.id] ?? []),
          {
            id: `sys-${Date.now()}`,
            scopeId: activeGroup.id,
            senderId: 'system',
            senderName: 'Система',
            isSystem: true,
            privacyLevel: newLevel,
            createdAt: now,
            body: `Уровень группы понижен: ${PRIVACY_META[fromLevel].title} → ${PRIVACY_META[newLevel].title}.`,
          },
        ],
      }));
      notify(`Уровень группы понижен до «${PRIVACY_META[newLevel].title}»`);
    }
  };

  const handleForwardConfirm = (
    targetScopeId: string,
    targetLabel: string,
    hideOriginalSender: boolean,
  ) => {
    if (!forwardMessage || !canForwardMessage(forwardMessage.privacyLevel)) {
      notify('Пересылка запрещена для Секретных и Эфемерных сообщений');
      return;
    }
    const now = formatNowTime();
    const forwarded: ChatMessage = {
      id: `fwd-${Date.now()}`,
      scopeId: targetScopeId,
      senderId: 'me',
      senderName: currentUser.displayName,
      body: forwardMessage.body,
      createdAt: now,
      privacyLevel: forwardMessage.privacyLevel,
      attachment: forwardMessage.attachment,
      voiceNote: forwardMessage.voiceNote,
      receiptStatus: 'delivered',
      forwardedFrom: {
        senderName: hideOriginalSender ? null : forwardMessage.senderName,
        originalTime: forwardMessage.createdAt,
      },
    };
    setMessagesByScope((prev) => ({
      ...prev,
      [targetScopeId]: [...(prev[targetScopeId] ?? []), forwarded],
    }));
    notify(`Переслано в ${targetLabel}`);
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
        : `Файл «${fileInfo.filename}» отправлен напрямую без узла`,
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
        ? 'Файл передаётся напрямую между устройствами (0 байт на узле)'
        : `Файл зашифрован и размещён на: ${storageNode}`,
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
    autoFailover: boolean,
  ) => {
    const id = `guild-${Date.now()}`;
    const chId = `ch-${id}-main`;
    const newGuild: Guild = {
      id,
      name,
      runeSeed: seed,
      mlsEpoch: 1,
      primaryNode: 'frost.rune.local',
      backupNodes: ['mirror.nord.net'],
      autoFailover,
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
          devices: currentUser.devices,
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
    notify(`Гильдия «${name}» создана`);
  };

  const handleJoinExploreGuild = (item: ExploreGuildItem) => {
    const existing = guilds.find((g) => g.id === item.id);
    if (existing) {
      setActiveGuildId(existing.id);
      setMode('guild');
      return;
    }
    const chId = `ch-${item.id}-main`;
    const joined: Guild = {
      id: item.id,
      name: item.name,
      runeSeed: item.runeSeed,
      mlsEpoch: 12,
      primaryNode: item.primaryNode,
      backupNodes: ['mirror.nord.net'],
      autoFailover: true,
      joinPolicy: item.joinPolicy,
      historyVisibility: 'Shared',
      unreadTotal: 0,
      roles: [{ id: 'member', name: 'Участники' }],
      members: [
        {
          id: 'me',
          displayName: currentUser.displayName,
          title: currentUser.title,
          bio: currentUser.bio,
          roleId: 'member',
          status: currentUser.status,
          devices: currentUser.devices,
        },
      ],
      channels: [
        {
          id: chId,
          name: 'общий',
          kind: 'text',
          category: 'Текстовые',
          topic: item.description,
          privacyType: 'common',
        },
      ],
    };
    setGuilds((prev) => [...prev, joined]);
    setActiveChannelByGuild((prev) => ({ ...prev, [item.id]: chId }));
    setActiveGuildId(item.id);
    setMode('guild');
    notify(`Вы вступили в открытую гильдию «${item.name}»`);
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
                  topic:
                    kind === 'text'
                      ? `Канал уровня «${PRIVACY_META[privacyType].title}»`
                      : undefined,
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
      devices: [
        {
          id: `dev-c-${Date.now()}`,
          label: 'Основное устройство',
          runeId: 'algiz',
          activeNow: true,
          lastSeen: 'Сейчас в сети',
        },
      ],
    };
    setContacts((prev) => [newContact, ...prev]);
    notify(`Контакт «${displayName}» добавлен по личной руне`);
    return newContact;
  };

  /** v2 1-click DM chat creation under a friend's sub-list (no confirmation required) */
  const handleCreateDmChat = (
    contact: Contact,
    chatType: PrivacyLevel,
    title?: string,
  ) => {
    const id = `dm-${contact.id}-${chatType}-${Date.now()}`;
    const newChat: DirectChat = {
      id,
      peerId: contact.id,
      peerRuneId: contact.runeId,
      peerName: contact.petname || contact.displayName,
      peerStatus: contact.status,
      chatType,
      title: title || PRIVACY_META[chatType].title,
      unreadCount: 0,
      lastMessagePreview: `Чат уровня «${PRIVACY_META[chatType].title}»`,
      lastActivity: formatNowTime(),
    };

    setDmChats((prev) => [newChat, ...prev]);
    setActiveDmId(id);
    setMode('dm');

    if (daemonClient.isConnected() && contact.runeId && isHex64(contact.runeId)) {
      void daemonClient.sendCommand({
        type: 'create_dm_chat',
        peer: contact.runeId,
        chat_level: toWirePrivacy(chatType),
        title: title ?? null,
      });
    }
    notify(`Чат с ${contact.petname || contact.displayName} (${PRIVACY_META[chatType].title}) создан`);
  };

  /** v2 1-click Group DM creation */
  const handleCreateGroup = (
    name: string,
    members: Contact[],
    chatType: Exclude<PrivacyLevel, 'super_secret'>,
  ) => {
    const id = `grp-${Date.now()}`;
    const newGroup: GroupChat = {
      id,
      name,
      chatType,
      ownerId: 'me',
      version: 1,
      unreadCount: 0,
      lastMessagePreview: 'Группа создана',
      lastActivity: formatNowTime(),
      members: [
        {
          id: 'me',
          displayName: currentUser.displayName,
          status: currentUser.status,
          permissions: GROUP_PERM.OWNER_ALL,
          isOwner: true,
          devices: currentUser.devices,
        },
        ...members.map((c) => ({
          id: c.id,
          displayName: c.petname || c.displayName,
          status: c.status,
          permissions: GROUP_PERM.INVITE,
          isOwner: false,
          devices: c.devices,
        })),
      ],
    };
    setGroups((prev) => [newGroup, ...prev]);
    setActiveGroupId(id);
    setMode('group');
    notify(`Группа «${name}» (${PRIVACY_META[chatType].title}) создана`);
  };

  const handleToggleGroupPerm = (groupId: string, memberId: string, permBit: number) => {
    setGroups((prev) =>
      prev.map((g) =>
        g.id === groupId
          ? {
              ...g,
              version: g.version + 1,
              members: g.members.map((m) =>
                m.id === memberId ? { ...m, permissions: m.permissions ^ permBit } : m,
              ),
            }
          : g,
      ),
    );
    notify('Права участника обновлены в один клик');
  };

  const handleInviteToGroup = (groupId: string, contact: Contact) => {
    setGroups((prev) =>
      prev.map((g) =>
        g.id === groupId
          ? {
              ...g,
              version: g.version + 1,
              members: [
                ...g.members,
                {
                  id: contact.id,
                  displayName: contact.petname || contact.displayName,
                  status: contact.status,
                  permissions: 0,
                  isOwner: false,
                  devices: contact.devices,
                },
              ],
            }
          : g,
      ),
    );
    notify(`${contact.petname || contact.displayName} добавлен(а) в группу`);
  };

  const handleKickFromGroup = (groupId: string, memberId: string) => {
    setGroups((prev) =>
      prev.map((g) =>
        g.id === groupId
          ? {
              ...g,
              version: g.version + 1,
              members: g.members.filter((m) => m.id !== memberId),
            }
          : g,
      ),
    );
    notify('Участник исключён · ключи группы обновлены');
  };

  const handleLeaveGroup = (groupId: string) => {
    setGroups((prev) => prev.filter((g) => g.id !== groupId));
    setActiveGroupId(null);
    setMode('dm');
    notify('Вы покинули группу');
  };

  const handleApproveKnock = (knockId: string) => {
    const knock = activeGuild.knockRequests?.find((k) => k.id === knockId);
    if (!knock) return;
    setGuilds((prev) =>
      prev.map((g) =>
        g.id === activeGuild.id
          ? {
              ...g,
              knockRequests: (g.knockRequests ?? []).filter((k) => k.id !== knockId),
              members: [
                ...g.members,
                {
                  id: knock.applicantId,
                  displayName: knock.applicantName,
                  title: 'Новый участник',
                  bio: knock.introText,
                  roleId: g.roles[g.roles.length - 1]?.id ?? 'member',
                  status: 'online',
                  devices: [
                    {
                      id: `dev-k-${Date.now()}`,
                      label: 'Основное устройство',
                      runeId: 'ansuz',
                      activeNow: true,
                      lastSeen: 'Сейчас в сети',
                    },
                  ],
                },
              ],
            }
          : g,
      ),
    );
    notify(`Заявка ${knock.applicantName} одобрена — отправлен ключ доступа`);
  };

  const handleRejectKnock = (knockId: string) => {
    setGuilds((prev) =>
      prev.map((g) =>
        g.id === activeGuild.id
          ? {
              ...g,
              knockRequests: (g.knockRequests ?? []).filter((k) => k.id !== knockId),
            }
          : g,
      ),
    );
    notify('Заявка отклонена');
  };

  const handleMigrateGuildNode = (newHost: string) => {
    setGuilds((prev) =>
      prev.map((g) =>
        g.id === activeGuild.id
          ? { ...g, primaryNode: newHost, mlsEpoch: g.mlsEpoch + 1 }
          : g,
      ),
    );
    notify(`Гильдия перенесена на ${newHost} · история синхронизируется из кэшей`);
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
    notify(`${member.displayName} исключён · ключи обновлены (эпоха #${activeGuild.mlsEpoch + 1})`);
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

  const handleJumpToSearchDest = (dest: SearchDestination) => {
    if (dest.kind === 'guild' && dest.guildId) {
      setMode('guild');
      setActiveGuildId(dest.guildId);
      setActiveChannelByGuild((prev) => ({ ...prev, [dest.guildId!]: dest.scopeId }));
    } else if (dest.kind === 'group') {
      setMode('group');
      setActiveGroupId(dest.scopeId);
    } else {
      setMode('dm');
      setActiveDmId(dest.scopeId);
    }
  };

  // Auth handlers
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

    if (target) setActiveProfileId(target.id);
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
      if (errEv && errEv.type === 'error') throw new Error(errEv.message);
      const createdEv = evs.find((e) => e.type === 'account_created');
      if (createdEv && createdEv.type === 'account_created') {
        const createdProfile: LocalProfile = {
          id: createdEv.profile_id,
          displayName: params.displayName,
          title: 'Новая личность',
          bio: 'Ключи сгенерированы локально.',
          runeId: createdEv.rune_id,
          status: 'online',
          biometricEnabled: false,
          isHidden: params.hidden,
          privacySettings: DEFAULT_PRIVACY_SETTINGS,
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
      biometricEnabled: true,
      isHidden: params.hidden,
      privacySettings: DEFAULT_PRIVACY_SETTINGS,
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
      if (errEv && errEv.type === 'error') return { ok: false, error: errEv.message };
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
      runeId: `${params.displayName.toLowerCase().replace(/\s+/g, '').slice(0, 8)}#r9v2`,
      status: 'online',
      biometricEnabled: true,
      privacySettings: DEFAULT_PRIVACY_SETTINGS,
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
        contacts={contacts}
        dmChats={dmChats}
        activeDmId={activeDm.id}
        groups={groups}
        activeGroupId={activeGroupId}
        currentUser={currentUser}
        joinedVoiceChannelId={joinedVoiceChannelId}
        micMuted={micMuted}
        deafened={deafened}
        screenSharing={screenSharing}
        audioPreset={audioPreset}
        peerVolumes={currentUser.privacySettings.peer_volumes}
        onChangeAudioPreset={(preset) => {
          setAudioPreset(preset);
          notify('Пресет качества звука обновлён');
        }}
        onSetPeerVolume={handleSetPeerVolume}
        onToggleScreenShare={() => {
          setScreenSharing((v) => !v);
          notify(!screenSharing ? 'Показ экрана включён' : 'Показ экрана остановлен');
        }}
        onTransferVoiceToThisDevice={() => {
          notify('Голосовая сессия перенесена на текущее устройство');
        }}
        onSelectChannel={(chId) =>
          setActiveChannelByGuild((prev) => ({ ...prev, [activeGuild.id]: chId }))
        }
        onToggleVoiceChannel={(chId) =>
          setJoinedVoiceChannelId((curr) => (curr === chId ? null : chId))
        }
        onLeaveVoice={() => {
          setJoinedVoiceChannelId(null);
          setScreenSharing(false);
        }}
        onToggleMic={handleToggleMic}
        onToggleDeafen={handleToggleDeafen}
        onSelectDm={(dmId) => {
          setMode('dm');
          setActiveDmId(dmId);
          setDmChats((prev) =>
            prev.map((c) => (c.id === dmId ? { ...c, unreadCount: 0 } : c)),
          );
        }}
        onSelectGroup={(groupId) => {
          setMode('group');
          setActiveGroupId(groupId);
          setGroups((prev) =>
            prev.map((g) => (g.id === groupId ? { ...g, unreadCount: 0 } : g)),
          );
        }}
        onOpenNewChat={(peerId) => setNewChatPeerId(peerId ?? null)}
        onOpenCreateGroup={() => setShowCreateGroup(true)}
        onPinFriend={(peerId) => {
          setContacts((prev) =>
            prev.map((c) => (c.id === peerId ? { ...c, pinned: !c.pinned } : c)),
          );
          notify('Закрепление контакта обновлено');
        }}
        onRenameFriendLocal={(peerId, currentName) => {
          const next = window.prompt('Локальное имя контакта (видно только вам):', currentName);
          if (next === null) return;
          setContacts((prev) =>
            prev.map((c) =>
              c.id === peerId ? { ...c, petname: next.trim() || undefined } : c,
            ),
          );
          notify('Локальное имя сохранено');
        }}
        onBlockFriend={(peerId) => {
          setContacts((prev) =>
            prev.map((c) => (c.id === peerId ? { ...c, blocked: true } : c)),
          );
          notify('Пользователь добавлен в чёрный список');
        }}
        onRemoveFriend={(peerId) => {
          setContacts((prev) => prev.filter((c) => c.id !== peerId));
          setDmChats((prev) => prev.filter((c) => c.peerId !== peerId));
          notify('Контакт удалён из друзей');
        }}
        onPinGroup={(groupId) => {
          setGroups((prev) =>
            prev.map((g) => (g.id === groupId ? { ...g, pinned: !g.pinned } : g)),
          );
        }}
        onOpenCreateChannel={(kind) => setCreateChannelKind(kind)}
        onOpenGuildManage={() => setShowGuildManage(true)}
        onOpenProfile={() => setShowProfilePage(true)}
        onOpenSettings={() => setShowSettings(true)}
      />

      <ChatHall
        mode={mode}
        channel={activeChannel}
        dmChat={activeDm}
        groupChat={activeGroup}
        messages={currentMessages}
        freshMessageId={freshMessageId}
        secretUnlocked={secretUnlocked}
        antiSpyBlur={antiSpyBlur}
        showMembers={showMembers}
        selfRuneId={currentUser.devices[0]?.runeId}
        nodeLimitMb={homeNodeLimitMb}
        mentionCandidates={mentionCandidates}
        canDowngradeActiveGroup={canDowngradeActiveGroup}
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
        onDowngradeChatPrivacy={handleDowngradeActiveChat}
        onOpenSearch={() => setShowSearchModal(true)}
        onForwardMessage={(msg) => setForwardMessage(msg)}
        onSendMessage={(text, lvl, reply, ttl) =>
          handleSendMessage(text, lvl, reply, undefined, undefined, ttl)
        }
        onSendVoiceNote={(note, lvl, ttl) =>
          handleSendMessage('', lvl, undefined, undefined, note, ttl)
        }
        onPickFile={handlePickFile}
        onEditMessage={handleEditMessage}
        onDeleteMessage={handleDeleteMessage}
        onToggleMembers={() => setShowMembers((v) => !v)}
      />

      {(mode === 'guild' || mode === 'group') && (
        <InspectorDrawer
          mode={mode}
          guild={activeGuild}
          groupChat={activeGroup}
          contacts={contacts}
          open={showMembers}
          selfRuneId={currentUser.devices[0]?.runeId}
          onSelectMember={(member) => {
            if (member.id === 'me') {
              setShowProfilePage(true);
            } else {
              setInspectedMember(member);
            }
          }}
          onToggleGroupPerm={handleToggleGroupPerm}
          onInviteToGroup={handleInviteToGroup}
          onKickFromGroup={handleKickFromGroup}
          onLeaveGroup={handleLeaveGroup}
        />
      )}

      {/* Full-Screen Profile Page */}
      {showProfilePage && (
        <ProfilePage
          profile={currentUser}
          onClose={() => setShowProfilePage(false)}
          onUpdateProfile={handleUpdateProfile}
          onPublishProfileCard={() => {
            if (daemonClient.isConnected()) {
              void daemonClient.sendCommand({
                type: 'update_profile',
                display_name: currentUser.displayName,
                bio: currentUser.bio,
                publish_to_nodes: [],
              });
            }
            notify('Подписанная карточка профиля обновлена для друзей и узлов');
          }}
          onAddDevice={handleAddDevice}
          onRevokeDevice={handleRevokeDevice}
          onNotify={notify}
        />
      )}

      {/* Member Profile Card Modal with real paired Device Runes */}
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
              devices={inspectedMember.devices}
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
                          devices: inspectedMember.devices,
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
                        title="Исключить и обновить ключи гильдии"
                      >
                        <UserMinus size={12.5} />
                        <span>Исключить</span>
                      </button>
                    </div>
                  )}
                </div>
              }
            />
          </div>
        </div>
      )}

      {newChatPeerId !== undefined && (
        <NewChatModal
          contacts={contacts}
          initialPeerId={newChatPeerId ?? undefined}
          onClose={() => setNewChatPeerId(undefined)}
          onCreateChat={handleCreateDmChat}
          onImportContactRune={handleImportContactRune}
        />
      )}

      {showCreateGroup && (
        <CreateGroupModal
          contacts={contacts}
          onClose={() => setShowCreateGroup(false)}
          onCreateGroup={handleCreateGroup}
        />
      )}

      {showSearchModal && (
        <SearchModal
          messagesByScope={messagesByScope}
          destinations={searchDestinations}
          secretUnlocked={secretUnlocked}
          onJumpToScope={handleJumpToSearchDest}
          onClose={() => setShowSearchModal(false)}
        />
      )}

      {forwardMessage && (
        <ForwardModal
          message={forwardMessage}
          dmChats={dmChats}
          groups={groups}
          guilds={guilds}
          onForward={handleForwardConfirm}
          onClose={() => setForwardMessage(null)}
        />
      )}

      {showAddServer && (
        <AddServerModal
          exploreGuilds={EXPLORE_GUILDS}
          onClose={() => setShowAddServer(false)}
          onCreateServer={handleCreateServer}
          onJoinInvite={(code) => {
            if (daemonClient.isConnected()) {
              void daemonClient.sendCommand({ type: 'import_rune_link', link: code });
            }
            notify('Руна приглашения принята — синхронизация гильдии…');
          }}
          onJoinExploreGuild={handleJoinExploreGuild}
          onSubmitKnock={(item) => {
            notify(`Подписанная заявка в «${item.name}» отправлена администраторам`);
          }}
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

      {showGuildManage && (
        <GuildInviteModal
          guild={activeGuild}
          contacts={contacts}
          nodes={NODES}
          onClose={() => setShowGuildManage(false)}
          onInviteContact={(contact) => {
            notify(`Приглашение отправлено: ${contact.petname || contact.displayName}`);
          }}
          onApproveKnock={handleApproveKnock}
          onRejectKnock={handleRejectKnock}
          onToggleAutoFailover={() => {
            setGuilds((prev) =>
              prev.map((g) =>
                g.id === activeGuild.id ? { ...g, autoFailover: !g.autoFailover } : g,
              ),
            );
            notify(
              !activeGuild.autoFailover
                ? 'Автоматический переезд на резервные узлы включён'
                : 'Автоматический переезд выключен',
            );
          }}
          onMigrateGuildNode={handleMigrateGuildNode}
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
          blockedContacts={contacts.filter((c) => c.blocked)}
          antiSpyDefault={antiSpyBlur}
          vaultMode={vaultMode}
          daemonStatus={daemonStatus}
          daemonConfig={daemonConfig}
          daemonDetail={daemonDetail}
          onToggleAntiSpyDefault={() => setAntiSpyBlur((b) => !b)}
          onUpdatePrivacySettings={handleUpdatePrivacySettings}
          onUnblockContact={(peerId) => {
            setContacts((prev) =>
              prev.map((c) => (c.id === peerId ? { ...c, blocked: false } : c)),
            );
            notify('Пользователь убран из чёрного списка');
          }}
          onChangeVaultMode={(m) => {
            setVaultMode(m);
            notify('Режим синхронизации сейфа обновлён');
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
            notify('Локальный пароль секретного слоя обновлён');
          }}
          onChangeLocalPassword={async (oldPassword, newPassword) => {
            if (daemonClient.isConnected()) {
              await daemonClient.sendCommand({
                type: 'change_local_password',
                old_password: oldPassword,
                new_password: newPassword,
              });
            }
            notify('Локальный пароль устройства изменён мгновенно');
          }}
          onSaveWipePolicy={async (policy: WipePolicyConfig, duressPassword?: string) => {
            if (daemonClient.isConnected()) {
              await daemonClient.sendCommand({
                type: 'update_wipe_policy',
                policy,
              });
            }
            handleUpdateProfile({ wipePolicy: policy, duressPassword });
            notify('Политика экстренного стирания сохранена');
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
                ? 'Акт удаления опубликован — аккаунт удалён на всех устройствах'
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
