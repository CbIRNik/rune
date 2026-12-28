import React, { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import {
  MessageSquare,
  Phone,
  PhoneOff,
  Plus,
  Shield,
  Trash2,
  UserMinus,
  UserPlus,
  Users,
  X,
} from 'lucide-react';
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
  PluginStatusWire,
  toWirePrivacy,
  VoiceStateWire,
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
  isPrivateNetworkEndpoint,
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
  CallLogEvent,
  canDowngradeChatLevel,
  canForwardMessage,
  ChannelKind,
  ChatMessage,
  Contact,
  CUSTOM_MEMBER_ROLE_ID_MIN,
  DEFAULT_MEDIA_DEVICE_SETTINGS,
  DEFAULT_PRIVACY_SETTINGS,
  DEFAULT_UPDATE_SETTINGS,
  DEFAULT_WIPE_POLICY,
  DirectChat,
  estimateStreamBitrateKbps,
  ExploreGuildItem,
  ForumPostMeta,
  GROUP_PERM,
  GroupChat,
  Guild,
  GuildChannel,
  GuildMember,
  GuildRole,
  LargeFileStrategyChoice,
  LocalProfile,
  MediaDeviceSettings,
  MessageAttachment,
  NodeDescriptor,
  PairedDevice,
  PrivacyLevel,
  ROLE_PERM,
  ScreenStreamConfig,
  StreamQualityPreset,
  UpdateProgressState,
  UpdateSettingsState,
  UpdateSourceMode,
  UpdateStatusState,
  UserPrivacySettingsConfig,
  VaultSyncMode,
  VoiceNote,
  WhisperRecipientRef,
  WipePolicyConfig,
} from './types/rune';
import {
  applyStreamQualityConstraints,
  defaultScreenStreamConfig,
  ScreenCaptureError,
  startDisplayCapture,
  startPreviewCanvasCapture,
  stopActiveScreenStream,
} from './media/screenCapture';
import {
  CallSignalingNodeHint,
  IncomingCallInvite,
  MusicControlCommand,
  MusicRoomState,
  MusicTrackMeta,
  RemotePeerMedia,
  VoiceRtcManager,
} from './media/voiceRtc';
import { RuneMusicPlayer } from './media/musicPlayer';
import { AddServerModal } from './components/AddServerModal';
import { ChannelSidebar } from './components/ChannelSidebar';
import {
  ActiveChatMode,
  ChatHall,
  RecentCallBannerInfo,
  WhisperCandidate,
} from './components/ChatHall';
import {
  CreateGroupModal,
  ForwardModal,
  SearchDestination,
  SearchModal,
} from './components/GroupAndSearchModals';
import {
  ChannelSettingsModal,
  CreateChannelModal,
  LargeFileModal,
} from './components/GuildModals';
import { GuildRail } from './components/GuildRail';
import { GuildSettingsPage } from './components/GuildSettingsPage';
import { InspectorDrawer } from './components/InspectorDrawer';
import { LockScreen } from './components/LockScreen';
import { NewChatModal } from './components/NewChatModal';
import { NodesModal } from './components/NodesModal';
import { PrivacyIcon } from './components/PrivacyIcon';
import { ProfileCard } from './components/ProfileCard';
import { ProfilePage, ProfileSection } from './components/ProfilePage';
import { ScreenShareModal } from './components/ScreenShareModal';
import {
  OutgoingCallInfo,
  VoiceStageParticipant,
} from './components/VoiceRoomStage';
import {
  decodeBioWithAvatar,
  DEFAULT_CLIENT_PREFS,
  DEFAULT_NOTIFICATION_SETTINGS,
  encodeBioWithAvatar,
  encodeGuildMeta,
  EncryptedClientPrefs,
  getAndroidBridge,
  NotificationSettings,
  parseEncryptedClientPrefs,
  playNotificationChime,
  playVoiceSound,
  purgeLegacyUnscopedLocalStorage,
  showOsNotification,
} from './utils/profileMeta';
import {
  decodeRichMessage,
  encodeRichMessage,
  previewFromRichBody,
} from './utils/richMessage';

function formatNowTime(): string {
  const now = new Date();
  return `${String(now.getHours()).padStart(2, '0')}:${String(now.getMinutes()).padStart(2, '0')}`;
}

function readFileAsDataUrl(file: File): Promise<string> {
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => {
      if (typeof reader.result === 'string') resolve(reader.result);
      else reject(new Error('Failed to read file'));
    };
    reader.onerror = () => reject(reader.error ?? new Error('File read error'));
    reader.readAsDataURL(file);
  });
}

function dataUrlToBase64(dataUrl: string): string {
  const idx = dataUrl.indexOf(',');
  return idx >= 0 ? dataUrl.slice(idx + 1) : dataUrl;
}

function triggerBrowserDownload(filename: string, url: string, revokeAfter = false): void {
  const a = document.createElement('a');
  a.href = url;
  a.download = filename;
  document.body.appendChild(a);
  a.click();
  a.remove();
  if (revokeAfter) {
    window.setTimeout(() => URL.revokeObjectURL(url), 1000);
  }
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

function customRoleIdForMember(memberId: string): number {
  let acc = 0;
  for (let i = 0; i < memberId.length; i += 1) {
    acc = (acc * 33 + memberId.charCodeAt(i)) >>> 0;
  }
  return CUSTOM_MEMBER_ROLE_ID_MIN + (acc % 1_900_000);
}

function isPrivateNodeMode(relayMode: string, storageMode: string): boolean {
  const rm = (relayMode || '').trim().toLowerCase();
  const sm = (storageMode || '').trim().toLowerCase();
  return (
    rm === 'private' ||
    rm === 'invite_only' ||
    sm === 'private' ||
    sm === 'invite_only'
  );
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
  const [profilesLoaded, setProfilesLoaded] = useState<boolean>(() => demoMode);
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

  const [mode, setMode] = useState<ActiveChatMode>('dm');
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
  const [mediaSettings, setMediaSettings] = useState<MediaDeviceSettings>(() => ({
    ...DEFAULT_MEDIA_DEVICE_SETTINGS,
  }));
  const mediaSettingsRef = useRef<MediaDeviceSettings>(mediaSettings);
  useEffect(() => {
    mediaSettingsRef.current = mediaSettings;
    voiceRtcRef.current?.setMediaSettings(mediaSettings);
  }, [mediaSettings]);

  const [watchedStreamPeerIds, setWatchedStreamPeerIds] = useState<string[]>([]);
  const [recentCallBanner, setRecentCallBanner] = useState<RecentCallBannerInfo | null>(null);
  const recentCallTimerRef = useRef<number | null>(null);
  const [biometricStatus, setBiometricStatus] = useState<{
    supported: boolean;
    enrolled: boolean;
    label: string;
  }>({ supported: false, enrolled: false, label: 'Touch ID' });

  const [streamConfig, setStreamConfig] = useState<ScreenStreamConfig>(() =>
    defaultScreenStreamConfig(),
  );
  const [activeScreenStream, setActiveScreenStream] = useState<ActiveScreenStream | null>(null);
  const activeScreenStreamRef = useRef<ActiveScreenStream | null>(null);
  const [localCameraStream, setLocalCameraStream] = useState<MediaStream | null>(null);
  const localCameraStreamRef = useRef<MediaStream | null>(null);
  const [micAvailable, setMicAvailable] = useState(true);
  const [micError, setMicError] = useState<string | null>(null);
  const [showScreenShareModal, setShowScreenShareModal] = useState(false);
  const [isStartingStream, setIsStartingStream] = useState(false);
  const [streamError, setStreamError] = useState<string | null>(null);
  const screenSharing = Boolean(activeScreenStream);

  const [secretUnlocked, setSecretUnlocked] = useState(false);
  const [antiSpyBlur, setAntiSpyBlur] = useState(true);
  const [advancedMode, setAdvancedMode] = useState<boolean>(false);
  const [privacyModesEnabled, setPrivacyModesEnabled] = useState<boolean>(false);
  const [showMembers, setShowMembers] = useState<boolean>(() =>
    typeof window === 'undefined' ? true : window.innerWidth > 860,
  );
  const [vaultMode, setVaultMode] = useState<VaultSyncMode>('auto');

  const [showAddServer, setShowAddServer] = useState(false);
  const [newChatPeerId, setNewChatPeerId] = useState<string | null | undefined>(undefined);
  const [showCreateGroup, setShowCreateGroup] = useState(false);
  const [createGroupInitialMemberIds, setCreateGroupInitialMemberIds] = useState<
    string[] | undefined
  >(undefined);
  const [showSearchModal, setShowSearchModal] = useState(false);
  const [forwardMessage, setForwardMessage] = useState<ChatMessage | null>(null);
  const [profileOverlaySection, setProfileOverlaySection] = useState<ProfileSection | null>(null);
  const [showNodesModal, setShowNodesModal] = useState(false);
  const [notificationSettings, setNotificationSettings] = useState<NotificationSettings>(() => ({
    ...DEFAULT_NOTIFICATION_SETTINGS,
    mutedScopes: [],
  }));
  const notificationSettingsRef = useRef(notificationSettings);
  useEffect(() => {
    notificationSettingsRef.current = notificationSettings;
  }, [notificationSettings]);

  // Live RAM-only voice rooms, WebRTC peer mesh, outgoing ringing & incoming call invites
  const [voiceStatesByRoom, setVoiceStatesByRoom] = useState<Record<string, VoiceStateWire[]>>({});
  const [localVoiceSpeaking, setLocalVoiceSpeaking] = useState(false);
  const [remoteVoiceMedia, setRemoteVoiceMedia] = useState<Record<string, RemotePeerMedia>>({});
  const remoteVoiceMediaRef = useRef<Record<string, RemotePeerMedia>>({});
  useEffect(() => {
    remoteVoiceMediaRef.current = remoteVoiceMedia;
  }, [remoteVoiceMedia]);
  const [incomingCallInvite, setIncomingCallInvite] = useState<IncomingCallInvite | null>(null);
  const [outgoingCall, setOutgoingCall] = useState<OutgoingCallInfo | null>(null);
  const outgoingCallRef = useRef<OutgoingCallInfo | null>(null);
  useEffect(() => {
    outgoingCallRef.current = outgoingCall;
  }, [outgoingCall]);
  const [voiceViewMode, setVoiceViewMode] = useState<'room' | 'chat'>('chat');
  const [mobilePane, setMobilePane] = useState<'nav' | 'chat'>('nav');
  const [confirmDeleteChat, setConfirmDeleteChat] = useState<DirectChat | null>(null);
  const [settingsChannelTarget, setSettingsChannelTarget] = useState<GuildChannel | null>(null);
  const activeDmCallMetaRef = useRef<{
    dmId: string;
    peerRuneId: string;
    privacyLevel: PrivacyLevel;
    callerName: string;
    connectedAtMs: number | null;
    logged: boolean;
  } | null>(null);
  const voiceRtcRef = useRef<VoiceRtcManager | null>(null);
  const nodeIceServersRef = useRef<RTCIceServer[]>([]);
  const nodeIceExpiresAtRef = useRef<number>(0);
  const nodeIceRoomKeyRef = useRef<string | null>(null);
  const joinVoiceRoomKeyRef = useRef<
    (roomKey: string, initialPeerIds?: string[], callId?: string) => Promise<void>
  >(async () => {});
  const leaveActiveVoiceRoomRef = useRef<
    (opts?: { silent?: boolean; noBanner?: boolean; endForAll?: boolean }) => void
  >(() => {});
  const voiceLifecycleEpochRef = useRef(0);
  const activeCallIdRef = useRef<string | null>(null);
  const dismissedCallIdsRef = useRef<Set<string>>(new Set());
  const dismissedRoomUntilRef = useRef<Map<string, number>>(new Map());
  const soloDmAutoCloseTimerRef = useRef<number | null>(null);
  const recentCallPeerIdsRef = useRef<string[]>([]);
  const recentCallBannerRef = useRef<RecentCallBannerInfo | null>(null);
  useEffect(() => {
    recentCallBannerRef.current = recentCallBanner;
  }, [recentCallBanner]);
  const voiceStatesByRoomRef = useRef<Record<string, VoiceStateWire[]>>({});
  useEffect(() => {
    voiceStatesByRoomRef.current = voiceStatesByRoom;
  }, [voiceStatesByRoom]);
  const joinedVoiceChannelIdRef = useRef<string | null>(joinedVoiceChannelId);
  useEffect(() => {
    joinedVoiceChannelIdRef.current = joinedVoiceChannelId;
  }, [joinedVoiceChannelId]);

  // Friend Profile Viewer, Guild Member "Write Message" Chooser, & DM "Add to Group" Chooser
  const [inspectedFriend, setInspectedFriend] = useState<Contact | null>(null);
  const [messageTargetMember, setMessageTargetMember] = useState<GuildMember | null>(null);
  const [addFriendToGroupTarget, setAddFriendToGroupTarget] = useState<Contact | null>(null);
  const resolvedMediaCacheRef = useRef<Map<string, string>>(new Map());

  const [updateSettings, setUpdateSettings] = useState<UpdateSettingsState>(
    DEFAULT_UPDATE_SETTINGS,
  );
  const [updateStatus, setUpdateStatus] = useState<UpdateStatusState | null>(null);
  const [updateProgress, setUpdateProgress] = useState<UpdateProgressState | null>(null);
  const [updateBusy, setUpdateBusy] = useState<'idle' | 'checking' | 'downloading' | 'applying'>(
    'idle',
  );
  const autoCheckedUpdatesRef = useRef(false);
  const markedReadMsgIdsRef = useRef<Set<string>>(new Set());
  const pendingSendPayloadsRef = useRef<
    Map<
      string,
      {
        scopeKey: string;
        bodyText: string;
        payloadBody: string;
        mode: ActiveChatMode;
        privacyLevel: PrivacyLevel;
        guildId?: string;
        channelId?: string;
        dmId?: string;
        peerRuneId?: string;
        groupId?: string;
        voiceNote?: VoiceNote;
        attachment?: MessageAttachment;
        ttlSecs?: number | null;
      }
    >
  >(new Map());
  const [showGuildManage, setShowGuildManage] = useState(false);

  // Rune Plugin System v1 & Multi-Host Opt-In Audio Stream Sharing
  const [plugins, setPlugins] = useState<PluginStatusWire[]>([]);
  const [pluginBusyId, setPluginBusyId] = useState<string | null>(null);
  const [hideIpViaRelay, setHideIpViaRelay] = useState<boolean>(true);
  const [invisibleStatus, setInvisibleStatus] = useState<boolean>(false);
  const [openMusicDrawerSignal, setOpenMusicDrawerSignal] = useState<number>(0);
  const [isVoiceFullscreen, setIsVoiceFullscreen] = useState<boolean>(false);
  const lastAutoPublishedSigRef = useRef<string>('');
  const prefetchedScopesRef = useRef<Set<string>>(new Set());

  const handleToggleVoiceFullscreen = useCallback(() => {
    const doc = document as Document & {
      webkitFullscreenElement?: Element | null;
      webkitExitFullscreen?: () => Promise<void> | void;
    };
    const root = document.documentElement as HTMLElement & {
      webkitRequestFullscreen?: () => Promise<void> | void;
    };
    const nativeEl = doc.fullscreenElement || doc.webkitFullscreenElement;
    if (isVoiceFullscreen || nativeEl) {
      setIsVoiceFullscreen(false);
      if (nativeEl) {
        if (typeof doc.exitFullscreen === 'function') {
          void doc.exitFullscreen().catch(() => {});
        } else if (typeof doc.webkitExitFullscreen === 'function') {
          try {
            doc.webkitExitFullscreen();
          } catch {
            // Ignore.
          }
        }
      }
      return;
    }
    setVoiceViewMode('room');
    setMobilePane('chat');
    setIsVoiceFullscreen(true);
    try {
      if (typeof root.requestFullscreen === 'function') {
        void root.requestFullscreen().catch(() => {});
      } else if (typeof root.webkitRequestFullscreen === 'function') {
        root.webkitRequestFullscreen();
      }
    } catch {
      // CSS `.stage-fullscreen` fallback remains active even if native fullscreen is unavailable.
    }
  }, [isVoiceFullscreen]);

  useEffect(() => {
    const onFsChange = () => {
      const doc = document as Document & { webkitFullscreenElement?: Element | null };
      if (!doc.fullscreenElement && !doc.webkitFullscreenElement) {
        setIsVoiceFullscreen(false);
      }
    };
    document.addEventListener('fullscreenchange', onFsChange);
    document.addEventListener('webkitfullscreenchange', onFsChange as EventListener);
    return () => {
      document.removeEventListener('fullscreenchange', onFsChange);
      document.removeEventListener('webkitfullscreenchange', onFsChange as EventListener);
    };
  }, []);

  const [localMusicState, setLocalMusicState] = useState<MusicRoomState | null>(null);
  const localMusicStateRef = useRef<MusicRoomState | null>(null);
  useEffect(() => {
    localMusicStateRef.current = localMusicState;
  }, [localMusicState]);

  const [remoteMusicSessions, setRemoteMusicSessions] = useState<Record<string, MusicRoomState>>(
    {},
  );
  const remoteMusicSessionsRef = useRef<Record<string, MusicRoomState>>({});
  useEffect(() => {
    remoteMusicSessionsRef.current = remoteMusicSessions;
  }, [remoteMusicSessions]);

  const [listenedMusicHostId, setListenedMusicHostId] = useState<string | null>(null);
  const listenedMusicHostIdRef = useRef<string | null>(null);
  useEffect(() => {
    listenedMusicHostIdRef.current = listenedMusicHostId;
  }, [listenedMusicHostId]);

  const [musicVolume, setMusicVolume] = useState<number>(80);
  const musicVolumeRef = useRef<number>(80);
  useEffect(() => {
    musicVolumeRef.current = musicVolume;
  }, [musicVolume]);
  const [musicMuted, setMusicMuted] = useState<boolean>(false);
  const [musicSyncHostVolume, setMusicSyncHostVolume] = useState<boolean>(true);
  const musicSyncHostVolumeRef = useRef<boolean>(true);
  useEffect(() => {
    musicSyncHostVolumeRef.current = musicSyncHostVolume;
  }, [musicSyncHostVolume]);
  const hostMusicVolBroadcastTimerRef = useRef<number | null>(null);
  const lastHostVolSentAtRef = useRef<number>(0);
  const hostTrackSwitchEpochRef = useRef<number>(0);
  const musicPreloadTimerRef = useRef<number | null>(null);
  const [musicAllowEveryonePref, setMusicAllowEveryonePref] = useState<boolean>(false);
  const musicAllowEveryonePrefRef = useRef<boolean>(false);
  useEffect(() => {
    musicAllowEveryonePrefRef.current = musicAllowEveryonePref;
  }, [musicAllowEveryonePref]);
  const [musicError, setMusicError] = useState<string | null>(null);
  const musicPlayerRef = useRef<RuneMusicPlayer | null>(null);
  const hostTrackUrlsRef = useRef<Map<string, { playUrl: string; isObjectUrl: boolean }>>(new Map());
  const musicSeqRef = useRef<number>(0);
  const lastHostPosSyncRef = useRef<number>(0);
  const stopMusicSessionRef = useRef<() => void>(() => {});
  const onMusicStateHandlerRef = useRef<
    (senderId: string, state: MusicRoomState | null) => void
  >(() => {});
  const onMusicVolumeHandlerRef = useRef<(senderId: string, volume: number) => void>(() => {});
  const onMusicCommandHandlerRef = useRef<
    (senderId: string, cmd: MusicControlCommand) => void
  >(() => {});
  const [createChannelKind, setCreateChannelKind] = useState<ChannelKind | null>(null);
  const [inspectedMember, setInspectedMember] = useState<GuildMember | null>(null);

  const [pendingLargeFile, setPendingLargeFile] = useState<{
    filename: string;
    sizeBytes: number;
    sizeLabel: string;
    sizeMb: number;
    mimeType: string;
    file?: File;
    caption?: string;
    privacyLevel: PrivacyLevel;
  } | null>(null);

  const [toast, setToast] = useState<string | null>(null);
  const [promptModal, setPromptModal] = useState<{
    title: string;
    description?: string;
    placeholder?: string;
    inputType?: 'text' | 'password';
    confirmLabel?: string;
    allowEmpty?: boolean;
    onSubmit: (value: string) => void | Promise<void>;
  } | null>(null);
  const [promptInputValue, setPromptInputValue] = useState('');

  const openPromptModal = useCallback(
    (opts: {
      title: string;
      description?: string;
      placeholder?: string;
      defaultValue?: string;
      inputType?: 'text' | 'password';
      confirmLabel?: string;
      allowEmpty?: boolean;
      onSubmit: (value: string) => void | Promise<void>;
    }) => {
      setPromptInputValue(opts.defaultValue ?? '');
      setPromptModal({
        title: opts.title,
        description: opts.description,
        placeholder: opts.placeholder,
        inputType: opts.inputType ?? 'text',
        confirmLabel: opts.confirmLabel,
        allowEmpty: opts.allowEmpty ?? false,
        onSubmit: opts.onSubmit,
      });
    },
    [],
  );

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
      activeGuild.channels.find((c) => c.id === chId) ??
      activeGuild.channels.find((c) => c.kind === 'text' || c.kind === 'forum') ??
      activeGuild.channels[0] ??
      null
    );
  }, [activeGuild, activeChannelByGuild]);

  const activeDm = useMemo(() => {
    const raw = activeDmId ? (dmChats.find((c) => c.id === activeDmId) ?? null) : null;
    if (!raw) return null;
    const contact = contacts.find(
      (c) => c.id === raw.peerId || Boolean(raw.peerRuneId && c.runeId === raw.peerRuneId),
    );
    if (!contact) return raw;
    return {
      ...raw,
      peerName: contact.petname || contact.displayName,
      peerAvatarUrl: contact.avatarUrl ?? raw.peerAvatarUrl,
      peerStatus: contact.status,
      peerPrivacyModesEnabled: Boolean(contact.privacyModesEnabled),
    };
  }, [dmChats, activeDmId, contacts]);

  const activeGroup = useMemo(
    () => (activeGroupId ? groups.find((g) => g.id === activeGroupId) : null) ?? null,
    [groups, activeGroupId],
  );

  // Selective per-peer privacy: when our privacy modes are ON, multi-tier UI & controls
  // activate in a DM ONLY if the peer also has privacy modes enabled on their profile card.
  const effectiveChatPrivacyModesEnabled =
    mode === 'dm'
      ? Boolean(privacyModesEnabled && activeDm?.peerPrivacyModesEnabled)
      : privacyModesEnabled;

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
  const onlinePeersRef = useRef<Set<string>>(new Set());
  const communityNodeEnsuredRef = useRef(false);
  const hydratedProfileIdRef = useRef<string | null>(null);
  const clientPrefsRef = useRef<EncryptedClientPrefs>({
    ...DEFAULT_CLIENT_PREFS,
    notificationSettings: { ...DEFAULT_NOTIFICATION_SETTINGS, mutedScopes: [] },
    streamConfig: defaultScreenStreamConfig(),
  });
  const pendingDmCreateRef = useRef<Map<string, Promise<string | null>>>(new Map());
  const pendingDmMetaRef = useRef<Map<string, { peerRuneId: string; chatType: PrivacyLevel }>>(
    new Map(),
  );
  const hydrateSeqRef = useRef(0);
  const recentlyDeletedDmIdsRef = useRef<Map<string, number>>(new Map());
  const recentlyDeletedFriendIdsRef = useRef<Map<string, number>>(new Map());
  const recentWsMsgIdsRef = useRef<Map<string, number>>(new Map());

  const mergeHydratedMessages = useCallback(
    (prevList: ChatMessage[] | undefined, hydratedList: ChatMessage[]): ChatMessage[] => {
      if (!prevList || prevList.length === 0) return hydratedList;
      const now = Date.now();
      const hydratedIds = new Set(hydratedList.map((m) => m.id));
      const extras: ChatMessage[] = [];
      for (const m of prevList) {
        if (hydratedIds.has(m.id)) continue;
        if (m.deliveryState === 'sending' || m.deliveryState === 'failed') {
          const alreadyPersisted =
            m.deliveryState === 'sending' &&
            hydratedList.some(
              (h) =>
                h.senderId === 'me' &&
                h.body === m.body &&
                Boolean(h.attachment) === Boolean(m.attachment) &&
                Boolean(h.voiceNote) === Boolean(m.voiceNote),
            );
          if (!alreadyPersisted) extras.push(m);
          continue;
        }
        if (m.privacyLevel === 'super_secret') {
          extras.push(m);
          continue;
        }
        const wsTs = recentWsMsgIdsRef.current.get(m.id);
        if (wsTs && now - wsTs < 15_000) {
          extras.push(m);
        }
      }
      return extras.length > 0 ? [...hydratedList, ...extras] : hydratedList;
    },
    [],
  );

  const migratePendingDmScope = useCallback((tempId: string, realId: string) => {
    if (!tempId || !realId || tempId === realId) return;
    for (const meta of pendingSendPayloadsRef.current.values()) {
      if (meta.scopeKey === tempId) meta.scopeKey = realId;
      if (meta.dmId === tempId) meta.dmId = realId;
    }
    setMessagesByScope((prev) => {
      const tempMsgs = prev[tempId];
      if (!tempMsgs || tempMsgs.length === 0) return prev;
      const existingReal = prev[realId] ?? [];
      const seen = new Set(existingReal.map((m) => m.id));
      const moved = tempMsgs
        .filter((m) => !seen.has(m.id))
        .map((m) => ({ ...m, scopeId: realId }));
      const next = { ...prev, [realId]: [...existingReal, ...moved] };
      delete next[tempId];
      return next;
    });
    setActiveDmId((prev) => (prev === tempId ? realId : prev));
  }, []);
  const COMMUNITY_PUBLIC_NODE_ID =
    '9934cdcfb62b07666e16eaa3d3d1c8f8d9772111520d93d870583f9f8cc80f41';
  const COMMUNITY_PUBLIC_NODE_URL = 'http://77.239.127.114:8445';

  // Auto-sync E2EE vault in background whenever contacts, guilds, groups, nodes, or profile change
  // so signing in with the seed phrase on another device always reflects up-to-date data.
  const vaultSyncSignature = `${contacts.length}:${guilds.length}:${groups.length}:${dmChats.length}:${nodes.length}:${currentUser.displayName}:${currentUser.bio.length}:${Boolean(currentUser.avatarUrl)}`;
  const lastAutoVaultSigRef = useRef<string>('');
  useEffect(() => {
    if (locked || !daemonClient.isConnected() || vaultMode === 'off') return;
    if (!lastAutoVaultSigRef.current) {
      lastAutoVaultSigRef.current = vaultSyncSignature;
      return;
    }
    if (lastAutoVaultSigRef.current === vaultSyncSignature) return;
    lastAutoVaultSigRef.current = vaultSyncSignature;
    const timer = window.setTimeout(() => {
      if (!daemonClient.isConnected()) return;
      void daemonClient
        .sendCommand({ type: 'sync_vault' }, { silent: true, timeoutMs: 8000 })
        .catch(() => {});
    }, 2200);
    return () => window.clearTimeout(timer);
  }, [locked, vaultMode, vaultSyncSignature]);

  // Immediately purge any legacy global plaintext localStorage keys so zero settings
  // can ever leak across accounts on the same device.
  useEffect(() => {
    purgeLegacyUnscopedLocalStorage();
  }, []);

  const persistClientPrefs = useCallback(async (patch: Partial<EncryptedClientPrefs>): Promise<void> => {
    const next: EncryptedClientPrefs = {
      ...clientPrefsRef.current,
      ...patch,
    };
    clientPrefsRef.current = next;
    if (daemonClient.isConnected()) {
      await daemonClient
        .sendCommand(
          { type: 'save_client_prefs', prefs_json: JSON.stringify(next) },
          { silent: true },
        )
        .catch(() => {});
    }
  }, []);

  /**
   * Atomically wipes ALL in-memory account state, decrypted messages, decrypted media blob URLs,
   * refs, voice state, modals, and per-account preferences on lock / delete / account switch.
   */
  const resetSessionState = useCallback(() => {
    const activeStream = activeScreenStreamRef.current;
    if (activeStream) {
      stopActiveScreenStream(activeStream);
      activeScreenStreamRef.current = null;
    }
    const activeCam = localCameraStreamRef.current;
    if (activeCam) {
      for (const tr of activeCam.getTracks()) tr.stop();
      localCameraStreamRef.current = null;
    }
    voiceRtcRef.current?.leaveRoom();
    voiceRtcRef.current?.setNodeIceServers([]);
    nodeIceServersRef.current = [];
    nodeIceExpiresAtRef.current = 0;
    nodeIceRoomKeyRef.current = null;
    for (const url of resolvedMediaCacheRef.current.values()) {
      URL.revokeObjectURL(url);
    }
    resolvedMediaCacheRef.current.clear();

    publishedKpNodesRef.current.clear();
    onlinePeersRef.current = new Set();
    communityNodeEnsuredRef.current = false;
    autoCheckedUpdatesRef.current = false;
    hydratedProfileIdRef.current = null;
    markedReadMsgIdsRef.current.clear();
    pendingDmCreateRef.current.clear();
    pendingDmMetaRef.current.clear();
    recentlyDeletedDmIdsRef.current.clear();
    recentlyDeletedFriendIdsRef.current.clear();
    recentWsMsgIdsRef.current.clear();
    hydrateSeqRef.current += 1;
    pendingDmMetaRef.current.clear();
    activeDmCallMetaRef.current = null;
    nodesRef.current = [];
    contactsRef.current = [];
    guildsRef.current = [];
    dmChatsRef.current = [];
    groupsRef.current = [];

    const freshPrefs: EncryptedClientPrefs = {
      ...DEFAULT_CLIENT_PREFS,
      notificationSettings: { ...DEFAULT_NOTIFICATION_SETTINGS, mutedScopes: [] },
      streamConfig: defaultScreenStreamConfig(),
    };
    clientPrefsRef.current = freshPrefs;

    setMessagesByScope({});
    setFreshMessageId(null);
    setGuilds([]);
    setContacts([]);
    setDmChats([]);
    setGroups([]);
    setNodes([]);
    setExploreGuilds([]);
    setMode('dm');
    setActiveGuildId(null);
    setActiveChannelByGuild({});
    setActiveDmId(null);
    setActiveGroupId(null);

    setActiveScreenStream(null);
    setLocalCameraStream(null);
    setMicAvailable(true);
    setMicError(null);
    setStreamError(null);
    setVoiceStatesByRoom({});
    setLocalVoiceSpeaking(false);
    setRemoteVoiceMedia({});
    setJoinedVoiceChannelId(null);
    setIncomingCallInvite(null);
    setOutgoingCall(null);
    setWatchedStreamPeerIds([]);
    stopMusicSessionRef.current();
    setHideIpViaRelay(true);
    setInvisibleStatus(false);
    if (recentCallTimerRef.current !== null) {
      window.clearTimeout(recentCallTimerRef.current);
      recentCallTimerRef.current = null;
    }
    setRecentCallBanner(null);
    setVoiceViewMode('chat');
    setMicMuted(false);
    setDeafened(false);
    setMicWasMutedBeforeDeafen(false);

    setSecretUnlocked(false);
    setAntiSpyBlur(freshPrefs.antiSpyBlurDefault);
    setAdvancedMode(freshPrefs.advancedMode);
    setPrivacyModesEnabled(freshPrefs.privacyModesEnabled);
    setNotificationSettings(freshPrefs.notificationSettings);
    setStreamConfig(freshPrefs.streamConfig);
    setAudioPreset(freshPrefs.audioPreset);
    setMediaSettings({ ...DEFAULT_MEDIA_DEVICE_SETTINGS });
    setShowMembers(
      typeof window !== 'undefined' && window.innerWidth <= 860 ? false : freshPrefs.showMembers,
    );
    setVaultMode('auto');
    setUpdateSettings(DEFAULT_UPDATE_SETTINGS);
    setUpdateStatus(null);
    setUpdateProgress(null);

    setProfileOverlaySection(null);
    setShowAddServer(false);
    setNewChatPeerId(undefined);
    setShowCreateGroup(false);
    setCreateGroupInitialMemberIds(undefined);
    setShowSearchModal(false);
    setForwardMessage(null);
    setShowNodesModal(false);
    setShowGuildManage(false);
    setCreateChannelKind(null);
    setInspectedMember(null);
    setInspectedFriend(null);
    setMessageTargetMember(null);
    setAddFriendToGroupTarget(null);
    setConfirmDeleteChat(null);
    setPromptModal(null);
    setSettingsChannelTarget(null);
    setPendingLargeFile(null);
    setShowScreenShareModal(false);
  }, []);

  useEffect(() => {
    currentUserRef.current = currentUser;
    contactsRef.current = contacts;
    guildsRef.current = guilds;
    nodesRef.current = nodes;
    dmChatsRef.current = dmChats;
    groupsRef.current = groups;
  }, [currentUser, contacts, guilds, nodes, dmChats, groups]);

  const applyOnlinePeers = useCallback(
    (onlineIds: string[]) => {
      const nextSet = new Set(onlineIds);
      onlinePeersRef.current = nextSet;
      const onLabel = locale === 'en' ? 'Online' : 'В сети';
      const offLabel = locale === 'en' ? 'Offline' : 'Не в сети';

      setContacts((prev) => {
        let changed = false;
        const mapped = prev.map((c) => {
          const isOn = Boolean((c.runeId && nextSet.has(c.runeId)) || nextSet.has(c.id));
          const nextStatus: Contact['status'] = isOn ? 'online' : 'offline';
          if (c.status === nextStatus && c.devices[0]?.activeNow === isOn) return c;
          changed = true;
          return {
            ...c,
            status: nextStatus,
            devices: c.devices.map((d, idx) =>
              idx === 0 ? { ...d, activeNow: isOn, lastSeen: isOn ? onLabel : offLabel } : d,
            ),
          };
        });
        return changed ? mapped : prev;
      });

      setDmChats((prev) => {
        let changed = false;
        const mapped = prev.map((chat) => {
          const isOn = Boolean(
            (chat.peerRuneId && nextSet.has(chat.peerRuneId)) || nextSet.has(chat.peerId),
          );
          const nextStatus: DirectChat['peerStatus'] = isOn ? 'online' : 'offline';
          if (chat.peerStatus === nextStatus) return chat;
          changed = true;
          return { ...chat, peerStatus: nextStatus };
        });
        return changed ? mapped : prev;
      });

      setGuilds((prev) => {
        let changed = false;
        const mapped = prev.map((g) => {
          let gChanged = false;
          const members = g.members.map((m) => {
            if (m.id === 'me') return m;
            const isOn = nextSet.has(m.id);
            const nextStatus: GuildMember['status'] = isOn ? 'online' : 'offline';
            if (m.status === nextStatus && m.devices[0]?.activeNow === isOn) return m;
            gChanged = true;
            return {
              ...m,
              status: nextStatus,
              devices: m.devices.map((d, idx) =>
                idx === 0 ? { ...d, activeNow: isOn, lastSeen: isOn ? onLabel : offLabel } : d,
              ),
            };
          });
          if (!gChanged) return g;
          changed = true;
          return { ...g, members };
        });
        return changed ? mapped : prev;
      });

      setGroups((prev) => {
        let changed = false;
        const mapped = prev.map((grp) => {
          let grpChanged = false;
          const members = grp.members.map((m) => {
            if (m.id === 'me') return m;
            const isOn = nextSet.has(m.id);
            const nextStatus: GroupChat['members'][number]['status'] = isOn
              ? 'online'
              : 'offline';
            if (m.status === nextStatus && m.devices[0]?.activeNow === isOn) return m;
            grpChanged = true;
            return {
              ...m,
              status: nextStatus,
              devices: m.devices.map((d, idx) =>
                idx === 0 ? { ...d, activeNow: isOn, lastSeen: isOn ? onLabel : offLabel } : d,
              ),
            };
          });
          if (!grpChanged) return grp;
          changed = true;
          return { ...grp, members };
        });
        return changed ? mapped : prev;
      });
    },
    [locale],
  );

  const queryPresenceNow = useCallback(() => {
    if (!daemonClient.isConnected()) return;
    const peerSet = new Set<string>();
    for (const c of contactsRef.current) {
      const rid = c.runeId || c.id;
      if (rid && isHex64(rid)) peerSet.add(rid);
    }
    for (const g of guildsRef.current) {
      for (const m of g.members) {
        if (m.id !== 'me' && isHex64(m.id)) peerSet.add(m.id);
      }
    }
    for (const grp of groupsRef.current) {
      for (const m of grp.members) {
        if (m.id !== 'me' && isHex64(m.id)) peerSet.add(m.id);
      }
    }
    const peers = Array.from(peerSet);
    if (peers.length === 0) return;
    void daemonClient
      .sendCommand({ type: 'query_peer_presence', peers }, { silent: true })
      .catch(() => {});
  }, []);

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
    const myHydrateSeq = ++hydrateSeqRef.current;
    const events = await daemonClient.sendCommand({ type: 'get_workspace_snapshot' });
    // Drop stale snapshots if a newer hydrate or profile reset occurred while this request was in flight!
    if (myHydrateSeq !== hydrateSeqRef.current) return;
    const snapEv = events.find((e) => e.type === 'workspace_snapshot');
    if (!snapEv || snapEv.type !== 'workspace_snapshot') return;

    // Clean up any stale embedded loopback (127.0.0.1) nodes left over from earlier versions.
    const staleLoopbacks = (snapEv.social_graph.known_nodes ?? []).filter((n) =>
      isLoopbackEndpoint(n),
    );
    for (const lb of staleLoopbacks) {
      void daemonClient
        .sendCommand({ type: 'remove_known_node', node_id: lb.node_id })
        .catch(() => {});
    }

    const hydrated = hydrateWorkspaceSnapshot(snapEv, locale);
    const liveOnline = onlinePeersRef.current;
    const onLabel = locale === 'en' ? 'Online' : 'В сети';
    const offLabel = locale === 'en' ? 'Offline' : 'Не в сети';
    setProfiles((prev) => {
      const exists = prev.some((p) => p.id === hydrated.profile.id);
      if (!exists) return [...prev, hydrated.profile];
      return prev.map((p) =>
        p.id === hydrated.profile.id
          ? { ...hydrated.profile, biometricEnabled: p.biometricEnabled }
          : p,
      );
    });
    setActiveProfileId(hydrated.profile.id);
    // Preserve live voicePeers & live online presence across config refreshes
    setGuilds((prevGuilds) => {
      const prevVoiceMap = new Map<string, string[]>();
      for (const pg of prevGuilds) {
        for (const ch of pg.channels) {
          if (ch.kind === 'voice' && ch.voicePeers) {
            prevVoiceMap.set(ch.id, ch.voicePeers);
          }
        }
      }
      return hydrated.guilds.map((g) => ({
        ...g,
        members: g.members.map((m) => {
          if (m.id === 'me') return m;
          const isOn = liveOnline.has(m.id);
          return {
            ...m,
            status: isOn ? ('online' as const) : ('offline' as const),
            devices: m.devices.map((d, idx) =>
              idx === 0 ? { ...d, activeNow: isOn, lastSeen: isOn ? onLabel : offLabel } : d,
            ),
          };
        }),
        channels: g.channels.map((ch) =>
          ch.kind === 'voice' && prevVoiceMap.has(ch.id)
            ? { ...ch, voicePeers: prevVoiceMap.get(ch.id) }
            : ch,
        ),
      }));
    });
    const nowMs = Date.now();
    for (const [id, until] of recentlyDeletedFriendIdsRef.current.entries()) {
      if (until <= nowMs) recentlyDeletedFriendIdsRef.current.delete(id);
    }
    for (const [id, until] of recentlyDeletedDmIdsRef.current.entries()) {
      if (until <= nowMs) recentlyDeletedDmIdsRef.current.delete(id);
    }
    const contactsWithPresence = hydrated.contacts
      .filter((c) => !recentlyDeletedFriendIdsRef.current.has(c.runeId || c.id))
      .map((c) => {
        const isOn = Boolean((c.runeId && liveOnline.has(c.runeId)) || liveOnline.has(c.id));
        return {
          ...c,
          status: isOn ? ('online' as const) : ('offline' as const),
          devices: c.devices.map((d, idx) =>
            idx === 0 ? { ...d, activeNow: isOn, lastSeen: isOn ? onLabel : offLabel } : d,
          ),
        };
      });
    setContacts(contactsWithPresence);
    setDmChats((prev) => {
      const nextHydrated = hydrated.dmChats
        .filter(
          (chat) =>
            !recentlyDeletedDmIdsRef.current.has(chat.id) &&
            !recentlyDeletedFriendIdsRef.current.has(chat.peerRuneId || chat.peerId),
        )
        .map((chat) => {
          const isOn = Boolean(
            (chat.peerRuneId && liveOnline.has(chat.peerRuneId)) || liveOnline.has(chat.peerId),
          );
          return { ...chat, peerStatus: isOn ? ('online' as const) : ('offline' as const) };
        });
      const pendingKeep = prev.filter(
        (c) => c.id.startsWith('pending-dm-') && pendingDmCreateRef.current.has(c.id),
      );
      return [...pendingKeep, ...nextHydrated];
    });
    setGroups(
      hydrated.groups.map((grp) => ({
        ...grp,
        members: grp.members.map((m) => {
          if (m.id === 'me') return m;
          const isOn = liveOnline.has(m.id);
          return {
            ...m,
            status: isOn ? ('online' as const) : ('offline' as const),
            devices: m.devices.map((d, idx) =>
              idx === 0 ? { ...d, activeNow: isOn, lastSeen: isOn ? onLabel : offLabel } : d,
            ),
          };
        }),
      })),
    );

    const isSameProfile = hydratedProfileIdRef.current === hydrated.profile.id;
    if (!isSameProfile) {
      // Load strictly this profile's DEK-encrypted client preferences (never inherited from another account).
      const loadedPrefs = parseEncryptedClientPrefs(hydrated.clientPrefsJson);
      clientPrefsRef.current = loadedPrefs;
      hydratedProfileIdRef.current = hydrated.profile.id;
      communityNodeEnsuredRef.current = false;
      autoCheckedUpdatesRef.current = false;
      setAdvancedMode(loadedPrefs.advancedMode);
      setPrivacyModesEnabled(loadedPrefs.privacyModesEnabled);
      setHideIpViaRelay(loadedPrefs.hideIpViaRelay);
      setInvisibleStatus(loadedPrefs.invisibleStatus);
      setAntiSpyBlur(loadedPrefs.antiSpyBlurDefault);
      setNotificationSettings(loadedPrefs.notificationSettings);
      setStreamConfig(loadedPrefs.streamConfig);
      setAudioPreset(loadedPrefs.audioPreset);
      setMediaSettings(loadedPrefs.mediaSettings);
      setShowMembers(
        typeof window !== 'undefined' && window.innerWidth <= 860
          ? false
          : loadedPrefs.showMembers,
      );
      if (loadedPrefs.privacyModesEnabled !== hydrated.selfCardPrivacyModesEnabled) {
        const publishNodes = hydrated.nodes
          .map((n) => n.nodeEndpoint)
          .filter((ep): ep is NodeEndpointWire => Boolean(ep && !isLoopbackEndpoint(ep)));
        void daemonClient
          .sendCommand(
            {
              type: 'update_profile',
              display_name: hydrated.profile.displayName,
              bio: encodeBioWithAvatar(
                hydrated.profile.bio,
                hydrated.profile.avatarUrl,
                loadedPrefs.privacyModesEnabled,
              ),
              publish_to_nodes: publishNodes,
            },
            { silent: true, timeoutMs: 6000 },
          )
          .catch(() => {});
      }
    }

    const prevById = isSameProfile
      ? new Map(nodesRef.current.map((n) => [n.id, n]))
      : new Map<string, NodeDescriptor>();
    const mergedNodes = hydrated.nodes.map((n) => {
      const old = prevById.get(n.id);
      if (!old) return n;
      return {
        ...n,
        reachable: old.reachable ?? n.reachable,
        lastError: old.lastError,
        pingMs: old.reachable === true ? old.pingMs : n.pingMs,
        maxBlobMb: old.reachable === true ? old.maxBlobMb : n.maxBlobMb,
        currentGuilds: old.currentGuilds ?? n.currentGuilds,
        maxGuilds: old.maxGuilds ?? n.maxGuilds,
        runeLink: old.runeLink ?? n.runeLink,
        mode: old.reachable === true ? old.mode : n.mode,
      };
    });
    nodesRef.current = mergedNodes;
    setNodes(mergedNodes);
    setVaultMode(hydrated.vaultMode);
    setSecretUnlocked(hydrated.secretUnlocked);

    // Ensure a healthy pool of 8 single-use MLS KeyPackages is published on every connected
    // external node so friends can invite us to groups & guilds even while we are offline
    for (const ep of snapEv.social_graph.known_nodes) {
      if (!isLoopbackEndpoint(ep) && !publishedKpNodesRef.current.has(ep.node_id)) {
        publishedKpNodesRef.current.add(ep.node_id);
        void (async () => {
          try {
            let okCount = 0;
            for (let i = 0; i < 8; i += 1) {
              const evs = await daemonClient.sendCommand(
                { type: 'publish_key_package', node: ep },
                { silent: true, timeoutMs: 6000 },
              );
              if (evs.some((e) => e.type === 'error')) break;
              okCount += 1;
            }
            if (okCount === 0) {
              publishedKpNodesRef.current.delete(ep.node_id);
            }
          } catch {
            publishedKpNodesRef.current.delete(ep.node_id);
          }
        })();
      }
    }

    // Silently probe connected nodes whose live mode/ping hasn't been verified yet
    for (const n of mergedNodes) {
      if (n.nodeEndpoint && n.reachable === undefined) {
        void daemonClient
          .sendCommand({ type: 'check_node_info', node: n.nodeEndpoint }, { silent: true })
          .catch(() => {});
      }
    }

    // Ensure the official public community node (77.239.127.114:8445) appears in the node list
    // unless the user explicitly removed it. Preserves any existing external primary node.
    if (!communityNodeEnsuredRef.current) {
      communityNodeEnsuredRef.current = true;
      const hasCommunity = mergedNodes.some(
        (n) =>
          n.id === COMMUNITY_PUBLIC_NODE_ID ||
          n.address.includes('77.239.127.114') ||
          n.name.includes('77.239.127.114'),
      );
      const dismissed = clientPrefsRef.current.dismissedCommunityNode;
      if (!hasCommunity && !dismissed) {
        const prevPrimaryExternalId = mergedNodes[0]?.id ?? null;
        void (async () => {
          try {
            const ep = {
              node_id: COMMUNITY_PUBLIC_NODE_ID,
              relay_url: null,
              api_url: COMMUNITY_PUBLIC_NODE_URL,
              direct_addrs: [],
            };
            await daemonClient.sendCommand({ type: 'add_known_node', node: ep }, { silent: true });
            if (prevPrimaryExternalId && prevPrimaryExternalId !== COMMUNITY_PUBLIC_NODE_ID) {
              await daemonClient.sendCommand(
                { type: 'set_primary_node', node_id: prevPrimaryExternalId },
                { silent: true },
              );
            }
            await daemonClient.sendCommand({ type: 'check_node_info', node: ep }, { silent: true });
            // Ensure automatic E2EE vault sync is active for seamless cross-device sign-in
            if (hydrated.vaultMode === 'off' && !clientPrefsRef.current.advancedMode) {
              await daemonClient
                .sendCommand(
                  {
                    type: 'update_vault_config',
                    config: {
                      mode: 'Auto',
                      manual_nodes: [],
                      auto_replica_count: 2,
                    },
                  },
                  { silent: true },
                )
                .catch(() => {});
            }
            await daemonClient.sendCommand({ type: 'sync_vault' }, { silent: true }).catch(() => {});
            await hydrateFromDaemon();
          } catch {
            // Non-fatal if offline.
          }
        })();
      } else {
        // Silently sync encrypted vault on unlock so friends/guilds/nodes stay aligned across devices
        void (async () => {
          try {
            if (hydrated.vaultMode === 'off' && !clientPrefsRef.current.advancedMode) {
              await daemonClient
                .sendCommand(
                  {
                    type: 'update_vault_config',
                    config: {
                      mode: 'Auto',
                      manual_nodes: [],
                      auto_replica_count: 2,
                    },
                  },
                  { silent: true },
                )
                .catch(() => {});
              setVaultMode('auto');
            }
            await daemonClient
              .sendCommand({ type: 'sync_vault' }, { silent: true, timeoutMs: 8000 })
              .catch(() => {});
          } catch {
            // Non-fatal if offline.
          }
        })();
      }
    }

    // Refresh real live peer presence right away (lock-free RAM-only query)
    window.setTimeout(() => queryPresenceNow(), 50);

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
      if (!prev) return null;
      if (pendingDmCreateRef.current.has(prev)) return prev;
      if (
        !recentlyDeletedDmIdsRef.current.has(prev) &&
        hydrated.dmChats.some((c) => c.id === prev)
      ) {
        return prev;
      }
      return null;
    });
    setActiveGroupId((prev) => {
      if (prev && hydrated.groups.some((g) => g.id === prev)) return prev;
      return hydrated.groups[0]?.id ?? null;
    });
  }, [locale, queryPresenceNow]);

  const refreshLocalProfiles = useCallback(async () => {
    if (!daemonClient.isConnected()) return;
    try {
      const evs = await daemonClient.sendCommand({ type: 'list_local_profiles' }, { silent: true });
      const listEv = evs.find((e) => e.type === 'local_profiles');
      let firstId: string | null = null;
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
        firstId = mapped[0]?.id ?? null;
        if (mapped.length > 0) {
          setActiveProfileId((prev) =>
            mapped.some((p) => p.id === prev) ? prev : mapped[0].id,
          );
        }
      }
      const bio = await daemonClient.getBiometricStatus(firstId);
      setBiometricStatus(bio);
    } finally {
      setProfilesLoaded(true);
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

  // Prevent native browser/WKWebView navigation when files are dropped anywhere outside ChatHall
  useEffect(() => {
    const preventFileNav = (e: DragEvent) => {
      if (e.dataTransfer?.types?.includes('Files')) {
        e.preventDefault();
      }
    };
    window.addEventListener('dragover', preventFileNav);
    window.addEventListener('drop', preventFileNav);
    return () => {
      window.removeEventListener('dragover', preventFileNav);
      window.removeEventListener('drop', preventFileNav);
    };
  }, []);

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
          setMessagesByScope((prev) => ({
            ...prev,
            [uiScopeKey]: mergeHydratedMessages(prev[uiScopeKey], mapped),
          }));
        }
      })
      .catch(() => {
        // Ignore transient read errors.
      });

    return () => {
      cancelled = true;
    };
  }, [
    locked,
    mode,
    activeGuild?.id,
    activeChannel?.id,
    activeDm?.id,
    activeDm?.peerRuneId,
    activeDm?.chatType,
    activeGroup?.id,
    secretUnlocked,
    daemonStatus,
  ]);

  // Eager lock-free chat history warm-up right after unlock so opening any recent chat renders in 0ms
  useEffect(() => {
    if (locked || !daemonClient.isConnected()) {
      prefetchedScopesRef.current.clear();
      return;
    }
    const targets: Array<{ wireScopeId: string; wireChannelId: string; uiScopeKey: string }> = [];
    for (const dm of dmChats.slice(0, 10)) {
      if (dm.chatType === 'super_secret' || !dm.peerRuneId || !isHex64(dm.peerRuneId)) continue;
      if (prefetchedScopesRef.current.has(dm.id)) continue;
      targets.push({
        wireScopeId: dmWireScopeId(dm.peerRuneId, isUuid(dm.id) ? dm.id : null),
        wireChannelId: DEFAULT_DM_CHANNEL_ID,
        uiScopeKey: dm.id,
      });
    }
    for (const grp of groups.slice(0, 6)) {
      if (!isHex64(grp.id) || prefetchedScopesRef.current.has(grp.id)) continue;
      targets.push({
        wireScopeId: groupWireScopeId(grp.id),
        wireChannelId: DEFAULT_DM_CHANNEL_ID,
        uiScopeKey: grp.id,
      });
    }
    if (activeGuild && isHex64(activeGuild.id)) {
      for (const ch of activeGuild.channels.slice(0, 8)) {
        if (!isUuid(ch.id) || prefetchedScopesRef.current.has(ch.id)) continue;
        targets.push({
          wireScopeId: guildWireScopeId(activeGuild.id),
          wireChannelId: ch.id,
          uiScopeKey: ch.id,
        });
      }
    }
    if (targets.length === 0) return;

    let cancelled = false;
    for (const tgt of targets) prefetchedScopesRef.current.add(tgt.uiScopeKey);
    void Promise.all(
      targets.map((tgt) =>
        daemonClient
          .sendCommand(
            {
              type: 'list_messages',
              scope_id: tgt.wireScopeId,
              channel_id: tgt.wireChannelId,
              include_secret: secretUnlocked,
              limit: 120,
              before_ts: null,
            },
            { silent: true, timeoutMs: 4000 },
          )
          .then((evs) => {
            if (cancelled) return null;
            const hist = evs.find((e) => e.type === 'message_history');
            if (hist && hist.type === 'message_history') {
              return {
                scopeKey: tgt.uiScopeKey,
                mapped: hydrateMessages(
                  hist.messages,
                  tgt.uiScopeKey,
                  currentUserRef.current.runeId,
                  currentUserRef.current.displayName,
                  contactsRef.current,
                  guildsRef.current,
                ),
              };
            }
            return null;
          })
          .catch(() => {
            prefetchedScopesRef.current.delete(tgt.uiScopeKey);
            return null;
          }),
      ),
    ).then((results) => {
      if (cancelled) return;
      const valid = results.filter((r): r is { scopeKey: string; mapped: ChatMessage[] } => r !== null);
      if (valid.length === 0) return;
      // Single batched state update preserving in-flight optimistic & recent WS messages!
      setMessagesByScope((prev) => {
        const next = { ...prev };
        for (const item of valid) {
          next[item.scopeKey] = mergeHydratedMessages(prev[item.scopeKey], item.mapped);
        }
        return next;
      });
    });
    return () => {
      cancelled = true;
    };
  }, [locked, daemonStatus, dmChats.length, groups.length, activeGuild?.id, secretUnlocked]);

  // Automatic debounced publishing of profile edits (name / bio / avatar / privacy flag) to all nodes
  useEffect(() => {
    if (locked || !daemonClient.isConnected() || !isHex64(currentUser.runeId)) return;
    const encodedBio = encodeBioWithAvatar(
      currentUser.bio,
      currentUser.avatarUrl,
      privacyModesEnabled,
    );
    const sig = `${currentUser.runeId}|${currentUser.displayName}|${encodedBio}`;
    if (!lastAutoPublishedSigRef.current) {
      lastAutoPublishedSigRef.current = sig;
      return;
    }
    if (lastAutoPublishedSigRef.current === sig) return;
    const timer = window.setTimeout(() => {
      lastAutoPublishedSigRef.current = sig;
      const publishNodes = nodesRef.current
        .map((n) => n.nodeEndpoint)
        .filter((ep): ep is NodeEndpointWire => Boolean(ep));
      void daemonClient
        .sendCommand(
          {
            type: 'update_profile',
            display_name: currentUserRef.current.displayName,
            bio: encodeBioWithAvatar(
              currentUserRef.current.bio,
              currentUserRef.current.avatarUrl,
              privacyModesEnabled,
            ),
            publish_to_nodes: publishNodes,
          },
          { silent: true, timeoutMs: 6000 },
        )
        .catch(() => {});
    }, 1100);
    return () => window.clearTimeout(timer);
  }, [
    locked,
    daemonStatus,
    currentUser.runeId,
    currentUser.displayName,
    currentUser.bio,
    currentUser.avatarUrl,
    privacyModesEnabled,
  ]);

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
          void daemonClient
            .sendCommand({ type: 'check_for_updates' }, { silent: true })
            .catch(() => {});
        }
      })
      .catch(() => {});
  }, [locked, daemonStatus]);

  const toWireVoiceRoomId = useCallback((joinedKey: string): string => {
    if (joinedKey.startsWith('voice:')) return joinedKey;
    if (joinedKey.startsWith('dm-call:')) {
      const dmId = joinedKey.slice('dm-call:'.length);
      if (isUuid(dmId)) return `voice:dm:${dmId}`;
      const dm = dmChatsRef.current.find((c) => c.id === dmId);
      const myId = currentUserRef.current.runeId;
      const peerId = dm?.peerRuneId ?? dm?.peerId ?? dmId;
      const pair = [myId, peerId].sort().join(':');
      return `voice:dm:${pair}`;
    }
    if (joinedKey.startsWith('group-call:')) {
      const gid = joinedKey.slice('group-call:'.length);
      return `voice:group:${gid}`;
    }
    for (const g of guildsRef.current) {
      if (g.channels.some((c) => c.id === joinedKey)) {
        return `voice:guild:${g.id}:${joinedKey}`;
      }
    }
    return `voice:${joinedKey}`;
  }, []);

  const emitDmCallLog = useCallback(
    (
      dmId: string,
      peerRuneId: string,
      privacyLevel: PrivacyLevel,
      callEvent: CallLogEvent,
    ) => {
      const privacyRank = (lvl: PrivacyLevel): number =>
        lvl === 'common' ? 0 : lvl === 'shadow' ? 1 : lvl === 'secret' ? 2 : 3;
      const peerContact = contactsRef.current.find(
        (c) => c.runeId === peerRuneId || c.id === peerRuneId,
      );
      const effectiveLevel: PrivacyLevel =
        privacyModesEnabled && peerContact?.privacyModesEnabled
          ? privacyLevel
          : privacyRank(privacyLevel) > 0
            ? privacyLevel
            : 'common';
      const payloadBody = encodeRichMessage({ text: '', callEvent });
      const now = formatNowTime();
      const preview = previewFromRichBody(payloadBody, t('voiceMessageLabel'));

      setDmChats((prev) =>
        prev.map((c) =>
          c.id === dmId ? { ...c, lastMessagePreview: preview, lastActivity: now } : c,
        ),
      );

      if (daemonClient.isConnected() && isHex64(peerRuneId)) {
        void daemonClient
          .sendCommand(
            {
              type: 'send_direct_message',
              peer: peerRuneId,
              chat_id: isUuid(dmId) ? dmId : null,
              privacy_level: toWirePrivacy(effectiveLevel),
              body: payloadBody,
              reply_to: null,
              large_file_strategy: null,
              voice_meta: null,
              link_preview: null,
              ttl_secs: null,
            },
            { silent: true },
          )
          .catch(() => {});
        return;
      }

      const newMsg: ChatMessage = {
        id: `call-${Date.now()}-${Math.random().toString(16).slice(2, 6)}`,
        scopeId: dmId,
        senderId: 'me',
        senderName: currentUserRef.current.displayName,
        body: '',
        createdAt: now,
        privacyLevel: effectiveLevel,
        callEvent,
      };
      setMessagesByScope((prev) => ({
        ...prev,
        [dmId]: [...(prev[dmId] ?? []), newMsg],
      }));
    },
    [privacyModesEnabled, t],
  );

  // Initialize singleton WebRTC mesh manager for audio & live screen sharing
  useEffect(() => {
    const rtc = new VoiceRtcManager({
      sendSignal: (roomId, targetPeerId, signalJson) => {
        if (!daemonClient.isConnected() || !isHex64(targetPeerId)) return;
        void daemonClient
          .sendCommand(
            {
              type: 'send_call_signal',
              room_id: roomId,
              target: targetPeerId,
              signal_json: signalJson,
              node: null,
            },
            { silent: true },
          )
          .catch(() => {});
      },
      onUpdate: ({ localSpeaking, micAvailable: hasMic, micError: nextMicErr, remotePeers }) => {
        setLocalVoiceSpeaking(localSpeaking);
        setMicAvailable(hasMic);
        setMicError(nextMicErr);
        setRemoteVoiceMedia(remotePeers);
      },
      onCallInvite: (invite) => {
        // Automatically merge caller's reachable external signaling nodes so both peers sync seamlessly!
        if (invite.senderNodes && invite.senderNodes.length > 0 && daemonClient.isConnected()) {
          for (const hint of invite.senderNodes) {
            if (
              hint.node_id &&
              hint.api_url &&
              !isLoopbackEndpoint({
                node_id: hint.node_id,
                api_url: hint.api_url,
                relay_url: hint.relay_url ?? null,
                direct_addrs: hint.direct_addrs ?? [],
              }) &&
              !nodesRef.current.some((n) => n.id === hint.node_id)
            ) {
              void daemonClient
                .sendCommand(
                  {
                    type: 'add_known_node',
                    node: {
                      node_id: hint.node_id,
                      api_url: hint.api_url,
                      relay_url: hint.relay_url ?? null,
                      direct_addrs: hint.direct_addrs ?? [],
                    },
                  },
                  { silent: true },
                )
                .catch(() => {});
            }
          }
        }
        // Ignore duplicate/stale invites for already-dismissed calls, recently cancelled rooms, or active room
        if (invite.callId && dismissedCallIdsRef.current.has(invite.callId)) return;
        const roomBlockedUntil = dismissedRoomUntilRef.current.get(invite.roomId) ?? 0;
        if (Date.now() < roomBlockedUntil && (!invite.callId || dismissedCallIdsRef.current.has(invite.callId))) {
          return;
        }
        if (Date.now() < roomBlockedUntil && !invite.callId) return;
        const activeJoined = joinedVoiceChannelIdRef.current;
        if (activeJoined && toWireVoiceRoomId(activeJoined) === invite.roomId) return;
        setIncomingCallInvite((curr) =>
          curr &&
          curr.roomId === invite.roomId &&
          curr.senderId === invite.senderId &&
          curr.callId === invite.callId
            ? curr
            : invite,
        );
        const cfg = notificationSettingsRef.current;
        if (cfg.enabled && cfg.incomingCalls) {
          if (cfg.desktopNotifications) {
            showOsNotification(
              'Rune',
              `${invite.senderName} → ${invite.roomLabel}`,
            );
          }
        }
      },
      onCallAccept: (sig) => {
        if (sig.senderNodes && sig.senderNodes.length > 0 && daemonClient.isConnected()) {
          for (const hint of sig.senderNodes) {
            if (
              hint.node_id &&
              hint.api_url &&
              !isLoopbackEndpoint({
                node_id: hint.node_id,
                api_url: hint.api_url,
                relay_url: hint.relay_url ?? null,
                direct_addrs: hint.direct_addrs ?? [],
              }) &&
              !nodesRef.current.some((n) => n.id === hint.node_id)
            ) {
              void daemonClient
                .sendCommand(
                  {
                    type: 'add_known_node',
                    node: {
                      node_id: hint.node_id,
                      api_url: hint.api_url,
                      relay_url: hint.relay_url ?? null,
                      direct_addrs: hint.direct_addrs ?? [],
                    },
                  },
                  { silent: true },
                )
                .catch(() => {});
            }
          }
        }
        const pending = outgoingCallRef.current;
        if (!pending || pending.wireRoomId !== sig.roomId) return;
        if (sig.callId && pending.callId !== sig.callId) return;
        if (activeDmCallMetaRef.current && !activeDmCallMetaRef.current.connectedAtMs) {
          activeDmCallMetaRef.current.connectedAtMs = Date.now();
        }
        outgoingCallRef.current = null;
        setOutgoingCall(null);
        setVoiceViewMode('room');
        setMobilePane('chat');
        void joinVoiceRoomKeyRef.current(pending.roomKey, [sig.senderId], pending.callId);
        notify(
          locale === 'en'
            ? `${sig.senderName} joined the call`
            : `${sig.senderName} принял(а) звонок`,
        );
      },
      onCallDecline: (sig) => {
        if (sig.callId) dismissedCallIdsRef.current.add(sig.callId);
        dismissedRoomUntilRef.current.set(sig.roomId, Date.now() + 10_000);
        const pending = outgoingCallRef.current;
        if (!pending || pending.wireRoomId !== sig.roomId) return;
        if (sig.callId && pending.callId !== sig.callId) return;
        if (!pending.isGroup) {
          const meta = activeDmCallMetaRef.current;
          if (meta && !meta.logged) {
            meta.logged = true;
            emitDmCallLog(meta.dmId, meta.peerRuneId, meta.privacyLevel, {
              kind: 'declined',
              callerName: meta.callerName,
            });
          }
          activeDmCallMetaRef.current = null;
          outgoingCallRef.current = null;
          setOutgoingCall(null);
          setVoiceViewMode('chat');
          notify(
            locale === 'en'
              ? `${sig.senderName} declined the call`
              : `${sig.senderName} отклонил(а) звонок`,
          );
        }
      },
      onCallCancel: (sig) => {
        if (sig.callId) dismissedCallIdsRef.current.add(sig.callId);
        dismissedRoomUntilRef.current.set(sig.roomId, Date.now() + 10_000);
        setIncomingCallInvite((curr) =>
          curr && curr.roomId === sig.roomId && (!sig.callId || !curr.callId || curr.callId === sig.callId)
            ? null
            : curr,
        );
      },
      onPeerLeft: (sig) => {
        if (sig.callId) dismissedCallIdsRef.current.add(sig.callId);
        setVoiceStatesByRoom((prev) => {
          const list = prev[sig.roomId];
          if (!list) return prev;
          return {
            ...prev,
            [sig.roomId]: list.filter((s) => s.rune_id !== sig.senderId),
          };
        });
        const curJoined = joinedVoiceChannelIdRef.current;
        const curWireRoom = curJoined ? toWireVoiceRoomId(curJoined) : null;
        if (remoteMusicSessionsRef.current[sig.senderId]) {
          setRemoteMusicSessions((prev) => {
            if (!prev[sig.senderId]) return prev;
            const next = { ...prev };
            delete next[sig.senderId];
            return next;
          });
        }
        if (listenedMusicHostIdRef.current === sig.senderId) {
          listenedMusicHostIdRef.current = null;
          setListenedMusicHostId(null);
          voiceRtcRef.current?.listenToMusicHost(null);
        }
        const isCurrentDmCall = Boolean(
          curJoined &&
            curWireRoom === sig.roomId &&
            (curJoined.startsWith('dm-call:') || curJoined.startsWith('voice:dm:')),
        );
        if (isCurrentDmCall) {
          const selfId = currentUserRef.current.runeId;
          const remainingStates = (voiceStatesByRoomRef.current[sig.roomId] ?? []).filter(
            (s) => s.active && s.rune_id !== selfId && s.rune_id !== sig.senderId,
          );
          const remainingMedia = Object.keys(remoteVoiceMediaRef.current).filter(
            (id) => id !== sig.senderId && id !== selfId,
          );
          if (remainingStates.length === 0 && remainingMedia.length === 0) {
            notify(
              locale === 'en'
                ? 'Peer disconnected — call will close in 60s if they do not reconnect'
                : 'Собеседник отключился — звонок закроется через 60 с, если он не вернётся',
            );
            if (soloDmAutoCloseTimerRef.current !== null) {
              window.clearTimeout(soloDmAutoCloseTimerRef.current);
            }
            soloDmAutoCloseTimerRef.current = window.setTimeout(() => {
              soloDmAutoCloseTimerRef.current = null;
              const stillIn = joinedVoiceChannelIdRef.current;
              if (!stillIn || toWireVoiceRoomId(stillIn) !== sig.roomId) return;
              const nowPeers = (voiceStatesByRoomRef.current[sig.roomId] ?? []).filter(
                (s) => s.active && s.rune_id !== currentUserRef.current.runeId,
              );
              if (nowPeers.length === 0 && Object.keys(remoteVoiceMediaRef.current).length === 0) {
                leaveActiveVoiceRoomRef.current({ silent: true, noBanner: true });
                notify(locale === 'en' ? 'Call ended' : 'Звонок завершён');
              }
            }, 60_000);
          }
        }
        // If we are on the 60s reconnect banner and the peer ALSO left, dismiss banner immediately!
        const banner = recentCallBannerRef.current;
        if (banner && banner.wireRoomId === sig.roomId) {
          const selfId = currentUserRef.current.runeId;
          const stillOther = (voiceStatesByRoomRef.current[sig.roomId] ?? []).some(
            (s) => s.active && s.rune_id !== selfId && s.rune_id !== sig.senderId,
          );
          if (!stillOther) {
            if (recentCallTimerRef.current !== null) {
              window.clearTimeout(recentCallTimerRef.current);
              recentCallTimerRef.current = null;
            }
            setRecentCallBanner(null);
          }
        }
      },
      onCallEnd: (sig) => {
        if (sig.callId) dismissedCallIdsRef.current.add(sig.callId);
        dismissedRoomUntilRef.current.set(sig.roomId, Date.now() + 10_000);
        setIncomingCallInvite((curr) => (curr && curr.roomId === sig.roomId ? null : curr));
        const banner = recentCallBannerRef.current;
        if (banner && banner.wireRoomId === sig.roomId) {
          if (recentCallTimerRef.current !== null) {
            window.clearTimeout(recentCallTimerRef.current);
            recentCallTimerRef.current = null;
          }
          setRecentCallBanner(null);
        }
        const curJoined = joinedVoiceChannelIdRef.current;
        if (
          curJoined &&
          toWireVoiceRoomId(curJoined) === sig.roomId &&
          (curJoined.startsWith('dm-call:') || curJoined.startsWith('voice:dm:'))
        ) {
          leaveActiveVoiceRoomRef.current({ silent: true, noBanner: true });
          notify(locale === 'en' ? 'Call ended' : 'Звонок завершён');
        }
      },
      onMusicState: (senderId, nextState) => {
        onMusicStateHandlerRef.current(senderId, nextState);
      },
      onMusicVolume: (senderId, vol) => {
        onMusicVolumeHandlerRef.current(senderId, vol);
      },
      onMusicCommand: (senderId, cmd) => {
        onMusicCommandHandlerRef.current(senderId, cmd);
      },
    });
    voiceRtcRef.current = rtc;
    rtc.setMediaSettings(mediaSettingsRef.current);
    rtc.setNodeIceServers(nodeIceServersRef.current);
    return () => {
      rtc.leaveRoom();
      voiceRtcRef.current = null;
    };
  }, [emitDmCallLog, locale, notify, toWireVoiceRoomId]);

  const ensureVoiceIceServers = useCallback(
    async (roomId?: string, forceRefresh = false): Promise<void> => {
      if (!daemonClient.isConnected()) return;
      const roomKey = roomId ?? null;
      const hasTurn = nodeIceServersRef.current.some((s) => {
        const list = Array.isArray(s.urls) ? s.urls : [s.urls];
        return list.some((u) => {
          const l = String(u).toLowerCase();
          return l.startsWith('turn:') || l.startsWith('turns:');
        });
      });
      if (
        !forceRefresh &&
        hasTurn &&
        Date.now() < nodeIceExpiresAtRef.current &&
        (roomKey === null || nodeIceRoomKeyRef.current === roomKey || !roomKey.startsWith('voice:guild:'))
      ) {
        return;
      }
      try {
        const evs = await Promise.race([
          daemonClient.sendCommand(
            { type: 'get_voice_ice_servers', room_id: roomKey, node: null },
            { silent: true },
          ),
          new Promise<never[]>((resolve) => window.setTimeout(() => resolve([]), 1500)),
        ]);
        const iceEv = evs.find((e) => e.type === 'voice_ice_servers');
        if (iceEv && iceEv.type === 'voice_ice_servers') {
          const mapped: RTCIceServer[] = iceEv.servers
            .filter((s) => Array.isArray(s.urls) && s.urls.length > 0)
            .map((s) => ({
              urls: s.urls.length === 1 ? s.urls[0] : s.urls,
              ...(s.username ? { username: s.username } : {}),
              ...(s.credential ? { credential: s.credential } : {}),
            }));
          if (mapped.length > 0) {
            nodeIceServersRef.current = mapped;
            nodeIceRoomKeyRef.current = roomKey;
            const turnTtls = iceEv.servers
              .map((s) => s.ttl_secs ?? 0)
              .filter((ttl) => ttl > 0);
            const minTtl = turnTtls.length > 0 ? Math.min(...turnTtls) : 3600;
            // Refresh well before expiry (at least 5 minutes early, minimum 60s cache).
            nodeIceExpiresAtRef.current =
              Date.now() + Math.max(60, minTtl - 300) * 1000;
            voiceRtcRef.current?.setNodeIceServers(mapped);
          }
        }
      } catch {
        // Older nodes without `/v1/voice/ice` gracefully fall back to STUN/manual TURN.
      }
    },
    [],
  );

  // Prefetch ephemeral embedded TURN credentials from connected nodes right after unlock
  // or whenever the node list updates, so clicking Call adds 0 ms waiting latency.
  useEffect(() => {
    if (daemonStatus !== 'connected' || locked) return;
    void ensureVoiceIceServers(undefined, true);
  }, [daemonStatus, locked, nodes.length, ensureVoiceIceServers]);

  const applyGuildVoiceStates = useCallback((guildId: string, states: VoiceStateWire[]) => {
    const selfId = currentUserRef.current.runeId;
    const prefix = `voice:guild:${guildId}:`;
    const byChannel = new Map<string, VoiceStateWire[]>();
    for (const st of states) {
      if (!st.active) continue;
      let chId = st.room_id;
      if (st.room_id.startsWith(prefix)) {
        chId = st.room_id.slice(prefix.length);
      }
      const list = byChannel.get(chId) ?? [];
      list.push(st);
      byChannel.set(chId, list);
    }

    setVoiceStatesByRoom((prev) => {
      const next = { ...prev };
      for (const [chId, list] of byChannel.entries()) {
        next[`voice:guild:${guildId}:${chId}`] = list;
      }
      // Clear channels in this guild that now have 0 remote participants
      const targetGuild = guildsRef.current.find((g) => g.id === guildId);
      if (targetGuild) {
        for (const ch of targetGuild.channels) {
          if (ch.kind === 'voice' && !byChannel.has(ch.id)) {
            next[`voice:guild:${guildId}:${ch.id}`] = [];
          }
        }
      }
      return next;
    });

    setGuilds((prev) =>
      prev.map((g) => {
        if (g.id !== guildId) return g;
        return {
          ...g,
          channels: g.channels.map((ch) => {
            if (ch.kind !== 'voice') return ch;
            const activeList = byChannel.get(ch.id) ?? [];
            const peers = activeList.map((st) => (st.rune_id === selfId ? 'me' : st.rune_id));
            return { ...ch, voicePeers: peers };
          }),
        };
      }),
    );

    const activeJoined = joinedVoiceChannelIdRef.current;
    if (activeJoined && byChannel.has(activeJoined)) {
      const activeList = byChannel.get(activeJoined) ?? [];
      voiceRtcRef.current?.syncPeers(activeList.map((s) => s.rune_id));
    }
  }, []);

  // Periodic background P2P inbox, external node mailbox, RAM-only ephemeral relay, active guild & voice rooms sync.
  // Push-first safety-reconcile & voice TTL heartbeat loop.
  // Real-time messages, call signals, voice states, presence, and P2P frames now arrive via
  // persistent WebSockets (`NodeWsPool` -> local IPC WS) in `< 50 ms`, eliminating 450ms/1.4s/5s polling!
  // This lightweight timer runs once on mount (catch-up), every 10s while in a call (voice TTL heartbeat),
  // and every 30s when idle (background reconciliation + fallback for legacy non-WS nodes).
  useEffect(() => {
    if (locked || !daemonClient.isConnected()) return;
    let tickCounter = 0;
    let inFlight = false;
    let cancelled = false;

    const syncTick = async () => {
      if (cancelled || inFlight || !daemonClient.isConnected()) return;
      inFlight = true;
      tickCounter += 1;
      try {
        const wsLive = daemonClient.isWsOpen();
        const activeJoined = joinedVoiceChannelIdRef.current;
        const voiceEpoch = voiceLifecycleEpochRef.current;

        // While in a voice room, refresh RAM-only voice state TTL every tick (10s) and reconcile peers.
        if (activeJoined) {
          const wireRoom = toWireVoiceRoomId(activeJoined);
          if (
            voiceLifecycleEpochRef.current === voiceEpoch &&
            joinedVoiceChannelIdRef.current === activeJoined
          ) {
            await Promise.all([
              daemonClient
                .sendCommand(
                  {
                    type: 'update_voice_state',
                    room_id: wireRoom,
                    muted: micMuted,
                    deafened,
                    screen_sharing: Boolean(activeScreenStreamRef.current),
                  },
                  { silent: true, timeoutMs: 6000 },
                )
                .catch(() => {}),
              daemonClient
                .sendCommand(
                  { type: 'sync_room_voice_states', room_id: wireRoom, node: null },
                  { silent: true, timeoutMs: 6000 },
                )
                .then((evs) => {
                  if (
                    voiceLifecycleEpochRef.current !== voiceEpoch ||
                    joinedVoiceChannelIdRef.current !== activeJoined
                  ) {
                    return;
                  }
                  const rs = evs.find((e) => e.type === 'room_voice_states');
                  if (rs && rs.type === 'room_voice_states') {
                    setVoiceStatesByRoom((prev) => ({ ...prev, [rs.room_id]: rs.states }));
                    const remoteActive = rs.states
                      .filter((s) => s.active && s.rune_id !== currentUserRef.current.runeId)
                      .map((s) => s.rune_id);
                    if (remoteActive.length > 0 && soloDmAutoCloseTimerRef.current !== null) {
                      window.clearTimeout(soloDmAutoCloseTimerRef.current);
                      soloDmAutoCloseTimerRef.current = null;
                    }
                    voiceRtcRef.current?.syncPeers(
                      rs.states.filter((s) => s.active).map((s) => s.rune_id),
                    );
                  }
                })
                .catch(() => {}),
            ]);
          }
        }

        // Initial catch-up on tick 1 OR periodic 30s safety reconcile (every tick when idle, every 3rd when in-call)
        const doFullReconcile = tickCounter === 1 || !wsLive || !activeJoined || tickCounter % 3 === 0;
        if (doFullReconcile) {
          const externalNodes = nodesRef.current.filter(
            (n) => n.nodeEndpoint && !isLoopbackEndpoint(n.nodeEndpoint),
          );
          await Promise.all([
            daemonClient
              .sendCommand({ type: 'drain_p2p_inbox' }, { silent: true, timeoutMs: 5000 })
              .catch(() => {}),
            ...externalNodes.map(async (n) => {
              if (!n.nodeEndpoint) return;
              await daemonClient
                .sendCommand(
                  { type: 'sync_mailbox', node: n.nodeEndpoint, after_seq: 0 },
                  { silent: true, timeoutMs: 6000 },
                )
                .catch(() => {});
              await daemonClient
                .sendCommand(
                  { type: 'poll_ephemeral_relay', node: n.nodeEndpoint },
                  { silent: true, timeoutMs: 6000 },
                )
                .catch(() => {});
            }),
            daemonClient
              .sendCommand(
                { type: 'poll_call_signals', room_id: null, node: null },
                { silent: true, timeoutMs: 6000 },
              )
              .then(async (evs) => {
                const sigEv = evs.find((e) => e.type === 'call_signals');
                if (sigEv && sigEv.type === 'call_signals') {
                  for (const pkt of sigEv.signals) {
                    await voiceRtcRef.current?.handleSignalPacket(pkt);
                  }
                }
              })
              .catch(() => {}),
          ]);

          if (mode === 'guild' && activeGuild && isHex64(activeGuild.id)) {
            await Promise.all([
              daemonClient
                .sendCommand(
                  { type: 'sync_guild', guild_id: activeGuild.id, after_seq: 0 },
                  { silent: true, timeoutMs: 6000 },
                )
                .catch(() => {}),
              daemonClient
                .sendCommand(
                  { type: 'sync_guild_voice_states', guild_id: activeGuild.id },
                  { silent: true, timeoutMs: 6000 },
                )
                .then((evs) => {
                  const vs = evs.find((e) => e.type === 'guild_voice_states');
                  if (vs && vs.type === 'guild_voice_states') {
                    applyGuildVoiceStates(vs.guild_id, vs.states);
                  }
                })
                .catch(() => {}),
            ]);
          }

          if (tickCounter === 1 || tickCounter % 2 === 0) {
            const bgGuilds = guildsRef.current.filter(
              (g) => isHex64(g.id) && (mode !== 'guild' || g.id !== activeGuild?.id),
            );
            await Promise.all(
              bgGuilds.map((g) =>
                daemonClient
                  .sendCommand(
                    { type: 'sync_guild', guild_id: g.id, after_seq: 0 },
                    { silent: true, timeoutMs: 6000 },
                  )
                  .catch(() => {}),
              ),
            );
          }

          queryPresenceNow();
        }

        // Initial vault catch-up (~10-30s) and rare 2-minute safety reconcile (real updates push via VaultUpdated WS).
        if (tickCounter === 1 || tickCounter % 4 === 0) {
          void daemonClient
            .sendCommand({ type: 'sync_vault' }, { silent: true, timeoutMs: 8000 })
            .catch(() => {});
        }
      } finally {
        inFlight = false;
      }
    };
    void syncTick();
    const intervalMs = joinedVoiceChannelId || outgoingCall ? 10_000 : 30_000;
    const timer = window.setInterval(() => void syncTick(), intervalMs);
    // Fast signaling catch-up ONLY while ringing (`outgoingCall`), while any peer in the call
    // has not yet reached `connected` (guarantees <1.2s connect even on legacy non-push nodes!),
    // or if local IPC WS is temporarily closed. Stops automatically once all peers are connected!
    const fallbackTimer =
      joinedVoiceChannelId || outgoingCall
        ? window.setInterval(() => {
            if (cancelled || !daemonClient.isConnected()) return;
            const mediaPeers = Object.values(remoteVoiceMediaRef.current);
            const hasConnectingPeer =
              Boolean(outgoingCallRef.current) ||
              (Boolean(joinedVoiceChannelIdRef.current) &&
                (mediaPeers.length === 0 ||
                  mediaPeers.some((p) => p.connectionState !== 'connected')));
            if (!hasConnectingPeer && daemonClient.isWsOpen()) return;
            void daemonClient
              .sendCommand(
                { type: 'poll_call_signals', room_id: null, node: null },
                { silent: true, timeoutMs: 4000 },
              )
              .then(async (evs) => {
                const sigEv = evs.find((e) => e.type === 'call_signals');
                if (sigEv && sigEv.type === 'call_signals') {
                  for (const pkt of sigEv.signals) {
                    await voiceRtcRef.current?.handleSignalPacket(pkt);
                  }
                }
              })
              .catch(() => {});
          }, 1200)
        : null;
    const onBrowserOnline = () => {
      voiceRtcRef.current?.kickReconnectAll();
      queryPresenceNow();
      void syncTick();
    };
    // macOS / desktop Sleep-Wake drift detector: detects wall-clock jump > 8s and immediately kicks WebRTC & sync!
    let lastWakeCheck = Date.now();
    const wakeDriftTimer = window.setInterval(() => {
      const nowMs = Date.now();
      const drift = nowMs - lastWakeCheck;
      lastWakeCheck = nowMs;
      if (drift > 8000) {
        voiceRtcRef.current?.kickReconnectAll();
        queryPresenceNow();
        void syncTick();
      }
    }, 3000);
    window.addEventListener('online', onBrowserOnline);
    return () => {
      cancelled = true;
      window.clearInterval(timer);
      if (fallbackTimer !== null) window.clearInterval(fallbackTimer);
      window.clearInterval(wakeDriftTimer);
      window.removeEventListener('online', onBrowserOnline);
    };
  }, [locked, mode, activeGuild, daemonStatus, joinedVoiceChannelId, outgoingCall, micMuted, deafened, applyGuildVoiceStates, toWireVoiceRoomId, queryPresenceNow]);

  // Strict Read Receipts: send `MarkRead` ONLY when the user actually has this DM chat open AND focused!
  useEffect(() => {
    if (locked || !daemonClient.isConnected() || mode !== 'dm' || !activeDm) return;
    if (!activeDm.peerRuneId || !isHex64(activeDm.peerRuneId)) return;
    if (!currentUser.privacySettings.send_read_receipts) return;
    if (activeDm.chatType === 'super_secret') return;
    if (activeDm.chatType === 'secret' && !secretUnlocked) return;

    const sendReadIfVisible = () => {
      if (document.visibilityState !== 'visible' || !document.hasFocus()) return;
      const list = messagesByScope[activeDm.id] ?? [];
      const unreadIncoming = list.filter(
        (m) =>
          m.senderId !== 'me' &&
          !m.isSystem &&
          isUuid(m.id) &&
          !markedReadMsgIdsRef.current.has(m.id),
      );
      if (unreadIncoming.length === 0) return;

      const wireScope = dmWireScopeId(
        activeDm.peerRuneId!,
        isUuid(activeDm.id) ? activeDm.id : null,
      );
      for (const m of unreadIncoming) {
        markedReadMsgIdsRef.current.add(m.id);
        void daemonClient
          .sendCommand(
            {
              type: 'mark_read',
              scope_id: wireScope,
              peer: activeDm.peerRuneId!,
              msg_id: m.id,
            },
            { silent: true },
          )
          .catch(() => {
            markedReadMsgIdsRef.current.delete(m.id);
          });
      }
    };

    sendReadIfVisible();
    window.addEventListener('focus', sendReadIfVisible);
    document.addEventListener('visibilitychange', sendReadIfVisible);
    return () => {
      window.removeEventListener('focus', sendReadIfVisible);
      document.removeEventListener('visibilitychange', sendReadIfVisible);
    };
  }, [
    locked,
    mode,
    activeDm,
    messagesByScope,
    secretUnlocked,
    currentUser.privacySettings.send_read_receipts,
    daemonStatus,
  ]);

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
        setProfileOverlaySection(null);
        setShowNodesModal(false);
        setShowGuildManage(false);
        setCreateChannelKind(null);
        setInspectedMember(null);
        setInspectedFriend(null);
        setMessageTargetMember(null);
        setAddFriendToGroupTarget(null);
        setConfirmDeleteChat(null);
        setPromptModal(null);
        setSettingsChannelTarget(null);
        setPendingLargeFile(null);
        setShowScreenShareModal(false);
      }
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [locked]);

  const hasAnyTtlMessages = useMemo(
    () =>
      Object.values(messagesByScope).some((list) =>
        list.some((m) => typeof m.expiresAtMs === 'number' && m.expiresAtMs > 0),
      ),
    [messagesByScope],
  );

  // Only run the 1-second TTL sweep when at least one active expiring message exists!
  useEffect(() => {
    if (!hasAnyTtlMessages) return;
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
  }, [hasAnyTtlMessages]);

  useEffect(() => {
    activeScreenStreamRef.current = activeScreenStream;
  }, [activeScreenStream]);

  useEffect(() => {
    localCameraStreamRef.current = localCameraStream;
  }, [localCameraStream]);

  useEffect(() => {
    return () => {
      stopActiveScreenStream(activeScreenStreamRef.current);
      if (localCameraStreamRef.current) {
        for (const tr of localCameraStreamRef.current.getTracks()) tr.stop();
        localCameraStreamRef.current = null;
      }
    };
  }, []);

  const stopCamera = useCallback(() => {
    const cur = localCameraStreamRef.current;
    if (cur) {
      for (const tr of cur.getTracks()) tr.stop();
      localCameraStreamRef.current = null;
    }
    setLocalCameraStream(null);
    voiceRtcRef.current?.setCameraStream(null);
  }, []);

  const handleToggleCamera = useCallback(async () => {
    voiceRtcRef.current?.unlockAudioPlayback();
    if (localCameraStreamRef.current) {
      stopCamera();
      notify(locale === 'en' ? 'Camera turned off' : 'Камера выключена');
      return;
    }
    if (
      typeof navigator === 'undefined' ||
      !navigator.mediaDevices ||
      typeof navigator.mediaDevices.getUserMedia !== 'function'
    ) {
      notify(locale === 'en' ? 'Camera API unavailable' : 'Камера недоступна в этой среде');
      return;
    }
    try {
      let stream: MediaStream;
      const vidId = mediaSettingsRef.current.videoInputId;
      try {
        stream = await navigator.mediaDevices.getUserMedia({
          video: {
            width: { ideal: 1280 },
            height: { ideal: 720 },
            frameRate: { ideal: 30, max: 30 },
            ...(vidId && vidId !== 'default'
              ? { deviceId: { ideal: vidId } }
              : { facingMode: 'user' }),
          },
          audio: false,
        });
      } catch {
        stream = await navigator.mediaDevices.getUserMedia({ video: true, audio: false });
      }
      const videoTrack = stream.getVideoTracks()[0];
      if (videoTrack) {
        videoTrack.onended = () => {
          stopCamera();
        };
      }
      localCameraStreamRef.current = stream;
      setLocalCameraStream(stream);
      voiceRtcRef.current?.setCameraStream(stream);
      notify(locale === 'en' ? 'Camera turned on' : 'Камера включена');
    } catch (err) {
      const msg = err instanceof Error ? err.message : '';
      notify(
        locale === 'en'
          ? `Camera access denied${msg ? `: ${msg}` : ''}`
          : `Нет доступа к камере${msg ? `: ${msg}` : ''}`,
      );
    }
  }, [locale, notify, stopCamera]);

  const handleRetryMic = useCallback(async () => {
    const res = await voiceRtcRef.current?.retryMicrophone();
    if (res?.micOk) {
      notify(locale === 'en' ? 'Microphone connected' : 'Микрофон подключён');
    } else {
      notify(
        locale === 'en'
          ? `Microphone unavailable${res?.micError ? `: ${res.micError}` : ''}`
          : `Микрофон недоступен${res?.micError ? `: ${res.micError}` : ''}`,
      );
    }
  }, [locale, notify]);

  const syncDaemonVoiceState = useCallback(
    (nextMuted: boolean, nextDeafened: boolean, nextScreenSharing: boolean) => {
      voiceRtcRef.current?.setMuted(nextMuted);
      voiceRtcRef.current?.setDeafened(nextDeafened);
      if (!daemonClient.isConnected() || !joinedVoiceChannelId) return;
      void daemonClient.sendCommand({
        type: 'update_voice_state',
        room_id: toWireVoiceRoomId(joinedVoiceChannelId),
        muted: nextMuted,
        deafened: nextDeafened,
        screen_sharing: nextScreenSharing,
      });
    },
    [joinedVoiceChannelId, toWireVoiceRoomId],
  );

  const stopScreenShare = useCallback(
    (endedBySystem = false, skipVoiceStateSync = false) => {
      const current = activeScreenStreamRef.current;
      if (current) {
        stopActiveScreenStream(current);
        activeScreenStreamRef.current = null;
      }
      setActiveScreenStream(null);
      setStreamError(null);
      voiceRtcRef.current?.setScreenStream(null);
      // NEVER send `update_voice_state(active: true)` when hanging up or when no stream was active!
      if (current && !skipVoiceStateSync && joinedVoiceChannelIdRef.current) {
        syncDaemonVoiceState(micMuted, deafened, false);
      }
      if (current) {
        notify(endedBySystem ? t('toastStreamEndedByOs') : t('toastStreamStopped'));
      }
    },
    [deafened, micMuted, notify, syncDaemonVoiceState, t],
  );

  const handleStartRealScreenCapture = useCallback(
    async (nextCfg: ScreenStreamConfig) => {
      setStreamConfig(nextCfg);
      persistClientPrefs({ streamConfig: nextCfg });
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
        voiceRtcRef.current?.setScreenStreamQuality({
          bitrateKbps: estimateStreamBitrateKbps(nextCfg),
          fps: nextCfg.fps,
          contentHint: nextCfg.contentHint,
        });
        voiceRtcRef.current?.setScreenStream(nextStream.stream);
        setShowScreenShareModal(false);
        syncDaemonVoiceState(micMuted, deafened, true);
        if (nextCfg.includeSystemAudio && !nextStream.hasAudio) {
          notify(
            locale === 'en'
              ? 'Screen share started (OS did not share system audio for this source)'
              : 'Стрим запущен (система не передала звук для этого окна/экрана)',
          );
        } else {
          notify(t('toastStreamStarted'));
        }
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
    [deafened, micMuted, notify, persistClientPrefs, stopScreenShare, syncDaemonVoiceState, t],
  );

  const handleStartPreviewScreenCapture = useCallback(
    (nextCfg: ScreenStreamConfig) => {
      setStreamConfig(nextCfg);
      persistClientPrefs({ streamConfig: nextCfg });
      setStreamError(null);
      if (activeScreenStreamRef.current) {
        stopActiveScreenStream(activeScreenStreamRef.current);
      }
      const nextStream = startPreviewCanvasCapture(nextCfg, t('streamSourcePreviewLabel'));
      activeScreenStreamRef.current = nextStream;
      setActiveScreenStream(nextStream);
      voiceRtcRef.current?.setScreenStream(nextStream.stream);
      syncDaemonVoiceState(micMuted, deafened, true);
      notify(t('toastStreamPreviewStarted'));
    },
    [deafened, micMuted, notify, persistClientPrefs, syncDaemonVoiceState, t],
  );

  const handleApplyStreamConfig = useCallback(
    async (nextCfg: ScreenStreamConfig) => {
      setStreamConfig(nextCfg);
      persistClientPrefs({ streamConfig: nextCfg });
      const current = activeScreenStreamRef.current;
      if (current) {
        const updated = await applyStreamQualityConstraints(current, nextCfg);
        activeScreenStreamRef.current = updated;
        setActiveScreenStream(updated);
        voiceRtcRef.current?.setScreenStreamQuality({
          bitrateKbps: estimateStreamBitrateKbps(nextCfg),
          fps: nextCfg.fps,
          contentHint: nextCfg.contentHint,
        });
      }
      notify(t('toastStreamQualityUpdated'));
    },
    [notify, persistClientPrefs, t],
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

    let hydrateDebounceTimer: number | null = null;
    const scheduleHydrate = () => {
      if (hydrateDebounceTimer !== null) return;
      hydrateDebounceTimer = window.setTimeout(() => {
        hydrateDebounceTimer = null;
        void hydrateFromDaemon();
      }, 350);
    };

    const offEvents = daemonClient.onEvent((ev: DaemonEvent) => {
      switch (ev.type) {
        case 'profile_locked':
          resetSessionState();
          setLocked(true);
          void refreshLocalProfiles();
          break;
        case 'secret_layer_locked':
          setSecretUnlocked(false);
          break;
        case 'resync_required':
          scheduleHydrate();
          queryPresenceNow();
          break;
        case 'call_signals':
          for (const pkt of ev.signals) {
            void voiceRtcRef.current?.handleSignalPacket(pkt);
          }
          break;
        case 'account_wiped':
          resetSessionState();
          setLocked(true);
          void refreshLocalProfiles();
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
          setNodes((prev) => {
            const next = prev.map((n) => {
              if (n.id !== ev.node_id) return n;
              const isPrivate =
                isPrivateNodeMode(ev.relay_mode, ev.storage_mode) ||
                (n.nodeEndpoint ? isPrivateNetworkEndpoint(n.nodeEndpoint) : false);
              return {
                ...n,
                reachable: ev.reachable,
                lastError: ev.reachable ? undefined : (ev.error ?? undefined),
                pingMs: ev.ping_ms ?? n.pingMs,
                maxBlobMb:
                  ev.max_blob_bytes > 0
                    ? Math.max(1, Math.round(ev.max_blob_bytes / (1024 * 1024)))
                    : n.maxBlobMb,
                currentGuilds: ev.current_guilds,
                maxGuilds: ev.max_guilds,
                mode: isPrivate ? ('private' as const) : ('public' as const),
                runeLink: ev.rune_link || n.runeLink,
                uptime: ev.reachable ? '100%' : 'offline',
              };
            });
            nodesRef.current = next;
            return next;
          });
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
          if (ev.mode === 'android_apk') {
            const bridge = getAndroidBridge();
            if (bridge?.installApk) {
              bridge.installApk(ev.detail);
              notify(
                locale === 'en'
                  ? `Opening verified Rune v${ev.version} installer…`
                  : `Открытие установщика Rune v${ev.version}…`,
              );
            } else {
              notify(`APK v${ev.version}: ${ev.detail}`);
            }
            break;
          }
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
        case 'peer_presence': {
          applyOnlinePeers(ev.online);
          break;
        }
        case 'guild_config_updated':
        case 'vault_merged': {
          scheduleHydrate();
          break;
        }
        case 'friend_added': {
          recentlyDeletedFriendIdsRef.current.delete(ev.rune_id);
          const alreadyKnown = contactsRef.current.some(
            (c) => c.id === ev.rune_id || c.runeId === ev.rune_id,
          );
          if (!alreadyKnown && ev.rune_id !== currentUserRef.current.runeId) {
            notify(
              locale === 'en'
                ? `${ev.display_name} added you as a friend`
                : `${ev.display_name} добавил(а) вас в друзья`,
            );
          }
          scheduleHydrate();
          break;
        }
        case 'profile_updated': {
          const parsedCardBio = decodeBioWithAvatar(ev.card.bio);
          setContacts((prev) =>
            prev.map((c) =>
              c.id === ev.card.rune_id || c.runeId === ev.card.rune_id
                ? {
                    ...c,
                    displayName: ev.card.display_name || c.displayName,
                    bio: parsedCardBio.text,
                    avatarUrl: parsedCardBio.avatarUrl ?? c.avatarUrl,
                    privacyModesEnabled: parsedCardBio.privacyModesEnabled,
                  }
                : c,
            ),
          );
          setDmChats((prev) =>
            prev.map((dm) =>
              dm.peerId === ev.card.rune_id || dm.peerRuneId === ev.card.rune_id
                ? {
                    ...dm,
                    peerName: dm.localAlias || ev.card.display_name || dm.peerName,
                    peerAvatarUrl: parsedCardBio.avatarUrl ?? dm.peerAvatarUrl,
                    peerPrivacyModesEnabled: parsedCardBio.privacyModesEnabled,
                  }
                : dm,
            ),
          );
          break;
        }
        case 'guild_voice_states': {
          applyGuildVoiceStates(ev.guild_id, ev.states);
          break;
        }
        case 'room_voice_states': {
          setVoiceStatesByRoom((prev) => ({ ...prev, [ev.room_id]: ev.states }));
          break;
        }
        case 'message_received': {
          const uiKey = wireScopeToUiKey(ev.scope_id, ev.channel_id);
          const isMe = ev.sender === currentUserRef.current.runeId;
          const contact = contactsRef.current.find(
            (c) => c.runeId === ev.sender || c.id === ev.sender,
          );
          let memberMatch: GuildMember | undefined;
          if (!contact) {
            for (const g of guildsRef.current) {
              const found = g.members.find((m) => m.id === ev.sender);
              if (found) {
                memberMatch = found;
                break;
              }
            }
          }
          const rich = decodeRichMessage(ev.body);
          const createdClock = formatUnixClock(ev.created_at) || formatNowTime();
          const msg: ChatMessage = {
            id: ev.msg_id,
            scopeId: uiKey,
            senderId: isMe ? 'me' : ev.sender,
            senderName: isMe
              ? currentUserRef.current.displayName
              : contact?.petname ||
                contact?.displayName ||
                memberMatch?.displayName ||
                `${ev.sender.slice(0, 8)}…`,
            senderAvatarUrl: isMe
              ? currentUserRef.current.avatarUrl
              : contact?.avatarUrl ?? memberMatch?.avatarUrl,
            body: rich.text,
            createdAt: createdClock,
            privacyLevel: fromWirePrivacy(ev.privacy_level),
            receiptStatus: isMe
              ? ev.receipt_status === 'Read'
                ? 'read'
                : ev.receipt_status === 'Delivered'
                  ? 'delivered'
                  : 'sent'
              : undefined,
            expiresAtMs:
              typeof ev.expires_at === 'number' && ev.expires_at > 0
                ? ev.expires_at * 1000
                : undefined,
            whisperTo: rich.whisperTo,
            callEvent: rich.callEvent,
            forumPost: rich.forumPost,
            replyTo: rich.replyTo,
            forwardedFrom: rich.forwardedFrom,
            voiceNote: rich.voiceNote,
            attachment: rich.attachment,
          };
          let isBrandNew = false;
          recentWsMsgIdsRef.current.set(msg.id, Date.now());
          if (recentWsMsgIdsRef.current.size > 400) {
            const oldestKey = recentWsMsgIdsRef.current.keys().next().value;
            if (oldestKey) recentWsMsgIdsRef.current.delete(oldestKey);
          }
          setMessagesByScope((prev) => {
            const list = prev[uiKey] ?? [];
            if (list.some((m) => m.id === msg.id)) return prev;
            if (isMe) {
              // Replace matching optimistic `sending` message in place so WS echo never duplicates!
              const optIdx = list.findIndex(
                (m) =>
                  m.deliveryState === 'sending' &&
                  m.senderId === 'me' &&
                  m.body === msg.body &&
                  Boolean(m.voiceNote) === Boolean(msg.voiceNote) &&
                  Boolean(m.attachment) === Boolean(msg.attachment),
              );
              if (optIdx >= 0) {
                const replacedId = list[optIdx].id;
                pendingSendPayloadsRef.current.delete(replacedId);
                const nextList = [...list];
                nextList[optIdx] = msg;
                return { ...prev, [uiKey]: nextList };
              }
            }
            isBrandNew = true;
            return { ...prev, [uiKey]: [...list, msg] };
          });
          setFreshMessageId(msg.id);

          // Configurable notifications for incoming friend DMs, whispers, mentions & guild messages
          if (!isMe) {
            const nCfg = notificationSettingsRef.current;
            const isMutedScope = nCfg.mutedScopes.includes(uiKey);
            const isDm = ev.scope_id.startsWith('dm:');
            const isWhisper = Boolean(rich.whisperTo && rich.whisperTo.length > 0);
            const myNameLower = currentUserRef.current.displayName.toLowerCase();
            const isMention =
              rich.text.toLowerCase().includes(`@${myNameLower}`) ||
              rich.text.includes('@everyone') ||
              rich.text.includes('@все');
            const shouldNotify =
              nCfg.enabled &&
              !isMutedScope &&
              ((isDm && nCfg.dmMessages) ||
                ((isWhisper || isMention) && nCfg.whispersAndMentions) ||
                (!isDm && !isWhisper && nCfg.guildMessages));

            if (shouldNotify && isBrandNew) {
              if (nCfg.soundEnabled) {
                playNotificationChime(isWhisper ? 'whisper' : 'message');
              }
              if (nCfg.desktopNotifications && (!document.hasFocus() || document.hidden)) {
                const isProtected =
                  msg.privacyLevel === 'secret' || msg.privacyLevel === 'super_secret';
                const notifBody = isProtected
                  ? locale === 'en'
                    ? 'New encrypted message'
                    : 'Новое зашифрованное сообщение'
                  : isWhisper
                    ? `${locale === 'en' ? 'Whisper' : 'Шёпот'}: ${rich.text || t('voiceMessageLabel')}`
                    : previewFromRichBody(ev.body, t('voiceMessageLabel'));
                showOsNotification(msg.senderName, notifBody);
              }
            }
          }

          const preview = previewFromRichBody(ev.body, t('voiceMessageLabel'));
          if (ev.scope_id.startsWith('dm:')) {
            setDmChats((prev) =>
              prev.map((c) =>
                c.id === uiKey
                  ? { ...c, lastMessagePreview: preview, lastActivity: createdClock }
                  : c,
              ),
            );
          } else if (ev.scope_id.startsWith('group:')) {
            setGroups((prev) =>
              prev.map((g) =>
                g.id === uiKey
                  ? { ...g, lastMessagePreview: `${msg.senderName}: ${preview}`, lastActivity: createdClock }
                  : g,
              ),
            );
          }

          if (
            (ev.scope_id.startsWith('dm:') && !dmChatsRef.current.some((c) => c.id === uiKey)) ||
            (ev.scope_id.startsWith('group:') && !groupsRef.current.some((g) => g.id === uiKey))
          ) {
            void hydrateFromDaemon();
          }
          break;
        }
        case 'receipt_updated': {
          if (ev.by === currentUserRef.current.runeId) break;
          const nextStatus = ev.status === 'Read' ? 'read' : 'delivered';
          setMessagesByScope((prev) => {
            let changed = false;
            const next: Record<string, ChatMessage[]> = {};
            for (const [scopeKey, list] of Object.entries(prev)) {
              let scopeChanged = false;
              const updatedList = list.map((m) => {
                if (m.id !== ev.msg_id || m.senderId !== 'me') return m;
                if (m.receiptStatus === 'read') return m;
                if (m.receiptStatus === nextStatus) return m;
                scopeChanged = true;
                changed = true;
                return { ...m, receiptStatus: nextStatus as ChatMessage['receiptStatus'] };
              });
              next[scopeKey] = scopeChanged ? updatedList : list;
            }
            return changed ? next : prev;
          });
          break;
        }
        case 'message_edited': {
          const uiKey = wireScopeToUiKey(ev.scope_id, ev.channel_id);
          const rich = decodeRichMessage(ev.new_body);
          setMessagesByScope((prev) => ({
            ...prev,
            [uiKey]: (prev[uiKey] ?? []).map((m) =>
              m.id === ev.msg_id
                ? {
                    ...m,
                    body: rich.text,
                    replyTo: rich.replyTo ?? m.replyTo,
                    forwardedFrom: rich.forwardedFrom ?? m.forwardedFrom,
                    edited: true,
                  }
                : m,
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
        case 'dm_chat_deleted': {
          const key = ev.chat_id ?? ev.peer;
          setDmChats((prev) => prev.filter((c) => c.id !== key));
          setMessagesByScope((prev) => {
            const next = { ...prev };
            delete next[key];
            return next;
          });
          setActiveDmId((prev) => (prev === key ? null : prev));
          break;
        }
        case 'guild_left': {
          setGuilds((prev) => prev.filter((g) => g.id !== ev.guild_id));
          setActiveGuildId((prev) => (prev === ev.guild_id ? null : prev));
          break;
        }
        case 'dm_chat_created': {
          const level = fromWirePrivacy(ev.chat_level);
          const peer = contactsRef.current.find((c) => c.runeId === ev.peer || c.id === ev.peer);
          let matchedTempId: string | null = null;
          for (const [tid, meta] of pendingDmMetaRef.current.entries()) {
            if (meta.peerRuneId === ev.peer && meta.chatType === level) {
              matchedTempId = tid;
              pendingDmMetaRef.current.delete(tid);
              break;
            }
          }
          setDmChats((prev) => {
            if (prev.some((c) => c.id === ev.chat_id)) {
              return matchedTempId ? prev.filter((c) => c.id !== matchedTempId) : prev;
            }
            if (matchedTempId && prev.some((c) => c.id === matchedTempId)) {
              return prev.map((c) =>
                c.id === matchedTempId
                  ? { ...c, id: ev.chat_id, title: ev.title ?? c.title }
                  : c,
              );
            }
            return [
              {
                id: ev.chat_id,
                peerId: ev.peer,
                peerRuneId: ev.peer,
                peerName: peer?.petname || peer?.displayName || `${ev.peer.slice(0, 8)}…`,
                peerAvatarUrl: peer?.avatarUrl,
                peerStatus: peer?.status ?? 'offline',
                chatType: level,
                title: ev.title ?? undefined,
                unreadCount: 0,
                lastMessagePreview: privacyMeta[level].title,
                lastActivity: formatNowTime(),
              },
              ...prev,
            ];
          });
          if (matchedTempId) {
            migratePendingDmScope(matchedTempId, ev.chat_id);
          }
          break;
        }
        case 'group_created':
        case 'group_updated': {
          // Replenish a fresh MLS KeyPackage on reachable nodes after a group invite consumes one
          for (const n of nodesRef.current) {
            if (n.nodeEndpoint && !isLoopbackEndpoint(n.nodeEndpoint) && n.reachable !== false) {
              void daemonClient
                .sendCommand(
                  { type: 'publish_key_package', node: n.nodeEndpoint },
                  { silent: true, timeoutMs: 6000 },
                )
                .catch(() => {});
            }
          }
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
        case 'voice_state_updated': {
          if (ev.transferred_from_other_device) {
            notify(t('toastVoiceTransferred'));
          }
          const st = ev.state;
          setVoiceStatesByRoom((prev) => {
            const list = (prev[st.room_id] ?? []).filter((x) => x.rune_id !== st.rune_id);
            const nextList = st.active ? [...list, st] : list;
            const activeJoinedNow = joinedVoiceChannelIdRef.current;
            if (activeJoinedNow && toWireVoiceRoomId(activeJoinedNow) === st.room_id) {
              const activePeers = nextList.filter((x) => x.active).map((x) => x.rune_id);
              if (
                activePeers.some((pid) => pid !== currentUserRef.current.runeId) &&
                soloDmAutoCloseTimerRef.current !== null
              ) {
                window.clearTimeout(soloDmAutoCloseTimerRef.current);
                soloDmAutoCloseTimerRef.current = null;
              }
              voiceRtcRef.current?.syncPeers(activePeers);
            }
            return { ...prev, [st.room_id]: nextList };
          });
          if (st.room_id.startsWith('voice:guild:')) {
            const parts = st.room_id.split(':');
            const gid = parts[2];
            const chId = parts.slice(3).join(':');
            if (gid && chId) {
              const selfId = currentUserRef.current.runeId;
              const peerTag = st.rune_id === selfId ? 'me' : st.rune_id;
              setGuilds((prev) =>
                prev.map((g) => {
                  if (g.id !== gid) return g;
                  return {
                    ...g,
                    channels: g.channels.map((ch) => {
                      if (ch.kind !== 'voice') return ch;
                      const filtered = (ch.voicePeers ?? []).filter((p) => p !== peerTag && p !== st.rune_id);
                      if (ch.id === chId && st.active) {
                        return { ...ch, voicePeers: [...filtered, peerTag] };
                      }
                      return { ...ch, voicePeers: filtered };
                    }),
                  };
                }),
              );
            }
          }
          break;
        }
        case 'super_secret_burned': {
          const burnedIds = dmChatsRef.current
            .filter(
              (c) =>
                c.chatType === 'super_secret' &&
                (c.peerRuneId === ev.peer || c.peerId === ev.peer),
            )
            .map((c) => c.id);
          if (burnedIds.length > 0) {
            setDmChats((prev) => prev.filter((c) => !burnedIds.includes(c.id)));
            setMessagesByScope((m) => {
              const next = { ...m };
              for (const bid of burnedIds) delete next[bid];
              return next;
            });
            setActiveDmId((curr) => (curr && burnedIds.includes(curr) ? null : curr));
            notify(t('toastBurnedBoth'));
          }
          break;
        }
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
          if (ev.code === 'peer_offline') {
            notify(
              locale === 'en'
                ? 'Peer is offline — ephemeral messages require both users online'
                : 'Собеседник не в сети — эфемерные сообщения отправляются только онлайн',
            );
          } else if (ev.code === 'secret_layer_locked') {
            notify(
              locale === 'en'
                ? 'Unlock or set your Secret Layer PIN first'
                : 'Сначала задайте или разблокируйте пароль секретного слоя',
            );
          } else {
            notify(ev.message);
          }
          break;
        default:
          break;
      }
    });

    return () => {
      if (hydrateDebounceTimer !== null) {
        window.clearTimeout(hydrateDebounceTimer);
      }
      offStatus();
      offEvents();
    };
  }, [hydrateFromDaemon, locale, notify, privacyMeta, queryPresenceNow, refreshLocalProfiles, resetSessionState, t, toWireVoiceRoomId]);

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

  const whisperCandidates = useMemo<WhisperCandidate[]>(() => {
    if (mode === 'guild' && activeGuild) {
      return activeGuild.members
        .filter((m) => m.id !== 'me')
        .map((m) => ({ id: m.id, displayName: m.displayName, avatarUrl: m.avatarUrl }));
    }
    if (mode === 'group' && activeGroup) {
      return activeGroup.members
        .filter((m) => m.id !== 'me')
        .map((m) => ({ id: m.id, displayName: m.displayName, avatarUrl: m.avatarUrl }));
    }
    return [];
  }, [mode, activeGuild, activeGroup]);

  const canDeleteAnyInActiveScope = useMemo(() => {
    if (mode === 'guild' && activeGuild) {
      if (activeGuild.isOwner) return true;
      const me = activeGuild.members.find((m) => m.id === 'me');
      if (!me) return false;
      const defRole = activeGuild.roles.find((r) => r.id === (activeGuild.defaultRoleId ?? '1'));
      let perms = defRole?.permissions ?? 0;
      for (const rid of me.roleIds ?? [me.roleId]) {
        const r = activeGuild.roles.find((x) => x.id === rid);
        if (r?.permissions) perms |= r.permissions;
      }
      return Boolean(perms & ROLE_PERM.DELETE_ANY);
    }
    if (mode === 'group' && activeGroup) {
      if (activeGroup.ownerId === 'me') return true;
      const me = activeGroup.members.find((m) => m.id === 'me');
      return Boolean((me?.permissions ?? 0) & GROUP_PERM.DELETE_ANY);
    }
    return false;
  }, [mode, activeGuild, activeGroup]);

  const existingDmCountByPeer = useMemo(() => {
    const map: Record<string, number> = {};
    for (const c of dmChats) {
      map[c.peerId] = (map[c.peerId] ?? 0) + 1;
    }
    return map;
  }, [dmChats]);

  const activeWireVoiceRoomId = useMemo(
    () => (joinedVoiceChannelId ? toWireVoiceRoomId(joinedVoiceChannelId) : null),
    [joinedVoiceChannelId, toWireVoiceRoomId],
  );

  const voiceStageParticipants = useMemo<VoiceStageParticipant[]>(() => {
    if (!joinedVoiceChannelId || !activeWireVoiceRoomId) return [];
    const selfId = currentUser.runeId;
    const byId = new Map<string, VoiceStageParticipant>();
    byId.set(selfId, {
      id: selfId,
      displayName: currentUser.displayName,
      crystalSeed: currentUser.runeId,
      avatarUrl: currentUser.avatarUrl,
      isSelf: true,
      muted: micMuted || deafened,
      deafened,
      screenSharing,
      cameraOn: Boolean(localCameraStream),
      speaking: localVoiceSpeaking,
      connectionState: 'connected',
    });

    const addOrUpdateRemote = (
      peerId: string,
      st?: { muted: boolean; deafened: boolean; screen_sharing: boolean },
    ) => {
      if (!peerId || peerId === selfId) return;
      const contact = contacts.find((c) => c.runeId === peerId || c.id === peerId);
      let member: GuildMember | undefined;
      for (const g of guilds) {
        const found = g.members.find((m) => m.id === peerId);
        if (found) {
          member = found;
          break;
        }
      }
      const media = remoteVoiceMedia[peerId];
      byId.set(peerId, {
        id: peerId,
        displayName:
          contact?.petname ||
          contact?.displayName ||
          member?.displayName ||
          `${peerId.slice(0, 8)}…`,
        crystalSeed: peerId,
        avatarUrl: contact?.avatarUrl ?? member?.avatarUrl,
        isSelf: false,
        muted: st?.muted ?? false,
        deafened: st?.deafened ?? false,
        screenSharing: Boolean(media?.screenStream) || Boolean(st?.screen_sharing),
        cameraOn: Boolean(media?.cameraStream),
        speaking: Boolean(media?.speaking) && !(st?.muted ?? false),
        connectionState: media?.connectionState ?? (!daemonClient.isConnected() ? 'connected' : undefined),
      });
    };

    const states = voiceStatesByRoom[activeWireVoiceRoomId] ?? [];
    for (const st of states) {
      if (!st.active || st.rune_id === selfId) continue;
      addOrUpdateRemote(st.rune_id, st);
    }
    if (!daemonClient.isConnected()) {
      for (const g of guilds) {
        const vch = g.channels.find((c) => c.kind === 'voice' && c.id === joinedVoiceChannelId);
        if (vch?.voicePeers) {
          for (const pid of vch.voicePeers) {
            if (pid === 'me' || pid === selfId || byId.has(pid)) continue;
            const m = g.members.find((x) => x.id === pid);
            addOrUpdateRemote(pid, {
              muted: Boolean(m?.muted),
              deafened: false,
              screen_sharing: false,
            });
          }
          break;
        }
      }
    }
    for (const peerId of Object.keys(remoteVoiceMedia)) {
      if (!byId.has(peerId)) {
        addOrUpdateRemote(peerId);
      }
    }
    return Array.from(byId.values());
  }, [
    joinedVoiceChannelId,
    activeWireVoiceRoomId,
    currentUser,
    micMuted,
    deafened,
    screenSharing,
    localCameraStream,
    localVoiceSpeaking,
    voiceStatesByRoom,
    contacts,
    guilds,
    remoteVoiceMedia,
  ]);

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
    resetSessionState();
    daemonClient.disconnect(true);
    clearSessionDaemonConfig();
    setProfilesLoaded(false);
    setDaemonConfig({ baseUrl: daemonConfig.baseUrl, token: '' });
    setLocked(true);
    notify(t('toastPreviewMode'));
  };

  const activeVoiceChannelName = useMemo(() => {
    if (!joinedVoiceChannelId) return t('voiceHallDefault');
    if (joinedVoiceChannelId.startsWith('dm-call:')) {
      const id = joinedVoiceChannelId.slice('dm-call:'.length);
      const dm = dmChats.find((c) => c.id === id);
      if (dm) return dm.peerName;
    }
    if (joinedVoiceChannelId.startsWith('group-call:')) {
      const id = joinedVoiceChannelId.slice('group-call:'.length);
      const grp = groups.find((g) => g.id === id);
      if (grp) return grp.localAlias || grp.name;
    }
    for (const g of guilds) {
      const found = g.channels.find((c) => c.id === joinedVoiceChannelId);
      if (found) return found.name;
    }
    return t('voiceHallDefault');
  }, [guilds, dmChats, groups, joinedVoiceChannelId, t]);

  const activeCallRoomKey =
    mode === 'dm' && activeDm
      ? `dm-call:${activeDm.id}`
      : mode === 'group' && activeGroup
        ? `group-call:${activeGroup.id}`
        : null;
  const isInActiveChatCall = Boolean(activeCallRoomKey && joinedVoiceChannelId === activeCallRoomKey);
  const isJoinedGuildVoiceChannel = Boolean(
    joinedVoiceChannelId &&
      !joinedVoiceChannelId.startsWith('dm-call:') &&
      !joinedVoiceChannelId.startsWith('group-call:') &&
      !joinedVoiceChannelId.startsWith('voice:dm:') &&
      !joinedVoiceChannelId.startsWith('voice:group:'),
  );

  const joinVoiceRoomKey = useCallback(
    async (roomKey: string, initialPeerIds: string[] = [], callId?: string) => {
      const wireRoom = toWireVoiceRoomId(roomKey);
      const prevJoined = joinedVoiceChannelIdRef.current;
      voiceLifecycleEpochRef.current += 1;
      const myEpoch = voiceLifecycleEpochRef.current;

      if (soloDmAutoCloseTimerRef.current !== null) {
        window.clearTimeout(soloDmAutoCloseTimerRef.current);
        soloDmAutoCloseTimerRef.current = null;
      }
      if (prevJoined && prevJoined !== roomKey) {
        const prevWire = toWireVoiceRoomId(prevJoined);
        const prevPeers = Object.keys(remoteVoiceMediaRef.current);
        if (prevPeers.length > 0) {
          voiceRtcRef.current?.sendCallLeave(prevPeers, prevWire, activeCallIdRef.current ?? undefined);
        }
        if (daemonClient.isConnected()) {
          void daemonClient.sendCommand(
            { type: 'leave_voice', room_id: prevWire },
            { silent: true },
          );
        }
      }
      activeCallIdRef.current = callId ?? activeCallIdRef.current ?? `call-${Date.now()}`;
      joinedVoiceChannelIdRef.current = roomKey;
      setJoinedVoiceChannelId(roomKey);
      playVoiceSound('join');
      await ensureVoiceIceServers(wireRoom);
      if (voiceLifecycleEpochRef.current !== myEpoch) {
        return;
      }
      const micRes = await voiceRtcRef.current?.joinRoom(wireRoom, currentUserRef.current.runeId, {
        muted: micMuted,
        deafened,
        screenStream: activeScreenStreamRef.current?.stream ?? null,
        cameraStream: localCameraStreamRef.current ?? null,
      });
      if (voiceLifecycleEpochRef.current !== myEpoch) {
        // User hung up while microphone permission prompt was still resolving!
        voiceRtcRef.current?.leaveRoom();
        return;
      }
      if (micRes && !micRes.micOk) {
        notify(
          locale === 'en'
            ? `Joined listen-only — check microphone permission (${micRes.micError ?? 'denied'})`
            : `Подключено без микрофона — проверьте доступ к микрофону в настройках системы`,
        );
      }
      if (initialPeerIds.length > 0) {
        voiceRtcRef.current?.syncPeers(initialPeerIds);
      }
      if (daemonClient.isConnected()) {
        if (voiceLifecycleEpochRef.current !== myEpoch) return;
        await daemonClient
          .sendCommand(
            {
              type: 'join_voice',
              room_id: wireRoom,
              muted: micMuted,
              deafened,
            },
            { silent: true },
          )
          .catch(() => {});
        if (voiceLifecycleEpochRef.current !== myEpoch) {
          // User hung up while `join_voice` was in flight -> immediately send `leave_voice`!
          void daemonClient
            .sendCommand({ type: 'leave_voice', room_id: wireRoom }, { silent: true })
            .catch(() => {});
          return;
        }
        const evs = await daemonClient
          .sendCommand(
            { type: 'sync_room_voice_states', room_id: wireRoom, node: null },
            { silent: true },
          )
          .catch(() => []);
        if (voiceLifecycleEpochRef.current !== myEpoch) return;
        const rs = evs.find((e) => e.type === 'room_voice_states');
        if (rs && rs.type === 'room_voice_states') {
          setVoiceStatesByRoom((prev) => ({ ...prev, [rs.room_id]: rs.states }));
          const mergedPeers = Array.from(
            new Set([
              ...initialPeerIds,
              ...rs.states.filter((s) => s.active).map((s) => s.rune_id),
            ]),
          );
          voiceRtcRef.current?.syncPeers(mergedPeers);
        }
      }
    },
    [deafened, ensureVoiceIceServers, locale, micMuted, notify, toWireVoiceRoomId],
  );

  useEffect(() => {
    joinVoiceRoomKeyRef.current = joinVoiceRoomKey;
  }, [joinVoiceRoomKey]);

  const finalizePendingDmCallLog = useCallback(() => {
    const dmCallMeta = activeDmCallMetaRef.current;
    if (dmCallMeta && dmCallMeta.connectedAtMs && !dmCallMeta.logged) {
      dmCallMeta.logged = true;
      const durationSec = Math.max(1, Math.round((Date.now() - dmCallMeta.connectedAtMs) / 1000));
      emitDmCallLog(dmCallMeta.dmId, dmCallMeta.peerRuneId, dmCallMeta.privacyLevel, {
        kind: 'completed',
        durationSec,
        callerName: dmCallMeta.callerName,
      });
    }
    activeDmCallMetaRef.current = null;
  }, [emitDmCallLog]);

  const leaveActiveVoiceRoom = useCallback(
    (opts?: { silent?: boolean; noBanner?: boolean; endForAll?: boolean }) => {
      const leavingRoomKey = joinedVoiceChannelIdRef.current ?? joinedVoiceChannelId;
      voiceLifecycleEpochRef.current += 1;
      joinedVoiceChannelIdRef.current = null;
      outgoingCallRef.current = null;
      setIsVoiceFullscreen(false);
      const fsDoc = document as Document & {
        webkitFullscreenElement?: Element | null;
        webkitExitFullscreen?: () => Promise<void> | void;
      };
      if (fsDoc.fullscreenElement || fsDoc.webkitFullscreenElement) {
        if (typeof fsDoc.exitFullscreen === 'function') {
          void fsDoc.exitFullscreen().catch(() => {});
        } else if (typeof fsDoc.webkitExitFullscreen === 'function') {
          try {
            fsDoc.webkitExitFullscreen();
          } catch {
            // Ignore.
          }
        }
      }

      if (soloDmAutoCloseTimerRef.current !== null) {
        window.clearTimeout(soloDmAutoCloseTimerRef.current);
        soloDmAutoCloseTimerRef.current = null;
      }

      const wireRoom = leavingRoomKey ? toWireVoiceRoomId(leavingRoomKey) : null;
      const selfId = currentUserRef.current.runeId;
      const isDmOrGroupCall = Boolean(
        leavingRoomKey &&
          (leavingRoomKey.startsWith('dm-call:') ||
            leavingRoomKey.startsWith('group-call:') ||
            leavingRoomKey.startsWith('voice:dm:') ||
            leavingRoomKey.startsWith('voice:group:')),
      );

      // Collect all known peers in this call so they get an INSTANT `call_leave`/`call_end` signal
      const activePeerIds = new Set<string>();
      if (wireRoom) {
        for (const s of voiceStatesByRoomRef.current[wireRoom] ?? []) {
          if (s.active && s.rune_id && s.rune_id !== selfId) activePeerIds.add(s.rune_id);
        }
      }
      for (const pid of Object.keys(remoteVoiceMediaRef.current)) {
        if (pid && pid !== selfId) activePeerIds.add(pid);
      }
      if (activeDmCallMetaRef.current?.peerRuneId && isHex64(activeDmCallMetaRef.current.peerRuneId)) {
        activePeerIds.add(activeDmCallMetaRef.current.peerRuneId);
      }
      const peerList = Array.from(activePeerIds).filter((id) => isHex64(id));
      const peerStillInRoom =
        wireRoom != null &&
        ((voiceStatesByRoomRef.current[wireRoom] ?? []).some(
          (s) => s.active && s.rune_id !== selfId,
        ) ||
          Object.keys(remoteVoiceMediaRef.current).some((id) => id !== selfId));

      if (recentCallTimerRef.current !== null) {
        window.clearTimeout(recentCallTimerRef.current);
        recentCallTimerRef.current = null;
      }

      if (wireRoom && peerList.length > 0) {
        if (opts?.endForAll || !peerStillInRoom) {
          voiceRtcRef.current?.sendCallEnd(peerList, wireRoom, activeCallIdRef.current ?? undefined);
        } else {
          voiceRtcRef.current?.sendCallLeave(peerList, wireRoom, activeCallIdRef.current ?? undefined);
        }
      }

      if (isDmOrGroupCall && leavingRoomKey && wireRoom && !opts?.noBanner && peerStillInRoom) {
        recentCallPeerIdsRef.current = peerList;
        setRecentCallBanner({
          roomKey: leavingRoomKey,
          wireRoomId: wireRoom,
          label: activeVoiceChannelName,
          peerStillInRoom: true,
          expiresAt: Date.now() + 60_000,
        });
        recentCallTimerRef.current = window.setTimeout(() => {
          recentCallTimerRef.current = null;
          finalizePendingDmCallLog();
          recentCallPeerIdsRef.current = [];
          setRecentCallBanner(null);
        }, 60_000);
      } else {
        finalizePendingDmCallLog();
        recentCallPeerIdsRef.current = [];
        setRecentCallBanner(null);
      }

      if (!opts?.silent) {
        playVoiceSound('leave');
      }
      // Pass `skipVoiceStateSync = true` so `stopScreenShare` NEVER races `update_voice_state(active: true)`!
      stopScreenShare(false, true);
      stopCamera();
      stopMusicSessionRef.current();
      setWatchedStreamPeerIds([]);
      remoteVoiceMediaRef.current = {};
      setRemoteVoiceMedia({});
      voiceRtcRef.current?.leaveRoom();
      if (wireRoom) {
        setVoiceStatesByRoom((prev) => {
          const cur = prev[wireRoom];
          if (!cur) return prev;
          return { ...prev, [wireRoom]: cur.filter((s) => s.rune_id !== selfId) };
        });
        if (daemonClient.isConnected()) {
          void daemonClient
            .sendCommand({ type: 'leave_voice', room_id: wireRoom }, { silent: true })
            .catch(() => {});
        }
      }
      setJoinedVoiceChannelId(null);
      setOutgoingCall(null);
      setVoiceViewMode('chat');
    },
    [
      activeVoiceChannelName,
      finalizePendingDmCallLog,
      joinedVoiceChannelId,
      stopCamera,
      stopScreenShare,
      toWireVoiceRoomId,
    ],
  );

  useEffect(() => {
    leaveActiveVoiceRoomRef.current = leaveActiveVoiceRoom;
  }, [leaveActiveVoiceRoom]);

  // Guarantee automatic clean voice/call exit when closing window, tab, or WebView (`Cmd+Q` / X / reload)
  useEffect(() => {
    const handleAppExitCleanup = () => {
      const leavingRoomKey = joinedVoiceChannelIdRef.current;
      const pendingOut = outgoingCallRef.current;
      if (!leavingRoomKey && !pendingOut) return;

      const cfg = daemonClient.getConfig();
      const canPost = daemonClient.isConnected() && Boolean(cfg.baseUrl && cfg.token);

      if (pendingOut && canPost) {
        const cancelPayload = JSON.stringify({
          kind: 'call_cancel',
          callId: pendingOut.callId,
          senderName: currentUserRef.current.displayName,
        });
        for (const tid of pendingOut.targetIds) {
          if (!isHex64(tid)) continue;
          try {
            void fetch(`${cfg.baseUrl.replace(/\/+$/, '')}/v1/command`, {
              method: 'POST',
              keepalive: true,
              headers: {
                Authorization: `Bearer ${cfg.token}`,
                'Content-Type': 'application/json',
              },
              body: JSON.stringify({
                type: 'send_call_signal',
                room_id: pendingOut.wireRoomId,
                target: tid,
                signal_json: cancelPayload,
                node: null,
              }),
            }).catch(() => {});
          } catch {
            // Ignore unload fetch errors.
          }
        }
      }

      if (leavingRoomKey) {
        const wireRoom = toWireVoiceRoomId(leavingRoomKey);
        const selfId = currentUserRef.current.runeId;
        const peerSet = new Set<string>();
        for (const s of voiceStatesByRoomRef.current[wireRoom] ?? []) {
          if (s.active && s.rune_id && s.rune_id !== selfId) peerSet.add(s.rune_id);
        }
        for (const pid of Object.keys(remoteVoiceMediaRef.current)) {
          if (pid && pid !== selfId) peerSet.add(pid);
        }
        if (activeDmCallMetaRef.current?.peerRuneId && isHex64(activeDmCallMetaRef.current.peerRuneId)) {
          peerSet.add(activeDmCallMetaRef.current.peerRuneId);
        }
        if (canPost) {
          const base = cfg.baseUrl.replace(/\/+$/, '');
          const leaveSignal = JSON.stringify({
            kind: 'call_leave',
            callId: activeCallIdRef.current ?? undefined,
          });
          for (const pid of peerSet) {
            if (!isHex64(pid)) continue;
            try {
              void fetch(`${base}/v1/command`, {
                method: 'POST',
                keepalive: true,
                headers: {
                  Authorization: `Bearer ${cfg.token}`,
                  'Content-Type': 'application/json',
                },
                body: JSON.stringify({
                  type: 'send_call_signal',
                  room_id: wireRoom,
                  target: pid,
                  signal_json: leaveSignal,
                  node: null,
                }),
              }).catch(() => {});
            } catch {
              // Ignore unload fetch errors.
            }
          }
          try {
            void fetch(`${base}/v1/voice/leave-active`, {
              method: 'POST',
              keepalive: true,
              headers: {
                Authorization: `Bearer ${cfg.token}`,
                'Content-Type': 'application/json',
              },
              body: '{}',
            }).catch(() => {});
          } catch {
            // Ignore unload fetch errors.
          }
        }
        stopMusicSessionRef.current();
        voiceRtcRef.current?.leaveRoom();
        joinedVoiceChannelIdRef.current = null;
      }
    };

    window.addEventListener('beforeunload', handleAppExitCleanup);
    window.addEventListener('pagehide', handleAppExitCleanup);
    return () => {
      window.removeEventListener('beforeunload', handleAppExitCleanup);
      window.removeEventListener('pagehide', handleAppExitCleanup);
    };
  }, [toWireVoiceRoomId]);

  // ---------------------------------------------------------------------------
  // Rune Plugin System v1 & Host/Listener Audio Stream Sharing (`musicAudio`)
  // ---------------------------------------------------------------------------
  const refreshPlugins = useCallback(async () => {
    try {
      const list = await daemonClient.listPlugins();
      setPlugins(list);
    } catch {
      // Ignore transient daemon disconnect.
    }
  }, []);

  useEffect(() => {
    void refreshPlugins();
  }, [daemonStatus, refreshPlugins]);

  useEffect(() => {
    if (profileOverlaySection === 'plugins') {
      void refreshPlugins();
    }
  }, [profileOverlaySection, refreshPlugins]);

  const youtubePlugin = useMemo(
    () =>
      plugins.find((p) => p.capabilities.includes('audio_resolver:youtube')) ??
      plugins[0] ??
      null,
    [plugins],
  );

  const handleInstallPlugin = useCallback(
    async (pluginId: string) => {
      setPluginBusyId(pluginId);
      setMusicError(null);
      try {
        const updated = await daemonClient.installPlugin(pluginId);
        setPlugins((prev) => {
          const exists = prev.some((p) => p.id === updated.id);
          return exists ? prev.map((p) => (p.id === updated.id ? updated : p)) : [...prev, updated];
        });
        notify(
          locale === 'en'
            ? `Plugin ${updated.engine} installed`
            : `Плагин ${updated.engine} установлен`,
        );
      } catch (err) {
        const msg = err instanceof Error ? err.message : 'Ошибка установки плагина';
        setMusicError(msg);
        notify(msg);
      } finally {
        setPluginBusyId(null);
      }
    },
    [locale, notify],
  );

  const handleUpdatePlugin = useCallback(
    async (pluginId: string) => {
      setPluginBusyId(pluginId);
      try {
        const updated = await daemonClient.updatePlugin(pluginId);
        setPlugins((prev) => prev.map((p) => (p.id === updated.id ? updated : p)));
        notify(
          locale === 'en'
            ? `Plugin ${updated.engine} updated`
            : `Плагин ${updated.engine} обновлён`,
        );
      } catch (err) {
        notify(err instanceof Error ? err.message : 'Ошибка обновления плагина');
      } finally {
        setPluginBusyId(null);
      }
    },
    [locale, notify],
  );

  const handleRemovePlugin = useCallback(
    async (pluginId: string) => {
      setPluginBusyId(pluginId);
      try {
        const updated = await daemonClient.removePlugin(pluginId);
        setPlugins((prev) => prev.map((p) => (p.id === updated.id ? updated : p)));
        notify(
          locale === 'en'
            ? `Plugin ${updated.engine} removed`
            : `Плагин ${updated.engine} удалён`,
        );
      } catch (err) {
        notify(err instanceof Error ? err.message : 'Ошибка удаления плагина');
      } finally {
        setPluginBusyId(null);
      }
    },
    [locale, notify],
  );

  // Sync personal music monitoring volume/mute/output device to BOTH local host player & remote RTC sink
  useEffect(() => {
    musicPlayerRef.current?.setLocalMonitoring(musicVolume, musicMuted, deafened);
    voiceRtcRef.current?.setMusicPlaybackVolume(musicVolume, musicMuted);
  }, [deafened, musicMuted, musicVolume]);

  useEffect(() => {
    musicPlayerRef.current?.setOutputDevice(mediaSettings.audioOutputId);
  }, [mediaSettings.audioOutputId]);

  const publishHostMusicState = useCallback((next: MusicRoomState | null) => {
    localMusicStateRef.current = next;
    setLocalMusicState(next);
    voiceRtcRef.current?.broadcastMusicState(next);
  }, []);

  const stopLocalMusicBroadcast = useCallback(() => {
    const cur = localMusicStateRef.current;
    hostTrackSwitchEpochRef.current += 1;
    if (musicPreloadTimerRef.current !== null) {
      window.clearTimeout(musicPreloadTimerRef.current);
      musicPreloadTimerRef.current = null;
    }
    musicPlayerRef.current?.stop();
    for (const item of hostTrackUrlsRef.current.values()) {
      if (item.isObjectUrl) {
        try {
          URL.revokeObjectURL(item.playUrl);
        } catch {
          // Ignore.
        }
      }
    }
    hostTrackUrlsRef.current.clear();
    if (hostMusicVolBroadcastTimerRef.current !== null) {
      window.clearTimeout(hostMusicVolBroadcastTimerRef.current);
      hostMusicVolBroadcastTimerRef.current = null;
    }
    voiceRtcRef.current?.setMusicStream(null);
    if (cur) {
      voiceRtcRef.current?.broadcastMusicState(null);
    }
    localMusicStateRef.current = null;
    setLocalMusicState(null);
    setMusicError(null);
  }, []);

  const stopMusicSession = useCallback(() => {
    stopLocalMusicBroadcast();
    if (listenedMusicHostIdRef.current) {
      listenedMusicHostIdRef.current = null;
      setListenedMusicHostId(null);
      voiceRtcRef.current?.listenToMusicHost(null);
    }
    remoteMusicSessionsRef.current = {};
    setRemoteMusicSessions({});
  }, [stopLocalMusicBroadcast]);

  useEffect(() => {
    stopMusicSessionRef.current = stopMusicSession;
  }, [stopMusicSession]);

  const handleListenToMusicHost = useCallback(
    (hostPeerId: string | null) => {
      const selfId = currentUserRef.current.runeId;
      const target = hostPeerId && hostPeerId !== selfId ? hostPeerId : null;
      listenedMusicHostIdRef.current = target;
      setListenedMusicHostId(target);
      voiceRtcRef.current?.listenToMusicHost(target);

      if (target) {
        const remote = remoteMusicSessionsRef.current[target];
        if (remote && musicSyncHostVolumeRef.current && typeof remote.hostVolume === 'number') {
          const hv = Math.max(0, Math.min(100, Math.round(remote.hostVolume)));
          setMusicVolume(hv);
          musicVolumeRef.current = hv;
        }
        if (musicMuted) setMusicMuted(false);
        voiceRtcRef.current?.setMusicPlaybackVolume(musicVolumeRef.current, false);
        // Pause local music monitoring if user starts listening to another peer's music
        if (localMusicStateRef.current?.playing) {
          musicPlayerRef.current?.pause();
        }
      }
    },
    [musicMuted],
  );

  const playHostQueueIndexRef = useRef<
    (index: number, queue: MusicTrackMeta[], allowEveryone: boolean) => Promise<void>
  >(async () => {});

  const ensureHostMusicPlayer = useCallback((): RuneMusicPlayer => {
    if (musicPlayerRef.current) return musicPlayerRef.current;
    const player = new RuneMusicPlayer({
      onTimeUpdate: (positionMs, durationSec) => {
        const cur = localMusicStateRef.current;
        if (!cur || !cur.current) return;
        const roundedDur = Math.round(durationSec);
        const durChanged = roundedDur > 0 && cur.current.durationSec !== roundedDur;
        const now = Date.now();
        if (durChanged) {
          const updatedQueue = cur.queue.map((t, i) =>
            i === cur.currentIndex ? { ...t, durationSec: roundedDur } : t,
          );
          const updated: MusicRoomState = {
            ...cur,
            seq: ++musicSeqRef.current,
            positionMs,
            updatedAtMs: now,
            queue: updatedQueue,
            current: { ...cur.current, durationSec: roundedDur },
          };
          lastHostPosSyncRef.current = now;
          publishHostMusicState(updated);
        } else if (now - lastHostPosSyncRef.current >= 1000) {
          lastHostPosSyncRef.current = now;
          const updated: MusicRoomState = {
            ...cur,
            positionMs,
            updatedAtMs: now,
          };
          localMusicStateRef.current = updated;
          voiceRtcRef.current?.updateLocalMusicPosition(positionMs, now);
          setLocalMusicState(updated);
        }
      },
      onPlayStateChange: (playing) => {
        const cur = localMusicStateRef.current;
        if (!cur || !cur.current) return;
        const nowLoading = player.isLoading();
        if (cur.playing === playing && Boolean(cur.loading) === nowLoading) return;
        const updated: MusicRoomState = {
          ...cur,
          seq: ++musicSeqRef.current,
          playing: nowLoading ? false : playing,
          loading: nowLoading,
          positionMs: player.getPositionMs(),
          updatedAtMs: Date.now(),
        };
        publishHostMusicState(updated);
      },
      onBufferingChange: (loading) => {
        const cur = localMusicStateRef.current;
        if (!cur || !cur.current) return;
        if (Boolean(cur.loading) === loading) return;
        const updated: MusicRoomState = {
          ...cur,
          seq: ++musicSeqRef.current,
          loading,
          playing: loading ? false : player.isPlaying(),
          positionMs: player.getPositionMs(),
          updatedAtMs: Date.now(),
        };
        publishHostMusicState(updated);
      },
      onEnded: () => {
        const cur = localMusicStateRef.current;
        if (!cur || cur.queue.length === 0) return;
        // Non-destructive queue: advance index without removing finished tracks!
        const nextIdx = cur.currentIndex + 1;
        if (nextIdx < cur.queue.length) {
          void playHostQueueIndexRef.current(nextIdx, cur.queue, cur.allowEveryoneControl);
        } else {
          // End of playlist: stay paused on last track so queue stays intact!
          publishHostMusicState({
            ...cur,
            seq: ++musicSeqRef.current,
            playing: false,
            positionMs: cur.current ? cur.current.durationSec * 1000 : 0,
            updatedAtMs: Date.now(),
          });
        }
      },
      onError: (msg) => {
        setMusicError(msg);
        notify(msg);
      },
    });
    player.setLocalMonitoring(musicVolume, musicMuted, deafened);
    player.setOutputDevice(mediaSettingsRef.current.audioOutputId);
    musicPlayerRef.current = player;
    return player;
  }, [deafened, musicMuted, musicVolume, notify, publishHostMusicState]);

  useEffect(() => {
    return () => {
      musicPlayerRef.current?.dispose();
      musicPlayerRef.current = null;
    };
  }, []);

  /** Schedules Priority-1 background preloading of the next track(s) ONLY after active track starts smoothly. */
  const scheduleNextTrackPreload = useCallback((queue: MusicTrackMeta[], currentIndex: number) => {
    if (musicPreloadTimerRef.current !== null) {
      window.clearTimeout(musicPreloadTimerRef.current);
      musicPreloadTimerRef.current = null;
    }
    const player = musicPlayerRef.current;
    if (!player || queue.length <= 1) return;
    musicPreloadTimerRef.current = window.setTimeout(() => {
      musicPreloadTimerRef.current = null;
      if (player.isLoading()) return;
      const latest = localMusicStateRef.current;
      const q = latest?.queue ?? queue;
      const idx = latest ? latest.currentIndex : currentIndex;
      // Pick the first upcoming non-resolving track that isn't already cached (wraps around queue)
      for (let offset = 1; offset <= Math.min(2, q.length - 1); offset += 1) {
        const candidate = q[(idx + offset) % q.length];
        if (!candidate || candidate.resolving || player.hasCached(candidate.id)) continue;
        const entry = hostTrackUrlsRef.current.get(candidate.id);
        if (entry) {
          player.preloadTrack(candidate.id, entry.playUrl);
          break;
        }
      }
    }, 750);
  }, []);

  const playHostQueueIndex = useCallback(
    async (index: number, queue: MusicTrackMeta[], allowEveryone: boolean) => {
      if (index < 0 || index >= queue.length) return;
      const track = queue[index];
      if (track.resolving) return;
      const entry = hostTrackUrlsRef.current.get(track.id);
      if (!entry) {
        setMusicError(
          locale === 'en'
            ? 'Audio source expired — add the track again'
            : 'Источник трека истёк — добавьте трек заново',
        );
        return;
      }
      setMusicError(null);
      if (musicPreloadTimerRef.current !== null) {
        window.clearTimeout(musicPreloadTimerRef.current);
        musicPreloadTimerRef.current = null;
      }
      // If we were listening to a remote peer's stream, unsubscribe cleanly when starting our own!
      if (listenedMusicHostIdRef.current) {
        listenedMusicHostIdRef.current = null;
        setListenedMusicHostId(null);
        voiceRtcRef.current?.listenToMusicHost(null);
      }
      const switchEpoch = ++hostTrackSwitchEpochRef.current;
      const player = ensureHostMusicPlayer();
      const isInstantHit = player.hasCached(track.id);

      // Optimistic instant track switch: UI & listeners update in < 30 ms over P2P DataChannel!
      // While loading (not yet cached), `playing: false, loading: true` prevents fake progress ticking!
      publishHostMusicState({
        seq: ++musicSeqRef.current,
        hostPeerId: currentUserRef.current.runeId,
        hostDisplayName: currentUserRef.current.displayName,
        allowEveryoneControl: allowEveryone,
        hostVolume: musicVolumeRef.current,
        playing: isInstantHit,
        loading: !isInstantHit,
        positionMs: 0,
        updatedAtMs: Date.now(),
        current: track,
        queue,
        currentIndex: index,
      });

      try {
        const outboundStream = await player.loadAndPlay(entry.playUrl, {
          trackId: track.id,
          isObjectUrl: entry.isObjectUrl,
        });
        if (hostTrackSwitchEpochRef.current !== switchEpoch) return;
        voiceRtcRef.current?.setMusicStream(outboundStream);
        const latest = localMusicStateRef.current;
        const latestQueue = latest?.queue ?? queue;
        const latestIdx = latestQueue.findIndex((t) => t.id === track.id);
        const finalIdx = latestIdx >= 0 ? latestIdx : index;
        const actualDur = player.getDurationSec();
        const finalTrack =
          actualDur > 0 && actualDur !== track.durationSec
            ? { ...track, durationSec: actualDur }
            : track;
        const syncedQueue =
          finalTrack !== track
            ? latestQueue.map((t) => (t.id === track.id ? finalTrack : t))
            : latestQueue;
        const nextState: MusicRoomState = {
          seq: ++musicSeqRef.current,
          hostPeerId: currentUserRef.current.runeId,
          hostDisplayName: currentUserRef.current.displayName,
          allowEveryoneControl: latest?.allowEveryoneControl ?? allowEveryone,
          hostVolume: musicVolumeRef.current,
          playing: player.isPlaying(),
          loading: player.isLoading(),
          positionMs: player.getPositionMs(),
          updatedAtMs: Date.now(),
          current: finalTrack,
          queue: syncedQueue,
          currentIndex: finalIdx,
        };
        publishHostMusicState(nextState);
        if (!player.isLoading()) {
          scheduleNextTrackPreload(syncedQueue, finalIdx);
        }
      } catch (err) {
        if (hostTrackSwitchEpochRef.current !== switchEpoch) return;
        const msg =
          err instanceof Error ? err.message : 'Не удалось запустить воспроизведение аудиотрека';
        setMusicError(msg);
        notify(msg);
        const latest = localMusicStateRef.current;
        if (latest) {
          publishHostMusicState({
            ...latest,
            seq: ++musicSeqRef.current,
            playing: false,
            loading: false,
            updatedAtMs: Date.now(),
          });
        }
      }
    },
    [ensureHostMusicPlayer, locale, notify, publishHostMusicState, scheduleNextTrackPreload],
  );

  useEffect(() => {
    playHostQueueIndexRef.current = playHostQueueIndex;
  }, [playHostQueueIndex]);

  const enqueueResolvedOnHost = useCallback(
    async (track: MusicTrackMeta, playUrl: string, isObjectUrl: boolean) => {
      hostTrackUrlsRef.current.set(track.id, { playUrl, isObjectUrl });
      const cur = localMusicStateRef.current;
      if (!cur || cur.queue.length === 0) {
        await playHostQueueIndex(0, [track], musicAllowEveryonePrefRef.current);
      } else {
        const nextQueue = [...cur.queue, track];
        const updated: MusicRoomState = {
          ...cur,
          seq: ++musicSeqRef.current,
          updatedAtMs: Date.now(),
          queue: nextQueue,
        };
        publishHostMusicState(updated);
        scheduleNextTrackPreload(nextQueue, cur.currentIndex);
      }
    },
    [playHostQueueIndex, publishHostMusicState, scheduleNextTrackPreload],
  );

  const handleAddLocalAudioFiles = useCallback(
    async (files: File[]) => {
      if (files.length === 0) return;
      ensureHostMusicPlayer().prime();
      setMusicError(null);
      for (const file of files) {
        const blobUrl = URL.createObjectURL(file);
        const cleanTitle = file.name.replace(/\.[^.]+$/, '') || file.name;
        const track: MusicTrackMeta = {
          id: `loc-${Date.now()}-${Math.random().toString(16).slice(2, 7)}`,
          title: cleanTitle,
          author: currentUserRef.current.displayName,
          durationSec: 0,
          source: 'local',
          addedByName: currentUserRef.current.displayName,
        };
        await enqueueResolvedOnHost(track, blobUrl, true);
      }
    },
    [enqueueResolvedOnHost],
  );

  const resolveAndEnqueueYoutubeOnHost = useCallback(
    async (rawUrl: string, requesterName?: string) => {
      // Prime & unlock AudioContext synchronously inside the user click gesture before async yt-dlp resolve!
      ensureHostMusicPlayer().prime();
      setMusicError(null);
      const pendingId = `pending-${Date.now()}-${Math.random().toString(16).slice(2, 6)}`;
      let optimisticTitle = rawUrl.trim();
      try {
        const u = new URL(rawUrl.trim());
        const vid =
          u.searchParams.get('v') ||
          (u.hostname.includes('youtu.be') ? u.pathname.replace(/^\/+/, '').split('/')[0] : '');
        optimisticTitle = vid ? `YouTube · ${vid}` : `${u.hostname}${u.pathname.slice(0, 28)}`;
      } catch {
        optimisticTitle = rawUrl.trim().slice(0, 40) || 'YouTube';
      }

      const placeholder: MusicTrackMeta = {
        id: pendingId,
        title: optimisticTitle,
        author: locale === 'en' ? 'Loading…' : 'Загрузка…',
        durationSec: 0,
        source: 'youtube',
        sourceUrl: rawUrl.trim(),
        addedByName: requesterName ?? currentUserRef.current.displayName,
        resolving: true,
      };

      // Optimistic non-blocking insertion: appears in queue immediately and never blocks new additions
      const existing = localMusicStateRef.current;
      if (!existing) {
        publishHostMusicState({
          seq: ++musicSeqRef.current,
          hostPeerId: currentUserRef.current.runeId,
          hostDisplayName: currentUserRef.current.displayName,
          allowEveryoneControl: musicAllowEveryonePrefRef.current,
          hostVolume: musicVolumeRef.current,
          playing: false,
          positionMs: 0,
          updatedAtMs: Date.now(),
          current: null,
          queue: [placeholder],
          currentIndex: -1,
        });
      } else {
        publishHostMusicState({
          ...existing,
          seq: ++musicSeqRef.current,
          updatedAtMs: Date.now(),
          queue: [...existing.queue, placeholder],
        });
      }

      try {
        const resolved = await daemonClient.resolveAudioUrl(rawUrl);
        const playUrl = daemonClient.resolveAudioProxyFullUrl(resolved.proxy_path);
        const track: MusicTrackMeta = {
          id: `${resolved.track_id}-${Math.random().toString(16).slice(2, 5)}`,
          title: resolved.title,
          author: resolved.author,
          durationSec: resolved.duration_sec,
          source: 'youtube',
          thumbnailUrl: resolved.thumbnail_url,
          sourceUrl: resolved.source_url,
          addedByName: requesterName ?? currentUserRef.current.displayName,
        };
        hostTrackUrlsRef.current.set(track.id, { playUrl, isObjectUrl: false });

        const latest = localMusicStateRef.current;
        if (!latest) {
          await playHostQueueIndex(0, [track], musicAllowEveryonePrefRef.current);
          return;
        }
        const pendingIdx = latest.queue.findIndex((t) => t.id === pendingId);
        if (pendingIdx < 0) {
          // User already removed this pending track while it was resolving.
          hostTrackUrlsRef.current.delete(track.id);
          return;
        }
        const nextQueue = latest.queue.map((t, i) => (i === pendingIdx ? track : t));
        const shouldAutoPlay = !latest.current || latest.currentIndex < 0;
        if (shouldAutoPlay) {
          await playHostQueueIndex(pendingIdx, nextQueue, latest.allowEveryoneControl);
        } else {
          publishHostMusicState({
            ...latest,
            seq: ++musicSeqRef.current,
            updatedAtMs: Date.now(),
            queue: nextQueue,
          });
          scheduleNextTrackPreload(nextQueue, latest.currentIndex);
        }
      } catch (err) {
        const msg = err instanceof Error ? err.message : 'Не удалось загрузить трек с YouTube';
        const cleanMsg = msg.replace(/^PLUGIN_NOT_INSTALLED:\s*/i, '');
        setMusicError(cleanMsg);
        notify(cleanMsg);
        const latest = localMusicStateRef.current;
        if (latest) {
          const nextQueue = latest.queue.filter((t) => t.id !== pendingId);
          if (nextQueue.length === 0) {
            stopLocalMusicBroadcast();
          } else {
            const removedIdx = latest.queue.findIndex((t) => t.id === pendingId);
            const nextCurIdx =
              removedIdx >= 0 && removedIdx < latest.currentIndex
                ? latest.currentIndex - 1
                : latest.currentIndex;
            publishHostMusicState({
              ...latest,
              seq: ++musicSeqRef.current,
              updatedAtMs: Date.now(),
              queue: nextQueue,
              currentIndex: nextCurIdx,
              current: nextCurIdx >= 0 ? (nextQueue[nextCurIdx] ?? null) : null,
            });
          }
        }
      }
    },
    [locale, notify, playHostQueueIndex, publishHostMusicState, stopLocalMusicBroadcast],
  );

  const handleAddMusicUrl = useCallback(
    (hostPeerId: string, rawUrl: string) => {
      const selfId = currentUserRef.current.runeId;
      if (hostPeerId && hostPeerId !== selfId) {
        const remote = remoteMusicSessionsRef.current[hostPeerId];
        if (!remote?.allowEveryoneControl) {
          notify(
            locale === 'en'
              ? 'Only the host can add tracks to this stream'
              : 'Добавлять треки в эту трансляцию может только её хост',
          );
          return;
        }
        voiceRtcRef.current?.sendMusicCommand(hostPeerId, {
          action: 'enqueue_url',
          url: rawUrl,
          requesterName: currentUserRef.current.displayName,
        });
        notify(locale === 'en' ? 'Track sent to host queue' : 'Ссылка отправлена в очередь хоста');
        return;
      }
      void resolveAndEnqueueYoutubeOnHost(rawUrl);
    },
    [locale, notify, resolveAndEnqueueYoutubeOnHost],
  );

  const executeHostMusicCommand = useCallback(
    (cmd: MusicControlCommand) => {
      const cur = localMusicStateRef.current;
      if (!cur) {
        if (cmd.action === 'enqueue_url') {
          void resolveAndEnqueueYoutubeOnHost(cmd.url, cmd.requesterName);
        }
        return;
      }
      const player = musicPlayerRef.current;

      if (cmd.action === 'toggle_play') {
        if (!player || !cur.current) return;
        if (cur.loading) {
          if (player.isPausedPending()) {
            void player.play();
          } else {
            player.pause();
            publishHostMusicState({
              ...cur,
              seq: ++musicSeqRef.current,
              playing: false,
              loading: false,
              positionMs: player.getPositionMs(),
              updatedAtMs: Date.now(),
            });
          }
          return;
        }
        if (cur.playing) {
          player.pause();
          publishHostMusicState({
            ...cur,
            seq: ++musicSeqRef.current,
            playing: false,
            loading: false,
            positionMs: player.getPositionMs(),
            updatedAtMs: Date.now(),
          });
        } else {
          void player.play().then(() => {
            const latest = localMusicStateRef.current;
            if (!latest) return;
            publishHostMusicState({
              ...latest,
              seq: ++musicSeqRef.current,
              playing: player.isPlaying(),
              loading: player.isLoading(),
              positionMs: player.getPositionMs(),
              updatedAtMs: Date.now(),
            });
          });
        }
        return;
      }
      if (cmd.action === 'seek') {
        if (!player || !cur.current) return;
        player.seek(cmd.positionMs / 1000);
        publishHostMusicState({
          ...cur,
          seq: ++musicSeqRef.current,
          positionMs: Math.max(0, cmd.positionMs),
          updatedAtMs: Date.now(),
        });
        return;
      }
      if (cmd.action === 'next') {
        if (cur.queue.length === 0) return;
        const nextIdx = (cur.currentIndex + 1) % cur.queue.length;
        void playHostQueueIndex(nextIdx, cur.queue, cur.allowEveryoneControl);
        return;
      }
      if (cmd.action === 'previous') {
        if (player && player.getPositionMs() > 3500) {
          player.seek(0);
          publishHostMusicState({
            ...cur,
            seq: ++musicSeqRef.current,
            positionMs: 0,
            updatedAtMs: Date.now(),
          });
          return;
        }
        if (cur.queue.length > 1) {
          const prevIdx = (cur.currentIndex - 1 + cur.queue.length) % cur.queue.length;
          void playHostQueueIndex(prevIdx, cur.queue, cur.allowEveryoneControl);
        } else if (player) {
          player.seek(0);
          publishHostMusicState({
            ...cur,
            seq: ++musicSeqRef.current,
            positionMs: 0,
            updatedAtMs: Date.now(),
          });
        }
        return;
      }
      if (cmd.action === 'stop') {
        stopLocalMusicBroadcast();
        return;
      }
      if (cmd.action === 'remove_queue') {
        const rmIdx = cur.queue.findIndex((t) => t.id === cmd.trackId);
        if (rmIdx < 0) return;
        const removed = hostTrackUrlsRef.current.get(cmd.trackId);
        if (removed?.isObjectUrl) {
          try {
            URL.revokeObjectURL(removed.playUrl);
          } catch {
            // Ignore.
          }
        }
        hostTrackUrlsRef.current.delete(cmd.trackId);
        musicPlayerRef.current?.evictCache(cmd.trackId);
        const nextQueue = cur.queue.filter((t) => t.id !== cmd.trackId);
        if (nextQueue.length === 0) {
          stopLocalMusicBroadcast();
          return;
        }
        if (rmIdx === cur.currentIndex) {
          const nextIdx = Math.min(rmIdx, nextQueue.length - 1);
          void playHostQueueIndex(nextIdx, nextQueue, cur.allowEveryoneControl);
        } else {
          const nextCurrentIndex = rmIdx < cur.currentIndex ? cur.currentIndex - 1 : cur.currentIndex;
          publishHostMusicState({
            ...cur,
            seq: ++musicSeqRef.current,
            updatedAtMs: Date.now(),
            queue: nextQueue,
            currentIndex: nextCurrentIndex,
            current: nextQueue[nextCurrentIndex] ?? null,
          });
        }
        return;
      }
      if (cmd.action === 'reorder_queue') {
        const { fromIndex, toIndex } = cmd;
        if (
          fromIndex < 0 ||
          toIndex < 0 ||
          fromIndex >= cur.queue.length ||
          toIndex >= cur.queue.length ||
          fromIndex === toIndex
        ) {
          return;
        }
        const nextQueue = [...cur.queue];
        const [moved] = nextQueue.splice(fromIndex, 1);
        nextQueue.splice(toIndex, 0, moved);
        let nextCurrentIndex = cur.currentIndex;
        if (cur.currentIndex === fromIndex) {
          nextCurrentIndex = toIndex;
        } else if (fromIndex < cur.currentIndex && toIndex >= cur.currentIndex) {
          nextCurrentIndex = cur.currentIndex - 1;
        } else if (fromIndex > cur.currentIndex && toIndex <= cur.currentIndex) {
          nextCurrentIndex = cur.currentIndex + 1;
        }
        publishHostMusicState({
          ...cur,
          seq: ++musicSeqRef.current,
          updatedAtMs: Date.now(),
          queue: nextQueue,
          currentIndex: nextCurrentIndex,
          current: nextQueue[nextCurrentIndex] ?? cur.current,
        });
        return;
      }
      if (cmd.action === 'play_queue_item') {
        const idx = cur.queue.findIndex((t) => t.id === cmd.trackId);
        if (idx < 0) return;
        void playHostQueueIndex(idx, cur.queue, cur.allowEveryoneControl);
        return;
      }
      if (cmd.action === 'enqueue_url') {
        void resolveAndEnqueueYoutubeOnHost(cmd.url, cmd.requesterName);
      }
    },
    [playHostQueueIndex, publishHostMusicState, resolveAndEnqueueYoutubeOnHost, stopLocalMusicBroadcast],
  );

  const sendOrExecMusicCmd = useCallback(
    (hostPeerId: string, cmd: MusicControlCommand) => {
      const selfId = currentUserRef.current.runeId;
      if (!hostPeerId || hostPeerId === selfId) {
        executeHostMusicCommand(cmd);
        return;
      }
      const remote = remoteMusicSessionsRef.current[hostPeerId];
      if (remote && remote.allowEveryoneControl && cmd.action !== 'stop') {
        voiceRtcRef.current?.sendMusicCommand(hostPeerId, cmd);
      }
    },
    [executeHostMusicCommand],
  );

  const handleToggleAllowEveryoneMusic = useCallback(() => {
    const cur = localMusicStateRef.current;
    if (!cur) {
      setMusicAllowEveryonePref((v) => !v);
      return;
    }
    const nextAllow = !cur.allowEveryoneControl;
    setMusicAllowEveryonePref(nextAllow);
    publishHostMusicState({
      ...cur,
      seq: ++musicSeqRef.current,
      allowEveryoneControl: nextAllow,
      updatedAtMs: Date.now(),
    });
  }, [publishHostMusicState]);

  const handleSetMusicVolume = useCallback(
    (vol: number) => {
      const clamped = Math.max(0, Math.min(100, Math.round(vol)));
      setMusicVolume(clamped);
      musicVolumeRef.current = clamped;
      if (clamped > 0 && musicMuted) setMusicMuted(false);

      if (listenedMusicHostIdRef.current) {
        // Listener manually adjusted volume -> switch off host-volume sync!
        setMusicSyncHostVolume(false);
        return;
      }
      if (localMusicStateRef.current) {
        // Host changed volume -> stream lightweight 38 B `music_vol` over P2P DataChannel (~35ms throttle!)
        localMusicStateRef.current = { ...localMusicStateRef.current, hostVolume: clamped };
        const now = Date.now();
        const sendVolNow = () => {
          lastHostVolSentAtRef.current = Date.now();
          voiceRtcRef.current?.broadcastMusicVolume(musicVolumeRef.current);
        };
        if (now - lastHostVolSentAtRef.current >= 35) {
          if (hostMusicVolBroadcastTimerRef.current !== null) {
            window.clearTimeout(hostMusicVolBroadcastTimerRef.current);
            hostMusicVolBroadcastTimerRef.current = null;
          }
          sendVolNow();
        } else {
          if (hostMusicVolBroadcastTimerRef.current !== null) {
            window.clearTimeout(hostMusicVolBroadcastTimerRef.current);
          }
          hostMusicVolBroadcastTimerRef.current = window.setTimeout(() => {
            hostMusicVolBroadcastTimerRef.current = null;
            if (!localMusicStateRef.current) return;
            sendVolNow();
          }, 35);
        }
      }
    },
    [musicMuted],
  );

  const handleToggleSyncHostVolume = useCallback(() => {
    setMusicSyncHostVolume((prev) => {
      const next = !prev;
      const targetId = listenedMusicHostIdRef.current;
      const remote = targetId ? remoteMusicSessionsRef.current[targetId] : null;
      if (next && remote) {
        const hv = remote.hostVolume ?? 80;
        setMusicVolume(hv);
        musicVolumeRef.current = hv;
        if (hv > 0) setMusicMuted(false);
      }
      return next;
    });
  }, []);

  const getMusicEqBars = useCallback((hostPeerId: string, barCount: number): number[] => {
    const selfId = currentUserRef.current.runeId;
    if (!hostPeerId || hostPeerId === selfId) {
      const cur = localMusicStateRef.current;
      if (!cur?.playing) return new Array<number>(barCount).fill(0);
      return musicPlayerRef.current?.getFrequencyBars(barCount) ?? new Array<number>(barCount).fill(0);
    }
    const remote = remoteMusicSessionsRef.current[hostPeerId];
    if (!remote?.playing || listenedMusicHostIdRef.current !== hostPeerId) {
      return new Array<number>(barCount).fill(0);
    }
    return voiceRtcRef.current?.getRemoteMusicFrequencyBars(barCount) ?? new Array<number>(barCount).fill(0);
  }, []);

  useEffect(() => {
    onMusicStateHandlerRef.current = (senderId, incoming) => {
      const selfId = currentUserRef.current.runeId;
      if (senderId === selfId) return;
      if (!incoming || (!incoming.current && incoming.queue.length === 0)) {
        setRemoteMusicSessions((prev) => {
          if (!prev[senderId]) return prev;
          const next = { ...prev };
          delete next[senderId];
          return next;
        });
        if (listenedMusicHostIdRef.current === senderId) {
          listenedMusicHostIdRef.current = null;
          setListenedMusicHostId(null);
          voiceRtcRef.current?.listenToMusicHost(null);
        }
        return;
      }
      if (incoming.hostPeerId !== senderId) return;
      const prevForSender = remoteMusicSessionsRef.current[senderId];
      if (prevForSender && incoming.seq < prevForSender.seq) return;

      // Normalize older peer payloads lacking `currentIndex` so queue always includes `current`
      let normQueue = Array.isArray(incoming.queue) ? [...incoming.queue] : [];
      let normIndex =
        typeof incoming.currentIndex === 'number' ? incoming.currentIndex : -1;
      if (incoming.current && !normQueue.some((t) => t.id === incoming.current!.id)) {
        normQueue = [incoming.current, ...normQueue];
        normIndex = 0;
      } else if (incoming.current && normIndex < 0) {
        normIndex = normQueue.findIndex((t) => t.id === incoming.current!.id);
      }

      const normalized: MusicRoomState = {
        ...incoming,
        queue: normQueue,
        currentIndex: normIndex,
        hostVolume: typeof incoming.hostVolume === 'number' ? incoming.hostVolume : 80,
        updatedAtMs: Date.now(),
      };

      setRemoteMusicSessions((prev) => ({
        ...prev,
        [senderId]: normalized,
      }));

      if (
        listenedMusicHostIdRef.current === senderId &&
        musicSyncHostVolumeRef.current &&
        typeof normalized.hostVolume === 'number' &&
        Number.isFinite(normalized.hostVolume)
      ) {
        const hv = Math.max(0, Math.min(100, Math.round(normalized.hostVolume)));
        setMusicVolume(hv);
        musicVolumeRef.current = hv;
        voiceRtcRef.current?.setMusicPlaybackVolume(hv, musicMuted);
      }
    };
    onMusicVolumeHandlerRef.current = (senderId, vol) => {
      const clamped = Math.max(0, Math.min(100, Math.round(vol)));
      const prev = remoteMusicSessionsRef.current[senderId];
      if (prev && prev.hostVolume !== clamped) {
        const nextSess = { ...prev, hostVolume: clamped };
        remoteMusicSessionsRef.current = {
          ...remoteMusicSessionsRef.current,
          [senderId]: nextSess,
        };
        setRemoteMusicSessions((curr) =>
          curr[senderId] ? { ...curr, [senderId]: { ...curr[senderId], hostVolume: clamped } } : curr,
        );
      }
      if (listenedMusicHostIdRef.current === senderId && musicSyncHostVolumeRef.current) {
        setMusicVolume(clamped);
        musicVolumeRef.current = clamped;
        voiceRtcRef.current?.setMusicPlaybackVolume(clamped, false);
        if (clamped > 0 && musicMuted) setMusicMuted(false);
      }
    };
    onMusicCommandHandlerRef.current = (senderId, cmd) => {
      const cur = localMusicStateRef.current;
      const selfId = currentUserRef.current.runeId;
      if (!cur) return;
      if (senderId !== selfId && !cur.allowEveryoneControl) return;
      if (cmd.action === 'stop' && senderId !== selfId) return;
      executeHostMusicCommand(cmd);
    };
  }, [executeHostMusicCommand]);

  const handleReconnectRecentCall = useCallback(() => {
    const banner = recentCallBanner;
    if (!banner) return;
    if (recentCallTimerRef.current !== null) {
      window.clearTimeout(recentCallTimerRef.current);
      recentCallTimerRef.current = null;
    }
    setRecentCallBanner(null);
    setVoiceViewMode('room');
    setMobilePane('chat');
    void joinVoiceRoomKey(banner.roomKey);
  }, [joinVoiceRoomKey, recentCallBanner]);

  const handleDismissRecentCall = useCallback(() => {
    const banner = recentCallBannerRef.current;
    if (banner && recentCallPeerIdsRef.current.length > 0) {
      voiceRtcRef.current?.sendCallEnd(
        recentCallPeerIdsRef.current,
        banner.wireRoomId,
        activeCallIdRef.current ?? undefined,
      );
    }
    if (recentCallTimerRef.current !== null) {
      window.clearTimeout(recentCallTimerRef.current);
      recentCallTimerRef.current = null;
    }
    recentCallPeerIdsRef.current = [];
    finalizePendingDmCallLog();
    setRecentCallBanner(null);
  }, [finalizePendingDmCallLog]);

  const handleWatchStream = useCallback((peerId: string) => {
    setWatchedStreamPeerIds((prev) => (prev.includes(peerId) ? prev : [...prev, peerId]));
    voiceRtcRef.current?.watchPeerStream(peerId, true);
  }, []);

  const handleStopWatchingStream = useCallback((peerId: string) => {
    setWatchedStreamPeerIds((prev) => prev.filter((id) => id !== peerId));
    voiceRtcRef.current?.watchPeerStream(peerId, false);
  }, []);

  // Outgoing call ringback tone loop
  useEffect(() => {
    if (!outgoingCall) return;
    playVoiceSound('ring_outgoing');
    const timer = window.setInterval(() => playVoiceSound('ring_outgoing'), 3200);
    return () => window.clearInterval(timer);
  }, [outgoingCall]);

  // Incoming call ringtone loop
  useEffect(() => {
    if (!incomingCallInvite) return;
    const cfg = notificationSettingsRef.current;
    if (!cfg.enabled || !cfg.incomingCalls || !cfg.soundEnabled) return;
    playVoiceSound('ring_incoming');
    const timer = window.setInterval(() => {
      const cur = notificationSettingsRef.current;
      if (cur.enabled && cur.incomingCalls && cur.soundEnabled) {
        playVoiceSound('ring_incoming');
      }
    }, 2600);
    return () => window.clearInterval(timer);
  }, [incomingCallInvite]);

  // Keep peerStillInRoom live during the 60s quick-reconnect window
  useEffect(() => {
    if (!recentCallBanner || joinedVoiceChannelId || !daemonClient.isConnected()) return;
    let cancelled = false;
    const wireRoom = recentCallBanner.wireRoomId;
    const pollRoom = async () => {
      try {
        const evs = await daemonClient.sendCommand(
          { type: 'sync_room_voice_states', room_id: wireRoom, node: null },
          { silent: true, timeoutMs: 4000 },
        );
        if (cancelled) return;
        const rs = evs.find((e) => e.type === 'room_voice_states');
        if (rs && rs.type === 'room_voice_states') {
          const selfId = currentUserRef.current.runeId;
          const stillThere = rs.states.some((s) => s.active && s.rune_id !== selfId);
          if (!stillThere) {
            if (recentCallTimerRef.current !== null) {
              window.clearTimeout(recentCallTimerRef.current);
              recentCallTimerRef.current = null;
            }
            recentCallPeerIdsRef.current = [];
            finalizePendingDmCallLog();
            setRecentCallBanner(null);
          } else {
            setRecentCallBanner((prev) =>
              prev && prev.wireRoomId === wireRoom ? { ...prev, peerStillInRoom: true } : prev,
            );
          }
        }
      } catch {
        // Non-fatal.
      }
    };
    const timer = window.setInterval(() => void pollRoom(), 3000);
    return () => {
      cancelled = true;
      window.clearInterval(timer);
    };
  }, [recentCallBanner?.wireRoomId, joinedVoiceChannelId]);

  const cancelOutgoingCall = useCallback(
    (reason: 'cancelled' | 'missed' = 'cancelled') => {
      const pending = outgoingCallRef.current;
      outgoingCallRef.current = null;
      voiceLifecycleEpochRef.current += 1;
      if (pending) {
        dismissedCallIdsRef.current.add(pending.callId);
        dismissedRoomUntilRef.current.set(pending.wireRoomId, Date.now() + 10_000);
        for (const tid of pending.targetIds) {
          if (isHex64(tid)) {
            voiceRtcRef.current?.sendCallCancel(
              tid,
              pending.wireRoomId,
              currentUserRef.current.displayName,
              pending.callId,
            );
          }
        }
        setIncomingCallInvite((curr) =>
          curr && curr.roomId === pending.wireRoomId ? null : curr,
        );
      }
      const dmCallMeta = activeDmCallMetaRef.current;
      if (dmCallMeta && !dmCallMeta.connectedAtMs && !dmCallMeta.logged) {
        dmCallMeta.logged = true;
        emitDmCallLog(dmCallMeta.dmId, dmCallMeta.peerRuneId, dmCallMeta.privacyLevel, {
          kind: reason === 'missed' ? 'missed' : 'cancelled',
          callerName: dmCallMeta.callerName,
        });
      }
      activeDmCallMetaRef.current = null;
      setOutgoingCall(null);
      setVoiceViewMode('chat');
    },
    [emitDmCallLog],
  );

  const startOutgoingCall = useCallback(
    (params: {
      roomKey: string;
      targetIds: string[];
      targetName: string;
      targetAvatarUrl?: string;
      targetCrystalSeed: string;
      isGroup: boolean;
      dmChat?: DirectChat;
    }) => {
      if (joinedVoiceChannelIdRef.current) {
        leaveActiveVoiceRoom({ silent: true, noBanner: true });
      }
      const wireRoom = toWireVoiceRoomId(params.roomKey);
      const callId = `call-${Date.now()}-${Math.random().toString(16).slice(2, 8)}`;
      activeCallIdRef.current = callId;
      dismissedRoomUntilRef.current.delete(wireRoom);
      if (!params.isGroup && params.dmChat) {
        activeDmCallMetaRef.current = {
          dmId: params.dmChat.id,
          peerRuneId: params.dmChat.peerRuneId ?? params.dmChat.peerId,
          privacyLevel: params.dmChat.chatType,
          callerName: currentUserRef.current.displayName,
          connectedAtMs: null,
          logged: false,
        };
      } else {
        activeDmCallMetaRef.current = null;
      }
      const nextCall: OutgoingCallInfo = {
        callId,
        roomKey: params.roomKey,
        wireRoomId: wireRoom,
        targetIds: params.targetIds,
        targetName: params.targetName,
        targetAvatarUrl: params.targetAvatarUrl,
        targetCrystalSeed: params.targetCrystalSeed,
        isGroup: params.isGroup,
        startedAt: Date.now(),
      };
      outgoingCallRef.current = nextCall;
      setOutgoingCall(nextCall);
      setVoiceViewMode('room');
      setMobilePane('chat');

      const callNodeHints: CallSignalingNodeHint[] = nodesRef.current
        .filter((n) => n.nodeEndpoint && !isLoopbackEndpoint(n.nodeEndpoint) && n.reachable !== false)
        .map((n) => ({
          node_id: n.nodeEndpoint!.node_id,
          api_url: n.nodeEndpoint!.api_url,
          relay_url: n.nodeEndpoint!.relay_url,
          direct_addrs: n.nodeEndpoint!.direct_addrs,
        }));
      for (const tid of params.targetIds) {
        if (isHex64(tid)) {
          voiceRtcRef.current?.sendCallInvite(tid, {
            callId,
            roomId: wireRoom,
            roomLabel: params.isGroup ? params.targetName : currentUserRef.current.displayName,
            senderName: currentUserRef.current.displayName,
            callType: params.isGroup ? 'group' : 'dm',
            senderNodes: callNodeHints,
          });
        }
      }
      if (params.targetIds.filter((id) => isHex64(id)).length === 0) {
        notify(
          locale === 'en'
            ? `Calling ${params.targetName}…`
            : `Вызов: ${params.targetName}…`,
        );
      }
    },
    [leaveActiveVoiceRoom, locale, notify, toWireVoiceRoomId],
  );

  // Re-send ring invite periodically and time out after 45s if unanswered
  useEffect(() => {
    if (!outgoingCall) return;
    const reRing = window.setInterval(() => {
      const pending = outgoingCallRef.current;
      if (!pending) return;
      if (Date.now() - pending.startedAt >= 45_000) {
        cancelOutgoingCall('missed');
        notify(locale === 'en' ? 'No answer' : 'Нет ответа');
        return;
      }
      const callNodeHints: CallSignalingNodeHint[] = nodesRef.current
        .filter((n) => n.nodeEndpoint && !isLoopbackEndpoint(n.nodeEndpoint) && n.reachable !== false)
        .map((n) => ({
          node_id: n.nodeEndpoint!.node_id,
          api_url: n.nodeEndpoint!.api_url,
          relay_url: n.nodeEndpoint!.relay_url,
          direct_addrs: n.nodeEndpoint!.direct_addrs,
        }));
      for (const tid of pending.targetIds) {
        if (isHex64(tid)) {
          voiceRtcRef.current?.sendCallInvite(tid, {
            callId: pending.callId,
            roomId: pending.wireRoomId,
            roomLabel: pending.isGroup ? pending.targetName : currentUserRef.current.displayName,
            senderName: currentUserRef.current.displayName,
            callType: pending.isGroup ? 'group' : 'dm',
            senderNodes: callNodeHints,
          });
        }
      }
    }, 5000);
    return () => window.clearInterval(reRing);
  }, [outgoingCall, cancelOutgoingCall, locale, notify]);

  const handleToggleChatCall = () => {
    if (!activeCallRoomKey) return;
    if (outgoingCall && outgoingCall.roomKey === activeCallRoomKey) {
      cancelOutgoingCall('cancelled');
      notify(locale === 'en' ? 'Call cancelled' : 'Вызов отменён');
      return;
    }
    if (joinedVoiceChannelId === activeCallRoomKey) {
      leaveActiveVoiceRoom();
      notify(
        locale === 'en'
          ? 'Disconnected — you can reconnect for 60s'
          : 'Вы отключились — можно переподключиться в течение минуты',
      );
      return;
    }
    if (recentCallBanner && recentCallBanner.roomKey === activeCallRoomKey) {
      handleReconnectRecentCall();
      return;
    }
    if (mode === 'dm' && activeDm) {
      const targetId = activeDm.peerRuneId ?? activeDm.peerId;
      startOutgoingCall({
        roomKey: activeCallRoomKey,
        targetIds: targetId ? [targetId] : [],
        targetName: activeDm.peerName,
        targetAvatarUrl: activeDm.peerAvatarUrl,
        targetCrystalSeed: activeDm.peerRuneId || activeDm.peerId,
        isGroup: false,
        dmChat: activeDm,
      });
    } else if (mode === 'group' && activeGroup) {
      const targetIds = activeGroup.members
        .filter((m) => m.id !== 'me')
        .map((m) => m.id);
      startOutgoingCall({
        roomKey: activeCallRoomKey,
        targetIds,
        targetName: activeGroup.localAlias || activeGroup.name,
        targetCrystalSeed: activeGroup.id,
        isGroup: true,
      });
    }
  };

  const handleInviteContactToActiveCall = (contact: Contact) => {
    if (!joinedVoiceChannelId || !contact.runeId || !isHex64(contact.runeId)) return;
    const wireRoom = toWireVoiceRoomId(joinedVoiceChannelId);
    const matchingGuild = guilds.find((g) => g.channels.some((c) => c.id === joinedVoiceChannelId));
    const callNodeHints: CallSignalingNodeHint[] = nodesRef.current
      .filter((n) => n.nodeEndpoint && !isLoopbackEndpoint(n.nodeEndpoint) && n.reachable !== false)
      .map((n) => ({
        node_id: n.nodeEndpoint!.node_id,
        api_url: n.nodeEndpoint!.api_url,
        relay_url: n.nodeEndpoint!.relay_url,
        direct_addrs: n.nodeEndpoint!.direct_addrs,
      }));
    voiceRtcRef.current?.sendCallInvite(contact.runeId, {
      roomId: wireRoom,
      roomLabel: activeVoiceChannelName,
      senderName: currentUser.displayName,
      callType: matchingGuild ? 'guild' : 'dm',
      guildId: matchingGuild?.id,
      channelId: matchingGuild ? joinedVoiceChannelId : undefined,
      senderNodes: callNodeHints,
    });
    notify(
      locale === 'en'
        ? `Invited ${contact.petname || contact.displayName} to call`
        : `Приглашение в звонок отправлено: ${contact.petname || contact.displayName}`,
    );
  };

  const prevVoicePeerIdsRef = useRef<Set<string>>(new Set());
  useEffect(() => {
    if (!joinedVoiceChannelId) {
      prevVoicePeerIdsRef.current = new Set();
      return;
    }
    const currentRemoteIds = new Set(
      voiceStageParticipants.filter((p) => !p.isSelf).map((p) => p.id),
    );
    const prev = prevVoicePeerIdsRef.current;
    let joined = false;
    let left = false;
    for (const id of currentRemoteIds) {
      if (!prev.has(id)) joined = true;
    }
    for (const id of prev) {
      if (!currentRemoteIds.has(id)) left = true;
    }
    if (joined) playVoiceSound('peer_join');
    else if (left) playVoiceSound('peer_leave');
    prevVoicePeerIdsRef.current = currentRemoteIds;
  }, [joinedVoiceChannelId, voiceStageParticipants]);

  const handleToggleDeafen = () => {
    if (!deafened) {
      setMicWasMutedBeforeDeafen(micMuted);
      setDeafened(true);
      setMicMuted(true);
      playVoiceSound('mute');
      syncDaemonVoiceState(true, true, screenSharing);
    } else {
      setDeafened(false);
      setMicMuted(micWasMutedBeforeDeafen);
      playVoiceSound('unmute');
      syncDaemonVoiceState(micWasMutedBeforeDeafen, false, screenSharing);
    }
  };

  const handleToggleMic = () => {
    if (deafened) {
      setDeafened(false);
      setMicMuted(false);
      playVoiceSound('unmute');
      syncDaemonVoiceState(false, false, screenSharing);
    } else {
      const next = !micMuted;
      setMicMuted(next);
      playVoiceSound(next ? 'mute' : 'unmute');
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
    voiceRtcRef.current?.setPeerVolume(peerId, volume);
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

  const handleUpdateNotificationSettings = (patch: Partial<NotificationSettings>) => {
    setNotificationSettings((prev) => {
      const next = { ...prev, ...patch };
      persistClientPrefs({ notificationSettings: next });
      return next;
    });
  };

  const handleUpdateMediaSettings = (patch: Partial<MediaDeviceSettings>) => {
    setMediaSettings((prev) => {
      const next: MediaDeviceSettings = { ...prev, ...patch };
      persistClientPrefs({ mediaSettings: next });
      return next;
    });
  };

  const handleSendWhisper = (
    recipients: WhisperRecipientRef[],
    text: string,
    ttlSecs?: number | null,
  ) => {
    if (!currentScopeId || recipients.length === 0 || !text.trim()) return;
    const encodedBody = encodeRichMessage({
      text,
      whisperTo: recipients,
    });
    const wire = getCurrentWireScope();
    if (daemonClient.isConnected() && wire) {
      const validIds = recipients.map((r) => r.id).filter((id) => isHex64(id));
      if (validIds.length > 0) {
        void daemonClient.sendCommand({
          type: 'send_whisper',
          scope_id: wire.scopeId,
          channel_id: wire.channelId,
          recipients: validIds,
          body: encodedBody,
          ttl_secs: ttlSecs ?? null,
        });
        return;
      }
    }
    const now = formatNowTime();
    const newMsg: ChatMessage = {
      id: `w-${Date.now()}`,
      scopeId: currentScopeId,
      senderId: 'me',
      senderName: currentUser.displayName,
      senderAvatarUrl: currentUser.avatarUrl,
      body: text,
      createdAt: now,
      privacyLevel: 'shadow',
      whisperTo: recipients,
      expiresAtMs: ttlSecs ? Date.now() + ttlSecs * 1000 : undefined,
    };
    setMessagesByScope((prev) => ({
      ...prev,
      [currentScopeId]: [...(prev[currentScopeId] ?? []), newMsg],
    }));
    setFreshMessageId(newMsg.id);
  };

  const handleSendVoiceNote = async (
    note: VoiceNote,
    privacyLevel: PrivacyLevel,
    ttlSecs?: number | null,
  ) => {
    let finalNote = note;
    // Upload long voice notes (> 40 KB) as encrypted blobs so they never hit inline limits!
    if (
      note.audioDataUrl &&
      note.audioDataUrl.length > 52_000 &&
      privacyLevel === 'common' &&
      daemonClient.isConnected()
    ) {
      try {
        const mimeMatch = /^data:([^;,]+)/i.exec(note.audioDataUrl);
        const actualMime = mimeMatch?.[1]?.toLowerCase() || 'audio/wav';
        const ext = actualMime.includes('wav')
          ? 'wav'
          : actualMime.includes('mp4')
            ? 'm4a'
            : actualMime.includes('ogg')
              ? 'ogg'
              : 'webm';
        const b64 = dataUrlToBase64(note.audioDataUrl);
        const evs = await daemonClient.sendCommand({
          type: 'upload_file_blob',
          node: getPrimaryNodeEndpoint(),
          guild_id:
            mode === 'guild' && activeGuild && isHex64(activeGuild.id) ? activeGuild.id : null,
          filename: `${note.id}.${ext}`,
          mime_type: actualMime,
          data_b64: b64,
          p2p_only: false,
        });
        const upEv = evs.find((e) => e.type === 'file_blob_uploaded');
        if (upEv && upEv.type === 'file_blob_uploaded') {
          finalNote = {
            id: note.id,
            durationSec: note.durationSec,
            bars: note.bars,
            audioBlobRefJson: upEv.blob_ref_json,
          };
        }
      } catch {
        // Fallback to inline voice data if blob upload fails.
      }
    }
    handleSendMessage('', privacyLevel, undefined, undefined, finalNote, ttlSecs);
  };

  const handleResolveAttachmentUrl = useCallback(
    async (
      attachment: { id: string; dataUrl?: string; blobRefJson?: string; mimeType?: string },
      senderId: string,
    ): Promise<string | null> => {
      if (attachment.dataUrl) return attachment.dataUrl;
      const cacheKey = attachment.blobRefJson || attachment.id;
      const cached = resolvedMediaCacheRef.current.get(cacheKey);
      if (cached) return cached;
      if (!attachment.blobRefJson || !daemonClient.isConnected()) return null;
      try {
        const peerOwner = senderId !== 'me' && isHex64(senderId) ? senderId : null;
        const evs = await daemonClient.sendCommand({
          type: 'download_file_blob',
          blob_ref_json: attachment.blobRefJson,
          peer_owner: peerOwner,
        });
        const dl = evs.find((e) => e.type === 'file_blob_downloaded');
        if (!dl || dl.type !== 'file_blob_downloaded') return null;
        const binary = window.atob(dl.data_b64);
        const bytes = new Uint8Array(binary.length);
        for (let i = 0; i < binary.length; i += 1) bytes[i] = binary.charCodeAt(i);
        // Sniff audio container magic bytes so MP4/AAC recordings from macOS WKWebView
        // never fail decoding if metadata previously labeled them `audio/webm`.
        let resolvedMime = dl.mime_type || attachment.mimeType || 'application/octet-stream';
        if (bytes.length >= 12) {
          if (
            bytes[0] === 0x52 &&
            bytes[1] === 0x49 &&
            bytes[2] === 0x46 &&
            bytes[3] === 0x46 &&
            bytes[8] === 0x57 &&
            bytes[9] === 0x41 &&
            bytes[10] === 0x56 &&
            bytes[11] === 0x45
          ) {
            // RIFF WAVE (Studio PCM WAV)
            resolvedMime = 'audio/wav';
          } else if (
            bytes[4] === 0x66 &&
            bytes[5] === 0x74 &&
            bytes[6] === 0x79 &&
            bytes[7] === 0x70
          ) {
            // ISO BMFF (`ftyp`): MP4 / M4A container
            if (resolvedMime.startsWith('audio/') || resolvedMime === 'application/octet-stream') {
              resolvedMime = 'audio/mp4';
            }
          } else if (
            bytes[0] === 0x1a &&
            bytes[1] === 0x45 &&
            bytes[2] === 0xdf &&
            bytes[3] === 0xa3
          ) {
            if (resolvedMime.startsWith('audio/') || resolvedMime === 'application/octet-stream') {
              resolvedMime = 'audio/webm';
            }
          } else if (
            bytes[0] === 0x4f &&
            bytes[1] === 0x67 &&
            bytes[2] === 0x67 &&
            bytes[3] === 0x53
          ) {
            resolvedMime = 'audio/ogg';
          }
        }
        const blob = new Blob([bytes], { type: resolvedMime });
        const objectUrl = URL.createObjectURL(blob);
        // Bounded LRU cache (max 120 entries) so ObjectURLs never leak RAM on long sessions.
        const mediaCache = resolvedMediaCacheRef.current;
        if (mediaCache.size >= 120) {
          const oldestKey = mediaCache.keys().next().value;
          if (oldestKey !== undefined) {
            const oldestUrl = mediaCache.get(oldestKey);
            mediaCache.delete(oldestKey);
            if (oldestUrl && oldestUrl.startsWith('blob:')) {
              URL.revokeObjectURL(oldestUrl);
            }
          }
        }
        mediaCache.set(cacheKey, objectUrl);
        return objectUrl;
      } catch {
        return null;
      }
    },
    [],
  );

  const handleRenameDmChat = (chat: DirectChat) => {
    const currentLabel = chat.localAlias || chat.title || '';
    openPromptModal({
      title: locale === 'en' ? 'Rename chat' : 'Переименовать чат',
      placeholder:
        locale === 'en' ? 'Enter a new chat name…' : 'Введите новое название чата…',
      defaultValue: currentLabel,
      confirmLabel: locale === 'en' ? 'Save' : 'Сохранить',
      allowEmpty: true,
      onSubmit: (next) => {
        const alias = next.trim() || null;
        if (daemonClient.isConnected()) {
          void (async () => {
            let realId: string | null = isUuid(chat.id) ? chat.id : null;
            if (!realId) {
              const pending = pendingDmCreateRef.current.get(chat.id);
              if (pending) realId = await pending;
            }
            if (realId && isUuid(realId)) {
              await daemonClient.sendCommand({
                type: 'rename_local',
                item: { kind: 'dm_chat', chat_id: realId },
                alias,
              });
            }
          })();
        }
        setDmChats((prev) =>
          prev.map((c) =>
            c.id === chat.id ? { ...c, localAlias: alias ?? undefined } : c,
          ),
        );
        notify(locale === 'en' ? 'Chat renamed' : 'Название чата сохранено');
      },
    });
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
    return home ?? null;
  };

  const resolveNodeEndpoint = (selectedNodeId?: string): NodeEndpointWire | null => {
    if (selectedNodeId) {
      const picked = nodes.find((n) => n.id === selectedNodeId)?.nodeEndpoint;
      if (picked) return picked;
    }
    return getPrimaryNodeEndpoint();
  };

  const dispatchOptimisticSend = useCallback(
    async (
      tempId: string,
      meta: {
        scopeKey: string;
        bodyText: string;
        payloadBody: string;
        mode: ActiveChatMode;
        privacyLevel: PrivacyLevel;
        guildId?: string;
        channelId?: string;
        dmId?: string;
        peerRuneId?: string;
        groupId?: string;
        voiceNote?: VoiceNote;
        attachment?: MessageAttachment;
        ttlSecs?: number | null;
      },
    ) => {
      const markFailed = (reason: string) => {
        setMessagesByScope((prev) => {
          const list = prev[meta.scopeKey];
          if (!list) return prev;
          return {
            ...prev,
            [meta.scopeKey]: list.map((m) =>
              m.id === tempId
                ? { ...m, deliveryState: 'failed', deliveryError: reason }
                : m,
            ),
          };
        });
      };

      const markConfirmed = (realMsgId?: string) => {
        pendingSendPayloadsRef.current.delete(tempId);
        setMessagesByScope((prev) => {
          const list = prev[meta.scopeKey];
          if (!list) return prev;
          if (realMsgId && list.some((m) => m.id === realMsgId && m.id !== tempId)) {
            return {
              ...prev,
              [meta.scopeKey]: list.filter((m) => m.id !== tempId),
            };
          }
          return {
            ...prev,
            [meta.scopeKey]: list.map((m) =>
              m.id === tempId
                ? {
                    ...m,
                    id: realMsgId || m.id,
                    deliveryState: undefined,
                    deliveryError: undefined,
                    receiptStatus: m.receiptStatus ?? 'sent',
                  }
                : m,
            ),
          };
        });
      };

      try {
        let evs: DaemonEvent[] = [];
        if (meta.mode === 'guild' && meta.guildId && meta.channelId) {
          evs = await daemonClient.sendCommand(
            {
              type: 'send_guild_message',
              guild_id: meta.guildId,
              channel_id: meta.channelId,
              body: meta.payloadBody,
              reply_to: null,
              mentions: [],
              voice_meta: meta.voiceNote
                ? { duration_ms: meta.voiceNote.durationSec * 1000, waveform: meta.voiceNote.bars }
                : null,
              link_preview: null,
              ttl_secs: meta.ttlSecs ?? null,
            },
            { silent: true },
          );
        } else if (meta.mode === 'dm' && meta.dmId && meta.peerRuneId) {
          let resolvedChatId: string | null = isUuid(meta.dmId) ? meta.dmId : null;
          if (!resolvedChatId) {
            const pending = pendingDmCreateRef.current.get(meta.dmId);
            if (pending) {
              resolvedChatId = await pending;
              if (resolvedChatId && isUuid(resolvedChatId)) {
                migratePendingDmScope(meta.dmId, resolvedChatId);
                meta.dmId = resolvedChatId;
                meta.scopeKey = resolvedChatId;
              }
            }
          }
          evs = await daemonClient.sendCommand(
            {
              type: 'send_direct_message',
              peer: meta.peerRuneId,
              chat_id: resolvedChatId,
              privacy_level: toWirePrivacy(meta.privacyLevel),
              body: meta.payloadBody,
              reply_to: null,
              large_file_strategy: meta.attachment?.deliveryMode === 'p2p' ? 'P2POnly' : null,
              voice_meta: meta.voiceNote
                ? { duration_ms: meta.voiceNote.durationSec * 1000, waveform: meta.voiceNote.bars }
                : null,
              link_preview: null,
              ttl_secs: meta.ttlSecs ?? null,
            },
            { silent: true },
          );
        } else if (meta.mode === 'group' && meta.groupId) {
          evs = await daemonClient.sendCommand(
            {
              type: 'send_group_message',
              group_id: meta.groupId,
              body: meta.payloadBody,
              ttl_secs: meta.ttlSecs ?? null,
            },
            { silent: true },
          );
        }

        const err = evs.find((e) => e.type === 'error');
        if (err && err.type === 'error') {
          markFailed(err.message || (locale === 'en' ? 'Send failed' : 'Не удалось отправить'));
          return;
        }
        const recv = evs.find((e) => e.type === 'message_received');
        markConfirmed(recv && recv.type === 'message_received' ? recv.msg_id : undefined);
      } catch (e) {
        const msg =
          e instanceof Error
            ? e.message
            : locale === 'en'
              ? 'Network error'
              : 'Ошибка сети';
        markFailed(msg);
      }
    },
    [locale],
  );

  const handleRetryFailedMessage = useCallback(
    (tempId: string) => {
      const meta = pendingSendPayloadsRef.current.get(tempId);
      if (!meta) return;
      setMessagesByScope((prev) => {
        const list = prev[meta.scopeKey];
        if (!list) return prev;
        return {
          ...prev,
          [meta.scopeKey]: list.map((m) =>
            m.id === tempId
              ? { ...m, deliveryState: 'sending', deliveryError: undefined }
              : m,
          ),
        };
      });
      void dispatchOptimisticSend(tempId, meta);
    },
    [dispatchOptimisticSend],
  );

  const handleDismissFailedMessage = useCallback((tempId: string) => {
    const meta = pendingSendPayloadsRef.current.get(tempId);
    pendingSendPayloadsRef.current.delete(tempId);
    setMessagesByScope((prev) => {
      if (meta && prev[meta.scopeKey]) {
        return {
          ...prev,
          [meta.scopeKey]: prev[meta.scopeKey].filter((m) => m.id !== tempId),
        };
      }
      const next: Record<string, ChatMessage[]> = {};
      for (const [k, arr] of Object.entries(prev)) {
        next[k] = arr.filter((m) => m.id !== tempId);
      }
      return next;
    });
  }, []);

  const handleSendMessage = (
    body: string,
    privacyLevel: PrivacyLevel,
    replyTo?: { senderName: string; excerpt: string },
    attachment?: MessageAttachment,
    voiceNote?: VoiceNote,
    ttlSecs?: number | null,
    forumPost?: ForumPostMeta,
  ) => {
    if (!currentScopeId) return;
    const privacyRank = (lvl: PrivacyLevel): number =>
      lvl === 'common' ? 0 : lvl === 'shadow' ? 1 : lvl === 'secret' ? 2 : 3;
    const chatMinPrivacy: PrivacyLevel =
      mode === 'dm' && activeDm
        ? activeDm.chatType
        : mode === 'group' && activeGroup
          ? activeGroup.chatType
          : 'common';
    // Never weaken message privacy below the chat's own level (even when simplified mode is enabled),
    // otherwise daemon monotonic privacy validation (`validate_message_level`) rejects the message!
    const chosenPrivacy: PrivacyLevel = effectiveChatPrivacyModesEnabled
      ? privacyLevel
      : chatMinPrivacy;
    const effectivePrivacy: PrivacyLevel =
      privacyRank(chosenPrivacy) < privacyRank(chatMinPrivacy) ? chatMinPrivacy : chosenPrivacy;
    const now = formatNowTime();
    const expiresAtMs = ttlSecs ? Date.now() + ttlSecs * 1000 : undefined;

    const previewText = voiceNote
      ? t('voiceMessageLabel')
      : attachment
        ? attachment.filename
        : forumPost?.title || body;

    if (daemonClient.isConnected()) {
      const payloadBody = encodeRichMessage({
        text: body,
        replyTo,
        voiceNote,
        attachment,
        forumPost,
      });

      const isValidGuild =
        mode === 'guild' &&
        activeGuild &&
        activeChannel &&
        isHex64(activeGuild.id) &&
        isUuid(activeChannel.id);
      const isValidDm =
        mode === 'dm' && activeDm && activeDm.peerRuneId && isHex64(activeDm.peerRuneId);
      const isValidGroup = mode === 'group' && activeGroup && isHex64(activeGroup.id);

      if (isValidGuild || isValidDm || isValidGroup) {
        const tempId = `pending-${Date.now()}-${Math.random().toString(16).slice(2, 8)}`;
        const optimisticMsg: ChatMessage = {
          id: tempId,
          scopeId: currentScopeId,
          senderId: 'me',
          senderName: currentUser.displayName,
          senderAvatarUrl: currentUser.avatarUrl,
          body,
          createdAt: now,
          privacyLevel: effectivePrivacy,
          deliveryState: 'sending',
          expiresAtMs,
          replyTo,
          attachment,
          voiceNote,
          forumPost,
        };
        // Instant 0ms Telegram/Discord optimistic append!
        setMessagesByScope((prev) => ({
          ...prev,
          [currentScopeId]: [...(prev[currentScopeId] ?? []), optimisticMsg],
        }));
        setFreshMessageId(tempId);

        if (isValidDm && activeDm) {
          setDmChats((prev) =>
            prev.map((c) =>
              c.id === activeDm.id
                ? { ...c, lastMessagePreview: previewText, lastActivity: now }
                : c,
            ),
          );
        } else if (isValidGroup && activeGroup) {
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

        const meta = {
          scopeKey: currentScopeId,
          bodyText: body,
          payloadBody,
          mode,
          privacyLevel: effectivePrivacy,
          guildId: isValidGuild ? activeGuild!.id : undefined,
          channelId: isValidGuild ? activeChannel!.id : undefined,
          dmId: isValidDm ? activeDm!.id : undefined,
          peerRuneId: isValidDm ? activeDm!.peerRuneId : undefined,
          groupId: isValidGroup ? activeGroup!.id : undefined,
          voiceNote,
          attachment,
          ttlSecs: ttlSecs ?? null,
        };
        pendingSendPayloadsRef.current.set(tempId, meta);
        void dispatchOptimisticSend(tempId, meta);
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
      privacyLevel: effectivePrivacy,
      receiptStatus: currentUser.privacySettings.send_read_receipts ? 'delivered' : 'sent',
      expiresAtMs,
      replyTo,
      attachment,
      voiceNote,
      forumPost,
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

    const fwdMeta = {
      senderName: hideOriginalSender ? null : forwardMessage.senderName,
      originalTime: forwardMessage.createdAt,
    };

    if (daemonClient.isConnected()) {
      const encodedBody = encodeRichMessage({
        text: forwardMessage.body,
        forwardedFrom: fwdMeta,
        voiceNote: forwardMessage.voiceNote,
        attachment: forwardMessage.attachment,
      });

      const targetDm = dmChats.find((c) => c.id === targetScopeId);
      const targetGroup = groups.find((g) => g.id === targetScopeId);
      const targetGuild = guilds.find((g) => g.channels.some((ch) => ch.id === targetScopeId));

      if (targetDm && targetDm.peerRuneId && isHex64(targetDm.peerRuneId)) {
        const targetLvl =
          targetDm.chatType === 'super_secret' ? 'super_secret' : targetDm.chatType;
        void daemonClient.sendCommand({
          type: 'send_direct_message',
          peer: targetDm.peerRuneId,
          chat_id: isUuid(targetDm.id) ? targetDm.id : null,
          privacy_level: toWirePrivacy(targetLvl),
          body: encodedBody,
          reply_to: null,
          large_file_strategy: null,
          voice_meta: forwardMessage.voiceNote
            ? {
                duration_ms: forwardMessage.voiceNote.durationSec * 1000,
                waveform: forwardMessage.voiceNote.bars,
              }
            : null,
          link_preview: null,
          ttl_secs: null,
        });
        notify(`${t('toastForwardedTo')} ${targetLabel}`);
        return;
      }

      if (targetGroup && isHex64(targetGroup.id)) {
        void daemonClient.sendCommand({
          type: 'send_group_message',
          group_id: targetGroup.id,
          body: encodedBody,
          ttl_secs: null,
        });
        notify(`${t('toastForwardedTo')} ${targetLabel}`);
        return;
      }

      if (targetGuild && isHex64(targetGuild.id) && isUuid(targetScopeId)) {
        void daemonClient.sendCommand({
          type: 'send_guild_message',
          guild_id: targetGuild.id,
          channel_id: targetScopeId,
          body: encodedBody,
          reply_to: null,
          mentions: [],
          voice_meta: forwardMessage.voiceNote
            ? {
                duration_ms: forwardMessage.voiceNote.durationSec * 1000,
                waveform: forwardMessage.voiceNote.bars,
              }
            : null,
          link_preview: null,
          ttl_secs: null,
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
      receiptStatus: 'sent',
      forwardedFrom: fwdMeta,
    };
    setMessagesByScope((prev) => ({
      ...prev,
      [targetScopeId]: [...(prev[targetScopeId] ?? []), forwarded],
    }));
    notify(`${t('toastForwardedTo')} ${targetLabel}`);
  };

  const uploadAndSendFile = async (
    fileInfo: {
      filename: string;
      sizeBytes: number;
      sizeLabel: string;
      mimeType: string;
      file?: File;
      caption?: string;
    },
    privacyLevel: PrivacyLevel,
    opts?: {
      p2pOnly?: boolean;
      targetNode?: NodeDescriptor;
      deliveryMode?: 'node' | 'p2p' | 'external_node';
    },
  ) => {
    const p2pOnly = opts?.p2pOnly ?? privacyLevel !== 'common';
    const deliveryMode =
      opts?.deliveryMode ?? (p2pOnly ? 'p2p' : 'node');
    const storageNode = p2pOnly
      ? undefined
      : opts?.targetNode?.name ?? activeGuild?.primaryNode ?? nodes.find((n) => n.isHome)?.name;

    let dataUrl: string | undefined;
    let blobRefJson: string | undefined;

    if (fileInfo.file) {
      try {
        const fullDataUrl = await readFileAsDataUrl(fileInfo.file);
        // Only inline tiny files (<= 16 KB) directly in message body; upload anything larger
        // via E2EE `UploadFileBlob` so images and files NEVER hit node inline event size caps!
        if (fileInfo.sizeBytes <= 16 * 1024) {
          dataUrl = fullDataUrl;
        } else if (daemonClient.isConnected()) {
          const b64 = dataUrlToBase64(fullDataUrl);
          const evs = await daemonClient.sendCommand({
            type: 'upload_file_blob',
            node: p2pOnly ? null : (opts?.targetNode?.nodeEndpoint ?? getPrimaryNodeEndpoint()),
            guild_id:
              mode === 'guild' && activeGuild && isHex64(activeGuild.id) ? activeGuild.id : null,
            filename: fileInfo.filename,
            mime_type: fileInfo.mimeType || 'application/octet-stream',
            data_b64: b64,
            p2p_only: p2pOnly,
          });
          const errEv = evs.find((e) => e.type === 'error');
          if (errEv && errEv.type === 'error') {
            return;
          }
          const upEv = evs.find((e) => e.type === 'file_blob_uploaded');
          if (upEv && upEv.type === 'file_blob_uploaded') {
            blobRefJson = upEv.blob_ref_json;
          }
        } else {
          dataUrl = fullDataUrl;
        }
      } catch (err) {
        notify(err instanceof Error ? err.message : 'File upload failed');
        return;
      }
    }

    const attachment: MessageAttachment = {
      id: `att-${Date.now()}`,
      filename: fileInfo.filename,
      sizeLabel: fileInfo.sizeLabel,
      sizeBytes: fileInfo.sizeBytes,
      mimeType: fileInfo.mimeType,
      deliveryMode,
      storageNode,
      dataUrl,
      blobRefJson,
    };

    handleSendMessage(fileInfo.caption ?? '', privacyLevel, undefined, attachment);
    notify(
      p2pOnly
        ? t('toastFileP2p')
        : storageNode
          ? `${t('toastFileStoredOn')} ${storageNode}`
          : t('toastFileSentNode'),
    );
  };

  const handlePickFile = (
    fileInfo: {
      filename: string;
      sizeBytes: number;
      sizeLabel: string;
      mimeType: string;
      file?: File;
      caption?: string;
    },
    privacyLevel: PrivacyLevel,
  ) => {
    const sizeMb = fileInfo.sizeBytes / (1024 * 1024);
    if (sizeMb > homeNodeLimitMb && privacyLevel === 'common') {
      setPendingLargeFile({ ...fileInfo, sizeMb, privacyLevel });
      return;
    }
    void uploadAndSendFile(fileInfo, privacyLevel);
  };

  const handleConfirmLargeFile = (
    strategy: LargeFileStrategyChoice,
    selectedNode?: NodeDescriptor,
  ) => {
    if (!pendingLargeFile) return;
    const picked = pendingLargeFile;
    setPendingLargeFile(null);
    const chosenNode =
      strategy === 'manual_node'
        ? selectedNode
        : strategy === 'auto_public_node'
          ? nodes.find((n) => n.maxBlobMb >= picked.sizeMb) ?? nodes[0]
          : undefined;
    void uploadAndSendFile(picked, picked.privacyLevel, {
      p2pOnly: strategy === 'p2p_only',
      targetNode: chosenNode,
      deliveryMode: strategy === 'p2p_only' ? 'p2p' : 'external_node',
    });
  };

  const handleDownloadAttachment = async (
    attachment: MessageAttachment,
    senderId: string,
  ) => {
    if (attachment.dataUrl) {
      triggerBrowserDownload(attachment.filename, attachment.dataUrl);
      return;
    }
    if (attachment.blobRefJson && daemonClient.isConnected()) {
      const peerOwner = senderId !== 'me' && isHex64(senderId) ? senderId : null;
      const evs = await daemonClient.sendCommand({
        type: 'download_file_blob',
        blob_ref_json: attachment.blobRefJson,
        peer_owner: peerOwner,
      });
      const dl = evs.find((e) => e.type === 'file_blob_downloaded');
      if (dl && dl.type === 'file_blob_downloaded') {
        const binary = window.atob(dl.data_b64);
        const bytes = new Uint8Array(binary.length);
        for (let i = 0; i < binary.length; i += 1) bytes[i] = binary.charCodeAt(i);
        // Sniff audio container magic bytes so MP4/AAC recordings from macOS WKWebView
        // never fail decoding if metadata previously labeled them `audio/webm`.
        let resolvedMime = dl.mime_type || attachment.mimeType || 'application/octet-stream';
        if (bytes.length >= 12) {
          if (
            bytes[0] === 0x52 &&
            bytes[1] === 0x49 &&
            bytes[2] === 0x46 &&
            bytes[3] === 0x46 &&
            bytes[8] === 0x57 &&
            bytes[9] === 0x41 &&
            bytes[10] === 0x56 &&
            bytes[11] === 0x45
          ) {
            // RIFF WAVE (Studio PCM WAV)
            resolvedMime = 'audio/wav';
          } else if (
            bytes[4] === 0x66 &&
            bytes[5] === 0x74 &&
            bytes[6] === 0x79 &&
            bytes[7] === 0x70
          ) {
            // ISO BMFF (`ftyp`): MP4 / M4A container
            if (resolvedMime.startsWith('audio/') || resolvedMime === 'application/octet-stream') {
              resolvedMime = 'audio/mp4';
            }
          } else if (
            bytes[0] === 0x1a &&
            bytes[1] === 0x45 &&
            bytes[2] === 0xdf &&
            bytes[3] === 0xa3
          ) {
            if (resolvedMime.startsWith('audio/') || resolvedMime === 'application/octet-stream') {
              resolvedMime = 'audio/webm';
            }
          } else if (
            bytes[0] === 0x4f &&
            bytes[1] === 0x67 &&
            bytes[2] === 0x67 &&
            bytes[3] === 0x53
          ) {
            resolvedMime = 'audio/ogg';
          }
        }
        const blob = new Blob([bytes], { type: resolvedMime });
        const url = URL.createObjectURL(blob);
        triggerBrowserDownload(dl.filename || attachment.filename, url, true);
      }
    }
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
    const existing = (messagesByScope[currentScopeId] ?? []).find((m) => m.id === msgId);
    const encoded = encodeRichMessage({
      text: newBody,
      replyTo: existing?.replyTo,
      forwardedFrom: existing?.forwardedFrom,
      voiceNote: existing?.voiceNote,
      attachment: existing?.attachment,
    });
    if (daemonClient.isConnected() && wire && isUuid(msgId)) {
      void daemonClient.sendCommand({
        type: 'edit_message',
        scope_id: wire.scopeId,
        channel_id: wire.channelId,
        target_msg_id: msgId,
        new_body: encoded,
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
      const targetGuildId = activeGuild.id;
      const beforeIds = new Set(activeGuild.channels.map((c) => c.id));
      const existingForumIds = [...(activeGuild.forumChannelIds ?? [])];
      const existingDesc = activeGuild.description ?? '';
      const existingAvatar = activeGuild.avatarUrl;
      const existingStatuses = activeGuild.memberStatuses ?? {};

      void daemonClient
        .sendCommand({
          type: 'create_channel',
          guild_id: targetGuildId,
          name,
          kind: kind === 'voice' ? 'Voice' : 'Text',
        })
        .then(async (evs) => {
          if (evs.some((e) => e.type === 'error')) return;
          await hydrateFromDaemon();
          if (kind === 'forum') {
            const refreshed = guildsRef.current.find((g) => g.id === targetGuildId);
            const createdCh = refreshed?.channels.find((c) => !beforeIds.has(c.id));
            if (createdCh) {
              const nextForumIds = Array.from(new Set([...existingForumIds, createdCh.id]));
              const encodedDesc = encodeGuildMeta({
                text: existingDesc,
                avatarUrl: existingAvatar,
                memberStatuses: existingStatuses,
                forumChannelIds: nextForumIds,
              });
              await daemonClient.sendCommand({
                type: 'update_guild_config',
                guild_id: targetGuildId,
                description: encodedDesc,
              });
              await hydrateFromDaemon();
              setActiveChannelByGuild((prev) => ({ ...prev, [targetGuildId]: createdCh.id }));
            }
          }
          notify(`${t('toastChannelCreated')}: «${name}»`);
        });
      return;
    }

    const chId = `${kind === 'voice' ? 'vc' : kind === 'forum' ? 'fm' : 'ch'}-${Date.now()}`;
    setGuilds((prev) =>
      prev.map((g) =>
        g.id === activeGuild.id
          ? {
              ...g,
              forumChannelIds:
                kind === 'forum' ? [...(g.forumChannelIds ?? []), chId] : g.forumChannelIds,
              channels: [
                ...g.channels,
                {
                  id: chId,
                  name,
                  kind,
                  category:
                    kind === 'voice'
                      ? 'Голосовые'
                      : kind === 'forum'
                        ? 'Форумы'
                        : 'Текстовые',
                  topic: kind !== 'voice' ? privacyMeta[privacyType].title : undefined,
                  privacyType: kind !== 'voice' ? privacyType : undefined,
                  voicePeers: kind === 'voice' ? [] : undefined,
                },
              ],
            }
          : g,
      ),
    );
    if (kind !== 'voice') {
      setActiveChannelByGuild((prev) => ({ ...prev, [activeGuild.id]: chId }));
    }
    notify(`${t('toastChannelCreated')}: «${name}»`);
  };

  const handleOpenFlatFriendDm = (contact: Contact) => {
    const matchesContact = (c: DirectChat) =>
      c.peerId === contact.id ||
      Boolean(contact.runeId && c.peerRuneId && c.peerRuneId === contact.runeId);
    const existing =
      dmChats.find((c) => matchesContact(c) && c.chatType === 'common') ??
      dmChats.find(matchesContact);
    if (existing) {
      setMode('dm');
      setActiveDmId(existing.id);
      setVoiceViewMode('chat');
      setDmChats((prev) =>
        prev.map((c) => (c.id === existing.id ? { ...c, unreadCount: 0 } : c)),
      );
    } else {
      handleCreateDmChat(contact, 'common');
    }
  };

  const handleToggleAdvancedMode = () => {
    setAdvancedMode((prev) => {
      const next = !prev;
      persistClientPrefs({ advancedMode: next });
      notify(
        next
          ? locale === 'en'
            ? 'Advanced mode enabled'
            : 'Расширенный режим включён'
          : locale === 'en'
            ? 'Standard clean mode enabled'
            : 'Стандартный упрощённый режим включён',
      );
      return next;
    });
  };

  const handleTogglePrivacyModes = () => {
    setPrivacyModesEnabled((prev) => {
      const next = !prev;
      persistClientPrefs({ privacyModesEnabled: next });
      if (daemonClient.isConnected()) {
        const publishNodes = nodesRef.current
          .map((n) => n.nodeEndpoint)
          .filter((ep): ep is NodeEndpointWire => Boolean(ep && !isLoopbackEndpoint(ep)));
        void daemonClient
          .sendCommand(
            {
              type: 'update_profile',
              display_name: currentUserRef.current.displayName,
              bio: encodeBioWithAvatar(
                currentUserRef.current.bio,
                currentUserRef.current.avatarUrl,
                next,
              ),
              publish_to_nodes: publishNodes,
            },
            { silent: true, timeoutMs: 8000 },
          )
          .catch(() => {});
      }
      notify(
        next
          ? locale === 'en'
            ? 'Privacy modes enabled (active with peers who also enabled them)'
            : 'Режимы приватности включены (работают с теми, у кого они тоже включены)'
          : locale === 'en'
            ? 'Simplified Discord-like mode enabled (1 Common chat per friend)'
            : 'Упрощённый режим включён (1 общий чат на друга)',
      );
      return next;
    });
  };

  const handleImportContactRune = async (link: string): Promise<Contact | null> => {
    const cleaned = link.trim();
    if (!cleaned) return null;
    if (daemonClient.isConnected() && cleaned.startsWith('rune://')) {
      const evs = await daemonClient.sendCommand({ type: 'import_rune_link', link: cleaned });
      if (!evs.some((e) => e.type === 'error')) {
        recentlyDeletedFriendIdsRef.current.clear();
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

  const handleDeleteDmChat = (chat: DirectChat) => {
    recentlyDeletedDmIdsRef.current.set(chat.id, Date.now() + 8000);
    if (daemonClient.isConnected() && chat.peerRuneId && isHex64(chat.peerRuneId)) {
      const peerRune = chat.peerRuneId;
      const pendingCreate = pendingDmCreateRef.current.get(chat.id);
      if (pendingCreate) {
        void pendingCreate.then((resolvedId) => {
          if (resolvedId && isUuid(resolvedId)) {
            recentlyDeletedDmIdsRef.current.set(resolvedId, Date.now() + 8000);
            void daemonClient.sendCommand({
              type: 'delete_dm_chat',
              peer: peerRune,
              chat_id: resolvedId,
            });
          }
        });
      } else {
        void daemonClient.sendCommand({
          type: 'delete_dm_chat',
          peer: peerRune,
          chat_id: isUuid(chat.id) ? chat.id : null,
        });
      }
    }
    setDmChats((prev) => {
      const remaining = prev.filter((c) => c.id !== chat.id);
      if (activeDmId === chat.id) {
        setActiveDmId(remaining[0]?.id ?? null);
      }
      return remaining;
    });
    setMessagesByScope((prev) => {
      const next = { ...prev };
      delete next[chat.id];
      return next;
    });
    notify(locale === 'en' ? 'Chat deleted' : 'Чат удалён');
  };

  const handleLeaveGuild = (guildId: string) => {
    if (daemonClient.isConnected() && isHex64(guildId)) {
      void daemonClient.sendCommand({
        type: 'leave_guild',
        guild_id: guildId,
      });
    }
    setGuilds((prev) => {
      const remaining = prev.filter((g) => g.id !== guildId);
      if (activeGuildId === guildId) {
        setActiveGuildId(remaining[0]?.id ?? null);
      }
      return remaining;
    });
    notify(locale === 'en' ? 'Left guild' : 'Вы покинули гильдию');
  };

  const handleCreateDmChat = (
    contact: Contact,
    chatType: PrivacyLevel,
    title?: string,
    selectedNodeId?: string,
  ) => {
    const effectiveChatType: PrivacyLevel =
      privacyModesEnabled && contact.privacyModesEnabled ? chatType : 'common';
    if (daemonClient.isConnected() && contact.runeId && isHex64(contact.runeId)) {
      const proceedCreate = () => {
        const chosenNode =
          effectiveChatType === 'common' ? resolveNodeEndpoint(selectedNodeId) : null;
        const peerRune = contact.runeId!;
        // Instant 0ms optimistic chat creation so the DM opens immediately without waiting on network
        const tempId = `pending-dm-${Date.now()}-${Math.random().toString(16).slice(2, 6)}`;
        const optimisticChat: DirectChat = {
          id: tempId,
          peerId: peerRune,
          peerRuneId: peerRune,
          peerName: contact.petname || contact.displayName,
          peerAvatarUrl: contact.avatarUrl,
          peerStatus: contact.status,
          peerPrivacyModesEnabled: Boolean(contact.privacyModesEnabled),
          chatType: effectiveChatType,
          title: title || undefined,
          unreadCount: 0,
          lastMessagePreview: privacyMeta[effectiveChatType].title,
          lastActivity: formatNowTime(),
        };
        pendingDmMetaRef.current.set(tempId, { peerRuneId: peerRune, chatType: effectiveChatType });
        setDmChats((prev) => [optimisticChat, ...prev]);
        setMode('dm');
        setActiveDmId(tempId);
        setVoiceViewMode('chat');
        setMobilePane('chat');

        const promise = daemonClient
          .sendCommand({
            type: 'create_dm_chat',
            peer: peerRune,
            chat_level: toWirePrivacy(effectiveChatType),
            title: title ?? null,
            primary_node: chosenNode,
          })
          .then((evs) => {
            pendingDmMetaRef.current.delete(tempId);
            const created = evs.find((e) => e.type === 'dm_chat_created');
            if (created && created.type === 'dm_chat_created') {
              const realId = created.chat_id;
              setDmChats((prev) => {
                const hasReal = prev.some((c) => c.id === realId);
                if (hasReal) return prev.filter((c) => c.id !== tempId);
                if (prev.some((c) => c.id === tempId)) {
                  return prev.map((c) =>
                    c.id === tempId ? { ...c, id: realId, title: created.title ?? c.title } : c,
                  );
                }
                return [{ ...optimisticChat, id: realId, title: created.title ?? optimisticChat.title }, ...prev];
              });
              migratePendingDmScope(tempId, realId);
              notify(`${t('toastDmCreated')}: ${contact.petname || contact.displayName}`);
              return realId;
            }
            // Error occurred — rollback optimistic chat
            setDmChats((prev) => prev.filter((c) => c.id !== tempId));
            setActiveDmId((prev) => (prev === tempId ? null : prev));
            return null;
          })
          .catch(() => {
            pendingDmMetaRef.current.delete(tempId);
            setDmChats((prev) => prev.filter((c) => c.id !== tempId));
            setActiveDmId((prev) => (prev === tempId ? null : prev));
            return null;
          })
          .finally(() => {
            pendingDmCreateRef.current.delete(tempId);
          });

        pendingDmCreateRef.current.set(tempId, promise);
      };

      // If creating a Secret chat before configuring/unlocking the Secret PIN, open in-app modal!
      if (effectiveChatType === 'secret' && !secretUnlocked) {
        openPromptModal({
          title: currentUser.secretPinConfigured
            ? locale === 'en'
              ? 'Unlock Secret Layer'
              : 'Разблокировать секретный слой'
            : locale === 'en'
              ? 'Set Secret Layer PIN'
              : 'Задать пароль секретного слоя',
          description: currentUser.secretPinConfigured
            ? locale === 'en'
              ? 'Enter your local Secret Layer password to create and access Secret chats.'
              : 'Введите локальный пароль секретного слоя для создания и открытия секретных чатов.'
            : locale === 'en'
              ? 'Set a local PIN for Secret chats on this device (stored strictly locally).'
              : 'Придумайте локальный пароль для секретных чатов на этом устройстве.',
          placeholder: locale === 'en' ? 'Secret PIN / password' : 'Секретный пароль',
          inputType: 'password',
          confirmLabel: locale === 'en' ? 'Unlock & Create' : 'Создать чат',
          onSubmit: async (pin) => {
            const cleaned = pin.trim();
            if (!cleaned) return;
            const cmd = currentUser.secretPinConfigured
              ? ({ type: 'unlock_secret_layer', secret_password: cleaned } as const)
              : ({ type: 'configure_secret_layer', secret_password: cleaned } as const);
            const evs = await daemonClient.sendCommand(cmd);
            if (evs.some((e) => e.type === 'error')) return;
            handleUpdateProfile({ secretPinConfigured: true });
            setSecretUnlocked(true);
            proceedCreate();
          },
        });
        return;
      }

      proceedCreate();
      return;
    }

    const id = `dm-${contact.id}-${effectiveChatType}-${Date.now()}`;
    const newChat: DirectChat = {
      id,
      peerId: contact.id,
      peerRuneId: contact.runeId,
      peerName: contact.petname || contact.displayName,
      peerStatus: contact.status,
      peerPrivacyModesEnabled: Boolean(contact.privacyModesEnabled),
      chatType: effectiveChatType,
      title: title || privacyMeta[effectiveChatType].title,
      unreadCount: 0,
      lastMessagePreview: privacyMeta[effectiveChatType].title,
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

      const proceedGroupCreate = () => {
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
      };

      if (chatType === 'secret' && !secretUnlocked) {
        openPromptModal({
          title: currentUser.secretPinConfigured
            ? locale === 'en'
              ? 'Unlock Secret Layer'
              : 'Разблокировать секретный слой'
            : locale === 'en'
              ? 'Set Secret Layer PIN'
              : 'Задать пароль секретного слоя',
          description:
            locale === 'en'
              ? 'Secret groups require unlocking your local Secret Layer password.'
              : 'Для создания секретной группы нужно разблокировать локальный секретный слой.',
          placeholder: locale === 'en' ? 'Secret PIN / password' : 'Секретный пароль',
          inputType: 'password',
          confirmLabel: locale === 'en' ? 'Unlock & Create' : 'Создать группу',
          onSubmit: async (pin) => {
            const cleaned = pin.trim();
            if (!cleaned) return;
            const cmd = currentUser.secretPinConfigured
              ? ({ type: 'unlock_secret_layer', secret_password: cleaned } as const)
              : ({ type: 'configure_secret_layer', secret_password: cleaned } as const);
            const evs = await daemonClient.sendCommand(cmd);
            if (evs.some((e) => e.type === 'error')) return;
            handleUpdateProfile({ secretPinConfigured: true });
            setSecretUnlocked(true);
            proceedGroupCreate();
          },
        });
        return;
      }

      proceedGroupCreate();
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
      resetSessionState();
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
        setMode('dm');
        setActiveDmId(null);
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

  const handleBiometricUnlock = async (
    profileId: string,
  ): Promise<{ ok: boolean; error?: string }> => {
    if (!daemonClient.isConnected()) {
      return { ok: false, error: t('daemonNoReplyErr') };
    }
    resetSessionState();
    const res = await daemonClient.unlockBiometric(profileId);
    if (!res.ok) {
      return { ok: false, error: res.error ?? t('wrongPasswordErr') };
    }
    setActiveProfileId(res.profile_id ?? profileId);
    setMode('dm');
    setActiveDmId(null);
    await hydrateFromDaemon();
    const bio = await daemonClient.getBiometricStatus(res.profile_id ?? profileId);
    setBiometricStatus(bio);
    setLocked(false);
    return { ok: true };
  };

  const handleEnrollBiometric = async (
    password: string,
  ): Promise<{ ok: boolean; error?: string }> => {
    if (!daemonClient.isConnected() || !isUuid(currentUser.id)) {
      return { ok: false, error: t('daemonNoReplyErr') };
    }
    const res = await daemonClient.enrollBiometric(currentUser.id, password);
    if (res.ok) {
      setBiometricStatus((prev) => ({ ...prev, enrolled: true }));
      setProfiles((prev) =>
        prev.map((p) => (p.id === currentUser.id ? { ...p, biometricEnabled: true } : p)),
      );
      notify(
        locale === 'en'
          ? `${biometricStatus.label} enabled for this profile`
          : `${biometricStatus.label} включён для этого профиля`,
      );
    }
    return res;
  };

  const handleDisableBiometric = async (): Promise<void> => {
    if (!daemonClient.isConnected() || !isUuid(currentUser.id)) return;
    await daemonClient.disableBiometric(currentUser.id);
    setBiometricStatus((prev) => ({ ...prev, enrolled: false }));
    setProfiles((prev) =>
      prev.map((p) => (p.id === currentUser.id ? { ...p, biometricEnabled: false } : p)),
    );
    notify(
      locale === 'en'
        ? `${biometricStatus.label} disabled`
        : `${biometricStatus.label} отключён`,
    );
  };

  useEffect(() => {
    if (!daemonClient.isConnected() || locked || !isUuid(activeProfileId)) return;
    void daemonClient.getBiometricStatus(activeProfileId).then(setBiometricStatus);
  }, [activeProfileId, daemonStatus, locked]);

  const handleCreateAccount = async (params: {
    displayName: string;
    password: string;
    hidden: boolean;
    wordCount: 12 | 24;
  }) => {
    if (daemonClient.isConnected()) {
      resetSessionState();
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
        // Refresh LockScreen profile cards only; full workspace hydration happens cleanly
        // once the user finishes backing up their seed phrase and clicks "Enter Rune".
        await refreshLocalProfiles();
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
    mode: 'seed' | 'file';
    displayName: string;
    password: string;
    mnemonic?: string;
    vaultNode?: string;
    backupFileBase64?: string;
    backupPassword?: string;
    hidden: boolean;
  }): Promise<{ ok: boolean; error?: string }> => {
    if (daemonClient.isConnected() && params.mode === 'seed' && params.mnemonic) {
      resetSessionState();
      const evs = await daemonClient.sendCommand(
        {
          type: 'recover_from_seed',
          mnemonic: params.mnemonic,
          display_name: params.displayName,
          local_password: params.password,
          hidden: params.hidden,
          vault_node: null,
          vault_address: params.vaultNode || null,
        },
        { timeoutMs: 25_000 },
      );
      const errEv = evs.find((e) => e.type === 'error');
      if (errEv && errEv.type === 'error') return { ok: false, error: errEv.message };
      const unlocked = evs.find((e) => e.type === 'profile_unlocked');
      if (unlocked && unlocked.type === 'profile_unlocked') {
        setActiveProfileId(unlocked.profile_id);
        await refreshLocalProfiles();
        await hydrateFromDaemon();
        setLocked(false);
        return { ok: true };
      }
      return { ok: false, error: t('recoverFailedErr') };
    }

    if (
      daemonClient.isConnected() &&
      params.mode === 'file' &&
      params.backupFileBase64 &&
      params.backupPassword
    ) {
      resetSessionState();
      const evs = await daemonClient.sendCommand(
        {
          type: 'import_profile_backup',
          bytes_b64: params.backupFileBase64,
          backup_password: params.backupPassword,
          local_password: params.password,
          hidden: params.hidden,
        },
        { timeoutMs: 25_000 },
      );
      const errEv = evs.find((e) => e.type === 'error');
      if (errEv && errEv.type === 'error') return { ok: false, error: errEv.message };
      const unlocked = evs.find((e) => e.type === 'profile_unlocked');
      if (unlocked && unlocked.type === 'profile_unlocked') {
        setActiveProfileId(unlocked.profile_id);
        await refreshLocalProfiles();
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
    const safeName = params.displayName.trim() || 'Rune';
    const recovered: LocalProfile = {
      id,
      displayName: safeName,
      title: 'Rune',
      bio: '',
      runeId: `${safeName.toLowerCase().replace(/\s+/g, '').slice(0, 8)}#r9v2`,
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

  const handleDeleteLocalProfile = async (
    profileId: string,
  ): Promise<{ ok: boolean; error?: string }> => {
    if (daemonClient.isConnected() && isUuid(profileId)) {
      await daemonClient.disableBiometric(profileId).catch(() => {});
      const evs = await daemonClient.sendCommand({
        type: 'delete_local_profile',
        profile_id: profileId,
      });
      const errEv = evs.find((e) => e.type === 'error');
      if (errEv && errEv.type === 'error') return { ok: false, error: errEv.message };
      await refreshLocalProfiles();
      return { ok: true };
    }
    setProfiles((prev) => prev.filter((p) => p.id !== profileId));
    return { ok: true };
  };

  const handleLockApp = () => {
    if (outgoingCallRef.current) {
      cancelOutgoingCall('cancelled');
    }
    if (joinedVoiceChannelIdRef.current) {
      leaveActiveVoiceRoom({ silent: true, noBanner: true, endForAll: true });
    }
    if (demoMode && !daemonClient.isConnected()) {
      setLocked(true);
      return;
    }
    resetSessionState();
    if (daemonClient.isConnected()) {
      void daemonClient
        .sendCommand({ type: 'lock_profile' })
        .then(() => refreshLocalProfiles());
    }
    setLocked(true);
  };

  const handleExportProfileFile = () => {
    if (daemonClient.isConnected()) {
      openPromptModal({
        title:
          locale === 'en'
            ? 'Encrypt .rune-profile backup'
            : 'Пароль для файла .rune-profile',
        description:
          locale === 'en'
            ? 'Enter a password to encrypt the exported profile backup.'
            : 'Введите пароль для шифрования резервной копии профиля.',
        placeholder: locale === 'en' ? 'Backup password' : 'Пароль бэкапа',
        inputType: 'password',
        confirmLabel: locale === 'en' ? 'Export' : 'Экспортировать',
        onSubmit: (backupPass) => {
          if (!backupPass.trim()) return;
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
        },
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
            .sendCommand({ type: 'check_node_info', node: n.nodeEndpoint! }, { silent: true })
            .catch(() => []),
        ),
    );
  }, []);

  const handleSyncAllNow = useCallback(async () => {
    if (!daemonClient.isConnected()) return;
    await daemonClient.sendCommand({ type: 'drain_p2p_inbox' }, { silent: true }).catch(() => []);
    for (const n of nodesRef.current) {
      if (n.nodeEndpoint) {
        await daemonClient
          .sendCommand({ type: 'sync_mailbox', node: n.nodeEndpoint, after_seq: 0 }, { silent: true })
          .catch(() => []);
        await daemonClient
          .sendCommand({ type: 'poll_ephemeral_relay', node: n.nodeEndpoint }, { silent: true })
          .catch(() => []);
      }
    }
    for (const g of guildsRef.current) {
      if (isHex64(g.id)) {
        await daemonClient
          .sendCommand({ type: 'sync_guild', guild_id: g.id, after_seq: 0 }, { silent: true })
          .catch(() => []);
      }
    }
    await hydrateFromDaemon();
    notify(locale === 'en' ? 'Synchronized with connected nodes' : 'Синхронизация с нодами завершена');
  }, [hydrateFromDaemon, locale, notify]);

  const handleAddNodeLink = async (link: string) => {
    if (!daemonClient.isConnected()) return;
    if (link.includes('77.239.127.114') || link.includes(COMMUNITY_PUBLIC_NODE_ID)) {
      persistClientPrefs({ dismissedCommunityNode: false });
    }
    const evs = await daemonClient.sendCommand({
      type: 'connect_node_url',
      address: link.trim(),
    });
    const errEv = evs.find((e) => e.type === 'error');
    if (errEv && errEv.type === 'error') {
      return;
    }
    const infoEv = evs.find((e) => e.type === 'node_info');
    await hydrateFromDaemon();
    if (infoEv && infoEv.type === 'node_info') {
      setNodes((prev) => {
        const next = prev.map((n) => {
          if (n.id !== infoEv.node_id) return n;
          const isPrivate =
            isPrivateNodeMode(infoEv.relay_mode, infoEv.storage_mode) ||
            (n.nodeEndpoint ? isPrivateNetworkEndpoint(n.nodeEndpoint) : false);
          return {
            ...n,
            reachable: infoEv.reachable,
            lastError: infoEv.reachable ? undefined : (infoEv.error ?? undefined),
            pingMs: infoEv.ping_ms ?? n.pingMs,
            maxBlobMb:
              infoEv.max_blob_bytes > 0
                ? Math.max(1, Math.round(infoEv.max_blob_bytes / (1024 * 1024)))
                : n.maxBlobMb,
            currentGuilds: infoEv.current_guilds,
            maxGuilds: infoEv.max_guilds,
            mode: isPrivate ? ('private' as const) : ('public' as const),
            runeLink: infoEv.rune_link || n.runeLink,
            uptime: infoEv.reachable ? '100%' : 'offline',
          };
        });
        nodesRef.current = next;
        return next;
      });
    }
    await handleProbeAllNodes();
    await handleSyncAllNow();
    notify(locale === 'en' ? 'Node connected' : 'Нода подключена');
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
    const removedNode = nodesRef.current.find((n) => n.id === nodeId);
    if (
      nodeId === COMMUNITY_PUBLIC_NODE_ID ||
      removedNode?.address.includes('77.239.127.114')
    ) {
      persistClientPrefs({ dismissedCommunityNode: true });
    }
    // Optimistically remove from UI right away so clicks feel instant
    const filtered = nodesRef.current.filter((n) => n.id !== nodeId);
    nodesRef.current = filtered;
    setNodes(filtered);
    publishedKpNodesRef.current.delete(nodeId);

    if (!daemonClient.isConnected()) {
      notify(locale === 'en' ? 'Node disconnected' : 'Нода отключена');
      return;
    }
    const evs = await daemonClient.sendCommand({ type: 'remove_known_node', node_id: nodeId });
    if (!evs.some((e) => e.type === 'error')) {
      await hydrateFromDaemon();
      notify(locale === 'en' ? 'Node disconnected' : 'Нода отключена');
    } else {
      await hydrateFromDaemon();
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
    const currentAppVer = getDesktopBootstrap()?.appVersion ?? '0.1.11';
    try {
      const evs = await daemonClient.sendCommand(
        { type: 'check_for_updates' },
        { silent: true, timeoutMs: 12_000 },
      );
      const st = evs.find((e) => e.type === 'update_status');
      const errEv = evs.find((e) => e.type === 'error');
      if (st && st.type === 'update_status') {
        if (st.update_available && st.latest_version) {
          notify(
            locale === 'en'
              ? `Verified update v${st.latest_version} available`
              : `Доступно проверенное обновление v${st.latest_version}`,
          );
        } else if (st.error) {
          notify(
            locale === 'en'
              ? `Update check failed: ${st.error}`
              : `Не удалось проверить обновления: ${st.error}`,
          );
        } else {
          notify(locale === 'en' ? 'Rune is up to date' : 'Установлена последняя версия Rune');
        }
      } else {
        const msg =
          errEv && errEv.type === 'error'
            ? errEv.message
            : locale === 'en'
              ? 'No response from update service'
              : 'Нет ответа от сервиса обновлений';
        setUpdateStatus({
          currentVersion: currentAppVer,
          latestVersion: null,
          updateAvailable: false,
          changelog: null,
          artifactPlatform: null,
          artifactSizeBytes: null,
          artifactBlake3: null,
          artifactSha256: null,
          signingKeyId: null,
          sourceChannel: null,
          downloaded: false,
          stagedPath: null,
          checkedSources: [],
          error: msg,
        });
        notify(msg);
      }
    } catch (err) {
      const msg =
        err instanceof Error
          ? err.message
          : locale === 'en'
            ? 'Failed to check for updates'
            : 'Ошибка проверки обновлений';
      setUpdateStatus({
        currentVersion: currentAppVer,
        latestVersion: null,
        updateAvailable: false,
        changelog: null,
        artifactPlatform: null,
        artifactSizeBytes: null,
        artifactBlake3: null,
        artifactSha256: null,
        signingKeyId: null,
        sourceChannel: null,
        downloaded: false,
        stagedPath: null,
        checkedSources: [],
        error: msg,
      });
      notify(msg);
    } finally {
      setUpdateBusy('idle');
    }
  };

  const handleDownloadUpdate = async () => {
    if (!daemonClient.isConnected()) return;
    setUpdateProgress(null);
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
    } catch (err) {
      notify(
        err instanceof Error
          ? err.message
          : locale === 'en'
            ? 'Failed to download update'
            : 'Ошибка загрузки обновления',
      );
    } finally {
      setUpdateProgress(null);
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

  // Android hardware back-button handler exposed to the native Kotlin shell
  useEffect(() => {
    const w = window as unknown as { __runeHandleAndroidBack?: () => boolean };
    w.__runeHandleAndroidBack = () => {
      if (promptModal) {
        setPromptModal(null);
        return true;
      }
      if (confirmDeleteChat) {
        setConfirmDeleteChat(null);
        return true;
      }
      if (
        showAddServer ||
        newChatPeerId !== undefined ||
        showCreateGroup ||
        showSearchModal ||
        forwardMessage ||
        showNodesModal ||
        showGuildManage ||
        createChannelKind ||
        inspectedMember ||
        inspectedFriend ||
        messageTargetMember ||
        addFriendToGroupTarget ||
        settingsChannelTarget ||
        pendingLargeFile ||
        showScreenShareModal
      ) {
        setShowAddServer(false);
        setNewChatPeerId(undefined);
        setShowCreateGroup(false);
        setShowSearchModal(false);
        setForwardMessage(null);
        setShowNodesModal(false);
        setShowGuildManage(false);
        setCreateChannelKind(null);
        setInspectedMember(null);
        setInspectedFriend(null);
        setMessageTargetMember(null);
        setAddFriendToGroupTarget(null);
        setSettingsChannelTarget(null);
        setPendingLargeFile(null);
        setShowScreenShareModal(false);
        return true;
      }
      if (profileOverlaySection) {
        setProfileOverlaySection(null);
        return true;
      }
      if (voiceViewMode === 'room') {
        setVoiceViewMode('chat');
        return true;
      }
      if (mobilePane === 'chat') {
        setMobilePane('nav');
        return true;
      }
      return false;
    };
    return () => {
      delete w.__runeHandleAndroidBack;
    };
  }, [
    promptModal,
    confirmDeleteChat,
    showAddServer,
    newChatPeerId,
    showCreateGroup,
    showSearchModal,
    forwardMessage,
    showNodesModal,
    showGuildManage,
    createChannelKind,
    inspectedMember,
    inspectedFriend,
    messageTargetMember,
    addFriendToGroupTarget,
    settingsChannelTarget,
    pendingLargeFile,
    showScreenShareModal,
    profileOverlaySection,
    voiceViewMode,
    mobilePane,
  ]);

  if (locked) {
    return (
      <LockScreen
        profiles={profiles}
        profilesLoaded={profilesLoaded}
        activeProfileId={activeProfileId}
        daemonStatus={daemonStatus}
        daemonConfig={daemonConfig}
        daemonDetail={daemonDetail}
        biometricSupported={biometricStatus.supported}
        biometricLabel={biometricStatus.label}
        onUnlock={handleUnlock}
        onBiometricUnlock={handleBiometricUnlock}
        onCreateAccount={handleCreateAccount}
        onRecoverAccount={handleRecoverAccount}
        onDeleteLocalProfile={handleDeleteLocalProfile}
        onConnectDaemon={(cfg) => handleConnectDaemon(cfg, false)}
        onDisconnectDaemon={handleDisconnectDaemon}
      />
    );
  }

  return (
    <div className={`rune-shell mobile-pane-${mobilePane}`}>
      <GuildRail
        mode={mode}
        guilds={guilds}
        activeGuildId={activeGuild?.id ?? null}
        dmUnreadTotal={dmUnreadTotal}
        externalNodesCount={externalNodesCount}
        advancedMode={advancedMode}
        onSelectDmMode={() => {
          if (mode === 'dm') {
            setActiveDmId(null);
          } else {
            setMode('dm');
          }
        }}
        onSelectGuild={(guildId) => {
          setMode('guild');
          setActiveGuildId(guildId);
        }}
        onManageGuild={(guildId) => {
          setMode('guild');
          setActiveGuildId(guildId);
          setShowGuildManage(true);
        }}
        onLeaveGuild={handleLeaveGuild}
        onOpenAddServer={() => {
          if (daemonClient.isConnected()) {
            void daemonClient.sendCommand({ type: 'explore_guilds', query: null, tag: null });
          }
          setShowAddServer(true);
        }}
        onOpenNodes={() => setShowNodesModal(true)}
        onLockApp={handleLockApp}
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
        privacyModesEnabled={privacyModesEnabled}
        joinedVoiceChannelId={joinedVoiceChannelId}
        activeVoiceLabel={activeVoiceChannelName}
        micMuted={micMuted}
        deafened={deafened}
        cameraEnabled={Boolean(localCameraStream)}
        screenSharing={screenSharing}
        musicActive={Boolean(localMusicState?.current || listenedMusicHostId)}
        invisibleStatus={invisibleStatus}
        audioPreset={audioPreset}
        streamConfig={streamConfig}
        peerVolumes={currentUser.privacySettings.peer_volumes}
        onChangeAudioPreset={(preset) => {
          setAudioPreset(preset);
          persistClientPrefs({ audioPreset: preset });
          notify(t('toastAudioPresetUpdated'));
        }}
        onChangeStreamPreset={handleSelectStreamPreset}
        onSetPeerVolume={handleSetPeerVolume}
        onToggleCamera={() => void handleToggleCamera()}
        onOpenScreenShareModal={() => {
          setStreamError(null);
          setShowScreenShareModal(true);
        }}
        onOpenMusicInRoom={() => setOpenMusicDrawerSignal((n) => n + 1)}
        onToggleInvisibleStatus={(invis) => {
          setInvisibleStatus(invis);
          void persistClientPrefs({ invisibleStatus: invis }).then(() => {
            queryPresenceNow();
          });
          notify(
            invis
              ? locale === 'en'
                ? 'Switched to Invisible'
                : 'Статус: Невидимый'
              : locale === 'en'
                ? 'Switched to Online'
                : 'Статус: В сети',
          );
        }}
        onCopyOwnRuneId={() => {
          const link = currentUser.contactRuneLink || `rune://user/${currentUser.runeId}`;
          navigator.clipboard?.writeText(link).catch(() => {});
          notify(locale === 'en' ? 'Personal Rune ID copied' : 'Личный Rune ID скопирован');
        }}
        onTransferVoiceToThisDevice={() => notify(t('toastVoiceTransferred'))}
        onSelectChannel={(chId) => {
          if (!activeGuild) return;
          setActiveChannelByGuild((prev) => ({ ...prev, [activeGuild.id]: chId }));
          setVoiceViewMode('chat');
          setMobilePane('chat');
          if (window.innerWidth <= 860) setShowMembers(false);
        }}
        onToggleVoiceChannel={(chId) => {
          if (activeGuild) {
            setActiveChannelByGuild((prev) => ({ ...prev, [activeGuild.id]: chId }));
          }
          if (joinedVoiceChannelId === chId) {
            setVoiceViewMode('room');
            setMobilePane('chat');
          } else {
            if (outgoingCall) cancelOutgoingCall('cancelled');
            setVoiceViewMode('room');
            setMobilePane('chat');
            void joinVoiceRoomKey(chId);
          }
        }}
        onOpenVoiceChannelChat={(chId) => {
          if (!activeGuild) return;
          setActiveChannelByGuild((prev) => ({ ...prev, [activeGuild.id]: chId }));
          setVoiceViewMode('chat');
          setMobilePane('chat');
        }}
        onInviteToChannel={(ch) => {
          if (!activeGuild) return;
          const inviteLink = `rune://guild/${activeGuild.id}@${activeGuild.primaryNode}`;
          navigator.clipboard?.writeText(inviteLink).catch(() => {});
          notify(
            locale === 'en'
              ? `Invite link for «${ch.name}» copied`
              : `Ссылка-приглашение в «${ch.name}» скопирована`,
          );
          setShowGuildManage(true);
        }}
        onOpenChannelSettings={(ch) => setSettingsChannelTarget(ch)}
        onOpenVoiceRoom={() => {
          setVoiceViewMode('room');
          setMobilePane('chat');
        }}
        isVoiceFullscreen={isVoiceFullscreen}
        onToggleVoiceFullscreen={handleToggleVoiceFullscreen}
        onLeaveVoice={() => leaveActiveVoiceRoom()}
        onToggleMic={handleToggleMic}
        onToggleDeafen={handleToggleDeafen}
        onSelectDm={(dmId) => {
          setMode('dm');
          setActiveDmId(dmId);
          setVoiceViewMode('chat');
          setMobilePane('chat');
          setDmChats((prev) =>
            prev.map((c) => (c.id === dmId ? { ...c, unreadCount: 0 } : c)),
          );
        }}
        onOpenFlatFriendDm={(contact) => {
          handleOpenFlatFriendDm(contact);
          setMobilePane('chat');
        }}
        onRenameDmChat={handleRenameDmChat}
        onDeleteDmChat={(chat) => setConfirmDeleteChat(chat)}
        onInspectFriend={(contact) => setInspectedFriend(contact)}
        onSelectGroup={(groupId) => {
          setMode('group');
          setActiveGroupId(groupId);
          setVoiceViewMode('chat');
          setMobilePane('chat');
          if (window.innerWidth <= 860) setShowMembers(false);
          setGroups((prev) =>
            prev.map((g) => (g.id === groupId ? { ...g, unreadCount: 0 } : g)),
          );
        }}
        onLeaveGroup={handleLeaveGroup}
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
          openPromptModal({
            title: t('toastLocalRenamePrompt'),
            placeholder: currentName,
            defaultValue: currentName,
            confirmLabel: locale === 'en' ? 'Save' : 'Сохранить',
            allowEmpty: true,
            onSubmit: (next) => {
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
            },
          });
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
          recentlyDeletedFriendIdsRef.current.set(peerId, Date.now() + 8000);
          if (daemonClient.isConnected() && isHex64(peerId)) {
            void daemonClient.sendCommand({ type: 'remove_friend', peer: peerId });
          }
          const removedIds = new Set(
            dmChatsRef.current
              .filter((c) => c.peerId === peerId || c.peerRuneId === peerId)
              .map((c) => c.id),
          );
          for (const rid of removedIds) {
            recentlyDeletedDmIdsRef.current.set(rid, Date.now() + 8000);
          }
          setContacts((prev) => prev.filter((c) => c.id !== peerId && c.runeId !== peerId));
          setDmChats((prev) => prev.filter((c) => c.peerId !== peerId && c.peerRuneId !== peerId));
          setMessagesByScope((prev) => {
            const next = { ...prev };
            delete next[peerId];
            for (const rid of removedIds) delete next[rid];
            return next;
          });
          setActiveDmId((prev) => (prev && (prev === peerId || removedIds.has(prev)) ? null : prev));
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
        onOpenProfile={() => setProfileOverlaySection('card')}
        onOpenSettings={() => setProfileOverlaySection('card')}
        onOpenMediaSettings={() => setProfileOverlaySection('media')}
      />

      <ChatHall
        mode={mode}
        currentUser={currentUser}
        channel={activeChannel}
        dmChat={activeDm}
        groupChat={activeGroup}
        messages={currentMessages}
        privacyModesEnabled={effectiveChatPrivacyModesEnabled}
        freshMessageId={freshMessageId}
        secretPinConfigured={Boolean(currentUser.secretPinConfigured)}
        secretUnlocked={secretUnlocked}
        antiSpyBlur={antiSpyBlur}
        showMembers={showMembers}
        selfRuneId={currentUser.runeId}
        nodeLimitMb={homeNodeLimitMb}
        mentionCandidates={mentionCandidates}
        whisperCandidates={whisperCandidates}
        canDeleteAny={canDeleteAnyInActiveScope}
        canDowngradeActiveGroup={canDowngradeActiveGroup}
        isInActiveCall={isInActiveChatCall}
        activeVoiceRoomId={activeWireVoiceRoomId}
        voiceViewMode={voiceViewMode}
        isGuildVoiceChannel={isJoinedGuildVoiceChannel}
        outgoingCall={outgoingCall}
        voiceStageParticipants={voiceStageParticipants}
        remoteVoiceMedia={remoteVoiceMedia}
        voiceInvitableContacts={contacts.filter((c) => !c.blocked)}
        micMuted={micMuted}
        deafened={deafened}
        micAvailable={micAvailable}
        micError={micError}
        cameraEnabled={Boolean(localCameraStream)}
        localCameraStream={localCameraStream}
        peerVolumes={currentUser.privacySettings.peer_volumes}
        activeScreenStream={activeScreenStream}
        streamConfig={streamConfig}
        mediaSettings={mediaSettings}
        watchedStreamPeerIds={watchedStreamPeerIds}
        localMusicState={localMusicState}
        remoteMusicSessions={remoteMusicSessions}
        listenedMusicHostId={listenedMusicHostId}
        musicAllowEveryone={
          localMusicState ? localMusicState.allowEveryoneControl : musicAllowEveryonePref
        }
        musicVolume={musicVolume}
        musicMuted={musicMuted}
        musicSyncHostVolume={musicSyncHostVolume}
        musicError={musicError}
        youtubePlugin={youtubePlugin}
        pluginBusy={pluginBusyId !== null}
        openMusicDrawerSignal={openMusicDrawerSignal}
        isVoiceFullscreen={isVoiceFullscreen}
        onToggleVoiceFullscreen={handleToggleVoiceFullscreen}
        onInstallYoutubePlugin={() => {
          if (youtubePlugin) void handleInstallPlugin(youtubePlugin.id);
        }}
        onAddMusicUrl={handleAddMusicUrl}
        onAddLocalAudioFiles={(files) => void handleAddLocalAudioFiles(files)}
        onMusicTogglePlay={(hostId) => sendOrExecMusicCmd(hostId, { action: 'toggle_play' })}
        onMusicSeek={(hostId, posMs) =>
          sendOrExecMusicCmd(hostId, { action: 'seek', positionMs: posMs })
        }
        onMusicNext={(hostId) => sendOrExecMusicCmd(hostId, { action: 'next' })}
        onMusicPrevious={(hostId) => sendOrExecMusicCmd(hostId, { action: 'previous' })}
        onMusicStopLocal={stopLocalMusicBroadcast}
        onListenMusicHost={handleListenToMusicHost}
        onMusicRemoveQueueItem={(hostId, trackId) =>
          sendOrExecMusicCmd(hostId, { action: 'remove_queue', trackId })
        }
        onMusicReorderQueue={(hostId, fromIndex, toIndex) =>
          sendOrExecMusicCmd(hostId, { action: 'reorder_queue', fromIndex, toIndex })
        }
        onMusicPlayQueueItem={(hostId, trackId) =>
          sendOrExecMusicCmd(hostId, { action: 'play_queue_item', trackId })
        }
        onMusicToggleAllowEveryone={handleToggleAllowEveryoneMusic}
        onSetMusicVolume={handleSetMusicVolume}
        onToggleMusicMute={() => setMusicMuted((m) => !m)}
        onToggleSyncHostVolume={handleToggleSyncHostVolume}
        getMusicEqBars={getMusicEqBars}
        recentCallBanner={recentCallBanner}
        activeVoiceChannelName={activeVoiceChannelName}
        onSetVoiceViewMode={setVoiceViewMode}
        onCancelOutgoingCall={() => cancelOutgoingCall('cancelled')}
        onWatchStream={handleWatchStream}
        onStopWatchingStream={handleStopWatchingStream}
        onReconnectCall={handleReconnectRecentCall}
        onDismissRecentCall={handleDismissRecentCall}
        onSelectStreamPresetLive={handleSelectStreamPreset}
        onOpenStreamSettings={() => {
          setStreamError(null);
          setShowScreenShareModal(true);
        }}
        onStopScreenStream={() => stopScreenShare(false)}
        onToggleCamera={() => void handleToggleCamera()}
        onRetryMic={() => void handleRetryMic()}
        onUnlockAudio={() => voiceRtcRef.current?.unlockAudioPlayback()}
        onToggleCall={handleToggleChatCall}
        onToggleMic={handleToggleMic}
        onToggleDeafen={handleToggleDeafen}
        onLeaveVoice={() => leaveActiveVoiceRoom()}
        onSetPeerVolume={handleSetPeerVolume}
        onInviteToCall={handleInviteContactToActiveCall}
        onInspectPeerProfile={
          activeDm
            ? () => {
                const c = contacts.find(
                  (x) =>
                    x.id === activeDm.peerId ||
                    Boolean(activeDm.peerRuneId && x.runeId && x.runeId === activeDm.peerRuneId),
                );
                if (c) {
                  setInspectedFriend(c);
                } else {
                  setInspectedFriend({
                    id: activeDm.peerId,
                    runeId: activeDm.peerRuneId,
                    displayName: activeDm.peerName,
                    avatarUrl: activeDm.peerAvatarUrl,
                    status: activeDm.peerStatus,
                    devices: [],
                  });
                }
              }
            : undefined
        }
        onAddPeerToGroup={
          activeDm
            ? () => {
                const c = contacts.find(
                  (x) =>
                    x.id === activeDm.peerId ||
                    Boolean(activeDm.peerRuneId && x.runeId && x.runeId === activeDm.peerRuneId),
                );
                setAddFriendToGroupTarget(
                  c ?? {
                    id: activeDm.peerId,
                    runeId: activeDm.peerRuneId,
                    displayName: activeDm.peerName,
                    avatarUrl: activeDm.peerAvatarUrl,
                    status: activeDm.peerStatus,
                    devices: [],
                  },
                );
              }
            : undefined
        }
        onRenameActiveDmChat={activeDm ? () => handleRenameDmChat(activeDm) : undefined}
        onConfigureSecretPin={(pin) => {
          if (daemonClient.isConnected()) {
            void daemonClient
              .sendCommand({
                type: 'configure_secret_layer',
                secret_password: pin,
              })
              .then((evs) => {
                if (!evs.some((e) => e.type === 'error')) {
                  handleUpdateProfile({ secretPinConfigured: true });
                  setSecretUnlocked(true);
                  notify(t('toastSecretPinUpdated'));
                }
              });
          } else {
            handleUpdateProfile({ secretPinConfigured: true });
            setSecretUnlocked(true);
            notify(t('toastSecretPinUpdated'));
          }
        }}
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
          const burnedId = activeDm?.id;
          const peerId = activeDm?.peerRuneId;
          if (daemonClient.isConnected() && peerId && isHex64(peerId)) {
            void daemonClient.sendCommand({
              type: 'close_super_secret_session',
              peer: peerId,
              burn_for_both: burnForBoth,
            });
          }
          if (burnedId) {
            setDmChats((prev) => prev.filter((c) => c.id !== burnedId));
            setMessagesByScope((prev) => {
              const next = { ...prev };
              delete next[burnedId];
              return next;
            });
            setActiveDmId((curr) => (curr === burnedId ? null : curr));
          } else {
            setMessagesByScope((prev) => ({ ...prev, [currentScopeId]: [] }));
          }
          notify(burnForBoth ? t('toastBurnedBoth') : t('toastBurnedLocal'));
        }}
        onDowngradeChatPrivacy={handleDowngradeActiveChat}
        onDeleteActiveDmChat={activeDm ? () => setConfirmDeleteChat(activeDm) : undefined}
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
        onSendMessage={(text, lvl, reply, ttl, forumPost) =>
          handleSendMessage(text, lvl, reply, undefined, undefined, ttl, forumPost)
        }
        onSendWhisper={handleSendWhisper}
        onSendVoiceNote={(note, lvl, ttl) => {
          void handleSendVoiceNote(note, lvl, ttl);
        }}
        onPickFile={handlePickFile}
        onDownloadAttachment={(att, senderId) => void handleDownloadAttachment(att, senderId)}
        onResolveAttachmentUrl={handleResolveAttachmentUrl}
        onEditMessage={handleEditMessage}
        onDeleteMessage={handleDeleteMessage}
        onRetryMessage={handleRetryFailedMessage}
        onDismissFailedMessage={handleDismissFailedMessage}
        onToggleMembers={() =>
          setShowMembers((v) => {
            const next = !v;
            persistClientPrefs({ showMembers: next });
            return next;
          })
        }
        onMobileBack={() => setMobilePane('nav')}
        onNotify={notify}
      />

      {(mode === 'guild' || mode === 'group') && (
        <InspectorDrawer
          mode={mode}
          guild={activeGuild}
          groupChat={activeGroup}
          contacts={contacts}
          open={showMembers}
          selfRuneId={currentUser.runeId}
          onClose={() => setShowMembers(false)}
          onSelectMember={(member) => {
            if (window.innerWidth <= 860) setShowMembers(false);
            if (member.id === 'me') {
              setProfileOverlaySection('card');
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

      {profileOverlaySection && (
        <ProfilePage
          profile={currentUser}
          initialSection={profileOverlaySection}
          activeGuild={activeGuild}
          nodes={nodes}
          blockedContacts={contacts.filter((c) => c.blocked)}
          advancedMode={advancedMode}
          privacyModesEnabled={privacyModesEnabled}
          hideIpViaRelay={hideIpViaRelay}
          antiSpyDefault={antiSpyBlur}
          vaultMode={vaultMode}
          daemonStatus={daemonStatus}
          daemonConfig={daemonConfig}
          daemonDetail={daemonDetail}
          updateSettings={updateSettings}
          updateStatus={updateStatus}
          updateProgress={updateProgress}
          updateBusy={updateBusy}
          notificationSettings={notificationSettings}
          onUpdateNotificationSettings={handleUpdateNotificationSettings}
          mediaSettings={mediaSettings}
          onUpdateMediaSettings={handleUpdateMediaSettings}
          plugins={plugins}
          pluginBusyId={pluginBusyId}
          onRefreshPlugins={refreshPlugins}
          onInstallPlugin={handleInstallPlugin}
          onUpdatePlugin={handleUpdatePlugin}
          onRemovePlugin={handleRemovePlugin}
          biometricStatus={biometricStatus}
          onEnrollBiometric={handleEnrollBiometric}
          onDisableBiometric={handleDisableBiometric}
          onToggleAdvancedMode={handleToggleAdvancedMode}
          onTogglePrivacyModes={handleTogglePrivacyModes}
          onToggleHideIpViaRelay={() => {
            setHideIpViaRelay((prev) => {
              const next = !prev;
              persistClientPrefs({ hideIpViaRelay: next });
              notify(
                next
                  ? locale === 'en'
                    ? 'IP Protection enabled (relay via nodes)'
                    : 'Защита IP включена (трафик через ноды)'
                  : locale === 'en'
                    ? 'Direct P2P enabled (IP visible to peers)'
                    : 'Прямой P2P включён (IP может быть виден собеседникам)',
              );
              return next;
            });
          }}
          onLockProfile={handleLockApp}
          onClose={() => {
            if (daemonClient.isConnected()) {
              void daemonClient.sendCommand({
                type: 'update_profile',
                display_name: currentUser.displayName,
                bio: encodeBioWithAvatar(
                  currentUser.bio,
                  currentUser.avatarUrl,
                  privacyModesEnabled,
                ),
                publish_to_nodes: [],
              });
            }
            setProfileOverlaySection(null);
          }}
          onUpdateProfile={handleUpdateProfile}
          onAddDevice={handleAddDevice}
          onRevokeDevice={handleRevokeDevice}
          onToggleAntiSpyDefault={() =>
            setAntiSpyBlur((b) => {
              const next = !b;
              persistClientPrefs({ antiSpyBlurDefault: next });
              return next;
            })
          }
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
              void daemonClient
                .sendCommand({
                  type: 'configure_secret_layer',
                  secret_password: pin,
                })
                .then((evs) => {
                  if (!evs.some((e) => e.type === 'error')) {
                    setSecretUnlocked(true);
                  }
                });
            }
            handleUpdateProfile({ secretPinConfigured: true });
            notify(t('toastSecretPinUpdated'));
          }}
          onChangeLocalPassword={async (oldPassword, newPassword) => {
            if (daemonClient.isConnected()) {
              const evs = await daemonClient.sendCommand({
                type: 'change_local_password',
                old_password: oldPassword,
                new_password: newPassword,
              });
              if (!evs.some((e) => e.type === 'error') && biometricStatus.enrolled) {
                await handleDisableBiometric();
              }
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
                openPromptModal({
                  title:
                    locale === 'en'
                      ? 'Confirm device password'
                      : 'Подтвердите пароль устройства',
                  description:
                    locale === 'en'
                      ? 'Enter your current device password to activate the duress password.'
                      : 'Введите текущий пароль устройства для установки экстренного пароля.',
                  placeholder: locale === 'en' ? 'Current password' : 'Текущий пароль',
                  inputType: 'password',
                  confirmLabel: locale === 'en' ? 'Confirm' : 'Подтвердить',
                  onSubmit: async (primary) => {
                    if (!primary) return;
                    const evs = await daemonClient.sendCommand({
                      type: 'set_duress_password',
                      primary_password: primary,
                      duress_password: duressPassword,
                    });
                    if (!evs.some((e) => e.type === 'error')) {
                      handleUpdateProfile({ wipePolicy: policy, duressPassword });
                      notify(t('toastWipePolicySaved'));
                    }
                  },
                });
                return;
              }
            }
            handleUpdateProfile({ wipePolicy: policy, duressPassword });
            notify(t('toastWipePolicySaved'));
          }}
          onDeleteAccount={async (deleteEverywhere, confirmPassword) => {
            try {
              if (daemonClient.isConnected()) {
                const evs = await daemonClient.sendCommand(
                  {
                    type: 'delete_account',
                    delete_everywhere: deleteEverywhere,
                    delete_guild_messages: deleteEverywhere,
                    confirm_password: confirmPassword,
                  },
                  { silent: true, timeoutMs: 12_000 },
                );
                const err = evs.find((e) => e.type === 'error');
                if (err && err.type === 'error') {
                  const errMsg =
                    err.code === 'invalid_password'
                      ? locale === 'en'
                        ? 'Incorrect device password'
                        : 'Неверный пароль устройства'
                      : err.message ||
                        (locale === 'en' ? 'Failed to delete account' : 'Не удалось удалить аккаунт');
                  notify(errMsg);
                  return { ok: false, error: errMsg };
                }
                setProfileOverlaySection(null);
                resetSessionState();
                setLocked(true);
                await refreshLocalProfiles();
              } else {
                setProfileOverlaySection(null);
                resetSessionState();
                setLocked(true);
              }
              notify(deleteEverywhere ? t('toastDeletedEverywhere') : t('toastDeletedLocal'));
              return { ok: true };
            } catch (e) {
              const errMsg =
                e instanceof Error
                  ? e.message
                  : locale === 'en'
                    ? 'Account deletion failed'
                    : 'Ошибка при удалении аккаунта';
              notify(errMsg);
              return { ok: false, error: errMsg };
            }
          }}
          onConnectDaemon={(cfg) => handleConnectDaemon(cfg, false)}
          onDisconnectDaemon={handleDisconnectDaemon}
          onAddNodeLink={handleAddNodeLink}
          onRemoveNode={handleRemoveNode}
          onOpenNodes={() => setShowNodesModal(true)}
          onSaveUpdateSettings={handleSaveUpdateSettings}
          onCheckForUpdates={handleCheckForUpdates}
          onDownloadUpdate={handleDownloadUpdate}
          onApplyUpdate={handleApplyUpdate}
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
              avatarUrl={inspectedMember.avatarUrl}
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
                      const existingContact = contacts.find(
                        (c) => c.id === inspectedMember.id || c.runeId === inspectedMember.id,
                      );
                      const peerPrivacyActive = Boolean(
                        privacyModesEnabled && existingContact?.privacyModesEnabled,
                      );
                      if (!peerPrivacyActive) {
                        handleOpenFlatFriendDm(
                          existingContact ?? {
                            id: inspectedMember.id,
                            runeId: isHex64(inspectedMember.id) ? inspectedMember.id : undefined,
                            displayName: inspectedMember.displayName,
                            avatarUrl: inspectedMember.avatarUrl,
                            status: inspectedMember.status,
                            devices: inspectedMember.devices,
                          },
                        );
                        setInspectedMember(null);
                        return;
                      }
                      const existingWithPeer = dmChats.filter(
                        (c) => c.peerId === inspectedMember.id || c.peerRuneId === inspectedMember.id,
                      );
                      if (existingWithPeer.length === 1) {
                        setActiveDmId(existingWithPeer[0].id);
                        setMode('dm');
                        setInspectedMember(null);
                      } else {
                        setMessageTargetMember(inspectedMember);
                        setInspectedMember(null);
                      }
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

      {/* Friend Profile Viewer Modal */}
      {inspectedFriend && (
        <div className="modal-backdrop" onClick={() => setInspectedFriend(null)}>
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
              onClick={() => setInspectedFriend(null)}
              aria-label={t('close')}
            >
              <X size={15} />
            </button>
            <ProfileCard
              displayName={inspectedFriend.petname || inspectedFriend.displayName}
              title={inspectedFriend.title || 'Rune'}
              bio={inspectedFriend.bio || ''}
              avatarUrl={inspectedFriend.avatarUrl}
              status={inspectedFriend.status}
              devices={inspectedFriend.devices}
              crystalSeed={inspectedFriend.runeId || inspectedFriend.id}
              footerAction={
                <div style={{ display: 'flex', flexDirection: 'column', gap: 8 }}>
                  <button
                    type="button"
                    className="btn-primary"
                    style={{ width: '100%' }}
                    onClick={() => {
                      const existing = dmChats.filter(
                        (c) =>
                          c.peerId === inspectedFriend.id ||
                          Boolean(
                            inspectedFriend.runeId &&
                              c.peerRuneId &&
                              c.peerRuneId === inspectedFriend.runeId,
                          ),
                      );
                      const peerPrivacyActive = Boolean(
                        privacyModesEnabled && inspectedFriend.privacyModesEnabled,
                      );
                      if (existing.length === 1) {
                        setActiveDmId(existing[0].id);
                        setMode('dm');
                        setMobilePane('chat');
                      } else if (!peerPrivacyActive) {
                        handleOpenFlatFriendDm(inspectedFriend);
                        setMobilePane('chat');
                      } else {
                        setNewChatPeerId(inspectedFriend.id);
                      }
                      setInspectedFriend(null);
                    }}
                  >
                    <MessageSquare size={14} />
                    <span>{t('sendMessageBtn')}</span>
                  </button>
                  <div className="member-mod-row">
                    <button
                      type="button"
                      className="btn-ghost"
                      style={{ flex: 1, height: 32, fontSize: 12 }}
                      onClick={() => {
                        const existing = dmChats.find(
                          (c) =>
                            c.peerId === inspectedFriend.id ||
                            Boolean(
                              inspectedFriend.runeId &&
                                c.peerRuneId &&
                                c.peerRuneId === inspectedFriend.runeId,
                            ),
                        );
                        const roomKey = existing
                          ? `dm-call:${existing.id}`
                          : `dm-call:${inspectedFriend.runeId || inspectedFriend.id}`;
                        const targetId = inspectedFriend.runeId || inspectedFriend.id;
                        startOutgoingCall({
                          roomKey,
                          targetIds: targetId ? [targetId] : [],
                          targetName: inspectedFriend.petname || inspectedFriend.displayName,
                          targetAvatarUrl: inspectedFriend.avatarUrl,
                          targetCrystalSeed: inspectedFriend.runeId || inspectedFriend.id,
                          isGroup: false,
                          dmChat: existing,
                        });
                        setInspectedFriend(null);
                      }}
                    >
                      <Phone size={12.5} />
                      <span>{locale === 'en' ? 'Call' : 'Позвонить'}</span>
                    </button>
                    <button
                      type="button"
                      className="btn-ghost"
                      style={{ flex: 1, height: 32, fontSize: 12 }}
                      onClick={() => {
                        const target = inspectedFriend;
                        setInspectedFriend(null);
                        setAddFriendToGroupTarget(target);
                      }}
                    >
                      <UserPlus size={12.5} />
                      <span>{locale === 'en' ? 'Add to group' : 'В группу'}</span>
                    </button>
                  </div>
                  {(() => {
                    const existingDm = dmChats.find(
                      (c) =>
                        c.peerId === inspectedFriend.id ||
                        Boolean(
                          inspectedFriend.runeId &&
                            c.peerRuneId &&
                            c.peerRuneId === inspectedFriend.runeId,
                        ),
                    );
                    if (!existingDm) return null;
                    return (
                      <button
                        type="button"
                        className="btn-ghost"
                        style={{ width: '100%', height: 32, fontSize: 12, color: '#e08b84' }}
                        onClick={() => {
                          setInspectedFriend(null);
                          setConfirmDeleteChat(existingDm);
                        }}
                      >
                        <Trash2 size={12.5} />
                        <span>{locale === 'en' ? 'Delete chat' : 'Удалить чат'}</span>
                      </button>
                    );
                  })()}
                </div>
              }
            />
          </div>
        </div>
      )}

      {/* Guild Member "Write Message" -> Pick Existing Chat or Create New with Privacy Level */}
      {messageTargetMember && (
        <div className="modal-backdrop" onClick={() => setMessageTargetMember(null)}>
          <div className="modal-card" onClick={(e) => e.stopPropagation()}>
            <div className="modal-head">
              <h2 className="modal-title">
                {locale === 'en'
                  ? `Message ${messageTargetMember.displayName}`
                  : `Написать: ${messageTargetMember.displayName}`}
              </h2>
              <button
                type="button"
                className="icon-btn"
                onClick={() => setMessageTargetMember(null)}
              >
                <X size={16} />
              </button>
            </div>

            {(() => {
              const peerChats = dmChats.filter(
                (c) =>
                  c.peerId === messageTargetMember.id ||
                  c.peerRuneId === messageTargetMember.id,
              );
              return (
                <div style={{ display: 'flex', flexDirection: 'column', gap: 10 }}>
                  {peerChats.length > 0 && (
                    <div>
                      <div className="nav-section-title" style={{ paddingLeft: 2, marginBottom: 6 }}>
                        {locale === 'en' ? 'Existing chats' : 'Существующие чаты'}
                      </div>
                      <div style={{ display: 'flex', flexDirection: 'column', gap: 6 }}>
                        {peerChats.map((chat, idx) => (
                          <button
                            key={chat.id}
                            type="button"
                            className="selectable-row"
                            style={{ padding: '9px 12px', justifyContent: 'space-between' }}
                            onClick={() => {
                              setActiveDmId(chat.id);
                              setMode('dm');
                              setMessageTargetMember(null);
                            }}
                          >
                            <div style={{ display: 'flex', alignItems: 'center', gap: 9 }}>
                              <PrivacyIcon level={chat.chatType} size={13.5} />
                              <span style={{ fontSize: 13, color: 'var(--text-strong)' }}>
                                {chat.localAlias ||
                                  chat.title ||
                                  (idx === 0
                                    ? locale === 'en'
                                      ? 'Main'
                                      : 'Основной'
                                    : `${locale === 'en' ? 'Chat' : 'Чат'} #${idx + 1}`)}
                              </span>
                            </div>
                            <span style={{ fontSize: 11.5, color: 'var(--text-muted)' }}>
                              {privacyMeta[chat.chatType].title}
                            </span>
                          </button>
                        ))}
                      </div>
                    </div>
                  )}

                  <button
                    type="button"
                    className="btn-primary"
                    style={{ width: '100%' }}
                    onClick={() => {
                      const target = messageTargetMember;
                      setMessageTargetMember(null);
                      const existingContact = contacts.find(
                        (c) => c.id === target.id || c.runeId === target.id,
                      );
                      if (existingContact) {
                        setNewChatPeerId(existingContact.id);
                      } else {
                        // Add to contacts temporarily so NewChatModal can pick privacy & title
                        const newC: Contact = {
                          id: target.id,
                          runeId: isHex64(target.id) ? target.id : undefined,
                          displayName: target.displayName,
                          avatarUrl: target.avatarUrl,
                          status: target.status,
                          devices: target.devices,
                        };
                        setContacts((prev) =>
                          prev.some((c) => c.id === newC.id) ? prev : [newC, ...prev],
                        );
                        setNewChatPeerId(newC.id);
                      }
                    }}
                  >
                    <Plus size={14} />
                    <span>
                      {locale === 'en'
                        ? 'Create new chat (choose privacy level)'
                        : 'Создать новый чат (выбор приватности)'}
                    </span>
                  </button>
                </div>
              );
            })()}
          </div>
        </div>
      )}

      {/* Add Friend to Existing Group or Create New Group */}
      {addFriendToGroupTarget && (
        <div className="modal-backdrop" onClick={() => setAddFriendToGroupTarget(null)}>
          <div className="modal-card" onClick={(e) => e.stopPropagation()}>
            <div className="modal-head">
              <h2 className="modal-title">
                {locale === 'en'
                  ? `Add ${addFriendToGroupTarget.petname || addFriendToGroupTarget.displayName} to group`
                  : `Добавить в группу: ${addFriendToGroupTarget.petname || addFriendToGroupTarget.displayName}`}
              </h2>
              <button
                type="button"
                className="icon-btn"
                onClick={() => setAddFriendToGroupTarget(null)}
              >
                <X size={16} />
              </button>
            </div>

            {(() => {
              const eligibleGroups = groups.filter(
                (g) =>
                  !g.members.some(
                    (m) =>
                      m.id === addFriendToGroupTarget.id ||
                      m.id === addFriendToGroupTarget.runeId,
                  ),
              );
              return (
                <div style={{ display: 'flex', flexDirection: 'column', gap: 10 }}>
                  {eligibleGroups.length > 0 && (
                    <div>
                      <div className="nav-section-title" style={{ paddingLeft: 2, marginBottom: 6 }}>
                        {locale === 'en' ? 'Existing groups' : 'Существующие группы'}
                      </div>
                      <div style={{ display: 'flex', flexDirection: 'column', gap: 6 }}>
                        {eligibleGroups.map((g) => (
                          <button
                            key={g.id}
                            type="button"
                            className="selectable-row"
                            style={{ padding: '9px 12px', justifyContent: 'space-between' }}
                            onClick={() => {
                              handleInviteToGroup(g.id, addFriendToGroupTarget);
                              setAddFriendToGroupTarget(null);
                            }}
                          >
                            <div style={{ display: 'flex', alignItems: 'center', gap: 9 }}>
                              <Users size={14} color="var(--gold-hover)" />
                              <span style={{ fontSize: 13, color: 'var(--text-strong)' }}>
                                {g.localAlias || g.name}
                              </span>
                            </div>
                            <UserPlus size={13} color="var(--gold-hover)" />
                          </button>
                        ))}
                      </div>
                    </div>
                  )}

                  <button
                    type="button"
                    className="btn-primary"
                    style={{ width: '100%' }}
                    onClick={() => {
                      const targetId = addFriendToGroupTarget.id;
                      setAddFriendToGroupTarget(null);
                      setCreateGroupInitialMemberIds([targetId]);
                      setShowCreateGroup(true);
                    }}
                  >
                    <Plus size={14} />
                    <span>
                      {locale === 'en' ? 'Create new group with friend' : 'Создать новую группу'}
                    </span>
                  </button>
                </div>
              );
            })()}
          </div>
        </div>
      )}

      {newChatPeerId !== undefined && (
        <NewChatModal
          contacts={contacts}
          nodes={nodes}
          privacyModesEnabled={privacyModesEnabled}
          existingDmCountByPeer={existingDmCountByPeer}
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
          privacyModesEnabled={privacyModesEnabled}
          initialMemberIds={createGroupInitialMemberIds}
          onClose={() => {
            setShowCreateGroup(false);
            setCreateGroupInitialMemberIds(undefined);
          }}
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
          privacyModesEnabled={privacyModesEnabled}
          onClose={() => setCreateChannelKind(null)}
          onCreateChannel={handleCreateChannel}
        />
      )}

      {settingsChannelTarget && activeGuild && (
        <ChannelSettingsModal
          guild={activeGuild}
          channel={settingsChannelTarget}
          onClose={() => setSettingsChannelTarget(null)}
          onSaveChannel={async ({ channelId, name, allowedRoleIds }) => {
            if (daemonClient.isConnected() && isHex64(activeGuild.id) && isUuid(channelId)) {
              const wireAllowed =
                allowedRoleIds === null
                  ? null
                  : allowedRoleIds.map((r) => Number(r)).filter((n) => Number.isFinite(n));
              const evs = await daemonClient.sendCommand({
                type: 'update_guild_config',
                guild_id: activeGuild.id,
                rename_channel: [channelId, name],
                channel_allowed_roles: [channelId, wireAllowed],
              });
              if (!evs.some((e) => e.type === 'error')) {
                await hydrateFromDaemon();
                notify(locale === 'en' ? 'Channel updated' : 'Канал обновлён');
              }
            } else {
              setGuilds((prev) =>
                prev.map((g) =>
                  g.id === activeGuild.id
                    ? {
                        ...g,
                        channels: g.channels.map((ch) =>
                          ch.id === channelId
                            ? {
                                ...ch,
                                name,
                                isPrivate: Boolean(allowedRoleIds && allowedRoleIds.length > 0),
                                allowedRoleIds: allowedRoleIds ?? undefined,
                              }
                            : ch,
                        ),
                      }
                    : g,
                ),
              );
              notify(locale === 'en' ? 'Channel updated' : 'Канал обновлён');
            }
          }}
          onDeleteChannel={async (channelId) => {
            if (daemonClient.isConnected() && isHex64(activeGuild.id) && isUuid(channelId)) {
              const evs = await daemonClient.sendCommand({
                type: 'delete_channel',
                guild_id: activeGuild.id,
                channel_id: channelId,
              });
              if (!evs.some((e) => e.type === 'error')) {
                if ((activeGuild.forumChannelIds ?? []).includes(channelId)) {
                  const nextForums = (activeGuild.forumChannelIds ?? []).filter(
                    (id) => id !== channelId,
                  );
                  await daemonClient.sendCommand({
                    type: 'update_guild_config',
                    guild_id: activeGuild.id,
                    description: encodeGuildMeta({
                      text: activeGuild.description ?? '',
                      avatarUrl: activeGuild.avatarUrl,
                      memberStatuses: activeGuild.memberStatuses ?? {},
                      forumChannelIds: nextForums,
                    }),
                  });
                }
                await hydrateFromDaemon();
                notify(locale === 'en' ? 'Channel deleted' : 'Канал удалён');
              }
            } else {
              setGuilds((prev) =>
                prev.map((g) =>
                  g.id === activeGuild.id
                    ? { ...g, channels: g.channels.filter((ch) => ch.id !== channelId) }
                    : g,
                ),
              );
              notify(locale === 'en' ? 'Channel deleted' : 'Канал удалён');
            }
          }}
        />
      )}

      {showGuildManage && activeGuild && (
        <GuildSettingsPage
          guild={activeGuild}
          contacts={contacts}
          nodes={nodes}
          advancedMode={advancedMode}
          onClose={() => setShowGuildManage(false)}
          onSaveOverview={async (patch) => {
            const encodedDesc = encodeGuildMeta({
              text: patch.description,
              avatarUrl: patch.avatarUrl,
              memberStatuses: activeGuild.memberStatuses ?? {},
              forumChannelIds: activeGuild.forumChannelIds ?? [],
            });
            if (daemonClient.isConnected() && isHex64(activeGuild.id)) {
              const evs = await daemonClient.sendCommand({
                type: 'update_guild_config',
                guild_id: activeGuild.id,
                name: patch.name,
                description: encodedDesc,
                join_policy: toWireJoinPolicy(patch.joinPolicy),
                history_visibility: patch.historyVisibility,
              });
              if (!evs.some((e) => e.type === 'error')) {
                await hydrateFromDaemon();
                notify(locale === 'en' ? 'Guild settings saved' : 'Настройки гильдии сохранены');
              }
            } else {
              setGuilds((prev) =>
                prev.map((g) =>
                  g.id === activeGuild.id
                    ? {
                        ...g,
                        name: patch.name,
                        description: patch.description,
                        avatarUrl: patch.avatarUrl,
                        joinPolicy: patch.joinPolicy,
                        historyVisibility: patch.historyVisibility,
                      }
                    : g,
                ),
              );
              notify(locale === 'en' ? 'Guild settings saved' : 'Настройки гильдии сохранены');
            }
          }}
          onSaveRoles={async (roles: GuildRole[], defaultRolePermissions: number) => {
            if (daemonClient.isConnected() && isHex64(activeGuild.id)) {
              // Preserve existing per-member custom override roles (`id >= 100_000`)
              const existingCustomRoles = activeGuild.members
                .filter((m) => typeof m.customPermissions === 'number' && m.id !== 'me')
                .map((m) => ({
                  id: customRoleIdForMember(m.id),
                  name: `__custom:${m.id.slice(0, 8)}`,
                  permissions: m.customPermissions!,
                  color: null,
                }));
              const wireRoles = [
                ...roles.map((r) => ({
                  id: Number(r.id) || 1,
                  name: r.name,
                  permissions: r.permissions ?? ROLE_PERM.DEFAULT_MEMBER,
                  color: r.color ?? null,
                })),
                ...existingCustomRoles,
              ];
              const evs = await daemonClient.sendCommand({
                type: 'update_guild_config',
                guild_id: activeGuild.id,
                roles: wireRoles,
                default_role_permissions: defaultRolePermissions,
              });
              if (!evs.some((e) => e.type === 'error')) {
                await hydrateFromDaemon();
                notify(
                  locale === 'en' ? 'Guild roles & permissions saved' : 'Роли и права сохранены',
                );
              }
            } else {
              setGuilds((prev) =>
                prev.map((g) => (g.id === activeGuild.id ? { ...g, roles } : g)),
              );
              notify(
                locale === 'en' ? 'Guild roles & permissions saved' : 'Роли и права сохранены',
              );
            }
          }}
          onAssignMemberAccess={async ({ memberId, mode: accessMode, roleId, customPermissions }) => {
            if (daemonClient.isConnected() && isHex64(activeGuild.id) && isHex64(memberId)) {
              const targetCustomId = customRoleIdForMember(memberId);
              const sharedRolesWire = activeGuild.roles.map((r) => ({
                id: Number(r.id) || 1,
                name: r.name,
                permissions: r.permissions ?? ROLE_PERM.DEFAULT_MEMBER,
                color: r.color ?? null,
              }));
              const otherCustomRoles = activeGuild.members
                .filter(
                  (m) =>
                    m.id !== memberId &&
                    m.id !== 'me' &&
                    typeof m.customPermissions === 'number',
                )
                .map((m) => ({
                  id: customRoleIdForMember(m.id),
                  name: `__custom:${m.id.slice(0, 8)}`,
                  permissions: m.customPermissions!,
                  color: null,
                }));

              if (accessMode === 'custom') {
                const mask = customPermissions ?? ROLE_PERM.DEFAULT_MEMBER;
                const wireRoles = [
                  ...sharedRolesWire,
                  ...otherCustomRoles,
                  {
                    id: targetCustomId,
                    name: `__custom:${memberId.slice(0, 8)}`,
                    permissions: mask,
                    color: null,
                  },
                ];
                const cfgEvs = await daemonClient.sendCommand({
                  type: 'update_guild_config',
                  guild_id: activeGuild.id,
                  roles: wireRoles,
                });
                if (cfgEvs.some((e) => e.type === 'error')) return;
                const roleEvs = await daemonClient.sendCommand({
                  type: 'set_member_roles',
                  guild_id: activeGuild.id,
                  member: memberId,
                  role_ids: [targetCustomId],
                });
                if (!roleEvs.some((e) => e.type === 'error')) {
                  await hydrateFromDaemon();
                  notify(
                    locale === 'en'
                      ? 'Custom member permissions saved'
                      : 'Индивидуальные права участника сохранены',
                  );
                }
              } else {
                const numericRole = Number(roleId ?? activeGuild.defaultRoleId ?? '1');
                const roleEvs = await daemonClient.sendCommand({
                  type: 'set_member_roles',
                  guild_id: activeGuild.id,
                  member: memberId,
                  role_ids: Number.isFinite(numericRole) ? [numericRole] : [],
                });
                if (!roleEvs.some((e) => e.type === 'error')) {
                  // Clean up removed custom override role if this member previously had one
                  const hadCustom = activeGuild.members.some(
                    (m) => m.id === memberId && typeof m.customPermissions === 'number',
                  );
                  if (hadCustom) {
                    await daemonClient.sendCommand({
                      type: 'update_guild_config',
                      guild_id: activeGuild.id,
                      roles: [...sharedRolesWire, ...otherCustomRoles],
                    });
                  }
                  await hydrateFromDaemon();
                  notify(locale === 'en' ? 'Member role updated' : 'Роль участника обновлена');
                }
              }
            } else {
              setGuilds((prev) =>
                prev.map((g) =>
                  g.id === activeGuild.id
                    ? {
                        ...g,
                        members: g.members.map((m) =>
                          m.id === memberId
                            ? accessMode === 'custom'
                              ? {
                                  ...m,
                                  roleId: '',
                                  roleIds: [],
                                  customPermissions: customPermissions ?? ROLE_PERM.DEFAULT_MEMBER,
                                }
                              : {
                                  ...m,
                                  roleId: roleId ?? g.defaultRoleId ?? '1',
                                  roleIds: [roleId ?? g.defaultRoleId ?? '1'],
                                  customPermissions: undefined,
                                }
                            : m,
                        ),
                      }
                    : g,
                ),
              );
              notify(locale === 'en' ? 'Member access updated' : 'Права участника обновлены');
            }
          }}
          onSaveMemberStatus={async (memberId, statusText) => {
            const actualKey = memberId === 'me' ? currentUser.runeId : memberId;
            const nextStatuses = { ...(activeGuild.memberStatuses ?? {}) };
            if (statusText.trim()) {
              nextStatuses[actualKey] = statusText.trim();
            } else {
              delete nextStatuses[actualKey];
            }
            const encodedDesc = encodeGuildMeta({
              text: activeGuild.description ?? '',
              avatarUrl: activeGuild.avatarUrl,
              memberStatuses: nextStatuses,
              forumChannelIds: activeGuild.forumChannelIds ?? [],
            });
            if (daemonClient.isConnected() && isHex64(activeGuild.id)) {
              const evs = await daemonClient.sendCommand({
                type: 'update_guild_config',
                guild_id: activeGuild.id,
                description: encodedDesc,
              });
              if (!evs.some((e) => e.type === 'error')) {
                await hydrateFromDaemon();
                notify(locale === 'en' ? 'Member status saved' : 'Личный статус обновлён');
              }
            } else {
              setGuilds((prev) =>
                prev.map((g) =>
                  g.id === activeGuild.id
                    ? {
                        ...g,
                        memberStatuses: nextStatuses,
                        members: g.members.map((m) =>
                          m.id === memberId
                            ? { ...m, guildStatus: statusText.trim() || undefined, title: statusText.trim() || m.title }
                            : m,
                        ),
                      }
                    : g,
                ),
              );
              notify(locale === 'en' ? 'Member status saved' : 'Личный статус обновлён');
            }
          }}
          onBanMember={(memberId, displayName) => {
            const member = activeGuild.members.find((m) => m.id === memberId);
            if (member) {
              handleBanMember(member);
            } else {
              handleBanMember({
                id: memberId,
                displayName,
                title: '',
                bio: '',
                roleId: '1',
                status: 'offline',
                devices: [],
              });
            }
          }}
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
            const nextVal = !activeGuild.autoFailover;
            if (daemonClient.isConnected() && isHex64(activeGuild.id)) {
              void daemonClient
                .sendCommand({
                  type: 'update_guild_config',
                  guild_id: activeGuild.id,
                  auto_failover: nextVal,
                })
                .then(() => hydrateFromDaemon());
            }
            setGuilds((prev) =>
              prev.map((g) =>
                g.id === activeGuild.id ? { ...g, autoFailover: nextVal } : g,
              ),
            );
            notify(nextVal ? t('toastFailoverOn') : t('toastFailoverOff'));
          }}
          onMigrateGuildNode={handleMigrateGuildNode}
          onNotify={notify}
        />
      )}

      {promptModal && (
        <div className="modal-backdrop" onClick={() => setPromptModal(null)}>
          <form
            className="modal-card"
            style={{ maxWidth: 420 }}
            onClick={(e) => e.stopPropagation()}
            onSubmit={(e) => {
              e.preventDefault();
              if (!promptModal.allowEmpty && !promptInputValue.trim()) return;
              const current = promptModal;
              const val = promptInputValue;
              setPromptModal(null);
              void current.onSubmit(val);
            }}
          >
            <div className="modal-head">
              <h2 className="modal-title">{promptModal.title}</h2>
              <button
                type="button"
                className="icon-btn"
                onClick={() => setPromptModal(null)}
                aria-label={t('close')}
              >
                <X size={16} />
              </button>
            </div>
            {promptModal.description && (
              <p
                style={{
                  margin: '0 0 12px',
                  fontSize: 13,
                  color: 'var(--text-secondary)',
                  lineHeight: 1.45,
                }}
              >
                {promptModal.description}
              </p>
            )}
            <input
              className="field-input"
              type={promptModal.inputType ?? 'text'}
              value={promptInputValue}
              onChange={(e) => setPromptInputValue(e.target.value)}
              placeholder={promptModal.placeholder}
              autoFocus
              style={{ width: '100%', height: 38, marginBottom: 16 }}
            />
            <div style={{ display: 'flex', justifyContent: 'flex-end', gap: 8 }}>
              <button
                type="button"
                className="btn-ghost"
                onClick={() => setPromptModal(null)}
              >
                {t('cancel')}
              </button>
              <button
                type="submit"
                className="btn-primary"
                disabled={!promptModal.allowEmpty && !promptInputValue.trim()}
              >
                {promptModal.confirmLabel ?? (locale === 'en' ? 'OK' : 'Готово')}
              </button>
            </div>
          </form>
        </div>
      )}

      {confirmDeleteChat && (
        <div className="modal-backdrop" onClick={() => setConfirmDeleteChat(null)}>
          <div
            className="modal-card"
            style={{ maxWidth: 420 }}
            onClick={(e) => e.stopPropagation()}
          >
            <div className="modal-head">
              <h2 className="modal-title">
                {locale === 'en' ? 'Delete chat?' : 'Удалить чат?'}
              </h2>
              <button
                type="button"
                className="icon-btn"
                onClick={() => setConfirmDeleteChat(null)}
                aria-label={t('close')}
              >
                <X size={16} />
              </button>
            </div>
            <p
              style={{
                margin: '0 0 18px',
                fontSize: 13.5,
                color: 'var(--text-secondary)',
                lineHeight: 1.5,
              }}
            >
              {locale === 'en'
                ? `Are you sure you want to delete the chat "${confirmDeleteChat.localAlias || confirmDeleteChat.title || privacyMeta[confirmDeleteChat.chatType].title}" with ${confirmDeleteChat.peerName}? Local message history for this chat will be permanently removed.`
                : `Вы уверены, что хотите удалить чат «${confirmDeleteChat.localAlias || confirmDeleteChat.title || privacyMeta[confirmDeleteChat.chatType].title}» с ${confirmDeleteChat.peerName}? Локальная история сообщений этого чата будет удалена без возможности восстановления.`}
            </p>
            <div style={{ display: 'flex', justifyContent: 'flex-end', gap: 8 }}>
              <button
                type="button"
                className="btn-ghost"
                onClick={() => setConfirmDeleteChat(null)}
              >
                {t('cancel')}
              </button>
              <button
                type="button"
                className="btn-danger"
                onClick={() => {
                  const target = confirmDeleteChat;
                  setConfirmDeleteChat(null);
                  handleDeleteDmChat(target);
                }}
              >
                {locale === 'en' ? 'Delete chat' : 'Удалить чат'}
              </button>
            </div>
          </div>
        </div>
      )}

      {incomingCallInvite && (
        <div className="incoming-call-banner" role="alert">
          <div>
            <div style={{ fontSize: 13, fontWeight: 600, color: 'var(--text-strong)' }}>
              {incomingCallInvite.callType === 'guild' || incomingCallInvite.guildId
                ? locale === 'en'
                  ? 'Voice channel invite'
                  : 'Приглашение в голосовой канал'
                : locale === 'en'
                  ? 'Incoming call'
                  : 'Входящий звонок'}
            </div>
            <div style={{ fontSize: 12, color: 'var(--text-muted)', marginTop: 2 }}>
              {incomingCallInvite.senderName}
              {incomingCallInvite.roomLabel &&
              incomingCallInvite.roomLabel !== incomingCallInvite.senderName
                ? ` → ${incomingCallInvite.roomLabel}`
                : ''}
            </div>
          </div>
          <div style={{ display: 'flex', gap: 6 }}>
            <button
              type="button"
              className="btn-primary"
              style={{ height: 32, padding: '0 13px', fontSize: 12 }}
              onClick={() => {
                const inv = incomingCallInvite;
                setIncomingCallInvite(null);
                if (recentCallTimerRef.current !== null) {
                  window.clearTimeout(recentCallTimerRef.current);
                  recentCallTimerRef.current = null;
                }
                setRecentCallBanner(null);
                if (isHex64(inv.senderId)) {
                  const callNodeHints: CallSignalingNodeHint[] = nodesRef.current
                    .filter(
                      (n) =>
                        n.nodeEndpoint &&
                        !isLoopbackEndpoint(n.nodeEndpoint) &&
                        n.reachable !== false,
                    )
                    .map((n) => ({
                      node_id: n.nodeEndpoint!.node_id,
                      api_url: n.nodeEndpoint!.api_url,
                      relay_url: n.nodeEndpoint!.relay_url,
                      direct_addrs: n.nodeEndpoint!.direct_addrs,
                    }));
                  voiceRtcRef.current?.sendCallAccept(
                    inv.senderId,
                    inv.roomId,
                    currentUser.displayName,
                    callNodeHints,
                    inv.callId,
                  );
                }
                if (inv.callId) dismissedCallIdsRef.current.add(inv.callId);
                setVoiceViewMode('room');
                setMobilePane('chat');
                const callerPeers = isHex64(inv.senderId) ? [inv.senderId] : [];
                if (inv.guildId && inv.channelId) {
                  setMode('guild');
                  setActiveGuildId(inv.guildId);
                  void joinVoiceRoomKey(inv.channelId, callerPeers, inv.callId);
                } else {
                  void joinVoiceRoomKey(inv.roomId, callerPeers, inv.callId);
                }
              }}
            >
              <Phone size={12.5} />
              <span>{locale === 'en' ? 'Accept' : 'Принять'}</span>
            </button>
            <button
              type="button"
              className="btn-danger"
              style={{ height: 32, padding: '0 11px', fontSize: 12 }}
              onClick={() => {
                const inv = incomingCallInvite;
                if (inv.callId) dismissedCallIdsRef.current.add(inv.callId);
                dismissedRoomUntilRef.current.set(inv.roomId, Date.now() + 10_000);
                setIncomingCallInvite(null);
                if (isHex64(inv.senderId)) {
                  voiceRtcRef.current?.sendCallDecline(
                    inv.senderId,
                    inv.roomId,
                    currentUser.displayName,
                    inv.callId,
                  );
                }
              }}
              title={locale === 'en' ? 'Decline' : 'Отклонить'}
            >
              <PhoneOff size={12.5} />
            </button>
          </div>
        </div>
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
