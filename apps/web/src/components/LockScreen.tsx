import React, { useRef, useState } from 'react';
import {
  ArrowLeft,
  Check,
  Copy,
  EyeOff,
  FileUp,
  Fingerprint,
  KeyRound,
  Plug,
  QrCode,
  ShieldAlert,
  Sparkles,
} from 'lucide-react';
import {
  DaemonConnectionConfig,
  DaemonConnectionStatus,
  DEFAULT_DAEMON_URL,
} from '../api/daemonClient';
import { LocalProfile } from '../types/rune';
import { AvatarMark, RuneBrandMark } from './RuneEmblem';

interface LockScreenProps {
  profiles: LocalProfile[];
  activeProfileId: string;
  daemonStatus: DaemonConnectionStatus;
  daemonConfig: DaemonConnectionConfig;
  daemonDetail?: string;
  onUnlock: (profileId: string | null, password: string) => Promise<{ ok: boolean; error?: string }>;
  onCreateAccount: (params: {
    displayName: string;
    password: string;
    hidden: boolean;
    wordCount: 12 | 24;
  }) => Promise<{ profileId: string; mnemonic: string; runeId: string }>;
  onRecoverAccount: (params: {
    mode: 'seed' | 'file' | 'qr';
    displayName: string;
    password: string;
    mnemonic?: string;
    vaultNode?: string;
    pairingCode?: string;
    hidden: boolean;
  }) => Promise<{ ok: boolean; error?: string }>;
  onConnectDaemon: (config: DaemonConnectionConfig) => Promise<void>;
  onDisconnectDaemon: () => void;
}

type AuthView = 'login' | 'create' | 'recover' | 'daemon';

export const LockScreen: React.FC<LockScreenProps> = ({
  profiles,
  activeProfileId,
  daemonStatus,
  daemonConfig,
  daemonDetail,
  onUnlock,
  onCreateAccount,
  onRecoverAccount,
  onConnectDaemon,
  onDisconnectDaemon,
}) => {
  const [view, setView] = useState<AuthView>('login');

  // Login state
  const visibleProfiles = profiles.filter((p) => !p.isHidden);
  const [selectedId, setSelectedId] = useState<string>(
    visibleProfiles.find((p) => p.id === activeProfileId)?.id ?? visibleProfiles[0]?.id ?? '',
  );
  const [hiddenMode, setHiddenMode] = useState(false);
  const [password, setPassword] = useState('');
  const [authError, setAuthError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  // Create Account state
  const [newName, setNewName] = useState('');
  const [newPass, setNewPass] = useState('');
  const [newHidden, setNewHidden] = useState(false);
  const [wordCount, setWordCount] = useState<12 | 24>(12);
  const [createdSeed, setCreatedSeed] = useState<{
    profileId: string;
    mnemonic: string;
    runeId: string;
  } | null>(null);
  const [seedSavedConfirmed, setSeedSavedConfirmed] = useState(false);
  const [copiedSeed, setCopiedSeed] = useState(false);

  // Recover state
  const [recoverTab, setRecoverTab] = useState<'seed' | 'file' | 'qr'>('seed');
  const [recoverSeed, setRecoverSeed] = useState('');
  const [recoverVault, setRecoverVault] = useState('');
  const [recoverQrCode, setRecoverQrCode] = useState('');
  const [recoverFileName, setRecoverFileName] = useState<string | null>(null);
  const [recoverName, setRecoverName] = useState('');
  const [recoverPass, setRecoverPass] = useState('');
  const fileInputRef = useRef<HTMLInputElement | null>(null);

  // Daemon IPC connect state
  const [ipcUrl, setIpcUrl] = useState(daemonConfig.baseUrl || DEFAULT_DAEMON_URL);
  const [ipcToken, setIpcToken] = useState(daemonConfig.token);
  const [ipcError, setIpcError] = useState<string | null>(null);

  const selected = visibleProfiles.find((p) => p.id === selectedId) ?? visibleProfiles[0];

  const handleLoginSubmit = async (e: React.FormEvent) => {
    e.preventDefault();
    setAuthError(null);
    setBusy(true);
    try {
      const targetId = hiddenMode ? null : (selected?.id ?? null);
      const res = await onUnlock(targetId, password);
      if (!res.ok) {
        setAuthError(res.error ?? 'Неверный пароль устройства');
      } else {
        setPassword('');
      }
    } finally {
      setBusy(false);
    }
  };

  const handleCreateSubmit = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!newName.trim() || !newPass.trim()) return;
    setAuthError(null);
    setBusy(true);
    try {
      const created = await onCreateAccount({
        displayName: newName.trim(),
        password: newPass,
        hidden: newHidden,
        wordCount,
      });
      setCreatedSeed(created);
    } catch (err) {
      setAuthError(err instanceof Error ? err.message : 'Не удалось создать аккаунт');
    } finally {
      setBusy(false);
    }
  };

  const handleRecoverSubmit = async (e: React.FormEvent) => {
    e.preventDefault();
    setAuthError(null);
    setBusy(true);
    try {
      const res = await onRecoverAccount({
        mode: recoverTab,
        displayName: recoverName.trim() || 'Восстановленный профиль',
        password: recoverPass || 'local-device-pass',
        mnemonic: recoverSeed.trim(),
        vaultNode: recoverVault.trim() || undefined,
        pairingCode: recoverQrCode.trim() || undefined,
        hidden: false,
      });
      if (!res.ok) {
        setAuthError(res.error ?? 'Не удалось восстановить профиль');
      }
    } finally {
      setBusy(false);
    }
  };

  const handleConnectSubmit = async (e: React.FormEvent) => {
    e.preventDefault();
    setIpcError(null);
    setBusy(true);
    try {
      await onConnectDaemon({ baseUrl: ipcUrl.trim(), token: ipcToken.trim() });
      setView('login');
    } catch (err) {
      setIpcError(err instanceof Error ? err.message : 'Нет ответа от rune-daemon');
    } finally {
      setBusy(false);
    }
  };

  const seedWords = createdSeed ? createdSeed.mnemonic.split(/\s+/).filter(Boolean) : [];

  return (
    <div className="lock-screen">
      <div className={`lock-card ${view === 'create' || view === 'recover' ? 'wide-auth' : ''}`}>
        {/* Compact top header for sub-views */}
        {view !== 'login' && !createdSeed && (
          <button
            type="button"
            className="lock-back-btn"
            onClick={() => {
              setAuthError(null);
              setIpcError(null);
              setView('login');
            }}
          >
            <ArrowLeft size={14} />
            <span>Назад</span>
          </button>
        )}

        <div className="lock-brand" style={{ marginBottom: view === 'login' ? 22 : 16 }}>
          <div className="lock-aura" aria-hidden="true" />
          <RuneBrandMark size={view === 'login' ? 40 : 32} />
          <h1 className="lock-wordmark">RUNE</h1>
        </div>

        {/* ==================== 1. LOGIN VIEW ==================== */}
        {view === 'login' && (
          <form onSubmit={handleLoginSubmit}>
            {!hiddenMode && visibleProfiles.length > 0 && (
              <div className="profile-switch">
                {visibleProfiles.map((profile) => {
                  const active = profile.id === selected?.id;
                  return (
                    <button
                      type="button"
                      key={profile.id}
                      className={`profile-btn ${active ? 'active' : ''}`}
                      onClick={() => {
                        setSelectedId(profile.id);
                        setAuthError(null);
                      }}
                    >
                      <AvatarMark
                        name={profile.displayName}
                        runeId={profile.runeSlots[0] ?? undefined}
                        size={26}
                      />
                      <span
                        style={{
                          fontSize: 13,
                          fontWeight: 500,
                          color: 'var(--text-strong)',
                          overflow: 'hidden',
                          textOverflow: 'ellipsis',
                          whiteSpace: 'nowrap',
                        }}
                      >
                        {profile.displayName}
                      </span>
                    </button>
                  );
                })}
              </div>
            )}

            {hiddenMode && (
              <div className="auth-hint-banner">
                <EyeOff size={13.5} color="var(--gold-hover)" />
                <span>
                  Вход в скрытый профиль: введите локальный пароль — демон подберёт профиль
                  автоматически.
                </span>
              </div>
            )}

            <input
              type="password"
              className="field-input"
              value={password}
              onChange={(e) => {
                setPassword(e.target.value);
                setAuthError(null);
              }}
              placeholder={
                hiddenMode
                  ? 'Пароль скрытого профиля'
                  : 'Пароль устройства'
              }
              autoFocus
            />

            {authError && (
              <div className="auth-error-line">
                <ShieldAlert size={13} />
                <span>{authError}</span>
              </div>
            )}

            <div style={{ display: 'flex', gap: 8, marginTop: 12 }}>
              <button type="submit" className="btn-primary" style={{ flex: 1 }} disabled={busy}>
                {busy ? 'Проверка…' : 'Войти'}
              </button>
              {!hiddenMode && selected?.biometricEnabled && daemonStatus !== 'connected' && (
                <button
                  type="button"
                  className="btn-ghost"
                  onClick={() => {
                    void onUnlock(selected.id, '');
                  }}
                  title="Touch ID / Биометрия"
                >
                  <Fingerprint size={16} color="var(--gold)" />
                </button>
              )}
            </div>

            <div style={{ display: 'flex', justifyContent: 'center', marginTop: 11 }}>
              <button
                type="button"
                className="lock-link-btn"
                onClick={() => {
                  setHiddenMode((v) => !v);
                  setAuthError(null);
                }}
              >
                <EyeOff size={12} />
                <span>{hiddenMode ? 'Показать профили устройства' : 'Скрытый профиль'}</span>
              </button>
            </div>

            <div className="lock-footer-links">
              <button type="button" className="lock-link-btn" onClick={() => setView('create')}>
                Создать аккаунт
              </button>
              <button type="button" className="lock-link-btn" onClick={() => setView('recover')}>
                Восстановить
              </button>
            </div>

            {/* Subtle daemon status pill */}
            <button
              type="button"
              className="daemon-status-pill"
              onClick={() => setView('daemon')}
              title="Настроить подключение к локальному rune-daemon"
            >
              <span
                className={`daemon-dot ${daemonStatus === 'connected' ? 'live' : daemonStatus === 'error' ? 'err' : ''}`}
              />
              <span>
                {daemonStatus === 'connected'
                  ? `rune-daemon подключён ${daemonDetail ? `· ${daemonDetail}` : ''}`
                  : 'Автономное превью · Подключить демон'}
              </span>
            </button>
          </form>
        )}

        {/* ==================== 2. CREATE ACCOUNT (ПЕРВОРУНА) ==================== */}
        {view === 'create' && !createdSeed && (
          <form onSubmit={handleCreateSubmit} style={{ display: 'flex', flexDirection: 'column', gap: 12 }}>
            <div style={{ textAlign: 'center', marginBottom: 4 }}>
              <div style={{ fontSize: 15, fontWeight: 600, color: 'var(--text-strong)' }}>
                Новая личность (Перворуна)
              </div>
              <div style={{ fontSize: 12, color: 'var(--text-muted)', marginTop: 3 }}>
                Без почты и телефона — только локальный пароль и криптографическая сид-фраза.
              </div>
            </div>

            <input
              className="field-input"
              value={newName}
              onChange={(e) => setNewName(e.target.value)}
              placeholder="Локальный ник (например, Иван)"
              autoFocus
            />

            <input
              type="password"
              className="field-input"
              value={newPass}
              onChange={(e) => setNewPass(e.target.value)}
              placeholder="Локальный пароль этого устройства"
            />

            <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: 8 }}>
              <span style={{ fontSize: 12, color: 'var(--text-secondary)' }}>Длина Перворуны</span>
              <div style={{ display: 'flex', gap: 6 }}>
                {([12, 24] as const).map((cnt) => (
                  <button
                    type="button"
                    key={cnt}
                    className={wordCount === cnt ? 'btn-primary' : 'btn-ghost'}
                    style={{ height: 28, padding: '0 11px', fontSize: 12 }}
                    onClick={() => setWordCount(cnt)}
                  >
                    {cnt} слов
                  </button>
                ))}
              </div>
            </div>

            <label className="checkbox-row">
              <input
                type="checkbox"
                checked={newHidden}
                onChange={(e) => setNewHidden(e.target.checked)}
              />
              <span>Скрыть профиль со стартового экрана входа</span>
            </label>

            {authError && (
              <div className="auth-error-line">
                <ShieldAlert size={13} />
                <span>{authError}</span>
              </div>
            )}

            <button
              type="submit"
              className="btn-primary"
              style={{ width: '100%', marginTop: 4 }}
              disabled={!newName.trim() || !newPass.trim() || busy}
            >
              <Sparkles size={14} />
              <span>{busy ? 'Генерация ключей…' : 'Высечь Перворуну'}</span>
            </button>
          </form>
        )}

        {view === 'create' && createdSeed && (
          <div style={{ display: 'flex', flexDirection: 'column', gap: 13 }}>
            <div style={{ textAlign: 'center' }}>
              <div style={{ fontSize: 15, fontWeight: 600, color: 'var(--gold-hover)' }}>
                Ваша Перворуна (Master Seed)
              </div>
              <div style={{ fontSize: 12, color: 'var(--text-muted)', marginTop: 3 }}>
                Запишите эти слова и храните офлайн. Потеря Перворуны необратима — восстановить её
                не сможет никто.
              </div>
            </div>

            <div className="seed-grid">
              {seedWords.map((word, idx) => (
                <div key={`${idx}-${word}`} className="seed-word-chip">
                  <span className="seed-word-idx">{idx + 1}</span>
                  <span className="seed-word-val">{word}</span>
                </div>
              ))}
            </div>

            <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center' }}>
              <span style={{ fontSize: 11.5, fontFamily: 'var(--font-mono)', color: 'var(--text-muted)' }}>
                RuneId: {createdSeed.runeId.length > 18 ? `${createdSeed.runeId.slice(0, 16)}…` : createdSeed.runeId}
              </span>
              <button
                type="button"
                className="btn-ghost"
                style={{ height: 28, padding: '0 10px', fontSize: 12 }}
                onClick={() => {
                  navigator.clipboard?.writeText(createdSeed.mnemonic).catch(() => {});
                  setCopiedSeed(true);
                  window.setTimeout(() => setCopiedSeed(false), 1600);
                }}
              >
                {copiedSeed ? <Check size={12.5} /> : <Copy size={12.5} />}
                <span>{copiedSeed ? 'Скопировано' : 'Копировать'}</span>
              </button>
            </div>

            <label className="checkbox-row">
              <input
                type="checkbox"
                checked={seedSavedConfirmed}
                onChange={(e) => setSeedSavedConfirmed(e.target.checked)}
              />
              <span>Я надёжно сохранил(а) Перворуну и понимаю, что она не восстанавливается</span>
            </label>

            <button
              type="button"
              className="btn-primary"
              style={{ width: '100%' }}
              disabled={!seedSavedConfirmed}
              onClick={() => {
                const pid = createdSeed.profileId;
                setCreatedSeed(null);
                setSeedSavedConfirmed(false);
                void onUnlock(pid, newPass);
              }}
            >
              Войти в Rune
            </button>
          </div>
        )}

        {/* ==================== 3. RECOVER / PAIR VIEW ==================== */}
        {view === 'recover' && (
          <form onSubmit={handleRecoverSubmit} style={{ display: 'flex', flexDirection: 'column', gap: 12 }}>
            <div style={{ display: 'flex', justifyContent: 'center' }}>
              <div className="modal-tabs" style={{ marginBottom: 4 }}>
                <button
                  type="button"
                  className={`modal-tab ${recoverTab === 'seed' ? 'active' : ''}`}
                  onClick={() => setRecoverTab('seed')}
                >
                  Перворуна
                </button>
                <button
                  type="button"
                  className={`modal-tab ${recoverTab === 'file' ? 'active' : ''}`}
                  onClick={() => setRecoverTab('file')}
                >
                  .rune-profile
                </button>
                <button
                  type="button"
                  className={`modal-tab ${recoverTab === 'qr' ? 'active' : ''}`}
                  onClick={() => setRecoverTab('qr')}
                >
                  QR устройства
                </button>
              </div>
            </div>

            {recoverTab === 'seed' && (
              <>
                <textarea
                  className="field-textarea"
                  rows={3}
                  value={recoverSeed}
                  onChange={(e) => setRecoverSeed(e.target.value)}
                  placeholder="Введите 12 или 24 слова Перворуны через пробел…"
                  autoFocus
                />
                <input
                  className="field-input"
                  value={recoverVault}
                  onChange={(e) => setRecoverVault(e.target.value)}
                  placeholder="Нода сейфа Vault (необязательно, например frost.rune.local)"
                />
              </>
            )}

            {recoverTab === 'file' && (
              <div>
                <input
                  ref={fileInputRef}
                  type="file"
                  accept=".rune-profile,.json"
                  style={{ display: 'none' }}
                  onChange={(e) => {
                    const f = e.target.files?.[0];
                    if (f) setRecoverFileName(f.name);
                  }}
                />
                <button
                  type="button"
                  className="selectable-row"
                  style={{ justifyContent: 'center', padding: '18px 14px', borderStyle: 'dashed' }}
                  onClick={() => fileInputRef.current?.click()}
                >
                  <FileUp size={16} color="var(--gold-hover)" />
                  <span style={{ fontSize: 13, color: 'var(--text-strong)' }}>
                    {recoverFileName ?? 'Выбрать зашифрованный файл .rune-profile'}
                  </span>
                </button>
              </div>
            )}

            {recoverTab === 'qr' && (
              <>
                <div className="auth-hint-banner">
                  <QrCode size={14} color="var(--gold-hover)" />
                  <span>
                    Откройте «Профиль → Устройства → Высечь руну нового устройства» на другом
                    устройстве и вставьте код сопряжения.
                  </span>
                </div>
                <input
                  className="field-input"
                  value={recoverQrCode}
                  onChange={(e) => setRecoverQrCode(e.target.value)}
                  placeholder="rune://device/..."
                  autoFocus
                />
              </>
            )}

            <div style={{ display: 'grid', gridTemplateColumns: '1fr 1fr', gap: 8 }}>
              <input
                className="field-input"
                value={recoverName}
                onChange={(e) => setRecoverName(e.target.value)}
                placeholder="Локальный ник"
              />
              <input
                type="password"
                className="field-input"
                value={recoverPass}
                onChange={(e) => setRecoverPass(e.target.value)}
                placeholder="Новый локальный пароль"
              />
            </div>

            {authError && (
              <div className="auth-error-line">
                <ShieldAlert size={13} />
                <span>{authError}</span>
              </div>
            )}

            <button
              type="submit"
              className="btn-primary"
              style={{ width: '100%' }}
              disabled={
                busy ||
                (recoverTab === 'seed' && !recoverSeed.trim()) ||
                (recoverTab === 'file' && !recoverFileName) ||
                (recoverTab === 'qr' && !recoverQrCode.trim())
              }
            >
              <KeyRound size={14} />
              <span>{busy ? 'Восстановление…' : 'Восстановить доступ'}</span>
            </button>
          </form>
        )}

        {/* ==================== 4. DAEMON IPC CONNECTION VIEW ==================== */}
        {view === 'daemon' && (
          <form onSubmit={handleConnectSubmit} style={{ display: 'flex', flexDirection: 'column', gap: 12 }}>
            <div style={{ textAlign: 'center', marginBottom: 2 }}>
              <div style={{ fontSize: 15, fontWeight: 600, color: 'var(--text-strong)' }}>
                Подключение к rune-daemon
              </div>
              <div style={{ fontSize: 12, color: 'var(--text-muted)', marginTop: 3 }}>
                Локальный IPC-мост (127.0.0.1). Токен хранится только в оперативной сессии вкладки.
              </div>
            </div>

            <input
              className="field-input"
              value={ipcUrl}
              onChange={(e) => setIpcUrl(e.target.value)}
              placeholder="http://127.0.0.1:17890"
            />
            <input
              type="password"
              className="field-input"
              value={ipcToken}
              onChange={(e) => setIpcToken(e.target.value)}
              placeholder="Bearer-токен из файла ipc.token (0600)"
            />

            {ipcError && (
              <div className="auth-error-line">
                <ShieldAlert size={13} />
                <span>{ipcError}</span>
              </div>
            )}

            <div style={{ display: 'flex', gap: 8, marginTop: 4 }}>
              {daemonStatus === 'connected' && (
                <button
                  type="button"
                  className="btn-ghost"
                  onClick={() => {
                    onDisconnectDaemon();
                    setView('login');
                  }}
                >
                  Отключить
                </button>
              )}
              <button
                type="submit"
                className="btn-primary"
                style={{ flex: 1 }}
                disabled={busy || !ipcUrl.trim() || !ipcToken.trim()}
              >
                <Plug size={14} />
                <span>{busy ? 'Подключение…' : 'Подключить IPC'}</span>
              </button>
            </div>
          </form>
        )}
      </div>
    </div>
  );
};
