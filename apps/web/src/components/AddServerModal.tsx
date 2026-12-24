import React, { useState } from 'react';
import { QrCode, X } from 'lucide-react';
import { Guild } from '../types/rune';
import { GuildMark } from './RuneEmblem';

interface AddServerModalProps {
  onClose: () => void;
  onCreateServer: (
    name: string,
    seed: string,
    joinPolicy: Guild['joinPolicy'],
    historyVisibility: 'Strict' | 'Shared',
  ) => void;
  onJoinInvite: (inviteCode: string) => void;
}

const SIGIL_SEEDS = [
  'guild-kronverk-01',
  'guild-runeforge-02',
  'guild-northwatch-03',
  'guild-citadel-04',
];

const POLICIES: Guild['joinPolicy'][] = ['Закрытый', 'По приглашению', 'Открытый'];

export const AddServerModal: React.FC<AddServerModalProps> = ({
  onClose,
  onCreateServer,
  onJoinInvite,
}) => {
  const [tab, setTab] = useState<'create' | 'join'>('create');
  const [serverName, setServerName] = useState('');
  const [sigilSeed, setSigilSeed] = useState(SIGIL_SEEDS[0]);
  const [joinPolicy, setJoinPolicy] = useState<Guild['joinPolicy']>('Закрытый');
  const [historyVisibility, setHistoryVisibility] = useState<'Strict' | 'Shared'>('Strict');
  const [inviteInput, setInviteInput] = useState('');

  const handleCreate = (e: React.FormEvent) => {
    e.preventDefault();
    const trimmed = serverName.trim();
    if (!trimmed) return;
    onCreateServer(trimmed, sigilSeed, joinPolicy, historyVisibility);
    onClose();
  };

  const handleJoin = (e: React.FormEvent) => {
    e.preventDefault();
    const trimmed = inviteInput.trim();
    if (!trimmed) return;
    onJoinInvite(trimmed);
    onClose();
  };

  return (
    <div className="modal-backdrop" onClick={onClose}>
      <div className="modal-card" onClick={(e) => e.stopPropagation()}>
        <div className="modal-head">
          <h2 className="modal-title">Гильдия</h2>
          <button type="button" className="icon-btn" onClick={onClose} aria-label="Закрыть">
            <X size={16} />
          </button>
        </div>

        <div className="modal-tabs">
          <button
            type="button"
            className={`modal-tab ${tab === 'create' ? 'active' : ''}`}
            onClick={() => setTab('create')}
          >
            Создать
          </button>
          <button
            type="button"
            className={`modal-tab ${tab === 'join' ? 'active' : ''}`}
            onClick={() => setTab('join')}
          >
            Войти по руне
          </button>
        </div>

        {tab === 'create' ? (
          <form onSubmit={handleCreate} style={{ display: 'flex', flexDirection: 'column', gap: 15 }}>
            <div>
              <div className="nav-section-title" style={{ paddingLeft: 2, marginBottom: 8 }}>
                Символ гильдии
              </div>
              <div style={{ display: 'flex', gap: 10 }}>
                {SIGIL_SEEDS.map((seed) => {
                  const selected = sigilSeed === seed;
                  return (
                    <button
                      type="button"
                      key={seed}
                      className={`rail-circle-btn ${selected ? 'active' : ''}`}
                      onClick={() => setSigilSeed(seed)}
                    >
                      <GuildMark seed={seed} size={19} active={selected} />
                    </button>
                  );
                })}
              </div>
            </div>

            <div>
              <div className="nav-section-title" style={{ paddingLeft: 2, marginBottom: 6 }}>
                Название
              </div>
              <input
                className="field-input"
                value={serverName}
                onChange={(e) => setServerName(e.target.value)}
                placeholder="Например, Северный круг"
                autoFocus
              />
            </div>

            <div>
              <div className="nav-section-title" style={{ paddingLeft: 2, marginBottom: 8 }}>
                Политика входа
              </div>
              <div style={{ display: 'flex', gap: 8 }}>
                {POLICIES.map((p) => (
                  <button
                    type="button"
                    key={p}
                    className={`profile-btn ${joinPolicy === p ? 'active' : ''}`}
                    style={{ justifyContent: 'center', fontSize: 12.5, padding: '7px 10px' }}
                    onClick={() => setJoinPolicy(p)}
                  >
                    {p}
                  </button>
                ))}
              </div>
            </div>

            <div>
              <div className="nav-section-title" style={{ paddingLeft: 2, marginBottom: 8 }}>
                История для новых участников
              </div>
              <div style={{ display: 'grid', gridTemplateColumns: '1fr 1fr', gap: 8 }}>
                <button
                  type="button"
                  className={`profile-btn ${historyVisibility === 'Strict' ? 'active' : ''}`}
                  style={{ justifyContent: 'center', fontSize: 12, padding: '7px 10px' }}
                  onClick={() => setHistoryVisibility('Strict')}
                >
                  Только новые (Strict)
                </button>
                <button
                  type="button"
                  className={`profile-btn ${historyVisibility === 'Shared' ? 'active' : ''}`}
                  style={{ justifyContent: 'center', fontSize: 12, padding: '7px 10px' }}
                  onClick={() => setHistoryVisibility('Shared')}
                >
                  Общая история (Shared)
                </button>
              </div>
            </div>

            <p style={{ margin: 0, fontSize: 12, color: 'var(--text-muted)' }}>
              OpenMLS-группа, подписанный манифест GuildConfig и репликация настроятся автоматически.
            </p>

            <div style={{ display: 'flex', justifyContent: 'flex-end', gap: 8 }}>
              <button type="button" className="btn-ghost" onClick={onClose}>
                Отмена
              </button>
              <button type="submit" className="btn-primary" disabled={!serverName.trim()}>
                Создать гильдию
              </button>
            </div>
          </form>
        ) : (
          <form onSubmit={handleJoin} style={{ display: 'flex', flexDirection: 'column', gap: 16 }}>
            <p style={{ margin: 0, fontSize: 13, color: 'var(--text-secondary)' }}>
              Вставьте руну гильдии (<code>rune://guild/...</code>), узел (<code>rune://node/...</code>)
              или отсканируйте рунический QR-код от друга.
            </p>

            <input
              className="field-input"
              value={inviteInput}
              onChange={(e) => setInviteInput(e.target.value)}
              placeholder="rune://guild/... или rune://node/..."
              autoFocus
            />

            <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', gap: 8 }}>
              <button
                type="button"
                className="btn-ghost"
                onClick={() => {
                  onJoinInvite('rune://guild/qr-scan@frost.rune.local');
                  onClose();
                }}
              >
                <QrCode size={14} />
                <span>Сканировать QR</span>
              </button>

              <div style={{ display: 'flex', gap: 8 }}>
                <button type="button" className="btn-ghost" onClick={onClose}>
                  Отмена
                </button>
                <button type="submit" className="btn-primary" disabled={!inviteInput.trim()}>
                  Войти
                </button>
              </div>
            </div>
          </form>
        )}
      </div>
    </div>
  );
};
