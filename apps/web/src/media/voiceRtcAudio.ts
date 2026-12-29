/**
 * Audio sink container, output device (`setSinkId`), microphone acquisition, WebAudio fallback,
 * and FFT equalizer / speaking-activity analyser helpers extracted from `VoiceRtcManager`.
 */

import { MediaDeviceSettings } from '../types/rune';
import { PeerSlot } from './voiceRtcTypes';

const AUDIO_SINK_ID = 'rune-rtc-audio-sink';

export function ensureAudioSinkContainer(): HTMLElement | null {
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

export function applySinkId(audioEl: HTMLAudioElement, sinkId: string | undefined): void {
  if (!sinkId || sinkId === 'default') return;
  const elWithSink = audioEl as HTMLAudioElement & {
    setSinkId?: (id: string) => Promise<void>;
  };
  if (typeof elWithSink.setSinkId === 'function') {
    void elWithSink.setSinkId(sinkId).catch(() => {});
  }
}

export function createAudioContextSafe(): AudioContext | null {
  if (typeof window === 'undefined') return null;
  const AudioCtx =
    window.AudioContext ||
    (window as unknown as { webkitAudioContext?: typeof AudioContext }).webkitAudioContext;
  if (!AudioCtx) return null;
  try {
    return new AudioCtx();
  } catch {
    return null;
  }
}

export function teardownMusicWebAudioFallback(slot: PeerSlot): void {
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

export function teardownMusicAnalyser(slot: PeerSlot): void {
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
export function startMusicWebAudioFallback(
  slot: PeerSlot,
  stream: MediaStream,
  ctx: AudioContext | null,
  opts: { shouldHear: boolean; musicVolume: number },
): void {
  if (!ctx) return;
  if (ctx.state === 'suspended') {
    void ctx.resume().catch(() => {});
  }
  teardownMusicWebAudioFallback(slot);
  try {
    // Keep `<audio>` muted + playing so Chromium decodes remote WebRTC frames (crbug.com/933677)
    slot.musicAudioEl.muted = true;
    void slot.musicAudioEl.play().catch(() => {});

    const src = ctx.createMediaStreamSource(stream);
    const gain = ctx.createGain();
    gain.gain.value = opts.shouldHear ? Math.max(0, Math.min(1, opts.musicVolume / 100)) : 0;
    src.connect(gain);
    gain.connect(ctx.destination);
    slot.musicFallbackSource = src;
    slot.musicFallbackGain = gain;
  } catch {
    // Ignore if AudioContext cannot attach remote stream.
  }
}

export function attachRemoteMusicAnalyser(
  slot: PeerSlot,
  musicAudioTrack: MediaStreamTrack,
  ctx: AudioContext | null,
): void {
  if (slot.musicAnalyser || !ctx) return;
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

export function sampleAnalyserFrequencyBars(
  analyser: AnalyserNode,
  barCount: number,
): number[] {
  const bins = new Uint8Array(analyser.frequencyBinCount);
  analyser.getByteFrequencyData(bins);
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

export function isAnalyserSpeaking(
  analyser: AnalyserNode | null,
  scratchBuf: Uint8Array<ArrayBuffer>,
): boolean {
  if (!analyser) return false;
  analyser.getByteFrequencyData(scratchBuf);
  let sum = 0;
  for (let i = 0; i < scratchBuf.length; i += 1) sum += scratchBuf[i];
  return sum / scratchBuf.length > 14;
}

/** Acquires the user's microphone according to `MediaDeviceSettings` with graceful fallback. */
export async function acquireUserMicrophone(
  mediaSettings: MediaDeviceSettings,
): Promise<{ stream: MediaStream | null; error: string | null }> {
  if (
    typeof navigator === 'undefined' ||
    !navigator.mediaDevices ||
    typeof navigator.mediaDevices.getUserMedia !== 'function'
  ) {
    return { stream: null, error: 'MediaDevices API unavailable in this environment' };
  }

  // Avoid triggering macOS CoreAudio VPIO & Android MODE_IN_COMMUNICATION telephony DSP ("barrel" audio)
  // when hardware echoCancellation/AGC are off.
  const constraints: MediaTrackConstraints & Record<string, unknown> = {
    echoCancellation: mediaSettings.echoCancellationInCalls,
    noiseSuppression: mediaSettings.noiseSuppression !== 'off',
    autoGainControl: mediaSettings.autoGainControl,
    sampleRate: 48000,
    channelCount: 1,
    googEchoCancellation: mediaSettings.echoCancellationInCalls,
    googAutoGainControl: mediaSettings.autoGainControl,
    googNoiseSuppression: mediaSettings.noiseSuppression !== 'off',
    googHighpassFilter: mediaSettings.noiseSuppression !== 'off',
    ...(mediaSettings.audioInputId && mediaSettings.audioInputId !== 'default'
      ? { deviceId: { ideal: mediaSettings.audioInputId } }
      : {}),
  };

  try {
    const stream = await navigator.mediaDevices.getUserMedia({
      audio: constraints,
      video: false,
    });
    return { stream, error: null };
  } catch (firstErr) {
    try {
      const stream = await navigator.mediaDevices.getUserMedia({
        audio: true,
        video: false,
      });
      return { stream, error: null };
    } catch (secondErr) {
      const err =
        secondErr instanceof Error
          ? secondErr
          : firstErr instanceof Error
            ? firstErr
            : null;
      return {
        stream: null,
        error: err ? `${err.name}: ${err.message}` : 'Microphone permission denied',
      };
    }
  }
}
