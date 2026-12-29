import React, { useEffect, useMemo, useRef, useState } from 'react';
import {
  AlertTriangle,
  ArrowDownToLine,
  Ban,
  Bell,
  Check,
  Copy,
  Download,
  Fingerprint,
  Globe,
  HardDrive,
  Headphones,
  Image as ImageIcon,
  KeyRound,
  Lock,
  LogOut,
  Music,
  Plug,
  Plus,
  Puzzle,
  QrCode,
  Radio,
  RefreshCw,
  RotateCcw,
  Server,
  Shield,
  ShieldAlert,
  ShieldCheck,
  SlidersHorizontal,
  Smartphone,
  Sparkles,
  Trash2,
  User,
  Volume2,
  X,
} from 'lucide-react';
import {
  DaemonConnectionConfig,
  DaemonConnectionStatus,
  DEFAULT_DAEMON_URL,
  getDesktopBootstrap,
  PluginStatusWire,
} from '../api/daemonClient';
import { Locale, useI18n } from '../i18n';
import { generateGem } from '../runeGen';
import {
  Contact,
  DEFAULT_WIPE_POLICY,
  Guild,
  LocalProfile,
  MediaDeviceSettings,
  NodeDescriptor,
  PresenceStatus,
  PrivacyLevel,
  UpdateProgressState,
  UpdateSettingsState,
  UpdateSourceMode,
  UpdateStatusState,
  UserPrivacySettingsConfig,
  VaultSyncMode,
  WipePolicyConfig,
  WipeTargetConfig,
} from '../types/rune';
import {
  NotificationSettings,
  playNotificationChime,
  requestOsNotificationPermission,
  showOsNotification,
} from '../utils/profileMeta';
import { AvatarCropModal } from './AvatarCropModal';
import { CARVED_RUNES, CarvedRuneGlyph } from './CarvedRunes';
import { PrivacyIcon } from './PrivacyIcon';
import { ProfileCard } from './ProfileCard';
import { RuneCrystal3D } from './RuneCrystal3D';
import { AvatarMark, RunicQrSvg } from './RuneEmblem';
import { VoiceVideoSettingsPanel } from './VoiceVideoSettingsPanel';

export type ProfileSection =
  | 'card'
  | 'rune_qr'
  | 'devices'
  | 'notifications'
  | 'media'
  | 'plugins'
  | 'privacy'
  | 'security'
  | 'vault'
  | 'updates'
  | 'advanced';

interface ProfilePageProps {
  profile: LocalProfile;
  initialSection?: ProfileSection;
  activeGuild: Guild | null;
  nodes: NodeDescriptor[];
  blockedContacts: Contact[];
  advancedMode: boolean;
  privacyModesEnabled: boolean;
  hideIpViaRelay: boolean;
  antiSpyDefault: boolean;
  vaultMode: VaultSyncMode;
  daemonStatus: DaemonConnectionStatus;
  daemonConfig: DaemonConnectionConfig;
  daemonDetail?: string;
  updateSettings: UpdateSettingsState;
  updateStatus: UpdateStatusState | null;
  updateProgress: UpdateProgressState | null;
  updateBusy: 'idle' | 'checking' | 'downloading' | 'applying';
  notificationSettings: NotificationSettings;
  onUpdateNotificationSettings: (patch: Partial<NotificationSettings>) => void;
  mediaSettings: MediaDeviceSettings;
  onUpdateMediaSettings: (patch: Partial<MediaDeviceSettings>) => void;
  plugins: PluginStatusWire[];
  pluginBusyId: string | null;
  onRefreshPlugins: () => Promise<void>;
  onInstallPlugin: (pluginId: string) => Promise<void>;
  onUpdatePlugin: (pluginId: string) => Promise<void>;
  onRemovePlugin: (pluginId: string) => Promise<void>;
  biometricStatus: { supported: boolean; enrolled: boolean; label: string };
  onEnrollBiometric: (password: string) => Promise<{ ok: boolean; error?: string }>;
  onDisableBiometric: () => Promise<void>;
  onToggleAdvancedMode: () => void;
  onTogglePrivacyModes: () => void;
  onToggleHideIpViaRelay: () => void;
  onLockProfile: () => void;
  onClose: () => void;
  onUpdateProfile: (patch: Partial<LocalProfile>) => void;
  onAddDevice: (label: string, runeId: string) => void;
  onRevokeDevice: (deviceId: string) => void;
  onToggleAntiSpyDefault: () => void;
  onUpdatePrivacySettings: (patch: Partial<UserPrivacySettingsConfig>) => void;
  onUnblockContact: (peerId: string) => void;
  onChangeVaultMode: (mode: VaultSyncMode) => void;
  onSyncVaultNow: () => void;
  onExportProfileFile: () => void;
  onConfigureSecretPin: (pin: string) => void;
  onChangeLocalPassword: (oldPass: string, newPass: string) => Promise<void>;
  onSaveWipePolicy: (policy: WipePolicyConfig, duressPassword?: string) => Promise<void>;
  onDeleteAccount: (
    deleteEverywhere: boolean,
    confirmPassword: string,
  ) => Promise<{ ok: boolean; error?: string }>;
  onConnectDaemon: (config: DaemonConnectionConfig) => Promise<void>;
  onDisconnectDaemon: () => void;
  onAddNodeLink?: (link: string) => Promise<void>;
  onRemoveNode?: (nodeId: string) => Promise<void>;
  onOpenNodes?: () => void;
  onSaveUpdateSettings: (next: UpdateSettingsState) => Promise<void>;
  onCheckForUpdates: () => Promise<void>;
  onDownloadUpdate: () => Promise<void>;
  onApplyUpdate: () => Promise<void>;
  onNotify: (msg: string) => void;
}

const LEVELS: PrivacyLevel[] = ['common', 'shadow', 'secret', 'super_secret'];

export const ProfilePage: React.FC<ProfilePageProps> = ({
  profile,
  initialSection = 'card',
  activeGuild,
  nodes,
  blockedContacts,
  advancedMode,
  privacyModesEnabled,
  hideIpViaRelay,
  antiSpyDefault,
  vaultMode,
  daemonStatus,
  daemonConfig,
  daemonDetail,
  updateSettings,
  updateStatus,
  updateProgress,
  updateBusy,
  notificationSettings,
  onUpdateNotificationSettings,
  mediaSettings,
  onUpdateMediaSettings,
  plugins,
  pluginBusyId,
  onRefreshPlugins,
  onInstallPlugin,
  onUpdatePlugin,
  onRemovePlugin,
  biometricStatus,
  onEnrollBiometric,
  onDisableBiometric,
  onToggleAdvancedMode,
  onTogglePrivacyModes,
  onToggleHideIpViaRelay,
  onLockProfile,
  onClose,
  onUpdateProfile,
  onAddDevice,
  onRevokeDevice,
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
  onRemoveNode,
  onOpenNodes,
  onSaveUpdateSettings,
  onCheckForUpdates,
  onDownloadUpdate,
  onApplyUpdate,
  onNotify,
}) => {
  const { locale, setLocale, t, statusLabel, privacyMeta } = useI18n();
  const [section, setSection] = useState<ProfileSection>(initialSection);
  const [selectedSlot, setSelectedSlot] = useState<number>(0);
  const [forgedSlot, setForgedSlot] = useState<number | null>(null);
  const [copiedKey, setCopiedKey] = useState<'personal' | 'device' | null>(null);
  const [showPairQr, setShowPairQr] = useState(false);
  const [newDeviceLabel, setNewDeviceLabel] = useState('');
  const [relicView, setRelicView] = useState<'3d' | 'qr'>('3d');
  const [cropAvatarFile, setCropAvatarFile] = useState<File | null>(null);
  const avatarInputRef = useRef<HTMLInputElement | null>(null);
  const contentScrollRef = useRef<HTMLDivElement | null>(null);

  useEffect(() => {
    contentScrollRef.current?.scrollTo({ top: 0 });
    // Automatic background sync/check whenever user opens Updates, Plugins, or Vault — no manual buttons needed!
    if (section === 'updates' && updateSettings.mode !== 'disabled' && updateBusy === 'idle') {
      void onCheckForUpdates();
    } else if (section === 'plugins') {
      void onRefreshPlugins();
    } else if (section === 'vault' && vaultMode !== 'off') {
      onSyncVaultNow();
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [section]);

  // Settings state (unified inside Profile)
  const CANARY_MANIFEST_URL =
    'https://github.com/CbIRNik/rune/releases/download/canary/canary.json';
  const isCanaryChannel =
    (updateSettings.customManifestUrl ?? '').trim() === CANARY_MANIFEST_URL;
  const [customManifestInput, setCustomManifestInput] = useState(
    updateSettings.customManifestUrl ?? '',
  );
  const currentAppVersion =
    updateStatus?.currentVersion ?? getDesktopBootstrap()?.appVersion ?? '0.1.26';
  const [nodeLinkInput, setNodeLinkInput] = useState('');
  const [secretPin, setSecretPin] = useState('');
  const [oldPass, setOldPass] = useState('');
  const [newPass, setNewPass] = useState('');
  const [bioPass, setBioPass] = useState('');
  const [bioBusy, setBioBusy] = useState(false);
  const [bioError, setBioError] = useState<string | null>(null);
  const [wipePolicy, setWipePolicy] = useState<WipePolicyConfig>(
    profile.wipePolicy ?? DEFAULT_WIPE_POLICY,
  );
  const [duressInput, setDuressInput] = useState(profile.duressPassword ?? '');
  const [deleteMode, setDeleteMode] = useState<'none' | 'local' | 'everywhere'>('none');
  const [deleteConfirmPass, setDeleteConfirmPass] = useState('');
  const [deletingAccount, setDeletingAccount] = useState(false);
  const [deleteAccountError, setDeleteAccountError] = useState<string | null>(null);
  const [ipcUrl, setIpcUrl] = useState(daemonConfig.baseUrl || DEFAULT_DAEMON_URL);
  const [ipcToken, setIpcToken] = useState(daemonConfig.token);
  const [ipcBusy, setIpcBusy] = useState(false);

  const personalGem = useMemo(() => generateGem(profile.runeId), [profile.runeId]);
  const contactLink = profile.contactRuneLink || `rune://user/${profile.runeId}`;

  const statuses: Array<{ key: PresenceStatus; label: string }> = [
    { key: 'online', label: statusLabel.online },
    { key: 'idle', label: statusLabel.idle },
    { key: 'dnd', label: statusLabel.dnd },
    { key: 'offline', label: t('statusInvisible') },
  ];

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

  useEffect(() => {
    if (!advancedMode && (section === 'vault' || section === 'advanced')) {
      setSection('privacy');
    }
  }, [advancedMode, section]);

  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === 'Escape') onClose();
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, [onClose]);

  const handleSwitchLocale = (next: Locale) => {
    setLocale(next);
    onNotify(next === 'en' ? 'Interface language: English' : 'Язык интерфейса: Русский');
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

  const navBtn = (
    id: ProfileSection,
    label: string,
    icon: React.ReactNode,
    badge?: React.ReactNode,
  ) => (
    <button
      type="button"
      className={`nav-row ${section === id ? 'active' : ''}`}
      onClick={() => setSection(id)}
    >
      {section === id && (
        <span className="nav-row-accent" style={{ backgroundColor: 'var(--gold)' }} />
      )}
      <span className="nav-row-icon">{icon}</span>
      <span className="nav-row-label">{label}</span>
      {badge}
    </button>
  );

  return (
    <div className="profile-page-overlay" role="dialog" aria-modal="true" aria-label={t('profileAria')}>
      <div className="profile-page-layout">
        <div className="profile-mobile-header">
          <span className="profile-mobile-header-title">
            {locale === 'en' ? 'Profile & Settings' : 'Профиль и настройки'}
          </span>
          <div style={{ display: 'flex', alignItems: 'center', gap: 6 }}>
            <button
              type="button"
              className="icon-btn"
              onClick={() => {
                onClose();
                onLockProfile();
              }}
              title={locale === 'en' ? 'Sign out' : 'Выйти из профиля'}
              aria-label={locale === 'en' ? 'Sign out' : 'Выйти из профиля'}
            >
              <LogOut size={17} />
            </button>
            <button
              type="button"
              className="icon-btn"
              onClick={onClose}
              aria-label={t('closeProfileAria')}
            >
              <X size={18} />
            </button>
          </div>
        </div>
        <nav className="profile-page-nav">
          <div className="nav-section-title" style={{ paddingLeft: 10, marginBottom: 8 }}>
            {t('myProfileHeading')}
          </div>

          {navBtn('card', t('navProfile'), <User size={14} />)}
          {navBtn('rune_qr', t('navPersonalRune'), <QrCode size={14} />)}
          {navBtn(
            'devices',
            t('navDevices'),
            <Smartphone size={14} />,
            <span className="nav-unread" style={{ color: 'var(--text-muted)' }}>
              {profile.devices.length}
            </span>,
          )}

          <div
            className="nav-section-title"
            style={{ paddingLeft: 10, marginTop: 18, marginBottom: 8 }}
          >
            {t('settingsTitle')}
          </div>

          {navBtn(
            'notifications',
            locale === 'en' ? 'Notifications' : 'Уведомления',
            <Bell size={14} />,
          )}
          {navBtn(
            'media',
            locale === 'en' ? 'Voice & Video' : 'Голос и видео',
            <Headphones size={14} />,
          )}
          {navBtn(
            'plugins',
            locale === 'en' ? 'Plugins' : 'Плагины',
            <Puzzle size={14} />,
            plugins.some((p) => p.installed) ? (
              <span className="nav-unread" style={{ color: 'var(--gold-hover)' }}>
                {plugins.filter((p) => p.installed).length}
              </span>
            ) : undefined,
          )}
          {navBtn('privacy', t('tabPrivacy'), <Lock size={14} />)}
          {navBtn(
            'security',
            locale === 'en' ? 'Account & Security' : 'Аккаунт и выход',
            <Shield size={14} />,
          )}
          {advancedMode && navBtn('vault', t('tabVault'), <HardDrive size={14} />)}
          {navBtn(
            'updates',
            locale === 'en' ? 'Updates' : 'Обновления',
            <ShieldCheck size={14} />,
            updateStatus?.updateAvailable ? (
              <span
                style={{
                  width: 6,
                  height: 6,
                  borderRadius: 9999,
                  background: 'var(--gold-hover)',
                  marginLeft: 'auto',
                }}
              />
            ) : undefined,
          )}
          {advancedMode && navBtn('advanced', t('tabAdvanced'), <SlidersHorizontal size={14} />)}

          <div className="profile-nav-footer">
            <button
              type="button"
              className="profile-signout-nav-btn"
              onClick={() => {
                onClose();
                onLockProfile();
              }}
            >
              <LogOut size={14} />
              <span>{locale === 'en' ? 'Sign out' : 'Выйти из профиля'}</span>
            </button>
            <span style={{ fontSize: 11, color: 'var(--text-faint)', fontFamily: 'var(--font-mono)', paddingLeft: 10 }}>
              Rune v{currentAppVersion}
            </span>
          </div>
        </nav>

        <div className="profile-page-content" ref={contentScrollRef}>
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

          {/* ==================== PROFILE: CARD ==================== */}
          {section === 'card' && (
            <div className="profile-section-view" key="card">
              <h1 className="profile-page-heading">{t('navProfile')}</h1>
              <p className="profile-page-lead">{t('profileLead')}</p>

              <div className="profile-editor-grid">
                <div className="profile-editor-col">
                  <input
                    ref={avatarInputRef}
                    type="file"
                    accept="image/*"
                    style={{ display: 'none' }}
                    onChange={(e) => {
                      const f = e.target.files?.[0];
                      if (f) {
                        setCropAvatarFile(f);
                      }
                      e.target.value = '';
                    }}
                  />

                  <div className="editor-field">
                    <label className="nav-section-title" style={{ paddingLeft: 2 }}>
                      {locale === 'en' ? 'Avatar (3D Rune fallback)' : 'Аватар (по умолчанию — ваша руна)'}
                    </label>
                    <div style={{ display: 'flex', alignItems: 'center', gap: 12 }}>
                      <AvatarMark
                        name={profile.displayName || t('unnamedUser')}
                        crystalSeed={profile.runeId}
                        avatarUrl={profile.avatarUrl}
                        size={48}
                        ringColor="rgba(160, 132, 71, 0.45)"
                      />
                      <div style={{ display: 'flex', gap: 8, flexWrap: 'wrap' }}>
                        <button
                          type="button"
                          className="btn-ghost"
                          style={{ height: 32, fontSize: 12 }}
                          onClick={() => avatarInputRef.current?.click()}
                        >
                          <ImageIcon size={13} />
                          <span>{locale === 'en' ? 'Upload avatar' : 'Загрузить фото'}</span>
                        </button>
                        {profile.avatarUrl && (
                          <button
                            type="button"
                            className="btn-ghost"
                            style={{ height: 32, fontSize: 12 }}
                            onClick={() => {
                              onUpdateProfile({ avatarUrl: undefined });
                              onNotify(
                                locale === 'en'
                                  ? 'Avatar reset to personal Rune'
                                  : 'Аватар сброшен на личную руну',
                              );
                            }}
                          >
                            <Trash2 size={13} />
                            <span>{locale === 'en' ? 'Use Rune' : 'Вернуть руну'}</span>
                          </button>
                        )}
                      </div>
                    </div>
                  </div>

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
                      <span className="rune-forge-head-title">
                        <Smartphone size={13.5} color="var(--gold)" style={{ flexShrink: 0 }} />
                        <span>
                          {locale === 'en' ? 'Devices' : 'Устройства'} ({profile.devices.length} / 5)
                        </span>
                      </span>
                      <button
                        type="button"
                        className="lock-link-btn rune-forge-head-add"
                        onClick={() => setSection('devices')}
                      >
                        <Plus size={12} />
                        <span>{locale === 'en' ? 'Add' : 'Добавить'}</span>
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
                            <CarvedRuneGlyph deviceSeed={dev.id} size={22} glowing />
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

                    <div
                      style={{
                        marginTop: 10,
                        paddingTop: 9,
                        borderTop: '1px solid var(--border-subtle)',
                        fontSize: 11.5,
                        color: 'var(--text-muted)',
                        lineHeight: 1.45,
                      }}
                    >
                      {locale === 'en'
                        ? 'Each paired device automatically receives a unique cryptographic Device Rune derived from its hardware key. Profile updates sync to friends automatically.'
                        : 'Для каждого привязанного устройства руна генерируется автоматически. Изменения профиля синхронизируются с друзьями автоматически.'}
                    </div>
                  </div>
                </div>

                <div className="profile-preview-col">
                  <ProfileCard
                    displayName={profile.displayName || t('unnamedUser')}
                    title={profile.title}
                    bio={profile.bio}
                    avatarUrl={profile.avatarUrl}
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

          {/* ==================== PROFILE: PERSONAL RUNE ==================== */}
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
                        cameraDistance={10.6}
                        minDistance={8.6}
                        interactive
                        ariaLabel={`${t('crystalPersonalRelicTag')} — ${profile.displayName}`}
                      />
                    </div>
                  ) : (
                    <div className="crystal-qr-viewport">
                      <RunicQrSvg
                        value={contactLink}
                        size={264}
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
                    <span className="mono-copy-text">{contactLink}</span>
                    <button
                      type="button"
                      className="btn-primary"
                      style={{ height: 30, padding: '0 13px', fontSize: 12 }}
                      onClick={() => handleCopy('personal', contactLink)}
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

          {/* ==================== PROFILE: DEVICES ==================== */}
          {section === 'devices' && (
            <div className="profile-section-view" key="devices">
              <h1 className="profile-page-heading">{t('deviceRunesTitle')}</h1>
              <p className="profile-page-lead">{t('devicesLead')}</p>

              <div style={{ maxWidth: 560, display: 'flex', flexDirection: 'column', gap: 10 }}>
                {profile.devices.map((dev) => (
                  <div key={dev.id} className="device-row-card">
                    <div className="device-row-left">
                      <div className="device-rune-badge">
                        <CarvedRuneGlyph deviceSeed={dev.id} size={24} glowing />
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
                        style={{ height: 30, padding: '0 11px', fontSize: 12, whiteSpace: 'nowrap', flexShrink: 0 }}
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
                    <div className="device-pair-row">
                      <input
                        className="field-input"
                        style={{ height: 32, fontSize: 12.5, flex: 1, minWidth: 0 }}
                        value={newDeviceLabel}
                        onChange={(e) => setNewDeviceLabel(e.target.value)}
                        placeholder={t('newDevicePlaceholder')}
                      />
                      <div style={{ display: 'flex', gap: 8, flexShrink: 0 }}>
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
                  </div>
                )}
              </div>
            </div>
          )}

          {/* ==================== SETTINGS: NOTIFICATIONS ==================== */}
          {section === 'notifications' && (
            <div className="profile-section-view" key="notifications" style={{ maxWidth: 640 }}>
              <h1 className="profile-page-heading">
                {locale === 'en' ? 'Notifications' : 'Уведомления'}
              </h1>
              <p className="profile-page-lead">
                {locale === 'en'
                  ? 'Configure sound chimes and desktop alerts for friend messages, whispers, and incoming calls.'
                  : 'Настройте звуковые и системные уведомления о сообщениях от друзей, шёпотах и входящих звонках.'}
              </p>

              <div className="setting-row" style={{ paddingTop: 0 }}>
                <div>
                  <div style={{ fontSize: 13.5, fontWeight: 500, color: 'var(--text-strong)' }}>
                    {locale === 'en' ? 'Enable notifications' : 'Включить уведомления'}
                  </div>
                  <div style={{ fontSize: 12, color: 'var(--text-muted)' }}>
                    {locale === 'en'
                      ? 'Master switch for all alerts and chimes'
                      : 'Общий переключатель всех уведомлений и звуков'}
                  </div>
                </div>
                <button
                  type="button"
                  className={notificationSettings.enabled ? 'btn-primary' : 'btn-ghost'}
                  style={{ height: 28, fontSize: 12 }}
                  onClick={() =>
                    onUpdateNotificationSettings({ enabled: !notificationSettings.enabled })
                  }
                >
                  {notificationSettings.enabled ? t('on') : t('off')}
                </button>
              </div>

              <div className="setting-row">
                <div>
                  <div style={{ fontSize: 13, color: 'var(--text-strong)' }}>
                    {locale === 'en' ? 'Direct messages from friends' : 'Личные сообщения от друзей'}
                  </div>
                  <div style={{ fontSize: 11.8, color: 'var(--text-muted)' }}>
                    {locale === 'en'
                      ? 'Notify on new Common, Shadow, Secret, and Ephemeral DMs'
                      : 'Оповещать о новых сообщениях в ЛС (без раскрытия текста секретных чатов)'}
                  </div>
                </div>
                <button
                  type="button"
                  className={notificationSettings.dmMessages ? 'btn-primary' : 'btn-ghost'}
                  style={{ height: 28, fontSize: 12 }}
                  disabled={!notificationSettings.enabled}
                  onClick={() =>
                    onUpdateNotificationSettings({ dmMessages: !notificationSettings.dmMessages })
                  }
                >
                  {notificationSettings.dmMessages ? t('on') : t('off')}
                </button>
              </div>

              <div className="setting-row">
                <div>
                  <div style={{ fontSize: 13, color: 'var(--text-strong)' }}>
                    {locale === 'en' ? 'Mentions & Whispers (/w)' : 'Упоминания и шёпоты (/w)'}
                  </div>
                  <div style={{ fontSize: 11.8, color: 'var(--text-muted)' }}>
                    {locale === 'en'
                      ? 'Notify when someone whispers to you or mentions you in a guild/group'
                      : 'Оповещать, когда вам шепчут через /w или упоминают в гильдии или группе'}
                  </div>
                </div>
                <button
                  type="button"
                  className={notificationSettings.whispersAndMentions ? 'btn-primary' : 'btn-ghost'}
                  style={{ height: 28, fontSize: 12 }}
                  disabled={!notificationSettings.enabled}
                  onClick={() =>
                    onUpdateNotificationSettings({
                      whispersAndMentions: !notificationSettings.whispersAndMentions,
                    })
                  }
                >
                  {notificationSettings.whispersAndMentions ? t('on') : t('off')}
                </button>
              </div>

              <div className="setting-row">
                <div>
                  <div style={{ fontSize: 13, color: 'var(--text-strong)' }}>
                    {locale === 'en' ? 'All guild & group messages' : 'Все сообщения в гильдиях и группах'}
                  </div>
                  <div style={{ fontSize: 11.8, color: 'var(--text-muted)' }}>
                    {locale === 'en'
                      ? 'Alert on every message in active guilds, not just mentions'
                      : 'Уведомлять о каждом новом сообщении, а не только об упоминаниях'}
                  </div>
                </div>
                <button
                  type="button"
                  className={notificationSettings.guildMessages ? 'btn-primary' : 'btn-ghost'}
                  style={{ height: 28, fontSize: 12 }}
                  disabled={!notificationSettings.enabled}
                  onClick={() =>
                    onUpdateNotificationSettings({
                      guildMessages: !notificationSettings.guildMessages,
                    })
                  }
                >
                  {notificationSettings.guildMessages ? t('on') : t('off')}
                </button>
              </div>

              <div className="setting-row">
                <div>
                  <div style={{ fontSize: 13, color: 'var(--text-strong)' }}>
                    {locale === 'en' ? 'Incoming call invites' : 'Приглашения в звонки'}
                  </div>
                  <div style={{ fontSize: 11.8, color: 'var(--text-muted)' }}>
                    {locale === 'en'
                      ? 'Show banner and chime when invited to a voice room or call'
                      : 'Показывать баннер и звук, когда друг зовёт в голосовой канал или звонок'}
                  </div>
                </div>
                <button
                  type="button"
                  className={notificationSettings.incomingCalls ? 'btn-primary' : 'btn-ghost'}
                  style={{ height: 28, fontSize: 12 }}
                  disabled={!notificationSettings.enabled}
                  onClick={() =>
                    onUpdateNotificationSettings({
                      incomingCalls: !notificationSettings.incomingCalls,
                    })
                  }
                >
                  {notificationSettings.incomingCalls ? t('on') : t('off')}
                </button>
              </div>

              <div className="setting-row">
                <div>
                  <div style={{ fontSize: 13, color: 'var(--text-strong)' }}>
                    {locale === 'en' ? 'Sound chime' : 'Звуковой сигнал'}
                  </div>
                  <div style={{ fontSize: 11.8, color: 'var(--text-muted)' }}>
                    {locale === 'en'
                      ? 'Subtle acoustic chime on incoming messages and calls'
                      : 'Мягкий звуковой сигнал при входящих сообщениях и звонках'}
                  </div>
                </div>
                <button
                  type="button"
                  className={notificationSettings.soundEnabled ? 'btn-primary' : 'btn-ghost'}
                  style={{ height: 28, fontSize: 12 }}
                  disabled={!notificationSettings.enabled}
                  onClick={() =>
                    onUpdateNotificationSettings({
                      soundEnabled: !notificationSettings.soundEnabled,
                    })
                  }
                >
                  {notificationSettings.soundEnabled ? t('on') : t('off')}
                </button>
              </div>

              <div className="setting-row">
                <div>
                  <div style={{ fontSize: 13, color: 'var(--text-strong)' }}>
                    {locale === 'en' ? 'System desktop banners' : 'Системные уведомления ОС'}
                  </div>
                  <div style={{ fontSize: 11.8, color: 'var(--text-muted)' }}>
                    {locale === 'en'
                      ? 'Show OS notification when window is unfocused'
                      : 'Показывать системное уведомление, когда окно свёрнуто'}
                  </div>
                </div>
                <button
                  type="button"
                  className={notificationSettings.desktopNotifications ? 'btn-primary' : 'btn-ghost'}
                  style={{ height: 28, fontSize: 12 }}
                  disabled={!notificationSettings.enabled}
                  onClick={() => {
                    const next = !notificationSettings.desktopNotifications;
                    if (next) {
                      void requestOsNotificationPermission();
                    }
                    onUpdateNotificationSettings({ desktopNotifications: next });
                  }}
                >
                  {notificationSettings.desktopNotifications ? t('on') : t('off')}
                </button>
              </div>

              <div style={{ marginTop: 16 }}>
                <button
                  type="button"
                  className="btn-ghost"
                  style={{ height: 32, fontSize: 12 }}
                  onClick={() => {
                    if (notificationSettings.soundEnabled) playNotificationChime('message');
                    if (notificationSettings.desktopNotifications) {
                      void requestOsNotificationPermission().then((ok) => {
                        if (ok) {
                          showOsNotification(
                            'Rune',
                            locale === 'en'
                              ? 'Notifications are configured and working'
                              : 'Уведомления настроены и работают',
                          );
                        }
                      });
                    }
                    onNotify(
                      locale === 'en' ? 'Test notification sent' : 'Тестовое уведомление отправлено',
                    );
                  }}
                >
                  <Volume2 size={13} color="var(--gold-hover)" />
                  <span>{locale === 'en' ? 'Test notification' : 'Проверить звук и уведомление'}</span>
                </button>
              </div>
            </div>
          )}

          {/* ==================== SETTINGS: VOICE & VIDEO ==================== */}
          {section === 'media' && (
            <VoiceVideoSettingsPanel
              settings={mediaSettings}
              advancedMode={advancedMode}
              onChange={onUpdateMediaSettings}
              onNotify={onNotify}
            />
          )}

          {/* ==================== SETTINGS: PRIVACY & LANGUAGE ==================== */}
          {section === 'privacy' && (
            <div className="profile-section-view" key="privacy" style={{ maxWidth: 680 }}>
              <h1 className="profile-page-heading">{t('tabPrivacy')}</h1>
              <p className="profile-page-lead">
                {locale === 'en'
                  ? 'Language, auto-lock, read receipts, and optional multi-tier chat privacy modes.'
                  : 'Язык интерфейса, автоблокировка, уведомления о прочтении и режимы приватности чатов.'}
              </p>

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

              <div className="setting-row">
                <div style={{ paddingRight: 12 }}>
                  <div style={{ fontSize: 13.5, fontWeight: 500, color: 'var(--text-strong)' }}>
                    {locale === 'en' ? 'Advanced Mode' : 'Расширенный режим'}
                  </div>
                  <div style={{ fontSize: 11.8, color: 'var(--text-muted)', marginTop: 2 }}>
                    {locale === 'en'
                      ? 'Shows manual node management, vault replication, multi-tier privacy modes, duress wipe, and P2P update mirrors.'
                      : 'Открывает тонкие настройки: ручное управление нодами, сейф, режимы приватности (Shadow/Secret), экстренный пароль и P2P-каналы обновлений.'}
                  </div>
                </div>
                <button
                  type="button"
                  className={advancedMode ? 'btn-primary' : 'btn-ghost'}
                  style={{ height: 30, fontSize: 12, flexShrink: 0 }}
                  onClick={onToggleAdvancedMode}
                >
                  {advancedMode ? t('on') : t('off')}
                </button>
              </div>

              <div className="setting-row">
                <div style={{ paddingRight: 12 }}>
                  <div style={{ fontSize: 13.5, fontWeight: 500, color: 'var(--text-strong)' }}>
                    {locale === 'en' ? 'Hide IP Address (Relay via Nodes)' : 'Защита IP (через ноды, без прямого P2P)'}
                  </div>
                  <div style={{ fontSize: 11.8, color: 'var(--text-muted)', marginTop: 2 }}>
                    {locale === 'en'
                      ? 'On by default: blocks direct iroh QUIC IP exchange and routes all E2EE chats & signaling through RAM-only node relays so peers never see your real IP. For voice calls, configure a TURN relay in Voice & Video.'
                      : 'Включено по умолчанию: отключает прямой обмен IP-адресами iroh QUIC и направляет все E2EE-чаты и сигналинг строго через RAM-релеи нод, чтобы собеседники не видели ваш IP. Для звонков можно дополнительно включить TURN в «Голос и видео».'}
                  </div>
                </div>
                <button
                  type="button"
                  className={hideIpViaRelay ? 'btn-primary' : 'btn-ghost'}
                  style={{ height: 30, fontSize: 12, flexShrink: 0 }}
                  onClick={onToggleHideIpViaRelay}
                >
                  {hideIpViaRelay ? t('on') : t('off')}
                </button>
              </div>

              {privacyModesEnabled && (
                <>
                  <div className="setting-row">
                    <div style={{ paddingRight: 12 }}>
                      <div style={{ fontSize: 13.5, fontWeight: 500, color: 'var(--text-strong)' }}>
                        {locale === 'en' ? 'Chat Privacy Modes' : 'Режимы приватности'}
                      </div>
                      <div style={{ fontSize: 11.8, color: 'var(--text-muted)', marginTop: 2 }}>
                        {locale === 'en'
                          ? 'Off by default (1 Common E2EE chat per friend, like Discord). When on, Shadow/Secret/Ephemeral chats activate selectively only with friends who also enabled privacy modes.'
                          : 'По умолчанию выключены (1 общий E2EE-чат на друга, как в Discord). Когда включены — действуют выборочно только с теми собеседниками, у кого режимы приватности тоже включены.'}
                      </div>
                    </div>
                    <button
                      type="button"
                      className={privacyModesEnabled ? 'btn-primary' : 'btn-ghost'}
                      style={{ height: 30, fontSize: 12, flexShrink: 0 }}
                      onClick={onTogglePrivacyModes}
                    >
                      {privacyModesEnabled ? t('on') : t('off')}
                    </button>
                  </div>

                  <div className="nav-section-title" style={{ paddingLeft: 0, marginTop: 14, marginBottom: 8 }}>
                    {t('privacyLevelsHeading')}
                  </div>

                  <div className="profile-2col-grid" style={{ display: 'grid', gridTemplateColumns: '1fr 1fr', gap: 8, marginBottom: 12 }}>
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
                </>
              )}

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

              {privacyModesEnabled && (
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
              )}

              {blockedContacts.length > 0 && (
                <div style={{ marginTop: 14 }}>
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

          {/* ==================== SETTINGS: ACCOUNT, SESSION & SECURITY ==================== */}
          {section === 'security' && (
            <div className="profile-section-view" key="security" style={{ maxWidth: 680 }}>
              <h1 className="profile-page-heading">
                {locale === 'en' ? 'Account & Security' : 'Аккаунт, выход и безопасность'}
              </h1>
              <p className="profile-page-lead">
                {locale === 'en'
                  ? 'Manage your local device password, sign out of this profile, or permanently delete your account.'
                  : 'Управление паролем устройства, выход из профиля и удаление аккаунта.'}
              </p>

              <div className="security-block">
                <div className="security-block-head">
                  <KeyRound size={14} color="var(--gold-hover)" />
                  <span>{t('localPassHeading')}</span>
                </div>
                <p className="security-block-desc">{t('localPassDesc')}</p>
                <div className="security-inline-grid">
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

              {biometricStatus.supported && (
                <div className="security-block" style={{ marginTop: 12 }}>
                  <div
                    style={{
                      display: 'flex',
                      alignItems: 'center',
                      justifyContent: 'space-between',
                      gap: 10,
                    }}
                  >
                    <div className="security-block-head" style={{ marginBottom: 0 }}>
                      <Fingerprint size={15} color="var(--gold-hover)" />
                      <span>{biometricStatus.label}</span>
                    </div>
                    <span
                      className={`daemon-badge ${biometricStatus.enrolled ? 'live' : ''}`}
                      style={{ fontSize: 11 }}
                    >
                      {biometricStatus.enrolled
                        ? locale === 'en'
                          ? 'Active'
                          : 'Включено'
                        : locale === 'en'
                          ? 'Off'
                          : 'Выключено'}
                    </span>
                  </div>
                  <p className="security-block-desc" style={{ marginTop: 6 }}>
                    {locale === 'en'
                      ? `Unlock this profile using ${biometricStatus.label}. Your device password is stored strictly in hardware-backed system storage (Keychain / Android Keystore) and never enters JS.`
                      : `Разблокировка этого профиля через ${biometricStatus.label}. Пароль устройства хранится в защищённом системном хранилище (Keychain / Android Keystore) и не передаётся в интерфейс.`}
                  </p>
                  {biometricStatus.enrolled ? (
                    <button
                      type="button"
                      className="btn-ghost"
                      style={{ height: 34, padding: '0 14px', fontSize: 12.5 }}
                      disabled={bioBusy}
                      onClick={() => {
                        setBioBusy(true);
                        setBioError(null);
                        void onDisableBiometric().finally(() => setBioBusy(false));
                      }}
                    >
                      <span>
                        {locale === 'en'
                          ? `Disable ${biometricStatus.label}`
                          : `Отключить ${biometricStatus.label}`}
                      </span>
                    </button>
                  ) : (
                    <div style={{ display: 'flex', flexDirection: 'column', gap: 8 }}>
                      <div style={{ display: 'flex', gap: 8, flexWrap: 'wrap' }}>
                        <input
                          type="password"
                          className="field-input"
                          style={{ height: 34, fontSize: 12.5, flex: 1, minWidth: 180 }}
                          value={bioPass}
                          onChange={(e) => {
                            setBioPass(e.target.value);
                            setBioError(null);
                          }}
                          placeholder={t('confirmDevicePassPlaceholder')}
                        />
                        <button
                          type="button"
                          className="btn-primary"
                          style={{ height: 34, padding: '0 14px', fontSize: 12.5 }}
                          disabled={bioBusy || !bioPass.trim()}
                          onClick={() => {
                            setBioBusy(true);
                            setBioError(null);
                            void onEnrollBiometric(bioPass)
                              .then((res) => {
                                if (res.ok) setBioPass('');
                                else setBioError(res.error ?? 'Failed');
                              })
                              .finally(() => setBioBusy(false));
                          }}
                        >
                          <Fingerprint size={13.5} />
                          <span>
                            {bioBusy
                              ? '…'
                              : locale === 'en'
                                ? `Enable ${biometricStatus.label}`
                                : `Включить ${biometricStatus.label}`}
                          </span>
                        </button>
                      </div>
                      {bioError && (
                        <div style={{ fontSize: 12, color: '#e08b84' }}>{bioError}</div>
                      )}
                    </div>
                  )}
                </div>
              )}

              {advancedMode && (
                <div className="security-block" style={{ marginTop: 12 }}>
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
              )}

              <div className="nav-section-title" style={{ paddingLeft: 0, marginTop: 22, marginBottom: 10 }}>
                {locale === 'en' ? 'SESSION & SIGN OUT' : 'СЕССИЯ И ВЫХОД ИЗ ПРОФИЛЯ'}
              </div>

              <div className="security-block session-exit-block">
                <div className="security-block-head" style={{ color: 'var(--gold-hover)' }}>
                  <LogOut size={15} />
                  <span>{locale === 'en' ? 'Sign out of profile' : 'Выйти из профиля'}</span>
                </div>
                <p className="security-block-desc">
                  {locale === 'en'
                    ? 'Locks this profile and returns to the profile switcher. Your encrypted chats and keys stay safely stored on this device.'
                    : 'Блокирует текущую сессию и возвращает на экран выбора профилей. Все зашифрованные данные сохраняются на этом устройстве.'}
                </p>
                <button
                  type="button"
                  className="btn-ghost"
                  style={{ height: 36, padding: '0 16px', fontSize: 13, borderColor: 'var(--gold-border)', color: 'var(--gold-hover)' }}
                  onClick={() => {
                    onClose();
                    onLockProfile();
                  }}
                >
                  <LogOut size={14} />
                  <span>{locale === 'en' ? 'Sign out & switch profile' : 'Выйти из профиля'}</span>
                </button>
              </div>

              <div className="nav-section-title" style={{ paddingLeft: 0, marginTop: 22, marginBottom: 10, color: '#cf6b63' }}>
                {locale === 'en' ? 'DANGER ZONE — ACCOUNT DELETION' : 'ОПАСНАЯ ЗОНА — УДАЛЕНИЕ АККАУНТА'}
              </div>

              <div className="security-block danger-zone">
                <div className="security-block-head" style={{ color: '#e07c74' }}>
                  <AlertTriangle size={15} />
                  <span>{t('deleteAccountHeading')}</span>
                </div>
                <p className="security-block-desc">
                  {locale === 'en'
                    ? 'To remove a profile only from this device, you can also click the trash icon on the login screen. Permanent deletion destroys the account across all devices and nodes.'
                    : 'Локально убрать профиль с этого устройства можно на экране входа (кнопка корзины рядом с профилем). Глобальное удаление навсегда стирает аккаунт на всех устройствах и нодах.'}
                </p>

                {deleteMode === 'none' ? (
                  <div style={{ display: 'flex', flexWrap: 'wrap', gap: 10 }}>
                    <button
                      type="button"
                      className="btn-danger"
                      style={{ height: 36, padding: '0 14px', fontSize: 13 }}
                      onClick={() => {
                        setDeleteAccountError(null);
                        setDeleteMode('everywhere');
                      }}
                    >
                      <Trash2 size={14} />
                      <span>{t('deleteEverywhereBtn')}</span>
                    </button>
                    <button
                      type="button"
                      className="btn-ghost"
                      style={{ height: 36, padding: '0 14px', fontSize: 13 }}
                      onClick={() => {
                        setDeleteAccountError(null);
                        setDeleteMode('local');
                      }}
                    >
                      <Trash2 size={14} />
                      <span>{t('deleteLocalBtn')}</span>
                    </button>
                  </div>
                ) : (
                  <div style={{ display: 'flex', flexDirection: 'column', gap: 10 }}>
                    <div style={{ fontSize: 12.8, color: '#e08b84', lineHeight: 1.45 }}>
                      {deleteMode === 'everywhere' ? t('deleteEverywhereWarn') : t('deleteLocalWarn')}
                    </div>
                    {deleteAccountError && (
                      <div
                        style={{
                          fontSize: 12.5,
                          color: '#ff8a80',
                          background: 'rgba(181, 80, 74, 0.14)',
                          border: '1px solid rgba(181, 80, 74, 0.35)',
                          borderRadius: 8,
                          padding: '7px 10px',
                        }}
                      >
                        {deleteAccountError}
                      </div>
                    )}
                    <div className="security-inline-grid">
                      <input
                        type="password"
                        className="field-input"
                        style={{ height: 36, fontSize: 13 }}
                        value={deleteConfirmPass}
                        disabled={deletingAccount}
                        onChange={(e) => {
                          setDeleteAccountError(null);
                          setDeleteConfirmPass(e.target.value);
                        }}
                        placeholder={t('confirmDevicePassPlaceholder')}
                      />
                      <button
                        type="button"
                        className="btn-ghost"
                        style={{ height: 36 }}
                        disabled={deletingAccount}
                        onClick={() => {
                          setDeleteMode('none');
                          setDeleteConfirmPass('');
                          setDeleteAccountError(null);
                        }}
                      >
                        {t('cancel')}
                      </button>
                      <button
                        type="button"
                        className="btn-danger"
                        style={{ height: 36 }}
                        disabled={deletingAccount || !deleteConfirmPass.trim()}
                        onClick={async () => {
                          setDeletingAccount(true);
                          setDeleteAccountError(null);
                          try {
                            const res = await onDeleteAccount(
                              deleteMode === 'everywhere',
                              deleteConfirmPass,
                            );
                            if (res.ok) {
                              setDeleteMode('none');
                              setDeleteConfirmPass('');
                            } else {
                              setDeleteAccountError(
                                res.error ||
                                  (locale === 'en'
                                    ? 'Failed to delete account'
                                    : 'Не удалось удалить аккаунт'),
                              );
                            }
                          } finally {
                            setDeletingAccount(false);
                          }
                        }}
                      >
                        {deletingAccount
                          ? locale === 'en'
                            ? 'Deleting…'
                            : 'Удаление…'
                          : t('confirm')}
                      </button>
                    </div>
                  </div>
                )}
              </div>
            </div>
          )}

          {/* ==================== SETTINGS: VAULT & FILES ==================== */}
          {section === 'vault' && (
            <div className="profile-section-view" key="vault" style={{ maxWidth: 680 }}>
              <h1 className="profile-page-heading">{t('tabVault')}</h1>
              <p className="profile-page-lead">
                {locale === 'en'
                  ? 'Encrypted backup of contacts, guilds, and nodes plus heavy file transfer policy.'
                  : 'Зашифрованное резервирование контактов, гильдий и нод, а также политика отправки крупных файлов.'}
              </p>

              <div className="nav-section-title" style={{ paddingLeft: 0, marginBottom: 8 }}>
                {t('vaultModeHeading')}
              </div>

              <div className="profile-2col-grid" style={{ display: 'grid', gridTemplateColumns: '1fr 1fr', gap: 8, marginBottom: 14 }}>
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

              <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: 10, marginBottom: 16, flexWrap: 'wrap' }}>
                <span className="auto-sync-pill">
                  <Check size={12} color="var(--status-online)" />
                  <span>
                    {vaultMode === 'off'
                      ? locale === 'en'
                        ? 'Vault sync disabled'
                        : 'Синхронизация сейфа отключена'
                      : locale === 'en'
                        ? 'Auto-sync active in background'
                        : 'Автосинхронизация активна в фоне'}
                  </span>
                </span>
                <button
                  type="button"
                  className="btn-ghost"
                  style={{ height: 34, fontSize: 12.5, whiteSpace: 'nowrap' }}
                  onClick={onExportProfileFile}
                >
                  <Download size={13} />
                  <span>{t('exportProfileBtn')}</span>
                </button>
              </div>
            </div>
          )}

          {/* ==================== SETTINGS: UPDATES ==================== */}
          {section === 'updates' && (
            <div className="profile-section-view" key="updates" style={{ maxWidth: 680 }}>
              <h1 className="profile-page-heading">
                {locale === 'en' ? 'Updates' : 'Обновления'}
              </h1>
              <p className="profile-page-lead">
                {locale === 'en'
                  ? 'Ed25519 signed releases delivered via GitHub HTTPS and P2P network'
                  : 'Подписанные Ed25519 релизы с доставкой через GitHub HTTPS и P2P-сеть'}
              </p>

              <div className="security-block" style={{ marginBottom: 14 }}>
                <div
                  style={{
                    display: 'flex',
                    alignItems: 'center',
                    justifyContent: 'space-between',
                    gap: 10,
                    flexWrap: 'wrap',
                  }}
                >
                  <div style={{ display: 'flex', alignItems: 'center', gap: 9 }}>
                    <ShieldCheck size={15} color="var(--gold-hover)" />
                    <div>
                      <div style={{ fontSize: 13.5, fontWeight: 500, color: 'var(--text-strong)' }}>
                        Rune v{currentAppVersion}
                      </div>
                      <div style={{ fontSize: 11.5, color: 'var(--text-muted)' }}>
                        {locale === 'en'
                          ? 'Ed25519 signed manifest + per-chunk BLAKE3 & SHA-256 verification'
                          : 'Подпись Ed25519 + потоковая проверка BLAKE3 каждого чанка и SHA-256'}
                      </div>
                    </div>
                  </div>

                  <span className="auto-sync-pill">
                    <RefreshCw size={12} className={updateBusy === 'checking' ? 'spin' : undefined} />
                    <span>
                      {updateBusy === 'checking'
                        ? locale === 'en'
                          ? 'Checking…'
                          : 'Автопроверка…'
                        : updateSettings.mode === 'disabled'
                          ? locale === 'en'
                            ? 'Disabled'
                            : 'Отключено'
                          : locale === 'en'
                            ? 'Auto-update active'
                            : 'Автообновление активно'}
                    </span>
                  </span>
                </div>

                {updateStatus && (
                  <div
                    style={{
                      marginTop: 12,
                      paddingTop: 12,
                      borderTop: '1px solid var(--border-subtle)',
                    }}
                  >
                    {updateStatus.updateAvailable && updateStatus.latestVersion ? (
                      <div style={{ display: 'flex', flexDirection: 'column', gap: 8 }}>
                        <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: 8 }}>
                          <span style={{ fontSize: 13, fontWeight: 500, color: 'var(--gold-hover)' }}>
                            {locale === 'en'
                              ? `Update v${updateStatus.latestVersion} available`
                              : `Доступно обновление v${updateStatus.latestVersion}`}
                          </span>
                          <span style={{ fontSize: 11, fontFamily: 'var(--font-mono)', color: 'var(--text-muted)' }}>
                            {updateStatus.sourceChannel === 'peer_p2p'
                              ? 'P2P Peer (iroh)'
                              : updateStatus.sourceChannel === 'node_mirror_p2p'
                                ? 'rune-node P2P Mirror'
                                : updateStatus.sourceChannel === 'local_cache'
                                  ? locale === 'en'
                                    ? 'Verified Local Cache'
                                    : 'Локальный кэш'
                                  : 'GitHub HTTPS'}
                            {updateStatus.signingKeyId ? ` · Ed25519 ✓` : ''}
                          </span>
                        </div>

                        {updateStatus.changelog && (
                          <div style={{ fontSize: 12, color: 'var(--text-secondary)', lineHeight: 1.45 }}>
                            {updateStatus.changelog}
                          </div>
                        )}

                        {updateStatus.artifactBlake3 && (
                          <div
                            style={{
                              fontSize: 11,
                              fontFamily: 'var(--font-mono)',
                              color: 'var(--text-muted)',
                              wordBreak: 'break-all',
                            }}
                          >
                            {updateStatus.artifactPlatform ?? 'artifact'}
                            {updateStatus.artifactSizeBytes
                              ? ` · ${(updateStatus.artifactSizeBytes / (1024 * 1024)).toFixed(1)} MB`
                              : ''}
                            {` · blake3:${updateStatus.artifactBlake3.slice(0, 16)}…`}
                          </div>
                        )}

                        {updateBusy === 'downloading' && (
                          <div style={{ display: 'flex', flexDirection: 'column', gap: 5 }}>
                            {updateProgress ? (
                              <>
                                <div
                                  style={{
                                    height: 5,
                                    borderRadius: 9999,
                                    background: 'var(--border)',
                                    overflow: 'hidden',
                                  }}
                                >
                                  <div
                                    style={{
                                      height: '100%',
                                      width: `${Math.min(
                                        100,
                                        updateProgress.totalBytes > 0
                                          ? Math.round(
                                              (updateProgress.downloadedBytes /
                                                updateProgress.totalBytes) *
                                                100,
                                            )
                                          : 0,
                                      )}%`,
                                      background: 'var(--gold-hover)',
                                      transition: 'width 0.15s ease',
                                    }}
                                  />
                                </div>
                                <div
                                  style={{
                                    fontSize: 11,
                                    fontFamily: 'var(--font-mono)',
                                    color: 'var(--text-muted)',
                                  }}
                                >
                                  {(updateProgress.downloadedBytes / (1024 * 1024)).toFixed(1)} /{' '}
                                  {(updateProgress.totalBytes / (1024 * 1024)).toFixed(1)} MB (
                                  {updateProgress.totalBytes > 0
                                    ? Math.min(
                                        100,
                                        Math.round(
                                          (updateProgress.downloadedBytes /
                                            updateProgress.totalBytes) *
                                            100,
                                        ),
                                      )
                                    : 0}
                                  %) · {updateProgress.verifiedChunks}/{updateProgress.totalChunks}{' '}
                                  {locale === 'en' ? 'BLAKE3 chunks' : 'BLAKE3-чанков'} ·{' '}
                                  {updateProgress.sourceChannel === 'peer_p2p'
                                    ? 'P2P Peer'
                                    : updateProgress.sourceChannel === 'node_mirror_p2p'
                                      ? 'rune-node P2P'
                                      : 'GitHub HTTPS'}
                                </div>
                              </>
                            ) : (
                              <div
                                style={{
                                  fontSize: 11.5,
                                  color: 'var(--text-muted)',
                                }}
                              >
                                {locale === 'en'
                                  ? 'Connecting to update source…'
                                  : 'Подключение к источнику обновления…'}
                              </div>
                            )}
                          </div>
                        )}

                        <div style={{ display: 'flex', gap: 8, marginTop: 4 }}>
                          {!updateStatus.downloaded ? (
                            <button
                              type="button"
                              className="btn-primary"
                              style={{ height: 32, fontSize: 12.5 }}
                              disabled={updateBusy !== 'idle'}
                              onClick={() => void onDownloadUpdate()}
                            >
                              <ArrowDownToLine size={13} />
                              <span>
                                {updateBusy === 'downloading'
                                  ? locale === 'en'
                                    ? 'Downloading & Verifying…'
                                    : 'Загрузка и проверка…'
                                  : locale === 'en'
                                    ? 'Download Update'
                                    : 'Скачать обновление'}
                              </span>
                            </button>
                          ) : (
                            <button
                              type="button"
                              className="btn-primary"
                              style={{ height: 32, fontSize: 12.5 }}
                              disabled={updateBusy !== 'idle'}
                              onClick={() => void onApplyUpdate()}
                            >
                              <RotateCcw size={13} />
                              <span>
                                {updateBusy === 'applying'
                                  ? locale === 'en'
                                    ? 'Backing up DB & Restarting…'
                                    : 'Бэкап БД и перезапуск…'
                                  : locale === 'en'
                                    ? 'Restart & Apply Update'
                                    : 'Перезапустить и обновить'}
                              </span>
                            </button>
                          )}
                        </div>
                      </div>
                    ) : (
                      <div style={{ display: 'flex', alignItems: 'center', gap: 7, fontSize: 12.5, color: updateStatus.error ? '#e59866' : 'var(--text-secondary)' }}>
                        {updateStatus.error ? (
                          <AlertTriangle size={13.5} color="#e59866" style={{ flexShrink: 0 }} />
                        ) : (
                          <Check size={13.5} color="var(--gold-hover)" style={{ flexShrink: 0 }} />
                        )}
                        <span>
                          {updateStatus.error
                            ? updateStatus.error
                            : locale === 'en'
                              ? `You are on the latest version (v${updateStatus.currentVersion}).`
                              : `Установлена актуальная версия (v${updateStatus.currentVersion}).`}
                        </span>
                      </div>
                    )}
                  </div>
                )}
              </div>

              <div className="security-block" style={{ marginBottom: 14 }}>
                <div
                  style={{
                    display: 'flex',
                    alignItems: 'center',
                    justifyContent: 'space-between',
                    gap: 10,
                    flexWrap: 'wrap',
                  }}
                >
                  <div>
                    <div style={{ fontSize: 13, fontWeight: 500, color: 'var(--text-strong)' }}>
                      {locale === 'en' ? 'Release channel' : 'Канал релизов'}
                    </div>
                    <div style={{ fontSize: 11.5, color: 'var(--text-muted)', marginTop: 2 }}>
                      {locale === 'en'
                        ? 'Canary receives pre-release test builds without affecting Stable users'
                        : 'Canary получает тестовые предрелизы, не затрагивая стабильный канал'}
                    </div>
                  </div>
                  <div style={{ display: 'flex', gap: 6 }}>
                    <button
                      type="button"
                      className={!isCanaryChannel ? 'btn-primary' : 'btn-ghost'}
                      style={{ height: 30, fontSize: 12, padding: '0 12px' }}
                      disabled={updateBusy !== 'idle'}
                      onClick={async () => {
                        setCustomManifestInput('');
                        await onSaveUpdateSettings({
                          ...updateSettings,
                          customManifestUrl: null,
                        });
                        await onCheckForUpdates();
                      }}
                    >
                      {locale === 'en' ? 'Stable' : 'Стабильный'}
                    </button>
                    <button
                      type="button"
                      className={isCanaryChannel ? 'btn-primary' : 'btn-ghost'}
                      style={{ height: 30, fontSize: 12, padding: '0 12px' }}
                      disabled={updateBusy !== 'idle'}
                      onClick={async () => {
                        setCustomManifestInput(CANARY_MANIFEST_URL);
                        await onSaveUpdateSettings({
                          ...updateSettings,
                          customManifestUrl: CANARY_MANIFEST_URL,
                        });
                        await onCheckForUpdates();
                      }}
                    >
                      Canary
                    </button>
                  </div>
                </div>
              </div>

              {advancedMode && (
                <>
                  <div className="nav-section-title" style={{ paddingLeft: 0, marginBottom: 8 }}>
                    {locale === 'en' ? 'DELIVERY CHANNEL (GITHUB + P2P)' : 'КАНАЛ ДОСТАВКИ (GITHUB + P2P)'}
                  </div>

                  <div className="updates-channel-grid" style={{ display: 'grid', gridTemplateColumns: '1fr 1fr', gap: 8, marginBottom: 14 }}>
                {(
                  [
                    {
                      id: 'hybrid_github_first',
                      label: locale === 'en' ? 'Hybrid: GitHub → P2P' : 'Гибрид: GitHub → P2P',
                      desc:
                        locale === 'en'
                          ? 'Fast GitHub CDN first, automatic P2P fallback if unavailable'
                          : 'Быстрый CDN GitHub с автопереходом на P2P при недоступности',
                    },
                    {
                      id: 'p2p_first',
                      label: locale === 'en' ? 'P2P First' : 'Сначала P2P',
                      desc:
                        locale === 'en'
                          ? 'Fetch verified chunks from friends & rune-nodes first'
                          : 'Сначала загрузка от друзей и нод Rune, затем GitHub',
                    },
                    {
                      id: 'p2p_only',
                      label: locale === 'en' ? 'P2P Only (Private)' : 'Только P2P (приватный)',
                      desc:
                        locale === 'en'
                          ? 'Zero GitHub requests — strictly iroh peers & connected nodes'
                          : 'Без запросов к GitHub — только пиры iroh и ваши ноды',
                    },
                    {
                      id: 'github_only',
                      label: locale === 'en' ? 'GitHub HTTPS Only' : 'Только GitHub HTTPS',
                      desc:
                        locale === 'en'
                          ? 'Direct HTTPS releases with Ed25519 + BLAKE3 verification'
                          : 'Только HTTPS-релизы с проверкой Ed25519 + BLAKE3',
                    },
                    {
                      id: 'disabled',
                      label: locale === 'en' ? 'Disabled' : 'Отключено',
                      desc:
                        locale === 'en'
                          ? 'No background or automatic update checks'
                          : 'Без автоматической проверки обновлений',
                    },
                  ] as Array<{ id: UpdateSourceMode; label: string; desc: string }>
                ).map((item) => {
                  const active = updateSettings.mode === item.id;
                  return (
                    <button
                      type="button"
                      key={item.id}
                      className="selectable-row"
                      style={{
                        padding: '9px 11px',
                        borderColor: active ? 'var(--gold-border)' : 'var(--border)',
                        background: active ? 'var(--gold-soft)' : 'var(--bg-canvas)',
                      }}
                      onClick={() =>
                        void onSaveUpdateSettings({
                          ...updateSettings,
                          mode: item.id,
                        })
                      }
                    >
                      <div>
                        <div style={{ fontSize: 12.8, fontWeight: 500, color: 'var(--text-strong)' }}>
                          {item.label}
                        </div>
                        <div style={{ fontSize: 11.3, color: 'var(--text-muted)', marginTop: 2 }}>
                          {item.desc}
                        </div>
                      </div>
                    </button>
                  );
                })}
              </div>

              <div className="setting-row">
                <div>
                  <div style={{ fontSize: 13, color: 'var(--text-strong)' }}>
                    {locale === 'en' ? 'Auto-check on startup' : 'Автопроверка при запуске'}
                  </div>
                  <div style={{ fontSize: 11.8, color: 'var(--text-muted)' }}>
                    {locale === 'en'
                      ? 'Quietly checks for signed updates when Rune unlocks'
                      : 'Проверяет подписанный манифест latest.json после входа'}
                  </div>
                </div>
                <button
                  type="button"
                  className={updateSettings.autoCheck ? 'btn-primary' : 'btn-ghost'}
                  style={{ height: 28, fontSize: 12 }}
                  onClick={() =>
                    void onSaveUpdateSettings({
                      ...updateSettings,
                      autoCheck: !updateSettings.autoCheck,
                    })
                  }
                >
                  {updateSettings.autoCheck ? t('on') : t('off')}
                </button>
              </div>

              <div className="setting-row">
                <div style={{ display: 'flex', alignItems: 'center', gap: 9 }}>
                  <Radio size={14} color="var(--gold-hover)" />
                  <div>
                    <div style={{ fontSize: 13, color: 'var(--text-strong)' }}>
                      {locale === 'en' ? 'Seed verified updates via P2P' : 'Раздавать обновления по P2P'}
                    </div>
                    <div style={{ fontSize: 11.8, color: 'var(--text-muted)' }}>
                      {locale === 'en'
                        ? 'Share locally verified BLAKE3 chunks with friends over iroh QUIC'
                        : 'Помогать друзьям скачивать проверенные обновления по iroh QUIC'}
                    </div>
                  </div>
                </div>
                <button
                  type="button"
                  className={updateSettings.seedUpdatesP2p ? 'btn-primary' : 'btn-ghost'}
                  style={{ height: 28, fontSize: 12 }}
                  onClick={() =>
                    void onSaveUpdateSettings({
                      ...updateSettings,
                      seedUpdatesP2p: !updateSettings.seedUpdatesP2p,
                    })
                  }
                >
                  {updateSettings.seedUpdatesP2p ? t('on') : t('off')}
                </button>
              </div>

              <div className="setting-row" style={{ flexDirection: 'column', alignItems: 'stretch', gap: 8 }}>
                <div>
                  <div style={{ fontSize: 13, color: 'var(--text-strong)' }}>
                    {locale === 'en' ? 'Custom manifest mirror URL (optional)' : 'Своё зеркало latest.json (опционально)'}
                  </div>
                  <div style={{ fontSize: 11.5, color: 'var(--text-muted)' }}>
                    {locale === 'en'
                      ? 'Leave blank to use official GitHub Releases. Signature is always verified by built-in Ed25519 key.'
                      : 'Оставьте пустым для официального GitHub Releases. Подпись всегда проверяется встроенным ключом Ed25519.'}
                  </div>
                </div>
                <div style={{ display: 'flex', gap: 8 }}>
                  <input
                    className="field-input"
                    style={{ flex: 1, height: 32, fontSize: 12, fontFamily: 'var(--font-mono)' }}
                    value={customManifestInput}
                    onChange={(e) => setCustomManifestInput(e.target.value)}
                    placeholder="https://github.com/CbIRNik/rune/releases/latest/download/latest.json"
                  />
                  <button
                    type="button"
                    className="btn-ghost"
                    style={{ height: 32, padding: '0 12px', fontSize: 12 }}
                    onClick={() =>
                      void onSaveUpdateSettings({
                        ...updateSettings,
                        customManifestUrl: customManifestInput.trim() || null,
                      })
                    }
                  >
                    {t('save')}
                  </button>
                </div>
              </div>
                </>
              )}
            </div>
          )}

          {/* ==================== SETTINGS: PLUGINS ==================== */}
          {section === 'plugins' && (
            <div className="profile-section-view" key="plugins" style={{ maxWidth: 680 }}>
              <div
                style={{
                  display: 'flex',
                  alignItems: 'center',
                  justifyContent: 'space-between',
                  gap: 12,
                  flexWrap: 'wrap',
                }}
              >
                <h1 className="profile-page-heading" style={{ marginBottom: 0 }}>
                  {locale === 'en' ? 'Plugins' : 'Плагины'}
                </h1>
                <span className="auto-sync-pill">
                  <RefreshCw size={11.5} className={pluginBusyId !== null ? 'spin' : undefined} />
                  <span>{locale === 'en' ? 'Auto-sync' : 'Автообновление'}</span>
                </span>
              </div>
              <p className="profile-page-lead">
                {locale === 'en'
                  ? 'Optional platform plugins for Audio Share in calls. Desktop uses standalone yt-dlp; Android uses native NewPipeExtractor. Listeners in the call never need plugins installed.'
                  : 'Опциональные платформенные плагины для совместного прослушивания в звонках. На Desktop используется standalone yt-dlp, а на Android — нативный плагин NewPipeExtractor. Остальным участникам звонка ставить плагины не нужно.'}
              </p>

              <div className="plugin-info-banner">
                <Music size={15} color="var(--gold-hover)" style={{ flexShrink: 0, marginTop: 1 }} />
                <div>
                  <div style={{ fontSize: 13, fontWeight: 500, color: 'var(--text-strong)' }}>
                    {locale === 'en'
                      ? 'Local audio files work built-in (zero plugins)'
                      : 'Локальные аудиофайлы работают встроенно без плагинов'}
                  </div>
                  <div style={{ fontSize: 12, color: 'var(--text-muted)', marginTop: 2 }}>
                    {locale === 'en'
                      ? 'MP3, FLAC, OGG, OPUS, WAV, and M4A stream directly over E2EE WebRTC stereo audio on all platforms.'
                      : 'MP3, FLAC, OGG, OPUS, WAV и M4A стримятся напрямую по E2EE WebRTC в стерео на всех ОС.'}
                  </div>
                </div>
              </div>

              <div className="plugin-cards-list">
                {plugins.map((plg) => {
                  const isBusy = pluginBusyId === plg.id;
                  const updatedLabel = plg.last_updated_at
                    ? new Date(plg.last_updated_at * 1000).toLocaleDateString(
                        locale === 'en' ? 'en-US' : 'ru-RU',
                      )
                    : null;
                  return (
                    <div key={plg.id} className="plugin-card">
                      <div className="plugin-card-top">
                        <div style={{ minWidth: 0 }}>
                          <div className="plugin-card-title-row">
                            <span className="plugin-card-name">{plg.name}</span>
                            <span className="plugin-engine-pill">
                              {plg.engine} · {plg.platform}
                            </span>
                            <span className={`plugin-state-pill ${plg.installed ? 'installed' : ''}`}>
                              {plg.installed
                                ? plg.version
                                  ? `${locale === 'en' ? 'Installed' : 'Установлен'} v${plg.version}`
                                  : locale === 'en'
                                    ? 'Installed'
                                    : 'Установлен'
                                : locale === 'en'
                                  ? 'Not installed'
                                  : 'Не установлен'}
                            </span>
                          </div>
                          <p className="plugin-card-desc">{plg.description}</p>
                        </div>
                      </div>

                      <div className="plugin-card-meta-row">
                        <span className="plugin-meta-chip">
                          {plg.capabilities.join(', ')}
                        </span>
                        {plg.auto_update && (
                          <span className="plugin-meta-chip">
                            {locale === 'en' ? 'Auto-update on' : 'Автообновление вкл.'}
                          </span>
                        )}
                        {plg.sha256 && (
                          <span className="plugin-meta-chip" title={`SHA-256: ${plg.sha256}`}>
                            SHA-256: {plg.sha256.slice(0, 12)}…
                          </span>
                        )}
                        {updatedLabel && (
                          <span className="plugin-meta-chip">
                            {locale === 'en' ? `Updated ${updatedLabel}` : `Обновлён ${updatedLabel}`}
                          </span>
                        )}
                      </div>

                      <div className="plugin-card-actions">
                        {!plg.installed ? (
                          <button
                            type="button"
                            className="btn-primary"
                            style={{ height: 34, padding: '0 14px', fontSize: 12.5 }}
                            disabled={isBusy || !plg.supported_on_platform}
                            onClick={() => void onInstallPlugin(plg.id)}
                          >
                            <Download size={14} />
                            <span>
                              {isBusy
                                ? locale === 'en'
                                  ? 'Installing…'
                                  : 'Установка…'
                                : locale === 'en'
                                  ? 'Install in 1 click'
                                  : 'Установить в 1 клик'}
                            </span>
                          </button>
                        ) : (
                          <>
                            <button
                              type="button"
                              className="btn-ghost"
                              style={{ height: 32, padding: '0 12px', fontSize: 12 }}
                              disabled={isBusy}
                              onClick={() => void onUpdatePlugin(plg.id)}
                            >
                              <RefreshCw size={13} />
                              <span>
                                {isBusy
                                  ? locale === 'en'
                                    ? 'Updating…'
                                    : 'Обновление…'
                                  : locale === 'en'
                                    ? 'Update now'
                                    : 'Обновить'}
                              </span>
                            </button>
                            <button
                              type="button"
                              className="btn-ghost"
                              style={{
                                height: 32,
                                padding: '0 12px',
                                fontSize: 12,
                                color: '#e57c7c',
                                borderColor: 'rgba(201,59,59,0.4)',
                              }}
                              disabled={isBusy}
                              onClick={() => void onRemovePlugin(plg.id)}
                            >
                              <Trash2 size={13} />
                              <span>{locale === 'en' ? 'Remove' : 'Удалить'}</span>
                            </button>
                          </>
                        )}
                      </div>
                    </div>
                  );
                })}
              </div>
            </div>
          )}

          {/* ==================== SETTINGS: ADVANCED & DAEMON ==================== */}
          {section === 'advanced' && (
            <div className="profile-section-view" key="advanced" style={{ maxWidth: 680 }}>
              <h1 className="profile-page-heading">{t('tabAdvanced')}</h1>
              <p className="profile-page-lead">{t('daemonBridgeHeading')}</p>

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

                <div className="daemon-bridge-grid">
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
                  <>
                    <div style={{ display: 'flex', gap: 8, marginBottom: 8 }}>
                      <input
                        className="field-input"
                        style={{ height: 32, fontSize: 12, flex: 1 }}
                        value={nodeLinkInput}
                        onChange={(e) => setNodeLinkInput(e.target.value)}
                        placeholder={
                          locale === 'en'
                            ? 'rune://node/... or http://ip:8445'
                            : 'rune://node/... или http://ip:8445'
                        }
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
                    {!nodes.some(
                      (n) =>
                        n.address.includes('77.239.127.114') || n.name.includes('77.239.127.114'),
                    ) && (
                      <button
                        type="button"
                        className="btn-ghost"
                        style={{
                          width: '100%',
                          height: 30,
                          marginBottom: 10,
                          fontSize: 11.5,
                          justifyContent: 'center',
                          borderColor: 'var(--gold-border)',
                          color: 'var(--gold-hover)',
                        }}
                        onClick={() => void onAddNodeLink('http://77.239.127.114:8445')}
                      >
                        <Globe size={12} />
                        <span>
                          {locale === 'en'
                            ? 'Connect Public Rune Node (77.239.127.114:8445)'
                            : 'Подключить публичную ноду Rune (77.239.127.114:8445)'}
                        </span>
                      </button>
                    )}
                  </>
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
                      <div style={{ display: 'flex', alignItems: 'center', gap: 8 }}>
                        <span style={{ fontFamily: 'var(--font-mono)', color: 'var(--text-secondary)' }}>
                          {node.reachable === false
                            ? locale === 'en'
                              ? 'Unreachable'
                              : 'Недоступна'
                            : `${node.pingMs} ${t('msUnit')} · ${t('upToWord')} ${node.maxBlobMb} ${t('mbUnit')}`}
                        </span>
                        {onRemoveNode && (
                          <button
                            type="button"
                            className="icon-btn"
                            style={{ width: 24, height: 24 }}
                            title={locale === 'en' ? 'Disconnect node' : 'Отключить ноду'}
                            onClick={() => void onRemoveNode(node.id)}
                          >
                            <Trash2 size={12.5} />
                          </button>
                        )}
                      </div>
                    </div>
                  ))}
                </div>
              </div>
            </div>
          )}
        </div>
      </div>

      {cropAvatarFile && (
        <AvatarCropModal
          file={cropAvatarFile}
          title={locale === 'en' ? 'Crop Profile Avatar' : 'Обрезка аватара профиля'}
          onCancel={() => setCropAvatarFile(null)}
          onConfirm={(dataUrl) => {
            setCropAvatarFile(null);
            onUpdateProfile({ avatarUrl: dataUrl });
            onNotify(locale === 'en' ? 'Avatar updated' : 'Аватар обновлён');
          }}
        />
      )}
    </div>
  );
};
