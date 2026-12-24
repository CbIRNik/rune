import React, { useEffect, useState } from 'react';
import {
  Check,
  Copy,
  QrCode,
  Shield,
  Smartphone,
  Sparkles,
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
 * live interactive Carved-Rune Profile Card editor, Personal Rune QR, and Device Runes.
 */
export const ProfilePage: React.FC<ProfilePageProps> = ({
  profile,
  onClose,
  onUpdateProfile,
  onRevokeDevice,
  onNotify,
}) => {
  const [section, setSection] = useState<ProfileSection>('card');
  const [selectedSlot, setSelectedSlot] = useState<number>(0);
  const [forgedSlot, setForgedSlot] = useState<number | null>(null);
  const [copiedKey, setCopiedKey] = useState<'personal' | 'device' | null>(null);
  const [showPairQr, setShowPairQr] = useState(false);

  // ESC closes the full-screen profile page just like Discord
  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === 'Escape') onClose();
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, [onClose]);

  const handleEquipRune = (runeId: string | null) => {
    const nextSlots = [...profile.runeSlots];
    nextSlots[selectedSlot] = runeId;
    onUpdateProfile({ runeSlots: nextSlots });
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

  return (
    <div className="profile-page-overlay" role="dialog" aria-modal="true" aria-label="Профиль">
      <div className="profile-page-layout">
        {/* Left Discord-style Navigation Sidebar */}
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
            <span className="nav-row-label">Профиль и руны</span>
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
          {/* Discord-style top-right ESC close button */}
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
              <h1 className="profile-page-heading">Профиль и карточка рун</h1>
              <p className="profile-page-lead">
                Настройте отображение профиля и высеките руны в каменные слоты вашей карточки.
              </p>

              <div className="profile-editor-grid">
                {/* Left Column: Inline Editor + Rune Forge Selector */}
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
                      Титул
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

                  {/* Interactive Carved Rune Socket Forge */}
                  <div className="rune-forge-panel">
                    <div className="rune-forge-head">
                      <span style={{ display: 'inline-flex', alignItems: 'center', gap: 6 }}>
                        <Sparkles size={13} color="var(--gold)" />
                        <span>
                          {selectedSlot === 0
                            ? 'Высечь Перворуну (главный слот)'
                            : `Высечь руну в Слот ${selectedSlot}`}
                        </span>
                      </span>
                      {selectedSlot !== 0 && profile.runeSlots[selectedSlot] && (
                        <button
                          type="button"
                          className="rune-clear-btn"
                          onClick={() => handleEquipRune(null)}
                        >
                          Очистить слот
                        </button>
                      )}
                    </div>

                    <div className="rune-picker-grid">
                      {CARVED_RUNES.map((rune) => {
                        const isEquippedInSelected =
                          profile.runeSlots[selectedSlot] === rune.id;
                        return (
                          <button
                            type="button"
                            key={rune.id}
                            className={`rune-pick-tile ${isEquippedInSelected ? 'active' : ''}`}
                            onClick={() => handleEquipRune(rune.id)}
                            title={`${rune.name} — ${rune.description}`}
                          >
                            <CarvedRuneGlyph runeId={rune.id} size={22} glowing={isEquippedInSelected} />
                            <span className="rune-pick-name">{rune.name}</span>
                          </button>
                        );
                      })}
                    </div>
                  </div>
                </div>

                {/* Right Column: Live Carved-Stone Profile Card Preview */}
                <div className="profile-preview-col">
                  <div className="nav-section-title" style={{ paddingLeft: 2, marginBottom: 10 }}>
                    Предпросмотр карточки
                  </div>
                  <ProfileCard
                    displayName={profile.displayName || 'Без имени'}
                    title={profile.title}
                    bio={profile.bio}
                    status={profile.status}
                    runeSlots={profile.runeSlots}
                    selectedSlotIndex={selectedSlot}
                    forgedSlotIndex={forgedSlot}
                    interactiveSlots
                    onSelectSlot={(idx) => setSelectedSlot(idx)}
                  />
                </div>
              </div>
            </div>
          )}

          {section === 'rune_qr' && (
            <div className="profile-section-view" key="rune_qr">
              <h1 className="profile-page-heading">Моя личная руна</h1>
              <p className="profile-page-lead">
                Покажите этот рунический QR-код другу или поделитесь приглашением, чтобы добавить
                друг друга в контакты без логинов и номеров телефона.
              </p>

              <div className="qr-frame" style={{ maxWidth: 420 }}>
                <RunicQrSvg value={`rune://user/${profile.runeId}`} size={212} />
                <p
                  style={{
                    margin: '16px 0 16px',
                    fontSize: 13,
                    color: 'var(--text-muted)',
                    textAlign: 'center',
                  }}
                >
                  Прямое соединение и сквозное шифрование настраиваются автоматически после
                  подтверждения контакта.
                </p>
                <button
                  type="button"
                  className="btn-primary"
                  onClick={() => handleCopy('personal', `rune://user/${profile.runeId}`)}
                >
                  {copiedKey === 'personal' ? <Check size={14} /> : <Copy size={14} />}
                  <span>
                    {copiedKey === 'personal' ? 'Скопировано' : 'Поделиться личной руной'}
                  </span>
                </button>
              </div>
            </div>
          )}

          {section === 'devices' && (
            <div className="profile-section-view" key="devices">
              <h1 className="profile-page-heading">Руны устройств</h1>
              <p className="profile-page-lead">
                Каждое ваше устройство получает собственную руну доступа. Вы можете добавить новое
                устройство по QR или мгновенно отозвать старое.
              </p>

              <div style={{ maxWidth: 540, display: 'flex', flexDirection: 'column', gap: 10 }}>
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
                        <span>Отозвать</span>
                      </button>
                    )}
                  </div>
                ))}

                <div style={{ marginTop: 8 }}>
                  <button
                    type="button"
                    className="btn-primary"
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
                    <RunicQrSvg value={`rune://device/${profile.runeId}/pair`} size={184} />
                    <p style={{ margin: '12px 0 12px', fontSize: 12.5, color: 'var(--text-muted)', textAlign: 'center' }}>
                      Код действует 2 минуты. Профиль и чаты синхронизируются автоматически.
                    </p>
                    <button
                      type="button"
                      className="btn-ghost"
                      style={{ height: 32 }}
                      onClick={() => handleCopy('device', `rune://device/${profile.runeId}/pair`)}
                    >
                      {copiedKey === 'device' ? <Check size={13} /> : <Copy size={13} />}
                      <span>{copiedKey === 'device' ? 'Скопировано' : 'Скопировать код'}</span>
                    </button>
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
