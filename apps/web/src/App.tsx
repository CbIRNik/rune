import React, { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { MessageSquare, Shield, UserMinus, X } from 'lucide-react';
import {
  clearSessionDaemonConfig,
  daemonClient,
  DaemonConnectionConfig,
  DaemonConnectionStatus,
  DaemonEvent,
  DEFAULT_DM_CHANNEL_ID,
  fromWirePrivacy,
  getDesktopBootstrap,
  isDemoMode,
  isHex64,
  isUuid,
  loadSessionDaemonConfig,
  NodeEndpointWire,
  toWirePrivacy,
} from './api/daemonClient';
import {
  deterministicGlyphForId,
  dmWireScopeId,
  formatNodeHost,
  formatUnixClock,
  groupWireScopeId,
  guildWireScopeId,
  hydrateMessages,
  hydrateWorkspaceSnapshot,
  isLoopbackEndpoint,
  toWireJoinPolicy,
  toWireVaultMode,
} from './api/hydrator';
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
import { Locale, useI18n } from './i18n';
import {
  ActiveScreenStream,
  AudioQualityPreset,
  canDowngradeChatLevel,
  canForwardMessage,
  ChannelKind,
  ChatMessage,
  Contact,
  DEFAULT_PRIVACY_SETTINGS,
  DEFAULT_UPDATE_SETTINGS,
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
  PrivacyLevel,
  ScreenStreamConfig,
  StreamQualityPreset,
  UpdateProgressState,
  UpdateSettingsState,
  UpdateSourceMode,
  UpdateStatusState,
  UserPrivacySettingsConfig,
  VaultSyncMode,
  VoiceNote,
  WipePolicyConfig,
} from './types/rune';
import {
  applyStreamQualityConstraints,
  loadScreenStreamConfig,
  saveScreenStreamConfig,
  ScreenCaptureError,
  startDisplayCapture,
  startPreviewCanvasCapture,
  stopActiveScreenStream,
} from './media/screenCapture';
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
import { NodesModal } from './components/NodesModal';
import { ProfileCard } from './components/ProfileCard';
import { ProfilePage } from './components/ProfilePage';
import { ScreenShareModal } from './components/ScreenShareModal';
import { SettingsModal } from './components/SettingsModal';

function formatNowTime(): string {
  const now = new Date();
  return `${String(now.getHours()).padStart(2, '0')}:${String(now.getMinutes()).padStart(2, '0')}`;
}

const PREVIEW_SEED_WORDS_RU = [
  'север', 'базальт', 'железо', 'очаг', 'мороз', 'руна', 'кедр', 'ледник',
  'молот', 'фьорд', 'искра', 'гранит', 'щит', 'гавань', 'фонарь', 'клинок',
  'кварц', 'ворон', 'ясень', 'маяк', 'вершина', 'долина', 'сосна', 'камень',
];

const PREVIEW_SEED_WORDS_EN = [
  'frost', 'basalt', 'iron', 'hearth', 'north', 'rune', 'cedar', 'glacier',
  'anvil', 'fjord', 'ember', 'granite', 'shield', 'harbor', 'lantern', 'blade',
  'quartz', 'raven', 'timber', 'beacon', 'summit', 'valley', 'spruce', 'stone',
];

function generatePreviewMnemonic(count: 12 | 24, locale: Locale): string {
  const pool = [...(locale === 'en' ? PREVIEW_SEED_WORDS_EN : PREVIEW_SEED_WORDS_RU)];
  for (let i = pool.length - 1; i > 0; i -= 1) {
    const j = Math.floor(Math.random() * (i + 1));
    [pool[i], pool[j]] = [pool[j], pool[i]];
  }
  return pool.slice(0, count).join(' ');
}

function wireScopeToUiKey(scopeId: string, channelId: string): string {
  if (scopeId.startsWith('guild:')) return channelId;
  if (scopeId.startsWith('group:')) return scopeId.slice('group:'.length);
  if (scopeId.startsWith('dm:')) {
    const parts = scopeId.split(':');
    return parts.length >= 3 ? parts[2] : parts[1];
  }
  return channelId || scopeId;
}

const FALLBACK_EMPTY_PROFILE: LocalProfile = {
  id: 'empty',
  displayName: 'Rune',
  title: 'Rune',
  bio: '',
  runeId: 'rune',
  status: 'online',
  biometricEnabled: false,
  privacySettings: DEFAULT_PRIVACY_SETTINGS,
  devices: [
    {
      id: 'dev-empty',
      label: 'Device',
      runeId: 'othala',
      activeNow: true,
      lastSeen: '',
    },
  ],
};

export const App: React.FC = () => {
  const { locale, t, privacyMeta, streamPresets } = useI18n();
  const demoMode = useMemo(() => isDemoMode(), []);
  const desktopBootstrap = useMemo(() => getDesktopBootstrap(), []);

  const [locked, setLocked] = useState(!demoMode);
  const [profiles, setProfiles] = useState<LocalProfile[]>(() =>
    demoMode ? LOCAL_PROFILES : [],
  );
  const [activeProfileId, setActiveProfileId] = useState<string>(() =>
    demoMode ? LOCAL_PROFILES[0].id : '',
  );

  const [daemonStatus, setDaemonStatus] = useState<DaemonConnectionStatus>(() =>
    desktopBootstrap ? 'connecting' : 'preview',
  );
  const [daemonDetail, setDaemonDetail] = useState<string | undefined>(undefined);
  const [daemonConfig, setDaemonConfig] = useState<DaemonConnectionConfig>(() =>
    loadSessionDaemonConfig(),
  );

  const [mode, setMode] = useState<ActiveChatMode>('guild');
  const [guilds, setGuilds] = useState<Guild[]>(() => (demoMode ? INITIAL_GUILDS : []));
  const [activeGuildId, setActiveGuildId] = useState<string | null>(() =>
    demoMode ? INITIAL_GUILDS[0].id : null,
  );
  const [activeChannelByGuild, setActiveChannelByGuild] = useState<Record<string, string>>((): Record<string, string> =>
    demoMode
      ? {
          kronverk: 'ch-hall',
          runeforge: 'ch-rf-design',
          northwatch: 'ch-nw-gate',
        }
      : {},
  );

  const [contacts, setContacts] = useState<Contact[]>(() => (demoMode ? INITIAL_CONTACTS : []));
  const [dmChats, setDmChats] = useState<DirectChat[]>(() => (demoMode ? INITIAL_DM_CHATS : []));
  const [activeDmId, setActiveDmId] = useState<string | null>(() =>
    demoMode ? INITIAL_DM_CHATS[0].id : null,
  );

  const [groups, setGroups] = useState<GroupChat[]>(() => (demoMode ? INITIAL_GROUPS : []));
  const [activeGroupId, setActiveGroupId] = useState<string | null>(() =>
    demoMode ? (INITIAL_GROUPS[0]?.id ?? null) : null,
  );

  const [nodes, setNodes] = useState<NodeDescriptor[]>(() => (demoMode ? NODES : []));
  const [exploreGuilds, setExploreGuilds] = useState<ExploreGuildItem[]>(() =>
    demoMode ? EXPLORE_GUILDS : [],
  );

  const [messagesByScope, setMessagesByScope] = useState<Record<string, ChatMessage[]>>(() =>
    demoMode ? INITIAL_MESSAGES : {},
  );
  const [freshMessageId, setFreshMessageId] = useState<string | null>(null);

  const [joinedVoiceChannelId, setJoinedVoiceChannelId] = useState<string | null>(() =>
    demoMode ? 'vc-throne' : null,
  );
  const [micMuted, setMicMuted] = useState(false);
  const [deafened, setDeafened] = useState(false);
  const [micWasMutedBeforeDeafen, setMicWasMutedBeforeDeafen] = useState(false);
  const [audioPreset, setAudioPreset] = useState<AudioQualityPreset>('High');

  const [streamConfig, setStreamConfig] = useState<ScreenStreamConfig>(() =>
    loadScreenStreamConfig(),
  );
  const [activeScreenStream, setActiveScreenStream] = useState<ActiveScreenStream | null>(null);
  const activeScreenStreamRef = useRef<ActiveScreenStream | null>(null);
  const [showScreenShareModal, setShowScreenShareModal] = useState(false);
  const [isStartingStream, setIsStartingStream] = useState(false);
  const [streamError, setStreamError] = useState<string | null>(null);
  const screenSharing = Boolean(activeScreenStream);

  const [secretUnlocked, setSecretUnlocked] = useState(false);
  const [antiSpyBlur, setAntiSpyBlur] = useState(true);
  const [showMembers, setShowMembers] = useState(true);
  const [vaultMode, setVaultMode] = useState<VaultSyncMode>(demoMode ? 'auto' : 'off');

  const [showAddServer, setShowAddServer] = useState(false);
  const [newChatPeerId, setNewChatPeerId] = useState<string | null | undefined>(undefined);
  const [showCreateGroup, setShowCreateGroup] = useState(false);
  const [showSearchModal, setShowSearchModal] = useState(false);
  const [forwardMessage, setForwardMessage] = useState<ChatMessage | null>(null);
  const [showProfilePage, setShowProfilePage] = useState(false);
  const [showSettings, setShowSettings] = useState(false);
  const [showNodesModal, setShowNodesModal] = useState(false);
  const [updateSettings, setUpdateSettings] = useState<UpdateSettingsState>(
    DEFAULT_UPDATE_SETTINGS,
  );
  const [updateStatus, setUpdateStatus] = useState<UpdateStatusState | null>(null);
  const [updateProgress, setUpdateProgress] = useState<UpdateProgressState | null>(null);
  const [updateBusy, setUpdateBusy] = useState<'idle' | 'checking' | 'downloading' | 'applying'>(
    'idle',
  );
  const autoCheckedUpdatesRef = useRef(false);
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

  const currentUser = useMemo(
    () => profiles.find((p) => p.id === activeProfileId) ?? profiles[0] ?? FALLBACK_EMPTY_PROFILE,
    [profiles, activeProfileId],
  );

  const activeGuild = useMemo(
    () => (activeGuildId ? guilds.find((g) => g.id === activeGuildId) : null) ?? guilds[0] ?? null,
    [guilds, activeGuildId],
  );

  const activeChannel = useMemo(() => {
    if (!activeGuild) return null;
    const chId = activeChannelByGuild[activeGuild.id];
    return (
      activeGuild.channels.find((c) => c.id === chId && c.kind === 'text') ??
      activeGuild.channels.find((c) => c.kind === 'text') ??
      null
    );
  }, [activeGuild, activeChannelByGuild]);

  const activeDm = useMemo(() => {
    const raw = (activeDmId ? dmChats.find((c) => c.id === activeDmId) : null) ?? dmChats[0] ?? null;
    if (!raw) return null;
    const contact = contacts.find((c) => c.id === raw.peerId);
    if (!contact) return raw;
    return {
      ...raw,
      peerName: contact.petname || contact.displayName,
      peerStatus: contact.status,
    };
  }, [dmChats, activeDmId, contacts]);

  const activeGroup = useMemo(
    () => (activeGroupId ? groups.find((g) => g.id === activeGroupId) : null) ?? null,
    [groups, activeGroupId],
  );

  const currentScopeId =
    mode === 'guild'
      ? (activeChannel?.id ?? '')
      : mode === 'group' && activeGroup
        ? activeGroup.id
        : (activeDm?.id ?? '');

  const currentUserRef = useRef(currentUser);
  const contactsRef = useRef(contacts);
  const guildsRef = useRef(guilds);
  const nodesRef = useRef(nodes);
  const dmChatsRef = useRef(dmChats);
  const groupsRef = useRef(groups);
  const publishedKpNodesRef = useRef<Set<string>>(new Set());
  useEffect(() => {
    currentUserRef.current = currentUser;
    contactsRef.current = contacts;
    guildsRef.current = guilds;
    nodesRef.current = nodes;
    dmChatsRef.current = dmChats;
    groupsRef.current = groups;
  }, [currentUser, contacts, guilds, nodes, dmChats, groups]);

  const externalNodesCount = useMemo(
    () =>
      nodes.filter(
        (n) => !n.isEmbedded && (!n.nodeEndpoint || !isLoopbackEndpoint(n.nodeEndpoint)),
      ).length,
    [nodes],
  );

  /** Fetches the full unlocked workspace state from `rune-daemon` and updates React state. */
  const hydrateFromDaemon = useCallback(async () => {
    if (!daemonClient.isConnected()) return;
    const events = await daemonClient.sendCommand({ type: 'get_workspace_snapshot' });
    const snapEv = events.find((e) => e.type === 'workspace_snapshot');
    if (!snapEv || snapEv.type !== 'workspace_snapshot') return;

    const embeddedNode = getDesktopBootstrap()?.embeddedNode;
    if (
      embeddedNode &&
      !snapEv.social_graph.known_nodes.some((n) => n.node_id === embeddedNode.node_id)
    ) {
      try {
        await daemonClient.sendCommand({ type: 'add_known_node', node: embeddedNode });
        await daemonClient.sendCommand({ type: 'publish_key_package', node: embeddedNode });
      } catch {
        // Best-effort node registration.
      }
    }

    const hydrated = hydrateWorkspaceSnapshot(snapEv, embeddedNode, locale);
    setProfiles((prev) => {
      const exists = prev.some((p) => p.id === hydrated.profile.id);
      if (!exists) return [...prev, hydrated.profile];
      return prev.map((p) => (p.id === hydrated.profile.id ? hydrated.profile : p));
    });
    setActiveProfileId(hydrated.profile.id);
    setGuilds(hydrated.guilds);
    setContacts(hydrated.contacts);
    setDmChats(hydrated.dmChats);
    setGroups(hydrated.groups);
    setNodes((prev) => {
      const prevById = new Map(prev.map((n) => [n.id, n]));
      return hydrated.nodes.map((n) => {
        const old = prevById.get(n.id);
        if (!old) return n;
        return {
          ...n,
          reachable: old.reachable ?? n.reachable,
          pingMs: old.reachable === true ? old.pingMs : n.pingMs,
          maxBlobMb: old.reachable === true ? old.maxBlobMb : n.maxBlobMb,
          currentGuilds: old.currentGuilds ?? n.currentGuilds,
          maxGuilds: old.maxGuilds ?? n.maxGuilds,
          runeLink: old.runeLink ?? n.runeLink,
          mode: old.reachable === true ? old.mode : n.mode,
        };
      });
    });
    setVaultMode(hydrated.vaultMode);
    setSecretUnlocked(hydrated.secretUnlocked);

    // Ensure a pool of MLS KeyPackages is published on every connected external node so friends
    // can invite us to multiple guilds & groups without exhausting single-use packages
    for (const ep of snapEv.social_graph.known_nodes) {
      if (!isLoopbackEndpoint(ep) && !publishedKpNodesRef.current.has(ep.node_id)) {
        publishedKpNodesRef.current.add(ep.node_id);
        void (async () => {
          try {
            for (let i = 0; i < 4; i += 1) {
              await daemonClient.sendCommand({ type: 'publish_key_package', node: ep });
            }
          } catch {
            publishedKpNodesRef.current.delete(ep.node_id);
          }
        })();
      }
    }

    setActiveGuildId((prev) => {
      if (prev && hydrated.guilds.some((g) => g.id === prev)) return prev;
      return hydrated.guilds[0]?.id ?? null;
    });
    setActiveChannelByGuild((prev) => {
      const next = { ...prev };
      for (const g of hydrated.guilds) {
        if (!next[g.id] || !g.channels.some((c) => c.id === next[g.id])) {
          const firstText = g.channels.find((c) => c.kind === 'text');
          if (firstText) next[g.id] = firstText.id;
        }
      }
      return next;
    });
    setActiveDmId((prev) => {
      if (prev && hydrated.dmChats.some((c) => c.id === prev)) return prev;
      return hydrated.dmChats[0]?.id ?? null;
    });
    setActiveGroupId((prev) => {
      if (prev && hydrated.groups.some((g) => g.id === prev)) return prev;
      return hydrated.groups[0]?.id ?? null;
    });
  }, [locale]);

  const refreshLocalProfiles = useCallback(async () => {
    if (!daemonClient.isConnected()) return;
    const evs = await daemonClient.sendCommand({ type: 'list_local_profiles' });
    const listEv = evs.find((e) => e.type === 'local_profiles');
    if (listEv && listEv.type === 'local_profiles') {
      const mapped: LocalProfile[] = listEv.profiles.map((p) => ({
        id: p.profile_id,
        displayName: p.display_name,
        title: 'Rune',
        bio: '',
        runeId: p.rune_id,
        status: 'online',
        biometricEnabled: p.biometric_enabled,
        privacySettings: DEFAULT_PRIVACY_SETTINGS,
        devices: [
          {
            id: `dev-${p.profile_id.slice(0, 8)}`,
            label: t('currentDeviceTag'),
            runeId: deterministicGlyphForId(p.rune_id),
            activeNow: true,
            lastSeen: t('onlineShort'),
          },
        ],
      }));
      setProfiles(mapped);
      if (mapped.length > 0) {
        setActiveProfileId((prev) =>
          mapped.some((p) => p.id === prev) ? prev : mapped[0].id,
        );
      }
    }
  }, [t]);

  const handleConnectDaemon = useCallback(
    async (cfg: DaemonConnectionConfig, silent = false) => {
      setDaemonConfig(cfg);
      const health = await daemonClient.connect(cfg);
      if (!silent) {
        notify(`${t('toastConnectedDaemon')} v${health.daemon_version}`);
      }
      try {
        await refreshLocalProfiles();
        if (health.unlocked) {
          await hydrateFromDaemon();
          setLocked(false);
        }
      } catch {
        // Ignore transient startup race.
      }
    },
    [hydrateFromDaemon, notify, refreshLocalProfiles, t],
  );

  // Auto-connect on startup when desktop bootstrap or saved session token is present
  useEffect(() => {
    if (demoMode) return;
    const boot = getDesktopBootstrap();
    if (boot) {
      void handleConnectDaemon({ baseUrl: boot.baseUrl, token: boot.token }, true).catch((err) => {
        notify(err instanceof Error ? err.message : t('daemonNoReplyErr'));
      });
      return;
    }
    const saved = loadSessionDaemonConfig();
    if (saved.token) {
      void handleConnectDaemon(saved, true).catch(() => {
        // Keep LockScreen ready for manual reconnect.
      });
    }
  }, [demoMode, handleConnectDaemon, notify, t]);

  // Hydrate persisted messages from `rune-daemon` whenever active scope changes
  useEffect(() => {
    if (locked || !daemonClient.isConnected()) return;
    let wireScopeId = '';
    let wireChannelId = '';
    let uiScopeKey = '';
    let isSuperSecret = false;

    if (mode === 'guild' && activeGuild && activeChannel) {
      if (!isHex64(activeGuild.id) || !isUuid(activeChannel.id)) return;
      wireScopeId = guildWireScopeId(activeGuild.id);
      wireChannelId = activeChannel.id;
      uiScopeKey = activeChannel.id;
    } else if (mode === 'dm' && activeDm) {
      if (!activeDm.peerRuneId || !isHex64(activeDm.peerRuneId)) return;
      isSuperSecret = activeDm.chatType === 'super_secret';
      wireScopeId = dmWireScopeId(activeDm.peerRuneId, isUuid(activeDm.id) ? activeDm.id : null);
      wireChannelId = DEFAULT_DM_CHANNEL_ID;
      uiScopeKey = activeDm.id;
    } else if (mode === 'group' && activeGroup) {
      if (!isHex64(activeGroup.id)) return;
      wireScopeId = groupWireScopeId(activeGroup.id);
      wireChannelId = DEFAULT_DM_CHANNEL_ID;
      uiScopeKey = activeGroup.id;
    } else {
      return;
    }

    if (isSuperSecret) return;

    let cancelled = false;
    void daemonClient
      .sendCommand({
        type: 'list_messages',
        scope_id: wireScopeId,
        channel_id: wireChannelId,
        include_secret: secretUnlocked,
      })
      .then((evs) => {
        if (cancelled) return;
        const hist = evs.find((e) => e.type === 'message_history');
        if (hist && hist.type === 'message_history') {
          const mapped = hydrateMessages(
            hist.messages,
            uiScopeKey,
            currentUserRef.current.runeId,
            currentUserRef.current.displayName,
            contactsRef.current,
            guildsRef.current,
          );
          setMessagesByScope((prev) => ({ ...prev, [uiScopeKey]: mapped }));
        }
      })
      .catch(() => {
        // Ignore transient read errors.
      });

    return () => {
      cancelled = true;
    };
  }, [locked, mode, activeGuild, activeChannel, activeDm, activeGroup, secretUnlocked, daemonStatus]);

  // Load hybrid update settings & run one optional background check when unlocked
  useEffect(() => {
    if (locked || !daemonClient.isConnected() || autoCheckedUpdatesRef.current) return;
    autoCheckedUpdatesRef.current = true;
    void daemonClient
      .sendCommand({ type: 'get_update_settings' })
      .then((evs) => {
        const cfg = evs.find((e) => e.type === 'update_settings');
        if (
          cfg &&
          cfg.type === 'update_settings' &&
          cfg.auto_check &&
          cfg.mode !== 'disabled'
        ) {
          void daemonClient.sendCommand({ type: 'check_for_updates' }).catch(() => {});
        }
      })
      .catch(() => {});
  }, [locked, daemonStatus]);

  // Periodic background P2P inbox, external node mailbox, and active guild sync
  useEffect(() => {
    if (locked || !daemonClient.isConnected()) return;
    const syncTick = () => {
      if (!daemonClient.isConnected()) return;
      void daemonClient.sendCommand({ type: 'drain_p2p_inbox' }).catch(() => {});

      const externalNodes = nodesRef.current.filter(
        (n) => n.nodeEndpoint && !isLoopbackEndpoint(n.nodeEndpoint),
      );
      const mailboxTargets =
        externalNodes.length > 0
          ? externalNodes
          : nodesRef.current.filter((n) => n.isHome && n.nodeEndpoint).slice(0, 1);

      for (const n of mailboxTargets) {
        if (n.nodeEndpoint) {
          void daemonClient
            .sendCommand({ type: 'sync_mailbox', node: n.nodeEndpoint, after_seq: 0 })
            .catch(() => {});
        }
      }

      if (mode === 'guild' && activeGuild && isHex64(activeGuild.id)) {
        void daemonClient
          .sendCommand({ type: 'sync_guild', guild_id: activeGuild.id, after_seq: 0 })
          .catch(() => {});
      }
    };
    syncTick();
    const timer = window.setInterval(syncTick, 3000);
    return () => window.clearInterval(timer);
  }, [locked, mode, activeGuild, daemonStatus]);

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
        setShowNodesModal(false);
        setShowGuildManage(false);
        setCreateChannelKind(null);
        setInspectedMember(null);
        setPendingLargeFile(null);
        setShowScreenShareModal(false);
      }
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [locked]);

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

  useEffect(() => {
    activeScreenStreamRef.current = activeScreenStream;
  }, [activeScreenStream]);

  useEffect(() => {
    return () => {
      stopActiveScreenStream(activeScreenStreamRef.current);
    };
  }, []);

  const syncDaemonVoiceState = useCallback(
    (nextMuted: boolean, nextDeafened: boolean, nextScreenSharing: boolean) => {
      if (!daemonClient.isConnected() || !joinedVoiceChannelId) return;
      void daemonClient.sendCommand({
        type: 'update_voice_state',
        room_id: `voice:${joinedVoiceChannelId}`,
        muted: nextMuted,
        deafened: nextDeafened,
        screen_sharing: nextScreenSharing,
      });
    },
    [joinedVoiceChannelId],
  );

  const stopScreenShare = useCallback(
    (endedBySystem = false) => {
      const current = activeScreenStreamRef.current;
      if (current) {
        stopActiveScreenStream(current);
        activeScreenStreamRef.current = null;
      }
      setActiveScreenStream(null);
      setStreamError(null);
      syncDaemonVoiceState(micMuted, deafened, false);
      if (current) {
        notify(endedBySystem ? t('toastStreamEndedByOs') : t('toastStreamStopped'));
      }
    },
    [deafened, micMuted, notify, syncDaemonVoiceState, t],
  );

  const handleStartRealScreenCapture = useCallback(
    async (nextCfg: ScreenStreamConfig) => {
      setStreamConfig(nextCfg);
      saveScreenStreamConfig(nextCfg);
      setStreamError(null);
      setIsStartingStream(true);
      try {
        const nextStream = await startDisplayCapture(
          nextCfg,
          t('streamSourceDisplayDefault'),
          () => {
            stopScreenShare(true);
          },
        );
        if (activeScreenStreamRef.current) {
          stopActiveScreenStream(activeScreenStreamRef.current);
        }
        activeScreenStreamRef.current = nextStream;
        setActiveScreenStream(nextStream);
        setShowScreenShareModal(false);
        syncDaemonVoiceState(micMuted, deafened, true);
        notify(t('toastStreamStarted'));
      } catch (err) {
        if (err instanceof ScreenCaptureError) {
          if (err.code === 'denied') setStreamError(t('streamErrDenied'));
          else if (err.code === 'unsupported') setStreamError(t('streamErrUnsupported'));
          else setStreamError(t('streamErrFailed'));
        } else {
          setStreamError(t('streamErrFailed'));
        }
      } finally {
        setIsStartingStream(false);
      }
    },
    [deafened, micMuted, notify, stopScreenShare, syncDaemonVoiceState, t],
  );

  const handleStartPreviewScreenCapture = useCallback(
    (nextCfg: ScreenStreamConfig) => {
      setStreamConfig(nextCfg);
      saveScreenStreamConfig(nextCfg);
      setStreamError(null);
      if (activeScreenStreamRef.current) {
        stopActiveScreenStream(activeScreenStreamRef.current);
      }
      const nextStream = startPreviewCanvasCapture(nextCfg, t('streamSourcePreviewLabel'));
      activeScreenStreamRef.current = nextStream;
      setActiveScreenStream(nextStream);
      syncDaemonVoiceState(micMuted, deafened, true);
      notify(t('toastStreamPreviewStarted'));
    },
    [deafened, micMuted, notify, syncDaemonVoiceState, t],
  );

  const handleApplyStreamConfig = useCallback(
    async (nextCfg: ScreenStreamConfig) => {
      setStreamConfig(nextCfg);
      saveScreenStreamConfig(nextCfg);
      const current = activeScreenStreamRef.current;
      if (current) {
        const updated = await applyStreamQualityConstraints(current, nextCfg);
        activeScreenStreamRef.current = updated;
        setActiveScreenStream(updated);
      }
      notify(t('toastStreamQualityUpdated'));
    },
    [notify, t],
  );

  const handleSelectStreamPreset = useCallback(
    (presetId: StreamQualityPreset) => {
      const meta = streamPresets.find((p) => p.id === presetId);
      if (!meta) return;
      const nextCfg: ScreenStreamConfig = {
        ...streamConfig,
        preset: presetId,
        resolution: meta.resolution,
        fps: meta.fps,
        contentHint: meta.contentHint,
      };
      void handleApplyStreamConfig(nextCfg);
    },
    [handleApplyStreamConfig, streamConfig, streamPresets],
  );

  // Live DaemonEvent subscription
  useEffect(() => {
    const offStatus = daemonClient.onStatusChange((status, detail) => {
      setDaemonStatus(status);
      setDaemonDetail(detail);
    });

    const offEvents = daemonClient.onEvent((ev: DaemonEvent) => {
      switch (ev.type) {
        case 'profile_locked':
          publishedKpNodesRef.current.clear();
          setSecretUnlocked(false);
          setLocked(true);
          break;
        case 'account_wiped':
          publishedKpNodesRef.current.clear();
          setSecretUnlocked(false);
          setLocked(true);
          notify(ev.reason);
          break;
        case 'guild_welcome_received': {
          if (daemonClient.isConnected()) {
            void daemonClient
              .sendCommand({
                type: 'join_guild_welcome',
                guild_id: ev.guild_id,
                primary_node: ev.primary_node,
                welcome_bytes: ev.welcome_bytes,
              })
              .then(async (evs) => {
                if (!evs.some((e) => e.type === 'error')) {
                  // Replenish a single-use KeyPackage on the node
                  void daemonClient
                    .sendCommand({ type: 'publish_key_package', node: ev.primary_node })
                    .catch(() => {});
                  await hydrateFromDaemon();
                  notify(
                    locale === 'en'
                      ? 'Joined guild via encrypted invitation'
                      : 'Вы присоединились к гильдии по зашифрованному приглашению',
                  );
                }
              })
              .catch(() => {});
          }
          break;
        }
        case 'node_info': {
          setNodes((prev) =>
            prev.map((n) => {
              if (n.id !== ev.node_id) return n;
              const isPrivate =
                ev.relay_mode === 'Private' || ev.storage_mode === 'Private' || n.isEmbedded;
              return {
                ...n,
                reachable: ev.reachable,
                pingMs: ev.ping_ms ?? n.pingMs,
                maxBlobMb:
                  ev.max_blob_bytes > 0
                    ? Math.max(1, Math.round(ev.max_blob_bytes / (1024 * 1024)))
                    : n.maxBlobMb,
                currentGuilds: ev.current_guilds,
                maxGuilds: ev.max_guilds,
                mode: isPrivate ? 'private' : 'public',
                runeLink: ev.rune_link || n.runeLink,
                uptime: ev.reachable ? '100%' : 'offline',
              };
            }),
          );
          break;
        }
        case 'update_settings': {
          setUpdateSettings({
            mode: ev.mode as UpdateSourceMode,
            autoCheck: ev.auto_check,
            seedUpdatesP2p: ev.seed_updates_p2p,
            customManifestUrl: ev.custom_manifest_url,
          });
          break;
        }
        case 'update_status': {
          setUpdateStatus({
            currentVersion: ev.current_version,
            latestVersion: ev.latest_version,
            updateAvailable: ev.update_available,
            changelog: ev.changelog,
            artifactPlatform: ev.artifact_platform,
            artifactSizeBytes: ev.artifact_size_bytes,
            artifactBlake3: ev.artifact_blake3,
            artifactSha256: ev.artifact_sha256,
            signingKeyId: ev.signing_key_id,
            sourceChannel: ev.source_channel,
            downloaded: ev.downloaded,
            stagedPath: ev.staged_path,
            checkedSources: ev.checked_sources,
            error: ev.error,
          });
          if (ev.downloaded) {
            setUpdateProgress(null);
          }
          break;
        }
        case 'update_progress': {
          setUpdateProgress({
            downloadedBytes: ev.downloaded_bytes,
            totalBytes: ev.total_bytes,
            verifiedChunks: ev.verified_chunks,
            totalChunks: ev.total_chunks,
            sourceChannel: ev.source_channel,
          });
          break;
        }
        case 'update_applying': {
          notify(
            ev.mode === 'manual_finder'
              ? locale === 'en'
                ? `Verified v${ev.version} opened in Finder (DB backup saved)`
                : `Проверенный образ v${ev.version} открыт в Finder (бэкап БД создан)`
              : locale === 'en'
                ? `Applying v${ev.version} — Rune will restart automatically…`
                : `Установка v${ev.version} — Rune перезапустится автоматически…`,
          );
          break;
        }
        case 'message_received': {
          const uiKey = wireScopeToUiKey(ev.scope_id, ev.channel_id);
          const isMe = ev.sender === currentUserRef.current.runeId;
          const contact = contactsRef.current.find(
            (c) => c.runeId === ev.sender || c.id === ev.sender,
          );
          const msg: ChatMessage = {
            id: ev.msg_id,
            scopeId: uiKey,
            senderId: isMe ? 'me' : ev.sender,
            senderName: isMe
              ? currentUserRef.current.displayName
              : contact?.petname || contact?.displayName || `${ev.sender.slice(0, 8)}…`,
            body: ev.body,
            createdAt: formatUnixClock(ev.created_at) || formatNowTime(),
            privacyLevel: fromWirePrivacy(ev.privacy_level),
            receiptStatus: 'delivered',
          };
          setMessagesByScope((prev) => {
            const list = prev[uiKey] ?? [];
            if (list.some((m) => m.id === msg.id)) return prev;
            return { ...prev, [uiKey]: [...list, msg] };
          });
          setFreshMessageId(msg.id);
          if (
            (ev.scope_id.startsWith('dm:') && !dmChatsRef.current.some((c) => c.id === uiKey)) ||
            (ev.scope_id.startsWith('group:') && !groupsRef.current.some((g) => g.id === uiKey))
          ) {
            void hydrateFromDaemon();
          }
          break;
        }
        case 'message_edited': {
          const uiKey = wireScopeToUiKey(ev.scope_id, ev.channel_id);
          setMessagesByScope((prev) => ({
            ...prev,
            [uiKey]: (prev[uiKey] ?? []).map((m) =>
              m.id === ev.msg_id ? { ...m, body: ev.new_body, edited: true } : m,
            ),
          }));
          break;
        }
        case 'message_deleted': {
          const uiKey = wireScopeToUiKey(ev.scope_id, ev.channel_id);
          setMessagesByScope((prev) => ({
            ...prev,
            [uiKey]: (prev[uiKey] ?? []).filter((m) => m.id !== ev.msg_id),
          }));
          break;
        }
        case 'dm_chat_created': {
          const level = fromWirePrivacy(ev.chat_level);
          const peer = contactsRef.current.find((c) => c.runeId === ev.peer || c.id === ev.peer);
          setDmChats((prev) => {
            if (prev.some((c) => c.id === ev.chat_id)) return prev;
            return [
              {
                id: ev.chat_id,
                peerId: ev.peer,
                peerRuneId: ev.peer,
                peerName: peer?.petname || peer?.displayName || `${ev.peer.slice(0, 8)}…`,
                peerStatus: peer?.status ?? 'online',
                chatType: level,
                title: ev.title ?? undefined,
                unreadCount: 0,
                lastMessagePreview: privacyMeta[level].title,
                lastActivity: formatNowTime(),
              },
              ...prev,
            ];
          });
          break;
        }
        case 'group_created':
        case 'group_updated': {
          void hydrateFromDaemon();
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
          break;
        }
        case 'voice_state_updated':
          if (ev.transferred_from_other_device) {
            notify(t('toastVoiceTransferred'));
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
          notify(t('toastBurnedBoth'));
          break;
        case 'explore_results': {
          const mapped: ExploreGuildItem[] = ev.guilds.map((g) => ({
            id: g.guild_id,
            name: g.meta.name,
            description: g.meta.description,
            tags: g.meta.tags,
            primaryNode: formatNodeHost(g.primary_node),
            joinPolicy: g.join_policy === 'Knock' ? 'По заявке' : 'Открытая',
            memberCount: g.member_count,
            runeSeed: g.guild_id,
          }));
          setExploreGuilds(mapped);
          break;
        }
        case 'error':
          notify(ev.message);
          break;
        default:
          break;
      }
    });

    return () => {
      offStatus();
      offEvents();
    };
  }, [hydrateFromDaemon, locale, notify, privacyMeta, t]);

  const currentMessages = currentScopeId ? (messagesByScope[currentScopeId] ?? []) : [];
  const homeNodeLimitMb = nodes.find((n) => n.isHome)?.maxBlobMb ?? 100;

  const dmUnreadTotal = useMemo(
    () =>
      dmChats.reduce((acc, c) => acc + c.unreadCount, 0) +
      groups.reduce((acc, g) => acc + g.unreadCount, 0),
    [dmChats, groups],
  );

  const mentionCandidates = useMemo(() => {
    if (mode === 'guild' && activeGuild) return activeGuild.members.map((m) => m.displayName);
    if (mode === 'group' && activeGroup) return activeGroup.members.map((m) => m.displayName);
    if (activeDm) return [activeDm.peerName];
    return [];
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
        label: `${name} (${c.title || privacyMeta[c.chatType].title})`,
        kind: 'dm',
      };
    }
    for (const grp of groups) {
      map[grp.id] = {
        scopeId: grp.id,
        label: `${t('groupLabelShort')} «${grp.localAlias || grp.name}»`,
        kind: 'group',
      };
    }
    return map;
  }, [guilds, dmChats, contacts, groups, privacyMeta, t]);

  const canDowngradeActiveGroup = useMemo(() => {
    if (!activeGroup) return false;
    if (activeGroup.ownerId === 'me') return true;
    const me = activeGroup.members.find((m) => m.id === 'me');
    return Boolean((me?.permissions ?? 0) & GROUP_PERM.DOWNGRADE_PRIVACY);
  }, [activeGroup]);

  const handleDisconnectDaemon = () => {
    daemonClient.disconnect(true);
    clearSessionDaemonConfig();
    setDaemonConfig({ baseUrl: daemonConfig.baseUrl, token: '' });
    notify(t('toastPreviewMode'));
  };

  const activeVoiceChannelName = useMemo(() => {
    if (!joinedVoiceChannelId) return t('voiceHallDefault');
    for (const g of guilds) {
      const found = g.channels.find((c) => c.id === joinedVoiceChannelId);
      if (found) return found.name;
    }
    return t('voiceHallDefault');
  }, [guilds, joinedVoiceChannelId, t]);

  const handleToggleDeafen = () => {
    if (!deafened) {
      setMicWasMutedBeforeDeafen(micMuted);
      setDeafened(true);
      setMicMuted(true);
      syncDaemonVoiceState(true, true, screenSharing);
    } else {
      setDeafened(false);
      setMicMuted(micWasMutedBeforeDeafen);
      syncDaemonVoiceState(micWasMutedBeforeDeafen, false, screenSharing);
    }
  };

  const handleToggleMic = () => {
    if (deafened) {
      setDeafened(false);
      setMicMuted(false);
      syncDaemonVoiceState(false, false, screenSharing);
    } else {
      const next = !micMuted;
      setMicMuted(next);
      syncDaemonVoiceState(next, deafened, screenSharing);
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
    notify(t('toastPrivacyUpdated'));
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
      lastSeen: locale === 'en' ? 'Paired just now' : 'Привязано только что',
      fingerprint: `ed25519:${Math.random().toString(16).slice(2, 6)}…${Math.random().toString(16).slice(2, 6)}`,
    };
    handleUpdateProfile({ devices: [...currentUser.devices, newDev] });
    notify(t('toastDeviceAdded'));
  };

  const handleRevokeDevice = (deviceId: string) => {
    const nextDevices = currentUser.devices.filter((d) => d.id !== deviceId);
    handleUpdateProfile({ devices: nextDevices });
    notify(t('toastDeviceRevoked'));
  };

  const getPrimaryNodeEndpoint = (): NodeEndpointWire | null => {
    const home = nodes.find((n) => n.isHome)?.nodeEndpoint ?? nodes[0]?.nodeEndpoint;
    return home ?? getDesktopBootstrap()?.embeddedNode ?? null;
  };

  const resolveNodeEndpoint = (selectedNodeId?: string): NodeEndpointWire | null => {
    if (selectedNodeId) {
      const picked = nodes.find((n) => n.id === selectedNodeId)?.nodeEndpoint;
      if (picked) return picked;
    }
    return getPrimaryNodeEndpoint();
  };

  const handleSendMessage = (
    body: string,
    privacyLevel: PrivacyLevel,
    replyTo?: { senderName: string; excerpt: string },
    attachment?: MessageAttachment,
    voiceNote?: VoiceNote,
    ttlSecs?: number | null,
  ) => {
    if (!currentScopeId) return;
    const now = formatNowTime();
    const expiresAtMs = ttlSecs ? Date.now() + ttlSecs * 1000 : undefined;

    const previewText = voiceNote
      ? t('voiceMessageLabel')
      : attachment
        ? attachment.filename
        : body;

    if (daemonClient.isConnected()) {
      const payloadBody = body || (attachment ? `[file: ${attachment.filename}]` : '[voice]');
      if (mode === 'guild' && activeGuild && activeChannel && isHex64(activeGuild.id) && isUuid(activeChannel.id)) {
        void daemonClient.sendCommand({
          type: 'send_guild_message',
          guild_id: activeGuild.id,
          channel_id: activeChannel.id,
          body: payloadBody,
          reply_to: null,
          mentions: [],
          voice_meta: voiceNote
            ? { duration_ms: voiceNote.durationSec * 1000, waveform: voiceNote.bars }
            : null,
          link_preview: null,
          ttl_secs: ttlSecs ?? null,
        });
        return;
      }
      if (mode === 'dm' && activeDm && activeDm.peerRuneId && isHex64(activeDm.peerRuneId)) {
        setDmChats((prev) =>
          prev.map((c) =>
            c.id === activeDm.id
              ? { ...c, lastMessagePreview: previewText, lastActivity: now }
              : c,
          ),
        );
        void daemonClient.sendCommand({
          type: 'send_direct_message',
          peer: activeDm.peerRuneId,
          chat_id: isUuid(activeDm.id) ? activeDm.id : null,
          privacy_level: toWirePrivacy(privacyLevel),
          body: payloadBody,
          reply_to: null,
          large_file_strategy: attachment?.deliveryMode === 'p2p' ? 'P2POnly' : null,
          voice_meta: voiceNote
            ? { duration_ms: voiceNote.durationSec * 1000, waveform: voiceNote.bars }
            : null,
          link_preview: null,
          ttl_secs: ttlSecs ?? null,
        });
        return;
      }
      if (mode === 'group' && activeGroup && isHex64(activeGroup.id)) {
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
        void daemonClient.sendCommand({
          type: 'send_group_message',
          group_id: activeGroup.id,
          body: payloadBody,
          ttl_secs: ttlSecs ?? null,
        });
        return;
      }
    }

    // Fallback (demo mode only)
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
          title: `${t('encryptedPreviewFallback')} (${host})`,
          description: t('linkPreviewsDesc'),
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

    if (mode === 'dm' && activeDm) {
      setDmChats((prev) =>
        prev.map((c) =>
          c.id === activeDm.id
            ? { ...c, lastMessagePreview: previewText, lastActivity: now }
            : c,
        ),
      );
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

  const handleDowngradeActiveChat = (newLevel: PrivacyLevel) => {
    const now = formatNowTime();
    if (mode === 'dm' && activeDm) {
      const fromLevel = activeDm.chatType;
      if (!canDowngradeChatLevel(fromLevel, newLevel)) return;
      if (fromLevel === 'secret' && !secretUnlocked) {
        notify(t('toastUnlockSecretFirst'));
        return;
      }
      if (daemonClient.isConnected() && activeDm.peerRuneId && isHex64(activeDm.peerRuneId) && isUuid(activeDm.id)) {
        void daemonClient.sendCommand({
          type: 'downgrade_dm_chat',
          chat_id: activeDm.id,
          peer: activeDm.peerRuneId,
          new_level: toWirePrivacy(newLevel),
        });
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
            senderName: 'System',
            isSystem: true,
            privacyLevel: newLevel,
            createdAt: now,
            body: `${t('sysDowngradedChat')} ${privacyMeta[fromLevel].title} → ${privacyMeta[newLevel].title}. ${t('sysDowngradedTail')}`,
          },
        ],
      }));
      notify(`${t('toastChatDowngraded')} ${privacyMeta[newLevel].title}`);
    } else if (mode === 'group' && activeGroup) {
      const fromLevel = activeGroup.chatType;
      if (!canDowngradeChatLevel(fromLevel, newLevel) || newLevel === 'super_secret') return;
      if (!canDowngradeActiveGroup) {
        notify(t('toastNoGroupDowngradePerm'));
        return;
      }
      if (daemonClient.isConnected() && isHex64(activeGroup.id)) {
        void daemonClient.sendCommand({
          type: 'downgrade_group_privacy',
          group_id: activeGroup.id,
          new_level: toWirePrivacy(newLevel),
        });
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
            senderName: 'System',
            isSystem: true,
            privacyLevel: newLevel,
            createdAt: now,
            body: `${t('sysDowngradedGroup')} ${privacyMeta[fromLevel].title} → ${privacyMeta[newLevel].title}.`,
          },
        ],
      }));
      notify(`${t('toastGroupDowngraded')} ${privacyMeta[newLevel].title}`);
    }
  };

  const handleForwardConfirm = (
    targetScopeId: string,
    targetLabel: string,
    hideOriginalSender: boolean,
  ) => {
    if (!forwardMessage || !canForwardMessage(forwardMessage.privacyLevel)) {
      notify(t('toastForwardBlocked'));
      return;
    }

    if (daemonClient.isConnected() && isUuid(forwardMessage.id)) {
      let srcScope = '';
      let srcChan = DEFAULT_DM_CHANNEL_ID;
      if (mode === 'guild' && activeGuild && activeChannel) {
        srcScope = guildWireScopeId(activeGuild.id);
        srcChan = activeChannel.id;
      } else if (mode === 'dm' && activeDm && activeDm.peerRuneId) {
        srcScope = dmWireScopeId(activeDm.peerRuneId, isUuid(activeDm.id) ? activeDm.id : null);
      } else if (mode === 'group' && activeGroup) {
        srcScope = groupWireScopeId(activeGroup.id);
      }

      const targetDm = dmChats.find((c) => c.id === targetScopeId);
      const targetGuild = guilds.find((g) => g.channels.some((ch) => ch.id === targetScopeId));
      if (srcScope && (targetDm?.peerRuneId || targetGuild)) {
        void daemonClient.sendCommand({
          type: 'forward_message',
          source_scope_id: srcScope,
          source_channel_id: srcChan,
          source_msg_id: forwardMessage.id,
          target_peer: targetDm?.peerRuneId ?? null,
          target_chat_id: targetDm && isUuid(targetDm.id) ? targetDm.id : null,
          target_guild_id: targetGuild?.id ?? null,
          target_channel_id: targetGuild ? targetScopeId : null,
          hide_original_sender: hideOriginalSender,
        });
        notify(`${t('toastForwardedTo')} ${targetLabel}`);
        return;
      }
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
    notify(`${t('toastForwardedTo')} ${targetLabel}`);
  };

  const handlePickFile = (
    fileInfo: { filename: string; sizeBytes: number; sizeLabel: string },
    privacyLevel: PrivacyLevel,
  ) => {
    const sizeMb = fileInfo.sizeBytes / (1024 * 1024);
    if (sizeMb > homeNodeLimitMb && privacyLevel === 'common') {
      setPendingLargeFile({ ...fileInfo, sizeMb, privacyLevel });
      return;
    }

    const attachment: MessageAttachment = {
      id: `att-${Date.now()}`,
      filename: fileInfo.filename,
      sizeLabel: fileInfo.sizeLabel,
      sizeBytes: fileInfo.sizeBytes,
      deliveryMode: privacyLevel === 'common' ? 'node' : 'p2p',
      storageNode: privacyLevel === 'common' ? activeGuild?.primaryNode : undefined,
    };
    handleSendMessage('', privacyLevel, undefined, attachment);
    notify(privacyLevel === 'common' ? t('toastFileSentNode') : t('toastFileSentDirect'));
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
          ? (nodes[0]?.name ?? 'public-node')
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
        ? t('toastFileP2p')
        : `${t('toastFileStoredOn')} ${storageNode}`,
    );
  };

  const getCurrentWireScope = (): { scopeId: string; channelId: string } | null => {
    if (mode === 'guild' && activeGuild && activeChannel && isHex64(activeGuild.id) && isUuid(activeChannel.id)) {
      return { scopeId: guildWireScopeId(activeGuild.id), channelId: activeChannel.id };
    }
    if (mode === 'dm' && activeDm && activeDm.peerRuneId && isHex64(activeDm.peerRuneId)) {
      return {
        scopeId: dmWireScopeId(activeDm.peerRuneId, isUuid(activeDm.id) ? activeDm.id : null),
        channelId: DEFAULT_DM_CHANNEL_ID,
      };
    }
    if (mode === 'group' && activeGroup && isHex64(activeGroup.id)) {
      return { scopeId: groupWireScopeId(activeGroup.id), channelId: DEFAULT_DM_CHANNEL_ID };
    }
    return null;
  };

  const handleEditMessage = (msgId: string, newBody: string) => {
    const wire = getCurrentWireScope();
    if (daemonClient.isConnected() && wire && isUuid(msgId)) {
      void daemonClient.sendCommand({
        type: 'edit_message',
        scope_id: wire.scopeId,
        channel_id: wire.channelId,
        target_msg_id: msgId,
        new_body: newBody,
      });
    }
    setMessagesByScope((prev) => ({
      ...prev,
      [currentScopeId]: (prev[currentScopeId] ?? []).map((m) =>
        m.id === msgId ? { ...m, body: newBody, edited: true } : m,
      ),
    }));
  };

  const handleDeleteMessage = (msgId: string) => {
    const wire = getCurrentWireScope();
    if (daemonClient.isConnected() && wire && isUuid(msgId)) {
      void daemonClient.sendCommand({
        type: 'delete_message',
        scope_id: wire.scopeId,
        channel_id: wire.channelId,
        target_msg_id: msgId,
      });
    }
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
    selectedNodeId?: string,
  ) => {
    if (daemonClient.isConnected()) {
      const primaryNode = resolveNodeEndpoint(selectedNodeId);
      if (!primaryNode) {
        notify(
          locale === 'en'
            ? 'Connect a rune-node first in Connected Nodes'
            : 'Сначала подключите rune-node в разделе «Ноды»',
        );
        return;
      }
      const backupNodes = nodes
        .filter((n) => n.nodeEndpoint && n.nodeEndpoint.node_id !== primaryNode.node_id)
        .map((n) => n.nodeEndpoint!);
      void daemonClient
        .sendCommand({
          type: 'create_guild',
          name,
          primary_node: primaryNode,
          backup_nodes: backupNodes,
          auto_failover: autoFailover,
          join_policy: toWireJoinPolicy(joinPolicy),
          history_visibility: historyVisibility,
        })
        .then(async (evs) => {
          const created = evs.find((e) => e.type === 'guild_created');
          await hydrateFromDaemon();
          if (created && created.type === 'guild_created') {
            setActiveGuildId(created.guild_id);
            setActiveChannelByGuild((prev) => ({
              ...prev,
              [created.guild_id]: created.default_channel_id,
            }));
            setMode('guild');
            notify(`${t('toastGuildCreated')}: «${name}»`);
          }
        });
      return;
    }

    const id = `guild-${Date.now()}`;
    const chId = `ch-${id}-main`;
    const newGuild: Guild = {
      id,
      name,
      runeSeed: seed,
      mlsEpoch: 1,
      primaryNode: 'local-node',
      backupNodes: [],
      autoFailover,
      joinPolicy,
      historyVisibility,
      isOwner: true,
      unreadTotal: 0,
      roles: [
        { id: 'owner', name: locale === 'en' ? 'Keepers' : 'Хранители' },
        { id: 'member', name: locale === 'en' ? 'Members' : 'Участники' },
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
          name: locale === 'en' ? 'general' : 'общий',
          kind: 'text',
          category: 'Текстовые',
          topic: name,
          privacyType: 'common',
        },
        {
          id: `vc-${id}-voice`,
          name: t('voiceHallDefault'),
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
    notify(`${t('toastGuildCreated')}: «${name}»`);
  };

  const handleJoinExploreGuild = (item: ExploreGuildItem) => {
    const existing = guilds.find((g) => g.id === item.id);
    if (existing) {
      setActiveGuildId(existing.id);
      setMode('guild');
      return;
    }
    if (daemonClient.isConnected() && isHex64(item.id)) {
      const primaryNode = getPrimaryNodeEndpoint();
      if (primaryNode) {
        void daemonClient
          .sendCommand({
            type: 'join_public_guild',
            guild_id: item.id,
            primary_node: primaryNode,
          })
          .then(async (evs) => {
            const joinedEv = evs.find((e) => e.type === 'guild_joined');
            await hydrateFromDaemon();
            if (joinedEv && joinedEv.type === 'guild_joined') {
              setActiveGuildId(joinedEv.guild_id);
              setActiveChannelByGuild((prev) => ({
                ...prev,
                [joinedEv.guild_id]: joinedEv.default_channel_id,
              }));
              setMode('guild');
              notify(`${t('toastJoinedPublicGuild')}: «${item.name}»`);
            }
          });
        return;
      }
    }

    const chId = `ch-${item.id}-main`;
    const joined: Guild = {
      id: item.id,
      name: item.name,
      runeSeed: item.runeSeed,
      mlsEpoch: 12,
      primaryNode: item.primaryNode,
      backupNodes: [],
      autoFailover: true,
      joinPolicy: item.joinPolicy,
      historyVisibility: 'Shared',
      unreadTotal: 0,
      roles: [{ id: 'member', name: locale === 'en' ? 'Members' : 'Участники' }],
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
          name: locale === 'en' ? 'general' : 'общий',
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
    notify(`${t('toastJoinedPublicGuild')}: «${item.name}»`);
  };

  const handleCreateChannel = (
    name: string,
    kind: ChannelKind,
    privacyType: PrivacyLevel,
  ) => {
    if (!activeGuild) return;
    if (daemonClient.isConnected() && isHex64(activeGuild.id)) {
      void daemonClient
        .sendCommand({
          type: 'create_channel',
          guild_id: activeGuild.id,
          name,
          kind: kind === 'voice' ? 'Voice' : 'Text',
        })
        .then(async () => {
          await hydrateFromDaemon();
          notify(`${t('toastChannelCreated')}: «${name}»`);
        });
      return;
    }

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
                  topic: kind === 'text' ? privacyMeta[privacyType].title : undefined,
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
    notify(`${t('toastChannelCreated')}: «${name}»`);
  };

  const handleImportContactRune = async (link: string): Promise<Contact | null> => {
    const cleaned = link.trim();
    if (!cleaned) return null;
    if (daemonClient.isConnected() && cleaned.startsWith('rune://')) {
      const evs = await daemonClient.sendCommand({ type: 'import_rune_link', link: cleaned });
      if (!evs.some((e) => e.type === 'error')) {
        await hydrateFromDaemon();
        notify(t('toastContactAdded'));
        return contactsRef.current[0] ?? null;
      }
      return null;
    }
    const labelRaw = cleaned
      .replace(/^rune:\/\/user\//i, '')
      .split(/[@/?]/)[0]
      .slice(0, 18);
    const displayName = labelRaw
      ? labelRaw.charAt(0).toUpperCase() + labelRaw.slice(1)
      : locale === 'en'
        ? 'New contact'
        : 'Новый контакт';
    const newContact: Contact = {
      id: `contact-${Date.now()}`,
      displayName,
      status: 'online',
      runeId: cleaned,
      devices: [
        {
          id: `dev-c-${Date.now()}`,
          label: t('slotPrimary'),
          runeId: 'algiz',
          activeNow: true,
          lastSeen: t('onlineShort'),
        },
      ],
    };
    setContacts((prev) => [newContact, ...prev]);
    notify(`${t('toastContactAdded')}: ${displayName}`);
    return newContact;
  };

  const handleCreateDmChat = (
    contact: Contact,
    chatType: PrivacyLevel,
    title?: string,
    selectedNodeId?: string,
  ) => {
    if (daemonClient.isConnected() && contact.runeId && isHex64(contact.runeId)) {
      const chosenNode =
        chatType === 'common' ? resolveNodeEndpoint(selectedNodeId) : null;
      void daemonClient
        .sendCommand({
          type: 'create_dm_chat',
          peer: contact.runeId,
          chat_level: toWirePrivacy(chatType),
          title: title ?? null,
          primary_node: chosenNode,
        })
        .then(async (evs) => {
          const created = evs.find((e) => e.type === 'dm_chat_created');
          await hydrateFromDaemon();
          if (created && created.type === 'dm_chat_created') {
            setActiveDmId(created.chat_id);
            setMode('dm');
            notify(`${t('toastDmCreated')}: ${contact.petname || contact.displayName}`);
          }
        });
      return;
    }

    const id = `dm-${contact.id}-${chatType}-${Date.now()}`;
    const newChat: DirectChat = {
      id,
      peerId: contact.id,
      peerRuneId: contact.runeId,
      peerName: contact.petname || contact.displayName,
      peerStatus: contact.status,
      chatType,
      title: title || privacyMeta[chatType].title,
      unreadCount: 0,
      lastMessagePreview: privacyMeta[chatType].title,
      lastActivity: formatNowTime(),
    };

    setDmChats((prev) => [newChat, ...prev]);
    setActiveDmId(id);
    setMode('dm');
    notify(`${t('toastDmCreated')}: ${contact.petname || contact.displayName}`);
  };

  const handleCreateGroup = (
    name: string,
    members: Contact[],
    chatType: Exclude<PrivacyLevel, 'super_secret'>,
    selectedNodeId?: string,
  ) => {
    if (daemonClient.isConnected()) {
      const peerIds = members
        .map((m) => m.runeId ?? m.id)
        .filter((id) => isHex64(id));
      void daemonClient
        .sendCommand({
          type: 'create_group',
          name,
          members: peerIds,
          chat_level: toWirePrivacy(chatType),
          primary_node: chatType === 'common' ? resolveNodeEndpoint(selectedNodeId) : null,
        })
        .then(async (evs) => {
          const created = evs.find((e) => e.type === 'group_created');
          await hydrateFromDaemon();
          if (created && created.type === 'group_created') {
            setActiveGroupId(created.group_id);
            setMode('group');
            notify(`${t('toastGroupCreated')}: «${name}»`);
          }
        });
      return;
    }

    const id = `grp-${Date.now()}`;
    const newGroup: GroupChat = {
      id,
      name,
      chatType,
      ownerId: 'me',
      version: 1,
      unreadCount: 0,
      lastMessagePreview: t('toastGroupCreated'),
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
    notify(`${t('toastGroupCreated')}: «${name}»`);
  };

  const handleToggleGroupPerm = (groupId: string, memberId: string, permBit: number) => {
    const targetGroup = groups.find((g) => g.id === groupId);
    const targetMember = targetGroup?.members.find((m) => m.id === memberId);
    const nextPerms = (targetMember?.permissions ?? 0) ^ permBit;
    if (daemonClient.isConnected() && isHex64(groupId) && isHex64(memberId)) {
      void daemonClient.sendCommand({
        type: 'set_group_member_perms',
        group_id: groupId,
        member: memberId,
        permissions: nextPerms,
      });
    }
    setGroups((prev) =>
      prev.map((g) =>
        g.id === groupId
          ? {
              ...g,
              version: g.version + 1,
              members: g.members.map((m) =>
                m.id === memberId ? { ...m, permissions: nextPerms } : m,
              ),
            }
          : g,
      ),
    );
    notify(t('toastGroupPermUpdated'));
  };

  const handleInviteToGroup = (groupId: string, contact: Contact) => {
    if (daemonClient.isConnected() && isHex64(groupId) && contact.runeId && isHex64(contact.runeId)) {
      void daemonClient
        .sendCommand({ type: 'invite_group_member', group_id: groupId, member: contact.runeId })
        .then(() => hydrateFromDaemon());
    }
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
    notify(`${t('toastGroupMemberAdded')}: ${contact.petname || contact.displayName}`);
  };

  const handleKickFromGroup = (groupId: string, memberId: string) => {
    if (daemonClient.isConnected() && isHex64(groupId) && isHex64(memberId)) {
      void daemonClient.sendCommand({
        type: 'kick_group_member',
        group_id: groupId,
        member: memberId,
      });
    }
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
    notify(t('toastGroupMemberKicked'));
  };

  const handleLeaveGroup = (groupId: string) => {
    if (daemonClient.isConnected() && isHex64(groupId)) {
      void daemonClient.sendCommand({ type: 'leave_group', group_id: groupId });
    }
    setGroups((prev) => prev.filter((g) => g.id !== groupId));
    setActiveGroupId(null);
    setMode('dm');
    notify(t('toastLeftGroup'));
  };

  const handleApproveKnock = (knockId: string) => {
    if (!activeGuild) return;
    const knock = activeGuild.knockRequests?.find((k) => k.id === knockId);
    if (!knock) return;
    if (daemonClient.isConnected() && isHex64(activeGuild.id) && isHex64(knock.applicantId)) {
      void daemonClient.sendCommand({
        type: 'approve_knock',
        guild_id: activeGuild.id,
        applicant: knock.applicantId,
        role_id: 1,
      });
    }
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
                  title: locale === 'en' ? 'New member' : 'Новый участник',
                  bio: knock.introText,
                  roleId: g.roles[g.roles.length - 1]?.id ?? '1',
                  status: 'online',
                  devices: [
                    {
                      id: `dev-k-${Date.now()}`,
                      label: t('slotPrimary'),
                      runeId: 'ansuz',
                      activeNow: true,
                      lastSeen: t('onlineShort'),
                    },
                  ],
                },
              ],
            }
          : g,
      ),
    );
    notify(t('toastKnockApproved'));
  };

  const handleRejectKnock = (knockId: string) => {
    if (!activeGuild) return;
    const knock = activeGuild.knockRequests?.find((k) => k.id === knockId);
    if (daemonClient.isConnected() && knock && isHex64(activeGuild.id) && isHex64(knock.applicantId)) {
      void daemonClient.sendCommand({
        type: 'reject_knock',
        guild_id: activeGuild.id,
        applicant: knock.applicantId,
      });
    }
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
    notify(t('toastKnockRejected'));
  };

  const handleMigrateGuildNode = (newHost: string) => {
    if (!activeGuild) return;
    const targetNode = nodes.find(
      (n) => n.address === newHost || n.address.split(':')[0] === newHost,
    );
    if (daemonClient.isConnected() && isHex64(activeGuild.id) && targetNode?.nodeEndpoint) {
      void daemonClient
        .sendCommand({
          type: 'migrate_guild_node',
          guild_id: activeGuild.id,
          new_primary_node: targetNode.nodeEndpoint,
        })
        .then(() => hydrateFromDaemon());
    }
    setGuilds((prev) =>
      prev.map((g) =>
        g.id === activeGuild.id
          ? { ...g, primaryNode: newHost, mlsEpoch: g.mlsEpoch + 1 }
          : g,
      ),
    );
    notify(`${t('toastGuildMigrated')} (${newHost})`);
  };

  const handleBanMember = (member: GuildMember) => {
    if (!activeGuild) return;
    if (daemonClient.isConnected() && isHex64(activeGuild.id) && isHex64(member.id)) {
      void daemonClient.sendCommand({
        type: 'ban_member',
        guild_id: activeGuild.id,
        member: member.id,
      });
    }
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
    notify(`${t('toastMemberBanned')} (${member.displayName})`);
  };

  const handleCycleMemberRole = (member: GuildMember) => {
    if (!activeGuild) return;
    const roles = activeGuild.roles;
    if (roles.length < 2) return;
    const currIdx = roles.findIndex((r) => r.id === member.roleId);
    const nextRole = roles[(currIdx + 1) % roles.length];
    if (daemonClient.isConnected() && isHex64(activeGuild.id) && isHex64(member.id)) {
      const numericRole = Number(nextRole.id);
      if (Number.isFinite(numericRole)) {
        void daemonClient.sendCommand({
          type: 'assign_role',
          guild_id: activeGuild.id,
          member: member.id,
          role_id: numericRole,
        });
      }
    }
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
    notify(`${t('toastRoleChanged')} ${nextRole.name}`);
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
      if (errEv && errEv.type === 'error') return { ok: false, error: errEv.message };
      const unlockedEv = evs.find((e) => e.type === 'profile_unlocked');
      if (unlockedEv && unlockedEv.type === 'profile_unlocked') {
        setActiveProfileId(unlockedEv.profile_id);
        await hydrateFromDaemon();
        setLocked(false);
        return { ok: true };
      }
      const wipedEv = evs.find((e) => e.type === 'account_wiped');
      if (wipedEv && wipedEv.type === 'account_wiped') {
        await refreshLocalProfiles();
        return { ok: false, error: wipedEv.reason };
      }
      return { ok: false, error: t('wrongPasswordErr') };
    }

    if (!demoMode) {
      return { ok: false, error: t('daemonNoReplyErr') };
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
      notify(t('toastDuressTriggered'));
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
        await hydrateFromDaemon();
        return {
          profileId: createdEv.profile_id,
          mnemonic: createdEv.mnemonic,
          runeId: createdEv.rune_id,
        };
      }
      throw new Error(t('createFailedErr'));
    }

    if (!demoMode) {
      throw new Error(t('daemonNoReplyErr'));
    }

    const id = `prof-${Date.now()}`;
    const tag = Math.random().toString(36).slice(2, 6);
    const slug = params.displayName.toLowerCase().replace(/\s+/g, '').slice(0, 10) || 'rune';
    const runeId = `${slug}#${tag}`;
    const mnemonic = generatePreviewMnemonic(params.wordCount, locale);
    const newProfile: LocalProfile = {
      id,
      displayName: params.displayName,
      title: 'Rune',
      bio: '',
      runeId,
      status: 'online',
      biometricEnabled: true,
      isHidden: params.hidden,
      privacySettings: DEFAULT_PRIVACY_SETTINGS,
      devices: [
        {
          id: `dev-${Date.now()}`,
          label: t('currentDeviceTag'),
          runeId: 'othala',
          activeNow: true,
          lastSeen: t('onlineShort'),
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
        vault_node: getPrimaryNodeEndpoint(),
      });
      const errEv = evs.find((e) => e.type === 'error');
      if (errEv && errEv.type === 'error') return { ok: false, error: errEv.message };
      const unlocked = evs.find((e) => e.type === 'profile_unlocked');
      if (unlocked && unlocked.type === 'profile_unlocked') {
        setActiveProfileId(unlocked.profile_id);
        await hydrateFromDaemon();
        setLocked(false);
        return { ok: true };
      }
      return { ok: false, error: t('recoverFailedErr') };
    }

    if (!demoMode) {
      return { ok: false, error: t('recoverFailedErr') };
    }

    const id = `rec-${Date.now()}`;
    const recovered: LocalProfile = {
      id,
      displayName: params.displayName,
      title: 'Rune',
      bio: '',
      runeId: `${params.displayName.toLowerCase().replace(/\s+/g, '').slice(0, 8)}#r9v2`,
      status: 'online',
      biometricEnabled: true,
      privacySettings: DEFAULT_PRIVACY_SETTINGS,
      devices: [
        {
          id: `dev-${Date.now()}`,
          label: t('currentDeviceTag'),
          runeId: 'ingwaz',
          activeNow: true,
          lastSeen: t('onlineShort'),
        },
      ],
    };
    setProfiles((prev) => [...prev, recovered]);
    setActiveProfileId(id);
    setLocked(false);
    return { ok: true };
  };

  const handleExportProfileFile = () => {
    if (daemonClient.isConnected()) {
      const backupPass = window.prompt(
        locale === 'en'
          ? 'Enter a password to encrypt the .rune-profile backup:'
          : 'Введите пароль для шифрования файла .rune-profile:',
      );
      if (!backupPass || !backupPass.trim()) return;
      void daemonClient
        .sendCommand({
          type: 'export_profile_backup',
          backup_password: backupPass.trim(),
        })
        .then((evs) => {
          const exported = evs.find((e) => e.type === 'profile_backup_exported');
          if (exported && exported.type === 'profile_backup_exported') {
            const binary = window.atob(exported.bytes_b64);
            const bytes = new Uint8Array(binary.length);
            for (let i = 0; i < binary.length; i += 1) bytes[i] = binary.charCodeAt(i);
            const blob = new Blob([bytes], { type: 'application/json' });
            const url = URL.createObjectURL(blob);
            const a = document.createElement('a');
            a.href = url;
            a.download = exported.filename;
            a.click();
            URL.revokeObjectURL(url);
            notify(t('toastBackupExported'));
          }
        });
      return;
    }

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
    notify(t('toastBackupExported'));
  };

  const handleProbeAllNodes = useCallback(async () => {
    if (!daemonClient.isConnected()) return;
    const list = nodesRef.current;
    await Promise.all(
      list
        .filter((n) => n.nodeEndpoint)
        .map((n) =>
          daemonClient
            .sendCommand({ type: 'check_node_info', node: n.nodeEndpoint! })
            .catch(() => []),
        ),
    );
  }, []);

  const handleSyncAllNow = useCallback(async () => {
    if (!daemonClient.isConnected()) return;
    await daemonClient.sendCommand({ type: 'drain_p2p_inbox' }).catch(() => []);
    for (const n of nodesRef.current) {
      if (n.nodeEndpoint) {
        await daemonClient
          .sendCommand({ type: 'sync_mailbox', node: n.nodeEndpoint, after_seq: 0 })
          .catch(() => []);
      }
    }
    for (const g of guildsRef.current) {
      if (isHex64(g.id)) {
        await daemonClient
          .sendCommand({ type: 'sync_guild', guild_id: g.id, after_seq: 0 })
          .catch(() => []);
      }
    }
    await hydrateFromDaemon();
    notify(locale === 'en' ? 'Synchronized with connected nodes' : 'Синхронизация с нодами завершена');
  }, [hydrateFromDaemon, locale, notify]);

  const handleAddNodeLink = async (link: string) => {
    if (!daemonClient.isConnected()) return;
    const evs = await daemonClient.sendCommand({ type: 'import_rune_link', link });
    if (!evs.some((e) => e.type === 'error')) {
      await hydrateFromDaemon();
      await handleProbeAllNodes();
      await handleSyncAllNow();
      notify(locale === 'en' ? 'Node connected' : 'Нода подключена');
    }
  };

  const handleSetPrimaryNode = async (nodeId: string) => {
    if (!daemonClient.isConnected()) {
      setNodes((prev) => prev.map((n) => ({ ...n, isHome: n.id === nodeId })));
      notify(locale === 'en' ? 'Primary node updated' : 'Основная нода обновлена');
      return;
    }
    const evs = await daemonClient.sendCommand({ type: 'set_primary_node', node_id: nodeId });
    if (!evs.some((e) => e.type === 'error')) {
      await hydrateFromDaemon();
      notify(locale === 'en' ? 'Primary node updated' : 'Основная нода обновлена');
    }
  };

  const handleRemoveNode = async (nodeId: string) => {
    if (!daemonClient.isConnected()) {
      setNodes((prev) => prev.filter((n) => n.id !== nodeId));
      notify(locale === 'en' ? 'Node disconnected' : 'Нода отключена');
      return;
    }
    const evs = await daemonClient.sendCommand({ type: 'remove_known_node', node_id: nodeId });
    if (!evs.some((e) => e.type === 'error')) {
      publishedKpNodesRef.current.delete(nodeId);
      await hydrateFromDaemon();
      notify(locale === 'en' ? 'Node disconnected' : 'Нода отключена');
    }
  };

  const handleSaveUpdateSettings = async (next: UpdateSettingsState) => {
    setUpdateSettings(next);
    if (!daemonClient.isConnected()) {
      notify(locale === 'en' ? 'Update preferences saved' : 'Настройки обновлений сохранены');
      return;
    }
    const evs = await daemonClient.sendCommand({
      type: 'update_update_settings',
      mode: next.mode,
      auto_check: next.autoCheck,
      seed_updates_p2p: next.seedUpdatesP2p,
      custom_manifest_url: next.customManifestUrl,
    });
    if (!evs.some((e) => e.type === 'error')) {
      notify(locale === 'en' ? 'Update preferences saved' : 'Настройки обновлений сохранены');
    }
  };

  const handleCheckForUpdates = async () => {
    if (!daemonClient.isConnected()) {
      notify(locale === 'en' ? 'Connect local daemon to check updates' : 'Подключите демон для проверки обновлений');
      return;
    }
    setUpdateBusy('checking');
    try {
      const evs = await daemonClient.sendCommand({ type: 'check_for_updates' });
      const st = evs.find((e) => e.type === 'update_status');
      if (st && st.type === 'update_status') {
        if (st.update_available && st.latest_version) {
          notify(
            locale === 'en'
              ? `Verified update v${st.latest_version} available`
              : `Доступно проверенное обновление v${st.latest_version}`,
          );
        } else if (!st.error) {
          notify(locale === 'en' ? 'Rune is up to date' : 'Установлена последняя версия Rune');
        }
      }
    } finally {
      setUpdateBusy('idle');
    }
  };

  const handleDownloadUpdate = async () => {
    if (!daemonClient.isConnected()) return;
    setUpdateBusy('downloading');
    try {
      const evs = await daemonClient.sendCommand({ type: 'download_update' });
      const st = evs.find((e) => e.type === 'update_status');
      if (st && st.type === 'update_status' && st.downloaded) {
        notify(
          locale === 'en'
            ? `Update v${st.latest_version} verified (Ed25519 + BLAKE3 + SHA-256)`
            : `Обновление v${st.latest_version} проверено (Ed25519 + BLAKE3 + SHA-256)`,
        );
      }
    } finally {
      setUpdateBusy('idle');
    }
  };

  const handleApplyUpdate = async () => {
    if (!daemonClient.isConnected()) return;
    setUpdateBusy('applying');
    try {
      await daemonClient.sendCommand({ type: 'apply_update' });
    } finally {
      setUpdateBusy('idle');
    }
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
        onConnectDaemon={(cfg) => handleConnectDaemon(cfg, false)}
        onDisconnectDaemon={handleDisconnectDaemon}
      />
    );
  }

  return (
    <div className="rune-shell">
      <GuildRail
        mode={mode}
        guilds={guilds}
        activeGuildId={activeGuild?.id ?? null}
        dmUnreadTotal={dmUnreadTotal}
        externalNodesCount={externalNodesCount}
        onSelectDmMode={() => setMode('dm')}
        onSelectGuild={(guildId) => {
          setMode('guild');
          setActiveGuildId(guildId);
        }}
        onOpenAddServer={() => {
          if (daemonClient.isConnected()) {
            void daemonClient.sendCommand({ type: 'explore_guilds', query: null, tag: null });
          }
          setShowAddServer(true);
        }}
        onOpenNodes={() => setShowNodesModal(true)}
        onLockApp={() => {
          stopScreenShare(false);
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
        activeChannelId={activeChannel?.id ?? null}
        contacts={contacts}
        dmChats={dmChats}
        activeDmId={activeDm?.id ?? null}
        groups={groups}
        activeGroupId={activeGroupId}
        currentUser={currentUser}
        joinedVoiceChannelId={joinedVoiceChannelId}
        micMuted={micMuted}
        deafened={deafened}
        screenSharing={screenSharing}
        audioPreset={audioPreset}
        streamConfig={streamConfig}
        peerVolumes={currentUser.privacySettings.peer_volumes}
        onChangeAudioPreset={(preset) => {
          setAudioPreset(preset);
          notify(t('toastAudioPresetUpdated'));
        }}
        onChangeStreamPreset={handleSelectStreamPreset}
        onSetPeerVolume={handleSetPeerVolume}
        onOpenScreenShareModal={() => {
          setStreamError(null);
          setShowScreenShareModal(true);
        }}
        onTransferVoiceToThisDevice={() => notify(t('toastVoiceTransferred'))}
        onSelectChannel={(chId) => {
          if (!activeGuild) return;
          setActiveChannelByGuild((prev) => ({ ...prev, [activeGuild.id]: chId }));
        }}
        onToggleVoiceChannel={(chId) => {
          if (joinedVoiceChannelId === chId) {
            stopScreenShare(false);
            if (daemonClient.isConnected()) {
              void daemonClient.sendCommand({ type: 'leave_voice', room_id: `voice:${chId}` });
            }
            setJoinedVoiceChannelId(null);
          } else {
            if (daemonClient.isConnected()) {
              void daemonClient.sendCommand({
                type: 'join_voice',
                room_id: `voice:${chId}`,
                muted: micMuted,
                deafened,
              });
            }
            setJoinedVoiceChannelId(chId);
          }
        }}
        onLeaveVoice={() => {
          stopScreenShare(false);
          if (daemonClient.isConnected() && joinedVoiceChannelId) {
            void daemonClient.sendCommand({
              type: 'leave_voice',
              room_id: `voice:${joinedVoiceChannelId}`,
            });
          }
          setJoinedVoiceChannelId(null);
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
        onOpenAddServer={() => setShowAddServer(true)}
        onPinFriend={(peerId) => {
          const curr = contacts.find((c) => c.id === peerId);
          const nextPinned = !curr?.pinned;
          if (daemonClient.isConnected() && isHex64(peerId)) {
            void daemonClient.sendCommand({
              type: 'pin_item',
              item: { kind: 'friend', rune_id: peerId },
              pinned: nextPinned,
            });
          }
          setContacts((prev) =>
            prev.map((c) => (c.id === peerId ? { ...c, pinned: nextPinned } : c)),
          );
          notify(t('toastPinUpdated'));
        }}
        onRenameFriendLocal={(peerId, currentName) => {
          const next = window.prompt(t('toastLocalRenamePrompt'), currentName);
          if (next === null) return;
          const alias = next.trim() || null;
          if (daemonClient.isConnected() && isHex64(peerId)) {
            void daemonClient.sendCommand({
              type: 'rename_local',
              item: { kind: 'friend', rune_id: peerId },
              alias,
            });
          }
          setContacts((prev) =>
            prev.map((c) =>
              c.id === peerId ? { ...c, petname: alias ?? undefined } : c,
            ),
          );
          notify(t('toastLocalRenameSaved'));
        }}
        onBlockFriend={(peerId) => {
          if (daemonClient.isConnected() && isHex64(peerId)) {
            void daemonClient.sendCommand({ type: 'block_user', user: peerId });
          }
          setContacts((prev) =>
            prev.map((c) => (c.id === peerId ? { ...c, blocked: true } : c)),
          );
          notify(t('toastBlocked'));
        }}
        onRemoveFriend={(peerId) => {
          if (daemonClient.isConnected() && isHex64(peerId)) {
            void daemonClient.sendCommand({ type: 'remove_friend', peer: peerId });
          }
          setContacts((prev) => prev.filter((c) => c.id !== peerId));
          setDmChats((prev) => prev.filter((c) => c.peerId !== peerId));
          notify(t('toastFriendRemoved'));
        }}
        onPinGroup={(groupId) => {
          const curr = groups.find((g) => g.id === groupId);
          const nextPinned = !curr?.pinned;
          if (daemonClient.isConnected() && isHex64(groupId)) {
            void daemonClient.sendCommand({
              type: 'pin_item',
              item: { kind: 'group', group_id: groupId },
              pinned: nextPinned,
            });
          }
          setGroups((prev) =>
            prev.map((g) => (g.id === groupId ? { ...g, pinned: nextPinned } : g)),
          );
        }}
        onOpenCreateChannel={(kind) => setCreateChannelKind(kind)}
        onOpenGuildManage={() => setShowGuildManage(true)}
        onOpenProfile={() => setShowProfilePage(true)}
        onOpenSettings={() => setShowSettings(true)}
      />

      <ChatHall
        mode={mode}
        currentUser={currentUser}
        channel={activeChannel}
        dmChat={activeDm}
        groupChat={activeGroup}
        messages={currentMessages}
        freshMessageId={freshMessageId}
        secretUnlocked={secretUnlocked}
        antiSpyBlur={antiSpyBlur}
        showMembers={showMembers}
        selfRuneId={currentUser.runeId}
        nodeLimitMb={homeNodeLimitMb}
        mentionCandidates={mentionCandidates}
        canDowngradeActiveGroup={canDowngradeActiveGroup}
        activeScreenStream={activeScreenStream}
        streamConfig={streamConfig}
        activeVoiceChannelName={activeVoiceChannelName}
        onSelectStreamPresetLive={handleSelectStreamPreset}
        onOpenStreamSettings={() => {
          setStreamError(null);
          setShowScreenShareModal(true);
        }}
        onStopScreenStream={() => stopScreenShare(false)}
        onUnlockSecretLayer={(pwd) => {
          if (daemonClient.isConnected()) {
            void daemonClient
              .sendCommand({
                type: 'unlock_secret_layer',
                secret_password: pwd,
              })
              .then((evs) => {
                if (!evs.some((e) => e.type === 'error')) {
                  setSecretUnlocked(true);
                }
              });
          } else {
            setSecretUnlocked(true);
          }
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
          if (daemonClient.isConnected() && activeDm?.peerRuneId && isHex64(activeDm.peerRuneId)) {
            void daemonClient.sendCommand({
              type: 'close_super_secret_session',
              peer: activeDm.peerRuneId,
              burn_for_both: burnForBoth,
            });
          }
          setMessagesByScope((prev) => ({ ...prev, [currentScopeId]: [] }));
          notify(burnForBoth ? t('toastBurnedBoth') : t('toastBurnedLocal'));
        }}
        onDowngradeChatPrivacy={handleDowngradeActiveChat}
        onOpenSearch={() => setShowSearchModal(true)}
        onOpenAddServer={() => setShowAddServer(true)}
        onOpenNewChat={() => setNewChatPeerId(null)}
        onOpenNodes={() => setShowNodesModal(true)}
        onCopyContactRune={() => {
          const link = currentUser.contactRuneLink || `rune://user/${currentUser.runeId}`;
          navigator.clipboard?.writeText(link).catch(() => {});
          notify(t('toastProfileCopied'));
        }}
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
          selfRuneId={currentUser.runeId}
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

      {showProfilePage && (
        <ProfilePage
          profile={currentUser}
          onClose={() => {
            if (daemonClient.isConnected()) {
              void daemonClient.sendCommand({
                type: 'update_profile',
                display_name: currentUser.displayName,
                bio: currentUser.bio,
                publish_to_nodes: [],
              });
            }
            setShowProfilePage(false);
          }}
          onUpdateProfile={handleUpdateProfile}
          onPublishProfileCard={() => {
            if (daemonClient.isConnected()) {
              const publishNodes = nodes
                .map((n) => n.nodeEndpoint)
                .filter((ep): ep is NodeEndpointWire => Boolean(ep));
              void daemonClient.sendCommand({
                type: 'update_profile',
                display_name: currentUser.displayName,
                bio: currentUser.bio,
                publish_to_nodes: publishNodes,
              });
            }
            notify(t('toastProfilePublished'));
          }}
          onAddDevice={handleAddDevice}
          onRevokeDevice={handleRevokeDevice}
          onNotify={notify}
        />
      )}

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
              aria-label={t('close')}
            >
              <X size={15} />
            </button>
            <ProfileCard
              displayName={inspectedMember.displayName}
              title={inspectedMember.title}
              bio={inspectedMember.bio}
              status={inspectedMember.status}
              devices={inspectedMember.devices}
              crystalSeed={inspectedMember.id}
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
                          runeId: isHex64(inspectedMember.id) ? inspectedMember.id : undefined,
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
                    <span>{t('sendMessageBtn')}</span>
                  </button>

                  {activeGuild?.isOwner && (
                    <div className="member-mod-row">
                      <button
                        type="button"
                        className="btn-ghost"
                        style={{ flex: 1, height: 32, fontSize: 12 }}
                        onClick={() => handleCycleMemberRole(inspectedMember)}
                      >
                        <Shield size={12.5} />
                        <span>{t('changeRoleBtn')}</span>
                      </button>
                      <button
                        type="button"
                        className="btn-danger"
                        style={{ height: 32, fontSize: 12, padding: '0 12px' }}
                        onClick={() => handleBanMember(inspectedMember)}
                        title={t('banMemberTitle')}
                      >
                        <UserMinus size={12.5} />
                        <span>{t('banMemberBtn')}</span>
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
          nodes={nodes}
          initialPeerId={newChatPeerId ?? undefined}
          onClose={() => setNewChatPeerId(undefined)}
          onCreateChat={handleCreateDmChat}
          onImportContactRune={handleImportContactRune}
        />
      )}

      {showCreateGroup && (
        <CreateGroupModal
          contacts={contacts}
          nodes={nodes}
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
          exploreGuilds={exploreGuilds}
          nodes={nodes}
          onClose={() => setShowAddServer(false)}
          onCreateServer={handleCreateServer}
          onJoinInvite={(code) => {
            if (daemonClient.isConnected()) {
              void daemonClient
                .sendCommand({ type: 'import_rune_link', link: code })
                .then(async (evs) => {
                  if (!evs.some((e) => e.type === 'error')) {
                    await hydrateFromDaemon();
                    notify(t('toastInviteAccepted'));
                  }
                });
            } else {
              notify(t('toastInviteAccepted'));
            }
          }}
          onJoinExploreGuild={handleJoinExploreGuild}
          onSubmitKnock={(item, intro) => {
            if (daemonClient.isConnected() && isHex64(item.id)) {
              const primaryNode = getPrimaryNodeEndpoint();
              if (primaryNode) {
                void daemonClient.sendCommand({
                  type: 'submit_knock',
                  guild_id: item.id,
                  primary_node: primaryNode,
                  intro_text: intro,
                });
              }
            }
            notify(t('toastKnockSent'));
          }}
        />
      )}

      {createChannelKind && activeGuild && (
        <CreateChannelModal
          guildName={activeGuild.name}
          initialKind={createChannelKind}
          onClose={() => setCreateChannelKind(null)}
          onCreateChannel={handleCreateChannel}
        />
      )}

      {showGuildManage && activeGuild && (
        <GuildInviteModal
          guild={activeGuild}
          contacts={contacts}
          nodes={nodes}
          onClose={() => setShowGuildManage(false)}
          onInviteContact={(contact) => {
            if (daemonClient.isConnected() && isHex64(activeGuild.id) && contact.runeId && isHex64(contact.runeId)) {
              void daemonClient
                .sendCommand({
                  type: 'invite_member',
                  guild_id: activeGuild.id,
                  member: contact.runeId,
                  role_id: 1,
                })
                .then(() => hydrateFromDaemon());
            }
            notify(`${t('toastInviteSent')} ${contact.petname || contact.displayName}`);
          }}
          onApproveKnock={handleApproveKnock}
          onRejectKnock={handleRejectKnock}
          onToggleAutoFailover={() => {
            setGuilds((prev) =>
              prev.map((g) =>
                g.id === activeGuild.id ? { ...g, autoFailover: !g.autoFailover } : g,
              ),
            );
            notify(!activeGuild.autoFailover ? t('toastFailoverOn') : t('toastFailoverOff'));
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
          nodes={nodes}
          onClose={() => setPendingLargeFile(null)}
          onConfirm={handleConfirmLargeFile}
        />
      )}

      {showScreenShareModal && (
        <ScreenShareModal
          config={streamConfig}
          isLive={screenSharing}
          isStarting={isStartingStream}
          errorMessage={streamError}
          onClose={() => {
            setShowScreenShareModal(false);
            setStreamError(null);
          }}
          onStartRealCapture={handleStartRealScreenCapture}
          onStartPreviewCapture={handleStartPreviewScreenCapture}
          onApplyLiveConfig={handleApplyStreamConfig}
          onStopStream={() => stopScreenShare(false)}
        />
      )}

      {showSettings && (
        <SettingsModal
          profile={currentUser}
          activeGuild={activeGuild}
          nodes={nodes}
          blockedContacts={contacts.filter((c) => c.blocked)}
          antiSpyDefault={antiSpyBlur}
          vaultMode={vaultMode}
          daemonStatus={daemonStatus}
          daemonConfig={daemonConfig}
          daemonDetail={daemonDetail}
          onToggleAntiSpyDefault={() => setAntiSpyBlur((b) => !b)}
          onUpdatePrivacySettings={handleUpdatePrivacySettings}
          onUnblockContact={(peerId) => {
            if (daemonClient.isConnected() && isHex64(peerId)) {
              void daemonClient.sendCommand({ type: 'unblock_user', user: peerId });
            }
            setContacts((prev) =>
              prev.map((c) => (c.id === peerId ? { ...c, blocked: false } : c)),
            );
            notify(t('toastUnblocked'));
          }}
          onChangeVaultMode={(m) => {
            setVaultMode(m);
            if (daemonClient.isConnected()) {
              const manualNodes = nodes
                .map((n) => n.nodeEndpoint)
                .filter((ep): ep is NodeEndpointWire => Boolean(ep));
              void daemonClient.sendCommand({
                type: 'update_vault_config',
                config: {
                  mode: toWireVaultMode(m),
                  manual_nodes: manualNodes,
                  auto_replica_count: 2,
                },
              });
            }
            notify(t('toastVaultModeUpdated'));
          }}
          onSyncVaultNow={() => {
            if (daemonClient.isConnected()) {
              void daemonClient.sendCommand({ type: 'sync_vault' });
            }
            notify(t('toastVaultSynced'));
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
            notify(t('toastSecretPinUpdated'));
          }}
          onChangeLocalPassword={async (oldPassword, newPassword) => {
            if (daemonClient.isConnected()) {
              await daemonClient.sendCommand({
                type: 'change_local_password',
                old_password: oldPassword,
                new_password: newPassword,
              });
            }
            notify(t('toastLocalPassChanged'));
          }}
          onSaveWipePolicy={async (policy: WipePolicyConfig, duressPassword?: string) => {
            if (daemonClient.isConnected()) {
              await daemonClient.sendCommand({
                type: 'update_wipe_policy',
                policy,
              });
              if (duressPassword) {
                const primary = window.prompt(
                  locale === 'en'
                    ? 'Confirm current device password to set duress password:'
                    : 'Подтвердите текущий пароль устройства для установки экстренного пароля:',
                );
                if (primary) {
                  await daemonClient.sendCommand({
                    type: 'set_duress_password',
                    primary_password: primary,
                    duress_password: duressPassword,
                  });
                }
              }
            }
            handleUpdateProfile({ wipePolicy: policy, duressPassword });
            notify(t('toastWipePolicySaved'));
          }}
          onDeleteAccount={async (deleteEverywhere, confirmPassword) => {
            if (daemonClient.isConnected()) {
              const evs = await daemonClient.sendCommand({
                type: 'delete_account',
                delete_everywhere: deleteEverywhere,
                delete_guild_messages: deleteEverywhere,
                confirm_password: confirmPassword,
              });
              if (evs.some((e) => e.type === 'error')) return;
              await refreshLocalProfiles();
            }
            setShowSettings(false);
            setSecretUnlocked(false);
            setLocked(true);
            notify(deleteEverywhere ? t('toastDeletedEverywhere') : t('toastDeletedLocal'));
          }}
          onConnectDaemon={(cfg) => handleConnectDaemon(cfg, false)}
          onDisconnectDaemon={handleDisconnectDaemon}
          onAddNodeLink={handleAddNodeLink}
          onOpenNodes={() => setShowNodesModal(true)}
          updateSettings={updateSettings}
          updateStatus={updateStatus}
          updateProgress={updateProgress}
          updateBusy={updateBusy}
          onSaveUpdateSettings={handleSaveUpdateSettings}
          onCheckForUpdates={handleCheckForUpdates}
          onDownloadUpdate={handleDownloadUpdate}
          onApplyUpdate={handleApplyUpdate}
          onClose={() => setShowSettings(false)}
          onNotify={notify}
        />
      )}

      {showNodesModal && (
        <NodesModal
          nodes={nodes}
          onConnectNode={handleAddNodeLink}
          onSetPrimaryNode={handleSetPrimaryNode}
          onRemoveNode={handleRemoveNode}
          onProbeAllNodes={handleProbeAllNodes}
          onSyncNow={handleSyncAllNow}
          onClose={() => setShowNodesModal(false)}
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
