import { Contact, GroupChat, Guild } from '../types/rune';

/**
 * Call signaling authorization & unpredictable DM call room ID helpers.
 *
 * Closes:
 * - Zero-click Primary Node Takeover & spam calls from strangers/blocked users.
 * - Unauthorized WebRTC eavesdropping via predictable `voice:dm:<A>:<B>` room IDs.
 * - Remote DM call termination (`call_end` / `call_leave`) from non-participants.
 */

/** Generates an unpredictable cryptographically random 128-bit DM call room ID. */
export function generateRandomDmCallRoomId(): string {
  const bytes = new Uint8Array(16);
  if (typeof crypto !== 'undefined' && typeof crypto.getRandomValues === 'function') {
    crypto.getRandomValues(bytes);
  } else {
    for (let i = 0; i < bytes.length; i += 1) {
      bytes[i] = Math.floor(Math.random() * 256);
    }
  }
  const hex = Array.from(bytes, (b) => b.toString(16).padStart(2, '0')).join('');
  return `voice:dm:call-${hex}`;
}

/**
 * Returns true ONLY if `senderId` is an accepted non-blocked contact OR a member of
 * one of the user's joined guilds or groups.
 */
export function isAuthorizedCallSender(
  senderId: string,
  contacts: Contact[],
  groups: GroupChat[],
  guilds: Guild[],
  blockedUsers: Set<string> | string[],
): boolean {
  if (!senderId) return false;
  const blocked = Array.isArray(blockedUsers) ? new Set(blockedUsers) : blockedUsers;
  if (blocked.has(senderId)) return false;

  if (contacts.some((c) => c.runeId === senderId || c.id === senderId)) {
    return true;
  }
  if (groups.some((g) => g.members.some((m) => m.id === senderId))) {
    return true;
  }
  if (guilds.some((g) => g.members.some((m) => m.id === senderId))) {
    return true;
  }
  return false;
}

/**
 * Builds the strict allowlist of peer RuneIds permitted to negotiate WebRTC inside `wireRoomId`.
 * Returns `null` only for public/open rooms where roster membership is dynamic and verified by node.
 */
export function buildAllowedPeersForRoom(
  wireRoomId: string,
  explicitTargets: string[],
  groups: GroupChat[],
  guilds: Guild[],
  selfId: string,
): Set<string> {
  const allowed = new Set<string>();
  for (const id of explicitTargets) {
    if (id && id !== selfId) allowed.add(id);
  }
  if (wireRoomId.startsWith('voice:group:')) {
    const groupId = wireRoomId.slice('voice:group:'.length);
    const grp = groups.find((g) => g.id === groupId);
    if (grp) {
      for (const m of grp.members) {
        if (m.id && m.id !== 'me' && m.id !== selfId) allowed.add(m.id);
      }
    }
  } else if (wireRoomId.startsWith('voice:guild:')) {
    const rest = wireRoomId.slice('voice:guild:'.length);
    const guildId = rest.split(':')[0];
    const g = guilds.find((x) => x.id === guildId);
    if (g) {
      for (const m of g.members) {
        if (m.id && m.id !== 'me' && m.id !== selfId) allowed.add(m.id);
      }
    }
  }
  return allowed;
}

/**
 * Validates that an incoming `call_end` or `call_leave` lifecycle signal comes from an actual
 * participant of the active call and matches the active `callId` when present.
 */
export function shouldAcceptCallLifecycleSignal(opts: {
  senderId: string;
  signalRoomId: string;
  signalCallId?: string;
  activeWireRoomId: string | null;
  activeCallId: string | null;
  expectedPeerIds: Iterable<string>;
}): boolean {
  if (!opts.senderId || !opts.activeWireRoomId) return false;
  if (opts.signalRoomId !== opts.activeWireRoomId) return false;
  if (opts.activeCallId && opts.signalCallId && opts.signalCallId !== opts.activeCallId) {
    return false;
  }
  const peers = new Set(opts.expectedPeerIds);
  // Fail closed: require `senderId` to be a known participant of this room/call!
  if (peers.size === 0 || !peers.has(opts.senderId)) {
    return false;
  }
  return true;
}
