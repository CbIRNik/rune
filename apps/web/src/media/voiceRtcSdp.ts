/**
 * SDP, ICE/TURN configuration, codec preference, and RTP encoder/receiver tuning helpers
 * extracted from `VoiceRtcManager`.
 */

import { MediaDeviceSettings } from '../types/rune';
import { isInsertableStreamsSupported } from './sframeTransform';

export const DEFAULT_STUN_SERVERS: RTCIceServer[] = [
  { urls: 'stun:stun.cloudflare.com:3478' },
  { urls: 'stun:stun.l.google.com:19302' },
];

export function effectiveConnectionState(pc: RTCPeerConnection): RTCPeerConnectionState {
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

export function isTurnIceServer(entry: RTCIceServer): boolean {
  const list = Array.isArray(entry.urls) ? entry.urls : [entry.urls];
  return list.some((u) => {
    const lower = String(u).toLowerCase();
    return lower.startsWith('turn:') || lower.startsWith('turns:');
  });
}

/**
 * Builds an `RTCConfiguration` obeying strict IP-protection (`forceTurnRelay`):
 * - When `forceTurnRelay` is active, third-party public STUN servers are NEVER added,
 *   non-TURN entries are filtered out, and `iceTransportPolicy` is forced to `'relay'`.
 * - Returns an optional user-facing `turnWarning` if relay mode is active with zero TURN servers.
 */
export function buildRtcConfiguration(opts: {
  mediaSettings: MediaDeviceSettings;
  nodeIceServers: RTCIceServer[];
  hasSframeKey: boolean;
}): {
  config: RTCConfiguration & { encodedInsertableStreams?: boolean };
  turnWarning: string | null;
} {
  const turnUrl = opts.mediaSettings.turnServerUrl?.trim();
  const forceRelay = Boolean(opts.mediaSettings.forceTurnRelay);
  const iceServers: RTCIceServer[] = [];
  const seenUrls = new Set<string>();
  const pushServer = (entry: RTCIceServer) => {
    const key = Array.isArray(entry.urls) ? entry.urls.join(',') : String(entry.urls);
    if (!key || seenUrls.has(key)) return;
    seenUrls.add(key);
    iceServers.push(entry);
  };

  // 1. User-configured manual TURN override (highest priority if provided).
  if (turnUrl) {
    pushServer({
      urls: turnUrl,
      ...(opts.mediaSettings.turnUsername?.trim()
        ? { username: opts.mediaSettings.turnUsername.trim() }
        : {}),
      ...(opts.mediaSettings.turnCredential?.trim()
        ? { credential: opts.mediaSettings.turnCredential.trim() }
        : {}),
    });
  }

  // 2. Embedded STUN/TURN servers automatically provisioned by connected `rune-node`s.
  for (const nodeIce of opts.nodeIceServers) {
    if (!forceRelay || isTurnIceServer(nodeIce)) {
      pushServer(nodeIce);
    }
  }

  // 3. Public fallback STUN servers ONLY when IP-protection (`forceTurnRelay`) is disabled.
  if (!forceRelay) {
    for (const stun of DEFAULT_STUN_SERVERS) {
      pushServer(stun);
    }
  }

  const filteredServers = forceRelay ? iceServers.filter(isTurnIceServer) : iceServers;
  const turnWarning =
    forceRelay && filteredServers.length === 0
      ? 'Защита IP активна: нет доступного TURN-сервера (подключите ноду с TURN или укажите свой в настройках медиа)'
      : null;

  const config: RTCConfiguration & { encodedInsertableStreams?: boolean } = {
    iceServers: filteredServers,
    iceTransportPolicy: forceRelay ? 'relay' : 'all',
    iceCandidatePoolSize: forceRelay && filteredServers.length === 0 ? 0 : 2,
  };
  if (opts.hasSframeKey && isInsertableStreamsSupported()) {
    config.encodedInsertableStreams = true;
  }
  return { config, turnWarning };
}

/**
 * Enhances ALL Opus fmtp lines in SDP for crisp wideband/stereo audio
 * (`maxplaybackrate=48000;sprop-maxcapturerate=48000;stereo=1;sprop-stereo=1;maxaveragebitrate=128000;usedtx=0`)
 * across every audio m-line (mic + music) to prevent narrowband "call-mode" compression.
 */
export function enhanceSdpForStereoMusic(
  sdp: string | undefined,
  stereoMusic: boolean,
): string | undefined {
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

export function applyCodecPreferences(
  pc: RTCPeerConnection,
  mediaSettings: MediaDeviceSettings,
): void {
  if (
    typeof RTCRtpReceiver === 'undefined' ||
    typeof RTCRtpReceiver.getCapabilities !== 'function'
  ) {
    return;
  }
  const videoCaps = RTCRtpReceiver.getCapabilities('video')?.codecs ?? [];
  const audioCaps = RTCRtpReceiver.getCapabilities('audio')?.codecs ?? [];

  const preferredVideoOrder: string[] = (() => {
    switch (mediaSettings.callVideoCodec) {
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
    switch (mediaSettings.callAudioCodec) {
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

export function applyScreenEncoderParams(
  sender: RTCRtpSender,
  opts: { bitrateKbps: number; fps: number; contentHint: 'motion' | 'text' },
): void {
  if (typeof sender.getParameters !== 'function' || typeof sender.setParameters !== 'function') {
    return;
  }
  try {
    const params = sender.getParameters();
    if (!params.encodings || params.encodings.length === 0) {
      params.encodings = [{}];
    }
    params.encodings[0].maxBitrate = opts.bitrateKbps * 1000;
    params.encodings[0].maxFramerate = opts.fps;
    (params as RTCRtpSendParameters & { degradationPreference?: string }).degradationPreference =
      opts.contentHint === 'text' ? 'maintain-resolution' : 'maintain-framerate';
    void sender.setParameters(params).catch(() => {});
  } catch {
    // Ignore unsupported encoder parameter hints.
  }
}

export function applyMusicEncoderParams(sender: RTCRtpSender): void {
  if (typeof sender.getParameters !== 'function' || typeof sender.setParameters !== 'function') {
    return;
  }
  try {
    const params = sender.getParameters();
    if (!params.encodings || params.encodings.length === 0) {
      params.encodings = [{}];
    }
    params.encodings[0].maxBitrate = 128_000;
    (
      params.encodings[0] as RTCRtpEncodingParameters & { networkPriority?: string }
    ).networkPriority = 'high';
    void sender.setParameters(params).catch(() => {});
  } catch {
    // Ignore unsupported bitrate hints.
  }
}

/**
 * Configures a smooth 280 ms playout/jitter buffer specifically on the music receiver so stereo
 * music never stutters on Wi-Fi/mobile jitter while keeping microphone voice ultra-low-latency!
 */
export function applyMusicReceiverJitterBuffer(
  receiver: RTCRtpReceiver | null | undefined,
): void {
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

export function findTransceiverMid(
  pc: RTCPeerConnection,
  sender: RTCRtpSender | null,
): string | null {
  if (!sender) return null;
  const tr = pc.getTransceivers().find((t) => t.sender === sender);
  return tr?.mid ?? null;
}

export function isTransceiverReceiving(
  pc: RTCPeerConnection,
  trackId: string,
  mid: string | null,
): boolean {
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
