/**
 * Centralized `DaemonEvent` dispatcher extracted from `App.tsx`.
 * Keeps React state updates, unread counters, notifications, RAM scrubbing on lock/burn,
 * and multi-device voice state synchronization in one clean, auditable module.
 */

import type React from 'react';
import {
  daemonClient,
  type DaemonEvent,
  fromWirePrivacy,
  isHex64,
  type VoiceStateWire,
} from '../api/daemonClient';
import {
  formatNodeHost,
  formatUnixClock,
  isLoopbackEndpoint,
  isPrivateNetworkEndpoint,
} from '../api/hydrator';
import {
  scrubSecretMessagesFromMemory,
  scrubSuperSecretMessagesForPeer,
} from '../hooks/useDaemonSync';
import type { Locale } from '../i18n';
import type { RemotePeerMedia, VoiceRtcManager } from '../media/voiceRtc';
import type {
  ChatMessage,
  Contact,
  DirectChat,
  ExploreGuildItem,
  GroupChat,
  Guild,
  GuildMember,
  LocalProfile,
  NodeDescriptor,
  PrivacyLevel,
  UpdateProgressState,
  UpdateSettingsState,
  UpdateSourceMode,
  UpdateStatusState,
} from '../types/rune';
import {
  decodeBioWithAvatar,
  getAndroidBridge,
  type NotificationSettings,
  playNotificationChime,
  showOsNotification,
} from '../utils/profileMeta';
import { decodeRichMessage, previewFromRichBody } from '../utils/richMessage';
import { formatNowTime, isPrivateNodeMode, wireScopeToUiKey } from './appHelpers';

export interface DaemonEventHandlerContext {
  locale: Locale;
  t: (key: 'voiceMessageLabel' | 'toastVoiceTransferred' | 'toastBurnedBoth') => string;
  privacyMeta: Record<PrivacyLevel, { title: string }>;
  scheduleHydrate: () => void;
  hydrateFromDaemon: () => Promise<void>;
  refreshLocalProfiles: () => Promise<void>;
  resetSessionState: () => void;
  queryPresenceNow: () => void;
  applyOnlinePeers: (onlineIds: string[]) => void;
  applyGuildVoiceStates: (guildId: string, states: VoiceStateWire[]) => void;
  migratePendingDmScope: (tempId: string, realId: string) => void;
  toWireVoiceRoomId: (joinedKey: string) => string;
  stopCamera: () => void;
  notify: (text: string) => void;

  // Refs
  nodesRef: React.MutableRefObject<NodeDescriptor[]>;
  activeGuildIdRef: React.MutableRefObject<string | null>;
  voiceRtcRef: React.MutableRefObject<VoiceRtcManager | null>;
  recentlyDeletedFriendIdsRef: React.MutableRefObject<Map<string, number>>;
  contactsRef: React.MutableRefObject<Contact[]>;
  currentUserRef: React.MutableRefObject<LocalProfile>;
  guildsRef: React.MutableRefObject<Guild[]>;
  dmChatsRef: React.MutableRefObject<DirectChat[]>;
  groupsRef: React.MutableRefObject<GroupChat[]>;
  seenMessageIdsRef: React.MutableRefObject<Set<string>>;
  recentWsMsgIdsRef: React.MutableRefObject<Map<string, number>>;
  pendingSendPayloadsRef: React.MutableRefObject<Map<string, unknown>>;
  activeScopeIdRef: React.MutableRefObject<string>;
  notificationSettingsRef: React.MutableRefObject<NotificationSettings>;
  pendingDmMetaRef: React.MutableRefObject<
    Map<string, { peerRuneId: string; chatType: PrivacyLevel }>
  >;
  voiceLifecycleEpochRef: React.MutableRefObject<number>;
  joinedVoiceChannelIdRef: React.MutableRefObject<string | null>;
  stopScreenShareRef: React.MutableRefObject<(silent?: boolean, noBanner?: boolean) => void>;
  stopMusicSessionRef: React.MutableRefObject<() => void>;
  remoteVoiceMediaRef: React.MutableRefObject<Record<string, RemotePeerMedia>>;
  voiceStatesByRoomRef: React.MutableRefObject<Record<string, VoiceStateWire[]>>;
  soloDmAutoCloseTimerRef: React.MutableRefObject<number | null>;

  // Setters
  setLocked: React.Dispatch<React.SetStateAction<boolean>>;
  setSecretUnlocked: React.Dispatch<React.SetStateAction<boolean>>;
  setMessagesByScope: React.Dispatch<React.SetStateAction<Record<string, ChatMessage[]>>>;
  setNodes: React.Dispatch<React.SetStateAction<NodeDescriptor[]>>;
  setUpdateSettings: React.Dispatch<React.SetStateAction<UpdateSettingsState>>;
  setUpdateStatus: React.Dispatch<React.SetStateAction<UpdateStatusState | null>>;
  setUpdateProgress: React.Dispatch<React.SetStateAction<UpdateProgressState | null>>;
  setContacts: React.Dispatch<React.SetStateAction<Contact[]>>;
  setDmChats: React.Dispatch<React.SetStateAction<DirectChat[]>>;
  setGroups: React.Dispatch<React.SetStateAction<GroupChat[]>>;
  setGuilds: React.Dispatch<React.SetStateAction<Guild[]>>;
  setVoiceStatesByRoom: React.Dispatch<React.SetStateAction<Record<string, VoiceStateWire[]>>>;
  setFreshMessageId: React.Dispatch<React.SetStateAction<string | null>>;
  setActiveDmId: React.Dispatch<React.SetStateAction<string | null>>;
  setActiveGuildId: React.Dispatch<React.SetStateAction<string | null>>;
  setWatchedStreamPeerIds: React.Dispatch<React.SetStateAction<string[]>>;
  setRemoteVoiceMedia: React.Dispatch<React.SetStateAction<Record<string, RemotePeerMedia>>>;
  setJoinedVoiceChannelId: React.Dispatch<React.SetStateAction<string | null>>;
  setVoiceViewMode: React.Dispatch<React.SetStateAction<'room' | 'chat'>>;
  setExploreGuilds: React.Dispatch<React.SetStateAction<ExploreGuildItem[]>>;
}

export function createDaemonEventHandler(
  ctx: DaemonEventHandlerContext,
): (ev: DaemonEvent) => void {
  const {
    locale,
    t,
    privacyMeta,
    scheduleHydrate,
    hydrateFromDaemon,
    refreshLocalProfiles,
    resetSessionState,
    queryPresenceNow,
    applyOnlinePeers,
    applyGuildVoiceStates,
    migratePendingDmScope,
    toWireVoiceRoomId,
    stopCamera,
    notify,
  } = ctx;

  return (ev: DaemonEvent) => {
    switch (ev.type) {
      case 'profile_locked':
        resetSessionState();
        ctx.setLocked(true);
        void refreshLocalProfiles();
        break;
      case 'secret_layer_locked':
        ctx.setSecretUnlocked(false);
        // Immediately scrub ALL `privacyLevel === 'secret'` plaintext from React RAM!
        ctx.setMessagesByScope((prev) => scrubSecretMessagesFromMemory(prev));
        break;
      case 'resync_required': {
        scheduleHydrate();
        queryPresenceNow();
        // Also pull fresh mailbox + active guild envelopes immediately after WS reconnect/lag!
        if (daemonClient.isConnected()) {
          const externalNodes = ctx.nodesRef.current.filter(
            (n) => n.nodeEndpoint && !isLoopbackEndpoint(n.nodeEndpoint),
          );
          for (const n of externalNodes) {
            if (!n.nodeEndpoint) continue;
            void daemonClient
              .sendCommand(
                { type: 'sync_mailbox', node: n.nodeEndpoint, after_seq: 0 },
                { silent: true, timeoutMs: 6000 },
              )
              .catch(() => {});
          }
          const gid = ctx.activeGuildIdRef.current;
          if (gid && isHex64(gid)) {
            void daemonClient
              .sendCommand(
                { type: 'sync_guild', guild_id: gid, after_seq: 0 },
                { silent: true, timeoutMs: 6000 },
              )
              .catch(() => {});
          }
        }
        break;
      }
      case 'call_signals':
        for (const pkt of ev.signals) {
          void ctx.voiceRtcRef.current?.handleSignalPacket(pkt);
        }
        break;
      case 'account_wiped':
        resetSessionState();
        ctx.setLocked(true);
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
        ctx.setNodes((prev) => {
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
          ctx.nodesRef.current = next;
          return next;
        });
        break;
      }
      case 'update_settings': {
        ctx.setUpdateSettings({
          mode: ev.mode as UpdateSourceMode,
          autoCheck: ev.auto_check,
          seedUpdatesP2p: ev.seed_updates_p2p,
          customManifestUrl: ev.custom_manifest_url,
        });
        break;
      }
      case 'update_status': {
        ctx.setUpdateStatus({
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
          ctx.setUpdateProgress(null);
        }
        break;
      }
      case 'update_progress': {
        ctx.setUpdateProgress({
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
        ctx.recentlyDeletedFriendIdsRef.current.delete(ev.rune_id);
        const alreadyKnown = ctx.contactsRef.current.some(
          (c) => c.id === ev.rune_id || c.runeId === ev.rune_id,
        );
        if (!alreadyKnown && ev.rune_id !== ctx.currentUserRef.current.runeId) {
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
        ctx.setContacts((prev) =>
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
        ctx.setDmChats((prev) =>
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
        ctx.setVoiceStatesByRoom((prev) => ({ ...prev, [ev.room_id]: ev.states }));
        break;
      }
      case 'message_received': {
        const uiKey = wireScopeToUiKey(ev.scope_id, ev.channel_id);
        const isMe = ev.sender === ctx.currentUserRef.current.runeId;
        const contact = ctx.contactsRef.current.find(
          (c) => c.runeId === ev.sender || c.id === ev.sender,
        );
        let memberMatch: GuildMember | undefined;
        if (!contact) {
          for (const g of ctx.guildsRef.current) {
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
            ? ctx.currentUserRef.current.displayName
            : contact?.petname ||
              contact?.displayName ||
              memberMatch?.displayName ||
              `${ev.sender.slice(0, 8)}…`,
          senderAvatarUrl: isMe
            ? ctx.currentUserRef.current.avatarUrl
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
        const isBrandNew = !ctx.seenMessageIdsRef.current.has(msg.id);
        if (isBrandNew) {
          ctx.seenMessageIdsRef.current.add(msg.id);
          if (ctx.seenMessageIdsRef.current.size > 4000) {
            const oldest = ctx.seenMessageIdsRef.current.values().next().value;
            if (oldest) ctx.seenMessageIdsRef.current.delete(oldest);
          }
        }
        ctx.recentWsMsgIdsRef.current.set(msg.id, Date.now());
        if (ctx.recentWsMsgIdsRef.current.size > 400) {
          const oldestKey = ctx.recentWsMsgIdsRef.current.keys().next().value;
          if (oldestKey) ctx.recentWsMsgIdsRef.current.delete(oldestKey);
        }
        ctx.setMessagesByScope((prev) => {
          const list = prev[uiKey] ?? [];
          if (list.some((m) => m.id === msg.id)) return prev;
          if (isMe) {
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
              ctx.pendingSendPayloadsRef.current.delete(replacedId);
              const nextList = [...list];
              nextList[optIdx] = msg;
              return { ...prev, [uiKey]: nextList };
            }
          }
          return { ...prev, [uiKey]: [...list, msg] };
        });
        ctx.setFreshMessageId(msg.id);

        const isViewingThisScope =
          ctx.activeScopeIdRef.current === uiKey &&
          typeof document !== 'undefined' &&
          document.visibilityState === 'visible';

        if (!isMe && isBrandNew) {
          const nCfg = ctx.notificationSettingsRef.current;
          const isMutedScope = nCfg.mutedScopes.includes(uiKey);
          const isDm = ev.scope_id.startsWith('dm:');
          const isWhisper = Boolean(rich.whisperTo && rich.whisperTo.length > 0);
          const myNameLower = ctx.currentUserRef.current.displayName.toLowerCase();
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

          if (shouldNotify) {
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
        const shouldIncrementUnread = !isMe && isBrandNew && !isViewingThisScope;
        if (ev.scope_id.startsWith('dm:')) {
          ctx.setDmChats((prev) =>
            prev.map((c) =>
              c.id === uiKey
                ? {
                    ...c,
                    lastMessagePreview: preview,
                    lastActivity: createdClock,
                    unreadCount: shouldIncrementUnread ? c.unreadCount + 1 : c.unreadCount,
                  }
                : c,
            ),
          );
        } else if (ev.scope_id.startsWith('group:')) {
          ctx.setGroups((prev) =>
            prev.map((g) =>
              g.id === uiKey
                ? {
                    ...g,
                    lastMessagePreview: `${msg.senderName}: ${preview}`,
                    lastActivity: createdClock,
                    unreadCount: shouldIncrementUnread ? g.unreadCount + 1 : g.unreadCount,
                  }
                : g,
            ),
          );
        } else if (ev.scope_id.startsWith('guild:') && shouldIncrementUnread) {
          const targetGuildId = ev.scope_id.slice('guild:'.length);
          ctx.setGuilds((prev) =>
            prev.map((g) =>
              g.id === targetGuildId
                ? {
                    ...g,
                    unreadTotal: g.unreadTotal + 1,
                    channels: g.channels.map((ch) =>
                      ch.id === uiKey ? { ...ch, unreadCount: (ch.unreadCount ?? 0) + 1 } : ch,
                    ),
                  }
                : g,
            ),
          );
        }

        if (
          (ev.scope_id.startsWith('dm:') &&
            !ctx.dmChatsRef.current.some((c) => c.id === uiKey)) ||
          (ev.scope_id.startsWith('group:') &&
            !ctx.groupsRef.current.some((g) => g.id === uiKey))
        ) {
          void hydrateFromDaemon();
        }
        break;
      }
      case 'receipt_updated': {
        if (ev.by === ctx.currentUserRef.current.runeId) break;
        const nextStatus = ev.status === 'Read' ? 'read' : 'delivered';
        const isRead = ev.status === 'Read';
        ctx.setMessagesByScope((prev) => {
          let changed = false;
          const next: Record<string, ChatMessage[]> = {};
          for (const [scopeKey, list] of Object.entries(prev)) {
            let scopeChanged = false;
            const updatedList = list.map((m) => {
              if (m.id !== ev.msg_id) return m;
              let nextReceiptStatus = m.receiptStatus;
              if (
                m.senderId === 'me' &&
                m.receiptStatus !== 'read' &&
                m.receiptStatus !== nextStatus
              ) {
                nextReceiptStatus = nextStatus as ChatMessage['receiptStatus'];
              }
              let nextReadBy = m.readBy;
              if (isRead && ev.by !== m.senderId) {
                const prevReaders = m.readBy ?? [];
                const idx = prevReaders.findIndex((r) => r.userId === ev.by);
                if (idx < 0) {
                  nextReadBy = [...prevReaders, { userId: ev.by, readAt: ev.at }];
                } else if (ev.at > prevReaders[idx].readAt) {
                  nextReadBy = prevReaders.map((r, i) =>
                    i === idx ? { ...r, readAt: ev.at } : r,
                  );
                }
              }
              if (nextReceiptStatus === m.receiptStatus && nextReadBy === m.readBy) {
                return m;
              }
              scopeChanged = true;
              changed = true;
              return {
                ...m,
                receiptStatus: nextReceiptStatus,
                ...(nextReadBy !== undefined ? { readBy: nextReadBy } : {}),
              };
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
        ctx.setMessagesByScope((prev) => ({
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
        ctx.setMessagesByScope((prev) => ({
          ...prev,
          [uiKey]: (prev[uiKey] ?? []).filter((m) => m.id !== ev.msg_id),
        }));
        break;
      }
      case 'dm_chat_deleted': {
        const key = ev.chat_id ?? ev.peer;
        ctx.setDmChats((prev) => prev.filter((c) => c.id !== key));
        ctx.setMessagesByScope((prev) => {
          const next = { ...prev };
          delete next[key];
          return next;
        });
        ctx.setActiveDmId((prev) => (prev === key ? null : prev));
        break;
      }
      case 'guild_left': {
        ctx.setGuilds((prev) => prev.filter((g) => g.id !== ev.guild_id));
        ctx.setActiveGuildId((prev) => (prev === ev.guild_id ? null : prev));
        break;
      }
      case 'dm_chat_created': {
        const level = fromWirePrivacy(ev.chat_level);
        const peer = ctx.contactsRef.current.find(
          (c) => c.runeId === ev.peer || c.id === ev.peer,
        );
        let matchedTempId: string | null = null;
        for (const [tid, meta] of ctx.pendingDmMetaRef.current.entries()) {
          if (meta.peerRuneId === ev.peer && meta.chatType === level) {
            matchedTempId = tid;
            ctx.pendingDmMetaRef.current.delete(tid);
            break;
          }
        }
        ctx.setDmChats((prev) => {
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
        for (const n of ctx.nodesRef.current) {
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
        ctx.setDmChats((prev) =>
          prev.map((c) =>
            (ev.chat_id && c.id === ev.chat_id) || c.peerRuneId === ev.peer
              ? { ...c, chatType: newLvl }
              : c,
          ),
        );
        break;
      }
      case 'voice_state_updated': {
        const st = ev.state;
        const selfId = ctx.currentUserRef.current.runeId;
        if (ev.transferred_from_other_device) {
          notify(t('toastVoiceTransferred'));
          if (st.rune_id === selfId && ctx.joinedVoiceChannelIdRef.current) {
            ctx.voiceLifecycleEpochRef.current += 1;
            ctx.joinedVoiceChannelIdRef.current = null;
            ctx.stopScreenShareRef.current(false, true);
            stopCamera();
            ctx.stopMusicSessionRef.current();
            ctx.setWatchedStreamPeerIds([]);
            ctx.remoteVoiceMediaRef.current = {};
            ctx.setRemoteVoiceMedia({});
            ctx.voiceRtcRef.current?.leaveRoom();
            ctx.setJoinedVoiceChannelId(null);
            ctx.setVoiceViewMode('chat');
          }
        }
        const prevRoomList = ctx.voiceStatesByRoomRef.current[st.room_id] ?? [];
        const existingForUser = prevRoomList.find((x) => x.rune_id === st.rune_id);
        if (existingForUser && st.session_seq < existingForUser.session_seq) {
          break;
        }
        if (
          existingForUser &&
          existingForUser.active &&
          !st.active &&
          existingForUser.device_id !== st.device_id
        ) {
          break;
        }
        const filteredRoom = prevRoomList.filter((x) => x.rune_id !== st.rune_id);
        const nextRoomList = st.active ? [...filteredRoom, st] : filteredRoom;
        ctx.setVoiceStatesByRoom((prev) => {
          const curList = prev[st.room_id] ?? [];
          const curUser = curList.find((x) => x.rune_id === st.rune_id);
          if (curUser && st.session_seq < curUser.session_seq) return prev;
          if (curUser && curUser.active && !st.active && curUser.device_id !== st.device_id) {
            return prev;
          }
          const rest = curList.filter((x) => x.rune_id !== st.rune_id);
          return { ...prev, [st.room_id]: st.active ? [...rest, st] : rest };
        });
        const activeJoinedNow = ctx.joinedVoiceChannelIdRef.current;
        if (activeJoinedNow && toWireVoiceRoomId(activeJoinedNow) === st.room_id) {
          const activePeers = nextRoomList.filter((x) => x.active).map((x) => x.rune_id);
          if (
            activePeers.some((pid) => pid !== selfId) &&
            ctx.soloDmAutoCloseTimerRef.current !== null
          ) {
            window.clearTimeout(ctx.soloDmAutoCloseTimerRef.current);
            ctx.soloDmAutoCloseTimerRef.current = null;
          }
          ctx.voiceRtcRef.current?.syncPeers(activePeers);
        }
        if (st.room_id.startsWith('voice:guild:')) {
          const parts = st.room_id.split(':');
          const gid = parts[2];
          const chId = parts.slice(3).join(':');
          if (gid && chId) {
            const peerTag = st.rune_id === selfId ? 'me' : st.rune_id;
            ctx.setGuilds((prev) =>
              prev.map((g) => {
                if (g.id !== gid) return g;
                return {
                  ...g,
                  channels: g.channels.map((ch) => {
                    if (ch.kind !== 'voice') return ch;
                    const filtered = (ch.voicePeers ?? []).filter(
                      (p) => p !== peerTag && p !== st.rune_id,
                    );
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
        const burnedIds = ctx.dmChatsRef.current
          .filter(
            (c) =>
              c.chatType === 'super_secret' &&
              (c.peerRuneId === ev.peer || c.peerId === ev.peer),
          )
          .map((c) => c.id);
        const allPeerDmIds = ctx.dmChatsRef.current
          .filter((c) => c.peerRuneId === ev.peer || c.peerId === ev.peer)
          .map((c) => c.id);
        if (burnedIds.length > 0) {
          ctx.setDmChats((prev) => prev.filter((c) => !burnedIds.includes(c.id)));
          ctx.setActiveDmId((curr) => (curr && burnedIds.includes(curr) ? null : curr));
        }
        ctx.setMessagesByScope((m) =>
          scrubSuperSecretMessagesForPeer(m, ev.peer, burnedIds, allPeerDmIds),
        );
        if (burnedIds.length > 0 || allPeerDmIds.length > 0) {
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
        ctx.setExploreGuilds(mapped);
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
  };
}
