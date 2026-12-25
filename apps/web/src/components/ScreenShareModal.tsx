import React, { useMemo, useState } from 'react';
import {
  AlertCircle,
  AppWindow,
  Check,
  Code2,
  Cpu,
  Globe,
  Layers,
  Monitor,
  MonitorUp,
  MousePointer2,
  Play,
  RefreshCw,
  ShieldCheck,
  Sliders,
  Sparkles,
  Square,
  Volume2,
  X,
} from 'lucide-react';
import { useI18n } from '../i18n';
import {
  CaptureSurfaceHint,
  estimateStreamBitrateKbps,
  ScreenStreamConfig,
  StreamContentHint,
  StreamFps,
  StreamQualityPreset,
  StreamResolution,
} from '../types/rune';

interface ScreenShareModalProps {
  config: ScreenStreamConfig;
  isLive: boolean;
  isStarting: boolean;
  errorMessage: string | null;
  onClose: () => void;
  onStartRealCapture: (cfg: ScreenStreamConfig) => Promise<void>;
  onStartPreviewCapture: (cfg: ScreenStreamConfig) => void;
  onApplyLiveConfig: (cfg: ScreenStreamConfig) => Promise<void>;
  onStopStream: () => void;
}

const RESOLUTIONS: StreamResolution[] = ['480p', '720p', '1080p', '1440p', 'source'];
const FPS_OPTIONS: StreamFps[] = [15, 30, 60];

export const ScreenShareModal: React.FC<ScreenShareModalProps> = ({
  config,
  isLive,
  isStarting,
  errorMessage,
  onClose,
  onStartRealCapture,
  onStartPreviewCapture,
  onApplyLiveConfig,
  onStopStream,
}) => {
  const { t, streamPresets, formatBitrate } = useI18n();
  const [draft, setDraft] = useState<ScreenStreamConfig>(config);

  const estimatedKbps = useMemo(() => estimateStreamBitrateKbps(draft), [draft]);

  const matchPreset = (
    resolution: StreamResolution,
    fps: StreamFps,
    contentHint: StreamContentHint,
  ): StreamQualityPreset | 'Custom' => {
    const found = streamPresets.find(
      (p) => p.resolution === resolution && p.fps === fps && p.contentHint === contentHint,
    );
    return found ? found.id : 'Custom';
  };

  const selectPreset = (presetId: StreamQualityPreset) => {
    const meta = streamPresets.find((p) => p.id === presetId);
    if (!meta) return;
    setDraft((prev) => ({
      ...prev,
      preset: presetId,
      resolution: meta.resolution,
      fps: meta.fps,
      contentHint: meta.contentHint,
    }));
  };

  const setResolution = (resolution: StreamResolution) => {
    setDraft((prev) => ({
      ...prev,
      resolution,
      preset: matchPreset(resolution, prev.fps, prev.contentHint),
    }));
  };

  const setFps = (fps: StreamFps) => {
    setDraft((prev) => ({
      ...prev,
      fps,
      preset: matchPreset(prev.resolution, fps, prev.contentHint),
    }));
  };

  const setContentHint = (contentHint: StreamContentHint) => {
    setDraft((prev) => ({
      ...prev,
      contentHint,
      preset: matchPreset(prev.resolution, prev.fps, contentHint),
    }));
  };

  const surfaces: { id: CaptureSurfaceHint; label: string; icon: React.ReactNode }[] = [
    { id: 'any', label: t('streamSurfaceAny'), icon: <Sliders size={13} /> },
    { id: 'monitor', label: t('streamSurfaceMonitor'), icon: <Monitor size={13} /> },
    { id: 'window', label: t('streamSurfaceWindow'), icon: <AppWindow size={13} /> },
    { id: 'browser', label: t('streamSurfaceBrowser'), icon: <Globe size={13} /> },
  ];

  return (
    <div className="modal-backdrop" onClick={onClose}>
      <div
        className="modal-card stream-modal"
        role="dialog"
        aria-modal="true"
        aria-label={t('streamModalTitle')}
        onClick={(e) => e.stopPropagation()}
      >
        <div className="modal-head" style={{ marginBottom: 14 }}>
          <div style={{ display: 'flex', alignItems: 'center', gap: 10, minWidth: 0 }}>
            <div className="stream-modal-icon">
              <MonitorUp size={16} />
            </div>
            <div style={{ minWidth: 0 }}>
              <h3 className="modal-title">{t('streamModalTitle')}</h3>
              <p className="stream-modal-sub">{t('streamModalSubtitle')}</p>
            </div>
          </div>
          <button
            type="button"
            className="icon-btn"
            onClick={onClose}
            aria-label={t('close')}
          >
            <X size={16} />
          </button>
        </div>

        <div className="stream-modal-body">
          {/* 1. Capture source preference */}
          <div>
            <div className="stream-section-head">
              <label className="field-label" style={{ marginBottom: 0 }}>
                {t('streamSourceHeading')}
              </label>
              <span className="stream-bitrate-chip">
                ~{formatBitrate(estimatedKbps)} · SFrame E2EE
              </span>
            </div>
            <div className="stream-surface-grid">
              {surfaces.map((s) => {
                const active = draft.surfaceHint === s.id;
                return (
                  <button
                    key={s.id}
                    type="button"
                    className={`stream-surface-btn ${active ? 'active' : ''}`}
                    onClick={() => setDraft((prev) => ({ ...prev, surfaceHint: s.id }))}
                  >
                    {s.icon}
                    <span>{s.label}</span>
                  </button>
                );
              })}
            </div>
          </div>

          {/* 2. Architectural quality presets */}
          <div>
            <div className="stream-section-head">
              <label className="field-label" style={{ marginBottom: 0 }}>
                {t('streamPresetsHeading')}
              </label>
              {draft.preset === 'Custom' && (
                <span className="stream-custom-tag">{t('streamCustomBadge')}</span>
              )}
            </div>
            <div className="stream-presets-grid">
              {streamPresets.map((preset) => {
                const active = draft.preset === preset.id;
                return (
                  <button
                    key={preset.id}
                    type="button"
                    className={`stream-preset-card ${active ? 'active' : ''}`}
                    onClick={() => selectPreset(preset.id)}
                  >
                    <div className="stream-preset-top">
                      <span className="stream-preset-name">
                        {preset.id === 'CrispText' && (
                          <Code2 size={12.5} color="var(--gold-hover)" style={{ flexShrink: 0 }} />
                        )}
                        {preset.label}
                      </span>
                      {active && <Check size={13} color="var(--gold-hover)" />}
                    </div>
                    <div className="stream-preset-meta">
                      <span>{preset.spec}</span>
                      <span>{preset.bitrateLabel}</span>
                    </div>
                    <div className="stream-preset-desc">{preset.desc}</div>
                  </button>
                );
              })}
            </div>
          </div>

          {/* 3. Fine-tuning: Resolution, FPS, Content optimization */}
          <div className="stream-tuning-grid">
            <div>
              <label className="field-label">{t('streamResHeading')}</label>
              <div className="stream-chip-row">
                {RESOLUTIONS.map((res) => (
                  <button
                    key={res}
                    type="button"
                    className={`stream-pill ${draft.resolution === res ? 'active' : ''}`}
                    onClick={() => setResolution(res)}
                  >
                    {res === 'source' ? t('streamResSource') : res}
                  </button>
                ))}
              </div>
            </div>

            <div>
              <label className="field-label">{t('streamFpsHeading')}</label>
              <div className="stream-chip-row">
                {FPS_OPTIONS.map((fps) => (
                  <button
                    key={fps}
                    type="button"
                    className={`stream-pill ${draft.fps === fps ? 'active' : ''}`}
                    onClick={() => setFps(fps)}
                  >
                    {fps} FPS
                  </button>
                ))}
              </div>
            </div>
          </div>

          {/* Optimization mode */}
          <div>
            <label className="field-label">{t('streamOptHeading')}</label>
            <div className="stream-opt-row">
              <button
                type="button"
                className={`stream-opt-btn ${draft.contentHint === 'motion' ? 'active' : ''}`}
                onClick={() => setContentHint('motion')}
              >
                <Sparkles size={13} />
                <span>{t('streamOptMotion')}</span>
              </button>
              <button
                type="button"
                className={`stream-opt-btn ${draft.contentHint === 'text' ? 'active' : ''}`}
                onClick={() => setContentHint('text')}
              >
                <Code2 size={13} />
                <span>{t('streamOptText')}</span>
              </button>
            </div>
          </div>

          {/* 4. Capture & QoS toggles (2×2 compact grid — all visible without scroll) */}
          <div className="stream-toggles-grid">
            <button
              type="button"
              role="switch"
              aria-checked={draft.includeSystemAudio}
              className={`stream-toggle-card ${draft.includeSystemAudio ? 'on' : ''}`}
              onClick={() =>
                setDraft((p) => ({ ...p, includeSystemAudio: !p.includeSystemAudio }))
              }
            >
              <div className="stream-toggle-card-top">
                <div className="stream-toggle-label-row">
                  <Volume2 size={13.5} color={draft.includeSystemAudio ? 'var(--gold-hover)' : 'var(--text-muted)'} />
                  <span className="stream-toggle-title">{t('streamAudioToggle')}</span>
                </div>
                <span className={`rune-toggle ${draft.includeSystemAudio ? 'on' : ''}`}>
                  <span className="rune-toggle-thumb" />
                </span>
              </div>
              <div className="stream-toggle-desc">{t('streamAudioDesc')}</div>
            </button>

            <button
              type="button"
              role="switch"
              aria-checked={draft.showCursor}
              className={`stream-toggle-card ${draft.showCursor ? 'on' : ''}`}
              onClick={() => setDraft((p) => ({ ...p, showCursor: !p.showCursor }))}
            >
              <div className="stream-toggle-card-top">
                <div className="stream-toggle-label-row">
                  <MousePointer2 size={13.5} color={draft.showCursor ? 'var(--gold-hover)' : 'var(--text-muted)'} />
                  <span className="stream-toggle-title">{t('streamCursorToggle')}</span>
                </div>
                <span className={`rune-toggle ${draft.showCursor ? 'on' : ''}`}>
                  <span className="rune-toggle-thumb" />
                </span>
              </div>
              <div className="stream-toggle-desc">{t('streamCursorDesc')}</div>
            </button>

            <button
              type="button"
              role="switch"
              aria-checked={draft.adaptiveBitrate}
              className={`stream-toggle-card ${draft.adaptiveBitrate ? 'on' : ''}`}
              onClick={() =>
                setDraft((p) => ({ ...p, adaptiveBitrate: !p.adaptiveBitrate }))
              }
            >
              <div className="stream-toggle-card-top">
                <div className="stream-toggle-label-row">
                  <Cpu size={13.5} color={draft.adaptiveBitrate ? 'var(--gold-hover)' : 'var(--text-muted)'} />
                  <span className="stream-toggle-title">{t('streamAdaptiveToggle')}</span>
                </div>
                <span className={`rune-toggle ${draft.adaptiveBitrate ? 'on' : ''}`}>
                  <span className="rune-toggle-thumb" />
                </span>
              </div>
              <div className="stream-toggle-desc">{t('streamAdaptiveDesc')}</div>
            </button>

            <button
              type="button"
              role="switch"
              aria-checked={draft.simulcast}
              className={`stream-toggle-card ${draft.simulcast ? 'on' : ''}`}
              onClick={() => setDraft((p) => ({ ...p, simulcast: !p.simulcast }))}
            >
              <div className="stream-toggle-card-top">
                <div className="stream-toggle-label-row">
                  <Layers size={13.5} color={draft.simulcast ? 'var(--gold-hover)' : 'var(--text-muted)'} />
                  <span className="stream-toggle-title">{t('streamSimulcastToggle')}</span>
                </div>
                <span className={`rune-toggle ${draft.simulcast ? 'on' : ''}`}>
                  <span className="rune-toggle-thumb" />
                </span>
              </div>
              <div className="stream-toggle-desc">{t('streamSimulcastDesc')}</div>
            </button>
          </div>

          {/* Secret window capture guard info */}
          <div className="stream-guard-banner">
            <ShieldCheck size={15} color="var(--priv-secret)" style={{ flexShrink: 0, marginTop: 1 }} />
            <div>
              <div className="stream-guard-title">{t('streamSecretGuardTitle')}</div>
              <div className="stream-guard-desc">{t('streamSecretGuardDesc')}</div>
            </div>
          </div>

          {errorMessage && (
            <div className="stream-error-banner" role="alert">
              <AlertCircle size={14} style={{ flexShrink: 0, marginTop: 1 }} />
              <span>{errorMessage}</span>
            </div>
          )}
        </div>

        <div className="stream-modal-footer">
          {isLive ? (
            <>
              <button
                type="button"
                className="btn-danger"
                onClick={() => {
                  onStopStream();
                  onClose();
                }}
              >
                <Square size={12.5} />
                <span>{t('streamStopBtn')}</span>
              </button>
              <div style={{ display: 'flex', gap: 8, marginLeft: 'auto' }}>
                <button
                  type="button"
                  className="btn-ghost"
                  disabled={isStarting}
                  onClick={() => void onStartRealCapture(draft)}
                >
                  <RefreshCw size={13} />
                  <span>{t('streamRestartSourceBtn')}</span>
                </button>
                <button
                  type="button"
                  className="btn-primary"
                  disabled={isStarting}
                  onClick={() => {
                    void onApplyLiveConfig(draft);
                    onClose();
                  }}
                >
                  <Check size={14} />
                  <span>{t('streamApplyLiveBtn')}</span>
                </button>
              </div>
            </>
          ) : (
            <>
              <button
                type="button"
                className="btn-ghost"
                disabled={isStarting}
                onClick={() => {
                  onStartPreviewCapture(draft);
                  onClose();
                }}
              >
                <Play size={13} />
                <span>{t('streamDemoBtn')}</span>
              </button>
              <div style={{ display: 'flex', gap: 8, marginLeft: 'auto' }}>
                <button type="button" className="btn-ghost" onClick={onClose}>
                  {t('cancel')}
                </button>
                <button
                  type="button"
                  className="btn-primary"
                  disabled={isStarting}
                  onClick={() => void onStartRealCapture(draft)}
                >
                  <MonitorUp size={14} />
                  <span>{t('streamStartBtn')}</span>
                </button>
              </div>
            </>
          )}
        </div>
      </div>
    </div>
  );
};
