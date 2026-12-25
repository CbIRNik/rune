import React, { useState } from 'react';
import {
  AlertTriangle,
  Ban,
  Download,
  KeyRound,
  Plug,
  RefreshCw,
  ShieldAlert,
  Trash2,
  X,
} from 'lucide-react';
import {
  DaemonConnectionConfig,
  DaemonConnectionStatus,
  DEFAULT_DAEMON_URL,
} from '../api/daemonClient';
import {
  Contact,
  DEFAULT_WIPE_POLICY,
  Guild,
  LocalProfile,
  NodeDescriptor,
  PRIVACY_META,
  PrivacyLevel,
  UserPrivacySettingsConfig,
  VaultSyncMode,
  WipePolicyConfig,
  WipeTargetConfig,
} from '../types/rune';
import { PrivacyIcon } from './PrivacyIcon';

interface SettingsModalProps {
  profile: LocalProfile;
  activeGuild: Guild;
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
  onClose: () => void;
  onNotify: (msg: string) => void;
}

const LEVELS: PrivacyLevel[] = ['common', 'shadow', 'secret', 'super_secret'];

const VAULT_MODES: Array<{ id: VaultSyncMode; label: string; desc: string }> = [
  { id: 'off', label: 'Выкл', desc: 'Только локально на устройстве' },
  { id: 'manual', label: 'Ручной', desc: 'Только на выбранные доверенные узлы' },
  { id: 'auto', label: 'Авто', desc: 'Автоматически на публичные узлы с лучшим аптаймом' },
  { id: 'auto_and_manual', label: 'Авто + Ручной', desc: 'Свои узлы и резерв на публичных' },
];

const WIPE_TARGET_LABELS: Array<{ key: keyof WipeTargetConfig; label: string }> = [
  { key: 'secret_local', label: 'Секретные (локально)' },
  { key: 'shadow_local', label: 'Теневые (локально)' },
  { key: 'common_local', label: 'Обычные (локально)' },
  { key: 'common_nodes', label: 'Обычные (узлы)' },
  { key: 'revoke_device', label: 'Отозвать устройство' },
];

const AUTO_LOCK_CHOICES: Array<{ label: string; secs: number | null }> = [
  { label: 'Выкл', secs: null },
  { label: '5 мин', secs: 300 },
  { label: '15 мин', secs: 900 },
  { label: '1 час', secs: 3600 },
];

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
  onClose,
  onNotify,
}) => {
  const [tab, setTab] = useState<'privacy' | 'security' | 'vault' | 'advanced'>('privacy');
  const [fileStrategy, setFileStrategy] = useState<'ask' | 'p2p' | 'auto'>('ask');
  const [strictPrivate, setStrictPrivate] = useState(false);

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
          <h2 className="modal-title">Настройки</h2>
          <button type="button" className="icon-btn" onClick={onClose} aria-label="Закрыть">
            <X size={16} />
          </button>
        </div>

        <div className="modal-tabs" style={{ flexWrap: 'wrap' }}>
          <button
            type="button"
            className={`modal-tab ${tab === 'privacy' ? 'active' : ''}`}
            onClick={() => setTab('privacy')}
          >
            Приватность
          </button>
          <button
            type="button"
            className={`modal-tab ${tab === 'security' ? 'active' : ''}`}
            onClick={() => setTab('security')}
          >
            Безопасность
          </button>
          <button
            type="button"
            className={`modal-tab ${tab === 'vault' ? 'active' : ''}`}
            onClick={() => setTab('vault')}
          >
            Сейф и файлы
          </button>
          <button
            type="button"
            className={`modal-tab ${tab === 'advanced' ? 'active' : ''}`}
            onClick={() => setTab('advanced')}
          >
            Для продвинутых
          </button>
        </div>

        {/* ==================== TAB 1: PRIVACY & v2 PREFERENCES ==================== */}
        {tab === 'privacy' && (
          <div className="modal-tab-body" key="privacy">
            <div className="nav-section-title" style={{ paddingLeft: 0, marginBottom: 8 }}>
              Уровни приватности
            </div>

            <div style={{ display: 'grid', gridTemplateColumns: '1fr 1fr', gap: 8, marginBottom: 12 }}>
              {LEVELS.map((level) => {
                const meta = PRIVACY_META[level];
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
                <div style={{ fontSize: 13, color: 'var(--text-strong)' }}>
                  Антишпион-блюр и автоскрытие
                </div>
                <div style={{ fontSize: 11.8, color: 'var(--text-muted)' }}>
                  Размывать текст в Секретных и Эфемерных чатах и скрывать при потере фокуса
                </div>
              </div>
              <button
                type="button"
                className={antiSpyDefault ? 'btn-primary' : 'btn-ghost'}
                style={{ height: 28, fontSize: 12 }}
                onClick={onToggleAntiSpyDefault}
              >
                {antiSpyDefault ? 'Вкл' : 'Выкл'}
              </button>
            </div>

            <div className="setting-row">
              <div>
                <div style={{ fontSize: 13, color: 'var(--text-strong)' }}>
                  Автоблокировка профиля
                </div>
                <div style={{ fontSize: 11.8, color: 'var(--text-muted)' }}>
                  Блокировать доступ к приложению при простое
                </div>
              </div>
              <div style={{ display: 'flex', gap: 5 }}>
                {AUTO_LOCK_CHOICES.map((c) => {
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
                  Отправлять статус прочтения
                </div>
                <div style={{ fontSize: 11.8, color: 'var(--text-muted)' }}>
                  Показывать собеседникам двойную галочку после прочтения сообщений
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
                {profile.privacySettings.send_read_receipts ? 'Вкл' : 'Выкл'}
              </button>
            </div>

            <div className="setting-row">
              <div>
                <div style={{ fontSize: 13, color: 'var(--text-strong)' }}>
                  Зашифрованные превью ссылок
                </div>
                <div style={{ fontSize: 11.8, color: 'var(--text-muted)' }}>
                  Собираются и шифруются на стороне отправителя — получатель не раскрывает свой адрес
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
                {profile.privacySettings.auto_link_previews ? 'Вкл' : 'Выкл'}
              </button>
            </div>

            <div className="setting-row">
              <div style={{ flex: 1 }}>
                <div style={{ fontSize: 13, color: 'var(--text-strong)' }}>
                  Локальный пароль секретного слоя
                </div>
                <div style={{ fontSize: 11.8, color: 'var(--text-muted)' }}>
                  Отдельный ключ на устройстве для открытия Секретных чатов
                </div>
              </div>
              <div style={{ display: 'flex', gap: 6, alignItems: 'center' }}>
                <input
                  type="password"
                  className="field-input"
                  style={{ width: 150, height: 30, fontSize: 12 }}
                  value={secretPin}
                  onChange={(e) => setSecretPin(e.target.value)}
                  placeholder="Новый пароль"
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
                  Задать
                </button>
              </div>
            </div>

            {blockedContacts.length > 0 && (
              <div style={{ marginTop: 12 }}>
                <div className="nav-section-title" style={{ paddingLeft: 0, marginBottom: 6 }}>
                  Чёрный список ({blockedContacts.length})
                </div>
                <div style={{ display: 'flex', flexDirection: 'column', gap: 6 }}>
                  {blockedContacts.map((c) => (
                    <div
                      key={c.id}
                      className="selectable-row"
                      style={{ justifyContent: 'space-between', padding: '7px 11px' }}
                    >
                      <span style={{ display: 'inline-flex', alignItems: 'center', gap: 8, fontSize: 13, color: 'var(--text-strong)' }}>
                        <Ban size={13} color="var(--priv-super)" />
                        {c.petname || c.displayName}
                      </span>
                      <button
                        type="button"
                        className="btn-ghost"
                        style={{ height: 26, padding: '0 10px', fontSize: 11.5 }}
                        onClick={() => onUnblockContact(c.id)}
                      >
                        Разблокировать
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
                <span>Локальный пароль устройства</span>
              </div>
              <p className="security-block-desc">
                Смена пароля мгновенно перешифровывает локальный ключ хранилища без перешифровки
                истории и не затрагивает другие ваши устройства.
              </p>
              <div style={{ display: 'grid', gridTemplateColumns: '1fr 1fr auto', gap: 8 }}>
                <input
                  type="password"
                  className="field-input"
                  style={{ height: 34, fontSize: 12.5 }}
                  value={oldPass}
                  onChange={(e) => setOldPass(e.target.value)}
                  placeholder="Текущий пароль"
                />
                <input
                  type="password"
                  className="field-input"
                  style={{ height: 34, fontSize: 12.5 }}
                  value={newPass}
                  onChange={(e) => setNewPass(e.target.value)}
                  placeholder="Новый пароль"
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
                  Сменить
                </button>
              </div>
            </div>

            <div className="security-block" style={{ marginTop: 10 }}>
              <div className="security-block-head">
                <ShieldAlert size={14} color="var(--priv-super)" />
                <span>Экстренное стирание и тревожный пароль</span>
              </div>
              <p className="security-block-desc">
                При вводе тревожного пароля или превышении лимита ошибок на экране входа выбранные
                данные стираются мгновенно и безвозвратно.
              </p>

              <div className="setting-row" style={{ padding: '6px 0 8px' }}>
                <span style={{ fontSize: 12.5, color: 'var(--text-secondary)' }}>
                  Максимум неверных попыток входа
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
                        onClick={() =>
                          setWipePolicy((p) => ({ ...p, max_wrong_attempts: cnt }))
                        }
                      >
                        {cnt === null ? 'Выкл' : cnt}
                      </button>
                    );
                  })}
                </div>
              </div>

              <div className="setting-row" style={{ padding: '8px 0' }}>
                <span style={{ fontSize: 12.5, color: 'var(--text-secondary)' }}>
                  Тревожный пароль
                </span>
                <input
                  type="password"
                  className="field-input"
                  style={{ width: 210, height: 32, fontSize: 12.5 }}
                  value={duressInput}
                  onChange={(e) => setDuressInput(e.target.value)}
                  placeholder="Задать тревожный пароль"
                />
              </div>

              <div style={{ marginTop: 8 }}>
                <div className="nav-section-title" style={{ paddingLeft: 0, marginBottom: 6 }}>
                  Что стирать при срабатывании
                </div>
                <div style={{ display: 'flex', flexWrap: 'wrap', gap: 6 }}>
                  {WIPE_TARGET_LABELS.map(({ key, label }) => {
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
                  Сохранить политику защиты
                </button>
              </div>
            </div>

            <div className="security-block danger-zone" style={{ marginTop: 10 }}>
              <div className="security-block-head" style={{ color: '#cf6b63' }}>
                <AlertTriangle size={14} />
                <span>Удаление аккаунта</span>
              </div>
              <p className="security-block-desc">
                Локальное удаление стирает данные только на этом устройстве. Полное удаление
                отправляет подписанный акт уничтожения на все узлы и отзывает все ваши устройства.
              </p>

              {deleteMode === 'none' ? (
                <div style={{ display: 'flex', flexWrap: 'wrap', gap: 8 }}>
                  <button
                    type="button"
                    className="btn-ghost"
                    style={{ height: 32, fontSize: 12.5 }}
                    onClick={() => setDeleteMode('local')}
                  >
                    <Trash2 size={13} />
                    <span>Удалить с этого устройства</span>
                  </button>
                  <button
                    type="button"
                    className="btn-danger"
                    style={{ height: 32, fontSize: 12.5 }}
                    onClick={() => setDeleteMode('everywhere')}
                  >
                    <Trash2 size={13} />
                    <span>Удалить аккаунт везде</span>
                  </button>
                </div>
              ) : (
                <div style={{ display: 'flex', flexDirection: 'column', gap: 8 }}>
                  <div style={{ fontSize: 12.5, color: '#e08b84' }}>
                    {deleteMode === 'everywhere'
                      ? 'Внимание: будет опубликован необратимый акт удаления на все известные узлы!'
                      : 'Локальный профиль и база этого устройства будут удалены.'}
                  </div>
                  <div style={{ display: 'flex', gap: 8 }}>
                    <input
                      type="password"
                      className="field-input"
                      style={{ height: 34, fontSize: 12.5 }}
                      value={deleteConfirmPass}
                      onChange={(e) => setDeleteConfirmPass(e.target.value)}
                      placeholder="Подтвердите паролем устройства"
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
                      Отмена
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
                      Подтвердить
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
              Режим синхронизации зашифрованного сейфа
            </div>

            <div style={{ display: 'grid', gridTemplateColumns: '1fr 1fr', gap: 8, marginBottom: 14 }}>
              {VAULT_MODES.map((m) => {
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
                <span>Синхронизировать сейф</span>
              </button>
              <button
                type="button"
                className="btn-ghost"
                style={{ height: 32, fontSize: 12.5 }}
                onClick={onExportProfileFile}
              >
                <Download size={13} />
                <span>Экспорт .rune-profile</span>
              </button>
            </div>

            <div className="setting-row">
              <div>
                <div style={{ fontSize: 13.5, color: 'var(--text-strong)' }}>
                  Тяжёлые файлы свыше лимита узла
                </div>
                <div style={{ fontSize: 12, color: 'var(--text-muted)' }}>
                  Поведение при отправке файла больше разрешённого размера на текущем узле
                </div>
              </div>
              <div style={{ display: 'flex', gap: 6 }}>
                {(
                  [
                    ['ask', 'Спрашивать'],
                    ['p2p', 'Напрямую'],
                    ['auto', 'Авто-узел'],
                  ] as const
                ).map(([key, label]) => (
                  <button
                    type="button"
                    key={key}
                    className={fileStrategy === key ? 'btn-primary' : 'btn-ghost'}
                    style={{ height: 28, padding: '0 10px', fontSize: 12 }}
                    onClick={() => {
                      setFileStrategy(key);
                      onNotify(`Тяжёлые файлы: ${label}`);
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
                  Автопереключение релеев и зеркал
                </div>
                <div style={{ fontSize: 12, color: 'var(--text-muted)' }}>
                  При падении основного узла трафик и хранение автоматически переходят на резервный
                </div>
              </div>
              <span style={{ fontSize: 12, color: 'var(--gold-hover)' }}>Активно</span>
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
                  <span>Подключение к локальному демону</span>
                </div>
                <span className={`daemon-badge ${daemonStatus === 'connected' ? 'live' : ''}`}>
                  {daemonStatus === 'connected'
                    ? `Подключён ${daemonDetail ?? ''}`
                    : 'Автономное превью'}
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
                  placeholder="Токен из файла ipc.token"
                />
                {daemonStatus === 'connected' ? (
                  <button
                    type="button"
                    className="btn-ghost"
                    style={{ height: 32, padding: '0 12px', fontSize: 12 }}
                    onClick={onDisconnectDaemon}
                  >
                    Откл.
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
                          onNotify(err instanceof Error ? err.message : 'Ошибка подключения'),
                        )
                        .finally(() => setIpcBusy(false));
                    }}
                  >
                    {ipcBusy ? '…' : 'Подкл.'}
                  </button>
                )}
              </div>
            </div>

            <div className="setting-row">
              <div style={{ fontSize: 13, color: 'var(--text-secondary)' }}>
                Идентификатор личности
              </div>
              <span style={{ fontFamily: 'var(--font-mono)', fontSize: 12, color: 'var(--text-strong)' }}>
                {profile.runeId}
              </span>
            </div>

            <div className="setting-row">
              <div style={{ fontSize: 13, color: 'var(--text-secondary)' }}>
                Текущая группа шифрования
              </div>
              <span style={{ fontFamily: 'var(--font-mono)', fontSize: 12, color: 'var(--text-strong)' }}>
                {activeGuild.name} · эпоха #{activeGuild.mlsEpoch} · {activeGuild.primaryNode}
              </span>
            </div>

            <div className="setting-row">
              <div>
                <div style={{ fontSize: 13.5, color: 'var(--text-strong)' }}>
                  Строго приватный сетевой режим
                </div>
                <div style={{ fontSize: 12, color: 'var(--text-muted)' }}>
                  Отключить публичный поиск и чужие релеи (только прямые каналы и свой узел)
                </div>
              </div>
              <button
                type="button"
                className={strictPrivate ? 'btn-primary' : 'btn-ghost'}
                style={{ height: 28, padding: '0 11px', fontSize: 12 }}
                onClick={() => {
                  setStrictPrivate((v) => !v);
                  onNotify(
                    !strictPrivate
                      ? 'Строго приватный режим включён'
                      : 'Публичные релеи разрешены',
                  );
                }}
              >
                {strictPrivate ? 'Вкл' : 'Выкл'}
              </button>
            </div>

            <div style={{ marginTop: 14 }}>
              <div className="nav-section-title" style={{ paddingLeft: 0, marginBottom: 8 }}>
                Известные узлы ({nodes.length})
              </div>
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
                      {node.pingMs} мс · до {node.maxBlobMb} МБ · {node.uptime}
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
