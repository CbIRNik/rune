import React, { useEffect, useMemo, useState } from 'react';
import {
  Check,
  Copy,
  Plus,
  QrCode,
  Radio,
  Shield,
  Smartphone,
  Sparkles,
  Trash2,
  User,
  X,
} from 'lucide-react';
import { useI18n } from '../i18n';
import { generateGem } from '../runeGen';
import { LocalProfile, PresenceStatus } from '../types/rune';
import { CARVED_RUNES, CarvedRuneGlyph } from './CarvedRunes';
import { ProfileCard } from './ProfileCard';
import { RuneCrystal3D } from './RuneCrystal3D';
import { RunicQrSvg } from './RuneEmblem';

interface ProfilePageProps {
  profile: LocalProfile;
  onClose: () => void;
  onUpdateProfile: (patch: Partial<LocalProfile>) => void;
  onPublishProfileCard: () => void;
  onAddDevice: (label: string, runeId: string) => void;
  onRevokeDevice: (deviceId: string) => void;
  onNotify: (msg: string) => void;
}

type ProfileSection = 'card' | 'rune_qr' | 'devices';

export const ProfilePage: React.FC<ProfilePageProps> = ({
  profile,
  onClose,
  onUpdateProfile,
  onPublishProfileCard,
  onAddDevice,
  onRevokeDevice,
  onNotify,
}) => {
  const { locale, t, statusLabel, runeName } = useI18n();
  const [section, setSection] = useState<ProfileSection>('card');
  const [selectedSlot, setSelectedSlot] = useState<number>(0);
  const [forgedSlot, setForgedSlot] = useState<number | null>(null);
  const [copiedKey, setCopiedKey] = useState<'personal' | 'device' | null>(null);
  const [showPairQr, setShowPairQr] = useState(false);
  const [newDeviceLabel, setNewDeviceLabel] = useState('');
  const [relicView, setRelicView] = useState<'3d' | 'qr'>('3d');

  const personalGem = useMemo(() => generateGem(profile.runeId), [profile.runeId]);

  const statuses: Array<{ key: PresenceStatus; label: string }> = [
    { key: 'online', label: statusLabel.online },
    { key: 'idle', label: statusLabel.idle },
    { key: 'dnd', label: statusLabel.dnd },
    { key: 'offline', label: t('statusInvisible') },
  ];

  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === 'Escape') onClose();
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, [onClose]);

  const selectedDevice = profile.devices[selectedSlot] ?? null;

  const handleAssignDeviceRune = (runeId: string) => {
    if (!selectedDevice) return;
    const nextDevices = profile.devices.map((d, idx) =>
      idx === selectedSlot ? { ...d, runeId } : d,
    );
    onUpdateProfile({ devices: nextDevices });
    setForgedSlot(selectedSlot);
    window.setTimeout(() => setForgedSlot(null), 520);
  };

  const handleCopy = (kind: 'personal' | 'device', value: string) => {
    navigator.clipboard?.writeText(value).catch(() => {});
    setCopiedKey(kind);
    onNotify(kind === 'personal' ? t('toastProfileCopied') : t('toastPairingCopied'));
    window.setTimeout(() => setCopiedKey(null), 1600);
  };

  const handlePairDemoDevice = () => {
    if (profile.devices.length >= 5) {
      onNotify(t('toastMaxDevices'));
      return;
    }
    const usedRunes = new Set(profile.devices.map((d) => d.runeId));
    const nextRune = CARVED_RUNES.find((r) => !usedRunes.has(r.id)) ?? CARVED_RUNES[0];
    const label =
      newDeviceLabel.trim() ||
      (locale === 'en'
        ? `New Device #${profile.devices.length + 1}`
        : `Новое устройство #${profile.devices.length + 1}`);
    onAddDevice(label, nextRune.id);
    setNewDeviceLabel('');
    setShowPairQr(false);
    setSelectedSlot(profile.devices.length);
    setForgedSlot(profile.devices.length);
    window.setTimeout(() => setForgedSlot(null), 550);
  };

  return (
    <div className="profile-page-overlay" role="dialog" aria-modal="true" aria-label={t('profileAria')}>
      <div className="profile-page-layout">
        <nav className="profile-page-nav">
          <div className="nav-section-title" style={{ paddingLeft: 10, marginBottom: 8 }}>
            {t('myProfileHeading')}
          </div>

          <button
            type="button"
            className={`nav-row ${section === 'card' ? 'active' : ''}`}
            onClick={() => setSection('card')}
          >
            {section === 'card' && (
              <span className="nav-row-accent" style={{ backgroundColor: 'var(--gold)' }} />
            )}
            <span className="nav-row-icon">
              <User size={14} />
            </span>
            <span className="nav-row-label">{t('navProfile')}</span>
          </button>

          <button
            type="button"
            className={`nav-row ${section === 'rune_qr' ? 'active' : ''}`}
            onClick={() => setSection('rune_qr')}
          >
            {section === 'rune_qr' && (
              <span className="nav-row-accent" style={{ backgroundColor: 'var(--gold)' }} />
            )}
            <span className="nav-row-icon">
              <QrCode size={14} />
            </span>
            <span className="nav-row-label">{t('navPersonalRune')}</span>
          </button>

          <button
            type="button"
            className={`nav-row ${section === 'devices' ? 'active' : ''}`}
            onClick={() => setSection('devices')}
          >
            {section === 'devices' && (
              <span className="nav-row-accent" style={{ backgroundColor: 'var(--gold)' }} />
            )}
            <span className="nav-row-icon">
              <Smartphone size={14} />
            </span>
            <span className="nav-row-label">{t('navDevices')}</span>
            <span className="nav-unread" style={{ color: 'var(--text-muted)' }}>
              {profile.devices.length}
            </span>
          </button>
        </nav>

        <div className="profile-page-content">
          <div className="profile-close-anchor">
            <button
              type="button"
              className="profile-esc-btn"
              onClick={onClose}
              aria-label={t('closeProfileAria')}
            >
              <X size={17} />
            </button>
            <span className="profile-esc-label">ESC</span>
          </div>

          {section === 'card' && (
            <div className="profile-section-view" key="card">
              <h1 className="profile-page-heading">{t('navProfile')}</h1>
              <p className="profile-page-lead">{t('profileLead')}</p>

              <div className="profile-editor-grid">
                <div className="profile-editor-col">
                  <div className="editor-field">
                    <label className="nav-section-title" style={{ paddingLeft: 2 }}>
                      {t('displayNameLabel')}
                    </label>
                    <input
                      className="field-input"
                      value={profile.displayName}
                      onChange={(e) => onUpdateProfile({ displayName: e.target.value })}
                      placeholder={t('displayNamePlaceholder')}
                    />
                  </div>

                  <div className="editor-field">
                    <label className="nav-section-title" style={{ paddingLeft: 2 }}>
                      {t('signatureLabel')}
                    </label>
                    <input
                      className="field-input"
                      value={profile.title}
                      onChange={(e) => onUpdateProfile({ title: e.target.value })}
                      placeholder={t('signaturePlaceholder')}
                    />
                  </div>

                  <div className="editor-field">
                    <label className="nav-section-title" style={{ paddingLeft: 2 }}>
                      {t('aboutLabel')}
                    </label>
                    <textarea
                      className="field-textarea"
                      rows={3}
                      value={profile.bio}
                      onChange={(e) => onUpdateProfile({ bio: e.target.value })}
                      placeholder={t('aboutPlaceholder')}
                    />
                  </div>

                  <div className="editor-field">
                    <div className="nav-section-title" style={{ paddingLeft: 2, marginBottom: 8 }}>
                      {t('statusLabel')}
                    </div>
                    <div style={{ display: 'flex', flexWrap: 'wrap', gap: 6 }}>
                      {statuses.map((s) => {
                        const active = profile.status === s.key;
                        return (
                          <button
                            type="button"
                            key={s.key}
                            className={`profile-btn ${active ? 'active' : ''}`}
                            style={{ flex: '0 0 auto', padding: '6px 12px', gap: 7 }}
                            onClick={() => onUpdateProfile({ status: s.key })}
                          >
                            <span className={`inline-status-dot ${s.key}`} />
                            <span style={{ fontSize: 12.5, color: 'var(--text-strong)' }}>
                              {s.label}
                            </span>
                          </button>
                        );
                      })}
                    </div>
                  </div>

                  <div className="rune-forge-panel">
                    <div className="rune-forge-head">
                      <span style={{ display: 'inline-flex', alignItems: 'center', gap: 7 }}>
                        <Smartphone size={13.5} color="var(--gold)" />
                        <span>
                          {t('pairedDevicesHeading')} ({profile.devices.length} / 5)
                        </span>
                      </span>
                      <button
                        type="button"
                        className="lock-link-btn"
                        onClick={() => setSection('devices')}
                      >
                        <Plus size={12} />
                        <span>{t('addDeviceBtn')}</span>
                      </button>
                    </div>

                    <div style={{ display: 'flex', flexDirection: 'column', gap: 6 }}>
                      {profile.devices.map((dev, idx) => {
                        const active = idx === selectedSlot;
                        return (
                          <button
                            type="button"
                            key={dev.id}
                            className="selectable-row"
                            style={{
                              padding: '8px 10px',
                              borderColor: active ? 'var(--gold-border)' : 'var(--border)',
                              background: active ? 'var(--gold-soft)' : 'var(--bg-canvas)',
                            }}
                            onClick={() => setSelectedSlot(idx)}
                          >
                            <CarvedRuneGlyph runeId={dev.runeId} size={18} glowing={active} />
                            <div style={{ flex: 1, minWidth: 0 }}>
                              <div
                                style={{
                                  fontSize: 12.5,
                                  fontWeight: 500,
                                  color: 'var(--text-strong)',
                                  overflow: 'hidden',
                                  textOverflow: 'ellipsis',
                                  whiteSpace: 'nowrap',
                                }}
                              >
                                {dev.label}
                              </div>
                              <div style={{ fontSize: 11, color: 'var(--text-muted)' }}>
                                {dev.lastSeen}
                              </div>
                            </div>
                            {dev.activeNow && (
                              <span style={{ fontSize: 11, color: 'var(--gold-hover)' }}>
                                {t('currentDeviceTag')}
                              </span>
                            )}
                          </button>
                        );
                      })}
                    </div>

                    {selectedDevice && (
                      <div style={{ marginTop: 11, paddingTop: 10, borderTop: '1px solid var(--border-subtle)' }}>
                        <div className="nav-section-title" style={{ paddingLeft: 0, marginBottom: 7 }}>
                          {t('deviceGlyphHeading')} «{selectedDevice.label}»
                        </div>
                        <div className="rune-mini-strip">
                          {CARVED_RUNES.map((rune) => {
                            const active = selectedDevice.runeId === rune.id;
                            return (
                              <button
                                type="button"
                                key={rune.id}
                                className={`rune-mini-btn ${active ? 'active' : ''}`}
                                onClick={() => handleAssignDeviceRune(rune.id)}
                                title={runeName(rune.id)}
                              >
                                <CarvedRuneGlyph runeId={rune.id} size={17} glowing={active} />
                              </button>
                            );
                          })}
                        </div>
                      </div>
                    )}
                  </div>

                  <div style={{ display: 'flex', gap: 8 }}>
                    <button
                      type="button"
                      className="btn-primary"
                      onClick={onPublishProfileCard}
                    >
                      <Radio size={14} />
                      <span>{t('publishProfileBtn')}</span>
                    </button>
                  </div>
                </div>

                <div className="profile-preview-col">
                  <ProfileCard
                    displayName={profile.displayName || t('unnamedUser')}
                    title={profile.title}
                    bio={profile.bio}
                    status={profile.status}
                    devices={profile.devices}
                    crystalSeed={profile.runeId}
                    selectedSlotIndex={selectedSlot}
                    forgedSlotIndex={forgedSlot}
                    interactiveSlots
                    onSelectSlot={(idx) => {
                      if (idx < profile.devices.length) {
                        setSelectedSlot(idx);
                      } else {
                        setSection('devices');
                      }
                    }}
                  />
                </div>
              </div>
            </div>
          )}

          {section === 'rune_qr' && (
            <div className="profile-section-view" key="rune_qr">
              <h1 className="profile-page-heading">{t('navPersonalRune')}</h1>
              <p className="profile-page-lead">{t('personalRuneLead')}</p>

              <div className="crystal-showcase-card crystal-showcase-3d">
                <div className="crystal-pedestal crystal-3d-pedestal">
                  {relicView === '3d' ? (
                    <div className="crystal-3d-viewport">
                      <RuneCrystal3D
                        seed={profile.runeId}
                        gem={personalGem}
                        cameraDistance={9.2}
                        interactive
                        ariaLabel={`${t('crystalPersonalRelicTag')} — ${profile.displayName}`}
                      />
                    </div>
                  ) : (
                    <div className="crystal-qr-viewport">
                      <RunicQrSvg
                        value={`rune://user/${profile.runeId}`}
                        size={236}
                        variant="crystal"
                        emblemRuneId={profile.devices[0]?.runeId}
                      />
                    </div>
                  )}

                  <div className="crystal-stage-footer">
                    <div className="lang-segmented">
                      <button
                        type="button"
                        className={`lang-pill-btn ${relicView === '3d' ? 'active' : ''}`}
                        style={{ padding: '0 10px' }}
                        onClick={() => setRelicView('3d')}
                      >
                        <Sparkles size={10.5} style={{ marginRight: 4, verticalAlign: '-1px' }} />
                        {t('crystalView3d')}
                      </button>
                      <button
                        type="button"
                        className={`lang-pill-btn ${relicView === 'qr' ? 'active' : ''}`}
                        style={{ padding: '0 10px' }}
                        onClick={() => setRelicView('qr')}
                      >
                        <QrCode size={10.5} style={{ marginRight: 4, verticalAlign: '-1px' }} />
                        {t('crystalViewQr')}
                      </button>
                    </div>
                  </div>
                </div>

                <div className="crystal-meta-col">
                  <div className="crystal-identity-badge">{profile.displayName}</div>
                  <div className="crystal-subtle-meta">
                    {personalGem.cut} · {personalGem.palette.kind} · {personalGem.floatingShards.length}{' '}
                    {t('crystalRaysSuffix')}
                  </div>
                  <div className="mono-copy-strip" style={{ width: '100%' }}>
                    <span className="mono-copy-text">{`rune://user/${profile.runeId}`}</span>
                    <button
                      type="button"
                      className="btn-primary"
                      style={{ height: 30, padding: '0 13px', fontSize: 12 }}
                      onClick={() => handleCopy('personal', `rune://user/${profile.runeId}`)}
                    >
                      {copiedKey === 'personal' ? <Check size={13} /> : <Copy size={13} />}
                      <span>{copiedKey === 'personal' ? t('copied') : t('shareBtn')}</span>
                    </button>
                  </div>
                  <p style={{ margin: 0, fontSize: 12.5, color: 'var(--text-muted)', lineHeight: 1.55 }}>
                    {t('crystalDesc')}
                  </p>
                </div>
              </div>
            </div>
          )}

          {section === 'devices' && (
            <div className="profile-section-view" key="devices">
              <h1 className="profile-page-heading">{t('deviceRunesTitle')}</h1>
              <p className="profile-page-lead">{t('devicesLead')}</p>

              <div style={{ maxWidth: 560, display: 'flex', flexDirection: 'column', gap: 10 }}>
                {profile.devices.map((dev) => (
                  <div key={dev.id} className="device-row-card">
                    <div className="device-row-left">
                      <div className="device-rune-badge">
                        <CarvedRuneGlyph runeId={dev.runeId} size={20} glowing={dev.activeNow} />
                      </div>
                      <div>
                        <div style={{ fontSize: 13.5, fontWeight: 500, color: 'var(--text-strong)' }}>
                          {dev.label}
                        </div>
                        <div style={{ fontSize: 12, color: 'var(--text-muted)', marginTop: 2 }}>
                          {dev.lastSeen}
                          {dev.fingerprint ? ` · ${dev.fingerprint}` : ''}
                        </div>
                      </div>
                    </div>

                    {dev.activeNow ? (
                      <span
                        style={{
                          display: 'inline-flex',
                          alignItems: 'center',
                          gap: 5,
                          fontSize: 12,
                          color: 'var(--gold-hover)',
                        }}
                      >
                        <Shield size={12} />
                        {t('currentDeviceTag')}
                      </span>
                    ) : (
                      <button
                        type="button"
                        className="btn-ghost"
                        style={{ height: 30, padding: '0 11px', fontSize: 12 }}
                        onClick={() => onRevokeDevice(dev.id)}
                      >
                        <Trash2 size={12.5} />
                        <span>{t('revokeDeviceBtn')}</span>
                      </button>
                    )}
                  </div>
                ))}

                <div style={{ marginTop: 8 }}>
                  <button
                    type="button"
                    className="btn-primary"
                    disabled={profile.devices.length >= 5}
                    onClick={() => setShowPairQr((v) => !v)}
                  >
                    <QrCode size={14} />
                    <span>{showPairQr ? t('hidePairingCode') : t('carveNewDeviceRune')}</span>
                  </button>
                </div>

                {showPairQr && (
                  <div className="qr-frame" style={{ marginTop: 8, animation: 'viewEnter 0.2s var(--ease-out)' }}>
                    <RunicQrSvg
                      value={`rune://device/${profile.runeId}/pair`}
                      size={200}
                      variant="crystal"
                    />
                    <p style={{ margin: '12px 0', fontSize: 12.5, color: 'var(--text-muted)', textAlign: 'center' }}>
                      {t('pairingHint')}
                    </p>
                    <div style={{ display: 'flex', gap: 8, width: '100%' }}>
                      <input
                        className="field-input"
                        style={{ height: 32, fontSize: 12.5 }}
                        value={newDeviceLabel}
                        onChange={(e) => setNewDeviceLabel(e.target.value)}
                        placeholder={t('newDevicePlaceholder')}
                      />
                      <button
                        type="button"
                        className="btn-primary"
                        style={{ height: 32, padding: '0 12px', fontSize: 12, whiteSpace: 'nowrap' }}
                        onClick={handlePairDemoDevice}
                      >
                        <Plus size={13} />
                        <span>{t('pairBtn')}</span>
                      </button>
                      <button
                        type="button"
                        className="btn-ghost"
                        style={{ height: 32, padding: '0 11px', fontSize: 12 }}
                        onClick={() => handleCopy('device', `rune://device/${profile.runeId}/pair`)}
                      >
                        {copiedKey === 'device' ? <Check size={13} /> : <Copy size={13} />}
                      </button>
                    </div>
                  </div>
                )}
              </div>
            </div>
          )}
        </div>
      </div>
    </div>
  );
};
