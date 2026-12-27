import {
  ActiveScreenStream,
  DEFAULT_SCREEN_STREAM_CONFIG,
  estimateStreamBitrateKbps,
  ScreenStreamConfig,
  STREAM_RESOLUTION_DIMS,
  StreamResolution,
} from '../types/rune';

interface ExtendedDisplayVideoConstraints extends MediaTrackConstraints {
  displaySurface?: 'monitor' | 'window' | 'browser';
  cursor?: 'always' | 'motion' | 'never';
}

interface PreviewController {
  updateConfig: (cfg: ScreenStreamConfig) => void;
  stop: () => void;
}

const previewControllers = new WeakMap<MediaStream, PreviewController>();

export function defaultScreenStreamConfig(): ScreenStreamConfig {
  return { ...DEFAULT_SCREEN_STREAM_CONFIG };
}

function resolveTargetDims(res: StreamResolution): { width: number; height: number } | null {
  if (res === 'source') return null;
  return STREAM_RESOLUTION_DIMS[res];
}

function applyContentHint(track: MediaStreamTrack, hint: ScreenStreamConfig['contentHint']): void {
  try {
    if ('contentHint' in track) {
      track.contentHint = hint === 'text' ? 'text' : 'motion';
    }
  } catch {
    // Some browsers treat contentHint as optional.
  }
}

export class ScreenCaptureError extends Error {
  code: 'unsupported' | 'denied' | 'failed';
  constructor(code: 'unsupported' | 'denied' | 'failed', message: string) {
    super(message);
    this.code = code;
  }
}

/**
 * Starts a genuine browser/OS screen capture via `navigator.mediaDevices.getDisplayMedia`.
 */
export async function startDisplayCapture(
  config: ScreenStreamConfig,
  defaultLabel: string,
  onEndedBySystem: () => void,
): Promise<ActiveScreenStream> {
  if (
    typeof navigator === 'undefined' ||
    !navigator.mediaDevices ||
    typeof navigator.mediaDevices.getDisplayMedia !== 'function'
  ) {
    throw new ScreenCaptureError('unsupported', 'getDisplayMedia is unavailable');
  }

  const dims = resolveTargetDims(config.resolution);
  const videoConstraints: ExtendedDisplayVideoConstraints = {
    frameRate: { ideal: config.fps, max: config.fps },
    cursor: config.showCursor ? 'always' : 'never',
  };
  if (dims) {
    videoConstraints.width = { ideal: dims.width, max: dims.width };
    videoConstraints.height = { ideal: dims.height, max: dims.height };
  }
  if (config.surfaceHint !== 'any') {
    videoConstraints.displaySurface = config.surfaceHint;
  }

  let stream: MediaStream;
  try {
    if (config.includeSystemAudio) {
      // Request clean stereo system audio (disable voice DSP that destroys music/game audio),
      // falling back to plain `audio: true` and finally `audio: false` if OS forbids system audio.
      try {
        stream = await navigator.mediaDevices.getDisplayMedia({
          video: videoConstraints,
          audio: {
            echoCancellation: false,
            noiseSuppression: false,
            autoGainControl: false,
            channelCount: 2,
            sampleRate: 48000,
          } as MediaTrackConstraints,
        });
      } catch (firstAudioErr) {
        const fname = firstAudioErr instanceof Error ? firstAudioErr.name : '';
        if (fname === 'NotAllowedError' || fname === 'AbortError' || fname === 'PermissionDeniedError') {
          throw firstAudioErr;
        }
        try {
          stream = await navigator.mediaDevices.getDisplayMedia({
            video: videoConstraints,
            audio: true,
          });
        } catch (secondAudioErr) {
          const sname = secondAudioErr instanceof Error ? secondAudioErr.name : '';
          if (sname === 'NotAllowedError' || sname === 'AbortError' || sname === 'PermissionDeniedError') {
            throw secondAudioErr;
          }
          stream = await navigator.mediaDevices.getDisplayMedia({
            video: videoConstraints,
            audio: false,
          });
        }
      }
    } else {
      stream = await navigator.mediaDevices.getDisplayMedia({
        video: videoConstraints,
        audio: false,
      });
    }
  } catch (err) {
    const name = err instanceof Error ? err.name : '';
    if (name === 'NotAllowedError' || name === 'AbortError' || name === 'PermissionDeniedError') {
      throw new ScreenCaptureError('denied', 'User cancelled or denied screen capture');
    }
    throw new ScreenCaptureError('failed', err instanceof Error ? err.message : String(err));
  }

  const videoTrack = stream.getVideoTracks()[0];
  if (!videoTrack) {
    stream.getTracks().forEach((t) => t.stop());
    throw new ScreenCaptureError('failed', 'No video track returned');
  }

  applyContentHint(videoTrack, config.contentHint);
  videoTrack.addEventListener('ended', onEndedBySystem, { once: true });

  const settings = videoTrack.getSettings();
  const actualWidth = settings.width ?? dims?.width ?? 1280;
  const actualHeight = settings.height ?? dims?.height ?? 720;
  const actualFps = Math.round(settings.frameRate ?? config.fps);
  const surface =
    ((settings as MediaTrackSettings & { displaySurface?: string }).displaySurface as
      | string
      | undefined) ?? config.surfaceHint;

  return {
    stream,
    sourceKind: 'display',
    sourceLabel: videoTrack.label || defaultLabel,
    surface,
    actualWidth,
    actualHeight,
    actualFps,
    hasAudio: stream.getAudioTracks().length > 0,
    startedAtMs: Date.now(),
  };
}

/**
 * Creates a live procedural HTML5 canvas `MediaStream` so users can test stream quality
 * presets (480p/720p/1080p/1440p, 15/30/60 fps, Crisp Text vs Motion) even without sharing
 * a physical screen or in restricted browser contexts.
 */
export function startPreviewCanvasCapture(
  initialConfig: ScreenStreamConfig,
  label: string,
): ActiveScreenStream {
  let cfg = { ...initialConfig };
  const canvas = document.createElement('canvas');

  const computeCanvasSize = (c: ScreenStreamConfig) => {
    const dims = resolveTargetDims(c.resolution);
    // Cap preview backing buffer at 1280x720 for smooth 60fps canvas rendering while reporting configured logical target
    const logicalW = dims?.width ?? 1920;
    const logicalH = dims?.height ?? 1080;
    const renderScale = logicalW > 1280 ? 1280 / logicalW : 1;
    return {
      logicalW,
      logicalH,
      renderW: Math.round(logicalW * renderScale),
      renderH: Math.round(logicalH * renderScale),
    };
  };

  let size = computeCanvasSize(cfg);
  canvas.width = size.renderW;
  canvas.height = size.renderH;

  const ctx = canvas.getContext('2d');
  let frame = 0;
  let stopped = false;
  let timerId = 0;

  const drawFrame = () => {
    if (stopped || !ctx) return;
    frame += 1;
    const w = canvas.width;
    const h = canvas.height;
    const scale = w / 1280;

    // Deep obsidian background
    ctx.fillStyle = '#050608';
    ctx.fillRect(0, 0, w, h);

    // Subtle technical grid
    ctx.strokeStyle = 'rgba(255, 255, 255, 0.032)';
    ctx.lineWidth = Math.max(1, scale);
    const step = Math.round(40 * scale);
    for (let x = step; x < w; x += step) {
      ctx.beginPath();
      ctx.moveTo(x, 0);
      ctx.lineTo(x, h);
      ctx.stroke();
    }
    for (let y = step; y < h; y += step) {
      ctx.beginPath();
      ctx.moveTo(0, y);
      ctx.lineTo(w, y);
      ctx.stroke();
    }

    // Top window chrome inside simulated desktop
    const pad = Math.round(28 * scale);
    const barH = Math.round(42 * scale);
    ctx.fillStyle = '#0b0d11';
    ctx.fillRect(pad, pad, w - pad * 2, barH);
    ctx.strokeStyle = 'rgba(184, 155, 90, 0.35)';
    ctx.strokeRect(pad, pad, w - pad * 2, barH);

    // Traffic lights
    const dots = ['#b85a4e', '#c9a659', '#38a169'];
    dots.forEach((col, i) => {
      ctx.fillStyle = col;
      ctx.beginPath();
      ctx.arc(pad + Math.round((20 + i * 16) * scale), pad + barH / 2, Math.max(3, 4.5 * scale), 0, Math.PI * 2);
      ctx.fill();
    });

    ctx.fillStyle = '#c8c4bc';
    ctx.font = `600 ${Math.max(11, Math.round(14 * scale))}px ui-monospace, SFMono-Regular, Menlo, monospace`;
    ctx.fillText(
      `rune-daemon · sframe_encoder.rs — ${size.logicalW}×${size.logicalH} @ ${cfg.fps} FPS`,
      pad + Math.round(76 * scale),
      pad + Math.round(26 * scale),
    );

    const bitrate = estimateStreamBitrateKbps(cfg);
    const bitrateStr = bitrate >= 1000 ? `${(bitrate / 1000).toFixed(1)} Mbps` : `${bitrate} kbps`;
    ctx.fillStyle = '#d4b46c';
    ctx.textAlign = 'right';
    ctx.fillText(
      `SFrame E2EE · ${bitrateStr} · ${cfg.contentHint === 'text' ? 'CRISP TEXT' : 'MOTION'}`,
      w - pad - Math.round(16 * scale),
      pad + Math.round(26 * scale),
    );
    ctx.textAlign = 'left';

    // Left pane: Crisp code preview (demonstrates text clarity!)
    const bodyTop = pad + barH + Math.round(16 * scale);
    const bodyH = h - bodyTop - pad;
    const leftW = Math.round((w - pad * 2) * 0.58);
    ctx.fillStyle = '#080a0e';
    ctx.fillRect(pad, bodyTop, leftW, bodyH);
    ctx.strokeStyle = 'rgba(255, 255, 255, 0.08)';
    ctx.strokeRect(pad, bodyTop, leftW, bodyH);

    const codeLines = [
      'pub struct SFrameVideoHeader {',
      '    pub sender_id: DeviceId,',
      '    pub mls_epoch: u64,',
      '    pub layer_id: u8, // Simulcast SVC',
      '    pub is_keyframe: bool,',
      '}',
      '',
      'pub fn adapt_encoder(fb: &MediaFeedback) -> StreamTarget {',
      '    if fb.loss_pct > 5.0 {',
      '        return StreamTarget::preserve_voice_first(fb.rtt_ms);',
      '    }',
      `    StreamTarget::new(${size.logicalW}, ${size.logicalH}, ${cfg.fps}, ${bitrate})`,
      '}',
      '',
      `// live frame #${String(frame).padStart(5, '0')} · mode: ${cfg.contentHint} · adaptive: ${cfg.adaptiveBitrate}`,
    ];

    const fontSize = Math.max(10, Math.round(14.5 * scale));
    const lineStep = Math.round(24 * scale);
    ctx.font = `${fontSize}px ui-monospace, SFMono-Regular, Menlo, monospace`;
    codeLines.forEach((line, idx) => {
      const y = bodyTop + Math.round(34 * scale) + idx * lineStep;
      if (y > bodyTop + bodyH - Math.round(14 * scale)) return;
      ctx.fillStyle = 'rgba(255,255,255,0.22)';
      ctx.fillText(String(idx + 1).padStart(2, ' '), pad + Math.round(14 * scale), y);
      ctx.fillStyle = line.trim().startsWith('//')
        ? '#b89b5a'
        : line.includes('pub ') || line.includes('return ')
          ? '#e6c87a'
          : '#d6d4cf';
      ctx.fillText(line, pad + Math.round(46 * scale), y);
    });

    // Right pane: Live motion telemetry & animated bitrate wave
    const rightX = pad + leftW + Math.round(16 * scale);
    const rightW = w - rightX - pad;
    ctx.fillStyle = '#080a0e';
    ctx.fillRect(rightX, bodyTop, rightW, bodyH);
    ctx.strokeStyle = 'rgba(255, 255, 255, 0.08)';
    ctx.strokeRect(rightX, bodyTop, rightW, bodyH);

    // Animated golden wave to visually show FPS smoothness
    const waveBaseY = bodyTop + Math.round(bodyH * 0.44);
    const waveAmp = Math.round(52 * scale);
    ctx.strokeStyle = '#c8a65a';
    ctx.lineWidth = Math.max(1.5, 2.2 * scale);
    ctx.beginPath();
    const t = frame * (cfg.fps === 60 ? 0.08 : cfg.fps === 30 ? 0.14 : 0.24);
    for (let px = 0; px <= rightW - Math.round(32 * scale); px += Math.max(2, Math.round(4 * scale))) {
      const norm = px / Math.max(1, rightW - Math.round(32 * scale));
      const y =
        waveBaseY +
        Math.sin(norm * Math.PI * 3.5 + t) * waveAmp * Math.sin(norm * Math.PI) +
        Math.cos(norm * Math.PI * 7 - t * 1.3) * (waveAmp * 0.25);
      if (px === 0) ctx.moveTo(rightX + Math.round(16 * scale) + px, y);
      else ctx.lineTo(rightX + Math.round(16 * scale) + px, y);
    }
    ctx.stroke();

    // Moving playhead orb showing frame pacing
    const orbProgress = (t * 0.16) % 1;
    const orbX = rightX + Math.round(16 * scale) + orbProgress * (rightW - Math.round(32 * scale));
    const orbY =
      waveBaseY +
      Math.sin(orbProgress * Math.PI * 3.5 + t) * waveAmp * Math.sin(orbProgress * Math.PI);
    ctx.fillStyle = '#f0d38c';
    ctx.beginPath();
    ctx.arc(orbX, orbY, Math.max(3.5, 5.5 * scale), 0, Math.PI * 2);
    ctx.fill();

    // Telemetry specs at bottom of right pane
    const metaStartY = bodyTop + Math.round(bodyH * 0.68);
    const rows: [string, string][] = [
      ['PRESET', cfg.preset],
      ['TARGET', `${size.logicalW}×${size.logicalH} @ ${cfg.fps} fps`],
      ['BITRATE', bitrateStr],
      ['SIMULCAST', cfg.simulcast ? 'ON (1080p + 480p)' : 'SINGLE LAYER'],
      ['AUDIO', cfg.includeSystemAudio ? 'OPUS SYSTEM AUDIO' : 'MUTED'],
    ];
    rows.forEach(([k, v], idx) => {
      const y = metaStartY + idx * Math.round(24 * scale);
      if (y > bodyTop + bodyH - Math.round(10 * scale)) return;
      ctx.fillStyle = 'rgba(255,255,255,0.42)';
      ctx.font = `600 ${Math.max(9, Math.round(11.5 * scale))}px ui-monospace, SFMono-Regular, Menlo, monospace`;
      ctx.fillText(k, rightX + Math.round(18 * scale), y);
      ctx.fillStyle = '#ebe9e4';
      ctx.textAlign = 'right';
      ctx.fillText(v, rightX + rightW - Math.round(18 * scale), y);
      ctx.textAlign = 'left';
    });
  };

  const scheduleTimer = () => {
    if (timerId) window.clearInterval(timerId);
    const intervalMs = Math.max(16, Math.round(1000 / cfg.fps));
    timerId = window.setInterval(drawFrame, intervalMs);
  };

  drawFrame();
  const captureFn = canvas.captureStream?.bind(canvas);
  const stream = captureFn ? captureFn(cfg.fps) : new MediaStream();
  scheduleTimer();
  // Push immediate post-attach frames so <video> paints frame 1 without a blank flash.
  window.requestAnimationFrame(() => drawFrame());
  window.setTimeout(() => drawFrame(), 40);

  const stop = () => {
    stopped = true;
    if (timerId) {
      window.clearInterval(timerId);
      timerId = 0;
    }
  };

  previewControllers.set(stream, {
    updateConfig: (nextCfg) => {
      cfg = { ...nextCfg };
      size = computeCanvasSize(cfg);
      if (canvas.width !== size.renderW || canvas.height !== size.renderH) {
        canvas.width = size.renderW;
        canvas.height = size.renderH;
      }
      drawFrame();
      scheduleTimer();
    },
    stop,
  });

  return {
    stream,
    sourceKind: 'preview',
    sourceLabel: label,
    surface: 'monitor',
    actualWidth: size.logicalW,
    actualHeight: size.logicalH,
    actualFps: cfg.fps,
    hasAudio: cfg.includeSystemAudio,
    startedAtMs: Date.now(),
    stopExtra: stop,
  };
}

/**
 * Re-applies resolution, frame rate, and contentHint constraints mid-stream without
 * dropping the active screen capture.
 */
export async function applyStreamQualityConstraints(
  active: ActiveScreenStream,
  config: ScreenStreamConfig,
): Promise<ActiveScreenStream> {
  const dims = resolveTargetDims(config.resolution);

  if (active.sourceKind === 'preview') {
    const ctrl = previewControllers.get(active.stream);
    ctrl?.updateConfig(config);
    return {
      ...active,
      actualWidth: dims?.width ?? 1920,
      actualHeight: dims?.height ?? 1080,
      actualFps: config.fps,
      hasAudio: config.includeSystemAudio,
    };
  }

  const videoTrack = active.stream.getVideoTracks()[0];
  if (!videoTrack) return active;

  applyContentHint(videoTrack, config.contentHint);
  const constraints: MediaTrackConstraints = {
    frameRate: { ideal: config.fps, max: config.fps },
  };
  if (dims) {
    constraints.width = { ideal: dims.width, max: dims.width };
    constraints.height = { ideal: dims.height, max: dims.height };
  }

  try {
    await videoTrack.applyConstraints(constraints);
  } catch {
    // Some OS sources clamp aspect ratio or frameRate — keep current track alive.
  }

  const settings = videoTrack.getSettings();
  return {
    ...active,
    actualWidth: settings.width ?? dims?.width ?? active.actualWidth,
    actualHeight: settings.height ?? dims?.height ?? active.actualHeight,
    actualFps: Math.round(settings.frameRate ?? config.fps),
  };
}

export function stopActiveScreenStream(active: ActiveScreenStream | null): void {
  if (!active) return;
  try {
    active.stopExtra?.();
  } catch {
    // Ignore cleanup errors.
  }
  try {
    active.stream.getTracks().forEach((track) => track.stop());
  } catch {
    // Ignore already stopped tracks.
  }
}
