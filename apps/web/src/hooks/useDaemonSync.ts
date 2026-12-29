import { ChatMessage, DirectChat, GroupChat, Guild } from '../types/rune';

/**
 * Pure state-merge helpers extracted from `App.tsx` to prevent stale closures,
 * unnecessary React re-renders (e.g. `syncTick` feedback loops), and lost unread counters
 * across `hydrateFromDaemon()` refreshes.
 */

/** Compares two string arrays by exact element equality to avoid cloning Guild objects unnecessarily. */
export function stringArraysEqual(a: string[] | undefined, b: string[]): boolean {
  if (!a) return b.length === 0;
  if (a.length !== b.length) return false;
  for (let i = 0; i < a.length; i += 1) {
    if (a[i] !== b[i]) return false;
  }
  return true;
}

/**
 * Merges incoming hydrated guilds with prior local state while preserving `voicePeers` and
 * `unreadTotal` badges across background `hydrateFromDaemon()` refreshes.
 */
export function mergeHydratedGuilds(
  prevGuilds: Guild[],
  hydratedGuilds: Guild[],
  liveOnline: Set<string>,
  onLabel: string,
  offLabel: string,
): Guild[] {
  const prevVoiceMap = new Map<string, string[]>();
  const prevUnreadByGuild = new Map<string, number>();
  const prevUnreadByChannel = new Map<string, number>();
  for (const pg of prevGuilds) {
    if (pg.unreadTotal > 0) prevUnreadByGuild.set(pg.id, pg.unreadTotal);
    for (const ch of pg.channels) {
      if (ch.kind === 'voice' && ch.voicePeers) {
        prevVoiceMap.set(ch.id, ch.voicePeers);
      }
      if (ch.unreadCount && ch.unreadCount > 0) {
        prevUnreadByChannel.set(ch.id, ch.unreadCount);
      }
    }
  }
  return hydratedGuilds.map((g) => {
    const nextChannels = g.channels.map((ch) => {
      const preservedVoice =
        ch.kind === 'voice' && prevVoiceMap.has(ch.id) ? prevVoiceMap.get(ch.id) : ch.voicePeers;
      const preservedUnread = prevUnreadByChannel.get(ch.id) ?? ch.unreadCount ?? 0;
      return {
        ...ch,
        ...(preservedVoice !== undefined ? { voicePeers: preservedVoice } : {}),
        ...(preservedUnread > 0 ? { unreadCount: preservedUnread } : {}),
      };
    });
    const preservedGuildUnread =
      prevUnreadByGuild.get(g.id) ??
      nextChannels.reduce((acc, c) => acc + (c.unreadCount ?? 0), 0);
    return {
      ...g,
      unreadTotal: Math.max(g.unreadTotal, preservedGuildUnread),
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
      channels: nextChannels,
    };
  });
}

/**
 * Merges incoming hydrated DM chats with prior local unread counts & latest message previews
 * so background vault/config hydration never wipes unread badges or previews.
 */
export function mergeHydratedDmChats(
  prevChats: DirectChat[],
  hydratedChats: DirectChat[],
  liveOnline: Set<string>,
  deletedDmIds: Map<string, number>,
  deletedFriendIds: Map<string, number>,
  pendingDmIds: { has(key: string): boolean },
): DirectChat[] {
  const prevById = new Map(prevChats.map((c) => [c.id, c]));
  const nextHydrated = hydratedChats
    .filter(
      (chat) =>
        !deletedDmIds.has(chat.id) &&
        !deletedFriendIds.has(chat.peerRuneId || chat.peerId),
    )
    .map((chat) => {
      const old = prevById.get(chat.id);
      const isOn = Boolean(
        (chat.peerRuneId && liveOnline.has(chat.peerRuneId)) || liveOnline.has(chat.peerId),
      );
      return {
        ...chat,
        peerStatus: isOn ? ('online' as const) : ('offline' as const),
        unreadCount: Math.max(chat.unreadCount, old?.unreadCount ?? 0),
        lastMessagePreview:
          old?.lastMessagePreview && old.lastMessagePreview !== chat.lastMessagePreview
            ? old.lastMessagePreview
            : chat.lastMessagePreview,
        lastActivity: old?.lastActivity || chat.lastActivity,
      };
    });
  const pendingKeep = prevChats.filter(
    (c) => c.id.startsWith('pending-dm-') && pendingDmIds.has(c.id),
  );
  return [...pendingKeep, ...nextHydrated];
}

/** Merges hydrated groups while preserving unread badges & latest previews. */
export function mergeHydratedGroups(
  prevGroups: GroupChat[],
  hydratedGroups: GroupChat[],
  liveOnline: Set<string>,
  onLabel: string,
  offLabel: string,
): GroupChat[] {
  const prevById = new Map(prevGroups.map((g) => [g.id, g]));
  return hydratedGroups.map((grp) => {
    const old = prevById.get(grp.id);
    return {
      ...grp,
      unreadCount: Math.max(grp.unreadCount, old?.unreadCount ?? 0),
      lastMessagePreview: old?.lastMessagePreview || grp.lastMessagePreview,
      lastActivity: old?.lastActivity || grp.lastActivity,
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
    };
  });
}

/**
 * Removes all `privacyLevel === 'secret'` messages from an in-memory `messagesByScope` map
 * immediately upon `secret_layer_locked`.
 */
export function scrubSecretMessagesFromMemory(
  prev: Record<string, ChatMessage[]>,
): Record<string, ChatMessage[]> {
  let changed = false;
  const next: Record<string, ChatMessage[]> = {};
  for (const [scopeKey, list] of Object.entries(prev)) {
    const filtered = list.filter((m) => m.privacyLevel !== 'secret');
    if (filtered.length !== list.length) {
      changed = true;
    }
    next[scopeKey] = filtered;
  }
  return changed ? next : prev;
}

/**
 * Removes all `privacyLevel === 'super_secret'` messages belonging to `peerId` across ALL scopes
 * (both dedicated SuperSecret sub-chats AND per-message SuperSecret messages inside Common/Shadow DMs).
 */
export function scrubSuperSecretMessagesForPeer(
  prev: Record<string, ChatMessage[]>,
  peerId: string,
  burnedScopeIds: string[],
  peerDmScopeIds: string[],
): Record<string, ChatMessage[]> {
  const burnedSet = new Set(burnedScopeIds);
  const peerScopes = new Set(peerDmScopeIds);
  let changed = false;
  const next: Record<string, ChatMessage[]> = {};
  for (const [scopeKey, list] of Object.entries(prev)) {
    if (burnedSet.has(scopeKey)) {
      changed = true;
      continue;
    }
    if (peerScopes.has(scopeKey) || scopeKey === peerId) {
      const filtered = list.filter((m) => m.privacyLevel !== 'super_secret');
      if (filtered.length !== list.length) {
        changed = true;
      }
      next[scopeKey] = filtered;
    } else {
      next[scopeKey] = list;
    }
  }
  return changed ? next : prev;
}
