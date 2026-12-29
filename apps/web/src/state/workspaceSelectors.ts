/**
 * Pure workspace state selectors and online-presence updaters extracted from `App.tsx`.
 */

import type { VoiceStateWire } from '../api/daemonClient';
import type { SearchDestination } from '../components/GroupAndSearchModals';
import type { VoiceStageParticipant } from '../components/VoiceRoomStage';
import type { RemotePeerMedia } from '../media/voiceRtcTypes';
import type {
  Contact,
  DirectChat,
  GroupChat,
  Guild,
  GuildMember,
  LocalProfile,
  PrivacyLevel,
} from '../types/rune';

export function applyOnlinePeersToContacts(
  prev: Contact[],
  onlineSet: Set<string>,
  onLabel: string,
  offLabel: string,
): Contact[] {
  let changed = false;
  const mapped = prev.map((c) => {
    const isOn = Boolean((c.runeId && onlineSet.has(c.runeId)) || onlineSet.has(c.id));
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
}

export function applyOnlinePeersToDmChats(
  prev: DirectChat[],
  onlineSet: Set<string>,
): DirectChat[] {
  let changed = false;
  const mapped = prev.map((chat) => {
    const isOn = Boolean(
      (chat.peerRuneId && onlineSet.has(chat.peerRuneId)) || onlineSet.has(chat.peerId),
    );
    const nextStatus: DirectChat['peerStatus'] = isOn ? 'online' : 'offline';
    if (chat.peerStatus === nextStatus) return chat;
    changed = true;
    return { ...chat, peerStatus: nextStatus };
  });
  return changed ? mapped : prev;
}

export function applyOnlinePeersToGuilds(
  prev: Guild[],
  onlineSet: Set<string>,
  onLabel: string,
  offLabel: string,
): Guild[] {
  let changed = false;
  const mapped = prev.map((g) => {
    let gChanged = false;
    const members = g.members.map((m) => {
      if (m.id === 'me') return m;
      const isOn = onlineSet.has(m.id);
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
}

export function applyOnlinePeersToGroups(
  prev: GroupChat[],
  onlineSet: Set<string>,
  onLabel: string,
  offLabel: string,
): GroupChat[] {
  let changed = false;
  const mapped = prev.map((grp) => {
    let grpChanged = false;
    const members = grp.members.map((m) => {
      if (m.id === 'me') return m;
      const isOn = onlineSet.has(m.id);
      const nextStatus: GroupChat['members'][number]['status'] = isOn ? 'online' : 'offline';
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
}

export function computeVoiceStageParticipants(params: {
  joinedVoiceChannelId: string | null;
  activeWireVoiceRoomId: string | null;
  currentUser: LocalProfile;
  micMuted: boolean;
  deafened: boolean;
  screenSharing: boolean;
  hasLocalCamera: boolean;
  localVoiceSpeaking: boolean;
  voiceStatesByRoom: Record<string, VoiceStateWire[]>;
  contacts: Contact[];
  guilds: Guild[];
  remoteVoiceMedia: Record<string, RemotePeerMedia>;
  isDaemonConnected: boolean;
}): VoiceStageParticipant[] {
  const {
    joinedVoiceChannelId,
    activeWireVoiceRoomId,
    currentUser,
    micMuted,
    deafened,
    screenSharing,
    hasLocalCamera,
    localVoiceSpeaking,
    voiceStatesByRoom,
    contacts,
    guilds,
    remoteVoiceMedia,
    isDaemonConnected,
  } = params;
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
    cameraOn: hasLocalCamera,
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
      connectionState: media?.connectionState ?? (!isDaemonConnected ? 'connected' : undefined),
    });
  };

  const states = voiceStatesByRoom[activeWireVoiceRoomId] ?? [];
  for (const st of states) {
    if (!st.active || st.rune_id === selfId) continue;
    addOrUpdateRemote(st.rune_id, st);
  }
  if (!isDaemonConnected) {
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
}

export function computeSearchDestinations(params: {
  guilds: Guild[];
  dmChats: DirectChat[];
  contacts: Contact[];
  groups: GroupChat[];
  privacyTitles: Record<PrivacyLevel, { title: string }>;
  groupLabelShort: string;
}): Record<string, SearchDestination> {
  const { guilds, dmChats, contacts, groups, privacyTitles, groupLabelShort } = params;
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
      label: `${name} (${c.title || privacyTitles[c.chatType].title})`,
      kind: 'dm',
    };
  }
  for (const grp of groups) {
    map[grp.id] = {
      scopeId: grp.id,
      label: `${groupLabelShort} «${grp.localAlias || grp.name}»`,
      kind: 'group',
    };
  }
  return map;
}

export function computeActiveVoiceChannelName(params: {
  joinedVoiceChannelId: string | null;
  dmChats: DirectChat[];
  groups: GroupChat[];
  guilds: Guild[];
  defaultLabel: string;
}): string {
  const { joinedVoiceChannelId, dmChats, groups, guilds, defaultLabel } = params;
  if (!joinedVoiceChannelId) return defaultLabel;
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
  return defaultLabel;
}
