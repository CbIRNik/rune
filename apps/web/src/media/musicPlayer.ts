/**
 * Host-side stereo Audio Share engine for Rune voice rooms.
 *
 * Plays either a local audio File (`URL.createObjectURL`) or a proxied YouTube loopback
 * stream (`/v1/audio-share/proxy/{id}?s=<token>`) through a hidden `<audio crossOrigin="anonymous">`
 * routed via Web Audio API into TWO completely independent paths:
 *
 *   1. `localGainNode -> audioCtx.destination`: host's own local monitoring with personal
 *      `musicVolume` / `musicMuted` / `deafened` (muting locally NEVER silences the room!).
 *   2. `MediaStreamAudioDestinationNode` (100% pure stereo, zero voice DSP): attached to
 *      `VoiceRtcManager.setMusicStream()` so every listener in the room receives clean
 *      E2EE Opus stereo audio with zero plugins required.
 */

const HOST_AUDIO_SINK_ID = 'rune-music-host-sink';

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
  private audioEl: HTMLAudioElement | null = null;
  private audioCtx: AudioContext | null = null;
  private sourceNode: MediaElementAudioSourceNode | null = null;
  private localGain: GainNode | null = null;
  private rtcDestination: MediaStreamAudioDestinationNode | null = null;
  private fallbackStream: MediaStream | null = null;
  private activeObjectUrl: string | null = null;
  private volumePercent = 80;
  private muted = false;
  private deafened = false;
  private outputDeviceId = 'default';
  private callbacks: RuneMusicPlayerCallbacks;
  private disposed = false;

  constructor(callbacks: RuneMusicPlayerCallbacks = {}) {
    this.callbacks = callbacks;
  }

  private ensureAudioGraph(): HTMLAudioElement {
    if (this.audioEl) return this.audioEl;
    const audio = document.createElement('audio');
    audio.crossOrigin = 'anonymous';
    audio.preload = 'auto';
    audio.setAttribute('playsinline', '');
    (audio as HTMLAudioElement & { playsInline?: boolean }).playsInline = true;
    // Keep element at full gain — local monitoring volume is controlled by `localGain`,
    // while `rtcDestination` always gets 100% full-scale stereo audio!
    audio.volume = 1;
    audio.muted = false;

    const sink = ensureHostAudioContainer();
    if (sink) sink.appendChild(audio);

    audio.addEventListener('timeupdate', () => {
      if (this.disposed) return;
      const posMs = Math.max(0, Math.round((audio.currentTime || 0) * 1000));
      const dur = Number.isFinite(audio.duration) && audio.duration > 0 ? audio.duration : 0;
      this.callbacks.onTimeUpdate?.(posMs, dur);
    });
    audio.addEventListener('loadedmetadata', () => {
      if (this.disposed) return;
      const posMs = Math.max(0, Math.round((audio.currentTime || 0) * 1000));
      const dur = Number.isFinite(audio.duration) && audio.duration > 0 ? audio.duration : 0;
      this.callbacks.onTimeUpdate?.(posMs, dur);
    });
    audio.addEventListener('play', () => {
      if (!this.disposed) this.callbacks.onPlayStateChange?.(true);
    });
    audio.addEventListener('pause', () => {
      if (!this.disposed && !audio.ended) this.callbacks.onPlayStateChange?.(false);
    });
    audio.addEventListener('ended', () => {
      if (!this.disposed) {
        this.callbacks.onPlayStateChange?.(false);
        this.callbacks.onEnded?.();
      }
    });
    audio.addEventListener('error', () => {
      if (this.disposed || !audio.src) return;
      const code = audio.error?.code;
      const msg =
        code === MediaError.MEDIA_ERR_SRC_NOT_SUPPORTED
          ? 'Формат аудио не поддерживается или ссылка устарела'
          : code === MediaError.MEDIA_ERR_NETWORK
            ? 'Ошибка сети при загрузке аудиопотока'
            : 'Не удалось воспроизвести аудиотрек';
      this.callbacks.onError?.(msg);
    });

    this.audioEl = audio;
    this.initWebAudioGraph(audio);
    return audio;
  }

  private initWebAudioGraph(audio: HTMLAudioElement): void {
    if (this.audioCtx || typeof window === 'undefined') return;
    const AudioCtx =
      window.AudioContext ||
      (window as unknown as { webkitAudioContext?: typeof AudioContext }).webkitAudioContext;
    if (!AudioCtx) return;

    try {
      const ctx = new AudioCtx({ sampleRate: 48000 });
      const source = ctx.createMediaElementSource(audio);
      const gain = ctx.createGain();
      gain.gain.value = this.effectiveLocalGain();

      const dest = ctx.createMediaStreamDestination();
      dest.channelCount = 2;

      source.connect(gain);
      gain.connect(ctx.destination);
      source.connect(dest);

      this.audioCtx = ctx;
      this.sourceNode = source;
      this.localGain = gain;
      this.rtcDestination = dest;
      this.applyOutputDeviceToCtx();
    } catch {
      // Fallback: try captureStream if AudioContext graph is restricted.
      const cap = audio as HTMLAudioElement & {
        captureStream?: () => MediaStream;
        mozCaptureStream?: () => MediaStream;
      };
      try {
        this.fallbackStream = cap.captureStream?.() ?? cap.mozCaptureStream?.() ?? null;
      } catch {
        this.fallbackStream = null;
      }
    }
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
    } else if (this.audioEl) {
      // Only touch element volume if Web Audio graph is unavailable.
      this.audioEl.volume = targetGain;
      this.audioEl.muted = muted || deafened;
    }
  }

  public getOutboundStream(): MediaStream | null {
    this.ensureAudioGraph();
    return this.rtcDestination?.stream ?? this.fallbackStream;
  }

  public async loadAndPlay(
    url: string,
    opts?: { isObjectUrl?: boolean; startPositionSec?: number },
  ): Promise<MediaStream | null> {
    const audio = this.ensureAudioGraph();
    if (this.audioCtx && this.audioCtx.state === 'suspended') {
      await this.audioCtx.resume().catch(() => {});
    }
    this.revokeActiveObjectUrl();
    if (opts?.isObjectUrl) {
      this.activeObjectUrl = url;
    }
    audio.pause();
    audio.src = url;
    audio.load();
    if (opts?.startPositionSec && opts.startPositionSec > 0) {
      try {
        audio.currentTime = opts.startPositionSec;
      } catch {
        // Ignore seek-before-metadata; metadata handler still works.
      }
    }
    await audio.play();
    return this.getOutboundStream();
  }

  public async play(): Promise<void> {
    if (!this.audioEl || !this.audioEl.src) return;
    if (this.audioCtx && this.audioCtx.state === 'suspended') {
      await this.audioCtx.resume().catch(() => {});
    }
    await this.audioEl.play();
  }

  public pause(): void {
    if (!this.audioEl) return;
    this.audioEl.pause();
  }

  public seek(positionSec: number): void {
    if (!this.audioEl || !this.audioEl.src) return;
    const dur = Number.isFinite(this.audioEl.duration) ? this.audioEl.duration : undefined;
    const clamped = Math.max(0, dur !== undefined ? Math.min(dur, positionSec) : positionSec);
    try {
      this.audioEl.currentTime = clamped;
    } catch {
      // Ignore seek on unbuffered source.
    }
  }

  public getPositionMs(): number {
    if (!this.audioEl) return 0;
    return Math.max(0, Math.round((this.audioEl.currentTime || 0) * 1000));
  }

  public getDurationSec(): number {
    if (!this.audioEl) return 0;
    return Number.isFinite(this.audioEl.duration) && this.audioEl.duration > 0
      ? Math.round(this.audioEl.duration)
      : 0;
  }

  public isPlaying(): boolean {
    return Boolean(this.audioEl && !this.audioEl.paused && !this.audioEl.ended && this.audioEl.src);
  }

  public stop(): void {
    if (this.audioEl) {
      this.audioEl.pause();
      this.audioEl.removeAttribute('src');
      this.audioEl.load();
    }
    this.revokeActiveObjectUrl();
  }

  private revokeActiveObjectUrl(): void {
    if (this.activeObjectUrl) {
      try {
        URL.revokeObjectURL(this.activeObjectUrl);
      } catch {
        // Ignore.
      }
      this.activeObjectUrl = null;
    }
  }

  public dispose(): void {
    this.disposed = true;
    this.stop();
    try {
      this.sourceNode?.disconnect();
    } catch {
      // Ignore.
    }
    try {
      this.localGain?.disconnect();
    } catch {
      // Ignore.
    }
    if (this.audioCtx) {
      void this.audioCtx.close().catch(() => {});
      this.audioCtx = null;
    }
    if (this.audioEl) {
      this.audioEl.remove();
      this.audioEl = null;
    }
    this.sourceNode = null;
    this.localGain = null;
    this.rtcDestination = null;
    this.fallbackStream = null;
  }
}
