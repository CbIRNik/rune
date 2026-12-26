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

export interface RemotePeerMedia {
  peerId: string;
  audioStream: MediaStream | null;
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
  senderId: string;
  senderName: string;
  roomId: string;
  senderNodes?: CallSignalingNodeHint[];
}

export interface VoiceRtcSnapshot {
  localSpeaking: boolean;
  micAvailable: boolean;
  micError: string | null;
  remotePeers: Record<string, RemotePeerMedia>;
}

interface RemoteTrackMeta {
  cameraMid: string | null;
  screenMid: string | null;
  cameraStreamId: string | null;
  cameraTrackId: string | null;
  screenStreamId: string | null;
  screenTrackId: string | null;
  hasCamera: boolean;
  hasScreen: boolean;
}

type SignalEnvelope =
  | { kind: 'offer'; sdp: RTCSessionDescriptionInit; seq?: number }
  | { kind: 'answer'; sdp: RTCSessionDescriptionInit; seq?: number }
  | { kind: 'ice'; candidate: RTCIceCandidateInit }
  | { kind: 'request_offer'; iceRestart?: boolean }
  | { kind: 'stream_announce'; active: boolean }
  | { kind: 'stream_watch'; watching: boolean }
  | {
      kind: 'track_meta';
      cameraMid?: string | null;
      screenMid?: string | null;
      cameraStreamId: string | null;
      cameraTrackId: string | null;
      screenStreamId: string | null;
      screenTrackId: string | null;
      hasCamera?: boolean;
      hasScreen?: boolean;
    }
  | {
      kind: 'call_invite';
      roomLabel: string;
      senderName: string;
      callType?: 'dm' | 'group' | 'guild';
      guildId?: string;
      channelId?: string;
      senderNodes?: CallSignalingNodeHint[];
    }
  | { kind: 'call_accept'; senderName: string; senderNodes?: CallSignalingNodeHint[] }
  | { kind: 'call_decline'; senderName: string }
  | { kind: 'call_cancel'; senderName: string };

interface PeerSlot {
  peerId: string;
  pc: RTCPeerConnection;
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
  micSender: RTCRtpSender | null;
  cameraSender: RTCRtpSender | null;
  screenSenders: RTCRtpSender[];
  screenVideoSender: RTCRtpSender | null;
  watchingMyScreen: boolean;
  remoteScreenAnnounced: boolean;
  audioEl: HTMLAudioElement;
  audioStream: MediaStream | null;
  remoteVideoTracks: Map<
    string,
    { track: MediaStreamTrack; streamId: string | null; mid: string | null }
  >;
  remoteMeta: RemoteTrackMeta | null;
  cameraStream: MediaStream | null;
  screenStream: MediaStream | null;
  analyser: AnalyserNode | null;
  analyserSource: MediaStreamAudioSourceNode | null;
  speaking: boolean;
}

const DEFAULT_STUN_SERVERS: RTCIceServer[] = [
  { urls: 'stun:stun.cloudflare.com:3478' },
  { urls: 'stun:stun.l.google.com:19302' },
  { urls: 'stun:stun1.l.google.com:19302' },
  { urls: 'stun:stun.nextcloud.com:443' },
  { urls: 'stun:stun.stunprotocol.org:3478' },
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

export class VoiceRtcManager {
  private selfId = '';
  private roomId: string | null = null;
  private micStream: MediaStream | null = null;
  private micError: string | null = null;
  private cameraStream: MediaStream | null = null;
  private screenStream: MediaStream | null = null;
  private audioCtx: AudioContext | null = null;
  private localAnalyser: AnalyserNode | null = null;
  private localSpeaking = false;
  private muted = false;
  private deafened = false;
  private mediaSettings: MediaDeviceSettings = { ...DEFAULT_MEDIA_DEVICE_SETTINGS };
  private peerVolumes: Record<string, number> = {};
  private watchedRemoteStreams = new Set<string>();
  private peers = new Map<string, PeerSlot>();
  private speakingTimer: number | null = null;
  private seenSignals = new Set<string>();
  private signalSeq = 0;

  private sendSignalFn: (roomId: string, targetPeerId: string, signalJson: string) => void;
  private onUpdateFn: (snapshot: VoiceRtcSnapshot) => void;
  private onInviteFn: (invite: IncomingCallInvite) => void;
  private onAcceptFn?: (sig: CallResponseSignal) => void;
  private onDeclineFn?: (sig: CallResponseSignal) => void;
  private onCancelFn?: (sig: CallResponseSignal) => void;

  constructor(opts: {
    sendSignal: (roomId: string, targetPeerId: string, signalJson: string) => void;
    onUpdate: (snapshot: VoiceRtcSnapshot) => void;
    onCallInvite: (invite: IncomingCallInvite) => void;
    onCallAccept?: (sig: CallResponseSignal) => void;
    onCallDecline?: (sig: CallResponseSignal) => void;
    onCallCancel?: (sig: CallResponseSignal) => void;
  }) {
    this.sendSignalFn = opts.sendSignal;
    this.onUpdateFn = opts.onUpdate;
    this.onInviteFn = opts.onCallInvite;
    this.onAcceptFn = opts.onCallAccept;
    this.onDeclineFn = opts.onCallDecline;
    this.onCancelFn = opts.onCallCancel;
  }

  public getActiveRoomId(): string | null {
    return this.roomId;
  }

  public setMediaSettings(next: MediaDeviceSettings): void {
    const prev = this.mediaSettings;
    this.mediaSettings = { ...next };

    if (prev.audioOutputId !== next.audioOutputId) {
      for (const slot of this.peers.values()) {
        applySinkId(slot.audioEl, next.audioOutputId);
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
    const iceServers: RTCIceServer[] = [...DEFAULT_STUN_SERVERS];
    const turnUrl = this.mediaSettings.turnServerUrl?.trim();
    if (turnUrl) {
      iceServers.push({
        urls: turnUrl,
        ...(this.mediaSettings.turnUsername?.trim()
          ? { username: this.mediaSettings.turnUsername.trim() }
          : {}),
        ...(this.mediaSettings.turnCredential?.trim()
          ? { credential: this.mediaSettings.turnCredential.trim() }
          : {}),
      });
    }
    return {
      iceServers,
      iceCandidatePoolSize: 4,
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
    this.selfId = selfId;
    this.roomId = roomId;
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

    const micRes = await this.acquireMicrophone();
    this.startSpeakingDetector();
    this.emitSnapshot();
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
            try {
              slot.suppressNegotiationNeeded = true;
              slot.micSender = slot.pc.addTrack(micTrack, this.micStream);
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
    const constraints: MediaTrackConstraints = {
      echoCancellation: ms.echoCancellationInCalls,
      noiseSuppression: ms.noiseSuppression !== 'off',
      autoGainControl: ms.autoGainControl,
      sampleRate: 48000,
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

  /** Called on user interactions in the voice room to unblock any paused WebKit audio elements. */
  public unlockAudioPlayback(): void {
    if (this.audioCtx && this.audioCtx.state === 'suspended') {
      void this.audioCtx.resume().catch(() => {});
    }
    for (const slot of this.peers.values()) {
      if (slot.audioEl.srcObject && slot.audioEl.paused) {
        void slot.audioEl.play().catch(() => {});
      }
    }
  }

  public leaveRoom(): void {
    this.roomId = null;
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
    }
    this.unlockAudioPlayback();
  }

  public setPeerVolume(peerId: string, volumePercent: number): void {
    this.peerVolumes[peerId] = volumePercent;
    const slot = this.peers.get(peerId);
    if (slot) {
      slot.audioEl.volume = Math.max(0, Math.min(1, volumePercent / 100));
    }
  }

  public setCameraStream(stream: MediaStream | null): void {
    this.cameraStream = stream;
    for (const slot of this.peers.values()) {
      this.syncCameraTrackForSlot(slot, true);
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
        this.sendSignalFn(
          this.roomId,
          slot.peerId,
          JSON.stringify({ kind: 'stream_announce', active } satisfies SignalEnvelope),
        );
      }
      if (!active) {
        slot.watchingMyScreen = false;
        this.syncScreenTracksForSlot(slot, true);
      } else if (slot.watchingMyScreen) {
        this.syncScreenTracksForSlot(slot, true);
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
      }
      this.sendSignalFn(
        this.roomId,
        peerId,
        JSON.stringify({ kind: 'stream_watch', watching } satisfies SignalEnvelope),
      );
      this.reclassifyRemoteVideoStreams(slot);
      this.emitSnapshot();
    }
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
  ): void {
    const env: SignalEnvelope = { kind: 'call_accept', senderName, senderNodes };
    this.sendSignalFn(roomId, targetPeerId, JSON.stringify(env));
  }

  public sendCallDecline(targetPeerId: string, roomId: string, senderName: string): void {
    const env: SignalEnvelope = { kind: 'call_decline', senderName };
    this.sendSignalFn(roomId, targetPeerId, JSON.stringify(env));
  }

  public sendCallCancel(targetPeerId: string, roomId: string, senderName: string): void {
    const env: SignalEnvelope = { kind: 'call_cancel', senderName };
    this.sendSignalFn(roomId, targetPeerId, JSON.stringify(env));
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

    const dedupKey = `${packet.sender}|${packet.room_id}|${packet.signal_json}`;
    if (
      parsed.kind !== 'call_invite' &&
      parsed.kind !== 'stream_watch' &&
      parsed.kind !== 'stream_announce' &&
      parsed.kind !== 'request_offer' &&
      !this.rememberSignalKey(dedupKey)
    ) {
      return Promise.resolve();
    }

    if (parsed.kind === 'call_invite') {
      this.onInviteFn({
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
        senderId: packet.sender,
        senderName: parsed.senderName || `${packet.sender.slice(0, 8)}…`,
        roomId: packet.room_id,
        senderNodes: parsed.senderNodes,
      });
      return Promise.resolve();
    }

    if (parsed.kind === 'call_decline') {
      this.onDeclineFn?.({
        senderId: packet.sender,
        senderName: parsed.senderName || `${packet.sender.slice(0, 8)}…`,
        roomId: packet.room_id,
      });
      return Promise.resolve();
    }

    if (parsed.kind === 'call_cancel') {
      this.onCancelFn?.({
        senderId: packet.sender,
        senderName: parsed.senderName || `${packet.sender.slice(0, 8)}…`,
        roomId: packet.room_id,
      });
      return Promise.resolve();
    }

    if (!this.roomId || packet.room_id !== this.roomId) return Promise.resolve();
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

    if (parsed.kind === 'stream_announce') {
      slot.remoteScreenAnnounced = parsed.active;
      if (!parsed.active) {
        this.watchedRemoteStreams.delete(slot.peerId);
        slot.screenStream = null;
      }
      this.reclassifyRemoteVideoStreams(slot);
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
      this.emitSnapshot();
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
      slot.remoteMeta = {
        cameraMid: parsed.cameraMid ?? null,
        screenMid: parsed.screenMid ?? null,
        cameraStreamId: parsed.cameraStreamId,
        cameraTrackId: parsed.cameraTrackId,
        screenStreamId: parsed.screenStreamId,
        screenTrackId: parsed.screenTrackId,
        hasCamera: parsed.hasCamera ?? Boolean(parsed.cameraTrackId || parsed.cameraStreamId || parsed.cameraMid),
        hasScreen: parsed.hasScreen ?? Boolean(parsed.screenTrackId || parsed.screenStreamId || parsed.screenMid),
      };
      if (slot.remoteMeta.hasScreen) {
        slot.remoteScreenAnnounced = true;
      }
      this.reclassifyRemoteVideoStreams(slot);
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

        if (isOffer) {
          this.applyCodecPreferences(pc);
          const answer = await pc.createAnswer();
          await pc.setLocalDescription(answer);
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
    const camTrack =
      this.cameraStream?.getVideoTracks().find((t) => t.readyState === 'live') ?? null;
    const sendingScreen = slot.watchingMyScreen && Boolean(this.screenStream);
    const scrTrack = sendingScreen
      ? (this.screenStream?.getVideoTracks().find((t) => t.readyState === 'live') ?? null)
      : null;

    const cameraMid = this.findTransceiverMid(slot.pc, slot.cameraSender);
    const screenMid = this.findTransceiverMid(slot.pc, slot.screenVideoSender);

    const env: SignalEnvelope = {
      kind: 'track_meta',
      cameraMid,
      screenMid,
      cameraStreamId: camTrack ? (this.cameraStream?.id ?? null) : null,
      cameraTrackId: camTrack ? camTrack.id : null,
      screenStreamId: scrTrack ? (this.screenStream?.id ?? null) : null,
      screenTrackId: scrTrack ? scrTrack.id : null,
      hasCamera: Boolean(camTrack),
      hasScreen: Boolean(scrTrack),
    };
    this.sendSignalFn(this.roomId, slot.peerId, JSON.stringify(env));
  }

  private reclassifyRemoteVideoStreams(slot: PeerSlot): void {
    let nextCam: MediaStream | null = null;
    let nextScreen: MediaStream | null = null;
    const meta = slot.remoteMeta;
    const isWatchingScreen = this.watchedRemoteStreams.has(slot.peerId);

    // Clean out ended tracks
    for (const [tid, entry] of Array.from(slot.remoteVideoTracks.entries())) {
      if (entry.track.readyState === 'ended') {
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

    if (meta) {
      for (const { track, streamId, mid } of entries) {
        const matchesScreen =
          (meta.screenMid && mid && mid === meta.screenMid) ||
          (meta.screenStreamId && streamId && streamId === meta.screenStreamId) ||
          (meta.screenTrackId && track.id === meta.screenTrackId);
        const matchesCam =
          (meta.cameraMid && mid && mid === meta.cameraMid) ||
          (meta.cameraStreamId && streamId && streamId === meta.cameraStreamId) ||
          (meta.cameraTrackId && track.id === meta.cameraTrackId);

        if (matchesScreen && !nextScreen) {
          usedTrackIds.add(track.id);
          if (isWatchingScreen) {
            nextScreen = reuseOrCreate(slot.screenStream, track);
          }
        } else if (matchesCam && !nextCam) {
          usedTrackIds.add(track.id);
          nextCam = reuseOrCreate(slot.cameraStream, track);
        }
      }
    }

    // Safety fallback: NEVER silently drop a live incoming video track when WebKit/Android
    // rewrites track.id or leaves ev.streams empty!
    for (const { track } of entries) {
      if (usedTrackIds.has(track.id)) continue;
      if (track.readyState !== 'live') continue;
      if (isWatchingScreen && (meta?.hasScreen || slot.remoteScreenAnnounced) && !nextScreen) {
        nextScreen = reuseOrCreate(slot.screenStream, track);
        usedTrackIds.add(track.id);
      } else if ((!meta || meta.hasCamera || !slot.remoteScreenAnnounced) && !nextCam) {
        nextCam = reuseOrCreate(slot.cameraStream, track);
        usedTrackIds.add(track.id);
      } else if (isWatchingScreen && !nextScreen) {
        nextScreen = reuseOrCreate(slot.screenStream, track);
        usedTrackIds.add(track.id);
      }
    }

    slot.cameraStream = nextCam;
    slot.screenStream = isWatchingScreen ? nextScreen : null;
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
      const src = ctx.createMediaStreamSource(stream);
      const analyser = ctx.createAnalyser();
      analyser.fftSize = 256;
      src.connect(analyser);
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

    const sink = ensureAudioSinkContainer();
    if (sink) sink.appendChild(audioEl);

    const slot: PeerSlot = {
      peerId,
      pc,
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
      micSender: null,
      cameraSender: null,
      screenSenders: [],
      screenVideoSender: null,
      watchingMyScreen: false,
      remoteScreenAnnounced: false,
      audioEl,
      audioStream: null,
      remoteVideoTracks: new Map(),
      remoteMeta: null,
      cameraStream: null,
      screenStream: null,
      analyser: null,
      analyserSource: null,
      speaking: false,
    };

    this.peers.set(peerId, slot);

    // 1. Attach local microphone audio track (or recvonly transceiver if listen-only)
    if (this.micStream) {
      const micTrack = this.micStream.getAudioTracks()[0];
      if (micTrack) {
        slot.micSender = pc.addTrack(micTrack, this.micStream);
      }
    } else {
      pc.addTransceiver('audio', { direction: 'recvonly' });
    }

    // 2. Attach active local camera track (screen tracks are opt-in on `stream_watch`)
    this.syncCameraTrackForSlot(slot, false);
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
        this.scheduleIceRestart(slot, 600);
      } else if (st === 'disconnected') {
        this.scheduleIceRestart(slot, 3500);
      }
      this.emitSnapshot();
    };

    pc.ontrack = (ev) => {
      const track = ev.track;
      if (track.kind === 'audio') {
        const freshAudio = new MediaStream([track]);
        slot.audioStream = freshAudio;
        slot.audioEl.srcObject = freshAudio;
        slot.audioEl.muted = this.deafened;
        slot.audioEl.volume = Math.max(0, Math.min(1, (this.peerVolumes[peerId] ?? 100) / 100));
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
      } else if (track.kind === 'video') {
        const streamId = ev.streams[0]?.id ?? null;
        const mid = ev.transceiver?.mid ?? null;
        slot.remoteVideoTracks.set(track.id, { track, streamId, mid });
        track.onended = () => {
          slot.remoteVideoTracks.delete(track.id);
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

    // Announce our active screen share to the newly connected peer (opt-in card!)
    if (this.screenStream && this.roomId) {
      this.sendSignalFn(
        this.roomId,
        peerId,
        JSON.stringify({ kind: 'stream_announce', active: true } satisfies SignalEnvelope),
      );
    }

    // Impolite peer initiates first offer; polite peer runs a 3.5s handshake watchdog
    // in case the impolite peer's initial offer arrived before we joined!
    if (!slot.polite) {
      this.requestNegotiation(slot);
    } else {
      if (this.cameraStream) {
        this.sendLocalTrackMeta(slot);
      }
      slot.handshakeWatchdog = window.setTimeout(() => {
        slot.handshakeWatchdog = null;
        if (!this.roomId || this.peers.get(peerId) !== slot) return;
        if (!slot.pc.remoteDescription && slot.pc.signalingState === 'stable') {
          this.sendSignalFn(
            this.roomId,
            peerId,
            JSON.stringify({ kind: 'request_offer' } satisfies SignalEnvelope),
          );
          // Fallback: if still no reply after 2.5s more, offer directly
          slot.handshakeWatchdog = window.setTimeout(() => {
            slot.handshakeWatchdog = null;
            if (!this.roomId || this.peers.get(peerId) !== slot) return;
            if (!slot.pc.remoteDescription && slot.pc.signalingState === 'stable') {
              this.requestNegotiation(slot);
            }
          }, 2500);
        }
      }, 3000);
    }

    return slot;
  }

  private clearSlotReconnectTimers(slot: PeerSlot): void {
    slot.iceRestartCount = 0;
    if (slot.disconnectTimer !== null) {
      window.clearTimeout(slot.disconnectTimer);
      slot.disconnectTimer = null;
    }
    if (slot.handshakeWatchdog !== null) {
      window.clearTimeout(slot.handshakeWatchdog);
      slot.handshakeWatchdog = null;
    }
  }

  private scheduleIceRestart(slot: PeerSlot, delayMs: number): void {
    if (slot.iceRestartCount >= 4) return;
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

      if (this.screenStream && slot.watchingMyScreen) {
        for (const track of this.screenStream.getTracks()) {
          if (track.readyState !== 'live') continue;
          try {
            const sender = slot.pc.addTrack(track, this.screenStream);
            slot.screenSenders.push(sender);
            if (track.kind === 'video') {
              slot.screenVideoSender = sender;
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
      await slot.pc.setLocalDescription(offer);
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
    try {
      slot.audioEl.pause();
      slot.audioEl.srcObject = null;
      slot.audioEl.remove();
    } catch {
      // Ignore cleanup error.
    }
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
