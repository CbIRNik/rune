import React, { useState } from 'react';
import { X } from 'lucide-react';
import {
  Guild,
  LocalProfile,
  NodeDescriptor,
  PRIVACY_META,
  PrivacyLevel,
} from '../types/rune';
import { PrivacyIcon } from './PrivacyIcon';

interface SettingsModalProps {
  profile: LocalProfile;
  activeGuild: Guild;
  nodes: NodeDescriptor[];
  antiSpyDefault: boolean;
  onToggleAntiSpyDefault: () => void;
  onClose: () => void;
  onNotify: (msg: string) => void;
}

const LEVELS: PrivacyLevel[] = ['common', 'shadow', 'secret', 'super_secret'];

export const SettingsModal: React.FC<SettingsModalProps> = ({
  profile,
  activeGuild,
  nodes,
  antiSpyDefault,
  onToggleAntiSpyDefault,
  onClose,
  onNotify,
}) => {
  const [tab, setTab] = useState<'privacy' | 'auto' | 'advanced'>('privacy');
  const [vaultMode, setVaultMode] = useState<'auto' | 'manual' | 'off'>('auto');
  const [fileStrategy, setFileStrategy] = useState<'auto' | 'p2p' | 'external'>('auto');
  const [strictPrivate, setStrictPrivate] = useState(false);

  return (
    <div className="modal-backdrop" onClick={onClose}>
      <div className="modal-card wide" onClick={(e) => e.stopPropagation()}>
        <div className="modal-head">
          <h2 className="modal-title">Настройки</h2>
          <button type="button" className="icon-btn" onClick={onClose} aria-label="Закрыть">
            <X size={16} />
          </button>
        </div>

        <div className="modal-tabs">
          <button
            type="button"
            className={`modal-tab ${tab === 'privacy' ? 'active' : ''}`}
            onClick={() => setTab('privacy')}
          >
            Приватность и иконки
          </button>
          <button
            type="button"
            className={`modal-tab ${tab === 'auto' ? 'active' : ''}`}
            onClick={() => setTab('auto')}
          >
            Автоматизация
          </button>
          <button
            type="button"
            className={`modal-tab ${tab === 'advanced' ? 'active' : ''}`}
            onClick={() => setTab('advanced')}
          >
            Для продвинутых
          </button>
        </div>

        {tab === 'privacy' && (
          <div className="modal-tab-body" key="privacy">
            <div className="nav-section-title" style={{ paddingLeft: 0, marginBottom: 10 }}>
              Расшифровка иконок сообщений и цветов чатов
            </div>

            <div style={{ display: 'flex', flexDirection: 'column', gap: 10, marginBottom: 18 }}>
              {LEVELS.map((level) => {
                const meta = PRIVACY_META[level];
                return (
                  <div
                    key={level}
                    style={{
                      display: 'flex',
                      alignItems: 'flex-start',
                      gap: 12,
                      padding: '11px 13px',
                      borderRadius: 10,
                      border: '1px solid var(--border)',
                    }}
                  >
                    <span
                      style={{
                        width: 28,
                        height: 28,
                        borderRadius: '9999px',
                        border: `1px solid ${meta.colorVar}`,
                        display: 'inline-flex',
                        alignItems: 'center',
                        justifyContent: 'center',
                        flexShrink: 0,
                        marginTop: 1,
                      }}
                    >
                      <PrivacyIcon level={level} size={13} />
                    </span>
                    <div>
                      <div style={{ fontSize: 13.5, fontWeight: 500, color: 'var(--text-strong)' }}>
                        {meta.title}
                      </div>
                      <div style={{ fontSize: 12.5, color: 'var(--text-muted)', marginTop: 2 }}>
                        {meta.fullDesc}
                      </div>
                    </div>
                  </div>
                );
              })}
            </div>

            <div className="setting-row">
              <div>
                <div style={{ fontSize: 13.5, color: 'var(--text-strong)' }}>
                  Антишпион-блюр по умолчанию
                </div>
                <div style={{ fontSize: 12, color: 'var(--text-muted)' }}>
                  Размывать сообщения в Secret и Super Secret чатах до наведения курсора
                </div>
              </div>
              <button
                type="button"
                className={antiSpyDefault ? 'btn-primary' : 'btn-ghost'}
                style={{ height: 30, fontSize: 12 }}
                onClick={onToggleAntiSpyDefault}
              >
                {antiSpyDefault ? 'Включено' : 'Выключено'}
              </button>
            </div>
          </div>
        )}

        {tab === 'auto' && (
          <div className="modal-tab-body" key="auto">
            <div className="setting-row">
              <div>
                <div style={{ fontSize: 13.5, color: 'var(--text-strong)' }}>
                  Автоматический сейф профиля
                </div>
                <div style={{ fontSize: 12, color: 'var(--text-muted)' }}>
                  Список друзей и серверов шифруется и сохраняется автоматически при каждом изменении
                </div>
              </div>
              <span style={{ fontSize: 12, color: 'var(--gold-hover)' }}>Авто</span>
            </div>

            <div className="setting-row">
              <div>
                <div style={{ fontSize: 13.5, color: 'var(--text-strong)' }}>
                  Автовыбор доставки файлов
                </div>
                <div style={{ fontSize: 12, color: 'var(--text-muted)' }}>
                  Лёгкие файлы хранятся на ноде, тяжёлые передаются напрямую по P2P без лишних запросов
                </div>
              </div>
              <span style={{ fontSize: 12, color: 'var(--gold-hover)' }}>Авто</span>
            </div>

            <div className="setting-row">
              <div>
                <div style={{ fontSize: 13.5, color: 'var(--text-strong)' }}>
                  Автопереключение релеев и зеркал
                </div>
                <div style={{ fontSize: 12, color: 'var(--text-muted)' }}>
                  При падении основного узла соединение бесшовно переходит на резервное зеркало
                </div>
              </div>
              <span style={{ fontSize: 12, color: 'var(--gold-hover)' }}>Авто</span>
            </div>
          </div>
        )}

        {tab === 'advanced' && (
          <div className="modal-tab-body" key="advanced">
            <div className="setting-row">
              <div>
                <div style={{ fontSize: 13, color: 'var(--text-secondary)' }}>
                  Идентификатор личности (RuneId)
                </div>
              </div>
              <span style={{ fontFamily: 'var(--font-mono)', fontSize: 12, color: 'var(--text-strong)' }}>
                {profile.runeId}
              </span>
            </div>

            <div className="setting-row">
              <div>
                <div style={{ fontSize: 13, color: 'var(--text-secondary)' }}>
                  Текущая группа OpenMLS
                </div>
              </div>
              <span style={{ fontFamily: 'var(--font-mono)', fontSize: 12, color: 'var(--text-strong)' }}>
                {activeGuild.name} · epoch #{activeGuild.mlsEpoch} · {activeGuild.primaryNode}
              </span>
            </div>

            <div className="setting-row">
              <div>
                <div style={{ fontSize: 13.5, color: 'var(--text-strong)' }}>
                  Режим хранения сейфа (Vault)
                </div>
                <div style={{ fontSize: 12, color: 'var(--text-muted)' }}>
                  Ручное переопределение автоматической синхронизации
                </div>
              </div>
              <div style={{ display: 'flex', gap: 6 }}>
                {(
                  [
                    ['auto', 'Авто'],
                    ['manual', 'Ручной'],
                    ['off', 'Оффлайн'],
                  ] as const
                ).map(([key, label]) => (
                  <button
                    type="button"
                    key={key}
                    className={vaultMode === key ? 'btn-primary' : 'btn-ghost'}
                    style={{ height: 28, padding: '0 10px', fontSize: 12 }}
                    onClick={() => {
                      setVaultMode(key);
                      onNotify(`Сейф: ${label}`);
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
                  Передача тяжёлых файлов (&gt; 25 МБ)
                </div>
              </div>
              <div style={{ display: 'flex', gap: 6 }}>
                {(
                  [
                    ['auto', 'Авто'],
                    ['p2p', 'Только P2P'],
                    ['external', 'Внешняя нода'],
                  ] as const
                ).map(([key, label]) => (
                  <button
                    type="button"
                    key={key}
                    className={fileStrategy === key ? 'btn-primary' : 'btn-ghost'}
                    style={{ height: 28, padding: '0 10px', fontSize: 12 }}
                    onClick={() => {
                      setFileStrategy(key);
                      onNotify(`Файлы: ${label}`);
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
                  Строго приватный сетевой режим
                </div>
                <div style={{ fontSize: 12, color: 'var(--text-muted)' }}>
                  Отключить DHT и публичные релеи (только P2P и домашняя нода)
                </div>
              </div>
              <button
                type="button"
                className={strictPrivate ? 'btn-primary' : 'btn-ghost'}
                style={{ height: 28, padding: '0 11px', fontSize: 12 }}
                onClick={() => {
                  setStrictPrivate((v) => !v);
                  onNotify(!strictPrivate ? 'Строго приватный режим включён' : 'Публичные релеи разрешены');
                }}
              >
                {strictPrivate ? 'Вкл' : 'Выкл'}
              </button>
            </div>

            <div style={{ marginTop: 14 }}>
              <div className="nav-section-title" style={{ paddingLeft: 0, marginBottom: 8 }}>
                Активные ноды ({nodes.length})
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
                      {node.pingMs} ms · ≤{node.maxBlobMb} МБ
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
