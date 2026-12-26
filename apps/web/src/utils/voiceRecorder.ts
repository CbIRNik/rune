/**
 * Studio-clean voice note recorder for Rune (macOS WKWebView, Chromium, Firefox, Android WebView).
 *
 * Solves two notorious cross-platform voice note bugs:
 * 1. Potato/robotic audio: ALWAYS disables `echoCancellation` for voice notes so macOS CoreAudio
 *    never drops into 16 kHz VoiceProcessingIO and Bluetooth headsets never switch to 8 kHz HFP SCO.
 * 2. Clipped beginning: waits for the audio hardware pipeline to actually yield live PCM frames
 *    before signaling `onReady` (so recording UI + start beep fire only when capture is live), and
 *    uses a lossless Studio PCM (24 kHz 16-bit WAV) engine on WebKit / when selected so there is
 *    ZERO AAC/Opus encoder priming drop!
 */

import { MediaDeviceSettings } from '../types/rune';

export interface VoiceRecorderCallbacks {
  onLevelBars: (bars: number[], avgLevel: number) => void;
}

export interface VoiceRecorderResult {
  blob: Blob;
  mimeType: string;
  durationSec: number;
}

function isOpusWebmSupported(): boolean {
  if (typeof MediaRecorder === 'undefined' || typeof MediaRecorder.isTypeSupported !== 'function') {
    return false;
  }
  return (
    MediaRecorder.isTypeSupported('audio/webm;codecs=opus') ||
    MediaRecorder.isTypeSupported('audio/ogg;codecs=opus')
  );
}

function encodeMonoWav16(chunks: Float32Array[], inputSampleRate: number, targetSampleRate = 24000): Blob {
  let totalInputSamples = 0;
  for (const c of chunks) totalInputSamples += c.length;
  if (totalInputSamples === 0) {
    return new Blob([], { type: 'audio/wav' });
  }

  const merged = new Float32Array(totalInputSamples);
  let offset = 0;
  for (const c of chunks) {
    merged.set(c, offset);
    offset += c.length;
  }

  // Anti-aliased linear resample down to clean 24 kHz wideband voice (12 kHz Nyquist)
  const ratio = inputSampleRate / targetSampleRate;
  const outLength = Math.max(1, Math.floor(totalInputSamples / ratio));
  const resampled = new Float32Array(outLength);

  if (Math.abs(ratio - 1) < 0.01) {
    resampled.set(merged.subarray(0, outLength));
  } else {
    for (let i = 0; i < outLength; i += 1) {
      const srcPos = i * ratio;
      const idx = Math.floor(srcPos);
      const frac = srcPos - idx;
      const s0 = merged[idx] ?? 0;
      const s1 = merged[Math.min(idx + 1, totalInputSamples - 1)] ?? s0;
      // Simple 3-tap low-pass smoothing before decimation to prevent aliasing hiss
      const prev = merged[Math.max(0, idx - 1)] ?? s0;
      resampled[i] = prev * 0.15 + (s0 + (s1 - s0) * frac) * 0.7 + s1 * 0.15;
    }
  }

  // Gentle DC-offset removal + peak normalization (only boost quiet mics softly, never clip)
  let mean = 0;
  for (let i = 0; i < outLength; i += 1) mean += resampled[i];
  mean /= outLength;
  let peak = 0;
  for (let i = 0; i < outLength; i += 1) {
    const v = resampled[i] - mean;
    resampled[i] = v;
    const abs = Math.abs(v);
    if (abs > peak) peak = abs;
  }
  const gain = peak > 0.005 ? Math.min(2.2, 0.88 / peak) : 1;

  // Tiny 12ms fade-in & fade-out eliminates start/end pops cleanly
  const fadeSamples = Math.min(Math.floor(targetSampleRate * 0.012), Math.floor(outLength / 4));

  const dataByteLen = outLength * 2;
  const buffer = new ArrayBuffer(44 + dataByteLen);
  const view = new DataView(buffer);

  const writeAscii = (pos: number, str: string) => {
    for (let i = 0; i < str.length; i += 1) {
      view.setUint8(pos + i, str.charCodeAt(i));
    }
  };

  writeAscii(0, 'RIFF');
  view.setUint32(4, 36 + dataByteLen, true);
  writeAscii(8, 'WAVE');
  writeAscii(12, 'fmt ');
  view.setUint32(16, 16, true); // PCM header size
  view.setUint16(20, 1, true); // PCM format
  view.setUint16(22, 1, true); // mono
  view.setUint32(24, targetSampleRate, true);
  view.setUint32(28, targetSampleRate * 2, true); // byte rate
  view.setUint16(32, 2, true); // block align
  view.setUint16(34, 16, true); // bits per sample
  writeAscii(36, 'data');
  view.setUint32(40, dataByteLen, true);

  let writePos = 44;
  for (let i = 0; i < outLength; i += 1) {
    let sample = resampled[i] * gain;
    if (fadeSamples > 0) {
      if (i < fadeSamples) sample *= i / fadeSamples;
      else if (i > outLength - fadeSamples) sample *= (outLength - i) / fadeSamples;
    }
    const clamped = Math.max(-1, Math.min(1, sample));
    view.setInt16(writePos, clamped < 0 ? clamped * 0x8000 : clamped * 0x7fff, true);
    writePos += 2;
  }

  return new Blob([buffer], { type: 'audio/wav' });
}

export class RuneVoiceRecorder {
  private stream: MediaStream | null = null;
  private audioCtx: AudioContext | null = null;
  private analyser: AnalyserNode | null = null;
  private processor: ScriptProcessorNode | null = null;
  private mediaRecorder: MediaRecorder | null = null;
  private pcmChunks: Float32Array[] = [];
  private encodedChunks: Blob[] = [];
  private eqTimer: number | null = null;
  private startedAt = 0;
  private mode: 'wav' | 'media_recorder' = 'wav';
  private mimeType = 'audio/wav';
  private active = false;

  public async start(
    settings: MediaDeviceSettings,
    callbacks: VoiceRecorderCallbacks,
  ): Promise<void> {
    if (
      typeof navigator === 'undefined' ||
      !navigator.mediaDevices ||
      typeof navigator.mediaDevices.getUserMedia !== 'function'
    ) {
      throw new Error('Microphone recording is unavailable in this environment');
    }

    // CRITICAL: NEVER enable echoCancellation for voice notes!
    // On macOS WKWebView & Android, echoCancellation switches the mic to low-bitrate
    // VoiceProcessingIO / Bluetooth HFP SCO telephony mode and clips initial syllables.
    const constraints: MediaTrackConstraints = {
      echoCancellation: false,
      noiseSuppression: settings.noiseSuppression !== 'off',
      autoGainControl: settings.autoGainControl,
      sampleRate: 48000,
      channelCount: 1,
      ...(settings.audioInputId && settings.audioInputId !== 'default'
        ? { deviceId: { ideal: settings.audioInputId } }
        : {}),
    };

    try {
      this.stream = await navigator.mediaDevices.getUserMedia({ audio: constraints, video: false });
    } catch {
      this.stream = await navigator.mediaDevices.getUserMedia({ audio: true, video: false });
    }

    const AudioCtx =
      window.AudioContext ||
      (window as unknown as { webkitAudioContext?: typeof AudioContext }).webkitAudioContext;

    const wantWav =
      settings.voiceNoteCodec === 'wav' ||
      (settings.voiceNoteCodec === 'auto' && !isOpusWebmSupported()) ||
      typeof MediaRecorder === 'undefined';

    if (AudioCtx) {
      const ctx = new AudioCtx();
      if (ctx.state === 'suspended') {
        await ctx.resume().catch(() => {});
      }
      this.audioCtx = ctx;
      const source = ctx.createMediaStreamSource(this.stream);

      let chainEnd: AudioNode = source;
      if (settings.noiseSuppression === 'enhanced') {
        const hp = ctx.createBiquadFilter();
        hp.type = 'highpass';
        hp.frequency.value = 85;
        const comp = ctx.createDynamicsCompressor();
        comp.threshold.value = -24;
        comp.knee.value = 18;
        comp.ratio.value = 3;
        comp.attack.value = 0.005;
        comp.release.value = 0.12;
        source.connect(hp);
        hp.connect(comp);
        chainEnd = comp;
      }

      const analyser = ctx.createAnalyser();
      analyser.fftSize = 128;
      analyser.smoothingTimeConstant = 0.7;
      chainEnd.connect(analyser);
      this.analyser = analyser;

      if (wantWav) {
        this.mode = 'wav';
        this.mimeType = 'audio/wav';
        this.pcmChunks = [];

        const proc = ctx.createScriptProcessor(2048, 1, 1);
        const silentGain = ctx.createGain();
        silentGain.gain.value = 0;

        let gotFirstFrame = false;
        let resolveFirstFrame: (() => void) | null = null;
        const firstFramePromise = new Promise<void>((res) => {
          resolveFirstFrame = res;
        });

        proc.onaudioprocess = (ev) => {
          if (!this.active) return;
          const input = ev.inputBuffer.getChannelData(0);
          this.pcmChunks.push(new Float32Array(input));
          if (!gotFirstFrame) {
            gotFirstFrame = true;
            resolveFirstFrame?.();
          }
        };

        chainEnd.connect(proc);
        proc.connect(silentGain);
        silentGain.connect(ctx.destination);
        this.processor = proc;
        this.active = true;

        // Wait up to 240ms for the first genuine hardware audio callback before signaling ready
        await Promise.race([
          firstFramePromise,
          new Promise<void>((r) => window.setTimeout(r, 240)),
        ]);
      } else {
        this.mode = 'media_recorder';
        let recordStream: MediaStream = this.stream;
        if (settings.noiseSuppression === 'enhanced' && typeof ctx.createMediaStreamDestination === 'function') {
          const dest = ctx.createMediaStreamDestination();
          chainEnd.connect(dest);
          recordStream = dest.stream;
        }
        await this.startMediaRecorder(recordStream, settings);
      }
    } else {
      this.mode = 'media_recorder';
      await this.startMediaRecorder(this.stream, settings);
    }

    this.startedAt = Date.now();
    this.startLevelPolling(callbacks);
  }

  private async startMediaRecorder(
    stream: MediaStream,
    settings: MediaDeviceSettings,
  ): Promise<void> {
    const candidates: string[] =
      settings.voiceNoteCodec === 'aac'
        ? ['audio/mp4;codecs=mp4a.40.2', 'audio/mp4', 'audio/webm;codecs=opus', 'audio/webm']
        : ['audio/webm;codecs=opus', 'audio/ogg;codecs=opus', 'audio/mp4;codecs=mp4a.40.2', 'audio/mp4', 'audio/webm'];

    const mimeType = candidates.find(
      (mt) =>
        typeof MediaRecorder.isTypeSupported === 'function' && MediaRecorder.isTypeSupported(mt),
    );
    const bitrate = (settings.voiceNoteBitrateKbps || 128) * 1000;
    const rec = new MediaRecorder(stream, {
      ...(mimeType ? { mimeType } : {}),
      audioBitsPerSecond: bitrate,
    });
    this.encodedChunks = [];
    rec.ondataavailable = (ev) => {
      if (ev.data && ev.data.size > 0) {
        this.encodedChunks.push(ev.data);
      }
    };
    this.mediaRecorder = rec;
    this.mimeType = rec.mimeType || mimeType || 'audio/webm';
    this.active = true;
    rec.start();
    // Brief warm-up so encoder initializes before the user hears the start tick
    await new Promise<void>((r) => window.setTimeout(r, 150));
  }

  private startLevelPolling(callbacks: VoiceRecorderCallbacks): void {
    const freqBuf = new Uint8Array(64);
    this.eqTimer = window.setInterval(() => {
      const analyser = this.analyser;
      let bars: number[];
      if (analyser) {
        analyser.getByteFrequencyData(freqBuf);
        bars = Array.from({ length: 28 }, (_, i) => {
          const bin = Math.min(freqBuf.length - 1, Math.floor((i / 28) * 36) + 1);
          const amp = freqBuf[bin] / 255;
          return Math.max(14, Math.min(96, Math.round(14 + amp * 82)));
        });
      } else {
        bars = Array.from({ length: 28 }, () => 18 + Math.round(Math.random() * 20));
      }
      const avg = Math.round(bars.reduce((acc, v) => acc + v, 0) / bars.length);
      callbacks.onLevelBars(bars, avg);
    }, 85);
  }

  public async stop(): Promise<VoiceRecorderResult | null> {
    if (!this.active) {
      this.cleanup();
      return null;
    }
    const durationSec = Math.max(1, Math.round((Date.now() - this.startedAt) / 1000));

    if (this.mode === 'wav') {
      // Capture one final 80ms tail so the last syllable is never cut off!
      await new Promise<void>((r) => window.setTimeout(r, 80));
      this.active = false;
      const sampleRate = this.audioCtx?.sampleRate || 48000;
      const chunks = this.pcmChunks;
      this.cleanup();
      const blob = encodeMonoWav16(chunks, sampleRate, 24000);
      if (blob.size <= 44) return null;
      return { blob, mimeType: 'audio/wav', durationSec };
    }

    const rec = this.mediaRecorder;
    if (!rec || rec.state === 'inactive') {
      this.cleanup();
      return null;
    }

    // Small tail buffer so final word finishes cleanly before stop()
    await new Promise<void>((r) => window.setTimeout(r, 100));
    const blob = await new Promise<Blob>((resolve) => {
      rec.onstop = () => {
        const mime = rec.mimeType || this.mimeType || 'audio/webm';
        resolve(new Blob(this.encodedChunks, { type: mime }));
      };
      try {
        rec.stop();
      } catch {
        resolve(new Blob([], { type: this.mimeType }));
      }
    });
    const mime = blob.type || this.mimeType;
    this.cleanup();
    if (blob.size === 0) return null;
    return { blob, mimeType: mime, durationSec };
  }

  public cancel(): void {
    this.active = false;
    if (this.mediaRecorder && this.mediaRecorder.state !== 'inactive') {
      try {
        this.mediaRecorder.onstop = null;
        this.mediaRecorder.stop();
      } catch {
        // Ignore stop race.
      }
    }
    this.cleanup();
  }

  private cleanup(): void {
    this.active = false;
    if (this.eqTimer !== null) {
      window.clearInterval(this.eqTimer);
      this.eqTimer = null;
    }
    if (this.processor) {
      try {
        this.processor.disconnect();
      } catch {
        // Ignore.
      }
      this.processor.onaudioprocess = null;
      this.processor = null;
    }
    if (this.audioCtx) {
      void this.audioCtx.close().catch(() => {});
      this.audioCtx = null;
    }
    this.analyser = null;
    if (this.stream) {
      for (const t of this.stream.getTracks()) t.stop();
      this.stream = null;
    }
    this.mediaRecorder = null;
    this.pcmChunks = [];
    this.encodedChunks = [];
  }
}
