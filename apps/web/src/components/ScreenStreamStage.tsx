import React, { useEffect, useMemo, useRef, useState } from 'react';
import {
  Check,
  ChevronDown,
  Code2,
  Maximize2,
  Minimize2,
  Minus,
  MonitorUp,
  Shield,
  SlidersHorizontal,
  Square,
  Volume2,
  VolumeX,
} from 'lucide-react';
import { useI18n } from '../i18n';
import {
  ActiveScreenStream,
  estimateStreamBitrateKbps,
  ScreenStreamConfig,
  StreamQualityPreset,
} from '../types/rune';

interface ScreenStreamStageProps {
  activeStream: ActiveScreenStream;
  config: ScreenStreamConfig;
  channelName: string;
  sframeActive?: boolean;
  onSelectPresetLive: (preset: StreamQualityPreset) => void;
  onOpenStreamSettings: () => void;
  onStopStream: () => void;
}

export const ScreenStreamStage: React.FC<ScreenStreamStageProps> = ({
  activeStream,
  config,
  channelName,
  sframeActive = false,
  onSelectPresetLive,
  onOpenStreamSettings,
  onStopStream,
}) => {
  const { t, streamPresets, formatBitrate } = useI18n();
  const videoRef = useRef<HTMLVideoElement | null>(null);
  const qualityMenuRef = useRef<HTMLDivElement | null>(null);

  const [minimized, setMinimized] = useState(false);
  const [expanded, setExpanded] = useState(false);
  const [showQualityMenu, setShowQualityMenu] = useState(false);

  useEffect(() => {
    const el = videoRef.current;
    if (!el) return;
    el.srcObject = activeStream.stream;
    void el.play().catch(() => {
      // Autoplay might wait for focus; muted self-preview usually starts immediately.
    });
    return () => {
      if (el.srcObject === activeStream.stream) {
        el.srcObject = null;
      }
    };
  }, [activeStream.stream, minimized]);

  useEffect(() => {
    if (!showQualityMenu) return;
    const onDown = (e: MouseEvent) => {
      if (qualityMenuRef.current && !qualityMenuRef.current.contains(e.target as Node)) {
        setShowQualityMenu(false);
      }
    };
    window.addEventListener('mousedown', onDown);
    return () => window.removeEventListener('mousedown', onDown);
  }, [showQualityMenu]);

  const estimatedKbps = useMemo(() => estimateStreamBitrateKbps(config), [config]);
  const currentPresetMeta = streamPresets.find((p) => p.id === config.preset);
  const qualitySummary = `${config.resolution === 'source' ? `${activeStream.actualHeight}p` : config.resolution} · ${config.fps} fps`;

  return (
    <section
      className={`stream-stage ${minimized ? 'minimized' : ''} ${expanded ? 'expanded' : ''}`}
      aria-label={t('streamStageTitle')}
    >
      <div className="stream-stage-bar">
        <div className="stream-stage-meta">
          <span
            className={`stream-live-pill ${activeStream.sourceKind === 'preview' ? 'preview' : ''}`}
          >
            <span className="stream-live-dot" />
            {activeStream.sourceKind === 'preview'
              ? t('streamPreviewBadge')
              : t('streamLiveBadge')}
          </span>

          {minimized && (
            <>
              <span className="stream-stage-source" title={activeStream.sourceLabel}>
                {activeStream.sourceLabel}
              </span>
              <span className="stream-stage-divider" aria-hidden="true" />
            </>
          )}

          <span className="stream-stage-specs">
            {activeStream.actualWidth}×{activeStream.actualHeight} · {activeStream.actualFps} fps · ~
            {formatBitrate(estimatedKbps)}
          </span>

          {config.contentHint === 'text' && (
            <span className="stream-mode-chip" title={t('streamOptText')}>
              <Code2 size={11} />
              <span>IDE</span>
            </span>
          )}

          <span
            className="stream-e2ee-chip"
            title={sframeActive ? 'SFrame + DTLS-SRTP E2EE' : 'DTLS-SRTP E2EE'}
          >
            <Shield size={11} />
            <span>{sframeActive ? 'SFrame' : 'DTLS-SRTP'}</span>
          </span>

          <span
            className="stream-audio-chip"
            title={activeStream.hasAudio ? t('streamAudioOn') : t('streamAudioOff')}
          >
            {activeStream.hasAudio ? <Volume2 size={11.5} /> : <VolumeX size={11.5} />}
          </span>
        </div>

        <div className="stream-stage-actions">
          <div style={{ position: 'relative' }} ref={qualityMenuRef}>
            <button
              type="button"
              className="stream-quality-trigger"
              onClick={() => setShowQualityMenu((v) => !v)}
              title={t('streamQualityBtn')}
            >
              <span>{currentPresetMeta ? currentPresetMeta.label : qualitySummary}</span>
              <ChevronDown size={12} />
            </button>

            {showQualityMenu && (
              <div className="stream-quality-popover" role="menu">
                <div className="topbar-popover-head">
                  <span>{t('streamQualityHeading')}</span>
                  <span style={{ fontFamily: 'var(--font-mono)', color: 'var(--gold-hover)' }}>
                    {qualitySummary}
                  </span>
                </div>
                <div style={{ display: 'flex', flexDirection: 'column', gap: 2 }}>
                  {streamPresets.map((preset) => {
                    const selected = config.preset === preset.id;
                    return (
                      <button
                        key={preset.id}
                        type="button"
                        className={`msg-type-item ${selected ? 'selected' : ''}`}
                        onClick={() => {
                          onSelectPresetLive(preset.id);
                          setShowQualityMenu(false);
                        }}
                      >
                        <div style={{ flex: 1, minWidth: 0 }}>
                          <div style={{ fontSize: 12.5, color: 'var(--text-strong)' }}>
                            {preset.label}{' '}
                            <span
                              style={{
                                fontFamily: 'var(--font-mono)',
                                fontSize: 11,
                                color: 'var(--text-muted)',
                              }}
                            >
                              ({preset.spec})
                            </span>
                          </div>
                          <div style={{ fontSize: 11, color: 'var(--text-muted)' }}>
                            {preset.bitrateLabel} · {preset.desc}
                          </div>
                        </div>
                        {selected && <Check size={12.5} color="var(--gold-hover)" />}
                      </button>
                    );
                  })}
                </div>
                <div className="popup-divider" />
                <button
                  type="button"
                  className="msg-type-item"
                  onClick={() => {
                    setShowQualityMenu(false);
                    onOpenStreamSettings();
                  }}
                >
                  <SlidersHorizontal size={13} color="var(--gold-hover)" />
                  <span className="msg-type-item-label">{t('streamSettingsBtn')}…</span>
                </button>
              </div>
            )}
          </div>

          <button
            type="button"
            className="icon-btn"
            style={{ width: 26, height: 26 }}
            onClick={onOpenStreamSettings}
            title={t('streamSettingsBtn')}
          >
            <SlidersHorizontal size={13} />
          </button>

          {!minimized && (
            <button
              type="button"
              className="icon-btn"
              style={{ width: 26, height: 26 }}
              onClick={() => setExpanded((v) => !v)}
              title={expanded ? t('streamCollapseBtn') : t('streamExpandBtn')}
            >
              {expanded ? <Minimize2 size={13} /> : <Maximize2 size={13} />}
            </button>
          )}

          <button
            type="button"
            className="icon-btn"
            style={{ width: 26, height: 26 }}
            onClick={() => setMinimized((v) => !v)}
            title={minimized ? t('streamRestoreBtn') : t('streamMinimizeBtn')}
          >
            {minimized ? <MonitorUp size={13} /> : <Minus size={13} />}
          </button>

          <button
            type="button"
            className="stream-stop-btn"
            onClick={onStopStream}
            title={t('streamStopBtn')}
          >
            <Square size={10} />
            <span>{t('streamStopShort')}</span>
          </button>
        </div>
      </div>

      {!minimized && (
        <div className="stream-video-shell">
          <video
            ref={videoRef}
            className="stream-video-el"
            autoPlay
            playsInline
            muted
          />
          <div className="stream-video-corner-left">{activeStream.sourceLabel}</div>
          <div className="stream-video-corner">
            <span>{channelName}</span>
            <span>·</span>
            <span>{t('streamMutePreview')}</span>
          </div>
        </div>
      )}
    </section>
  );
};
