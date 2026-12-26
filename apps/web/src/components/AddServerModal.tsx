import React, { useMemo, useState } from 'react';
import { Compass, QrCode, Search, Send, Server, Users, X } from 'lucide-react';
import { useI18n } from '../i18n';
import { ExploreGuildItem, Guild, NodeDescriptor } from '../types/rune';
import { GuildMark } from './RuneEmblem';

interface AddServerModalProps {
  exploreGuilds: ExploreGuildItem[];
  nodes: NodeDescriptor[];
  onClose: () => void;
  onCreateServer: (
    name: string,
    seed: string,
    joinPolicy: Guild['joinPolicy'],
    historyVisibility: 'Strict' | 'Shared',
    autoFailover: boolean,
    selectedNodeId?: string,
  ) => void;
  onJoinInvite: (inviteCode: string) => void;
  onJoinExploreGuild: (item: ExploreGuildItem) => void;
  onSubmitKnock: (item: ExploreGuildItem, introText: string) => void;
}

const POLICIES: Guild['joinPolicy'][] = ['Закрытая', 'По заявке', 'Открытая'];

export const AddServerModal: React.FC<AddServerModalProps> = ({
  exploreGuilds,
  nodes,
  onClose,
  onCreateServer,
  onJoinInvite,
  onJoinExploreGuild,
  onSubmitKnock,
}) => {
  const { locale, t, policyLabel } = useI18n();
  const [tab, setTab] = useState<'create' | 'join' | 'explore'>('create');
  const [serverName, setServerName] = useState('');
  const [joinPolicy, setJoinPolicy] = useState<Guild['joinPolicy']>('Закрытая');
  const [historyVisibility, setHistoryVisibility] = useState<'Strict' | 'Shared'>('Strict');
  const [autoFailover, setAutoFailover] = useState(true);
  const [selectedNodeId, setSelectedNodeId] = useState<string>(
    nodes.find((n) => n.isHome)?.id ?? nodes[0]?.id ?? '',
  );
  const [inviteInput, setInviteInput] = useState('');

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
        g.tags.some((tag) => tag.toLowerCase().includes(q)),
    );
  }, [exploreGuilds, exploreQuery]);

  const handleCreate = (e: React.FormEvent) => {
    e.preventDefault();
    const trimmed = serverName.trim();
    if (!trimmed) return;
    onCreateServer(
      trimmed,
      `guild-${trimmed.toLowerCase()}-${Date.now()}`,
      joinPolicy,
      historyVisibility,
      autoFailover,
      selectedNodeId || undefined,
    );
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
      <div
        className={`modal-card ${tab === 'explore' ? 'wide' : ''}`}
        role="dialog"
        aria-modal="true"
        aria-label={t('guildModalTitle')}
        onClick={(e) => e.stopPropagation()}
      >
        <div className="modal-head">
          <h2 className="modal-title">{t('guildModalTitle')}</h2>
          <button type="button" className="icon-btn" onClick={onClose} aria-label={t('close')}>
            <X size={16} />
          </button>
        </div>

        <div className="modal-tabs">
          <button
            type="button"
            className={`modal-tab ${tab === 'create' ? 'active' : ''}`}
            onClick={() => setTab('create')}
          >
            {t('tabCreate')}
          </button>
          <button
            type="button"
            className={`modal-tab ${tab === 'join' ? 'active' : ''}`}
            onClick={() => setTab('join')}
          >
            {t('tabByRune')}
          </button>
          <button
            type="button"
            className={`modal-tab ${tab === 'explore' ? 'active' : ''}`}
            onClick={() => setTab('explore')}
          >
            {t('tabExplore')}
          </button>
        </div>

        {tab === 'create' && (
          <form onSubmit={handleCreate} style={{ display: 'flex', flexDirection: 'column', gap: 14 }}>
            <div style={{ fontSize: 12, color: 'var(--text-muted)', lineHeight: 1.45 }}>
              {locale === 'en'
                ? 'A unique 3D Guild Rune is generated automatically from the guild cryptographic key. You can also set a custom avatar later in Guild Settings.'
                : 'Уникальная 3D-руна гильдии генерируется автоматически из её криптографического ключа. Свой аватар можно загрузить в настройках гильдии.'}
            </div>

            <div>
              <div className="nav-section-title" style={{ paddingLeft: 2, marginBottom: 6 }}>
                {t('nameLabel')}
              </div>
              <input
                className="field-input"
                value={serverName}
                onChange={(e) => setServerName(e.target.value)}
                placeholder={t('guildNamePlaceholder')}
                autoFocus
              />
            </div>

            <div>
              <div className="nav-section-title" style={{ paddingLeft: 2, marginBottom: 8 }}>
                {t('joinPolicyLabel')}
              </div>
              <div style={{ display: 'flex', gap: 8, flexWrap: 'wrap' }}>
                {POLICIES.map((p) => (
                  <button
                    type="button"
                    key={p}
                    className={`profile-btn ${joinPolicy === p ? 'active' : ''}`}
                    style={{ justifyContent: 'center', fontSize: 12.5, padding: '7px 10px' }}
                    onClick={() => setJoinPolicy(p)}
                  >
                    {policyLabel(p)}
                  </button>
                ))}
              </div>
              <div style={{ fontSize: 11.5, color: 'var(--text-muted)', marginTop: 6, lineHeight: 1.45 }}>
                {joinPolicy === 'Закрытая'
                  ? locale === 'en'
                    ? 'Hidden from search & Explore. Only invited users with a signed guild rune can join.'
                    : 'Скрыта из поиска и каталога «Обзор». Вход строго по личному инвайту (руне) от участника.'
                  : joinPolicy === 'По заявке'
                    ? locale === 'en'
                      ? 'Listed in Explore search. Anyone can send an intro knock request; admins approve or reject.'
                      : 'Видна в каталоге «Обзор». Любой может подать заявку со вступительным текстом — вход после одобрения админа.'
                    : locale === 'en'
                      ? 'Listed in Explore search. Anyone can join instantly in 1 click without approval.'
                      : 'Видна в каталоге «Обзор». Любой может присоединиться мгновенно в 1 клик без одобрения.'}
              </div>
            </div>

            <div>
              <div className="nav-section-title" style={{ paddingLeft: 2, marginBottom: 8 }}>
                {t('historyVisLabel')}
              </div>
              <div style={{ display: 'grid', gridTemplateColumns: '1fr 1fr', gap: 8 }}>
                <button
                  type="button"
                  className={`profile-btn ${historyVisibility === 'Strict' ? 'active' : ''}`}
                  style={{ justifyContent: 'center', fontSize: 12, padding: '7px 10px' }}
                  onClick={() => setHistoryVisibility('Strict')}
                >
                  {t('historyStrict')}
                </button>
                <button
                  type="button"
                  className={`profile-btn ${historyVisibility === 'Shared' ? 'active' : ''}`}
                  style={{ justifyContent: 'center', fontSize: 12, padding: '7px 10px' }}
                  onClick={() => setHistoryVisibility('Shared')}
                >
                  {t('historyShared')}
                </button>
              </div>
            </div>

            {nodes.length > 0 && (
              <div>
                <div className="nav-section-title" style={{ paddingLeft: 2, marginBottom: 6 }}>
                  {locale === 'en' ? 'Hosting Node' : 'Нода хранения гильдии'}
                </div>
                <div style={{ display: 'flex', flexDirection: 'column', gap: 6 }}>
                  {nodes.map((node) => {
                    const active = node.id === selectedNodeId;
                    return (
                      <button
                        type="button"
                        key={node.id}
                        className="selectable-row"
                        style={{
                          padding: '7px 11px',
                          borderColor: active ? 'var(--gold-border)' : 'var(--border)',
                          background: active ? 'var(--gold-soft)' : 'var(--bg-canvas)',
                        }}
                        onClick={() => setSelectedNodeId(node.id)}
                      >
                        <Server size={13} color={active ? 'var(--gold-hover)' : 'var(--text-muted)'} />
                        <div style={{ minWidth: 0, flex: 1 }}>
                          <div style={{ fontSize: 12.5, color: 'var(--text-strong)', fontWeight: 500 }}>
                            {node.name}
                            {node.isHome ? (locale === 'en' ? ' · Primary' : ' · Основная') : ''}
                          </div>
                          <div style={{ fontSize: 11, fontFamily: 'var(--font-mono)', color: 'var(--text-muted)' }}>
                            {node.address}
                          </div>
                        </div>
                      </button>
                    );
                  })}
                </div>
              </div>
            )}

            <label className="checkbox-row">
              <input
                type="checkbox"
                checked={autoFailover}
                onChange={(e) => setAutoFailover(e.target.checked)}
              />
              <span>{t('autoFailoverCheck')}</span>
            </label>

            <div style={{ display: 'flex', justifyContent: 'flex-end', gap: 8 }}>
              <button type="button" className="btn-ghost" onClick={onClose}>
                {t('cancel')}
              </button>
              <button type="submit" className="btn-primary" disabled={!serverName.trim()}>
                {t('createGuildBtn')}
              </button>
            </div>
          </form>
        )}

        {tab === 'join' && (
          <form onSubmit={handleJoin} style={{ display: 'flex', flexDirection: 'column', gap: 16 }}>
            <p style={{ margin: 0, fontSize: 13, color: 'var(--text-secondary)' }}>
              {t('joinByRuneDescBefore')}
              <code>rune://guild/...</code>
              {t('joinByRuneDescMid')}
              <code>rune://node/...</code>
              {t('joinByRuneDescAfter')}
            </p>

            <input
              className="field-input"
              value={inviteInput}
              onChange={(e) => setInviteInput(e.target.value)}
              placeholder={t('joinByRunePlaceholder')}
              autoFocus
            />

            <div className="modal-footer-wrap">
              <button
                type="button"
                className="btn-ghost"
                onClick={() => {
                  navigator.clipboard
                    ?.readText()
                    .then((text) => {
                      const trimmed = text.trim();
                      if (trimmed) setInviteInput(trimmed);
                    })
                    .catch(() => {});
                }}
              >
                <QrCode size={14} />
                <span>{t('scanCodeBtn')}</span>
              </button>

              <div className="modal-footer-right-group">
                <button type="button" className="btn-ghost" onClick={onClose}>
                  {t('cancel')}
                </button>
                <button type="submit" className="btn-primary" disabled={!inviteInput.trim()}>
                  {t('join')}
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
                placeholder={t('explorePlaceholder')}
                autoFocus
              />
            </div>

            {knockTarget ? (
              <div className="security-block">
                <div className="security-block-head">
                  <Compass size={14} color="var(--gold-hover)" />
                  <span>
                    {t('knockHeading')} «{knockTarget.name}»
                  </span>
                </div>
                <p className="security-block-desc">{t('knockDesc')}</p>
                <textarea
                  className="field-textarea"
                  rows={3}
                  value={knockIntro}
                  onChange={(e) => setKnockIntro(e.target.value)}
                  placeholder={t('knockPlaceholder')}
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
                    {t('back')}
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
                    <span>{t('sendKnockBtn')}</span>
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
                            <span>· {policyLabel(item.joinPolicy)}</span>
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
                          {t('joinPublicBtn')}
                        </button>
                      ) : (
                        <button
                          type="button"
                          className="btn-ghost"
                          style={{ height: 30, padding: '0 12px', fontSize: 12 }}
                          onClick={() => setKnockTarget(item)}
                        >
                          {t('applyKnockBtn')}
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
