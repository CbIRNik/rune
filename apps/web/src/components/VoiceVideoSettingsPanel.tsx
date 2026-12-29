import React, { useCallback, useEffect, useRef, useState } from 'react';
import {
  Camera,
  Headphones,
  Mic,
  Sliders,
  Volume2,
  Waves,
} from 'lucide-react';
import { useI18n } from '../i18n';
import {
  CallAudioCodec,
  CallVideoCodec,
  MediaDeviceSettings,
  NoiseSuppressionMode,
  VoiceNoteCodec,
} from '../types/rune';

interface VoiceVideoSettingsPanelProps {
  settings: MediaDeviceSettings;
  advancedMode: boolean;
  onChange: (patch: Partial<MediaDeviceSettings>) => void;
  onNotify: (msg: string) => void;
}

export const VoiceVideoSettingsPanel: React.FC<VoiceVideoSettingsPanelProps> = ({
  settings,
  advancedMode,
  onChange,
  onNotify,
}) => {
  const { locale, t } = useI18n();
  const [devices, setDevices] = useState<MediaDeviceInfo[]>([]);

  // Live microphone test state
  const [micTesting, setMicTesting] = useState(false);
  const [micMonitor, setMicMonitor] = useState(false);
  const [micLevel, setMicLevel] = useState(0);
  const micStreamRef = useRef<MediaStream | null>(null);
  const micCtxRef = useRef<AudioContext | null>(null);
  const micMonitorGainRef = useRef<GainNode | null>(null);
  const micRafRef = useRef<number | null>(null);

  // Live camera preview test state
  const [camTesting, setCamTesting] = useState(false);
  const camStreamRef = useRef<MediaStream | null>(null);
  const camVideoRef = useRef<HTMLVideoElement | null>(null);

  const [turnUrl, setTurnUrl] = useState(settings.turnServerUrl ?? '');
  const [turnUser, setTurnUser] = useState(settings.turnUsername ?? '');
  const [turnPass, setTurnPass] = useState(settings.turnCredential ?? '');

  const loadDevices = useCallback(async (requestLabels = false) => {
    if (
      typeof navigator === 'undefined' ||
      !navigator.mediaDevices ||
      typeof navigator.mediaDevices.enumerateDevices !== 'function'
    ) {
      return;
    }
    try {
      if (requestLabels && typeof navigator.mediaDevices.getUserMedia === 'function') {
        try {
          const temp = await navigator.mediaDevices.getUserMedia({ audio: true, video: false });
          for (const tr of temp.getTracks()) tr.stop();
        } catch {
          // Proceed with available labels even if permission wasn't granted yet.
        }
      }
      const list = await navigator.mediaDevices.enumerateDevices();
      setDevices(list);
    } catch {
      // Ignore transient enumeration errors.
    }
  }, []);

  useEffect(() => {
    void loadDevices(false);
    const md = typeof navigator !== 'undefined' ? navigator.mediaDevices : undefined;
    if (!md?.addEventListener) return;
    const onChangeDev = () => void loadDevices(false);
    md.addEventListener('devicechange', onChangeDev);
    return () => md.removeEventListener('devicechange', onChangeDev);
  }, [loadDevices]);

  const stopMicTest = useCallback(() => {
    if (micRafRef.current !== null) {
      window.cancelAnimationFrame(micRafRef.current);
      micRafRef.current = null;
    }
    if (micStreamRef.current) {
      for (const tr of micStreamRef.current.getTracks()) tr.stop();
      micStreamRef.current = null;
    }
    if (micCtxRef.current) {
      void micCtxRef.current.close().catch(() => {});
      micCtxRef.current = null;
    }
    micMonitorGainRef.current = null;
    setMicTesting(false);
    setMicLevel(0);
  }, []);

  const stopCamTest = useCallback(() => {
    if (camStreamRef.current) {
      for (const tr of camStreamRef.current.getTracks()) tr.stop();
      camStreamRef.current = null;
    }
    if (camVideoRef.current) {
      camVideoRef.current.srcObject = null;
    }
    setCamTesting(false);
  }, []);

  useEffect(() => {
    return () => {
      stopMicTest();
      stopCamTest();
    };
  }, [stopCamTest, stopMicTest]);

  useEffect(() => {
    if (micMonitorGainRef.current) {
      micMonitorGainRef.current.gain.value = micMonitor ? 0.85 : 0;
    }
  }, [micMonitor]);

  const startMicTest = async () => {
    if (micTesting) {
      stopMicTest();
      return;
    }
    try {
      let audioConstraints: MediaTrackConstraints = {
        echoCancellation: false,
        noiseSuppression: settings.noiseSuppression !== 'off',
        autoGainControl: settings.autoGainControl,
        sampleRate: 48000,
        ...(settings.audioInputId && settings.audioInputId !== 'default'
          ? { deviceId: { ideal: settings.audioInputId } }
          : {}),
      };
      let stream: MediaStream;
      try {
        stream = await navigator.mediaDevices.getUserMedia({
          audio: audioConstraints,
          video: false,
        });
      } catch {
        // Fallback for Linux PipeWire/ALSA/WebKitGTK devices that reject explicit sampleRate/deviceId constraints.
        stream = await navigator.mediaDevices.getUserMedia({
          audio: true,
          video: false,
        });
      }
      micStreamRef.current = stream;
      void loadDevices(false);

      const AudioCtx =
        window.AudioContext ||
        (window as unknown as { webkitAudioContext?: typeof AudioContext }).webkitAudioContext;
      if (AudioCtx) {
        const ctx = new AudioCtx();
        micCtxRef.current = ctx;
        const src = ctx.createMediaStreamSource(stream);
        let chainEnd: AudioNode = src;
        if (settings.noiseSuppression === 'enhanced') {
          const hp = ctx.createBiquadFilter();
          hp.type = 'highpass';
          hp.frequency.value = 85;
          const comp = ctx.createDynamicsCompressor();
          comp.threshold.value = -24;
          comp.ratio.value = 3;
          src.connect(hp);
          hp.connect(comp);
          chainEnd = comp;
        }
        const analyser = ctx.createAnalyser();
        analyser.fftSize = 256;
        chainEnd.connect(analyser);

        const gain = ctx.createGain();
        gain.gain.value = micMonitor ? 0.85 : 0;
        chainEnd.connect(gain);
        gain.connect(ctx.destination);
        micMonitorGainRef.current = gain;

        const data = new Uint8Array(analyser.fftSize);
        const tick = () => {
          analyser.getByteTimeDomainData(data);
          let sumSq = 0;
          for (let i = 0; i < data.length; i += 1) {
            const v = (data[i] - 128) / 128;
            sumSq += v * v;
          }
          const rms = Math.sqrt(sumSq / data.length);
          setMicLevel(Math.min(100, Math.round(rms * 320)));
          micRafRef.current = window.requestAnimationFrame(tick);
        };
        tick();
      }
      setMicTesting(true);
    } catch (err) {
      stopMicTest();
      const detail = err instanceof Error ? `${err.name}${err.message ? `: ${err.message}` : ''}` : '';
      onNotify(
        locale === 'en'
          ? `Could not access microphone — check OS permissions${detail ? ` (${detail})` : ''}`
          : `Нет доступа к микрофону — проверьте разрешения системы${detail ? ` (${detail})` : ''}`,
      );
    }
  };

  const toggleCamTest = async () => {
    if (camTesting) {
      stopCamTest();
      return;
    }
    try {
      let stream: MediaStream;
      try {
        stream = await navigator.mediaDevices.getUserMedia({
          video: {
            width: { ideal: 1280 },
            height: { ideal: 720 },
            ...(settings.videoInputId && settings.videoInputId !== 'default'
              ? { deviceId: { ideal: settings.videoInputId } }
              : {}),
          },
          audio: false,
        });
      } catch {
        // Fallback for Linux V4L2/PipeWire/WebKitGTK cameras that reject explicit resolution/deviceId constraints.
        stream = await navigator.mediaDevices.getUserMedia({
          video: true,
          audio: false,
        });
      }
      camStreamRef.current = stream;
      setCamTesting(true);
      void loadDevices(false);
      window.setTimeout(() => {
        if (camVideoRef.current && camStreamRef.current) {
          camVideoRef.current.srcObject = camStreamRef.current;
          void camVideoRef.current.play().catch(() => {});
        }
      }, 40);
    } catch (err) {
      stopCamTest();
      const detail = err instanceof Error ? `${err.name}${err.message ? `: ${err.message}` : ''}` : '';
      onNotify(
        locale === 'en'
          ? `Could not access camera — check OS permissions${detail ? ` (${detail})` : ''}`
          : `Нет доступа к камере — проверьте разрешения системы${detail ? ` (${detail})` : ''}`,
      );
    }
  };

  const audioInputs = devices.filter((d) => d.kind === 'audioinput');
  const audioOutputs = devices.filter((d) => d.kind === 'audiooutput');
  const videoInputs = devices.filter((d) => d.kind === 'videoinput');
  const supportsSinkId =
    typeof HTMLMediaElement !== 'undefined' &&
    typeof (HTMLMediaElement.prototype as HTMLMediaElement & { setSinkId?: unknown }).setSinkId ===
      'function';

  const nsOptions: Array<{ id: NoiseSuppressionMode; label: string; desc: string }> = [
    {
      id: 'off',
      label: locale === 'en' ? 'Off (Raw Studio)' : 'Выкл (чистый звук)',
      desc:
        locale === 'en'
          ? 'Zero processing — best for studio microphones & voice notes'
          : 'Без фильтрации — максимально естественный звук для хорошего микрофона',
    },
    {
      id: 'standard',
      label: locale === 'en' ? 'Standard' : 'Стандартное',
      desc:
        locale === 'en'
          ? 'Built-in acoustic noise suppression'
          : 'Встроенное подавление фонового шума',
    },
    {
      id: 'enhanced',
      label: locale === 'en' ? 'Enhanced Voice Filter' : 'Усиленное (фильтр голоса)',
      desc:
        locale === 'en'
          ? 'High-pass rumble cut (85 Hz) + dynamic voice leveling'
          : 'Отсечка гула (<85 Гц) + мягкий компрессор + шумодав',
    },
  ];

  const callAudioCodecs: Array<{ id: CallAudioCodec; label: string }> = [
    { id: 'auto', label: locale === 'en' ? 'Auto (Opus)' : 'Авто (Opus)' },
    { id: 'opus', label: 'Opus 48 kHz' },
    { id: 'g722', label: 'G.722' },
    { id: 'pcmu', label: 'PCMU' },
  ];

  const callVideoCodecs: Array<{ id: CallVideoCodec; label: string }> = [
    { id: 'auto', label: locale === 'en' ? 'Auto (H.264 → VP8)' : 'Авто (H.264 → VP8)' },
    { id: 'h264', label: 'H.264 (HW)' },
    { id: 'vp8', label: 'VP8' },
    { id: 'vp9', label: 'VP9' },
    { id: 'av1', label: 'AV1' },
  ];

  const voiceNoteCodecs: Array<{ id: VoiceNoteCodec; label: string; desc: string }> = [
    {
      id: 'auto',
      label: locale === 'en' ? 'Auto (Studio WAV / Opus)' : 'Авто (Opus / Студийный WAV)',
      desc:
        locale === 'en'
          ? 'Opus on Chromium/Android, lossless WAV on macOS WebKit (no start clipping)'
          : 'Opus на Chromium/Android, студийный WAV без сжатия на macOS (не режет начало)',
    },
    {
      id: 'wav',
      label: locale === 'en' ? 'Studio PCM (WAV)' : 'Студийный PCM (WAV)',
      desc:
        locale === 'en'
          ? 'Uncompressed crystal-clear voice, zero codec warm-up cut'
          : 'Без потерь и артефактов, идеальное начало и чистота голоса',
    },
    {
      id: 'opus',
      label: 'Opus (WebM)',
      desc:
        locale === 'en'
          ? 'Compact & crisp wideband voice (Chromium / Android / Firefox)'
          : 'Компактный широкополосный голос (Chromium / Android / Firefox)',
    },
    {
      id: 'aac',
      label: 'AAC (MP4)',
      desc:
        locale === 'en'
          ? 'Apple / universal MPEG-4 AAC container'
          : 'Универсальный контейнер Apple MP4 / AAC',
    },
  ];

  return (
    <div className="profile-section-view" key="media" style={{ maxWidth: 700 }}>
      <div>
        <h1 className="profile-page-heading">
          {locale === 'en' ? 'Voice & Video' : 'Голос и видео'}
        </h1>
        <p className="profile-page-lead" style={{ marginBottom: 20 }}>
          {locale === 'en'
            ? 'Select your microphone, headphones, camera, noise suppression, and audio/video codecs. Device lists update automatically.'
            : 'Выбор микрофона, наушников, камеры, шумоподавления и кодеков. Список устройств обновляется автоматически.'}
        </p>
      </div>

      {/* 1. Hardware devices */}
      <div className="security-block">
        <div className="security-block-head">
          <Mic size={14} color="var(--gold-hover)" />
          <span>{locale === 'en' ? 'Input & Output Devices' : 'Устройства ввода и вывода'}</span>
        </div>

        <div className="media-device-grid">
          <label className="editor-field">
            <span className="nav-section-title" style={{ paddingLeft: 2 }}>
              <Mic size={11} style={{ marginRight: 5, verticalAlign: '-1px' }} />
              {locale === 'en' ? 'Microphone' : 'Микрофон'}
            </span>
            <select
              className="field-input media-select"
              value={settings.audioInputId}
              onChange={(e) => onChange({ audioInputId: e.target.value })}
            >
              <option value="default">
                {locale === 'en' ? 'System Default' : 'Системный по умолчанию'}
              </option>
              {audioInputs.map((d, idx) => (
                <option key={d.deviceId || `in-${idx}`} value={d.deviceId}>
                  {d.label || `${locale === 'en' ? 'Microphone' : 'Микрофон'} ${idx + 1}`}
                </option>
              ))}
            </select>
          </label>

          <label className="editor-field">
            <span className="nav-section-title" style={{ paddingLeft: 2 }}>
              <Headphones size={11} style={{ marginRight: 5, verticalAlign: '-1px' }} />
              {locale === 'en' ? 'Headphones / Speakers' : 'Наушники / Динамики'}
            </span>
            <select
              className="field-input media-select"
              value={settings.audioOutputId}
              disabled={!supportsSinkId && audioOutputs.length === 0}
              onChange={(e) => onChange({ audioOutputId: e.target.value })}
            >
              <option value="default">
                {locale === 'en' ? 'System Default' : 'Системные по умолчанию'}
              </option>
              {audioOutputs.map((d, idx) => (
                <option key={d.deviceId || `out-${idx}`} value={d.deviceId}>
                  {d.label || `${locale === 'en' ? 'Output' : 'Выход'} ${idx + 1}`}
                </option>
              ))}
            </select>
            {!supportsSinkId && (
              <span style={{ fontSize: 11, color: 'var(--text-faint)' }}>
                {locale === 'en'
                  ? 'macOS WebKit follows the system audio output device'
                  : 'На macOS используется системное устройство вывода звука'}
              </span>
            )}
          </label>

          <label className="editor-field">
            <span className="nav-section-title" style={{ paddingLeft: 2 }}>
              <Camera size={11} style={{ marginRight: 5, verticalAlign: '-1px' }} />
              {locale === 'en' ? 'Camera' : 'Камера'}
            </span>
            <select
              className="field-input media-select"
              value={settings.videoInputId}
              onChange={(e) => onChange({ videoInputId: e.target.value })}
            >
              <option value="default">
                {locale === 'en' ? 'System Default' : 'Системная по умолчанию'}
              </option>
              {videoInputs.map((d, idx) => (
                <option key={d.deviceId || `cam-${idx}`} value={d.deviceId}>
                  {d.label || `${locale === 'en' ? 'Camera' : 'Камера'} ${idx + 1}`}
                </option>
              ))}
            </select>
          </label>
        </div>

        {/* Live Mic & Camera Test controls */}
        <div className="media-test-row">
          <button
            type="button"
            className={micTesting ? 'btn-primary' : 'btn-ghost'}
            style={{ height: 34, fontSize: 12.5 }}
            onClick={() => void startMicTest()}
          >
            <Mic size={13.5} />
            <span>
              {micTesting
                ? locale === 'en'
                  ? 'Stop Mic Test'
                  : 'Остановить тест'
                : locale === 'en'
                  ? 'Test Microphone'
                  : 'Проверить микрофон'}
            </span>
          </button>

          {micTesting && (
            <label className="checkbox-row" style={{ fontSize: 12.5 }}>
              <input
                type="checkbox"
                checked={micMonitor}
                onChange={(e) => setMicMonitor(e.target.checked)}
              />
              <Volume2 size={13} />
              <span>{locale === 'en' ? 'Hear myself' : 'Слышать себя'}</span>
            </label>
          )}

          <button
            type="button"
            className={camTesting ? 'btn-primary' : 'btn-ghost'}
            style={{ height: 34, fontSize: 12.5, marginLeft: 'auto' }}
            onClick={() => void toggleCamTest()}
          >
            <Camera size={13.5} />
            <span>
              {camTesting
                ? locale === 'en'
                  ? 'Stop Camera'
                  : 'Выкл. тест камеры'
                : locale === 'en'
                  ? 'Test Camera'
                  : 'Проверить камеру'}
            </span>
          </button>
        </div>

        {micTesting && (
          <div className="mic-meter-track" aria-label="Microphone level">
            <div className="mic-meter-fill" style={{ width: `${micLevel}%` }} />
          </div>
        )}

        {camTesting && (
          <div className="cam-preview-box">
            <video
              ref={camVideoRef}
              autoPlay
              playsInline
              muted
              style={{ width: '100%', height: '100%', objectFit: 'cover', transform: 'scaleX(-1)' }}
            />
          </div>
        )}
      </div>

      {/* 2. Audio processing & Noise Suppression */}
      <div className="security-block" style={{ marginTop: 14 }}>
        <div className="security-block-head">
          <Waves size={14} color="var(--gold-hover)" />
          <span>
            {locale === 'en' ? 'Noise Suppression & Processing' : 'Шумоподавление и обработка звука'}
          </span>
        </div>

        <div style={{ display: 'flex', flexDirection: 'column', gap: 8, marginBottom: 12 }}>
          {nsOptions.map((opt) => {
            const active = settings.noiseSuppression === opt.id;
            return (
              <button
                type="button"
                key={opt.id}
                className="selectable-row"
                style={{
                  padding: '9px 12px',
                  borderColor: active ? 'var(--gold-border)' : 'var(--border)',
                  background: active ? 'var(--gold-soft)' : 'var(--bg-canvas)',
                }}
                onClick={() => onChange({ noiseSuppression: opt.id })}
              >
                <div>
                  <div style={{ fontSize: 13, fontWeight: 500, color: 'var(--text-strong)' }}>
                    {opt.label}
                  </div>
                  <div style={{ fontSize: 11.5, color: 'var(--text-muted)', marginTop: 2 }}>
                    {opt.desc}
                  </div>
                </div>
              </button>
            );
          })}
        </div>

        <div className="setting-row">
          <div>
            <div style={{ fontSize: 13, color: 'var(--text-strong)' }}>
              {locale === 'en' ? 'Hardware Echo Cancellation (Speakers Only)' : 'Аппаратное эхоподавление (только для динамиков)'}
            </div>
            <div style={{ fontSize: 11.8, color: 'var(--text-muted)' }}>
              {locale === 'en'
                ? 'Off by default so macOS, Android, and Bluetooth headsets stay in crisp Hi-Fi audio without telephone "barrel" filtering. Enable only when speaking through loudspeakers.'
                : 'Выключено по умолчанию, чтобы macOS, Android и Bluetooth-наушники не включали телефонный «эффект бочки». Включайте только при разговоре через громкие динамики без наушников.'}
            </div>
          </div>
          <button
            type="button"
            className={settings.echoCancellationInCalls ? 'btn-primary' : 'btn-ghost'}
            style={{ height: 30, fontSize: 12, flexShrink: 0 }}
            onClick={() =>
              onChange({ echoCancellationInCalls: !settings.echoCancellationInCalls })
            }
          >
            {settings.echoCancellationInCalls ? t('on') : t('off')}
          </button>
        </div>

        <div className="setting-row">
          <div>
            <div style={{ fontSize: 13, color: 'var(--text-strong)' }}>
              {locale === 'en' ? 'Auto Gain Control (AGC)' : 'Автоусиление микрофона (AGC)'}
            </div>
            <div style={{ fontSize: 11.8, color: 'var(--text-muted)' }}>
              {locale === 'en'
                ? 'Turn off if the start of voice messages sounds quiet or pumping.'
                : 'Лучше держать выключенным, если начало голосовых тише или «плавает» громкость.'}
            </div>
          </div>
          <button
            type="button"
            className={settings.autoGainControl ? 'btn-primary' : 'btn-ghost'}
            style={{ height: 28, fontSize: 12, flexShrink: 0 }}
            onClick={() => onChange({ autoGainControl: !settings.autoGainControl })}
          >
            {settings.autoGainControl ? t('on') : t('off')}
          </button>
        </div>
      </div>

      {/* 3. Audio, Video & Voice Note Codecs */}
      <div className="security-block" style={{ marginTop: 14 }}>
        <div className="security-block-head">
          <Sliders size={14} color="var(--gold-hover)" />
          <span>{locale === 'en' ? 'Codecs & Quality' : 'Кодеки и качество'}</span>
        </div>

        <div className="setting-row">
          <div>
            <div style={{ fontSize: 13, color: 'var(--text-strong)' }}>
              {locale === 'en' ? 'Call Audio Codec' : 'Аудиокодек звонков'}
            </div>
            <div style={{ fontSize: 11.5, color: 'var(--text-muted)' }}>
              {locale === 'en'
                ? 'Preferred WebRTC audio codec'
                : 'Предпочитаемый аудиокодек WebRTC'}
            </div>
          </div>
          <div style={{ display: 'flex', flexWrap: 'wrap', gap: 5 }}>
            {callAudioCodecs.map((c) => (
              <button
                type="button"
                key={c.id}
                className={settings.callAudioCodec === c.id ? 'btn-primary' : 'btn-ghost'}
                style={{ height: 28, padding: '0 10px', fontSize: 11.8 }}
                onClick={() => onChange({ callAudioCodec: c.id })}
              >
                {c.label}
              </button>
            ))}
          </div>
        </div>

        <div className="setting-row">
          <div>
            <div style={{ fontSize: 13, color: 'var(--text-strong)' }}>
              {locale === 'en' ? 'Call & Stream Video Codec' : 'Видеокодек камеры и стрима'}
            </div>
            <div style={{ fontSize: 11.5, color: 'var(--text-muted)' }}>
              {locale === 'en'
                ? 'H.264 / VP8 gives best hardware compatibility between macOS and Android'
                : 'H.264 / VP8 обеспечивает лучшую совместимость между macOS, Windows и Android'}
            </div>
          </div>
          <div style={{ display: 'flex', flexWrap: 'wrap', gap: 5 }}>
            {callVideoCodecs.map((c) => (
              <button
                type="button"
                key={c.id}
                className={settings.callVideoCodec === c.id ? 'btn-primary' : 'btn-ghost'}
                style={{ height: 28, padding: '0 10px', fontSize: 11.8 }}
                onClick={() => onChange({ callVideoCodec: c.id })}
              >
                {c.label}
              </button>
            ))}
          </div>
        </div>

        <div className="nav-section-title" style={{ paddingLeft: 0, marginTop: 12, marginBottom: 8 }}>
          {locale === 'en' ? 'VOICE MESSAGE FORMAT' : 'ФОРМАТ ГОЛОСОВЫХ СООБЩЕНИЙ'}
        </div>
        <div className="updates-channel-grid" style={{ display: 'grid', gridTemplateColumns: '1fr 1fr', gap: 8, marginBottom: 12 }}>
          {voiceNoteCodecs.map((c) => {
            const active = settings.voiceNoteCodec === c.id;
            return (
              <button
                type="button"
                key={c.id}
                className="selectable-row"
                style={{
                  padding: '9px 11px',
                  borderColor: active ? 'var(--gold-border)' : 'var(--border)',
                  background: active ? 'var(--gold-soft)' : 'var(--bg-canvas)',
                }}
                onClick={() => onChange({ voiceNoteCodec: c.id })}
              >
                <div>
                  <div style={{ fontSize: 12.8, fontWeight: 500, color: 'var(--text-strong)' }}>
                    {c.label}
                  </div>
                  <div style={{ fontSize: 11.3, color: 'var(--text-muted)', marginTop: 2 }}>
                    {c.desc}
                  </div>
                </div>
              </button>
            );
          })}
        </div>

        <div className="setting-row" style={{ borderBottom: 'none', paddingBottom: 0 }}>
          <div>
            <div style={{ fontSize: 13, color: 'var(--text-strong)' }}>
              {locale === 'en' ? 'Voice Note Bitrate' : 'Битрейт голосовых (Opus/AAC)'}
            </div>
            <div style={{ fontSize: 11.5, color: 'var(--text-muted)' }}>
              {locale === 'en'
                ? '128 kbps recommended for clean voice'
                : '128 кбит/с — чистый голос без «шакалов»'}
            </div>
          </div>
          <div style={{ display: 'flex', gap: 5 }}>
            {([64, 96, 128, 192] as const).map((br) => (
              <button
                type="button"
                key={br}
                className={settings.voiceNoteBitrateKbps === br ? 'btn-primary' : 'btn-ghost'}
                style={{ height: 28, padding: '0 10px', fontSize: 11.8 }}
                onClick={() => onChange({ voiceNoteBitrateKbps: br })}
              >
                {br}k
              </button>
            ))}
          </div>
        </div>
      </div>

      {/* Optional custom TURN relay in Advanced Mode for strict NATs */}
      {advancedMode && (
        <div className="security-block" style={{ marginTop: 14 }}>
          <div className="security-block-head">
            <Sliders size={14} color="var(--gold-hover)" />
            <span>
              {locale === 'en'
                ? 'Custom TURN Relay (Optional, Strict NAT)'
                : 'Свой TURN-сервер (опционально, для жёсткого NAT)'}
            </span>
          </div>
          <p className="security-block-desc">
            {locale === 'en'
              ? 'Media stays DTLS-SRTP E2EE. Only needed if P2P UDP is blocked by a strict firewall.'
              : 'Медиа остаётся сквозным DTLS-SRTP E2EE. Нужен только если P2P UDP полностью заблокирован провайдером.'}
          </p>
          <div className="security-inline-grid">
            <input
              className="field-input"
              style={{ height: 34, fontSize: 12 }}
              value={turnUrl}
              onChange={(e) => setTurnUrl(e.target.value)}
              placeholder="turn:your-server:3478"
            />
            <input
              className="field-input"
              style={{ height: 34, fontSize: 12 }}
              value={turnUser}
              onChange={(e) => setTurnUser(e.target.value)}
              placeholder={locale === 'en' ? 'Username' : 'Логин'}
            />
            <input
              type="password"
              className="field-input"
              style={{ height: 34, fontSize: 12 }}
              value={turnPass}
              onChange={(e) => setTurnPass(e.target.value)}
              placeholder={locale === 'en' ? 'Credential' : 'Пароль'}
            />
          </div>
          <div className="setting-row" style={{ marginTop: 10 }}>
            <div>
              <div style={{ fontSize: 13, color: 'var(--text-strong)' }}>
                {locale === 'en' ? 'Hide IP in Calls (TURN Relay Only)' : 'Скрывать IP в звонках (только через TURN)'}
              </div>
              <div style={{ fontSize: 11.5, color: 'var(--text-muted)' }}>
                {locale === 'en'
                  ? 'Forces all WebRTC voice/video media through built-in rune-node TURN (or your custom TURN above) so call peers never see your real IP.'
                  : 'Пускает весь медиатрафик WebRTC через встроенный TURN подключённой ноды (или ваш TURN выше), чтобы участники звонка не видели ваш реальный IP.'}
              </div>
            </div>
            <button
              type="button"
              className={settings.forceTurnRelay ? 'btn-primary' : 'btn-ghost'}
              style={{ height: 30, fontSize: 12, flexShrink: 0 }}
              onClick={() => onChange({ forceTurnRelay: !settings.forceTurnRelay })}
            >
              {settings.forceTurnRelay ? t('on') : t('off')}
            </button>
          </div>
          <div style={{ display: 'flex', justifyContent: 'flex-end', marginTop: 8 }}>
            <button
              type="button"
              className="btn-primary"
              style={{ height: 32, fontSize: 12 }}
              onClick={() => {
                onChange({
                  turnServerUrl: turnUrl.trim() || undefined,
                  turnUsername: turnUser.trim() || undefined,
                  turnCredential: turnPass.trim() || undefined,
                });
                onNotify(locale === 'en' ? 'TURN relay saved' : 'Настройки TURN сохранены');
              }}
            >
              {t('save')}
            </button>
          </div>
        </div>
      )}
    </div>
  );
};
