import React, { useState } from 'react';
import {
  AlertTriangle,
  Ban,
  Download,
  Globe,
  KeyRound,
  Plug,
  RefreshCw,
  Server,
  ShieldAlert,
  Trash2,
  X,
} from 'lucide-react';
import {
  DaemonConnectionConfig,
  DaemonConnectionStatus,
  DEFAULT_DAEMON_URL,
} from '../api/daemonClient';
import { Locale, useI18n } from '../i18n';
import {
  Contact,
  DEFAULT_WIPE_POLICY,
  Guild,
  LocalProfile,
  NodeDescriptor,
  PrivacyLevel,
  UserPrivacySettingsConfig,
  VaultSyncMode,
  WipePolicyConfig,
  WipeTargetConfig,
} from '../types/rune';
import { PrivacyIcon } from './PrivacyIcon';

interface SettingsModalProps {
  profile: LocalProfile;
  activeGuild: Guild | null;
  nodes: NodeDescriptor[];
  blockedContacts: Contact[];
  antiSpyDefault: boolean;
  vaultMode: VaultSyncMode;
  daemonStatus: DaemonConnectionStatus;
  daemonConfig: DaemonConnectionConfig;
  daemonDetail?: string;
  onToggleAntiSpyDefault: () => void;
  onUpdatePrivacySettings: (patch: Partial<UserPrivacySettingsConfig>) => void;
  onUnblockContact: (peerId: string) => void;
  onChangeVaultMode: (mode: VaultSyncMode) => void;
  onSyncVaultNow: () => void;
  onExportProfileFile: () => void;
  onConfigureSecretPin: (pin: string) => void;
  onChangeLocalPassword: (oldPass: string, newPass: string) => Promise<void>;
  onSaveWipePolicy: (policy: WipePolicyConfig, duressPassword?: string) => Promise<void>;
  onDeleteAccount: (deleteEverywhere: boolean, confirmPassword: string) => Promise<void>;
  onConnectDaemon: (config: DaemonConnectionConfig) => Promise<void>;
  onDisconnectDaemon: () => void;
  onAddNodeLink?: (link: string) => Promise<void>;
  onOpenNodes?: () => void;
  onClose: () => void;
  onNotify: (msg: string) => void;
}

const LEVELS: PrivacyLevel[] = ['common', 'shadow', 'secret', 'super_secret'];

export const SettingsModal: React.FC<SettingsModalProps> = ({
  profile,
  activeGuild,
  nodes,
  blockedContacts,
  antiSpyDefault,
  vaultMode,
  daemonStatus,
  daemonConfig,
  daemonDetail,
  onToggleAntiSpyDefault,
  onUpdatePrivacySettings,
  onUnblockContact,
  onChangeVaultMode,
  onSyncVaultNow,
  onExportProfileFile,
  onConfigureSecretPin,
  onChangeLocalPassword,
  onSaveWipePolicy,
  onDeleteAccount,
  onConnectDaemon,
  onDisconnectDaemon,
  onAddNodeLink,
  onOpenNodes,
  onClose,
  onNotify,
}) => {
  const { locale, setLocale, t, privacyMeta } = useI18n();
  const [tab, setTab] = useState<'privacy' | 'security' | 'vault' | 'advanced'>('privacy');
  const [fileStrategy, setFileStrategy] = useState<'ask' | 'p2p' | 'auto'>('ask');
  const [strictPrivate, setStrictPrivate] = useState(false);
  const [nodeLinkInput, setNodeLinkInput] = useState('');

  const [secretPin, setSecretPin] = useState('');
  const [oldPass, setOldPass] = useState('');
  const [newPass, setNewPass] = useState('');

  const [wipePolicy, setWipePolicy] = useState<WipePolicyConfig>(
    profile.wipePolicy ?? DEFAULT_WIPE_POLICY,
  );
  const [duressInput, setDuressInput] = useState(profile.duressPassword ?? '');

  const [deleteMode, setDeleteMode] = useState<'none' | 'local' | 'everywhere'>('none');
  const [deleteConfirmPass, setDeleteConfirmPass] = useState('');

  const [ipcUrl, setIpcUrl] = useState(daemonConfig.baseUrl || DEFAULT_DAEMON_URL);
  const [ipcToken, setIpcToken] = useState(daemonConfig.token);
  const [ipcBusy, setIpcBusy] = useState(false);

  const handleSwitchLocale = (next: Locale) => {
    setLocale(next);
    onNotify(next === 'en' ? 'Interface language: English' : 'Язык интерфейса: Русский');
  };

  const vaultModes: Array<{ id: VaultSyncMode; label: string; desc: string }> = [
    { id: 'off', label: t('vaultOff'), desc: t('vaultOffDesc') },
    { id: 'manual', label: t('vaultManual'), desc: t('vaultManualDesc') },
    { id: 'auto', label: t('vaultAuto'), desc: t('vaultAutoDesc') },
    { id: 'auto_and_manual', label: t('vaultBoth'), desc: t('vaultBothDesc') },
  ];

  const wipeTargetLabels: Array<{ key: keyof WipeTargetConfig; label: string }> = [
    { key: 'secret_local', label: t('wipeSecretLocal') },
    { key: 'shadow_local', label: t('wipeShadowLocal') },
    { key: 'common_local', label: t('wipeCommonLocal') },
    { key: 'common_nodes', label: t('wipeCommonNodes') },
    { key: 'revoke_device', label: t('wipeRevokeDevice') },
  ];

  const autoLockChoices: Array<{ label: string; secs: number | null }> = [
    { label: t('off'), secs: null },
    { label: t('min5'), secs: 300 },
    { label: t('min15'), secs: 900 },
    { label: t('hour1'), secs: 3600 },
  ];

  const toggleDuressTarget = (key: keyof WipeTargetConfig) => {
    setWipePolicy((prev) => ({
      ...prev,
      on_duress_password: {
        ...prev.on_duress_password,
        [key]: !prev.on_duress_password[key],
      },
      on_max_attempts: {
        ...prev.on_max_attempts,
        [key]: !prev.on_max_attempts[key],
      },
    }));
  };

  return (
    <div className="modal-backdrop" onClick={onClose}>
      <div className="modal-card wide" onClick={(e) => e.stopPropagation()}>
        <div className="modal-head">
          <h2 className="modal-title">{t('settingsTitle')}</h2>
          <div style={{ display: 'flex', alignItems: 'center', gap: 10 }}>
            <div className="lang-segmented" role="group" aria-label={t('language')}>
              <button
                type="button"
                className={`lang-pill-btn ${locale === 'ru' ? 'active' : ''}`}
                onClick={() => handleSwitchLocale('ru')}
              >
                RU
              </button>
              <button
                type="button"
                className={`lang-pill-btn ${locale === 'en' ? 'active' : ''}`}
                onClick={() => handleSwitchLocale('en')}
              >
                EN
              </button>
            </div>
            <button type="button" className="icon-btn" onClick={onClose} aria-label={t('close')}>
              <X size={16} />
            </button>
          </div>
        </div>

        <div className="modal-tabs" style={{ flexWrap: 'wrap' }}>
          <button
            type="button"
            className={`modal-tab ${tab === 'privacy' ? 'active' : ''}`}
            onClick={() => setTab('privacy')}
          >
            {t('tabPrivacy')}
          </button>
          <button
            type="button"
            className={`modal-tab ${tab === 'security' ? 'active' : ''}`}
            onClick={() => setTab('security')}
          >
            {t('tabSecurity')}
          </button>
          <button
            type="button"
            className={`modal-tab ${tab === 'vault' ? 'active' : ''}`}
            onClick={() => setTab('vault')}
          >
            {t('tabVault')}
          </button>
          <button
            type="button"
            className={`modal-tab ${tab === 'advanced' ? 'active' : ''}`}
            onClick={() => setTab('advanced')}
          >
            {t('tabAdvanced')}
          </button>
        </div>

        {/* ==================== TAB 1: PRIVACY & LANGUAGE ==================== */}
        {tab === 'privacy' && (
          <div className="modal-tab-body" key="privacy">
            {/* Language Switcher Row */}
            <div className="setting-row" style={{ paddingTop: 0 }}>
              <div style={{ display: 'flex', alignItems: 'center', gap: 10 }}>
                <Globe size={15} color="var(--gold-hover)" />
                <div>
                  <div style={{ fontSize: 13, color: 'var(--text-strong)' }}>{t('language')}</div>
                  <div style={{ fontSize: 11.8, color: 'var(--text-muted)' }}>
                    {t('languageDesc')}
                  </div>
                </div>
              </div>
              <div style={{ display: 'flex', gap: 6 }}>
                <button
                  type="button"
                  className={locale === 'ru' ? 'btn-primary' : 'btn-ghost'}
                  style={{ height: 28, padding: '0 12px', fontSize: 12 }}
                  onClick={() => handleSwitchLocale('ru')}
                >
                  {t('langRu')}
                </button>
                <button
                  type="button"
                  className={locale === 'en' ? 'btn-primary' : 'btn-ghost'}
                  style={{ height: 28, padding: '0 12px', fontSize: 12 }}
                  onClick={() => handleSwitchLocale('en')}
                >
                  {t('langEn')}
                </button>
              </div>
            </div>

            <div className="nav-section-title" style={{ paddingLeft: 0, marginTop: 12, marginBottom: 8 }}>
              {t('privacyLevelsHeading')}
            </div>

            <div style={{ display: 'grid', gridTemplateColumns: '1fr 1fr', gap: 8, marginBottom: 12 }}>
              {LEVELS.map((level) => {
                const meta = privacyMeta[level];
                return (
                  <div
                    key={level}
                    style={{
                      display: 'flex',
                      alignItems: 'flex-start',
                      gap: 10,
                      padding: '9px 11px',
                      borderRadius: 10,
                      border: '1px solid var(--border)',
                    }}
                  >
                    <span
                      style={{
                        width: 24,
                        height: 24,
                        borderRadius: '9999px',
                        border: `1px solid ${meta.colorVar}`,
                        display: 'inline-flex',
                        alignItems: 'center',
                        justifyContent: 'center',
                        flexShrink: 0,
                        marginTop: 1,
                      }}
                    >
                      <PrivacyIcon level={level} size={12} />
                    </span>
                    <div>
                      <div style={{ fontSize: 13, fontWeight: 500, color: 'var(--text-strong)' }}>
                        {meta.title}
                      </div>
                      <div style={{ fontSize: 11.5, color: 'var(--text-muted)', marginTop: 1 }}>
                        {meta.shortDesc}
                      </div>
                    </div>
                  </div>
                );
              })}
            </div>

            <div className="setting-row">
              <div>
                <div style={{ fontSize: 13, color: 'var(--text-strong)' }}>{t('antiSpyTitle')}</div>
                <div style={{ fontSize: 11.8, color: 'var(--text-muted)' }}>{t('antiSpyDesc')}</div>
              </div>
              <button
                type="button"
                className={antiSpyDefault ? 'btn-primary' : 'btn-ghost'}
                style={{ height: 28, fontSize: 12 }}
                onClick={onToggleAntiSpyDefault}
              >
                {antiSpyDefault ? t('on') : t('off')}
              </button>
            </div>

            <div className="setting-row">
              <div>
                <div style={{ fontSize: 13, color: 'var(--text-strong)' }}>{t('autoLockTitle')}</div>
                <div style={{ fontSize: 11.8, color: 'var(--text-muted)' }}>{t('autoLockDesc')}</div>
              </div>
              <div style={{ display: 'flex', gap: 5 }}>
                {autoLockChoices.map((c) => {
                  const active = profile.privacySettings.auto_lock_secs === c.secs;
                  return (
                    <button
                      type="button"
                      key={c.label}
                      className={active ? 'btn-primary' : 'btn-ghost'}
                      style={{ height: 26, padding: '0 9px', fontSize: 11.5 }}
                      onClick={() => onUpdatePrivacySettings({ auto_lock_secs: c.secs })}
                    >
                      {c.label}
                    </button>
                  );
                })}
              </div>
            </div>

            <div className="setting-row">
              <div>
                <div style={{ fontSize: 13, color: 'var(--text-strong)' }}>
                  {t('readReceiptsTitle')}
                </div>
                <div style={{ fontSize: 11.8, color: 'var(--text-muted)' }}>
                  {t('readReceiptsDesc')}
                </div>
              </div>
              <button
                type="button"
                className={profile.privacySettings.send_read_receipts ? 'btn-primary' : 'btn-ghost'}
                style={{ height: 28, fontSize: 12 }}
                onClick={() =>
                  onUpdatePrivacySettings({
                    send_read_receipts: !profile.privacySettings.send_read_receipts,
                  })
                }
              >
                {profile.privacySettings.send_read_receipts ? t('on') : t('off')}
              </button>
            </div>

            <div className="setting-row">
              <div>
                <div style={{ fontSize: 13, color: 'var(--text-strong)' }}>
                  {t('linkPreviewsTitle')}
                </div>
                <div style={{ fontSize: 11.8, color: 'var(--text-muted)' }}>
                  {t('linkPreviewsDesc')}
                </div>
              </div>
              <button
                type="button"
                className={profile.privacySettings.auto_link_previews ? 'btn-primary' : 'btn-ghost'}
                style={{ height: 28, fontSize: 12 }}
                onClick={() =>
                  onUpdatePrivacySettings({
                    auto_link_previews: !profile.privacySettings.auto_link_previews,
                  })
                }
              >
                {profile.privacySettings.auto_link_previews ? t('on') : t('off')}
              </button>
            </div>

            <div className="setting-row">
              <div style={{ flex: 1 }}>
                <div style={{ fontSize: 13, color: 'var(--text-strong)' }}>
                  {t('secretPinTitle')}
                </div>
                <div style={{ fontSize: 11.8, color: 'var(--text-muted)' }}>
                  {t('secretPinDesc')}
                </div>
              </div>
              <div style={{ display: 'flex', gap: 6, alignItems: 'center' }}>
                <input
                  type="password"
                  className="field-input"
                  style={{ width: 150, height: 30, fontSize: 12 }}
                  value={secretPin}
                  onChange={(e) => setSecretPin(e.target.value)}
                  placeholder={t('newPasswordPlaceholder')}
                />
                <button
                  type="button"
                  className="btn-primary"
                  style={{ height: 30, padding: '0 12px', fontSize: 12 }}
                  disabled={!secretPin.trim()}
                  onClick={() => {
                    onConfigureSecretPin(secretPin.trim());
                    setSecretPin('');
                  }}
                >
                  {t('setBtn')}
                </button>
              </div>
            </div>

            {blockedContacts.length > 0 && (
              <div style={{ marginTop: 12 }}>
                <div className="nav-section-title" style={{ paddingLeft: 0, marginBottom: 6 }}>
                  {t('blacklistHeading')} ({blockedContacts.length})
                </div>
                <div style={{ display: 'flex', flexDirection: 'column', gap: 6 }}>
                  {blockedContacts.map((c) => (
                    <div
                      key={c.id}
                      className="selectable-row"
                      style={{ justifyContent: 'space-between', padding: '7px 11px' }}
                    >
                      <span
                        style={{
                          display: 'inline-flex',
                          alignItems: 'center',
                          gap: 8,
                          fontSize: 13,
                          color: 'var(--text-strong)',
                        }}
                      >
                        <Ban size={13} color="var(--priv-super)" />
                        {c.petname || c.displayName}
                      </span>
                      <button
                        type="button"
                        className="btn-ghost"
                        style={{ height: 26, padding: '0 10px', fontSize: 11.5 }}
                        onClick={() => onUnblockContact(c.id)}
                      >
                        {t('unblockBtn')}
                      </button>
                    </div>
                  ))}
                </div>
              </div>
            )}
          </div>
        )}

        {/* ==================== TAB 2: SECURITY, DURESS & DELETE ==================== */}
        {tab === 'security' && (
          <div className="modal-tab-body" key="security">
            <div className="security-block">
              <div className="security-block-head">
                <KeyRound size={14} color="var(--gold-hover)" />
                <span>{t('localPassHeading')}</span>
              </div>
              <p className="security-block-desc">{t('localPassDesc')}</p>
              <div style={{ display: 'grid', gridTemplateColumns: '1fr 1fr auto', gap: 8 }}>
                <input
                  type="password"
                  className="field-input"
                  style={{ height: 34, fontSize: 12.5 }}
                  value={oldPass}
                  onChange={(e) => setOldPass(e.target.value)}
                  placeholder={t('currentPassPlaceholder')}
                />
                <input
                  type="password"
                  className="field-input"
                  style={{ height: 34, fontSize: 12.5 }}
                  value={newPass}
                  onChange={(e) => setNewPass(e.target.value)}
                  placeholder={t('newPasswordPlaceholder')}
                />
                <button
                  type="button"
                  className="btn-primary"
                  style={{ height: 34, padding: '0 14px', fontSize: 12.5 }}
                  disabled={!newPass.trim()}
                  onClick={() => {
                    void onChangeLocalPassword(oldPass, newPass).then(() => {
                      setOldPass('');
                      setNewPass('');
                    });
                  }}
                >
                  {t('changeBtn')}
                </button>
              </div>
            </div>

            <div className="security-block" style={{ marginTop: 10 }}>
              <div className="security-block-head">
                <ShieldAlert size={14} color="var(--priv-super)" />
                <span>{t('duressHeading')}</span>
              </div>
              <p className="security-block-desc">{t('duressDesc')}</p>

              <div className="setting-row" style={{ padding: '6px 0 8px' }}>
                <span style={{ fontSize: 12.5, color: 'var(--text-secondary)' }}>
                  {t('maxWrongAttemptsLabel')}
                </span>
                <div style={{ display: 'flex', gap: 5 }}>
                  {([null, 3, 5, 10] as const).map((cnt) => {
                    const active = wipePolicy.max_wrong_attempts === cnt;
                    return (
                      <button
                        type="button"
                        key={String(cnt)}
                        className={active ? 'btn-primary' : 'btn-ghost'}
                        style={{ height: 27, padding: '0 10px', fontSize: 12 }}
                        onClick={() => setWipePolicy((p) => ({ ...p, max_wrong_attempts: cnt }))}
                      >
                        {cnt === null ? t('off') : cnt}
                      </button>
                    );
                  })}
                </div>
              </div>

              <div className="setting-row" style={{ padding: '8px 0' }}>
                <span style={{ fontSize: 12.5, color: 'var(--text-secondary)' }}>
                  {t('duressPassLabel')}
                </span>
                <input
                  type="password"
                  className="field-input"
                  style={{ width: 210, height: 32, fontSize: 12.5 }}
                  value={duressInput}
                  onChange={(e) => setDuressInput(e.target.value)}
                  placeholder={t('duressPassPlaceholder')}
                />
              </div>

              <div style={{ marginTop: 8 }}>
                <div className="nav-section-title" style={{ paddingLeft: 0, marginBottom: 6 }}>
                  {t('wipeTargetsHeading')}
                </div>
                <div style={{ display: 'flex', flexWrap: 'wrap', gap: 6 }}>
                  {wipeTargetLabels.map(({ key, label }) => {
                    const enabled = wipePolicy.on_duress_password[key];
                    return (
                      <button
                        type="button"
                        key={key}
                        className={`wipe-chip ${enabled ? 'active' : ''}`}
                        onClick={() => toggleDuressTarget(key)}
                      >
                        {label}
                      </button>
                    );
                  })}
                </div>
              </div>

              <div style={{ display: 'flex', justifyContent: 'flex-end', marginTop: 10 }}>
                <button
                  type="button"
                  className="btn-primary"
                  style={{ height: 31, fontSize: 12.5 }}
                  onClick={() => void onSaveWipePolicy(wipePolicy, duressInput.trim() || undefined)}
                >
                  {t('saveWipePolicyBtn')}
                </button>
              </div>
            </div>

            <div className="security-block danger-zone" style={{ marginTop: 10 }}>
              <div className="security-block-head" style={{ color: '#cf6b63' }}>
                <AlertTriangle size={14} />
                <span>{t('deleteAccountHeading')}</span>
              </div>
              <p className="security-block-desc">{t('deleteAccountDesc')}</p>

              {deleteMode === 'none' ? (
                <div style={{ display: 'flex', flexWrap: 'wrap', gap: 8 }}>
                  <button
                    type="button"
                    className="btn-ghost"
                    style={{ height: 32, fontSize: 12.5 }}
                    onClick={() => setDeleteMode('local')}
                  >
                    <Trash2 size={13} />
                    <span>{t('deleteLocalBtn')}</span>
                  </button>
                  <button
                    type="button"
                    className="btn-danger"
                    style={{ height: 32, fontSize: 12.5 }}
                    onClick={() => setDeleteMode('everywhere')}
                  >
                    <Trash2 size={13} />
                    <span>{t('deleteEverywhereBtn')}</span>
                  </button>
                </div>
              ) : (
                <div style={{ display: 'flex', flexDirection: 'column', gap: 8 }}>
                  <div style={{ fontSize: 12.5, color: '#e08b84' }}>
                    {deleteMode === 'everywhere' ? t('deleteEverywhereWarn') : t('deleteLocalWarn')}
                  </div>
                  <div style={{ display: 'flex', gap: 8 }}>
                    <input
                      type="password"
                      className="field-input"
                      style={{ height: 34, fontSize: 12.5 }}
                      value={deleteConfirmPass}
                      onChange={(e) => setDeleteConfirmPass(e.target.value)}
                      placeholder={t('confirmDevicePassPlaceholder')}
                    />
                    <button
                      type="button"
                      className="btn-ghost"
                      style={{ height: 34 }}
                      onClick={() => {
                        setDeleteMode('none');
                        setDeleteConfirmPass('');
                      }}
                    >
                      {t('cancel')}
                    </button>
                    <button
                      type="button"
                      className="btn-danger"
                      style={{ height: 34 }}
                      onClick={() => {
                        void onDeleteAccount(deleteMode === 'everywhere', deleteConfirmPass);
                        setDeleteMode('none');
                        setDeleteConfirmPass('');
                      }}
                    >
                      {t('confirm')}
                    </button>
                  </div>
                </div>
              )}
            </div>
          </div>
        )}

        {/* ==================== TAB 3: VAULT & FILES ==================== */}
        {tab === 'vault' && (
          <div className="modal-tab-body" key="vault">
            <div className="nav-section-title" style={{ paddingLeft: 0, marginBottom: 8 }}>
              {t('vaultModeHeading')}
            </div>

            <div style={{ display: 'grid', gridTemplateColumns: '1fr 1fr', gap: 8, marginBottom: 14 }}>
              {vaultModes.map((m) => {
                const active = vaultMode === m.id;
                return (
                  <button
                    type="button"
                    key={m.id}
                    className="selectable-row"
                    style={{
                      padding: '10px 12px',
                      borderColor: active ? 'var(--gold-border)' : 'var(--border)',
                      background: active ? 'var(--gold-soft)' : 'var(--bg-canvas)',
                    }}
                    onClick={() => onChangeVaultMode(m.id)}
                  >
                    <div>
                      <div style={{ fontSize: 13, fontWeight: 500, color: 'var(--text-strong)' }}>
                        {m.label}
                      </div>
                      <div style={{ fontSize: 11.5, color: 'var(--text-muted)', marginTop: 2 }}>
                        {m.desc}
                      </div>
                    </div>
                  </button>
                );
              })}
            </div>

            <div style={{ display: 'flex', gap: 8, marginBottom: 16 }}>
              <button
                type="button"
                className="btn-primary"
                style={{ height: 32, fontSize: 12.5 }}
                disabled={vaultMode === 'off'}
                onClick={onSyncVaultNow}
              >
                <RefreshCw size={13} />
                <span>{t('syncVaultBtn')}</span>
              </button>
              <button
                type="button"
                className="btn-ghost"
                style={{ height: 32, fontSize: 12.5 }}
                onClick={onExportProfileFile}
              >
                <Download size={13} />
                <span>{t('exportProfileBtn')}</span>
              </button>
            </div>

            <div className="setting-row">
              <div>
                <div style={{ fontSize: 13.5, color: 'var(--text-strong)' }}>
                  {t('heavyFilesTitle')}
                </div>
                <div style={{ fontSize: 12, color: 'var(--text-muted)' }}>
                  {t('heavyFilesDesc')}
                </div>
              </div>
              <div style={{ display: 'flex', gap: 6 }}>
                {(
                  [
                    ['ask', t('heavyAsk')],
                    ['p2p', t('heavyDirect')],
                    ['auto', t('heavyAutoNode')],
                  ] as const
                ).map(([key, label]) => (
                  <button
                    type="button"
                    key={key}
                    className={fileStrategy === key ? 'btn-primary' : 'btn-ghost'}
                    style={{ height: 28, padding: '0 10px', fontSize: 12 }}
                    onClick={() => {
                      setFileStrategy(key);
                      onNotify(`${t('toastFilesSetting')} ${label}`);
                    }}
                  >
                    {label}
                  </button>
                ))}
              </div>
            </div>

            <div className="setting-row">
              <div>
                <div style={{ fontSize: 13.5, color: 'var(--text-strong)' }}>
                  {t('autoRelayTitle')}
                </div>
                <div style={{ fontSize: 12, color: 'var(--text-muted)' }}>
                  {t('autoRelayDesc')}
                </div>
              </div>
              <span style={{ fontSize: 12, color: 'var(--gold-hover)' }}>{t('active')}</span>
            </div>
          </div>
        )}

        {/* ==================== TAB 4: ADVANCED & LIVE DAEMON IPC ==================== */}
        {tab === 'advanced' && (
          <div className="modal-tab-body" key="advanced">
            <div className="security-block" style={{ marginBottom: 14 }}>
              <div
                style={{
                  display: 'flex',
                  alignItems: 'center',
                  justifyContent: 'space-between',
                  marginBottom: 8,
                }}
              >
                <div className="security-block-head" style={{ marginBottom: 0 }}>
                  <Plug size={14} color="var(--gold-hover)" />
                  <span>{t('daemonBridgeHeading')}</span>
                </div>
                <span className={`daemon-badge ${daemonStatus === 'connected' ? 'live' : ''}`}>
                  {daemonStatus === 'connected'
                    ? `${t('daemonConnected')} ${daemonDetail ?? ''}`
                    : t('daemonPreview')}
                </span>
              </div>

              <div style={{ display: 'grid', gridTemplateColumns: '1fr 1fr auto', gap: 8 }}>
                <input
                  className="field-input"
                  style={{ height: 32, fontSize: 12 }}
                  value={ipcUrl}
                  onChange={(e) => setIpcUrl(e.target.value)}
                  placeholder="http://127.0.0.1:17890"
                />
                <input
                  type="password"
                  className="field-input"
                  style={{ height: 32, fontSize: 12 }}
                  value={ipcToken}
                  onChange={(e) => setIpcToken(e.target.value)}
                  placeholder={t('daemonTokenPlaceholder')}
                />
                {daemonStatus === 'connected' ? (
                  <button
                    type="button"
                    className="btn-ghost"
                    style={{ height: 32, padding: '0 12px', fontSize: 12 }}
                    onClick={onDisconnectDaemon}
                  >
                    {t('disconnectShort')}
                  </button>
                ) : (
                  <button
                    type="button"
                    className="btn-primary"
                    style={{ height: 32, padding: '0 12px', fontSize: 12 }}
                    disabled={ipcBusy || !ipcUrl.trim() || !ipcToken.trim()}
                    onClick={() => {
                      setIpcBusy(true);
                      void onConnectDaemon({ baseUrl: ipcUrl, token: ipcToken })
                        .catch((err) =>
                          onNotify(err instanceof Error ? err.message : t('daemonNoReplyErr')),
                        )
                        .finally(() => setIpcBusy(false));
                    }}
                  >
                    {ipcBusy ? '…' : t('connectShort')}
                  </button>
                )}
              </div>
            </div>

            <div className="setting-row">
              <div style={{ fontSize: 13, color: 'var(--text-secondary)' }}>
                {t('identityIdLabel')}
              </div>
              <span style={{ fontFamily: 'var(--font-mono)', fontSize: 12, color: 'var(--text-strong)' }}>
                {profile.runeId}
              </span>
            </div>

            {activeGuild && (
              <div className="setting-row">
                <div style={{ fontSize: 13, color: 'var(--text-secondary)' }}>
                  {t('currentEncGroupLabel')}
                </div>
                <span style={{ fontFamily: 'var(--font-mono)', fontSize: 12, color: 'var(--text-strong)' }}>
                  {activeGuild.name} · {t('epochLabel')} #{activeGuild.mlsEpoch} · {activeGuild.primaryNode}
                </span>
              </div>
            )}

            <div className="setting-row">
              <div>
                <div style={{ fontSize: 13.5, color: 'var(--text-strong)' }}>
                  {t('strictPrivateTitle')}
                </div>
                <div style={{ fontSize: 12, color: 'var(--text-muted)' }}>
                  {t('strictPrivateDesc')}
                </div>
              </div>
              <button
                type="button"
                className={strictPrivate ? 'btn-primary' : 'btn-ghost'}
                style={{ height: 28, padding: '0 11px', fontSize: 12 }}
                onClick={() => {
                  setStrictPrivate((v) => !v);
                  onNotify(!strictPrivate ? t('toastStrictOn') : t('toastStrictOff'));
                }}
              >
                {strictPrivate ? t('on') : t('off')}
              </button>
            </div>

            <div style={{ marginTop: 14 }}>
              <div
                style={{
                  display: 'flex',
                  alignItems: 'center',
                  justifyContent: 'space-between',
                  marginBottom: 8,
                }}
              >
                <div className="nav-section-title" style={{ paddingLeft: 0, margin: 0 }}>
                  {t('knownNodesHeading')} ({nodes.length})
                </div>
                {onOpenNodes && (
                  <button
                    type="button"
                    className="btn-ghost"
                    style={{ height: 26, padding: '0 10px', fontSize: 11.5 }}
                    onClick={() => {
                      onClose();
                      onOpenNodes();
                    }}
                  >
                    <Server size={12} />
                    <span>{locale === 'en' ? 'Manage Nodes' : 'Управление нодами'}</span>
                  </button>
                )}
              </div>
              {onAddNodeLink && (
                <div style={{ display: 'flex', gap: 8, marginBottom: 10 }}>
                  <input
                    className="field-input"
                    style={{ height: 32, fontSize: 12, flex: 1 }}
                    value={nodeLinkInput}
                    onChange={(e) => setNodeLinkInput(e.target.value)}
                    placeholder="rune://node/..."
                  />
                  <button
                    type="button"
                    className="btn-primary"
                    style={{ height: 32, padding: '0 12px', fontSize: 12 }}
                    disabled={!nodeLinkInput.trim()}
                    onClick={() => {
                      const v = nodeLinkInput.trim();
                      if (!v) return;
                      void onAddNodeLink(v).then(() => setNodeLinkInput(''));
                    }}
                  >
                    {t('add')}
                  </button>
                </div>
              )}
              <div style={{ display: 'flex', flexDirection: 'column', gap: 6 }}>
                {nodes.map((node) => (
                  <div
                    key={node.id}
                    style={{
                      display: 'flex',
                      alignItems: 'center',
                      justifyContent: 'space-between',
                      padding: '8px 11px',
                      borderRadius: 8,
                      border: '1px solid var(--border)',
                      fontSize: 12,
                    }}
                  >
                    <div>
                      <span style={{ color: 'var(--text-strong)', fontWeight: 500 }}>
                        {node.name}
                      </span>
                      {node.isHome && (
                        <span
                          style={{
                            marginLeft: 6,
                            fontSize: 10,
                            padding: '1px 6px',
                            borderRadius: 9999,
                            border: '1px solid var(--gold-border)',
                            color: 'var(--gold-hover)',
                          }}
                        >
                          {locale === 'en' ? 'Primary' : 'Основная'}
                        </span>
                      )}
                      <span
                        style={{
                          fontFamily: 'var(--font-mono)',
                          color: 'var(--text-muted)',
                          marginLeft: 8,
                        }}
                      >
                        {node.address}
                      </span>
                    </div>
                    <span style={{ fontFamily: 'var(--font-mono)', color: 'var(--text-secondary)' }}>
                      {node.pingMs} {t('msUnit')} · {t('upToWord')} {node.maxBlobMb} {t('mbUnit')} ·{' '}
                      {node.uptime}
                    </span>
                  </div>
                ))}
              </div>
            </div>
          </div>
        )}
      </div>
    </div>
  );
};
