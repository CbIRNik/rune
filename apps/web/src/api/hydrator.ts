import {
  CUSTOM_MEMBER_ROLE_ID_MIN,
  DEFAULT_PRIVACY_SETTINGS,
  DEFAULT_WIPE_POLICY,
  ChatMessage,
  Contact,
  DirectChat,
  GROUP_PERM,
  GroupChat,
  Guild,
  LocalProfile,
  NodeDescriptor,
  PairedDevice,
  ReceiptStatus,
  VaultSyncMode,
} from '../types/rune';
import { decodeBioWithAvatar, decodeGuildMeta } from '../utils/profileMeta';
import { decodeRichMessage } from '../utils/richMessage';
import {
  fromWirePrivacy,
  GroupConfigWire,
  GuildSnapshotWire,
  HydratedMessageWire,
  NodeEndpointWire,
  WireJoinPolicy,
  WireVaultSyncMode,
  WorkspaceSnapshotWire,
} from './daemonClient';

const RUNE_GLYPHS = [
  'othala',
  'algiz',
  'thurisaz',
  'ansuz',
  'tiwaz',
  'ingwaz',
  'sowilo',
  'raidho',
] as const;

export function deterministicGlyphForId(seed: string): string {
  let acc = 0;
  for (let i = 0; i < seed.length; i += 1) {
    acc = (acc * 31 + seed.charCodeAt(i)) >>> 0;
  }
  return RUNE_GLYPHS[acc % RUNE_GLYPHS.length];
}

export function formatUnixClock(tsSeconds: number): string {
  if (!Number.isFinite(tsSeconds) || tsSeconds <= 0) return '';
  const d = new Date(tsSeconds * 1000);
  return `${String(d.getHours()).padStart(2, '0')}:${String(d.getMinutes()).padStart(2, '0')}`;
}

export function fromWireJoinPolicy(policy: WireJoinPolicy): Guild['joinPolicy'] {
  switch (policy) {
    case 'Public':
      return 'Открытая';
    case 'Knock':
      return 'По заявке';
    default:
      return 'Закрытая';
  }
}

export function toWireJoinPolicy(policy: Guild['joinPolicy']): WireJoinPolicy {
  switch (policy) {
    case 'Открытая':
      return 'Public';
    case 'По заявке':
      return 'Knock';
    default:
      return 'Private';
  }
}

export function fromWireVaultMode(mode: WireVaultSyncMode): VaultSyncMode {
  switch (mode) {
    case 'Manual':
      return 'manual';
    case 'Auto':
      return 'auto';
    case 'AutoAndManual':
      return 'auto_and_manual';
    default:
      return 'off';
  }
}

export function toWireVaultMode(mode: VaultSyncMode): WireVaultSyncMode {
  switch (mode) {
    case 'manual':
      return 'Manual';
    case 'auto':
      return 'Auto';
    case 'auto_and_manual':
      return 'AutoAndManual';
    default:
      return 'Disabled';
  }
}

export function formatNodeHost(ep: NodeEndpointWire): string {
  if (ep.api_url) {
    return ep.api_url.replace(/^https?:\/\//i, '').replace(/\/+$/, '');
  }
  if (ep.direct_addrs.length > 0) return ep.direct_addrs[0];
  return `${ep.node_id.slice(0, 10)}…`;
}

export function isLoopbackEndpoint(ep: NodeEndpointWire): boolean {
  const url = (ep.api_url || '').toLowerCase();
  return (
    url.includes('://127.0.0.1') ||
    url.includes('://localhost') ||
    url.includes('://[::1]')
  );
}

export function isPrivateNetworkEndpoint(ep: NodeEndpointWire): boolean {
  const host = formatNodeHost(ep).split(':')[0].toLowerCase();
  if (
    host === 'localhost' ||
    host.endsWith('.local') ||
    host.endsWith('.ts.net') ||
    host.startsWith('127.') ||
    host.startsWith('10.') ||
    host.startsWith('192.168.')
  ) {
    return true;
  }
  const octets = host.split('.').map((p) => Number(p));
  if (octets.length === 4 && octets.every((n) => Number.isInteger(n) && n >= 0 && n <= 255)) {
    // 100.64.0.0/10 (Tailscale CGNAT) or 172.16.0.0/12 (RFC1918)
    if (octets[0] === 100 && octets[1] >= 64 && octets[1] <= 127) return true;
    if (octets[0] === 172 && octets[1] >= 16 && octets[1] <= 31) return true;
  }
  return false;
}

export function nodeEndpointToDescriptor(
  ep: NodeEndpointWire,
  idx: number,
  isHome: boolean,
  vaultNodes: NodeEndpointWire[],
): NodeDescriptor {
  const host = formatNodeHost(ep);
  const isLocal = isLoopbackEndpoint(ep);
  const looksPrivate = isLocal || isPrivateNetworkEndpoint(ep);
  return {
    id: ep.node_id,
    name: host,
    address: ep.api_url || host,
    mode: looksPrivate ? 'private' : 'public',
    isHome,
    isEmbedded: false,
    pingMs: isLocal ? 1 : 28 + idx * 7,
    uptime: '—',
    maxBlobMb: 25,
    vaultStored: vaultNodes.some((n) => n.node_id === ep.node_id),
    nodeEndpoint: ep,
  };
}

export function dmWireScopeId(peerRuneId: string, chatId?: string | null): string {
  return chatId ? `dm:${peerRuneId}:${chatId}` : `dm:${peerRuneId}`;
}

export function guildWireScopeId(guildId: string): string {
  return `guild:${guildId}`;
}

export function groupWireScopeId(groupId: string): string {
  return `group:${groupId}`;
}

export interface HydratedWorkspaceState {
  profile: LocalProfile;
  guilds: Guild[];
  contacts: Contact[];
  dmChats: DirectChat[];
  groups: GroupChat[];
  nodes: NodeDescriptor[];
  vaultMode: VaultSyncMode;
  secretConfigured: boolean;
  secretUnlocked: boolean;
  contactRuneLink: string;
  p2pAddrJson: string | null;
  clientPrefsJson: string | null;
  selfCardPrivacyModesEnabled: boolean;
}

export function hydrateWorkspaceSnapshot(
  snap: WorkspaceSnapshotWire,
  locale: 'ru' | 'en' = 'ru',
): HydratedWorkspaceState {
  const userProfileMap = new Map(snap.user_profiles.map((c) => [c.rune_id, c]));
  const blockedSet = new Set(snap.social_graph.blocked_users ?? []);

  const selfDevice: PairedDevice = {
    id: snap.device_cert.device_pubkey,
    label: snap.device_cert.label || (locale === 'en' ? 'This device' : 'Это устройство'),
    runeId: deterministicGlyphForId(snap.device_cert.device_pubkey),
    activeNow: true,
    lastSeen: locale === 'en' ? 'Online' : 'В сети',
    fingerprint: `ed25519:${snap.device_cert.device_pubkey.slice(0, 8)}…${snap.device_cert.device_pubkey.slice(-4)}`,
  };

  const ownCard = userProfileMap.get(snap.rune_id);
  const linkedOtherDevices: PairedDevice[] = (ownCard?.devices ?? [])
    .filter((d) => d.device_pubkey && d.device_pubkey !== snap.device_cert.device_pubkey)
    .map((d) => ({
      id: d.device_pubkey,
      label: d.label || (locale === 'en' ? 'Linked Device' : 'Привязанное устройство'),
      runeId: deterministicGlyphForId(d.device_pubkey),
      activeNow: false,
      lastSeen: formatUnixClock(d.issued_at),
      fingerprint: `ed25519:${d.device_pubkey.slice(0, 8)}…${d.device_pubkey.slice(-4)}`,
    }));

  const selfBioParsed = decodeBioWithAvatar(
    snap.bio || snap.social_graph.bio || ownCard?.bio || '',
  );
  const profile: LocalProfile = {
    id: snap.profile_id,
    displayName: snap.display_name,
    title: 'Rune',
    bio: selfBioParsed.text,
    avatarUrl: selfBioParsed.avatarUrl,
    runeId: snap.rune_id,
    contactRuneLink: snap.contact_rune_link,
    status: 'online',
    biometricEnabled: false,
    secretPinConfigured: snap.secret_layer_configured,
    wipePolicy: snap.wipe_policy ?? DEFAULT_WIPE_POLICY,
    privacySettings: snap.social_graph.privacy_settings ?? DEFAULT_PRIVACY_SETTINGS,
    devices: [selfDevice, ...linkedOtherDevices],
  };

  // Build connected nodes list strictly from `known_nodes` in persisted priority order
  // (index 0 = Primary node for guilds, DMs, groups). Loopback (127.0.0.1 / localhost) endpoints
  // are excluded, and explicitly removed nodes are NEVER resurrected from old guild/vault refs.
  const nodeMap = new Map<string, NodeEndpointWire>();
  for (const ep of snap.social_graph.known_nodes ?? []) {
    if (!isLoopbackEndpoint(ep)) {
      nodeMap.set(ep.node_id, ep);
    }
  }
  const vaultManual = snap.social_graph.vault_config?.manual_nodes ?? [];

  const orderedNodes = Array.from(nodeMap.values());
  const nodes = orderedNodes.map((ep, idx) =>
    nodeEndpointToDescriptor(ep, idx, idx === 0, vaultManual),
  );

  // Contacts from SocialGraph.friends
  const contacts: Contact[] = Object.values(snap.social_graph.friends ?? {})
    .sort((a, b) => a.sort_order - b.sort_order || b.added_at - a.added_at)
    .map((f) => {
      const card = userProfileMap.get(f.rune_id);
      const parsedBio = decodeBioWithAvatar(card?.bio ?? '');
      return {
        id: f.rune_id,
        displayName: card?.display_name || f.display_name || `${f.rune_id.slice(0, 8)}…`,
        petname: f.petname ?? undefined,
        bio: parsedBio.text,
        avatarUrl: parsedBio.avatarUrl,
        status: 'offline',
        runeId: f.rune_id,
        pinned: f.pinned,
        blocked: blockedSet.has(f.rune_id),
        privacyModesEnabled: parsedBio.privacyModesEnabled,
        devices: [
          {
            id: `dev-${f.rune_id.slice(0, 12)}`,
            label: locale === 'en' ? 'Primary Rune' : 'Перворуна',
            runeId: deterministicGlyphForId(f.rune_id),
            activeNow: false,
            lastSeen: locale === 'en' ? 'Offline' : 'Не в сети',
          },
        ],
      };
    });

  const contactById = new Map(contacts.map((c) => [c.id, c]));

  // DM Chats from SocialGraph.dm_chats — while privacy modes are disabled, collapse to strictly
  // 1 primary chat per friend (preferring `common`, avoiding duplicate/split sub-chats!).
  const rawDmChats: DirectChat[] = Object.values(snap.social_graph.dm_chats ?? {})
    .sort((a, b) => a.sort_order - b.sort_order || b.created_at - a.created_at)
    .map((chat) => {
      const peer = contactById.get(chat.peer);
      return {
        id: chat.chat_id,
        peerId: chat.peer,
        peerRuneId: chat.peer,
        peerName: peer?.petname || peer?.displayName || `${chat.peer.slice(0, 8)}…`,
        peerAvatarUrl: peer?.avatarUrl,
        peerStatus: peer?.status ?? 'offline',
        peerPrivacyModesEnabled: false,
        chatType: fromWirePrivacy(chat.chat_level),
        title: chat.title ?? undefined,
        localAlias: chat.local_alias ?? undefined,
        pinned: chat.pinned,
        unreadCount: 0,
        lastMessagePreview: '',
        lastActivity: formatUnixClock(chat.created_at),
      };
    });
  const dmByPeer = new Map<string, DirectChat>();
  for (const chat of rawDmChats) {
    // Exclude locked/secret-tier DM sub-chats while privacy modes are disabled so users
    // are never stuck in a chat requiring a hidden PIN unlock.
    if (chat.chatType === 'secret' || chat.chatType === 'super_secret') {
      continue;
    }
    const existing = dmByPeer.get(chat.peerId);
    if (!existing || (existing.chatType !== 'common' && chat.chatType === 'common')) {
      dmByPeer.set(chat.peerId, chat);
    }
  }
  // Preserve each selected chat's actual wire `chatType` (`common` for all new chats, or
  // legacy `shadow` if a user only had a legacy Shadow DM) so daemon `validate_message_level`
  // never rejects outgoing messages while UI renders a clean single chat per contact.
  const dmChats: DirectChat[] = Array.from(dmByPeer.values());

  // Guilds from GuildSnapshot[]
  const guilds: Guild[] = snap.guilds.map((g: GuildSnapshotWire) => {
    const parsedGuildMeta = decodeGuildMeta(g.description ?? '');
    const forumSet = new Set(parsedGuildMeta.forumChannelIds);

    const allWireRoles = g.roles.slice().sort((a, b) => b.permissions - a.permissions);
    const customRoleById = new Map<number, number>();
    const roles = allWireRoles
      .filter((r) => {
        if (r.id >= CUSTOM_MEMBER_ROLE_ID_MIN || r.name.startsWith('__custom:')) {
          customRoleById.set(r.id, r.permissions);
          return false;
        }
        return true;
      })
      .map((r) => ({
        id: String(r.id),
        name: r.name,
        permissions: r.permissions,
        color: r.color,
      }));

    const members = g.members.map((m) => {
      const isMe = m.rune_id === snap.rune_id;
      const card = userProfileMap.get(m.rune_id);
      const contact = contactById.get(m.rune_id);
      const parsedBio = isMe ? selfBioParsed : decodeBioWithAvatar(card?.bio ?? '');
      const customRid = m.role_ids.find((rid) => customRoleById.has(rid));
      const sharedRoleIds = m.role_ids
        .filter((rid) => !customRoleById.has(rid))
        .map((r) => String(r));
      const roleId = customRid
        ? ''
        : (sharedRoleIds[0] ?? String(g.default_role_id));
      const guildStatus = parsedGuildMeta.memberStatuses[m.rune_id];
      return {
        id: isMe ? 'me' : m.rune_id,
        displayName: isMe
          ? snap.display_name
          : card?.display_name || contact?.displayName || `${m.rune_id.slice(0, 8)}…`,
        title:
          guildStatus ||
          (m.rune_id === g.owner_pubkey ? (locale === 'en' ? 'Keeper' : 'Хранитель') : 'Rune'),
        guildStatus,
        bio: parsedBio.text,
        avatarUrl: parsedBio.avatarUrl ?? contact?.avatarUrl,
        roleId,
        roleIds: customRid ? [String(customRid)] : sharedRoleIds,
        customPermissions: customRid !== undefined ? customRoleById.get(customRid) : undefined,
        status: isMe ? ('online' as const) : ('offline' as const),
        devices: isMe
          ? [selfDevice]
          : [
              {
                id: `dev-${m.rune_id.slice(0, 12)}`,
                label: locale === 'en' ? 'Primary Rune' : 'Перворуна',
                runeId: deterministicGlyphForId(m.rune_id),
                activeNow: false,
                lastSeen: locale === 'en' ? 'Offline' : 'Не в сети',
              },
            ],
      };
    });

    const channels = g.channels.map((ch) => {
      const kind =
        ch.kind === 'Voice'
          ? ('voice' as const)
          : forumSet.has(ch.id)
            ? ('forum' as const)
            : ('text' as const);
      return {
        id: ch.id,
        name: ch.name,
        kind,
        category:
          kind === 'voice'
            ? 'Голосовые'
            : kind === 'forum'
              ? 'Форумы'
              : 'Текстовые',
        topic: g.name,
        privacyType: kind !== 'voice' ? ('common' as const) : undefined,
        isPrivate: Boolean(ch.allowed_roles && ch.allowed_roles.length > 0),
        allowedRoleIds: ch.allowed_roles ? ch.allowed_roles.map((r) => String(r)) : undefined,
        voicePeers: kind === 'voice' ? [] : undefined,
      };
    });

    return {
      id: g.guild_id,
      name: g.name,
      description: parsedGuildMeta.text,
      avatarUrl: parsedGuildMeta.avatarUrl,
      memberStatuses: parsedGuildMeta.memberStatuses,
      forumChannelIds: parsedGuildMeta.forumChannelIds,
      defaultRoleId: String(g.default_role_id),
      localAlias: g.local_alias ?? undefined,
      pinned: g.pinned,
      runeSeed: g.guild_id,
      mlsEpoch: g.version,
      primaryNode: formatNodeHost(g.primary_node),
      backupNodes: g.backup_nodes.map(formatNodeHost),
      autoFailover: g.auto_failover,
      joinPolicy: fromWireJoinPolicy(g.join_policy),
      historyVisibility: g.history_visibility,
      isOwner: g.owner_pubkey === snap.rune_id,
      unreadTotal: 0,
      channels,
      roles: roles.length > 0 ? roles : [{ id: '1', name: 'Member', permissions: 48 }],
      members,
      knockRequests: [],
    };
  });

  // Groups from GroupConfig[]
  const groups: GroupChat[] = snap.group_configs.map((gc: GroupConfigWire) => {
    const membership = snap.social_graph.groups?.[gc.group_id];
    const lvl = fromWirePrivacy(gc.chat_level);
    const safeLvl = lvl === 'super_secret' ? 'secret' : lvl;
    const members = Object.entries(gc.members ?? {}).map(([runeId, perms]) => {
      const isMe = runeId === snap.rune_id;
      const card = userProfileMap.get(runeId);
      const contact = contactById.get(runeId);
      const parsedBio = isMe ? selfBioParsed : decodeBioWithAvatar(card?.bio ?? '');
      const isOwner = runeId === gc.owner_pubkey;
      return {
        id: isMe ? 'me' : runeId,
        displayName: isMe
          ? snap.display_name
          : card?.display_name || contact?.displayName || `${runeId.slice(0, 8)}…`,
        avatarUrl: parsedBio.avatarUrl ?? contact?.avatarUrl,
        status: isMe ? ('online' as const) : ('offline' as const),
        permissions: isOwner ? GROUP_PERM.OWNER_ALL : perms,
        isOwner,
        devices: isMe
          ? [selfDevice]
          : [
              {
                id: `dev-${runeId.slice(0, 12)}`,
                label: locale === 'en' ? 'Primary Rune' : 'Перворуна',
                runeId: deterministicGlyphForId(runeId),
                activeNow: false,
                lastSeen: locale === 'en' ? 'Offline' : 'Не в сети',
              },
            ],
      };
    });

    return {
      id: gc.group_id,
      name: gc.name,
      localAlias: membership?.local_alias ?? undefined,
      pinned: membership?.pinned ?? false,
      chatType: safeLvl,
      ownerId: gc.owner_pubkey === snap.rune_id ? 'me' : gc.owner_pubkey,
      version: gc.version,
      unreadCount: 0,
      lastMessagePreview: '',
      lastActivity: formatUnixClock(gc.updated_at),
      members,
    };
  });

  return {
    profile,
    guilds,
    contacts,
    dmChats,
    groups,
    nodes,
    vaultMode: fromWireVaultMode(snap.social_graph.vault_config?.mode ?? 'Disabled'),
    secretConfigured: snap.secret_layer_configured,
    secretUnlocked: snap.secret_layer_unlocked,
    contactRuneLink: snap.contact_rune_link,
    p2pAddrJson: snap.p2p_addr_json,
    clientPrefsJson: snap.client_prefs_json ?? null,
    selfCardPrivacyModesEnabled: selfBioParsed.privacyModesEnabled,
  };
}

export function hydrateMessages(
  wireMessages: HydratedMessageWire[],
  uiScopeKey: string,
  selfRuneId: string,
  selfDisplayName: string,
  contacts: Contact[],
  guilds: Guild[],
): ChatMessage[] {
  const nameMap = new Map<string, string>();
  const avatarMap = new Map<string, string>();
  nameMap.set(selfRuneId, selfDisplayName);
  for (const c of contacts) {
    if (c.runeId) nameMap.set(c.runeId, c.petname || c.displayName);
    nameMap.set(c.id, c.petname || c.displayName);
    if (c.avatarUrl) {
      if (c.runeId) avatarMap.set(c.runeId, c.avatarUrl);
      avatarMap.set(c.id, c.avatarUrl);
    }
  }
  for (const g of guilds) {
    for (const m of g.members) {
      if (m.id !== 'me') {
        nameMap.set(m.id, m.displayName);
        if (m.avatarUrl) avatarMap.set(m.id, m.avatarUrl);
      }
    }
  }

  return wireMessages
    .filter((m) => !m.is_deleted)
    .map((m) => {
      const isMe = m.sender === selfRuneId;
      const rich = decodeRichMessage(m.body);
      let receiptStatus: ReceiptStatus | undefined;
      if (isMe) {
        if (m.receipt_status === 'Read') receiptStatus = 'read';
        else if (m.receipt_status === 'Delivered') receiptStatus = 'delivered';
        else receiptStatus = 'sent';
      }
      const readBy = Array.isArray(m.read_by)
        ? m.read_by
            .filter((r) => r.by && r.by !== selfRuneId && r.status === 'Read')
            .map((r) => ({ userId: r.by, readAt: r.at }))
        : [];
      return {
        id: m.msg_id,
        scopeId: uiScopeKey,
        senderId: isMe ? 'me' : m.sender,
        senderName: isMe ? selfDisplayName : nameMap.get(m.sender) || `${m.sender.slice(0, 8)}…`,
        senderAvatarUrl: isMe ? undefined : avatarMap.get(m.sender),
        body: rich.text,
        createdAt: formatUnixClock(m.created_at),
        edited: Boolean(m.edited_at),
        privacyLevel: fromWirePrivacy(m.privacy_level),
        receiptStatus,
        readBy: readBy.length > 0 ? readBy : undefined,
        expiresAtMs: typeof m.expires_at === 'number' && m.expires_at > 0 ? m.expires_at * 1000 : undefined,
        whisperTo: rich.whisperTo,
        callEvent: rich.callEvent,
        forumPost: rich.forumPost,
        replyTo: rich.replyTo,
        forwardedFrom: rich.forwardedFrom,
        voiceNote: rich.voiceNote,
        attachment: rich.attachment,
      };
    });
}
