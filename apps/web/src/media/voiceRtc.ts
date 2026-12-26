/**
 * Real WebRTC peer-to-peer audio, camera video, and live screen-share mesh manager for Rune.
 *
 * Signaling rides strictly over `rune-node`'s RAM-only `/v1/voice/signal` endpoints via
 * `rune-daemon` (`send_call_signal` / `poll_call_signals`), while media itself flows
 * end-to-end encrypted (DTLS-SRTP) directly between peers.
 *
 * Key cross-platform WebRTC reliability guarantees (macOS WKWebView, Chromium, Firefox, Android):
 * - Hidden DOM-mounted `<audio playsinline autoplay>` sink (avoids Safari/WKWebView silent detached audio).
 * - Fresh `MediaStream([track])` assigned to `audioEl.srcObject` AFTER `ontrack` fires (avoids WebKit empty-stream silence bug).
 * - Per-peer serialized signaling queue + pending ICE candidate buffer (prevents `InvalidStateError` dropped ICE).
 * - Clean Perfect Negotiation with explicit rollback on polite peers + automatic ICE restart on failure.
 * - Multi-node signal deduplication + explicit `track_meta` signaling separating simultaneous Camera & Screen tracks.
 */

export interface RemotePeerMedia {
  peerId: string;
  audioStream: MediaStream | null;
  cameraStream: MediaStream | null;
  screenStream: MediaStream | null;
  /** Convenience fallback (`screenStream ?? cameraStream`). */
  videoStream: MediaStream | null;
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
  cameraStreamId: string | null;
  cameraTrackId: string | null;
  screenStreamId: string | null;
  screenTrackId: string | null;
}

type SignalEnvelope =
  | { kind: 'offer'; sdp: RTCSessionDescriptionInit; seq?: number }
  | { kind: 'answer'; sdp: RTCSessionDescriptionInit; seq?: number }
  | { kind: 'ice'; candidate: RTCIceCandidateInit }
  | {
      kind: 'track_meta';
      cameraStreamId: string | null;
      cameraTrackId: string | null;
      screenStreamId: string | null;
      screenTrackId: string | null;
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
  iceRestartCount: number;
  disconnectTimer: number | null;
  signalQueue: Promise<void>;
  pendingIceCandidates: RTCIceCandidateInit[];
  micSender: RTCRtpSender | null;
  cameraSender: RTCRtpSender | null;
  screenSenders: RTCRtpSender[];
  audioEl: HTMLAudioElement;
  audioStream: MediaStream | null;
  remoteVideoTracks: Map<string, { track: MediaStreamTrack; streamId: string | null }>;
  remoteMeta: RemoteTrackMeta | null;
  cameraStream: MediaStream | null;
  screenStream: MediaStream | null;
  analyser: AnalyserNode | null;
  analyserSource: MediaStreamAudioSourceNode | null;
  speaking: boolean;
}

const RTC_CONFIG: RTCConfiguration = {
  iceServers: [
    { urls: 'stun:stun.cloudflare.com:3478' },
    { urls: 'stun:stun.l.google.com:19302' },
    { urls: 'stun:stun1.l.google.com:19302' },
    { urls: 'stun:stun.nextcloud.com:443' },
  ],
  iceCandidatePoolSize: 4,
};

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
  private peerVolumes: Record<string, number> = {};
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

    // Resume AudioContext during user gesture so Safari/WKWebView & Chromium never suspend playback.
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
              slot.micSender = slot.pc.addTrack(micTrack, this.micStream);
              void this.negotiateSlot(slot);
            } catch {
              // Ignore duplicate track.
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

    try {
      this.micStream = await navigator.mediaDevices.getUserMedia({
        audio: {
          echoCancellation: true,
          noiseSuppression: true,
          autoGainControl: true,
        },
        video: false,
      });
      this.micError = null;
    } catch (firstErr) {
      // Fallback for virtual/Bluetooth mics that reject advanced WebRTC audio constraints
      try {
        this.micStream = await navigator.mediaDevices.getUserMedia({
          audio: true,
          video: false,
        });
        this.micError = null;
      } catch (secondErr) {
        this.micStream = null;
        const err = secondErr instanceof Error ? secondErr : firstErr instanceof Error ? firstErr : null;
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

  public setScreenStream(stream: MediaStream | null): void {
    this.screenStream = stream;
    for (const slot of this.peers.values()) {
      this.syncScreenTracksForSlot(slot, true);
    }
  }

  /** Synchronizes the mesh peer list with the live room roster from `rune-node`. */
  public syncPeers(remotePeerIds: string[]): void {
    if (!this.roomId) return;
    const activeSet = new Set(remotePeerIds.filter((id) => id && id !== this.selfId));

    // Drop departed peers
    for (const [peerId, slot] of Array.from(this.peers.entries())) {
      if (!activeSet.has(peerId)) {
        this.disposeSlot(slot);
        this.peers.delete(peerId);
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
    if (this.seenSignals.size > 500) {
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

    // Deduplicate signals delivered across multiple shared nodes
    const dedupKey = `${packet.sender}|${packet.room_id}|${packet.signal_json}`;
    if (
      parsed.kind !== 'call_invite' &&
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

    if (parsed.kind === 'track_meta') {
      slot.remoteMeta = {
        cameraStreamId: parsed.cameraStreamId,
        cameraTrackId: parsed.cameraTrackId,
        screenStreamId: parsed.screenStreamId,
        screenTrackId: parsed.screenTrackId,
      };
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
          // Explicit rollback for WebKit/Safari compatibility during glare collisions
          await pc.setLocalDescription({ type: 'rollback' });
        }
        await pc.setRemoteDescription(new RTCSessionDescription(parsed.sdp));
        await this.flushPendingIce(slot);

        if (isOffer) {
          const answer = await pc.createAnswer();
          await pc.setLocalDescription(answer);
          if (pc.localDescription && this.roomId) {
            this.sendSignalFn(
              this.roomId,
              slot.peerId,
              JSON.stringify({
                kind: 'answer',
                sdp: pc.localDescription,
                seq: ++this.signalSeq,
              } satisfies SignalEnvelope),
            );
            this.sendLocalTrackMeta(slot);
          }
        }
      } catch {
        // Resilient to transient state transitions.
      }
      return;
    }

    if (parsed.kind === 'ice') {
      if (!pc.remoteDescription || !pc.remoteDescription.type) {
        // Buffer early ICE candidates until remoteDescription is applied!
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

  private sendLocalTrackMeta(slot: PeerSlot): void {
    if (!this.roomId) return;
    const camTrack = this.cameraStream?.getVideoTracks().find((t) => t.readyState === 'live') ?? null;
    const scrTrack = this.screenStream?.getVideoTracks().find((t) => t.readyState === 'live') ?? null;
    const env: SignalEnvelope = {
      kind: 'track_meta',
      cameraStreamId: camTrack ? (this.cameraStream?.id ?? null) : null,
      cameraTrackId: camTrack ? camTrack.id : null,
      screenStreamId: scrTrack ? (this.screenStream?.id ?? null) : null,
      screenTrackId: scrTrack ? scrTrack.id : null,
    };
    this.sendSignalFn(this.roomId, slot.peerId, JSON.stringify(env));
  }

  private reclassifyRemoteVideoStreams(slot: PeerSlot): void {
    let nextCam: MediaStream | null = null;
    let nextScreen: MediaStream | null = null;
    const meta = slot.remoteMeta;

    // Clean out ended tracks
    for (const [tid, entry] of Array.from(slot.remoteVideoTracks.entries())) {
      if (entry.track.readyState === 'ended') {
        slot.remoteVideoTracks.delete(tid);
      }
    }

    const entries = Array.from(slot.remoteVideoTracks.values());
    if (meta) {
      for (const { track, streamId } of entries) {
        const matchesCam =
          (meta.cameraTrackId && track.id === meta.cameraTrackId) ||
          (meta.cameraStreamId && streamId === meta.cameraStreamId);
        const matchesScreen =
          (meta.screenTrackId && track.id === meta.screenTrackId) ||
          (meta.screenStreamId && streamId === meta.screenStreamId);

        if (matchesCam && !nextCam) {
          nextCam =
            slot.cameraStream && slot.cameraStream.getVideoTracks().some((t) => t.id === track.id)
              ? slot.cameraStream
              : new MediaStream([track]);
        } else if (matchesScreen && !nextScreen) {
          nextScreen =
            slot.screenStream && slot.screenStream.getVideoTracks().some((t) => t.id === track.id)
              ? slot.screenStream
              : new MediaStream([track]);
        }
      }
    } else {
      // Fallback for older peers without `track_meta`: show active video as screen share
      const firstLive = entries.find((e) => !e.track.muted) ?? entries[0];
      if (firstLive) {
        nextScreen =
          slot.screenStream &&
          slot.screenStream.getVideoTracks().some((t) => t.id === firstLive.track.id)
            ? slot.screenStream
            : new MediaStream([firstLive.track]);
      }
    }

    slot.cameraStream = nextCam;
    slot.screenStream = nextScreen;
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

    const pc = new RTCPeerConnection(RTC_CONFIG);
    const audioEl = document.createElement('audio');
    audioEl.autoplay = true;
    audioEl.setAttribute('playsinline', '');
    (audioEl as HTMLAudioElement & { playsInline?: boolean }).playsInline = true;
    audioEl.muted = this.deafened;
    audioEl.volume = Math.max(0, Math.min(1, (this.peerVolumes[peerId] ?? 100) / 100));
    // Mount `<audio>` inside the DOM so WebKit/WKWebView & Chromium never suspend audio output!
    const sink = ensureAudioSinkContainer();
    if (sink) sink.appendChild(audioEl);

    const slot: PeerSlot = {
      peerId,
      pc,
      makingOffer: false,
      ignoreOffer: false,
      polite: this.selfId < peerId,
      initialized: false,
      iceRestartCount: 0,
      disconnectTimer: null,
      signalQueue: Promise.resolve(),
      pendingIceCandidates: [],
      micSender: null,
      cameraSender: null,
      screenSenders: [],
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

    // 2. Attach active local camera & screen share tracks BEFORE enabling negotiationneeded
    this.syncCameraTrackForSlot(slot, false);
    this.syncScreenTracksForSlot(slot, false);
    slot.initialized = true;

    pc.onicecandidate = (ev) => {
      if (ev.candidate && this.roomId) {
        this.sendSignalFn(
          this.roomId,
          peerId,
          JSON.stringify({ kind: 'ice', candidate: ev.candidate.toJSON() } satisfies SignalEnvelope),
        );
      }
    };

    pc.onnegotiationneeded = () => {
      if (!slot.initialized) return;
      // During initial join, only the impolite peer initiates the first offer to avoid glare.
      if (!pc.remoteDescription && slot.polite) return;
      void this.negotiateSlot(slot);
    };

    pc.onconnectionstatechange = () => {
      if (pc.connectionState === 'connected') {
        slot.iceRestartCount = 0;
        if (slot.disconnectTimer !== null) {
          window.clearTimeout(slot.disconnectTimer);
          slot.disconnectTimer = null;
        }
        this.unlockAudioPlayback();
      }
      this.emitSnapshot();
    };

    pc.oniceconnectionstatechange = () => {
      const st = pc.iceConnectionState;
      if (st === 'connected' || st === 'completed') {
        slot.iceRestartCount = 0;
        if (slot.disconnectTimer !== null) {
          window.clearTimeout(slot.disconnectTimer);
          slot.disconnectTimer = null;
        }
        this.unlockAudioPlayback();
      } else if (st === 'failed') {
        this.scheduleIceRestart(slot, 300);
      } else if (st === 'disconnected') {
        this.scheduleIceRestart(slot, 4000);
      }
      this.emitSnapshot();
    };

    pc.ontrack = (ev) => {
      const track = ev.track;
      if (track.kind === 'audio') {
        // Assign a FRESH MediaStream containing the live remote audio track so
        // Safari/WKWebView binds CoreAudio output reliably!
        const freshAudio = new MediaStream([track]);
        slot.audioStream = freshAudio;
        slot.audioEl.srcObject = freshAudio;
        slot.audioEl.muted = this.deafened;
        slot.audioEl.volume = Math.max(0, Math.min(1, (this.peerVolumes[peerId] ?? 100) / 100));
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
        slot.remoteVideoTracks.set(track.id, { track, streamId });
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

    // Single initial offer strictly from the impolite peer (prevents triple-offer glare)
    if (!slot.polite) {
      void this.negotiateSlot(slot);
    } else if (this.cameraStream || this.screenStream) {
      this.sendLocalTrackMeta(slot);
    }

    return slot;
  }

  private scheduleIceRestart(slot: PeerSlot, delayMs: number): void {
    if (slot.polite || slot.iceRestartCount >= 3) return;
    if (slot.disconnectTimer !== null) return;
    slot.disconnectTimer = window.setTimeout(() => {
      slot.disconnectTimer = null;
      if (!this.roomId || this.peers.get(slot.peerId) !== slot) return;
      const st = slot.pc.iceConnectionState;
      if (st === 'failed' || st === 'disconnected') {
        slot.iceRestartCount += 1;
        void this.negotiateSlot(slot, true);
      }
    }, delayMs);
  }

  private syncCameraTrackForSlot(slot: PeerSlot, negotiate: boolean): void {
    if (slot.cameraSender) {
      try {
        slot.pc.removeTrack(slot.cameraSender);
      } catch {
        // Ignore already-removed sender.
      }
      slot.cameraSender = null;
    }

    if (this.cameraStream) {
      const camTrack = this.cameraStream.getVideoTracks().find((t) => t.readyState === 'live');
      if (camTrack) {
        try {
          slot.cameraSender = slot.pc.addTrack(camTrack, this.cameraStream);
        } catch {
          // Ignore duplicate track.
        }
      }
    }

    if (negotiate) {
      this.sendLocalTrackMeta(slot);
      void this.negotiateSlot(slot);
    }
  }

  private syncScreenTracksForSlot(slot: PeerSlot, negotiate: boolean): void {
    for (const sender of slot.screenSenders) {
      try {
        slot.pc.removeTrack(sender);
      } catch {
        // Ignore already-removed sender.
      }
    }
    slot.screenSenders = [];

    if (this.screenStream) {
      for (const track of this.screenStream.getTracks()) {
        if (track.readyState !== 'live') continue;
        try {
          const sender = slot.pc.addTrack(track, this.screenStream);
          slot.screenSenders.push(sender);
        } catch {
          // Ignore duplicate track errors.
        }
      }
    }

    if (negotiate) {
      this.sendLocalTrackMeta(slot);
      void this.negotiateSlot(slot);
    }
  }

  private async negotiateSlot(slot: PeerSlot, iceRestart = false): Promise<void> {
    if (!this.roomId || slot.makingOffer || this.peers.get(slot.peerId) !== slot) return;
    try {
      slot.makingOffer = true;
      const offer = await slot.pc.createOffer(iceRestart ? { iceRestart: true } : undefined);
      if (slot.pc.signalingState !== 'stable') return;
      await slot.pc.setLocalDescription(offer);
      if (slot.pc.localDescription && this.roomId) {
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
      // Negotiation will retry on next state change.
    } finally {
      slot.makingOffer = false;
    }
  }

  private disposeSlot(slot: PeerSlot): void {
    if (slot.disconnectTimer !== null) {
      window.clearTimeout(slot.disconnectTimer);
      slot.disconnectTimer = null;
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
        connectionState: slot.pc.connectionState,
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
