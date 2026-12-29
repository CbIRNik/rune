/**
 * Shared types and signaling wire envelopes for `VoiceRtcManager` and its companion modules.
 */

export interface MusicTrackMeta {
  id: string;
  title: string;
  author: string;
  durationSec: number;
  source: 'youtube' | 'local';
  thumbnailUrl?: string | null;
  sourceUrl?: string;
  addedByName?: string;
  /** Optimistic UI state while a YouTube URL is resolving in the background. */
  resolving?: boolean;
  error?: string;
}

export interface MusicRoomState {
  seq: number;
  hostPeerId: string;
  hostDisplayName: string;
  allowEveryoneControl: boolean;
  /** Host's current music volume (0..100) for listeners with "Sync with host" enabled. */
  hostVolume: number;
  playing: boolean;
  /** True while the host is fetching/decoding the selected track (clock must stay paused!). */
  loading?: boolean;
  positionMs: number;
  updatedAtMs: number;
  /** Currently playing track (always mirrored inside `queue[currentIndex]`). */
  current: MusicTrackMeta | null;
  /** Non-destructive playlist: playing tracks stay in the queue until explicitly removed. */
  queue: MusicTrackMeta[];
  /** Index of `current` inside `queue` (`-1` when queue is empty). */
  currentIndex: number;
}

export type MusicControlCommand =
  | { action: 'toggle_play' }
  | { action: 'seek'; positionMs: number }
  | { action: 'next' }
  | { action: 'previous' }
  | { action: 'stop' }
  | { action: 'remove_queue'; trackId: string }
  | { action: 'reorder_queue'; fromIndex: number; toIndex: number }
  | { action: 'play_queue_item'; trackId: string }
  | { action: 'enqueue_url'; url: string; requesterName?: string };

export interface RemotePeerMedia {
  peerId: string;
  audioStream: MediaStream | null;
  screenAudioStream: MediaStream | null;
  musicAudioStream: MediaStream | null;
  cameraStream: MediaStream | null;
  screenStream: MediaStream | null;
  /** Convenience fallback (`screenStream ?? cameraStream`). */
  videoStream: MediaStream | null;
  /** True when the remote peer announced an active screen share (even before we opt in to watch). */
  remoteScreenAvailable: boolean;
  /** True when the remote peer opted in to watch OUR screen share. */
  watchingMyScreen: boolean;
  connectionState: RTCPeerConnectionState;
  iceConnectionState: RTCIceConnectionState;
  speaking: boolean;
}

export interface CallSignalingNodeHint {
  node_id: string;
  api_url: string | null;
  relay_url?: string | null;
  direct_addrs?: string[];
}

export interface IncomingCallInvite {
  callId?: string;
  senderId: string;
  senderName: string;
  roomId: string;
  roomLabel: string;
  callType?: 'dm' | 'group' | 'guild';
  guildId?: string;
  channelId?: string;
  senderNodes?: CallSignalingNodeHint[];
  receivedAt: number;
}

export interface CallResponseSignal {
  callId?: string;
  senderId: string;
  senderName: string;
  roomId: string;
  senderNodes?: CallSignalingNodeHint[];
}

export interface CallPeerLifecycleSignal {
  callId?: string;
  senderId: string;
  roomId: string;
}

export interface VoiceRtcSnapshot {
  localSpeaking: boolean;
  micAvailable: boolean;
  micError: string | null;
  sframeActive: boolean;
  remotePeers: Record<string, RemotePeerMedia>;
}

export interface RemoteTrackMeta {
  seq: number;
  micMid: string | null;
  micTrackId: string | null;
  cameraMid: string | null;
  screenMid: string | null;
  screenAudioMid: string | null;
  musicAudioMid: string | null;
  cameraStreamId: string | null;
  cameraTrackId: string | null;
  screenStreamId: string | null;
  screenTrackId: string | null;
  screenAudioTrackId: string | null;
  musicAudioTrackId: string | null;
  hasCamera: boolean;
  hasScreen: boolean;
  hasScreenAudio: boolean;
  hasMusicAudio: boolean;
}

export type SignalEnvelope =
  | { kind: 'offer'; sdp: RTCSessionDescriptionInit; seq?: number; epoch?: number }
  | { kind: 'answer'; sdp: RTCSessionDescriptionInit; seq?: number; epoch?: number }
  | { kind: 'ice'; candidate: RTCIceCandidateInit; epoch?: number }
  | { kind: 'request_offer'; iceRestart?: boolean; epoch?: number }
  | { kind: 'stream_announce'; active: boolean; seq?: number; epoch?: number }
  | { kind: 'stream_watch'; watching: boolean; seq?: number; epoch?: number }
  | {
      kind: 'track_meta';
      seq?: number;
      epoch?: number;
      micMid?: string | null;
      micTrackId?: string | null;
      cameraMid?: string | null;
      screenMid?: string | null;
      screenAudioMid?: string | null;
      musicAudioMid?: string | null;
      cameraStreamId: string | null;
      cameraTrackId: string | null;
      screenStreamId: string | null;
      screenTrackId: string | null;
      screenAudioTrackId?: string | null;
      musicAudioTrackId?: string | null;
      hasCamera?: boolean;
      hasScreen?: boolean;
      hasScreenAudio?: boolean;
      hasMusicAudio?: boolean;
    }
  | { kind: 'music_state'; state: MusicRoomState | null; seq?: number; epoch?: number }
  | { kind: 'music_vol'; volume: number; seq?: number; epoch?: number }
  | { kind: 'music_cmd'; cmd: MusicControlCommand; seq?: number; epoch?: number }
  | { kind: 'music_listen'; listening: boolean; seq?: number; epoch?: number }
  | {
      kind: 'call_invite';
      callId?: string;
      seq?: number;
      roomLabel: string;
      senderName: string;
      callType?: 'dm' | 'group' | 'guild';
      guildId?: string;
      channelId?: string;
      senderNodes?: CallSignalingNodeHint[];
    }
  | {
      kind: 'call_accept';
      callId?: string;
      seq?: number;
      senderName: string;
      senderNodes?: CallSignalingNodeHint[];
    }
  | { kind: 'call_decline'; callId?: string; seq?: number; senderName: string }
  | { kind: 'call_cancel'; callId?: string; seq?: number; senderName: string }
  | { kind: 'call_leave'; callId?: string; seq?: number }
  | { kind: 'call_end'; callId?: string; seq?: number };

export interface PeerSlot {
  peerId: string;
  pc: RTCPeerConnection;
  /** Direct P2P DTLS/SCTP control channel (`< 30 ms` music/volume/stream sync without node polling!). */
  ctrlChannel: RTCDataChannel | null;
  remoteEpoch: number;
  lastMusicVolSeq: number;
  makingOffer: boolean;
  ignoreOffer: boolean;
  polite: boolean;
  initialized: boolean;
  suppressNegotiationNeeded: boolean;
  needsRenegotiation: boolean;
  pendingIceRestart: boolean;
  iceRestartCount: number;
  disconnectTimer: number | null;
  handshakeWatchdog: number | null;
  departTimer: number | null;
  signalQueue: Promise<void>;
  pendingIceCandidates: RTCIceCandidateInit[];
  micTransceiver: RTCRtpTransceiver | null;
  micSender: RTCRtpSender | null;
  cameraSender: RTCRtpSender | null;
  screenSenders: RTCRtpSender[];
  screenVideoSender: RTCRtpSender | null;
  screenAudioSender: RTCRtpSender | null;
  musicTransceiver: RTCRtpTransceiver | null;
  musicSender: RTCRtpSender | null;
  musicSenderNegotiatedWithTrack: boolean;
  lastMusicListenSeq: number;
  musicUnmuteBoundTrackId: string | null;
  watchingMyScreen: boolean;
  listeningMyMusic: boolean;
  remoteScreenAnnounced: boolean;
  audioEl: HTMLAudioElement;
  screenAudioEl: HTMLAudioElement;
  musicAudioEl: HTMLAudioElement;
  audioStream: MediaStream | null;
  screenAudioStream: MediaStream | null;
  musicAudioStream: MediaStream | null;
  remoteAudioTracks: Map<
    string,
    { track: MediaStreamTrack; streamId: string | null; mid: string | null }
  >;
  remoteVideoTracks: Map<
    string,
    { track: MediaStreamTrack; streamId: string | null; mid: string | null }
  >;
  remoteMeta: RemoteTrackMeta | null;
  cameraStream: MediaStream | null;
  screenStream: MediaStream | null;
  analyser: AnalyserNode | null;
  analyserSource: MediaStreamAudioSourceNode | null;
  musicAnalyser: AnalyserNode | null;
  musicAnalyserSource: MediaStreamAudioSourceNode | null;
  musicAnalyserCloneTrack: MediaStreamTrack | null;
  musicFallbackSource: MediaStreamAudioSourceNode | null;
  musicFallbackGain: GainNode | null;
  speaking: boolean;
}
