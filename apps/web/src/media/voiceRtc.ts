/**
 * Real WebRTC peer-to-peer audio + live screen-share mesh manager for Rune voice rooms.
 *
 * Signaling rides strictly over `rune-node`'s RAM-only `/v1/voice/signal` endpoints via
 * `rune-daemon` (`send_call_signal` / `poll_call_signals`), while media itself flows
 * end-to-end encrypted (DTLS-SRTP) directly between peers.
 */

export interface RemotePeerMedia {
  peerId: string;
  audioStream: MediaStream | null;
  videoStream: MediaStream | null;
  connectionState: RTCPeerConnectionState;
  speaking: boolean;
}

export interface IncomingCallInvite {
  senderId: string;
  senderName: string;
  roomId: string;
  roomLabel: string;
  callType?: 'dm' | 'group' | 'guild';
  guildId?: string;
  channelId?: string;
  receivedAt: number;
}

export interface CallResponseSignal {
  senderId: string;
  senderName: string;
  roomId: string;
}

type SignalEnvelope =
  | { kind: 'offer'; sdp: RTCSessionDescriptionInit }
  | { kind: 'answer'; sdp: RTCSessionDescriptionInit }
  | { kind: 'ice'; candidate: RTCIceCandidateInit }
  | {
      kind: 'call_invite';
      roomLabel: string;
      senderName: string;
      callType?: 'dm' | 'group' | 'guild';
      guildId?: string;
      channelId?: string;
    }
  | { kind: 'call_accept'; senderName: string }
  | { kind: 'call_decline'; senderName: string }
  | { kind: 'call_cancel'; senderName: string };

interface PeerSlot {
  peerId: string;
  pc: RTCPeerConnection;
  makingOffer: boolean;
  ignoreOffer: boolean;
  polite: boolean;
  screenSenders: RTCRtpSender[];
  audioEl: HTMLAudioElement;
  audioStream: MediaStream;
  videoStream: MediaStream | null;
  analyser: AnalyserNode | null;
  speaking: boolean;
}

const RTC_CONFIG: RTCConfiguration = {
  iceServers: [
    { urls: 'stun:stun.l.google.com:19302' },
    { urls: 'stun:stun1.l.google.com:19302' },
  ],
};

export class VoiceRtcManager {
  private selfId = '';
  private roomId: string | null = null;
  private micStream: MediaStream | null = null;
  private screenStream: MediaStream | null = null;
  private audioCtx: AudioContext | null = null;
  private localAnalyser: AnalyserNode | null = null;
  private localSpeaking = false;
  private muted = false;
  private deafened = false;
  private peerVolumes: Record<string, number> = {};
  private peers = new Map<string, PeerSlot>();
  private speakingTimer: number | null = null;

  private sendSignalFn: (roomId: string, targetPeerId: string, signalJson: string) => void;
  private onUpdateFn: (snapshot: {
    localSpeaking: boolean;
    remotePeers: Record<string, RemotePeerMedia>;
  }) => void;
  private onInviteFn: (invite: IncomingCallInvite) => void;
  private onAcceptFn?: (sig: CallResponseSignal) => void;
  private onDeclineFn?: (sig: CallResponseSignal) => void;
  private onCancelFn?: (sig: CallResponseSignal) => void;

  constructor(opts: {
    sendSignal: (roomId: string, targetPeerId: string, signalJson: string) => void;
    onUpdate: (snapshot: {
      localSpeaking: boolean;
      remotePeers: Record<string, RemotePeerMedia>;
    }) => void;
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
    opts: { muted: boolean; deafened: boolean; screenStream?: MediaStream | null },
  ): Promise<void> {
    if (this.roomId && this.roomId !== roomId) {
      this.leaveRoom();
    }
    this.selfId = selfId;
    this.roomId = roomId;
    this.muted = opts.muted;
    this.deafened = opts.deafened;
    this.screenStream = opts.screenStream ?? null;

    if (!this.micStream) {
      try {
        if (
          typeof navigator !== 'undefined' &&
          navigator.mediaDevices &&
          typeof navigator.mediaDevices.getUserMedia === 'function'
        ) {
          this.micStream = await navigator.mediaDevices.getUserMedia({
            audio: {
              echoCancellation: true,
              noiseSuppression: true,
              autoGainControl: true,
            },
            video: false,
          });
          this.applyLocalMuteState();
          this.attachLocalAnalyser(this.micStream);
        }
      } catch {
        // Proceed listen-only if microphone permission is denied or unavailable.
        this.micStream = null;
      }
    }

    this.startSpeakingDetector();
    this.emitSnapshot();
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

    if (this.micStream) {
      for (const t of this.micStream.getTracks()) t.stop();
      this.micStream = null;
    }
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
  }

  public setDeafened(deafened: boolean): void {
    this.deafened = deafened;
    this.applyLocalMuteState();
    for (const slot of this.peers.values()) {
      slot.audioEl.muted = deafened;
    }
  }

  public setPeerVolume(peerId: string, volumePercent: number): void {
    this.peerVolumes[peerId] = volumePercent;
    const slot = this.peers.get(peerId);
    if (slot) {
      slot.audioEl.volume = Math.max(0, Math.min(1, volumePercent / 100));
    }
  }

  public setScreenStream(stream: MediaStream | null): void {
    this.screenStream = stream;
    for (const slot of this.peers.values()) {
      this.syncScreenTracksForSlot(slot);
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
    },
  ): void {
    const env: SignalEnvelope = {
      kind: 'call_invite',
      roomLabel: payload.roomLabel,
      senderName: payload.senderName,
      callType: payload.callType,
      guildId: payload.guildId,
      channelId: payload.channelId,
    };
    this.sendSignalFn(payload.roomId, targetPeerId, JSON.stringify(env));
  }

  public sendCallAccept(targetPeerId: string, roomId: string, senderName: string): void {
    const env: SignalEnvelope = { kind: 'call_accept', senderName };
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

  public async handleSignalPacket(packet: {
    sender: string;
    room_id: string;
    signal_json: string;
    created_at: number;
  }): Promise<void> {
    if (!packet.sender || packet.sender === this.selfId) return;
    let parsed: SignalEnvelope;
    try {
      parsed = JSON.parse(packet.signal_json) as SignalEnvelope;
    } catch {
      return;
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
        receivedAt: packet.created_at * 1000 || Date.now(),
      });
      return;
    }

    if (parsed.kind === 'call_accept') {
      this.onAcceptFn?.({
        senderId: packet.sender,
        senderName: parsed.senderName || `${packet.sender.slice(0, 8)}…`,
        roomId: packet.room_id,
      });
      return;
    }

    if (parsed.kind === 'call_decline') {
      this.onDeclineFn?.({
        senderId: packet.sender,
        senderName: parsed.senderName || `${packet.sender.slice(0, 8)}…`,
        roomId: packet.room_id,
      });
      return;
    }

    if (parsed.kind === 'call_cancel') {
      this.onCancelFn?.({
        senderId: packet.sender,
        senderName: parsed.senderName || `${packet.sender.slice(0, 8)}…`,
        roomId: packet.room_id,
      });
      return;
    }

    if (!this.roomId || packet.room_id !== this.roomId) return;
    const slot = this.ensurePeerSlot(packet.sender);
    const { pc } = slot;

    try {
      if (parsed.kind === 'offer' || parsed.kind === 'answer') {
        const isOffer = parsed.kind === 'offer';
        const offerCollision =
          isOffer && (slot.makingOffer || pc.signalingState !== 'stable');
        slot.ignoreOffer = !slot.polite && offerCollision;
        if (slot.ignoreOffer) return;

        await pc.setRemoteDescription(new RTCSessionDescription(parsed.sdp));
        if (isOffer) {
          const answer = await pc.createAnswer();
          await pc.setLocalDescription(answer);
          if (pc.localDescription && this.roomId) {
            this.sendSignalFn(
              this.roomId,
              slot.peerId,
              JSON.stringify({ kind: 'answer', sdp: pc.localDescription } satisfies SignalEnvelope),
            );
          }
        }
      } else if (parsed.kind === 'ice') {
        try {
          await pc.addIceCandidate(new RTCIceCandidate(parsed.candidate));
        } catch {
          if (!slot.ignoreOffer) {
            // Ignore late ICE candidates during negotiation teardown.
          }
        }
      }
    } catch {
      // Resilient to transient WebRTC state races; next renegotiation heals cleanly.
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
    const audioStream = new MediaStream();
    const audioEl = document.createElement('audio');
    audioEl.autoplay = true;
    audioEl.muted = this.deafened;
    audioEl.volume = Math.max(0, Math.min(1, (this.peerVolumes[peerId] ?? 100) / 100));
    audioEl.srcObject = audioStream;

    const slot: PeerSlot = {
      peerId,
      pc,
      makingOffer: false,
      ignoreOffer: false,
      polite: this.selfId < peerId,
      screenSenders: [],
      audioEl,
      audioStream,
      videoStream: null,
      analyser: null,
      speaking: false,
    };

    this.peers.set(peerId, slot);

    // Attach local microphone audio track
    if (this.micStream) {
      for (const track of this.micStream.getAudioTracks()) {
        pc.addTrack(track, this.micStream);
      }
    } else {
      pc.addTransceiver('audio', { direction: 'recvonly' });
    }

    // Attach active screen share tracks if streaming
    this.syncScreenTracksForSlot(slot);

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
      void this.negotiateSlot(slot);
    };

    pc.onconnectionstatechange = () => {
      this.emitSnapshot();
    };

    pc.ontrack = (ev) => {
      const track = ev.track;
      if (track.kind === 'audio') {
        if (!slot.audioStream.getTracks().some((t) => t.id === track.id)) {
          slot.audioStream.addTrack(track);
        }
        void slot.audioEl.play().catch(() => {});
        const ctx = this.ensureAudioContext();
        if (ctx && !slot.analyser) {
          try {
            const src = ctx.createMediaStreamSource(slot.audioStream);
            const analyser = ctx.createAnalyser();
            analyser.fftSize = 256;
            src.connect(analyser);
            slot.analyser = analyser;
          } catch {
            // Ignore audio analysis error.
          }
        }
      } else if (track.kind === 'video') {
        const videoStream = ev.streams[0] ?? new MediaStream([track]);
        slot.videoStream = videoStream;
        track.onended = () => {
          if (slot.videoStream === videoStream) {
            slot.videoStream = null;
            this.emitSnapshot();
          }
        };
        track.onmute = () => {
          this.emitSnapshot();
        };
      }
      this.emitSnapshot();
    };

    // Trigger initial offer from the impolite peer (or when tracks are present)
    if (!slot.polite) {
      void this.negotiateSlot(slot);
    }

    return slot;
  }

  private syncScreenTracksForSlot(slot: PeerSlot): void {
    // Remove old screen senders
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
        try {
          const sender = slot.pc.addTrack(track, this.screenStream);
          slot.screenSenders.push(sender);
        } catch {
          // Ignore duplicate track errors.
        }
      }
    }
    void this.negotiateSlot(slot);
  }

  private async negotiateSlot(slot: PeerSlot): Promise<void> {
    if (!this.roomId || slot.makingOffer) return;
    try {
      slot.makingOffer = true;
      const offer = await slot.pc.createOffer();
      if (slot.pc.signalingState !== 'stable') return;
      await slot.pc.setLocalDescription(offer);
      if (slot.pc.localDescription && this.roomId) {
        this.sendSignalFn(
          this.roomId,
          slot.peerId,
          JSON.stringify({ kind: 'offer', sdp: slot.pc.localDescription } satisfies SignalEnvelope),
        );
      }
    } catch {
      // Negotiation will retry on next state change.
    } finally {
      slot.makingOffer = false;
    }
  }

  private disposeSlot(slot: PeerSlot): void {
    try {
      slot.audioEl.pause();
      slot.audioEl.srcObject = null;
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
        videoStream: slot.videoStream,
        connectionState: slot.pc.connectionState,
        speaking: slot.speaking,
      };
    }
    this.onUpdateFn({
      localSpeaking: this.localSpeaking,
      remotePeers,
    });
  }
}
