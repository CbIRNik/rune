/**
 * Real WebRTC peer-to-peer audio, camera video, and opt-in Discord-style screen-share mesh manager.
 *
 * Signaling rides strictly over `rune-node`'s RAM-only `/v1/voice/signal` endpoints via
 * `rune-daemon` (`send_call_signal` / `poll_call_signals`), while media itself flows
 * end-to-end encrypted (DTLS-SRTP) directly between peers.
 *
 * Cross-platform WebRTC reliability guarantees (macOS WKWebView, Chromium, Firefox, Android):
 * - Hidden DOM-mounted `<audio playsinline autoplay>` sink + `setSinkId` support.
 * - Fresh `MediaStream([track])` assigned AFTER `ontrack` (avoids WebKit silent stream bug).
 * - `transceiver.mid` + `streamId` + never-drop fallback classification for remote camera & screen video.
 * - Serialized negotiation queue (`needsRenegotiation` flushed on `signalingstatechange -> stable`).
 * - Handshake watchdog (`request_offer`) so late-joining polite peers never stall on "Connecting…".
 * - Hardware-friendly video codec preferences (`H264 -> VP8 -> VP9`) & configurable audio codecs.
 * - Discord-style opt-in screen streams (`stream_announce` / `stream_watch`) — screen tracks only
 *   stream to peers who explicitly click "Watch Stream", saving bandwidth & avoiding unwanted bloat.
 */

import {
  DEFAULT_MEDIA_DEVICE_SETTINGS,
  MediaDeviceSettings,
} from '../types/rune';
import { getAndroidBridge } from '../utils/profileMeta';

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
  remotePeers: Record<string, RemotePeerMedia>;
}

interface RemoteTrackMeta {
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

type SignalEnvelope =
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

interface PeerSlot {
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

const DEFAULT_STUN_SERVERS: RTCIceServer[] = [
  { urls: 'stun:stun.cloudflare.com:3478' },
  { urls: 'stun:stun.l.google.com:19302' },
];

const AUDIO_SINK_ID = 'rune-rtc-audio-sink';

function ensureAudioSinkContainer(): HTMLElement | null {
  if (typeof document === 'undefined' || !document.body) return null;
  let el = document.getElementById(AUDIO_SINK_ID);
  if (!el) {
    el = document.createElement('div');
    el.id = AUDIO_SINK_ID;
    el.setAttribute('aria-hidden', 'true');
    el.style.position = 'fixed';
    el.style.left = '-9999px';
    el.style.top = '-9999px';
    el.style.width = '1px';
    el.style.height = '1px';
    el.style.overflow = 'hidden';
    el.style.opacity = '0';
    el.style.pointerEvents = 'none';
    document.body.appendChild(el);
  }
  return el;
}

function effectiveConnectionState(pc: RTCPeerConnection): RTCPeerConnectionState {
  const ice = pc.iceConnectionState;
  const conn = pc.connectionState;
  // Safari/WKWebView frequently leaves `pc.connectionState` on 'connecting' after ICE connects!
  if (ice === 'connected' || ice === 'completed' || conn === 'connected') {
    return 'connected';
  }
  if (ice === 'failed' || conn === 'failed') return 'failed';
  if (ice === 'disconnected' || conn === 'disconnected') return 'disconnected';
  if (ice === 'closed' || conn === 'closed') return 'closed';
  return conn || 'connecting';
}

function applySinkId(audioEl: HTMLAudioElement, sinkId: string | undefined): void {
  if (!sinkId || sinkId === 'default') return;
  const elWithSink = audioEl as HTMLAudioElement & {
    setSinkId?: (id: string) => Promise<void>;
  };
  if (typeof elWithSink.setSinkId === 'function') {
    void elWithSink.setSinkId(sinkId).catch(() => {});
  }
}

/**
 * Enhances ALL Opus fmtp lines in SDP for crisp wideband/stereo audio
 * (`maxplaybackrate=48000;sprop-maxcapturerate=48000;stereo=1;sprop-stereo=1;maxaveragebitrate=192000;usedtx=0`)
 * across every audio m-line (mic + music) to prevent narrowband "call-mode" compression.
 */
function enhanceSdpForStereoMusic(sdp: string | undefined, stereoMusic: boolean): string | undefined {
  if (!sdp) return sdp;
  const lines = sdp.split('\r\n');
  const opusPayloads = new Set<string>();
  for (const line of lines) {
    const m = /^a=rtpmap:(\d+)\s+opus\/48000\/2/i.exec(line);
    if (m) {
      opusPayloads.add(m[1]);
    }
  }
  if (opusPayloads.size === 0) return sdp;

  const patchedPayloads = new Set<string>();
  const out = lines.map((line) => {
    for (const pt of opusPayloads) {
      const prefix = `a=fmtp:${pt} `;
      if (line.startsWith(prefix)) {
        patchedPayloads.add(pt);
        let params = line.slice(prefix.length);
        const setParam = (key: string, val: string) => {
          const re = new RegExp(`(^|;\\s*)${key}=[^;\\s]+`, 'i');
          if (re.test(params)) {
            params = params.replace(re, `$1${key}=${val}`);
          } else {
            params = params ? `${params};${key}=${val}` : `${key}=${val}`;
          }
        };
        setParam('maxplaybackrate', '48000');
        setParam('sprop-maxcapturerate', '48000');
        setParam('useinbandfec', '1');
        if (stereoMusic) {
          setParam('stereo', '1');
          setParam('sprop-stereo', '1');
          setParam('maxaveragebitrate', '128000');
          setParam('usedtx', '0');
          setParam('cbr', '0');
          setParam('ptime', '20');
        }
        return `${prefix}${params}`;
      }
    }
    return line;
  });

  for (const pt of opusPayloads) {
    if (patchedPayloads.has(pt)) continue;
    const idx = out.findIndex((l) => l.startsWith(`a=rtpmap:${pt} `));
    if (idx >= 0) {
      out.splice(
        idx + 1,
        0,
        stereoMusic
          ? `a=fmtp:${pt} minptime=10;ptime=20;useinbandfec=1;maxplaybackrate=48000;sprop-maxcapturerate=48000;stereo=1;sprop-stereo=1;maxaveragebitrate=128000;usedtx=0;cbr=0`
          : `a=fmtp:${pt} minptime=10;useinbandfec=1;maxplaybackrate=48000;sprop-maxcapturerate=48000`,
      );
    }
  }
  return out.join('\r\n');
}

export class VoiceRtcManager {
  private selfId = '';
  private roomId: string | null = null;
  private micStream: MediaStream | null = null;
  private micError: string | null = null;
  private cameraStream: MediaStream | null = null;
  private screenStream: MediaStream | null = null;
  private musicStream: MediaStream | null = null;
  private localMusicState: MusicRoomState | null = null;
  /** Opt-in remote music host peer ID that THIS user is currently listening to (`null` = not listening). */
  private listenedMusicHostId: string | null = null;
  private musicVolume = 80;
  private musicMuted = false;
  private audioCtx: AudioContext | null = null;
  private localAnalyser: AnalyserNode | null = null;
  private localAnalyserSource: MediaStreamAudioSourceNode | null = null;
  private localSpeaking = false;
  private readonly sessionEpoch = Math.floor(Math.random() * 1_000_000_000) + 1;
  private muted = false;
  private deafened = false;
  private mediaSettings: MediaDeviceSettings = { ...DEFAULT_MEDIA_DEVICE_SETTINGS };
  private screenTargetBitrateKbps = 2500;
  private screenTargetFps = 30;
  private screenContentHint: 'motion' | 'text' = 'motion';
  private peerVolumes: Record<string, number> = {};
  private watchedRemoteStreams = new Set<string>();
  private peers = new Map<string, PeerSlot>();
  private speakingTimer: number | null = null;
  private seenSignals = new Set<string>();
  private signalSeq = 0;
  private joinEpoch = 0;
  /** Short-lived buffer for early WebRTC offer/ICE packets arriving right before `joinRoom()` finishes. */
  private pendingEarlySignals = new Map<
    string,
    Array<{
      packet: { sender: string; room_id: string; signal_json: string; created_at: number };
      receivedAt: number;
    }>
  >();

  private sendSignalFn: (roomId: string, targetPeerId: string, signalJson: string) => void;
  private onUpdateFn: (snapshot: VoiceRtcSnapshot) => void;
  private onInviteFn: (invite: IncomingCallInvite) => void;
  private onAcceptFn?: (sig: CallResponseSignal) => void;
  private onDeclineFn?: (sig: CallResponseSignal) => void;
  private onCancelFn?: (sig: CallResponseSignal) => void;
  private onPeerLeftFn?: (sig: CallPeerLifecycleSignal) => void;
  private onCallEndFn?: (sig: CallPeerLifecycleSignal) => void;
  private onMusicStateFn?: (senderId: string, state: MusicRoomState | null) => void;
  private onMusicVolumeFn?: (senderId: string, volume: number) => void;
  private onMusicCommandFn?: (senderId: string, cmd: MusicControlCommand) => void;
  private nodeIceServers: RTCIceServer[] = [];

  constructor(opts: {
    sendSignal: (roomId: string, targetPeerId: string, signalJson: string) => void;
    onUpdate: (snapshot: VoiceRtcSnapshot) => void;
    onCallInvite: (invite: IncomingCallInvite) => void;
    onCallAccept?: (sig: CallResponseSignal) => void;
    onCallDecline?: (sig: CallResponseSignal) => void;
    onCallCancel?: (sig: CallResponseSignal) => void;
    onPeerLeft?: (sig: CallPeerLifecycleSignal) => void;
    onCallEnd?: (sig: CallPeerLifecycleSignal) => void;
    onMusicState?: (senderId: string, state: MusicRoomState | null) => void;
    onMusicVolume?: (senderId: string, volume: number) => void;
    onMusicCommand?: (senderId: string, cmd: MusicControlCommand) => void;
  }) {
    this.sendSignalFn = opts.sendSignal;
    this.onUpdateFn = opts.onUpdate;
    this.onInviteFn = opts.onCallInvite;
    this.onAcceptFn = opts.onCallAccept;
    this.onDeclineFn = opts.onCallDecline;
    this.onCancelFn = opts.onCallCancel;
    this.onPeerLeftFn = opts.onPeerLeft;
    this.onCallEndFn = opts.onCallEnd;
    this.onMusicStateFn = opts.onMusicState;
    this.onMusicVolumeFn = opts.onMusicVolume;
    this.onMusicCommandFn = opts.onMusicCommand;
  }

  public getActiveRoomId(): string | null {
    return this.roomId;
  }

  public setNodeIceServers(servers: RTCIceServer[]): void {
    this.nodeIceServers = servers;
  }

  public setMediaSettings(next: MediaDeviceSettings): void {
    const prev = this.mediaSettings;
    this.mediaSettings = { ...next };

    if (prev.audioOutputId !== next.audioOutputId) {
      for (const slot of this.peers.values()) {
        applySinkId(slot.audioEl, next.audioOutputId);
        applySinkId(slot.screenAudioEl, next.audioOutputId);
        applySinkId(slot.musicAudioEl, next.audioOutputId);
      }
    }

    const micChanged =
      prev.audioInputId !== next.audioInputId ||
      prev.noiseSuppression !== next.noiseSuppression ||
      prev.echoCancellationInCalls !== next.echoCancellationInCalls ||
      prev.autoGainControl !== next.autoGainControl;

    if (micChanged && this.roomId && this.micStream) {
      for (const t of this.micStream.getTracks()) t.stop();
      this.micStream = null;
      void this.retryMicrophone();
    }
  }

  private buildRtcConfig(): RTCConfiguration {
    const turnUrl = this.mediaSettings.turnServerUrl?.trim();
    const forceRelay = Boolean(this.mediaSettings.forceTurnRelay);
    const iceServers: RTCIceServer[] = [];
    const seenUrls = new Set<string>();
    const pushServer = (entry: RTCIceServer) => {
      const key = Array.isArray(entry.urls) ? entry.urls.join(',') : String(entry.urls);
      if (!key || seenUrls.has(key)) return;
      seenUrls.add(key);
      iceServers.push(entry);
    };

    const isTurnEntry = (entry: RTCIceServer): boolean => {
      const list = Array.isArray(entry.urls) ? entry.urls : [entry.urls];
      return list.some((u) => {
        const lower = String(u).toLowerCase();
        return lower.startsWith('turn:') || lower.startsWith('turns:');
      });
    };

    // 1. User-configured manual TURN override (highest priority if provided).
    if (turnUrl) {
      pushServer({
        urls: turnUrl,
        ...(this.mediaSettings.turnUsername?.trim()
          ? { username: this.mediaSettings.turnUsername.trim() }
          : {}),
        ...(this.mediaSettings.turnCredential?.trim()
          ? { credential: this.mediaSettings.turnCredential.trim() }
          : {}),
      });
    }

    // 2. Embedded STUN/TURN servers automatically provisioned by connected `rune-node`s.
    for (const nodeIce of this.nodeIceServers) {
      if (!forceRelay || isTurnEntry(nodeIce)) {
        pushServer(nodeIce);
      }
    }

    // 3. Public fallback STUN servers ONLY when IP-protection (`forceTurnRelay`) is disabled.
    // When `forceTurnRelay` is active, NEVER query third-party STUN servers and NEVER fail open!
    if (!forceRelay) {
      for (const stun of DEFAULT_STUN_SERVERS) {
        pushServer(stun);
      }
    }

    const filteredServers = forceRelay ? iceServers.filter(isTurnEntry) : iceServers;
    if (forceRelay && filteredServers.length === 0) {
      this.micError =
        'Защита IP активна: нет доступного TURN-сервера (подключите ноду с TURN или укажите свой в настройках медиа)';
    }
    return {
      iceServers: filteredServers,
      iceTransportPolicy: forceRelay ? 'relay' : 'all',
      iceCandidatePoolSize: forceRelay && filteredServers.length === 0 ? 0 : 4,
    };
  }

  private applyCodecPreferences(pc: RTCPeerConnection): void {
    if (typeof RTCRtpReceiver === 'undefined' || typeof RTCRtpReceiver.getCapabilities !== 'function') {
      return;
    }
    const videoCaps = RTCRtpReceiver.getCapabilities('video')?.codecs ?? [];
    const audioCaps = RTCRtpReceiver.getCapabilities('audio')?.codecs ?? [];

    const preferredVideoOrder: string[] = (() => {
      switch (this.mediaSettings.callVideoCodec) {
        case 'h264':
          return ['video/h264', 'video/vp8', 'video/vp9', 'video/av1'];
        case 'vp8':
          return ['video/vp8', 'video/h264', 'video/vp9'];
        case 'vp9':
          return ['video/vp9', 'video/h264', 'video/vp8'];
        case 'av1':
          return ['video/av1', 'video/h264', 'video/vp8', 'video/vp9'];
        default:
          // H264 first then VP8 guarantees smooth hardware decode across macOS WKWebView & Android
          return ['video/h264', 'video/vp8', 'video/vp9', 'video/av1'];
      }
    })();

    const preferredAudioOrder: string[] = (() => {
      switch (this.mediaSettings.callAudioCodec) {
        case 'g722':
          return ['audio/g722', 'audio/opus', 'audio/pcmu'];
        case 'pcmu':
          return ['audio/pcmu', 'audio/opus'];
        default:
          return ['audio/opus', 'audio/g722', 'audio/pcmu'];
      }
    })();

    const rankCodec = (mime: string, order: string[]): number => {
      const lower = mime.toLowerCase();
      const idx = order.indexOf(lower);
      return idx >= 0 ? idx : order.length + 1;
    };

    for (const tr of pc.getTransceivers()) {
      if (typeof tr.setCodecPreferences !== 'function') continue;
      const kind = tr.sender.track?.kind ?? tr.receiver.track?.kind;
      try {
        if (kind === 'video' && videoCaps.length > 0) {
          const sorted = [...videoCaps].sort(
            (a, b) =>
              rankCodec(a.mimeType, preferredVideoOrder) -
              rankCodec(b.mimeType, preferredVideoOrder),
          );
          tr.setCodecPreferences(sorted);
        } else if (kind === 'audio' && audioCaps.length > 0) {
          const sorted = [...audioCaps].sort(
            (a, b) =>
              rankCodec(a.mimeType, preferredAudioOrder) -
              rankCodec(b.mimeType, preferredAudioOrder),
          );
          tr.setCodecPreferences(sorted);
        }
      } catch {
        // Browser may reject codec ordering on certain transceivers; safe to ignore.
      }
    }
  }

  public async joinRoom(
    roomId: string,
    selfId: string,
    opts: {
      muted: boolean;
      deafened: boolean;
      screenStream?: MediaStream | null;
      cameraStream?: MediaStream | null;
    },
  ): Promise<{ micOk: boolean; micError: string | null }> {
    if (this.roomId && this.roomId !== roomId) {
      this.leaveRoom();
    }
    const myJoinEpoch = ++this.joinEpoch;
    this.selfId = selfId;
    this.muted = opts.muted;
    this.deafened = opts.deafened;
    this.screenStream = opts.screenStream ?? null;
    this.cameraStream = opts.cameraStream ?? null;
    this.seenSignals.clear();
    this.watchedRemoteStreams.clear();

    const ctx = this.ensureAudioContext();
    if (ctx && ctx.state === 'suspended') {
      void ctx.resume().catch(() => {});
    }

    // Acquire microphone BEFORE exposing `this.roomId` so early offers never race into
    // mic-less `recvonly` transceivers while the OS mic prompt/device open is in flight!
    const micRes = await this.acquireMicrophone();
    if (this.joinEpoch !== myJoinEpoch) {
      return micRes;
    }
    this.roomId = roomId;
    this.startSpeakingDetector();
    this.emitSnapshot();

    // Replay any early offer/ICE/track_meta signals that arrived while we were accepting/acquiring mic!
    const early = this.pendingEarlySignals.get(roomId);
    if (early && early.length > 0) {
      this.pendingEarlySignals.delete(roomId);
      const now = Date.now();
      for (const entry of early) {
        if (now - entry.receivedAt <= 15_000) {
          void this.handleSignalPacket(entry.packet);
        }
      }
    }
    return micRes;
  }

  public async retryMicrophone(): Promise<{ micOk: boolean; micError: string | null }> {
    const res = await this.acquireMicrophone();
    if (res.micOk && this.micStream) {
      const micTrack = this.micStream.getAudioTracks()[0] ?? null;
      if (micTrack) {
        for (const slot of this.peers.values()) {
          if (slot.micSender) {
            void slot.micSender.replaceTrack(micTrack).catch(() => {});
          } else {
            // Upgrade the existing m-line 0 recvonly transceiver instead of calling pc.addTrack(),
            // which would append a duplicate audio m-line and break adoptRemoteMusicTransceiver().
            const existingTr =
              slot.micTransceiver ??
              slot.pc
                .getTransceivers()
                .find((tr) => tr !== slot.musicTransceiver && tr.receiver.track?.kind === 'audio') ??
              null;
            try {
              slot.suppressNegotiationNeeded = true;
              if (existingTr) {
                existingTr.direction = 'sendrecv';
                await existingTr.sender.replaceTrack(micTrack);
                slot.micTransceiver = existingTr;
                slot.micSender = existingTr.sender;
              } else {
                slot.micSender = slot.pc.addTrack(micTrack, this.micStream);
              }
              slot.suppressNegotiationNeeded = false;
              this.requestNegotiation(slot);
            } catch {
              slot.suppressNegotiationNeeded = false;
            }
          }
        }
      }
    }
    this.emitSnapshot();
    return res;
  }

  private async acquireMicrophone(): Promise<{ micOk: boolean; micError: string | null }> {
    if (this.micStream && this.micStream.getAudioTracks().some((t) => t.readyState === 'live')) {
      this.micError = null;
      this.applyLocalMuteState();
      return { micOk: true, micError: null };
    }

    if (
      typeof navigator === 'undefined' ||
      !navigator.mediaDevices ||
      typeof navigator.mediaDevices.getUserMedia !== 'function'
    ) {
      this.micStream = null;
      this.micError = 'MediaDevices API unavailable in this environment';
      return { micOk: false, micError: this.micError };
    }

    const ms = this.mediaSettings;
    // Avoid triggering macOS CoreAudio VPIO & Android MODE_IN_COMMUNICATION telephony DSP ("barrel" audio)
    // when hardware echoCancellation/AGC are off.
    const constraints: MediaTrackConstraints & Record<string, unknown> = {
      echoCancellation: ms.echoCancellationInCalls,
      noiseSuppression: ms.noiseSuppression !== 'off',
      autoGainControl: ms.autoGainControl,
      sampleRate: 48000,
      channelCount: 1,
      googEchoCancellation: ms.echoCancellationInCalls,
      googAutoGainControl: ms.autoGainControl,
      googNoiseSuppression: ms.noiseSuppression !== 'off',
      googHighpassFilter: ms.noiseSuppression !== 'off',
      ...(ms.audioInputId && ms.audioInputId !== 'default'
        ? { deviceId: { ideal: ms.audioInputId } }
        : {}),
    };

    try {
      this.micStream = await navigator.mediaDevices.getUserMedia({
        audio: constraints,
        video: false,
      });
      this.micError = null;
      getAndroidBridge()?.setAudioMode?.(this.musicStream || this.listenedMusicHostId ? 'music' : 'voice');
    } catch (firstErr) {
      try {
        this.micStream = await navigator.mediaDevices.getUserMedia({
          audio: true,
          video: false,
        });
        this.micError = null;
      } catch (secondErr) {
        this.micStream = null;
        const err =
          secondErr instanceof Error
            ? secondErr
            : firstErr instanceof Error
              ? firstErr
              : null;
        this.micError = err ? `${err.name}: ${err.message}` : 'Microphone permission denied';
        return { micOk: false, micError: this.micError };
      }
    }

    this.applyLocalMuteState();
    this.attachLocalAnalyser(this.micStream);
    return { micOk: true, micError: null };
  }

  public setScreenStreamQuality(opts: {
    bitrateKbps: number;
    fps: number;
    contentHint: 'motion' | 'text';
  }): void {
    this.screenTargetBitrateKbps = Math.max(400, Math.min(8000, opts.bitrateKbps));
    this.screenTargetFps = Math.max(10, Math.min(60, opts.fps));
    this.screenContentHint = opts.contentHint;
    for (const slot of this.peers.values()) {
      if (slot.screenVideoSender) {
        this.applyScreenEncoderParams(slot.screenVideoSender);
      }
    }
  }

  private applyScreenEncoderParams(sender: RTCRtpSender): void {
    if (typeof sender.getParameters !== 'function' || typeof sender.setParameters !== 'function') {
      return;
    }
    try {
      const params = sender.getParameters();
      if (!params.encodings || params.encodings.length === 0) {
        params.encodings = [{}];
      }
      params.encodings[0].maxBitrate = this.screenTargetBitrateKbps * 1000;
      params.encodings[0].maxFramerate = this.screenTargetFps;
      (params as RTCRtpSendParameters & { degradationPreference?: string }).degradationPreference =
        this.screenContentHint === 'text' ? 'maintain-resolution' : 'maintain-framerate';
      void sender.setParameters(params).catch(() => {});
    } catch {
      // Ignore unsupported encoder parameter hints.
    }
  }

  /** Called on user interactions in the voice room to unblock any paused WebKit audio elements. */
  public unlockAudioPlayback(): void {
    if (this.audioCtx && this.audioCtx.state === 'suspended') {
      void this.audioCtx.resume().catch(() => {});
    }
    for (const slot of this.peers.values()) {
      if (slot.audioEl.srcObject && slot.audioEl.paused) {
        void slot.audioEl.play().catch(() => {});
      }
      const shouldHearScreen =
        this.watchedRemoteStreams.has(slot.peerId) && !this.deafened;
      slot.screenAudioEl.muted = !shouldHearScreen;
      if (shouldHearScreen && slot.screenAudioEl.srcObject && slot.screenAudioEl.paused) {
        void slot.screenAudioEl.play().catch(() => {});
      }
      const shouldHearMusic =
        !this.deafened && !this.musicMuted && this.listenedMusicHostId === slot.peerId;
      slot.musicAudioEl.muted = !shouldHearMusic;
      if (slot.musicFallbackGain) {
        slot.musicFallbackGain.gain.value = shouldHearMusic
          ? Math.max(0, Math.min(1, this.musicVolume / 100))
          : 0;
      }
      if (shouldHearMusic && slot.musicAudioEl.srcObject && slot.musicAudioEl.paused) {
        void slot.musicAudioEl
          .play()
          .then(() => {
            this.teardownMusicWebAudioFallback(slot);
          })
          .catch(() => {});
      }
    }
  }

  public leaveRoom(): void {
    this.joinEpoch += 1;
    this.roomId = null;
    this.pendingEarlySignals.clear();
    if (this.speakingTimer !== null) {
      window.clearInterval(this.speakingTimer);
      this.speakingTimer = null;
    }
    for (const slot of this.peers.values()) {
      this.disposeSlot(slot);
    }
    this.peers.clear();
    this.seenSignals.clear();
    this.watchedRemoteStreams.clear();

    if (this.micStream) {
      for (const t of this.micStream.getTracks()) t.stop();
      this.micStream = null;
    }
    this.micError = null;
    this.cameraStream = null;
    this.screenStream = null;
    this.musicStream = null;
    this.localMusicState = null;
    this.listenedMusicHostId = null;
    getAndroidBridge()?.setAudioMode?.('idle');
    this.localAnalyser = null;
    this.localSpeaking = false;
    if (this.audioCtx) {
      void this.audioCtx.close().catch(() => {});
      this.audioCtx = null;
    }
    this.emitSnapshot();
  }

  public setMuted(muted: boolean): void {
    this.muted = muted;
    this.applyLocalMuteState();
    this.unlockAudioPlayback();
  }

  public setDeafened(deafened: boolean): void {
    this.deafened = deafened;
    this.applyLocalMuteState();
    for (const slot of this.peers.values()) {
      slot.audioEl.muted = deafened;
      slot.screenAudioEl.muted = deafened || !this.watchedRemoteStreams.has(slot.peerId);
      const shouldHearMusic =
        !deafened && !this.musicMuted && this.listenedMusicHostId === slot.peerId;
      slot.musicAudioEl.muted = !shouldHearMusic;
      if (slot.musicFallbackGain) {
        slot.musicFallbackGain.gain.value = shouldHearMusic
          ? Math.max(0, Math.min(1, this.musicVolume / 100))
          : 0;
      }
    }
    this.unlockAudioPlayback();
  }

  /** Opt-in: choose which remote peer's music stream to listen to (`null` disconnects from remote music). */
  public listenToMusicHost(hostPeerId: string | null): void {
    const prev = this.listenedMusicHostId;
    if (prev === hostPeerId) {
      if (hostPeerId) {
        this.unlockAudioPlayback();
        const slot = this.peers.get(hostPeerId);
        if (slot && slot.musicAudioEl.srcObject) {
          slot.musicAudioEl.muted = this.deafened || this.musicMuted;
          void slot.musicAudioEl.play().catch(() => {});
        }
      }
      return;
    }
    this.listenedMusicHostId = hostPeerId;

    // 1. Unsubscribe from previous music host (stops wasted RTP immediately)
    if (prev && prev !== this.selfId) {
      const prevSlot = this.peers.get(prev);
      if (prevSlot) {
        this.sendPeerControl(prevSlot, {
          kind: 'music_listen',
          listening: false,
          seq: ++this.signalSeq,
        });
        this.reclassifyRemoteAudioStreams(prevSlot);
      } else if (this.roomId) {
        this.sendSignalFn(
          this.roomId,
          prev,
          JSON.stringify({
            kind: 'music_listen',
            listening: false,
            seq: ++this.signalSeq,
          } satisfies SignalEnvelope),
        );
      }
    }

    // 2. Subscribe to new music host right inside the user click gesture!
    if (hostPeerId && hostPeerId !== this.selfId) {
      this.unlockAudioPlayback();
      getAndroidBridge()?.setAudioMode?.('music');
      const nextSlot = this.peers.get(hostPeerId);
      if (nextSlot) {
        this.sendPeerControl(nextSlot, {
          kind: 'music_listen',
          listening: true,
          seq: ++this.signalSeq,
        });
        this.reclassifyRemoteAudioStreams(nextSlot);
        if (nextSlot.musicAudioEl.srcObject && !nextSlot.musicAudioEl.muted) {
          void nextSlot.musicAudioEl.play().catch(() => {});
        }
      } else if (this.roomId) {
        this.sendSignalFn(
          this.roomId,
          hostPeerId,
          JSON.stringify({
            kind: 'music_listen',
            listening: true,
            seq: ++this.signalSeq,
          } satisfies SignalEnvelope),
        );
      }
    } else if (this.roomId) {
      getAndroidBridge()?.setAudioMode?.(this.musicStream ? 'music' : 'voice');
    }
    this.emitSnapshot();
  }

  /** Sets listener's personal volume (0..100) and local mute for incoming shared music. */
  public setMusicPlaybackVolume(volumePercent: number, muted: boolean): void {
    this.musicVolume = Math.max(0, Math.min(100, volumePercent));
    this.musicMuted = muted;
    const gain = this.musicVolume / 100;
    for (const slot of this.peers.values()) {
      const shouldHear =
        !this.deafened && !this.musicMuted && this.listenedMusicHostId === slot.peerId;
      slot.musicAudioEl.volume = gain;
      slot.musicAudioEl.muted = !shouldHear;
      if (slot.musicFallbackGain) {
        slot.musicFallbackGain.gain.value = shouldHear ? gain : 0;
      }
      if (shouldHear && slot.musicAudioEl.srcObject && slot.musicAudioEl.paused) {
        void slot.musicAudioEl
          .play()
          .then(() => {
            this.teardownMusicWebAudioFallback(slot);
          })
          .catch(() => {});
      }
    }
  }

  /** Attaches or clears the host's stereo music MediaStream as a dedicated `musicAudio` track (opt-in peers only). */
  public setMusicStream(stream: MediaStream | null): void {
    this.musicStream = stream;
    if (this.roomId) {
      getAndroidBridge()?.setAudioMode?.(stream || this.listenedMusicHostId ? 'music' : 'voice');
    }
    for (const slot of this.peers.values()) {
      if (slot.listeningMyMusic || slot.musicSender?.track) {
        this.syncMusicTrackForSlot(slot, true);
        this.sendLocalTrackMeta(slot);
      }
    }
    this.emitSnapshot();
  }

  /** Broadcasts host's authoritative `MusicRoomState` directly over P2P DataChannel (< 30 ms) with node fallback. */
  public broadcastMusicState(state: MusicRoomState | null): void {
    this.localMusicState = state;
    if (!this.roomId) return;
    const env: SignalEnvelope = {
      kind: 'music_state',
      state,
      seq: ++this.signalSeq,
    };
    for (const slot of this.peers.values()) {
      this.sendPeerControl(slot, env);
    }
  }

  /** Streams lightweight host-volume updates (38 B) directly over P2P DataChannel for silky-smooth listener tracking. */
  public broadcastMusicVolume(volume: number): void {
    if (!this.roomId) return;
    const clamped = Math.max(0, Math.min(100, Math.round(volume)));
    if (this.localMusicState) {
      this.localMusicState = { ...this.localMusicState, hostVolume: clamped };
    }
    const env: SignalEnvelope = {
      kind: 'music_vol',
      volume: clamped,
      seq: ++this.signalSeq,
    };
    for (const slot of this.peers.values()) {
      this.sendPeerControl(slot, env);
    }
  }

  /** Sends a remote playback/queue control command directly over P2P DataChannel (< 30 ms) with node fallback. */
  public sendMusicCommand(hostPeerId: string, cmd: MusicControlCommand): void {
    if (!this.roomId || !hostPeerId || hostPeerId === this.selfId) return;
    const env: SignalEnvelope = {
      kind: 'music_cmd',
      cmd,
      seq: ++this.signalSeq,
    };
    const slot = this.peers.get(hostPeerId);
    if (slot) {
      this.sendPeerControl(slot, env);
    } else {
      this.sendSignalFn(this.roomId, hostPeerId, JSON.stringify(env));
    }
  }

  /** Returns normalized `0..1` frequency bars from the currently listened remote host's `musicAudio` stream. */
  public getRemoteMusicFrequencyBars(barCount: number): number[] {
    const preferred = this.listenedMusicHostId
      ? this.peers.get(this.listenedMusicHostId)
      : null;
    const candidates = preferred ? [preferred] : Array.from(this.peers.values());
    for (const slot of candidates) {
      if (slot.musicAnalyser && slot.musicAudioStream) {
        const bins = new Uint8Array(slot.musicAnalyser.frequencyBinCount);
        slot.musicAnalyser.getByteFrequencyData(bins);
        const usable = Math.max(barCount, Math.floor(bins.length * 0.78));
        const step = usable / barCount;
        const out: number[] = [];
        for (let i = 0; i < barCount; i += 1) {
          const start = Math.floor(i * step);
          const end = Math.max(start + 1, Math.floor((i + 1) * step));
          let sum = 0;
          for (let j = start; j < end && j < bins.length; j += 1) {
            sum += bins[j];
          }
          out.push(Math.min(1, sum / ((end - start) * 235)));
        }
        return out;
      }
    }
    return new Array<number>(barCount).fill(0);
  }

  public setPeerVolume(peerId: string, volumePercent: number): void {
    this.peerVolumes[peerId] = volumePercent;
    const slot = this.peers.get(peerId);
    if (slot) {
      const vol = Math.max(0, Math.min(1, volumePercent / 100));
      slot.audioEl.volume = vol;
      slot.screenAudioEl.volume = vol;
    }
  }

  public setCameraStream(stream: MediaStream | null): void {
    this.cameraStream = stream;
    for (const slot of this.peers.values()) {
      this.syncCameraTrackForSlot(slot, true);
      // Immediately publish updated track_meta so peers clear camera video/badge without delay!
      this.sendLocalTrackMeta(slot);
    }
  }

  /**
   * Starts or stops screen sharing. Announces availability to all room peers (so they see a
   * separate Discord-style Stream Card with a "Watch Stream" button) and streams tracks ONLY
   * to peers who opted in to watch!
   */
  public setScreenStream(stream: MediaStream | null): void {
    this.screenStream = stream;
    const active = Boolean(stream && stream.getTracks().some((t) => t.readyState === 'live'));
    for (const slot of this.peers.values()) {
      if (this.roomId) {
        this.sendPeerControl(slot, {
          kind: 'stream_announce',
          active,
          seq: ++this.signalSeq,
        });
      }
      if (!active) {
        slot.watchingMyScreen = false;
        this.syncScreenTracksForSlot(slot, true);
        this.sendLocalTrackMeta(slot);
      } else if (slot.watchingMyScreen) {
        this.syncScreenTracksForSlot(slot, true);
        this.sendLocalTrackMeta(slot);
      }
    }
    this.emitSnapshot();
  }

  /** Opt in or out of watching a remote peer's screen stream (Discord-style "Watch Stream"). */
  public watchPeerStream(peerId: string, watching: boolean): void {
    if (watching) {
      this.watchedRemoteStreams.add(peerId);
    } else {
      this.watchedRemoteStreams.delete(peerId);
    }
    if (this.roomId) {
      const slot = this.ensurePeerSlot(peerId);
      if (!watching) {
        slot.screenStream = null;
        slot.screenAudioEl.muted = true;
      } else {
        slot.screenAudioEl.muted = this.deafened;
        if (slot.screenAudioEl.srcObject) {
          void slot.screenAudioEl.play().catch(() => {});
        }
      }
      this.sendPeerControl(slot, {
        kind: 'stream_watch',
        watching,
        seq: ++this.signalSeq,
      });
      this.reclassifyRemoteVideoStreams(slot);
      this.reclassifyRemoteAudioStreams(slot);
      this.emitSnapshot();
    }
  }

  /** Keeps cached local music playback position current so late-joining listeners receive accurate progress. */
  public updateLocalMusicPosition(positionMs: number, updatedAtMs: number): void {
    if (!this.localMusicState) return;
    this.localMusicState = {
      ...this.localMusicState,
      positionMs,
      updatedAtMs,
    };
  }

  /** Synchronizes the mesh peer list with the live room roster from `rune-node` (with 6s grace window). */
  public syncPeers(remotePeerIds: string[]): void {
    if (!this.roomId) return;
    const activeSet = new Set(remotePeerIds.filter((id) => id && id !== this.selfId));

    // Give departed peers a 6s grace period before tearing down WebRTC so transient reconnects survive!
    for (const [peerId, slot] of Array.from(this.peers.entries())) {
      if (!activeSet.has(peerId)) {
        if (slot.departTimer === null) {
          slot.departTimer = window.setTimeout(() => {
            slot.departTimer = null;
            if (this.peers.get(peerId) === slot) {
              if (this.listenedMusicHostId === peerId) {
                this.listenedMusicHostId = null;
              }
              this.onMusicStateFn?.(peerId, null);
              this.disposeSlot(slot);
              this.peers.delete(peerId);
              this.watchedRemoteStreams.delete(peerId);
              this.emitSnapshot();
            }
          }, 6000);
        }
      } else if (slot.departTimer !== null) {
        window.clearTimeout(slot.departTimer);
        slot.departTimer = null;
      }
    }

    // Connect to newly arrived peers
    for (const peerId of activeSet) {
      if (!this.peers.has(peerId)) {
        this.ensurePeerSlot(peerId);
      }
    }
    this.emitSnapshot();
  }

  public sendCallInvite(
    targetPeerId: string,
    payload: {
      callId?: string;
      roomId: string;
      roomLabel: string;
      senderName: string;
      callType?: 'dm' | 'group' | 'guild';
      guildId?: string;
      channelId?: string;
      senderNodes?: CallSignalingNodeHint[];
    },
  ): void {
    const env: SignalEnvelope = {
      kind: 'call_invite',
      callId: payload.callId,
      seq: ++this.signalSeq,
      roomLabel: payload.roomLabel,
      senderName: payload.senderName,
      callType: payload.callType,
      guildId: payload.guildId,
      channelId: payload.channelId,
      senderNodes: payload.senderNodes,
    };
    this.sendSignalFn(payload.roomId, targetPeerId, JSON.stringify(env));
  }

  public sendCallAccept(
    targetPeerId: string,
    roomId: string,
    senderName: string,
    senderNodes?: CallSignalingNodeHint[],
    callId?: string,
  ): void {
    const env: SignalEnvelope = {
      kind: 'call_accept',
      callId,
      seq: ++this.signalSeq,
      senderName,
      senderNodes,
    };
    this.sendSignalFn(roomId, targetPeerId, JSON.stringify(env));
  }

  public sendCallDecline(
    targetPeerId: string,
    roomId: string,
    senderName: string,
    callId?: string,
  ): void {
    const env: SignalEnvelope = {
      kind: 'call_decline',
      callId,
      seq: ++this.signalSeq,
      senderName,
    };
    this.sendSignalFn(roomId, targetPeerId, JSON.stringify(env));
  }

  public sendCallCancel(
    targetPeerId: string,
    roomId: string,
    senderName: string,
    callId?: string,
  ): void {
    const env: SignalEnvelope = {
      kind: 'call_cancel',
      callId,
      seq: ++this.signalSeq,
      senderName,
    };
    this.sendSignalFn(roomId, targetPeerId, JSON.stringify(env));
  }

  public sendCallLeave(targetPeerIds: string[], roomId: string, callId?: string): void {
    const unique = Array.from(new Set(targetPeerIds.filter((id) => id && id !== this.selfId)));
    const payload = JSON.stringify({
      kind: 'call_leave',
      callId,
      seq: ++this.signalSeq,
    } satisfies SignalEnvelope);
    for (const targetPeerId of unique) {
      this.sendSignalFn(roomId, targetPeerId, payload);
    }
  }

  public sendCallEnd(targetPeerIds: string[], roomId: string, callId?: string): void {
    const unique = Array.from(new Set(targetPeerIds.filter((id) => id && id !== this.selfId)));
    const payload = JSON.stringify({
      kind: 'call_end',
      callId,
      seq: ++this.signalSeq,
    } satisfies SignalEnvelope);
    for (const targetPeerId of unique) {
      this.sendSignalFn(roomId, targetPeerId, payload);
    }
  }

  private rememberSignalKey(key: string): boolean {
    if (this.seenSignals.has(key)) return false;
    this.seenSignals.add(key);
    if (this.seenSignals.size > 600) {
      const first = this.seenSignals.values().next().value;
      if (first) this.seenSignals.delete(first);
    }
    return true;
  }

  public handleSignalPacket(packet: {
    sender: string;
    room_id: string;
    signal_json: string;
    created_at: number;
  }): Promise<void> {
    if (!packet.sender || packet.sender === this.selfId) return Promise.resolve();
    let parsed: SignalEnvelope;
    try {
      parsed = JSON.parse(packet.signal_json) as SignalEnvelope;
    } catch {
      return Promise.resolve();
    }

    if (parsed.kind === 'call_invite') {
      this.onInviteFn({
        callId: parsed.callId,
        senderId: packet.sender,
        senderName: parsed.senderName || `${packet.sender.slice(0, 8)}…`,
        roomId: packet.room_id,
        roomLabel: parsed.roomLabel || 'Voice',
        callType: parsed.callType,
        guildId: parsed.guildId,
        channelId: parsed.channelId,
        senderNodes: parsed.senderNodes,
        receivedAt: packet.created_at * 1000 || Date.now(),
      });
      return Promise.resolve();
    }

    if (parsed.kind === 'call_accept') {
      this.onAcceptFn?.({
        callId: parsed.callId,
        senderId: packet.sender,
        senderName: parsed.senderName || `${packet.sender.slice(0, 8)}…`,
        roomId: packet.room_id,
        senderNodes: parsed.senderNodes,
      });
      return Promise.resolve();
    }

    if (parsed.kind === 'call_decline') {
      this.onDeclineFn?.({
        callId: parsed.callId,
        senderId: packet.sender,
        senderName: parsed.senderName || `${packet.sender.slice(0, 8)}…`,
        roomId: packet.room_id,
      });
      return Promise.resolve();
    }

    if (parsed.kind === 'call_cancel') {
      this.onCancelFn?.({
        callId: parsed.callId,
        senderId: packet.sender,
        senderName: parsed.senderName || `${packet.sender.slice(0, 8)}…`,
        roomId: packet.room_id,
      });
      return Promise.resolve();
    }

    if (parsed.kind === 'call_leave' || parsed.kind === 'call_end') {
      this.pendingEarlySignals.delete(packet.room_id);
      const existing = this.peers.get(packet.sender);
      if (existing && (!this.roomId || packet.room_id === this.roomId)) {
        this.disposeSlot(existing);
        this.peers.delete(packet.sender);
        this.watchedRemoteStreams.delete(packet.sender);
        this.emitSnapshot();
      }
      const sig: CallPeerLifecycleSignal = {
        callId: parsed.callId,
        senderId: packet.sender,
        roomId: packet.room_id,
      };
      if (parsed.kind === 'call_end') {
        this.onCallEndFn?.(sig);
      } else {
        this.onPeerLeftFn?.(sig);
      }
      return Promise.resolve();
    }

    if (!this.roomId) {
      // Buffer early room signals (offer/ICE/track_meta) arriving while `call_accept` or
      // `getUserMedia` is still resolving so zero SDP offers or ICE candidates are lost!
      const now = Date.now();
      const list = (this.pendingEarlySignals.get(packet.room_id) ?? []).filter(
        (e) => now - e.receivedAt <= 15_000,
      );
      if (list.length >= 64) list.shift();
      list.push({ packet, receivedAt: now });
      this.pendingEarlySignals.set(packet.room_id, list);
      if (this.pendingEarlySignals.size > 8) {
        const oldestKey = this.pendingEarlySignals.keys().next().value;
        if (oldestKey && oldestKey !== packet.room_id) {
          this.pendingEarlySignals.delete(oldestKey);
        }
      }
      return Promise.resolve();
    }
    if (packet.room_id !== this.roomId) return Promise.resolve();

    const dedupKey = `${packet.sender}|${packet.room_id}|${packet.signal_json}`;
    if (
      parsed.kind !== 'stream_watch' &&
      parsed.kind !== 'stream_announce' &&
      parsed.kind !== 'track_meta' &&
      parsed.kind !== 'music_state' &&
      parsed.kind !== 'music_vol' &&
      parsed.kind !== 'music_cmd' &&
      parsed.kind !== 'music_listen' &&
      parsed.kind !== 'request_offer' &&
      !this.rememberSignalKey(dedupKey)
    ) {
      return Promise.resolve();
    }

    const slot = this.ensurePeerSlot(packet.sender);
    if (slot.departTimer !== null) {
      window.clearTimeout(slot.departTimer);
      slot.departTimer = null;
    }

    // Strictly serialize all WebRTC state mutations for this peer!
    slot.signalQueue = slot.signalQueue
      .then(() => this.processPeerSignal(slot, parsed))
      .catch(() => {
        // Keep queue alive after transient errors.
      });
    return slot.signalQueue;
  }

  private async processPeerSignal(slot: PeerSlot, parsed: SignalEnvelope): Promise<void> {
    if (!this.roomId || this.peers.get(slot.peerId) !== slot) return;
    const { pc } = slot;

    // Reset per-peer monotonic seq guards whenever the remote peer starts a new session epoch
    // (e.g. reload/rejoin within the 6s departTimer grace window).
    const incomingEpoch = 'epoch' in parsed ? parsed.epoch : undefined;
    if (incomingEpoch && incomingEpoch !== slot.remoteEpoch) {
      slot.remoteEpoch = incomingEpoch;
      slot.lastMusicVolSeq = 0;
      slot.lastMusicListenSeq = 0;
      if (slot.remoteMeta) {
        slot.remoteMeta.seq = 0;
      }
    }

    if (parsed.kind === 'stream_announce') {
      slot.remoteScreenAnnounced = parsed.active;
      if (!parsed.active) {
        this.watchedRemoteStreams.delete(slot.peerId);
        slot.screenStream = null;
        slot.screenAudioStream = null;
        slot.screenAudioEl.muted = true;
        slot.screenAudioEl.srcObject = null;
        if (slot.remoteMeta) {
          slot.remoteMeta.hasScreen = false;
          slot.remoteMeta.hasScreenAudio = false;
          slot.remoteMeta.screenMid = null;
          slot.remoteMeta.screenTrackId = null;
          slot.remoteMeta.screenStreamId = null;
          slot.remoteMeta.screenAudioMid = null;
          slot.remoteMeta.screenAudioTrackId = null;
        }
      }
      this.reclassifyRemoteVideoStreams(slot);
      this.reclassifyRemoteAudioStreams(slot);
      this.emitSnapshot();
      return;
    }

    if (parsed.kind === 'stream_watch') {
      slot.watchingMyScreen = parsed.watching;
      if (parsed.watching && this.screenStream) {
        this.syncScreenTracksForSlot(slot, true);
      } else if (!parsed.watching) {
        this.syncScreenTracksForSlot(slot, true);
      }
      this.sendLocalTrackMeta(slot);
      this.emitSnapshot();
      return;
    }

    if (parsed.kind === 'music_state') {
      if (!parsed.state && this.listenedMusicHostId === slot.peerId) {
        this.listenedMusicHostId = null;
        this.reclassifyRemoteAudioStreams(slot);
      }
      this.onMusicStateFn?.(slot.peerId, parsed.state);
      return;
    }

    if (parsed.kind === 'music_vol') {
      const seq = parsed.seq ?? 0;
      if (seq > 0 && seq <= slot.lastMusicVolSeq) return;
      if (seq > 0) slot.lastMusicVolSeq = seq;
      this.onMusicVolumeFn?.(slot.peerId, parsed.volume);
      return;
    }

    if (parsed.kind === 'music_listen') {
      const incomingSeq = parsed.seq ?? 0;
      if (incomingSeq > 0 && incomingSeq <= slot.lastMusicListenSeq) {
        return;
      }
      if (incomingSeq > 0) slot.lastMusicListenSeq = incomingSeq;
      const prevListening = slot.listeningMyMusic;
      slot.listeningMyMusic = parsed.listening;
      const needsSync =
        prevListening !== parsed.listening ||
        (parsed.listening && Boolean(this.musicStream) && !slot.musicSender?.track);
      if (needsSync) {
        this.syncMusicTrackForSlot(slot, true);
        this.sendLocalTrackMeta(slot);
      }
      return;
    }

    if (parsed.kind === 'music_cmd') {
      this.onMusicCommandFn?.(slot.peerId, parsed.cmd);
      return;
    }

    if (parsed.kind === 'request_offer') {
      if (parsed.iceRestart) {
        slot.pendingIceRestart = true;
      }
      this.requestNegotiation(slot, Boolean(parsed.iceRestart));
      return;
    }

    if (parsed.kind === 'track_meta') {
      const incomingSeq = parsed.seq ?? 0;
      if (slot.remoteMeta && incomingSeq > 0 && incomingSeq < slot.remoteMeta.seq) {
        return;
      }
      const hasCam =
        parsed.hasCamera ?? Boolean(parsed.cameraTrackId || parsed.cameraStreamId || parsed.cameraMid);
      const hasScr =
        parsed.hasScreen ?? Boolean(parsed.screenTrackId || parsed.screenStreamId || parsed.screenMid);
      const hasScrAudio =
        parsed.hasScreenAudio ?? Boolean(parsed.screenAudioTrackId || parsed.screenAudioMid);
      const hasMusicAudio =
        parsed.hasMusicAudio ?? Boolean(parsed.musicAudioTrackId || parsed.musicAudioMid);

      // If peer explicitly turned camera OFF, immediately prune old camera tracks from cache!
      if (!hasCam && slot.remoteMeta) {
        const oldCamMid = slot.remoteMeta.cameraMid;
        const oldCamTid = slot.remoteMeta.cameraTrackId;
        const oldCamSid = slot.remoteMeta.cameraStreamId;
        for (const [tid, entry] of Array.from(slot.remoteVideoTracks.entries())) {
          const isOldCam =
            (oldCamMid && entry.mid === oldCamMid) ||
            (oldCamTid && tid === oldCamTid) ||
            (oldCamSid && entry.streamId === oldCamSid);
          if (isOldCam) {
            slot.remoteVideoTracks.delete(tid);
          }
        }
      }
      // If peer explicitly stopped screen share, prune old screen tracks from cache!
      if (!hasScr && slot.remoteMeta) {
        const oldScrMid = slot.remoteMeta.screenMid;
        const oldScrTid = slot.remoteMeta.screenTrackId;
        const oldScrSid = slot.remoteMeta.screenStreamId;
        for (const [tid, entry] of Array.from(slot.remoteVideoTracks.entries())) {
          const isOldScr =
            (oldScrMid && entry.mid === oldScrMid) ||
            (oldScrTid && tid === oldScrTid) ||
            (oldScrSid && entry.streamId === oldScrSid);
          if (isOldScr) {
            slot.remoteVideoTracks.delete(tid);
          }
        }
      }

      slot.remoteMeta = {
        seq: incomingSeq,
        micMid: parsed.micMid ?? slot.remoteMeta?.micMid ?? null,
        micTrackId: parsed.micTrackId ?? slot.remoteMeta?.micTrackId ?? null,
        cameraMid: hasCam ? (parsed.cameraMid ?? null) : null,
        screenMid: hasScr ? (parsed.screenMid ?? null) : null,
        screenAudioMid: hasScrAudio ? (parsed.screenAudioMid ?? null) : null,
        musicAudioMid: hasMusicAudio ? (parsed.musicAudioMid ?? null) : null,
        cameraStreamId: hasCam ? parsed.cameraStreamId : null,
        cameraTrackId: hasCam ? parsed.cameraTrackId : null,
        screenStreamId: hasScr ? parsed.screenStreamId : null,
        screenTrackId: hasScr ? parsed.screenTrackId : null,
        screenAudioTrackId: hasScrAudio ? (parsed.screenAudioTrackId ?? null) : null,
        musicAudioTrackId: hasMusicAudio ? (parsed.musicAudioTrackId ?? null) : null,
        hasCamera: hasCam,
        hasScreen: hasScr,
        hasScreenAudio: hasScrAudio,
        hasMusicAudio,
      };
      if (slot.remoteMeta.hasScreen) {
        slot.remoteScreenAnnounced = true;
      }
      this.reclassifyRemoteVideoStreams(slot);
      this.reclassifyRemoteAudioStreams(slot);
      this.emitSnapshot();
      return;
    }

    if (parsed.kind === 'offer' || parsed.kind === 'answer') {
      const isOffer = parsed.kind === 'offer';
      const offerCollision =
        isOffer && (slot.makingOffer || pc.signalingState !== 'stable');
      slot.ignoreOffer = !slot.polite && offerCollision;
      if (slot.ignoreOffer) return;

      try {
        if (offerCollision && pc.signalingState === 'have-local-offer') {
          await pc.setLocalDescription({ type: 'rollback' });
        }
        await pc.setRemoteDescription(new RTCSessionDescription(parsed.sdp));
        await this.flushPendingIce(slot);

        // Adopt dedicated persistent music transceiver (m-line 1) before creating Answer!
        this.adoptRemoteMusicTransceiver(slot);

        if (isOffer) {
          this.applyCodecPreferences(pc);
          const answer = await pc.createAnswer();
          const useStereo = Boolean(
            this.musicStream ||
              this.listenedMusicHostId === slot.peerId ||
              slot.listeningMyMusic ||
              slot.remoteMeta?.hasMusicAudio ||
              slot.musicTransceiver,
          );
          const patchedAnswer: RTCSessionDescriptionInit = answer.sdp
            ? { type: answer.type, sdp: enhanceSdpForStereoMusic(answer.sdp, useStereo) }
            : answer;
          try {
            await pc.setLocalDescription(patchedAnswer);
          } catch {
            await pc.setLocalDescription(answer);
          }
          if (pc.localDescription && this.roomId) {
            this.sendLocalTrackMeta(slot);
            this.sendSignalFn(
              this.roomId,
              slot.peerId,
              JSON.stringify({
                kind: 'answer',
                sdp: pc.localDescription,
                seq: ++this.signalSeq,
              } satisfies SignalEnvelope),
            );
          }
        }
        this.reclassifyRemoteVideoStreams(slot);
        this.reclassifyRemoteAudioStreams(slot);
        this.emitSnapshot();
        this.flushPendingNegotiation(slot);
      } catch {
        // Resilient to transient state transitions.
      }
      return;
    }

    if (parsed.kind === 'ice') {
      if (!pc.remoteDescription || !pc.remoteDescription.type) {
        slot.pendingIceCandidates.push(parsed.candidate);
        return;
      }
      try {
        await pc.addIceCandidate(new RTCIceCandidate(parsed.candidate));
      } catch {
        // Ignore stale ICE candidates from superseded offers.
      }
    }
  }

  private async flushPendingIce(slot: PeerSlot): Promise<void> {
    if (slot.pendingIceCandidates.length === 0) return;
    const pending = slot.pendingIceCandidates.splice(0, slot.pendingIceCandidates.length);
    for (const cand of pending) {
      try {
        await slot.pc.addIceCandidate(new RTCIceCandidate(cand));
      } catch {
        // Ignore stale candidate.
      }
    }
  }

  private findTransceiverMid(pc: RTCPeerConnection, sender: RTCRtpSender | null): string | null {
    if (!sender) return null;
    for (const tr of pc.getTransceivers()) {
      if (tr.sender === sender && tr.mid) return tr.mid;
    }
    return null;
  }

  private sendLocalTrackMeta(slot: PeerSlot): void {
    if (!this.roomId) return;
    const micTrack =
      this.micStream?.getAudioTracks().find((t) => t.readyState === 'live') ?? null;
    const camTrack =
      this.cameraStream?.getVideoTracks().find((t) => t.readyState === 'live') ?? null;
    const sendingScreen = slot.watchingMyScreen && Boolean(this.screenStream);
    const scrTrack = sendingScreen
      ? (this.screenStream?.getVideoTracks().find((t) => t.readyState === 'live') ?? null)
      : null;
    const scrAudioTrack = sendingScreen
      ? (this.screenStream?.getAudioTracks().find((t) => t.readyState === 'live') ?? null)
      : null;
    const sendingMusic = slot.listeningMyMusic && Boolean(this.musicStream);
    const musicTrack = sendingMusic
      ? (this.musicStream?.getAudioTracks().find((t) => t.readyState === 'live') ?? null)
      : null;

    const micMid = this.findTransceiverMid(slot.pc, slot.micSender);
    const cameraMid = camTrack ? this.findTransceiverMid(slot.pc, slot.cameraSender) : null;
    const screenMid = scrTrack ? this.findTransceiverMid(slot.pc, slot.screenVideoSender) : null;
    const screenAudioMid = scrAudioTrack
      ? this.findTransceiverMid(slot.pc, slot.screenAudioSender)
      : null;
    const musicAudioMid = musicTrack
      ? this.findTransceiverMid(slot.pc, slot.musicSender)
      : null;

    const env: SignalEnvelope = {
      kind: 'track_meta',
      seq: ++this.signalSeq,
      micMid,
      micTrackId: micTrack ? micTrack.id : null,
      cameraMid,
      screenMid,
      screenAudioMid,
      musicAudioMid,
      cameraStreamId: camTrack ? (this.cameraStream?.id ?? null) : null,
      cameraTrackId: camTrack ? camTrack.id : null,
      screenStreamId: scrTrack ? (this.screenStream?.id ?? null) : null,
      screenTrackId: scrTrack ? scrTrack.id : null,
      screenAudioTrackId: scrAudioTrack ? scrAudioTrack.id : null,
      musicAudioTrackId: musicTrack ? musicTrack.id : null,
      hasCamera: Boolean(camTrack),
      hasScreen: Boolean(scrTrack),
      hasScreenAudio: Boolean(scrAudioTrack),
      hasMusicAudio: Boolean(musicTrack),
    };
    this.sendPeerControl(slot, env);
  }

  /**
   * Sends real-time call control messages directly over the peer's open P2P `RTCDataChannel`
   * (`~15–40 ms`, zero HTTP/node hop!), falling back transparently to node signaling while
   * ICE/DTLS is still handshaking or when talking to an older peer without `rune-ctrl`.
   */
  private sendPeerControl(slot: PeerSlot, env: SignalEnvelope): void {
    const withEpoch = { ...env, epoch: this.sessionEpoch } as SignalEnvelope;
    const payload = JSON.stringify(withEpoch);
    if (slot.ctrlChannel && slot.ctrlChannel.readyState === 'open') {
      try {
        slot.ctrlChannel.send(payload);
        return;
      } catch {
        // Fall back to signaling below.
      }
    }
    if (this.roomId) {
      this.sendSignalFn(this.roomId, slot.peerId, payload);
    }
  }

  private bindControlChannel(slot: PeerSlot, dc: RTCDataChannel): void {
    if (slot.ctrlChannel === dc) return;
    if (slot.ctrlChannel && slot.ctrlChannel !== dc) {
      try {
        slot.ctrlChannel.close();
      } catch {
        // Ignore.
      }
    }
    slot.ctrlChannel = dc;
    dc.onopen = () => {
      if (!this.roomId || this.peers.get(slot.peerId) !== slot) return;
      // Immediately synchronize live music/stream/track state over the newly opened P2P channel!
      if (this.localMusicState) {
        this.sendPeerControl(slot, {
          kind: 'music_state',
          state: this.localMusicState,
          seq: ++this.signalSeq,
        });
      }
      if (this.listenedMusicHostId === slot.peerId) {
        this.sendPeerControl(slot, {
          kind: 'music_listen',
          listening: true,
          seq: ++this.signalSeq,
        });
      }
      if (this.screenStream) {
        this.sendPeerControl(slot, {
          kind: 'stream_announce',
          active: true,
          seq: ++this.signalSeq,
        });
      }
      this.sendLocalTrackMeta(slot);
    };
    dc.onmessage = (ev) => {
      if (!this.roomId || this.peers.get(slot.peerId) !== slot) return;
      if (typeof ev.data !== 'string') return;
      let parsed: SignalEnvelope;
      try {
        parsed = JSON.parse(ev.data) as SignalEnvelope;
      } catch {
        return;
      }
      // Fast-path non-SDP music control directly without waiting behind SDP queue (< 20 ms!)
      if (parsed.kind === 'music_vol') {
        const seq = parsed.seq ?? 0;
        if (seq > 0 && seq <= slot.lastMusicVolSeq) return;
        if (seq > 0) slot.lastMusicVolSeq = seq;
        this.onMusicVolumeFn?.(slot.peerId, parsed.volume);
        return;
      }
      if (parsed.kind === 'music_state') {
        if (!parsed.state && this.listenedMusicHostId === slot.peerId) {
          this.listenedMusicHostId = null;
          this.reclassifyRemoteAudioStreams(slot);
        }
        this.onMusicStateFn?.(slot.peerId, parsed.state);
        return;
      }
      if (parsed.kind === 'music_cmd') {
        this.onMusicCommandFn?.(slot.peerId, parsed.cmd);
        return;
      }
      slot.signalQueue = slot.signalQueue
        .then(() => this.processPeerSignal(slot, parsed))
        .catch(() => {});
    };
    dc.onclose = () => {
      if (slot.ctrlChannel === dc) {
        slot.ctrlChannel = null;
      }
    };
  }

  /**
   * Configures a smooth 280 ms playout/jitter buffer specifically on the music receiver so stereo
   * music never stutters on Wi-Fi/mobile jitter (well within ±1s sync tolerance) while keeping
   * the voice microphone receiver ultra-low-latency!
   */
  private applyMusicReceiverJitterBuffer(receiver: RTCRtpReceiver | null | undefined): void {
    if (!receiver) return;
    const ext = receiver as RTCRtpReceiver & {
      playoutDelayHint?: number;
      jitterBufferTarget?: number;
    };
    try {
      if ('playoutDelayHint' in ext) ext.playoutDelayHint = 0.28;
    } catch {
      // Ignore unsupported hint.
    }
    try {
      if ('jitterBufferTarget' in ext) ext.jitterBufferTarget = 280;
    } catch {
      // Ignore unsupported target.
    }
  }

  private adoptRemoteMusicTransceiver(slot: PeerSlot): void {
    const trs = slot.pc.getTransceivers();
    const audioTrs = trs.filter(
      (tr) =>
        tr.sender.track?.kind === 'audio' ||
        tr.receiver.track?.kind === 'audio',
    );
    if (audioTrs.length < 2) return;

    const micTr =
      audioTrs.find((tr) => slot.micSender && tr.sender === slot.micSender) ?? audioTrs[0];
    const screenAudioTr = audioTrs.find(
      (tr) => slot.screenAudioSender && tr.sender === slot.screenAudioSender,
    );

    const existing =
      slot.musicTransceiver && slot.musicTransceiver.currentDirection !== 'stopped'
        ? slot.musicTransceiver
        : null;
    const picked =
      existing ??
      audioTrs.find(
        (tr) =>
          tr !== micTr &&
          tr !== screenAudioTr &&
          tr.currentDirection !== 'stopped' &&
          ((slot.remoteMeta?.musicAudioMid && tr.mid === slot.remoteMeta.musicAudioMid) ||
            tr.mid !== slot.remoteMeta?.screenAudioMid),
      ) ??
      null;

    if (!picked) return;
    slot.musicTransceiver = picked;
    slot.musicSender = picked.sender;
    this.applyMusicReceiverJitterBuffer(picked.receiver);
    if (picked.direction !== 'sendrecv' && picked.currentDirection !== 'stopped') {
      try {
        picked.direction = 'sendrecv';
      } catch {
        // Ignore if browser locks transceiver direction in current state.
      }
    }
    if (slot.listeningMyMusic && this.musicStream && !picked.sender.track) {
      const liveMusic = this.musicStream.getAudioTracks().find((t) => t.readyState === 'live');
      if (liveMusic) {
        void picked.sender.replaceTrack(liveMusic).catch(() => {});
        this.applyMusicEncoderParams(picked.sender);
      }
    }
  }

  private teardownMusicWebAudioFallback(slot: PeerSlot): void {
    try {
      slot.musicFallbackSource?.disconnect();
    } catch {
      // Ignore.
    }
    try {
      slot.musicFallbackGain?.disconnect();
    } catch {
      // Ignore.
    }
    slot.musicFallbackSource = null;
    slot.musicFallbackGain = null;
  }

  private teardownMusicAnalyser(slot: PeerSlot): void {
    try {
      slot.musicAnalyserSource?.disconnect();
    } catch {
      // Ignore.
    }
    try {
      slot.musicAnalyserCloneTrack?.stop();
    } catch {
      // Ignore.
    }
    slot.musicAnalyserSource = null;
    slot.musicAnalyser = null;
    slot.musicAnalyserCloneTrack = null;
  }

  /** Fallback WebAudio output used automatically if `<audio>.play()` is blocked by WebView autoplay policy. */
  private startMusicWebAudioFallback(slot: PeerSlot, stream: MediaStream): void {
    const ctx = this.ensureAudioContext();
    if (!ctx) return;
    if (ctx.state === 'suspended') {
      void ctx.resume().catch(() => {});
    }
    this.teardownMusicWebAudioFallback(slot);
    try {
      // Keep `<audio>` muted + playing so Chromium decodes remote WebRTC frames (crbug.com/933677)
      slot.musicAudioEl.muted = true;
      void slot.musicAudioEl.play().catch(() => {});

      const src = ctx.createMediaStreamSource(stream);
      const gain = ctx.createGain();
      const shouldHear =
        !this.deafened && !this.musicMuted && this.listenedMusicHostId === slot.peerId;
      gain.gain.value = shouldHear ? Math.max(0, Math.min(1, this.musicVolume / 100)) : 0;
      src.connect(gain);
      gain.connect(ctx.destination);
      slot.musicFallbackSource = src;
      slot.musicFallbackGain = gain;
    } catch {
      // Ignore if AudioContext cannot attach remote stream.
    }
  }

  private isTransceiverReceiving(pc: RTCPeerConnection, trackId: string, mid: string | null): boolean {
    // Never prune newly arriving tracks mid-offer/answer before `setLocalDescription(answer)`!
    if (pc.signalingState !== 'stable') return true;
    const trs = pc.getTransceivers();
    for (const tr of trs) {
      if (tr.receiver.track?.id === trackId || (mid && tr.mid === mid)) {
        const cur = tr.currentDirection;
        if (cur === 'inactive' || cur === 'sendonly' || cur === 'stopped') {
          return false;
        }
        return true;
      }
    }
    return true;
  }

  private reclassifyRemoteVideoStreams(slot: PeerSlot): void {
    let nextCam: MediaStream | null = null;
    let nextScreen: MediaStream | null = null;
    const meta = slot.remoteMeta;
    const isWatchingScreen = this.watchedRemoteStreams.has(slot.peerId);

    // Prune ended OR inactive (sender-removed) video tracks so turned-off cameras NEVER linger!
    for (const [tid, entry] of Array.from(slot.remoteVideoTracks.entries())) {
      if (
        entry.track.readyState === 'ended' ||
        !this.isTransceiverReceiving(slot.pc, tid, entry.mid)
      ) {
        slot.remoteVideoTracks.delete(tid);
      }
    }

    const entries = Array.from(slot.remoteVideoTracks.values());
    const usedTrackIds = new Set<string>();

    const reuseOrCreate = (
      existing: MediaStream | null,
      track: MediaStreamTrack,
    ): MediaStream => {
      if (existing && existing.getVideoTracks().some((t) => t.id === track.id)) {
        return existing;
      }
      return new MediaStream([track]);
    };

    const cameraAllowed = !meta || meta.hasCamera;
    const screenAllowed = isWatchingScreen && (!meta || meta.hasScreen);

    if (meta) {
      for (const { track, streamId, mid } of entries) {
        const matchesScreen =
          meta.hasScreen &&
          ((meta.screenMid && mid && mid === meta.screenMid) ||
            (meta.screenStreamId && streamId && streamId === meta.screenStreamId) ||
            (meta.screenTrackId && track.id === meta.screenTrackId));
        const matchesCam =
          meta.hasCamera &&
          ((meta.cameraMid && mid && mid === meta.cameraMid) ||
            (meta.cameraStreamId && streamId && streamId === meta.cameraStreamId) ||
            (meta.cameraTrackId && track.id === meta.cameraTrackId));

        if (matchesScreen && !nextScreen) {
          usedTrackIds.add(track.id);
          if (screenAllowed) {
            nextScreen = reuseOrCreate(slot.screenStream, track);
          }
        } else if (matchesCam && !nextCam) {
          usedTrackIds.add(track.id);
          if (cameraAllowed) {
            nextCam = reuseOrCreate(slot.cameraStream, track);
          }
        }
      }
    }

    // Fallback ONLY for explicitly active kinds (never resurrect camera when meta.hasCamera === false!).
    for (const { track } of entries) {
      if (usedTrackIds.has(track.id)) continue;
      if (track.readyState !== 'live') continue;
      if (screenAllowed && (meta?.hasScreen || slot.remoteScreenAnnounced) && !nextScreen) {
        nextScreen = reuseOrCreate(slot.screenStream, track);
        usedTrackIds.add(track.id);
      } else if (cameraAllowed && !track.muted && !nextCam) {
        nextCam = reuseOrCreate(slot.cameraStream, track);
        usedTrackIds.add(track.id);
      } else if (cameraAllowed && meta?.hasCamera && !nextCam) {
        nextCam = reuseOrCreate(slot.cameraStream, track);
        usedTrackIds.add(track.id);
      }
    }

    slot.cameraStream = cameraAllowed ? nextCam : null;
    slot.screenStream = screenAllowed ? nextScreen : null;
  }

  private reclassifyRemoteAudioStreams(slot: PeerSlot): void {
    const meta = slot.remoteMeta;
    const isWatchingScreen = this.watchedRemoteStreams.has(slot.peerId);

    // Harvest ALL live remote audio receiver tracks directly from transceivers so no track is
    // ever lost across renegotiations or WebKit `currentDirection` transitions!
    for (const tr of slot.pc.getTransceivers()) {
      const rxTrack = tr.receiver.track;
      if (!rxTrack || rxTrack.kind !== 'audio' || rxTrack.readyState !== 'live') continue;
      const cur = tr.currentDirection;
      if (
        slot.pc.signalingState === 'stable' &&
        (cur === 'inactive' || cur === 'sendonly' || cur === 'stopped')
      ) {
        continue;
      }
      const prevEntry = slot.remoteAudioTracks.get(rxTrack.id);
      slot.remoteAudioTracks.set(rxTrack.id, {
        track: rxTrack,
        streamId: prevEntry?.streamId ?? null,
        mid: tr.mid ?? prevEntry?.mid ?? null,
      });
    }

    for (const [tid, entry] of Array.from(slot.remoteAudioTracks.entries())) {
      if (
        entry.track.readyState === 'ended' ||
        !this.isTransceiverReceiving(slot.pc, tid, entry.mid)
      ) {
        slot.remoteAudioTracks.delete(tid);
      }
    }

    let micTrack: MediaStreamTrack | null = null;
    let screenAudioTrack: MediaStreamTrack | null = null;
    let musicAudioTrack: MediaStreamTrack | null = null;
    const entries = Array.from(slot.remoteAudioTracks.values());
    const dedicatedMusicMid = slot.musicTransceiver?.mid ?? null;
    const dedicatedMusicRxId = slot.musicTransceiver?.receiver.track?.id ?? null;

    for (const { track, streamId, mid } of entries) {
      const isMusicByMeta =
        Boolean(meta?.hasMusicAudio) &&
        ((meta?.musicAudioMid && mid && mid === meta.musicAudioMid) ||
          (meta?.musicAudioTrackId && track.id === meta.musicAudioTrackId));
      const isMusicByDedicated =
        (dedicatedMusicMid && mid && mid === dedicatedMusicMid) ||
        (dedicatedMusicRxId && track.id === dedicatedMusicRxId);
      const isScreenAudio =
        Boolean(meta?.hasScreenAudio) &&
        ((meta?.screenAudioMid && mid && mid === meta.screenAudioMid) ||
          (meta?.screenAudioTrackId && track.id === meta.screenAudioTrackId) ||
          (meta?.screenStreamId && streamId && streamId === meta.screenStreamId));
      const isMic =
        (meta?.micMid && mid && mid === meta.micMid) ||
        (meta?.micTrackId && track.id === meta.micTrackId);

      if ((isMusicByMeta || isMusicByDedicated) && !isScreenAudio && !musicAudioTrack) {
        musicAudioTrack = track;
      } else if (isScreenAudio && !screenAudioTrack) {
        screenAudioTrack = track;
      } else if (isMic && !micTrack) {
        micTrack = track;
      }
    }

    // Fallback assignment: keep first audio track on mic, additional tracks on music/screen
    for (const { track } of entries) {
      if (track === micTrack || track === screenAudioTrack || track === musicAudioTrack) continue;
      if (!micTrack) {
        micTrack = track;
      } else if (!musicAudioTrack && (meta?.hasMusicAudio || this.listenedMusicHostId === slot.peerId)) {
        musicAudioTrack = track;
      } else if (
        !screenAudioTrack &&
        (meta?.hasScreenAudio || meta?.hasScreen || slot.remoteScreenAnnounced)
      ) {
        screenAudioTrack = track;
      } else if (!musicAudioTrack) {
        musicAudioTrack = track;
      }
    }

    const peerVol = Math.max(0, Math.min(1, (this.peerVolumes[slot.peerId] ?? 100) / 100));

    // 1. Bind peer voice microphone audio (never clobbered by screen share audio!)
    if (micTrack) {
      const alreadyBound = slot.audioStream?.getAudioTracks().some((t) => t.id === micTrack!.id);
      if (!alreadyBound) {
        const freshAudio = new MediaStream([micTrack]);
        slot.audioStream = freshAudio;
        slot.audioEl.srcObject = freshAudio;
        slot.audioEl.muted = this.deafened;
        slot.audioEl.volume = peerVol;
        applySinkId(slot.audioEl, this.mediaSettings.audioOutputId);
        void slot.audioEl.play().catch(() => {});

        const ctx = this.ensureAudioContext();
        if (ctx) {
          if (ctx.state === 'suspended') {
            void ctx.resume().catch(() => {});
          }
          try {
            if (slot.analyserSource) {
              slot.analyserSource.disconnect();
            }
            const src = ctx.createMediaStreamSource(freshAudio);
            const analyser = ctx.createAnalyser();
            analyser.fftSize = 256;
            src.connect(analyser);
            slot.analyserSource = src;
            slot.analyser = analyser;
          } catch {
            // Audio playback still works via `<audio>` even if AnalyserNode fails.
          }
        }
      }
    }

    // 2. Bind dedicated screen-share audio (plays ONLY while watching stream & not deafened)
    if (screenAudioTrack && isWatchingScreen) {
      const alreadyBound = slot.screenAudioStream
        ?.getAudioTracks()
        .some((t) => t.id === screenAudioTrack!.id);
      if (!alreadyBound) {
        const freshScreenAudio = new MediaStream([screenAudioTrack]);
        slot.screenAudioStream = freshScreenAudio;
        slot.screenAudioEl.srcObject = freshScreenAudio;
      }
      slot.screenAudioEl.muted = this.deafened;
      slot.screenAudioEl.volume = peerVol;
      applySinkId(slot.screenAudioEl, this.mediaSettings.audioOutputId);
      void slot.screenAudioEl.play().catch(() => {});
    } else {
      slot.screenAudioStream = null;
      slot.screenAudioEl.muted = true;
      if (slot.screenAudioEl.srcObject) {
        slot.screenAudioEl.srcObject = null;
      }
    }

    // 3. Bind dedicated stereo music audio track (always pre-bound so clicking "Listen" unmutes
    //    synchronously inside the user gesture with zero autoplay failure!)
    const isListeningMusic = this.listenedMusicHostId === slot.peerId;
    if (musicAudioTrack) {
      if (slot.musicTransceiver?.receiver) {
        this.applyMusicReceiverJitterBuffer(slot.musicTransceiver.receiver);
      } else {
        const rxTr = slot.pc
          .getTransceivers()
          .find((tr) => tr.receiver.track?.id === musicAudioTrack!.id);
        this.applyMusicReceiverJitterBuffer(rxTr?.receiver);
      }
      const alreadyBound = slot.musicAudioStream
        ?.getAudioTracks()
        .some((t) => t.id === musicAudioTrack!.id);
      if (!alreadyBound) {
        const freshMusic = new MediaStream([musicAudioTrack]);
        slot.musicAudioStream = freshMusic;
        slot.musicAudioEl.srcObject = freshMusic;
        applySinkId(slot.musicAudioEl, this.mediaSettings.audioOutputId);

        const retryPlay = () => {
          if (
            this.listenedMusicHostId === slot.peerId &&
            !this.deafened &&
            !this.musicMuted
          ) {
            slot.musicAudioEl.muted = false;
            slot.musicAudioEl.volume = Math.max(0, Math.min(1, this.musicVolume / 100));
            void slot.musicAudioEl
              .play()
              .then(() => {
                this.teardownMusicWebAudioFallback(slot);
              })
              .catch(() => {
                this.startMusicWebAudioFallback(slot, freshMusic);
              });
          }
        };
        if (slot.musicUnmuteBoundTrackId !== musicAudioTrack.id) {
          slot.musicUnmuteBoundTrackId = musicAudioTrack.id;
          musicAudioTrack.addEventListener('unmute', retryPlay);
        }
      }

      if (isListeningMusic) {
        const shouldHear = !this.deafened && !this.musicMuted;
        const targetVol = Math.max(0, Math.min(1, this.musicVolume / 100));
        slot.musicAudioEl.volume = targetVol;
        applySinkId(slot.musicAudioEl, this.mediaSettings.audioOutputId);

        if (shouldHear) {
          if (slot.musicFallbackGain) {
            slot.musicFallbackGain.gain.value = targetVol;
          } else {
            slot.musicAudioEl.muted = false;
            const curStream = slot.musicAudioStream!;
            void slot.musicAudioEl
              .play()
              .then(() => {
                this.teardownMusicWebAudioFallback(slot);
              })
              .catch(() => {
                // If WebView blocks `<audio>.play()` outside user gesture, play via unlocked AudioContext!
                this.startMusicWebAudioFallback(slot, curStream);
              });
          }
        } else {
          slot.musicAudioEl.muted = true;
          if (slot.musicFallbackGain) slot.musicFallbackGain.gain.value = 0;
        }

        // Attach FFT equalizer using a CLONED track so WebAudio never interferes with `<audio>` on WebKit!
        if (!slot.musicAnalyser) {
          const ctx = this.ensureAudioContext();
          if (ctx) {
            if (ctx.state === 'suspended') {
              void ctx.resume().catch(() => {});
            }
            try {
              const cloned = musicAudioTrack.clone();
              const anStream = new MediaStream([cloned]);
              const src = ctx.createMediaStreamSource(anStream);
              const an = ctx.createAnalyser();
              an.fftSize = 128;
              an.smoothingTimeConstant = 0.78;
              src.connect(an);
              slot.musicAnalyserCloneTrack = cloned;
              slot.musicAnalyserSource = src;
              slot.musicAnalyser = an;
            } catch {
              // Playback via `<audio>` still works cleanly even if clone/analyser fails.
            }
          }
        }
      } else {
        // Keep `srcObject` attached & muted so next "Listen" click unmutes in 0ms!
        slot.musicAudioEl.muted = true;
        this.teardownMusicWebAudioFallback(slot);
        this.teardownMusicAnalyser(slot);
      }
    } else {
      slot.musicAudioStream = null;
      slot.musicAudioEl.muted = true;
      if (slot.musicAudioEl.srcObject) {
        slot.musicAudioEl.srcObject = null;
      }
      this.teardownMusicWebAudioFallback(slot);
      this.teardownMusicAnalyser(slot);
    }
  }

  private applyLocalMuteState(): void {
    const enabled = !this.muted && !this.deafened;
    if (this.micStream) {
      for (const track of this.micStream.getAudioTracks()) {
        track.enabled = enabled;
      }
    }
  }

  private ensureAudioContext(): AudioContext | null {
    if (this.audioCtx) return this.audioCtx;
    if (typeof window === 'undefined') return null;
    const AudioCtx =
      window.AudioContext ||
      (window as unknown as { webkitAudioContext?: typeof AudioContext }).webkitAudioContext;
    if (!AudioCtx) return null;
    try {
      this.audioCtx = new AudioCtx();
      return this.audioCtx;
    } catch {
      return null;
    }
  }

  private attachLocalAnalyser(stream: MediaStream): void {
    const ctx = this.ensureAudioContext();
    if (!ctx) return;
    if (ctx.state === 'suspended') {
      void ctx.resume().catch(() => {});
    }
    try {
      if (this.localAnalyserSource) {
        try {
          this.localAnalyserSource.disconnect();
        } catch {
          // Ignore disconnect error.
        }
        this.localAnalyserSource = null;
      }
      const src = ctx.createMediaStreamSource(stream);
      const analyser = ctx.createAnalyser();
      analyser.fftSize = 256;
      src.connect(analyser);
      this.localAnalyserSource = src;
      this.localAnalyser = analyser;
    } catch {
      this.localAnalyser = null;
    }
  }

  private ensurePeerSlot(peerId: string): PeerSlot {
    const existing = this.peers.get(peerId);
    if (existing) return existing;

    const pc = new RTCPeerConnection(this.buildRtcConfig());
    const audioEl = document.createElement('audio');
    audioEl.autoplay = true;
    audioEl.setAttribute('playsinline', '');
    (audioEl as HTMLAudioElement & { playsInline?: boolean }).playsInline = true;
    audioEl.muted = this.deafened;
    audioEl.volume = Math.max(0, Math.min(1, (this.peerVolumes[peerId] ?? 100) / 100));
    applySinkId(audioEl, this.mediaSettings.audioOutputId);

    const screenAudioEl = document.createElement('audio');
    screenAudioEl.autoplay = true;
    screenAudioEl.setAttribute('playsinline', '');
    (screenAudioEl as HTMLAudioElement & { playsInline?: boolean }).playsInline = true;
    screenAudioEl.muted = true;
    screenAudioEl.volume = Math.max(0, Math.min(1, (this.peerVolumes[peerId] ?? 100) / 100));
    applySinkId(screenAudioEl, this.mediaSettings.audioOutputId);

    const musicAudioEl = document.createElement('audio');
    musicAudioEl.autoplay = true;
    musicAudioEl.setAttribute('playsinline', '');
    (musicAudioEl as HTMLAudioElement & { playsInline?: boolean }).playsInline = true;
    musicAudioEl.muted = this.deafened || this.musicMuted;
    musicAudioEl.volume = Math.max(0, Math.min(1, this.musicVolume / 100));
    applySinkId(musicAudioEl, this.mediaSettings.audioOutputId);

    const sink = ensureAudioSinkContainer();
    if (sink) {
      sink.appendChild(audioEl);
      sink.appendChild(screenAudioEl);
      sink.appendChild(musicAudioEl);
    }

    const slot: PeerSlot = {
      peerId,
      pc,
      ctrlChannel: null,
      remoteEpoch: 0,
      lastMusicVolSeq: 0,
      makingOffer: false,
      ignoreOffer: false,
      polite: this.selfId < peerId,
      initialized: false,
      suppressNegotiationNeeded: true,
      needsRenegotiation: false,
      pendingIceRestart: false,
      iceRestartCount: 0,
      disconnectTimer: null,
      handshakeWatchdog: null,
      departTimer: null,
      signalQueue: Promise.resolve(),
      pendingIceCandidates: [],
      micTransceiver: null,
      micSender: null,
      cameraSender: null,
      screenSenders: [],
      screenVideoSender: null,
      screenAudioSender: null,
      musicTransceiver: null,
      musicSender: null,
      musicSenderNegotiatedWithTrack: false,
      lastMusicListenSeq: 0,
      musicUnmuteBoundTrackId: null,
      watchingMyScreen: false,
      listeningMyMusic: false,
      remoteScreenAnnounced: false,
      audioEl,
      screenAudioEl,
      musicAudioEl,
      audioStream: null,
      screenAudioStream: null,
      musicAudioStream: null,
      remoteAudioTracks: new Map(),
      remoteVideoTracks: new Map(),
      remoteMeta: null,
      cameraStream: null,
      screenStream: null,
      analyser: null,
      analyserSource: null,
      musicAnalyser: null,
      musicAnalyserSource: null,
      musicAnalyserCloneTrack: null,
      musicFallbackSource: null,
      musicFallbackGain: null,
      speaking: false,
    };

    this.peers.set(peerId, slot);

    // 1. Attach local microphone audio track (m-line 0, or recvonly transceiver if listen-only)
    if (this.micStream) {
      const micTrack = this.micStream.getAudioTracks()[0];
      if (micTrack) {
        slot.micSender = pc.addTrack(micTrack, this.micStream);
        slot.micTransceiver =
          pc.getTransceivers().find((tr) => tr.sender === slot.micSender) ?? null;
      }
    } else {
      slot.micTransceiver = pc.addTransceiver('audio', { direction: 'recvonly' });
    }

    // 2. Pre-allocate persistent stereo music audio transceiver (m-line 1) & direct P2P control
    //    DataChannel (`rune-ctrl`) on the impolite peer right in the initial offer!
    pc.ondatachannel = (ev) => {
      if (ev.channel.label === 'rune-ctrl') {
        this.bindControlChannel(slot, ev.channel);
      }
    };
    if (!slot.polite) {
      try {
        const musicTr = pc.addTransceiver('audio', { direction: 'sendrecv' });
        slot.musicTransceiver = musicTr;
        slot.musicSender = musicTr.sender;
        this.applyMusicReceiverJitterBuffer(musicTr.receiver);
      } catch {
        // Fallback: dynamically created in `syncMusicTrackForSlot` if needed.
      }
      try {
        const dc = pc.createDataChannel('rune-ctrl', { ordered: true });
        this.bindControlChannel(slot, dc);
      } catch {
        // Fallback to node signaling.
      }
    }

    // 3. Attach active local camera & music tracks (screen tracks are opt-in on `stream_watch`)
    this.syncCameraTrackForSlot(slot, false);
    this.syncMusicTrackForSlot(slot, false);
    this.applyCodecPreferences(pc);
    slot.initialized = true;
    slot.suppressNegotiationNeeded = false;

    pc.onicecandidate = (ev) => {
      if (ev.candidate && this.roomId) {
        this.sendSignalFn(
          this.roomId,
          peerId,
          JSON.stringify({ kind: 'ice', candidate: ev.candidate.toJSON() } satisfies SignalEnvelope),
        );
      }
    };

    pc.onsignalingstatechange = () => {
      if (pc.signalingState === 'stable') {
        this.flushPendingNegotiation(slot);
      }
    };

    pc.onnegotiationneeded = () => {
      if (!slot.initialized || slot.suppressNegotiationNeeded) return;
      if (!pc.remoteDescription && slot.polite) return;
      this.requestNegotiation(slot);
    };

    pc.onconnectionstatechange = () => {
      const eff = effectiveConnectionState(pc);
      if (eff === 'connected') {
        this.clearSlotReconnectTimers(slot);
        this.unlockAudioPlayback();
      }
      this.emitSnapshot();
    };

    pc.oniceconnectionstatechange = () => {
      const st = pc.iceConnectionState;
      if (st === 'connected' || st === 'completed') {
        this.clearSlotReconnectTimers(slot);
        this.unlockAudioPlayback();
      } else if (st === 'failed') {
        this.scheduleIceRestart(slot, 200);
      } else if (st === 'disconnected') {
        this.scheduleIceRestart(slot, 1200);
      }
      this.emitSnapshot();
    };

    pc.ontrack = (ev) => {
      const track = ev.track;
      const streamId = ev.streams[0]?.id ?? null;
      const mid = ev.transceiver?.mid ?? null;
      if (track.kind === 'audio') {
        slot.remoteAudioTracks.set(track.id, { track, streamId, mid });
        track.onended = () => {
          slot.remoteAudioTracks.delete(track.id);
          this.reclassifyRemoteAudioStreams(slot);
          this.emitSnapshot();
        };
        this.reclassifyRemoteAudioStreams(slot);
      } else if (track.kind === 'video') {
        slot.remoteVideoTracks.set(track.id, { track, streamId, mid });
        track.onended = () => {
          slot.remoteVideoTracks.delete(track.id);
          this.reclassifyRemoteVideoStreams(slot);
          this.emitSnapshot();
        };
        track.onmute = () => {
          this.reclassifyRemoteVideoStreams(slot);
          this.emitSnapshot();
        };
        track.onunmute = () => {
          this.reclassifyRemoteVideoStreams(slot);
          this.emitSnapshot();
        };
        this.reclassifyRemoteVideoStreams(slot);
      }
      this.emitSnapshot();
    };

    // Announce our active screen share & music session to the newly connected peer!
    if (this.screenStream && this.roomId) {
      this.sendSignalFn(
        this.roomId,
        peerId,
        JSON.stringify({ kind: 'stream_announce', active: true } satisfies SignalEnvelope),
      );
    }
    if (this.localMusicState && this.roomId) {
      this.sendSignalFn(
        this.roomId,
        peerId,
        JSON.stringify({
          kind: 'music_state',
          state: this.localMusicState,
          seq: ++this.signalSeq,
        } satisfies SignalEnvelope),
      );
    }

    // Impolite peer initiates first offer immediately; BOTH sides run a continuous handshake &
    // ICE recovery watchdog (every 2.5s up to 30s) so slow mic prompts, dropped signals, or
    // asymmetric join timing NEVER leave a call stuck on infinite "Connecting..."!
    if (!slot.polite) {
      this.requestNegotiation(slot);
    } else if (this.cameraStream) {
      this.sendLocalTrackMeta(slot);
    }

    let watchdogTicks = 0;
    slot.handshakeWatchdog = window.setInterval(() => {
      if (!this.roomId || this.peers.get(peerId) !== slot) {
        if (slot.handshakeWatchdog !== null) {
          window.clearInterval(slot.handshakeWatchdog);
          slot.handshakeWatchdog = null;
        }
        return;
      }
      const eff = effectiveConnectionState(slot.pc);
      if (eff === 'connected') {
        this.clearSlotReconnectTimers(slot);
        return;
      }
      watchdogTicks += 1;
      if (watchdogTicks > 12) {
        if (slot.handshakeWatchdog !== null) {
          window.clearInterval(slot.handshakeWatchdog);
          slot.handshakeWatchdog = null;
        }
        return;
      }
      if (!slot.pc.remoteDescription && slot.pc.signalingState === 'stable') {
        if (!slot.polite) {
          // Impolite peer re-sends fresh offer in case the peer joined after our first offer!
          this.requestNegotiation(slot, watchdogTicks >= 3);
        } else if (watchdogTicks <= 2) {
          this.sendSignalFn(
            this.roomId,
            peerId,
            JSON.stringify({ kind: 'request_offer' } satisfies SignalEnvelope),
          );
        } else {
          // Symmetric fallback offer if impolite peer hasn't responded after 5s
          if (!slot.musicTransceiver) {
            try {
              const musicTr = slot.pc.addTransceiver('audio', { direction: 'sendrecv' });
              slot.musicTransceiver = musicTr;
              slot.musicSender = musicTr.sender;
              this.applyMusicReceiverJitterBuffer(musicTr.receiver);
            } catch {
              // Ignore.
            }
          }
          if (!slot.ctrlChannel) {
            try {
              const dc = slot.pc.createDataChannel('rune-ctrl', { ordered: true });
              this.bindControlChannel(slot, dc);
            } catch {
              // Ignore.
            }
          }
          this.requestNegotiation(slot, watchdogTicks >= 5);
        }
      } else if (
        slot.pc.remoteDescription &&
        watchdogTicks >= 3 &&
        watchdogTicks % 3 === 0 &&
        (slot.pc.iceConnectionState === 'new' || slot.pc.iceConnectionState === 'checking')
      ) {
        // ICE stuck on checking/new for >7.5s -> force a fresh ICE restart!
        if (!slot.polite) {
          this.requestNegotiation(slot, true);
        } else {
          this.sendSignalFn(
            this.roomId,
            peerId,
            JSON.stringify({ kind: 'request_offer', iceRestart: true } satisfies SignalEnvelope),
          );
        }
      }
    }, 2200);

    return slot;
  }

  /** Immediately triggers fast ICE restarts for all non-connected peers (e.g. on network recovery). */
  public kickReconnectAll(): void {
    if (!this.roomId) return;
    for (const slot of this.peers.values()) {
      const eff = effectiveConnectionState(slot.pc);
      if (eff !== 'connected') {
        slot.iceRestartCount = 0;
        if (slot.disconnectTimer !== null) {
          window.clearTimeout(slot.disconnectTimer);
          slot.disconnectTimer = null;
        }
        if (!slot.polite) {
          this.requestNegotiation(slot, true);
        } else {
          this.sendSignalFn(
            this.roomId,
            slot.peerId,
            JSON.stringify({ kind: 'request_offer', iceRestart: true } satisfies SignalEnvelope),
          );
        }
      }
    }
  }

  private clearSlotReconnectTimers(slot: PeerSlot): void {
    slot.iceRestartCount = 0;
    if (slot.disconnectTimer !== null) {
      window.clearTimeout(slot.disconnectTimer);
      slot.disconnectTimer = null;
    }
    if (slot.handshakeWatchdog !== null) {
      window.clearInterval(slot.handshakeWatchdog);
      slot.handshakeWatchdog = null;
    }
  }

  private scheduleIceRestart(slot: PeerSlot, delayMs: number): void {
    if (slot.iceRestartCount >= 10) return;
    if (slot.disconnectTimer !== null) return;
    slot.disconnectTimer = window.setTimeout(() => {
      slot.disconnectTimer = null;
      if (!this.roomId || this.peers.get(slot.peerId) !== slot) return;
      const eff = effectiveConnectionState(slot.pc);
      if (eff === 'failed' || eff === 'disconnected') {
        slot.iceRestartCount += 1;
        if (!slot.polite) {
          this.requestNegotiation(slot, true);
        } else {
          this.sendSignalFn(
            this.roomId,
            slot.peerId,
            JSON.stringify({ kind: 'request_offer', iceRestart: true } satisfies SignalEnvelope),
          );
        }
      }
    }, delayMs);
  }

  private syncCameraTrackForSlot(slot: PeerSlot, negotiate: boolean): void {
    slot.suppressNegotiationNeeded = true;
    try {
      const nextTrack =
        this.cameraStream?.getVideoTracks().find((t) => t.readyState === 'live') ?? null;

      if (slot.cameraSender && nextTrack) {
        // Fast seamless track replacement without tearing down m-lines
        void slot.cameraSender.replaceTrack(nextTrack).catch(() => {});
      } else {
        if (slot.cameraSender) {
          try {
            slot.pc.removeTrack(slot.cameraSender);
          } catch {
            // Ignore already-removed sender.
          }
          slot.cameraSender = null;
        }
        if (nextTrack && this.cameraStream) {
          try {
            slot.cameraSender = slot.pc.addTrack(nextTrack, this.cameraStream);
          } catch {
            // Ignore duplicate track.
          }
        }
      }
    } finally {
      slot.suppressNegotiationNeeded = false;
    }

    if (negotiate) {
      this.applyCodecPreferences(slot.pc);
      this.requestNegotiation(slot);
    }
  }

  private syncScreenTracksForSlot(slot: PeerSlot, negotiate: boolean): void {
    slot.suppressNegotiationNeeded = true;
    try {
      for (const sender of slot.screenSenders) {
        try {
          slot.pc.removeTrack(sender);
        } catch {
          // Ignore already-removed sender.
        }
      }
      slot.screenSenders = [];
      slot.screenVideoSender = null;
      slot.screenAudioSender = null;

      if (this.screenStream && slot.watchingMyScreen) {
        for (const track of this.screenStream.getTracks()) {
          if (track.readyState !== 'live') continue;
          try {
            const sender = slot.pc.addTrack(track, this.screenStream);
            slot.screenSenders.push(sender);
            if (track.kind === 'video') {
              slot.screenVideoSender = sender;
              this.applyScreenEncoderParams(sender);
            } else if (track.kind === 'audio') {
              slot.screenAudioSender = sender;
            }
          } catch {
            // Ignore duplicate track errors.
          }
        }
      }
    } finally {
      slot.suppressNegotiationNeeded = false;
    }

    if (negotiate) {
      this.applyCodecPreferences(slot.pc);
      this.requestNegotiation(slot);
    }
  }

  private applyMusicEncoderParams(sender: RTCRtpSender): void {
    if (typeof sender.getParameters !== 'function' || typeof sender.setParameters !== 'function') {
      return;
    }
    try {
      const params = sender.getParameters();
      if (!params.encodings || params.encodings.length === 0) {
        params.encodings = [{}];
      }
      params.encodings[0].maxBitrate = 128_000;
      (params.encodings[0] as RTCRtpEncodingParameters & { networkPriority?: string }).networkPriority =
        'high';
      void sender.setParameters(params).catch(() => {});
    } catch {
      // Ignore unsupported bitrate hints.
    }
  }

  private syncMusicTrackForSlot(slot: PeerSlot, negotiate: boolean): void {
    slot.suppressNegotiationNeeded = true;
    let shouldNegotiate = false;
    let replacePromise: Promise<void> | null = null;
    try {
      const nextTrack =
        slot.listeningMyMusic
          ? (this.musicStream?.getAudioTracks().find((t) => t.readyState === 'live') ?? null)
          : null;

      if (nextTrack) nextTrack.enabled = true;

      if (slot.musicTransceiver && slot.musicTransceiver.currentDirection !== 'stopped') {
        slot.musicSender = slot.musicTransceiver.sender;
        if (slot.musicTransceiver.direction !== 'sendrecv') {
          try {
            slot.musicTransceiver.direction = 'sendrecv';
          } catch {
            // Ignore direction lock.
          }
        }
        replacePromise = slot.musicSender.replaceTrack(nextTrack).catch(() => {});
        if (nextTrack) {
          const curDir = slot.musicTransceiver.currentDirection;
          if (
            negotiate &&
            (!slot.musicSenderNegotiatedWithTrack ||
              !slot.musicTransceiver.mid ||
              (curDir !== 'sendrecv' && curDir !== 'sendonly'))
          ) {
            slot.musicSenderNegotiatedWithTrack = true;
            shouldNegotiate = true;
          }
        }
      } else if (slot.musicSender && nextTrack) {
        replacePromise = slot.musicSender.replaceTrack(nextTrack).catch(() => {});
        if (negotiate && !slot.musicSenderNegotiatedWithTrack) {
          slot.musicSenderNegotiatedWithTrack = true;
          shouldNegotiate = true;
        }
      } else if (nextTrack && this.musicStream) {
        try {
          const tr = slot.pc.addTransceiver(nextTrack, {
            direction: 'sendrecv',
            streams: [this.musicStream],
          });
          slot.musicTransceiver = tr;
          slot.musicSender = tr.sender;
          slot.musicSenderNegotiatedWithTrack = true;
          this.applyMusicEncoderParams(tr.sender);
          if (negotiate) shouldNegotiate = true;
        } catch {
          // Ignore duplicate track.
        }
      } else if (slot.musicSender && !nextTrack) {
        replacePromise = slot.musicSender.replaceTrack(null).catch(() => {});
      }
    } finally {
      slot.suppressNegotiationNeeded = false;
    }

    const finalize = () => {
      if (!this.roomId || this.peers.get(slot.peerId) !== slot) return;
      if (slot.musicSender?.track) {
        this.applyMusicEncoderParams(slot.musicSender);
      }
      if (shouldNegotiate) {
        this.applyCodecPreferences(slot.pc);
        this.requestNegotiation(slot);
      }
    };

    if (replacePromise) {
      void replacePromise.then(finalize);
    } else {
      finalize();
    }
  }

  private requestNegotiation(slot: PeerSlot, iceRestart = false): void {
    if (!this.roomId || this.peers.get(slot.peerId) !== slot) return;
    if (iceRestart) slot.pendingIceRestart = true;
    if (slot.makingOffer || slot.pc.signalingState !== 'stable') {
      slot.needsRenegotiation = true;
      return;
    }
    void this.negotiateSlot(slot, slot.pendingIceRestart);
  }

  private flushPendingNegotiation(slot: PeerSlot): void {
    if (
      slot.needsRenegotiation &&
      !slot.makingOffer &&
      slot.pc.signalingState === 'stable' &&
      this.roomId &&
      this.peers.get(slot.peerId) === slot
    ) {
      const iceRestart = slot.pendingIceRestart;
      slot.needsRenegotiation = false;
      slot.pendingIceRestart = false;
      void this.negotiateSlot(slot, iceRestart);
    }
  }

  private async negotiateSlot(slot: PeerSlot, iceRestart = false): Promise<void> {
    if (!this.roomId || slot.makingOffer || this.peers.get(slot.peerId) !== slot) return;
    try {
      slot.makingOffer = true;
      slot.pendingIceRestart = false;
      this.applyCodecPreferences(slot.pc);
      const offer = await slot.pc.createOffer(iceRestart ? { iceRestart: true } : undefined);
      if (slot.pc.signalingState !== 'stable') {
        slot.needsRenegotiation = true;
        return;
      }
      const useStereo = Boolean(
        this.musicStream ||
          this.listenedMusicHostId === slot.peerId ||
          slot.listeningMyMusic ||
          slot.remoteMeta?.hasMusicAudio ||
          slot.musicTransceiver,
      );
      const patchedOffer: RTCSessionDescriptionInit = offer.sdp
        ? { type: offer.type, sdp: enhanceSdpForStereoMusic(offer.sdp, useStereo) }
        : offer;
      try {
        await slot.pc.setLocalDescription(patchedOffer);
      } catch {
        await slot.pc.setLocalDescription(offer);
      }
      if (slot.pc.localDescription && this.roomId) {
        // Send track_meta AFTER setLocalDescription so transceiver `mid` values are guaranteed populated!
        this.sendLocalTrackMeta(slot);
        this.sendSignalFn(
          this.roomId,
          slot.peerId,
          JSON.stringify({
            kind: 'offer',
            sdp: slot.pc.localDescription,
            seq: ++this.signalSeq,
          } satisfies SignalEnvelope),
        );
      }
    } catch {
      slot.needsRenegotiation = true;
    } finally {
      slot.makingOffer = false;
      if (slot.pc.signalingState === 'stable') {
        this.flushPendingNegotiation(slot);
      }
    }
  }

  private disposeSlot(slot: PeerSlot): void {
    this.clearSlotReconnectTimers(slot);
    if (slot.departTimer !== null) {
      window.clearTimeout(slot.departTimer);
      slot.departTimer = null;
    }
    try {
      slot.analyserSource?.disconnect();
    } catch {
      // Ignore cleanup error.
    }
    this.teardownMusicAnalyser(slot);
    this.teardownMusicWebAudioFallback(slot);
    try {
      slot.audioEl.pause();
      slot.audioEl.srcObject = null;
      slot.audioEl.remove();
    } catch {
      // Ignore cleanup error.
    }
    try {
      slot.screenAudioEl.pause();
      slot.screenAudioEl.srcObject = null;
      slot.screenAudioEl.remove();
    } catch {
      // Ignore cleanup error.
    }
    try {
      slot.musicAudioEl.pause();
      slot.musicAudioEl.srcObject = null;
      slot.musicAudioEl.remove();
    } catch {
      // Ignore cleanup error.
    }
    try {
      slot.ctrlChannel?.close();
    } catch {
      // Ignore cleanup error.
    }
    slot.ctrlChannel = null;
    try {
      slot.pc.close();
    } catch {
      // Ignore cleanup error.
    }
  }

  private startSpeakingDetector(): void {
    if (this.speakingTimer !== null) return;
    const buf = new Uint8Array(64);
    const computeLevel = (analyser: AnalyserNode | null): boolean => {
      if (!analyser) return false;
      analyser.getByteFrequencyData(buf);
      let sum = 0;
      for (let i = 0; i < buf.length; i += 1) sum += buf[i];
      return sum / buf.length > 14;
    };

    this.speakingTimer = window.setInterval(() => {
      let changed = false;
      const nextLocal = !this.muted && !this.deafened && computeLevel(this.localAnalyser);
      if (nextLocal !== this.localSpeaking) {
        this.localSpeaking = nextLocal;
        changed = true;
      }
      for (const slot of this.peers.values()) {
        const nextRemote = computeLevel(slot.analyser);
        if (nextRemote !== slot.speaking) {
          slot.speaking = nextRemote;
          changed = true;
        }
      }
      if (changed) this.emitSnapshot();
    }, 180);
  }

  private emitSnapshot(): void {
    const remotePeers: Record<string, RemotePeerMedia> = {};
    for (const [peerId, slot] of this.peers.entries()) {
      remotePeers[peerId] = {
        peerId,
        audioStream: slot.audioStream,
        screenAudioStream: slot.screenAudioStream,
        musicAudioStream: slot.musicAudioStream,
        cameraStream: slot.cameraStream,
        screenStream: slot.screenStream,
        videoStream: slot.screenStream ?? slot.cameraStream,
        remoteScreenAvailable: slot.remoteScreenAnnounced || Boolean(slot.screenStream),
        watchingMyScreen: slot.watchingMyScreen,
        connectionState: effectiveConnectionState(slot.pc),
        iceConnectionState: slot.pc.iceConnectionState,
        speaking: slot.speaking,
      };
    }
    this.onUpdateFn({
      localSpeaking: this.localSpeaking,
      micAvailable: Boolean(this.micStream),
      micError: this.micError,
      remotePeers,
    });
  }
}
