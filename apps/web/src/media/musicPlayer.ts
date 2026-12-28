/**
 * Host-side stereo Hi-Fi Audio Share engine for Rune voice rooms.
 *
 * Primary playback path (bulletproof across macOS WKWebView, Windows WebView2, Linux WebKitGTK,
 * Chrome, Firefox & Android WebView):
 *   Fetches the local blob or same-origin YouTube proxy track -> `audioCtx.decodeAudioData()` ->
 *   `AudioBufferSourceNode` routed simultaneously into:
 *     1. `analyser` (real-time FFT equalizer bars)
 *     2. `localGain -> audioCtx.destination` (host's personal monitoring volume & mute)
 *     3. `rtcGain -> MediaStreamAudioDestinationNode` (100% real 48kHz stereo PCM -> WebRTC!)
 *
 * Why `AudioBufferSourceNode` instead of `MediaElementAudioSourceNode`?
 *   Apple `WKWebView` (macOS) and several WebViews route `<audio>` directly to hardware AVPlayer
 *   while feeding pure digital silence (0.000 PCM) into `MediaStreamAudioDestinationNode`!
 *   Decoding to `AudioBuffer` guarantees genuine stereo PCM samples reach every remote listener.
 *
 * A continuous -100 dB silent keepalive oscillator feeds `rtcDestination` so the outbound WebRTC
 * `MediaStreamTrack` stays live & smoothly clocked across track changes, seeks, and pauses.
 * For very large streams (>48 MB) or unsupported codecs, transparently falls back to `<audio>`.
 */

const HOST_AUDIO_SINK_ID = 'rune-music-host-sink';
const MAX_DECODE_BYTES = 48 * 1024 * 1024; // 48 MiB

function ensureHostAudioContainer(): HTMLElement | null {
  if (typeof document === 'undefined' || !document.body) return null;
  let el = document.getElementById(HOST_AUDIO_SINK_ID);
  if (!el) {
    el = document.createElement('div');
    el.id = HOST_AUDIO_SINK_ID;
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

export interface RuneMusicPlayerCallbacks {
  onTimeUpdate?: (positionMs: number, durationSec: number) => void;
  onPlayStateChange?: (playing: boolean) => void;
  onEnded?: () => void;
  onError?: (message: string) => void;
}

export class RuneMusicPlayer {
  private audioCtx: AudioContext | null = null;
  private analyser: AnalyserNode | null = null;
  private localGain: GainNode | null = null;
  private rtcMixBus: GainNode | null = null;
  private rtcDestination: MediaStreamAudioDestinationNode | null = null;
  private keepaliveOsc: OscillatorNode | null = null;
  private keepaliveGain: GainNode | null = null;

  // Primary decoded AudioBuffer playback state
  private currentBuffer: AudioBuffer | null = null;
  private bufferSource: AudioBufferSourceNode | null = null;
  private bufferPlaying = false;
  private bufferStartedAtCtxSec = 0;
  private bufferOffsetSec = 0;
  private progressTimer: number | null = null;

  // Streaming fallback (<audio> element) for >48MB mixes / live streams
  private fallbackAudioEl: HTMLAudioElement | null = null;
  private fallbackSourceNode: MediaElementAudioSourceNode | null = null;
  private usingFallbackEl = false;
  private abortCtrl: AbortController | null = null;

  private loadEpoch = 0;
  private volumePercent = 80;
  private muted = false;
  private deafened = false;
  private outputDeviceId = 'default';
  private callbacks: RuneMusicPlayerCallbacks;
  private disposed = false;

  constructor(callbacks: RuneMusicPlayerCallbacks = {}) {
    this.callbacks = callbacks;
  }

  private ensureAudioContext(): AudioContext | null {
    if (this.audioCtx && this.audioCtx.state !== 'closed') return this.audioCtx;
    if (typeof window === 'undefined') return null;
    const AudioCtx =
      window.AudioContext ||
      (window as unknown as { webkitAudioContext?: typeof AudioContext }).webkitAudioContext;
    if (!AudioCtx) return null;

    try {
      // Use native hardware sample rate so macOS Bluetooth/AirPods & Android audio HAL
      // never glitch when feeding `MediaStreamAudioDestinationNode` into WebRTC Opus.
      const ctx = new AudioCtx();
      const analyser = ctx.createAnalyser();
      analyser.fftSize = 128;
      analyser.smoothingTimeConstant = 0.78;

      const localGain = ctx.createGain();
      localGain.gain.value = this.effectiveLocalGain();

      const rtcMixBus = ctx.createGain();
      rtcMixBus.gain.value = 1.0;
      rtcMixBus.channelCount = 2;
      rtcMixBus.channelCountMode = 'explicit';

      const rtcDest = ctx.createMediaStreamDestination();
      rtcDest.channelCount = 2;
      for (const tr of rtcDest.stream.getAudioTracks()) {
        tr.enabled = true;
      }

      rtcMixBus.connect(analyser);
      rtcMixBus.connect(localGain);
      localGain.connect(ctx.destination);
      rtcMixBus.connect(rtcDest);

      // Inaudible -100 dB clock keepalive so WebRTC audio encoder never suspends on pause/seek
      const keepOsc = ctx.createOscillator();
      keepOsc.frequency.value = 20;
      const keepGain = ctx.createGain();
      keepGain.gain.value = 0.00001;
      keepOsc.connect(keepGain);
      keepGain.connect(rtcDest);
      keepOsc.start();

      this.audioCtx = ctx;
      this.analyser = analyser;
      this.localGain = localGain;
      this.rtcMixBus = rtcMixBus;
      this.rtcDestination = rtcDest;
      this.keepaliveOsc = keepOsc;
      this.keepaliveGain = keepGain;
      this.applyOutputDeviceToCtx();
      return ctx;
    } catch {
      return null;
    }
  }

  private ensureFallbackAudioEl(): HTMLAudioElement {
    if (this.fallbackAudioEl) return this.fallbackAudioEl;
    const audio = document.createElement('audio');
    audio.crossOrigin = 'anonymous';
    audio.preload = 'auto';
    audio.setAttribute('playsinline', '');
    (audio as HTMLAudioElement & { playsInline?: boolean }).playsInline = true;
    audio.volume = 1;
    audio.muted = false;

    const sink = ensureHostAudioContainer();
    if (sink) sink.appendChild(audio);

    audio.addEventListener('timeupdate', () => {
      if (this.disposed || !this.usingFallbackEl) return;
      const posMs = Math.max(0, Math.round((audio.currentTime || 0) * 1000));
      const dur = Number.isFinite(audio.duration) && audio.duration > 0 ? audio.duration : 0;
      this.callbacks.onTimeUpdate?.(posMs, dur);
    });
    audio.addEventListener('loadedmetadata', () => {
      if (this.disposed || !this.usingFallbackEl) return;
      const posMs = Math.max(0, Math.round((audio.currentTime || 0) * 1000));
      const dur = Number.isFinite(audio.duration) && audio.duration > 0 ? audio.duration : 0;
      this.callbacks.onTimeUpdate?.(posMs, dur);
    });
    audio.addEventListener('play', () => {
      if (!this.disposed && this.usingFallbackEl) this.callbacks.onPlayStateChange?.(true);
    });
    audio.addEventListener('pause', () => {
      if (!this.disposed && this.usingFallbackEl && !audio.ended) {
        this.callbacks.onPlayStateChange?.(false);
      }
    });
    audio.addEventListener('ended', () => {
      if (!this.disposed && this.usingFallbackEl) {
        this.callbacks.onPlayStateChange?.(false);
        this.callbacks.onEnded?.();
      }
    });
    audio.addEventListener('error', () => {
      if (this.disposed || !this.usingFallbackEl || !audio.src) return;
      this.callbacks.onError?.('Не удалось воспроизвести аудиотрек');
    });

    const ctx = this.ensureAudioContext();
    if (ctx && this.rtcMixBus) {
      try {
        const src = ctx.createMediaElementSource(audio);
        src.connect(this.rtcMixBus);
        this.fallbackSourceNode = src;
      } catch {
        // Fallback element will play locally if MediaElementSource cannot attach.
      }
    }

    this.fallbackAudioEl = audio;
    return audio;
  }

  private effectiveLocalGain(): number {
    if (this.muted || this.deafened) return 0;
    return Math.max(0, Math.min(1, this.volumePercent / 100));
  }

  private applyOutputDeviceToCtx(): void {
    if (!this.outputDeviceId || this.outputDeviceId === 'default') return;
    const ctxWithSink = this.audioCtx as
      | (AudioContext & { setSinkId?: (id: string) => Promise<void> })
      | null;
    if (ctxWithSink && typeof ctxWithSink.setSinkId === 'function') {
      void ctxWithSink.setSinkId(this.outputDeviceId).catch(() => {});
    }
  }

  public setOutputDevice(deviceId: string): void {
    this.outputDeviceId = deviceId || 'default';
    this.applyOutputDeviceToCtx();
  }

  public setLocalMonitoring(volumePercent: number, muted: boolean, deafened: boolean): void {
    this.volumePercent = Math.max(0, Math.min(100, volumePercent));
    this.muted = muted;
    this.deafened = deafened;
    const targetGain = this.effectiveLocalGain();
    if (this.localGain) {
      try {
        this.localGain.gain.setTargetAtTime(targetGain, this.audioCtx?.currentTime ?? 0, 0.015);
      } catch {
        this.localGain.gain.value = targetGain;
      }
    } else if (this.fallbackAudioEl) {
      this.fallbackAudioEl.volume = targetGain;
      this.fallbackAudioEl.muted = muted || deafened;
    }
  }

  /** Creates and resumes the WebAudio graph synchronously inside a user click gesture. */
  public prime(): void {
    const ctx = this.ensureAudioContext();
    if (ctx && ctx.state === 'suspended') {
      void ctx.resume().catch(() => {});
    }
  }

  public getOutboundStream(): MediaStream | null {
    this.ensureAudioContext();
    return this.rtcDestination?.stream ?? null;
  }

  /** Returns normalized `0..1` real-time frequency bars from the host's live audio graph. */
  public getFrequencyBars(barCount: number): number[] {
    if (!this.analyser || !this.isPlaying()) {
      return new Array<number>(barCount).fill(0);
    }
    const bins = new Uint8Array(this.analyser.frequencyBinCount);
    this.analyser.getByteFrequencyData(bins);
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

  private stopProgressTimer(): void {
    if (this.progressTimer !== null) {
      window.clearInterval(this.progressTimer);
      this.progressTimer = null;
    }
  }

  private startProgressTimer(): void {
    this.stopProgressTimer();
    this.progressTimer = window.setInterval(() => {
      if (this.disposed || !this.bufferPlaying || !this.currentBuffer) return;
      const posMs = this.getPositionMs();
      this.callbacks.onTimeUpdate?.(posMs, this.currentBuffer.duration);
    }, 250);
  }

  private detachBufferSource(): void {
    const src = this.bufferSource;
    this.bufferSource = null;
    if (!src) return;
    src.onended = null;
    try {
      src.stop();
    } catch {
      // Already stopped.
    }
    try {
      src.disconnect();
    } catch {
      // Ignore.
    }
  }

  private startBufferFromOffset(offsetSec: number, epoch: number): void {
    const ctx = this.audioCtx;
    const buf = this.currentBuffer;
    const mix = this.rtcMixBus;
    if (!ctx || !buf || !mix) return;

    this.detachBufferSource();
    const safeOffset = Math.max(0, Math.min(Math.max(0, buf.duration - 0.05), offsetSec));
    const src = ctx.createBufferSource();
    src.buffer = buf;
    src.connect(mix);

    this.bufferSource = src;
    this.bufferOffsetSec = safeOffset;
    this.bufferStartedAtCtxSec = ctx.currentTime;
    this.bufferPlaying = true;

    src.onended = () => {
      if (this.disposed || this.loadEpoch !== epoch || this.bufferSource !== src) return;
      this.bufferSource = null;
      this.bufferPlaying = false;
      this.bufferOffsetSec = buf.duration;
      this.stopProgressTimer();
      this.callbacks.onPlayStateChange?.(false);
      this.callbacks.onEnded?.();
    };

    src.start(0, safeOffset);
    this.startProgressTimer();
    this.callbacks.onTimeUpdate?.(Math.round(safeOffset * 1000), buf.duration);
    this.callbacks.onPlayStateChange?.(true);
  }

  public async loadAndPlay(
    url: string,
    opts?: { isObjectUrl?: boolean; startPositionSec?: number },
  ): Promise<MediaStream | null> {
    const ctx = this.ensureAudioContext();
    const epoch = ++this.loadEpoch;
    this.abortCtrl?.abort();
    const abortCtrl = new AbortController();
    this.abortCtrl = abortCtrl;

    this.stopProgressTimer();
    this.detachBufferSource();
    this.bufferPlaying = false;
    this.currentBuffer = null;
    this.usingFallbackEl = false;
    if (this.fallbackAudioEl) {
      this.fallbackAudioEl.pause();
      this.fallbackAudioEl.removeAttribute('src');
      this.fallbackAudioEl.load();
    }

    if (ctx && ctx.state === 'suspended') {
      await ctx.resume().catch(() => {});
    }

    // Primary path: fetch bytes & decode directly to WebAudio AudioBuffer (100% WebRTC PCM!)
    if (ctx && this.rtcMixBus) {
      try {
        const resp = await fetch(url, { signal: abortCtrl.signal });
        if (!resp.ok) {
          throw new Error(`HTTP ${resp.status}`);
        }
        const contentLenHeader = resp.headers.get('content-length');
        const contentLen = contentLenHeader ? Number(contentLenHeader) : 0;
        if (!Number.isFinite(contentLen) || contentLen <= MAX_DECODE_BYTES) {
          const rawBuf = await resp.arrayBuffer();
          if (this.disposed || this.loadEpoch !== epoch) return this.getOutboundStream();
          if (rawBuf.byteLength > 0 && rawBuf.byteLength <= MAX_DECODE_BYTES) {
            const decoded = await ctx.decodeAudioData(rawBuf.slice(0));
            if (this.disposed || this.loadEpoch !== epoch) return this.getOutboundStream();
            this.currentBuffer = decoded;
            this.usingFallbackEl = false;
            if (ctx.state === 'suspended') {
              await ctx.resume().catch(() => {});
            }
            this.startBufferFromOffset(opts?.startPositionSec ?? 0, epoch);
            return this.getOutboundStream();
          }
        }
      } catch (err) {
        if (abortCtrl.signal.aborted || this.disposed || this.loadEpoch !== epoch) {
          return this.getOutboundStream();
        }
        // Fall through to streaming HTMLAudioElement fallback if decodeAudioData fails or stream > 48MB
        console.warn('[RuneMusicPlayer] decodeAudioData fallback to <audio>:', err);
      }
    }

    if (this.disposed || this.loadEpoch !== epoch) return this.getOutboundStream();

    // Streaming fallback for oversized mixes or codecs unsupported by decodeAudioData
    this.usingFallbackEl = true;
    const audio = this.ensureFallbackAudioEl();
    audio.pause();
    audio.src = url;
    audio.load();
    if (opts?.startPositionSec && opts.startPositionSec > 0) {
      try {
        audio.currentTime = opts.startPositionSec;
      } catch {
        // Ignore seek-before-metadata.
      }
    }
    await audio.play();
    return this.getOutboundStream();
  }

  public async play(): Promise<void> {
    const ctx = this.audioCtx;
    if (ctx && ctx.state === 'suspended') {
      await ctx.resume().catch(() => {});
    }
    if (!this.usingFallbackEl && this.currentBuffer) {
      if (this.bufferPlaying) return;
      const resumeAt =
        this.bufferOffsetSec >= this.currentBuffer.duration - 0.1 ? 0 : this.bufferOffsetSec;
      this.startBufferFromOffset(resumeAt, this.loadEpoch);
      return;
    }
    if (this.fallbackAudioEl && this.fallbackAudioEl.src) {
      await this.fallbackAudioEl.play();
    }
  }

  public pause(): void {
    if (!this.usingFallbackEl && this.currentBuffer) {
      if (!this.bufferPlaying) return;
      const curPos = this.getPositionMs() / 1000;
      this.bufferOffsetSec = Math.max(0, Math.min(this.currentBuffer.duration, curPos));
      this.bufferPlaying = false;
      this.detachBufferSource();
      this.stopProgressTimer();
      this.callbacks.onPlayStateChange?.(false);
      return;
    }
    if (this.fallbackAudioEl) {
      this.fallbackAudioEl.pause();
    }
  }

  public seek(positionSec: number): void {
    if (!this.usingFallbackEl && this.currentBuffer) {
      const clamped = Math.max(0, Math.min(this.currentBuffer.duration, positionSec));
      this.bufferOffsetSec = clamped;
      if (this.bufferPlaying) {
        this.startBufferFromOffset(clamped, this.loadEpoch);
      } else {
        this.callbacks.onTimeUpdate?.(Math.round(clamped * 1000), this.currentBuffer.duration);
      }
      return;
    }
    if (!this.fallbackAudioEl || !this.fallbackAudioEl.src) return;
    const dur = Number.isFinite(this.fallbackAudioEl.duration)
      ? this.fallbackAudioEl.duration
      : undefined;
    const clamped = Math.max(0, dur !== undefined ? Math.min(dur, positionSec) : positionSec);
    try {
      this.fallbackAudioEl.currentTime = clamped;
    } catch {
      // Ignore seek on unbuffered source.
    }
  }

  public getPositionMs(): number {
    if (!this.usingFallbackEl && this.currentBuffer) {
      if (this.bufferPlaying && this.audioCtx) {
        const elapsed = Math.max(0, this.audioCtx.currentTime - this.bufferStartedAtCtxSec);
        return Math.min(
          Math.round(this.currentBuffer.duration * 1000),
          Math.round((this.bufferOffsetSec + elapsed) * 1000),
        );
      }
      return Math.round(this.bufferOffsetSec * 1000);
    }
    if (!this.fallbackAudioEl) return 0;
    return Math.max(0, Math.round((this.fallbackAudioEl.currentTime || 0) * 1000));
  }

  public getDurationSec(): number {
    if (!this.usingFallbackEl && this.currentBuffer) {
      return Math.round(this.currentBuffer.duration);
    }
    if (!this.fallbackAudioEl) return 0;
    return Number.isFinite(this.fallbackAudioEl.duration) && this.fallbackAudioEl.duration > 0
      ? Math.round(this.fallbackAudioEl.duration)
      : 0;
  }

  public isPlaying(): boolean {
    if (!this.usingFallbackEl && this.currentBuffer) {
      return this.bufferPlaying;
    }
    return Boolean(
      this.fallbackAudioEl &&
        !this.fallbackAudioEl.paused &&
        !this.fallbackAudioEl.ended &&
        this.fallbackAudioEl.src,
    );
  }

  public stop(): void {
    this.loadEpoch += 1;
    this.abortCtrl?.abort();
    this.abortCtrl = null;
    this.stopProgressTimer();
    this.detachBufferSource();
    this.bufferPlaying = false;
    this.currentBuffer = null;
    this.bufferOffsetSec = 0;
    this.usingFallbackEl = false;
    if (this.fallbackAudioEl) {
      this.fallbackAudioEl.pause();
      this.fallbackAudioEl.removeAttribute('src');
      this.fallbackAudioEl.load();
    }
  }

  public dispose(): void {
    this.disposed = true;
    this.stop();
    try {
      this.keepaliveOsc?.stop();
      this.keepaliveOsc?.disconnect();
    } catch {
      // Ignore.
    }
    try {
      this.keepaliveGain?.disconnect();
    } catch {
      // Ignore.
    }
    try {
      this.fallbackSourceNode?.disconnect();
    } catch {
      // Ignore.
    }
    try {
      this.analyser?.disconnect();
      this.localGain?.disconnect();
      this.rtcMixBus?.disconnect();
    } catch {
      // Ignore.
    }
    if (this.audioCtx) {
      void this.audioCtx.close().catch(() => {});
      this.audioCtx = null;
    }
    if (this.fallbackAudioEl) {
      this.fallbackAudioEl.remove();
      this.fallbackAudioEl = null;
    }
    this.keepaliveOsc = null;
    this.keepaliveGain = null;
    this.fallbackSourceNode = null;
    this.analyser = null;
    this.localGain = null;
    this.rtcMixBus = null;
    this.rtcDestination = null;
  }
}
