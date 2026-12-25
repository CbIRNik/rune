import React, { useEffect, useRef, useState } from 'react';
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
import { useI18n } from '../i18n';
import { LocalProfile } from '../types/rune';
import { AvatarMark, RuneBrandMark } from './RuneEmblem';

interface LockScreenProps {
  profiles: LocalProfile[];
  profilesLoaded: boolean;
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
  profilesLoaded,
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
  const { locale, setLocale, t } = useI18n();
  const visibleProfiles = profiles.filter((p) => !p.isHidden);
  const [view, setView] = useState<AuthView>(() =>
    visibleProfiles.length === 0 && profilesLoaded && daemonStatus === 'connected'
      ? 'create'
      : 'login',
  );
  const autoSwitchedRef = useRef(false);
  const userPickedCreateRef = useRef(false);

  const [selectedId, setSelectedId] = useState<string>(
    visibleProfiles.find((p) => p.id === activeProfileId)?.id ?? visibleProfiles[0]?.id ?? '',
  );

  useEffect(() => {
    if (visibleProfiles.length > 0 && !visibleProfiles.some((p) => p.id === selectedId)) {
      setSelectedId(visibleProfiles[0].id);
    }
    // If profiles arrived after mount and user did not manually click "Create account",
    // always return to profile selection/login immediately.
    if (
      visibleProfiles.length > 0 &&
      view === 'create' &&
      !userPickedCreateRef.current
    ) {
      setView('login');
      return;
    }
    if (
      !autoSwitchedRef.current &&
      daemonStatus === 'connected' &&
      profilesLoaded &&
      visibleProfiles.length === 0 &&
      view === 'login'
    ) {
      autoSwitchedRef.current = true;
      setView('create');
    }
  }, [daemonStatus, profilesLoaded, selectedId, view, visibleProfiles]);
  const [hiddenMode, setHiddenMode] = useState(false);
  const [password, setPassword] = useState('');
  const [authError, setAuthError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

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

  const [recoverTab, setRecoverTab] = useState<'seed' | 'file' | 'qr'>('seed');
  const [recoverSeed, setRecoverSeed] = useState('');
  const [recoverVault, setRecoverVault] = useState('');
  const [recoverQrCode, setRecoverQrCode] = useState('');
  const [recoverFileName, setRecoverFileName] = useState<string | null>(null);
  const [recoverName, setRecoverName] = useState('');
  const [recoverPass, setRecoverPass] = useState('');
  const fileInputRef = useRef<HTMLInputElement | null>(null);

  const [ipcUrl, setIpcUrl] = useState(daemonConfig.baseUrl || DEFAULT_DAEMON_URL);
  const [ipcToken, setIpcToken] = useState(daemonConfig.token);
  const [ipcError, setIpcError] = useState<string | null>(null);

  useEffect(() => {
    if (daemonConfig.baseUrl) setIpcUrl(daemonConfig.baseUrl);
    if (daemonConfig.token) setIpcToken(daemonConfig.token);
  }, [daemonConfig.baseUrl, daemonConfig.token]);

  const selected = visibleProfiles.find((p) => p.id === selectedId) ?? visibleProfiles[0];

  const handleLoginSubmit = async (e: React.FormEvent) => {
    e.preventDefault();
    setAuthError(null);
    setBusy(true);
    try {
      const targetId = hiddenMode ? null : (selected?.id ?? null);
      const res = await onUnlock(targetId, password);
      if (!res.ok) {
        setAuthError(res.error ?? t('wrongPasswordErr'));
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
      setAuthError(err instanceof Error ? err.message : t('createFailedErr'));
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
        displayName: recoverName.trim() || (locale === 'en' ? 'Recovered Profile' : 'Восстановленный профиль'),
        password: recoverPass || 'local-device-pass',
        mnemonic: recoverSeed.trim(),
        vaultNode: recoverVault.trim() || undefined,
        pairingCode: recoverQrCode.trim() || undefined,
        hidden: false,
      });
      if (!res.ok) {
        setAuthError(res.error ?? t('recoverFailedErr'));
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
      setIpcError(err instanceof Error ? err.message : t('daemonNoReplyErr'));
    } finally {
      setBusy(false);
    }
  };

  const seedWords = createdSeed ? createdSeed.mnemonic.split(/\s+/).filter(Boolean) : [];

  return (
    <div className="lock-screen">
      <div className={`lock-card ${view === 'create' || view === 'recover' ? 'wide-auth' : ''}`}>
        {/* Discreet RU / EN language switcher top-right of LockScreen */}
        <div className="lock-lang-switch" role="group" aria-label={t('language')}>
          <button
            type="button"
            className={`lang-pill-btn ${locale === 'ru' ? 'active' : ''}`}
            onClick={() => setLocale('ru')}
          >
            RU
          </button>
          <button
            type="button"
            className={`lang-pill-btn ${locale === 'en' ? 'active' : ''}`}
            onClick={() => setLocale('en')}
          >
            EN
          </button>
        </div>

        {view !== 'login' && !createdSeed && (
          <button
            type="button"
            className="lock-back-btn"
            onClick={() => {
              userPickedCreateRef.current = false;
              setAuthError(null);
              setIpcError(null);
              setView('login');
            }}
          >
            <ArrowLeft size={14} />
            <span>{t('back')}</span>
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
            {!hiddenMode && visibleProfiles.length === 0 && (
              <div className="auth-hint-banner" style={{ marginBottom: 14, justifyContent: 'center', textAlign: 'center' }}>
                <span>
                  {daemonStatus === 'connecting' || (daemonStatus === 'connected' && !profilesLoaded)
                    ? locale === 'en'
                      ? 'Loading local profiles…'
                      : 'Загрузка профилей…'
                    : daemonStatus === 'connected'
                      ? locale === 'en'
                        ? 'No local accounts on this device yet. Create your Master Seed or recover an existing one.'
                        : 'На этом устройстве ещё нет аккаунтов. Создайте Перворуну или восстановите профиль.'
                      : locale === 'en'
                        ? 'Connect to local rune-daemon below to create or unlock a profile.'
                        : 'Подключите локальный rune-daemon ниже, чтобы создать или открыть профиль.'}
                </span>
              </div>
            )}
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
                        crystalSeed={profile.runeId}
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
                <span>{t('hiddenProfileHint')}</span>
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
              placeholder={hiddenMode ? t('hiddenPassPlaceholder') : t('devicePassPlaceholder')}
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
                {busy ? t('checkingBtn') : t('loginBtn')}
              </button>
              {!hiddenMode && selected?.biometricEnabled && daemonStatus !== 'connected' && (
                <button
                  type="button"
                  className="btn-ghost"
                  onClick={() => {
                    void onUnlock(selected.id, '');
                  }}
                  title={t('biometricTitle')}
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
                <span>{hiddenMode ? t('showVisibleProfiles') : t('hiddenProfileBtn')}</span>
              </button>
            </div>

            <div className="lock-footer-links">
              <button
                type="button"
                className="lock-link-btn"
                onClick={() => {
                  userPickedCreateRef.current = true;
                  setView('create');
                }}
              >
                {t('createAccountBtn')}
              </button>
              <button type="button" className="lock-link-btn" onClick={() => setView('recover')}>
                {t('recoverBtn')}
              </button>
            </div>

            <button
              type="button"
              className="daemon-status-pill"
              onClick={() => setView('daemon')}
              title={t('daemonConnectHeading')}
            >
              <span
                className={`daemon-dot ${daemonStatus === 'connected' ? 'live' : daemonStatus === 'error' ? 'err' : ''}`}
              />
              <span>
                {daemonStatus === 'connected'
                  ? `${t('daemonPillConnected')} ${daemonDetail ? `· ${daemonDetail}` : ''}`
                  : t('daemonPillPreview')}
              </span>
            </button>
          </form>
        )}

        {/* ==================== 2. CREATE ACCOUNT ==================== */}
        {view === 'create' && !createdSeed && (
          <form onSubmit={handleCreateSubmit} style={{ display: 'flex', flexDirection: 'column', gap: 12 }}>
            <div style={{ textAlign: 'center', marginBottom: 4 }}>
              <div style={{ fontSize: 15, fontWeight: 600, color: 'var(--text-strong)' }}>
                {t('newIdentityHeading')}
              </div>
              <div style={{ fontSize: 12, color: 'var(--text-muted)', marginTop: 3 }}>
                {t('newIdentityDesc')}
              </div>
            </div>

            <input
              className="field-input"
              value={newName}
              onChange={(e) => setNewName(e.target.value)}
              placeholder={t('localNickPlaceholder')}
              autoFocus
            />

            <input
              type="password"
              className="field-input"
              value={newPass}
              onChange={(e) => setNewPass(e.target.value)}
              placeholder={t('deviceLocalPassPlaceholder')}
            />

            <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: 8 }}>
              <span style={{ fontSize: 12, color: 'var(--text-secondary)' }}>
                {t('seedLengthLabel')}
              </span>
              <div style={{ display: 'flex', gap: 6 }}>
                {([12, 24] as const).map((cnt) => (
                  <button
                    type="button"
                    key={cnt}
                    className={wordCount === cnt ? 'btn-primary' : 'btn-ghost'}
                    style={{ height: 28, padding: '0 11px', fontSize: 12 }}
                    onClick={() => setWordCount(cnt)}
                  >
                    {cnt} {t('wordsUnit')}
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
              <span>{t('hideOnLoginCheck')}</span>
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
              <span>{busy ? t('generatingKeysBtn') : t('carveMasterSeedBtn')}</span>
            </button>
          </form>
        )}

        {view === 'create' && createdSeed && (
          <div style={{ display: 'flex', flexDirection: 'column', gap: 13 }}>
            <div style={{ textAlign: 'center' }}>
              <div style={{ fontSize: 15, fontWeight: 600, color: 'var(--gold-hover)' }}>
                {t('yourMasterSeedHeading')}
              </div>
              <div style={{ fontSize: 12, color: 'var(--text-muted)', marginTop: 3 }}>
                {t('yourMasterSeedDesc')}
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
                {t('idPrefix')}{' '}
                {createdSeed.runeId.length > 18
                  ? `${createdSeed.runeId.slice(0, 16)}…`
                  : createdSeed.runeId}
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
                <span>{copiedSeed ? t('copied') : t('copy')}</span>
              </button>
            </div>

            <label className="checkbox-row">
              <input
                type="checkbox"
                checked={seedSavedConfirmed}
                onChange={(e) => setSeedSavedConfirmed(e.target.checked)}
              />
              <span>{t('seedSavedConfirmCheck')}</span>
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
              {t('enterRuneBtn')}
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
                  {t('recoverTabSeed')}
                </button>
                <button
                  type="button"
                  className={`modal-tab ${recoverTab === 'file' ? 'active' : ''}`}
                  onClick={() => setRecoverTab('file')}
                >
                  {t('recoverTabFile')}
                </button>
                <button
                  type="button"
                  className={`modal-tab ${recoverTab === 'qr' ? 'active' : ''}`}
                  onClick={() => setRecoverTab('qr')}
                >
                  {t('recoverTabQr')}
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
                  placeholder={t('recoverSeedPlaceholder')}
                  autoFocus
                />
                <input
                  className="field-input"
                  value={recoverVault}
                  onChange={(e) => setRecoverVault(e.target.value)}
                  placeholder={t('recoverVaultPlaceholder')}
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
                    {recoverFileName ?? t('pickProfileFileBtn')}
                  </span>
                </button>
              </div>
            )}

            {recoverTab === 'qr' && (
              <>
                <div className="auth-hint-banner">
                  <QrCode size={14} color="var(--gold-hover)" />
                  <span>{t('recoverQrHint')}</span>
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
                placeholder={t('localNickShortPlaceholder')}
              />
              <input
                type="password"
                className="field-input"
                value={recoverPass}
                onChange={(e) => setRecoverPass(e.target.value)}
                placeholder={t('newLocalPassPlaceholder')}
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
              <span>{busy ? t('recoveringBtn') : t('recoverSubmitBtn')}</span>
            </button>
          </form>
        )}

        {/* ==================== 4. DAEMON IPC CONNECTION VIEW ==================== */}
        {view === 'daemon' && (
          <form onSubmit={handleConnectSubmit} style={{ display: 'flex', flexDirection: 'column', gap: 12 }}>
            <div style={{ textAlign: 'center', marginBottom: 2 }}>
              <div style={{ fontSize: 15, fontWeight: 600, color: 'var(--text-strong)' }}>
                {t('daemonConnectHeading')}
              </div>
              <div style={{ fontSize: 12, color: 'var(--text-muted)', marginTop: 3 }}>
                {t('daemonConnectDesc')}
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
              placeholder={t('daemonTokenPlaceholder')}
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
                  {t('disconnectBtn')}
                </button>
              )}
              <button
                type="submit"
                className="btn-primary"
                style={{ flex: 1 }}
                disabled={busy || !ipcUrl.trim() || !ipcToken.trim()}
              >
                <Plug size={14} />
                <span>{busy ? t('connectingBtn') : t('connectBtn')}</span>
              </button>
            </div>
          </form>
        )}
      </div>
    </div>
  );
};
