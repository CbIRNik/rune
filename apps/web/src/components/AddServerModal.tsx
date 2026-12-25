import React, { useMemo, useState } from 'react';
import { Compass, QrCode, Search, Send, Users, X } from 'lucide-react';
import { ExploreGuildItem, Guild } from '../types/rune';
import { GuildMark } from './RuneEmblem';

interface AddServerModalProps {
  exploreGuilds: ExploreGuildItem[];
  onClose: () => void;
  onCreateServer: (
    name: string,
    seed: string,
    joinPolicy: Guild['joinPolicy'],
    historyVisibility: 'Strict' | 'Shared',
    autoFailover: boolean,
  ) => void;
  onJoinInvite: (inviteCode: string) => void;
  onJoinExploreGuild: (item: ExploreGuildItem) => void;
  onSubmitKnock: (item: ExploreGuildItem, introText: string) => void;
}

const SIGIL_SEEDS = [
  'guild-kronverk-01',
  'guild-runeforge-02',
  'guild-northwatch-03',
  'guild-citadel-04',
];

const POLICIES: Guild['joinPolicy'][] = ['Закрытая', 'По заявке', 'Открытая'];

export const AddServerModal: React.FC<AddServerModalProps> = ({
  exploreGuilds,
  onClose,
  onCreateServer,
  onJoinInvite,
  onJoinExploreGuild,
  onSubmitKnock,
}) => {
  const [tab, setTab] = useState<'create' | 'join' | 'explore'>('create');
  const [serverName, setServerName] = useState('');
  const [sigilSeed, setSigilSeed] = useState(SIGIL_SEEDS[0]);
  const [joinPolicy, setJoinPolicy] = useState<Guild['joinPolicy']>('Закрытая');
  const [historyVisibility, setHistoryVisibility] = useState<'Strict' | 'Shared'>('Strict');
  const [autoFailover, setAutoFailover] = useState(true);
  const [inviteInput, setInviteInput] = useState('');

  // Explore state
  const [exploreQuery, setExploreQuery] = useState('');
  const [knockTarget, setKnockTarget] = useState<ExploreGuildItem | null>(null);
  const [knockIntro, setKnockIntro] = useState('');

  const filteredExplore = useMemo(() => {
    const q = exploreQuery.trim().toLowerCase();
    if (!q) return exploreGuilds;
    return exploreGuilds.filter(
      (g) =>
        g.name.toLowerCase().includes(q) ||
        g.description.toLowerCase().includes(q) ||
        g.tags.some((t) => t.toLowerCase().includes(q)),
    );
  }, [exploreGuilds, exploreQuery]);

  const handleCreate = (e: React.FormEvent) => {
    e.preventDefault();
    const trimmed = serverName.trim();
    if (!trimmed) return;
    onCreateServer(trimmed, sigilSeed, joinPolicy, historyVisibility, autoFailover);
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
      <div className={`modal-card ${tab === 'explore' ? 'wide' : ''}`} onClick={(e) => e.stopPropagation()}>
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
            По руне
          </button>
          <button
            type="button"
            className={`modal-tab ${tab === 'explore' ? 'active' : ''}`}
            onClick={() => setTab('explore')}
          >
            Обзор
          </button>
        </div>

        {tab === 'create' && (
          <form onSubmit={handleCreate} style={{ display: 'flex', flexDirection: 'column', gap: 14 }}>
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
                  Только новые сообщения
                </button>
                <button
                  type="button"
                  className={`profile-btn ${historyVisibility === 'Shared' ? 'active' : ''}`}
                  style={{ justifyContent: 'center', fontSize: 12, padding: '7px 10px' }}
                  onClick={() => setHistoryVisibility('Shared')}
                >
                  Общая история
                </button>
              </div>
            </div>

            <label className="checkbox-row">
              <input
                type="checkbox"
                checked={autoFailover}
                onChange={(e) => setAutoFailover(e.target.checked)}
              />
              <span>Автоматический переезд на резервный узел при падении основного</span>
            </label>

            <div style={{ display: 'flex', justifyContent: 'flex-end', gap: 8 }}>
              <button type="button" className="btn-ghost" onClick={onClose}>
                Отмена
              </button>
              <button type="submit" className="btn-primary" disabled={!serverName.trim()}>
                Создать гильдию
              </button>
            </div>
          </form>
        )}

        {tab === 'join' && (
          <form onSubmit={handleJoin} style={{ display: 'flex', flexDirection: 'column', gap: 16 }}>
            <p style={{ margin: 0, fontSize: 13, color: 'var(--text-secondary)' }}>
              Вставьте руну гильдии (<code>rune://guild/...</code>), адрес узла (<code>rune://node/...</code>)
              или отсканируйте рунический код от друга.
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
                <span>Сканировать код</span>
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

        {tab === 'explore' && (
          <div style={{ display: 'flex', flexDirection: 'column', gap: 12 }}>
            <div className="sidebar-search" style={{ height: 36 }}>
              <Search size={13.5} />
              <input
                value={exploreQuery}
                onChange={(e) => setExploreQuery(e.target.value)}
                placeholder="Поиск публичных гильдий по названию или тегам..."
                autoFocus
              />
            </div>

            {knockTarget ? (
              <div className="security-block">
                <div className="security-block-head">
                  <Compass size={14} color="var(--gold-hover)" />
                  <span>Заявка на вступление: «{knockTarget.name}»</span>
                </div>
                <p className="security-block-desc">
                  Заявка будет подписана вашим ключом личности и отправлена администраторам гильдии.
                </p>
                <textarea
                  className="field-textarea"
                  rows={3}
                  value={knockIntro}
                  onChange={(e) => setKnockIntro(e.target.value)}
                  placeholder="Коротко напишите о себе или зачем хотите вступить..."
                />
                <div style={{ display: 'flex', justifyContent: 'flex-end', gap: 8, marginTop: 10 }}>
                  <button
                    type="button"
                    className="btn-ghost"
                    style={{ height: 32 }}
                    onClick={() => {
                      setKnockTarget(null);
                      setKnockIntro('');
                    }}
                  >
                    Назад
                  </button>
                  <button
                    type="button"
                    className="btn-primary"
                    style={{ height: 32 }}
                    disabled={!knockIntro.trim()}
                    onClick={() => {
                      onSubmitKnock(knockTarget, knockIntro.trim());
                      setKnockTarget(null);
                      setKnockIntro('');
                      onClose();
                    }}
                  >
                    <Send size={13} />
                    <span>Отправить заявку</span>
                  </button>
                </div>
              </div>
            ) : (
              <div style={{ display: 'flex', flexDirection: 'column', gap: 8 }}>
                {filteredExplore.map((item) => (
                  <div key={item.id} className="explore-guild-card">
                    <div className="explore-guild-top">
                      <div style={{ display: 'flex', alignItems: 'center', gap: 11, minWidth: 0 }}>
                        <span className="rail-circle-btn" style={{ width: 36, height: 36, flexShrink: 0 }}>
                          <GuildMark seed={item.runeSeed} size={17} active />
                        </span>
                        <div style={{ minWidth: 0 }}>
                          <div style={{ fontSize: 13.5, fontWeight: 500, color: 'var(--text-strong)' }}>
                            {item.name}
                          </div>
                          <div style={{ fontSize: 11.5, color: 'var(--text-muted)', display: 'flex', alignItems: 'center', gap: 8 }}>
                            <span style={{ display: 'inline-flex', alignItems: 'center', gap: 4 }}>
                              <Users size={11} />
                              {item.memberCount}
                            </span>
                            <span>· {item.joinPolicy}</span>
                            <span style={{ fontFamily: 'var(--font-mono)' }}>· {item.primaryNode}</span>
                          </div>
                        </div>
                      </div>

                      {item.joinPolicy === 'Открытая' ? (
                        <button
                          type="button"
                          className="btn-primary"
                          style={{ height: 30, padding: '0 13px', fontSize: 12 }}
                          onClick={() => {
                            onJoinExploreGuild(item);
                            onClose();
                          }}
                        >
                          Вступить
                        </button>
                      ) : (
                        <button
                          type="button"
                          className="btn-ghost"
                          style={{ height: 30, padding: '0 12px', fontSize: 12 }}
                          onClick={() => setKnockTarget(item)}
                        >
                          Подать заявку
                        </button>
                      )}
                    </div>

                    <p style={{ margin: '8px 0 8px', fontSize: 12.5, color: 'var(--text-secondary)', lineHeight: 1.45 }}>
                      {item.description}
                    </p>

                    <div style={{ display: 'flex', flexWrap: 'wrap', gap: 5 }}>
                      {item.tags.map((tag) => (
                        <span key={tag} className="explore-tag">
                          #{tag}
                        </span>
                      ))}
                    </div>
                  </div>
                ))}
              </div>
            )}
          </div>
        )}
      </div>
    </div>
  );
};
