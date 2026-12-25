import React, { useEffect, useState } from 'react';
import {
  Check,
  Copy,
  Plus,
  QrCode,
  Radio,
  Shield,
  Smartphone,
  Trash2,
  User,
  X,
} from 'lucide-react';
import { LocalProfile, PresenceStatus } from '../types/rune';
import { CARVED_RUNES, CarvedRuneGlyph } from './CarvedRunes';
import { ProfileCard } from './ProfileCard';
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

const STATUSES: Array<{ key: PresenceStatus; label: string }> = [
  { key: 'online', label: 'В сети' },
  { key: 'idle', label: 'Нет на месте' },
  { key: 'dnd', label: 'Не беспокоить' },
  { key: 'offline', label: 'Невидимый' },
];

type ProfileSection = 'card' | 'rune_qr' | 'devices';

/**
 * Full-screen Discord-style Profile Page with left navigation, ESC close button,
 * ProfileCard showing real paired Device Runes, Crystal Personal Rune QR, and Device Manager.
 */
export const ProfilePage: React.FC<ProfilePageProps> = ({
  profile,
  onClose,
  onUpdateProfile,
  onPublishProfileCard,
  onAddDevice,
  onRevokeDevice,
  onNotify,
}) => {
  const [section, setSection] = useState<ProfileSection>('card');
  const [selectedSlot, setSelectedSlot] = useState<number>(0);
  const [forgedSlot, setForgedSlot] = useState<number | null>(null);
  const [copiedKey, setCopiedKey] = useState<'personal' | 'device' | null>(null);
  const [showPairQr, setShowPairQr] = useState(false);
  const [newDeviceLabel, setNewDeviceLabel] = useState('');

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
    onNotify(
      kind === 'personal'
        ? 'Личная руна скопирована'
        : 'Одноразовый код сопряжения скопирован',
    );
    window.setTimeout(() => setCopiedKey(null), 1600);
  };

  const handlePairDemoDevice = () => {
    if (profile.devices.length >= 5) {
      onNotify('Все 5 слотов устройств заняты — отзовите неиспользуемое устройство');
      return;
    }
    const usedRunes = new Set(profile.devices.map((d) => d.runeId));
    const nextRune = CARVED_RUNES.find((r) => !usedRunes.has(r.id)) ?? CARVED_RUNES[0];
    const label = newDeviceLabel.trim() || `Новое устройство #${profile.devices.length + 1}`;
    onAddDevice(label, nextRune.id);
    setNewDeviceLabel('');
    setShowPairQr(false);
    setSelectedSlot(profile.devices.length);
    setForgedSlot(profile.devices.length);
    window.setTimeout(() => setForgedSlot(null), 550);
  };

  return (
    <div className="profile-page-overlay" role="dialog" aria-modal="true" aria-label="Профиль">
      <div className="profile-page-layout">
        {/* Left Navigation Sidebar */}
        <nav className="profile-page-nav">
          <div className="nav-section-title" style={{ paddingLeft: 10, marginBottom: 8 }}>
            Мой профиль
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
            <span className="nav-row-label">Профиль</span>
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
            <span className="nav-row-label">Личная руна</span>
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
            <span className="nav-row-label">Устройства</span>
            <span className="nav-unread" style={{ color: 'var(--text-muted)' }}>
              {profile.devices.length}
            </span>
          </button>
        </nav>

        {/* Main Scrollable Content Area */}
        <div className="profile-page-content">
          <div className="profile-close-anchor">
            <button
              type="button"
              className="profile-esc-btn"
              onClick={onClose}
              aria-label="Закрыть профиль"
            >
              <X size={17} />
            </button>
            <span className="profile-esc-label">ESC</span>
          </div>

          {section === 'card' && (
            <div className="profile-section-view" key="card">
              <h1 className="profile-page-heading">Профиль</h1>
              <p className="profile-page-lead">
                Настройте отображение карточки. Слоты рун в карточке отражают реальные
                привязанные устройства этого аккаунта.
              </p>

              <div className="profile-editor-grid">
                {/* Left Column: Inline Editor + Connected Devices Summary */}
                <div className="profile-editor-col">
                  <div className="editor-field">
                    <label className="nav-section-title" style={{ paddingLeft: 2 }}>
                      Отображаемое имя
                    </label>
                    <input
                      className="field-input"
                      value={profile.displayName}
                      onChange={(e) => onUpdateProfile({ displayName: e.target.value })}
                      placeholder="Ваше имя"
                    />
                  </div>

                  <div className="editor-field">
                    <label className="nav-section-title" style={{ paddingLeft: 2 }}>
                      Подпись
                    </label>
                    <input
                      className="field-input"
                      value={profile.title}
                      onChange={(e) => onUpdateProfile({ title: e.target.value })}
                      placeholder="Например, Хранитель Кронверка"
                    />
                  </div>

                  <div className="editor-field">
                    <label className="nav-section-title" style={{ paddingLeft: 2 }}>
                      О себе
                    </label>
                    <textarea
                      className="field-textarea"
                      rows={3}
                      value={profile.bio}
                      onChange={(e) => onUpdateProfile({ bio: e.target.value })}
                      placeholder="Короткая заметка в карточке профиля"
                    />
                  </div>

                  <div className="editor-field">
                    <div className="nav-section-title" style={{ paddingLeft: 2, marginBottom: 8 }}>
                      Статус
                    </div>
                    <div style={{ display: 'flex', flexWrap: 'wrap', gap: 6 }}>
                      {STATUSES.map((s) => {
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

                  {/* Real Paired Devices Panel (linked directly to ProfileCard rune sockets) */}
                  <div className="rune-forge-panel">
                    <div className="rune-forge-head">
                      <span style={{ display: 'inline-flex', alignItems: 'center', gap: 7 }}>
                        <Smartphone size={13.5} color="var(--gold)" />
                        <span>Руны привязанных устройств ({profile.devices.length} / 5)</span>
                      </span>
                      <button
                        type="button"
                        className="lock-link-btn"
                        onClick={() => setSection('devices')}
                      >
                        <Plus size={12} />
                        <span>Добавить устройство</span>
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
                                Текущее
                              </span>
                            )}
                          </button>
                        );
                      })}
                    </div>

                    {selectedDevice && (
                      <div style={{ marginTop: 11, paddingTop: 10, borderTop: '1px solid var(--border-subtle)' }}>
                        <div className="nav-section-title" style={{ paddingLeft: 0, marginBottom: 7 }}>
                          Знак руны для «{selectedDevice.label}»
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
                                title={rune.name}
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
                      <span>Обновить карточку для друзей</span>
                    </button>
                  </div>
                </div>

                {/* Right Column: Live ProfileCard (NO useless "Предпросмотр карточки" label) */}
                <div className="profile-preview-col">
                  <ProfileCard
                    displayName={profile.displayName || 'Без имени'}
                    title={profile.title}
                    bio={profile.bio}
                    status={profile.status}
                    devices={profile.devices}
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
              <h1 className="profile-page-heading">Личная руна</h1>
              <p className="profile-page-lead">
                Ваш кристалл личной руны кодирует криптографическую ссылку для добавления в друзья
                без почты и номера телефона. Сканируется обычной камерой или встроенным сканером.
              </p>

              <div className="crystal-showcase-card">
                <div className="crystal-pedestal">
                  <RunicQrSvg
                    value={`rune://user/${profile.runeId}`}
                    size={268}
                    variant="crystal"
                    emblemRuneId={profile.devices[0]?.runeId}
                  />
                </div>

                <div className="crystal-meta-col">
                  <div className="crystal-identity-badge">{profile.displayName}</div>
                  <div className="mono-copy-strip" style={{ width: '100%' }}>
                    <span className="mono-copy-text">{`rune://user/${profile.runeId}`}</span>
                    <button
                      type="button"
                      className="btn-primary"
                      style={{ height: 30, padding: '0 13px', fontSize: 12 }}
                      onClick={() => handleCopy('personal', `rune://user/${profile.runeId}`)}
                    >
                      {copiedKey === 'personal' ? <Check size={13} /> : <Copy size={13} />}
                      <span>{copiedKey === 'personal' ? 'Скопировано' : 'Поделиться'}</span>
                    </button>
                  </div>
                  <p style={{ margin: 0, fontSize: 12.5, color: 'var(--text-muted)', lineHeight: 1.5 }}>
                    Внутри кристалла зашита ваша открытая подпись и адреса маршрутизации — после
                    сканирования прямое шифрованное соединение установится автоматически.
                  </p>
                </div>
              </div>
            </div>
          )}

          {section === 'devices' && (
            <div className="profile-section-view" key="devices">
              <h1 className="profile-page-heading">Руны устройств</h1>
              <p className="profile-page-lead">
                Каждое подключённое устройство получает собственную подписанную руну и отображается
                в слотах вашей карточки профиля. Любое устройство можно мгновенно отозвать.
              </p>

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
                        Текущее
                      </span>
                    ) : (
                      <button
                        type="button"
                        className="btn-ghost"
                        style={{ height: 30, padding: '0 11px', fontSize: 12 }}
                        onClick={() => onRevokeDevice(dev.id)}
                      >
                        <Trash2 size={12.5} />
                        <span>Разбить руну</span>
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
                    <span>
                      {showPairQr ? 'Скрыть код сопряжения' : 'Высечь руну нового устройства'}
                    </span>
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
                      Одноразовый код действует 2 минуты. На новом устройстве задаётся свой локальный пароль.
                    </p>
                    <div style={{ display: 'flex', gap: 8, width: '100%' }}>
                      <input
                        className="field-input"
                        style={{ height: 32, fontSize: 12.5 }}
                        value={newDeviceLabel}
                        onChange={(e) => setNewDeviceLabel(e.target.value)}
                        placeholder="Название устройства (например, iPad)"
                      />
                      <button
                        type="button"
                        className="btn-primary"
                        style={{ height: 32, padding: '0 12px', fontSize: 12, whiteSpace: 'nowrap' }}
                        onClick={handlePairDemoDevice}
                      >
                        <Plus size={13} />
                        <span>Привязать</span>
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
