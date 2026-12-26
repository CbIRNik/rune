import React, { useMemo, useState } from 'react';
import {
  Check,
  Forward,
  Hash,
  Lock,
  Search,
  Server,
  Users,
  X,
} from 'lucide-react';
import { useI18n } from '../i18n';
import {
  ChatMessage,
  Contact,
  DirectChat,
  GroupChat,
  Guild,
  NodeDescriptor,
  PrivacyLevel,
} from '../types/rune';
import { PrivacyIcon } from './PrivacyIcon';
import { AvatarMark } from './RuneEmblem';

interface CreateGroupModalProps {
  contacts: Contact[];
  nodes: NodeDescriptor[];
  privacyModesEnabled?: boolean;
  initialMemberIds?: string[];
  onClose: () => void;
  onCreateGroup: (
    name: string,
    members: Contact[],
    chatType: Exclude<PrivacyLevel, 'super_secret'>,
    selectedNodeId?: string,
  ) => void;
}

const GROUP_LEVELS: Array<Exclude<PrivacyLevel, 'super_secret'>> = [
  'common',
  'shadow',
  'secret',
];

export const CreateGroupModal: React.FC<CreateGroupModalProps> = ({
  contacts,
  nodes,
  privacyModesEnabled = true,
  initialMemberIds,
  onClose,
  onCreateGroup,
}) => {
  const { locale, t, privacyMeta, statusLabel } = useI18n();
  const available = useMemo(() => contacts.filter((c) => !c.blocked), [contacts]);
  const [name, setName] = useState('');
  const [selectedIds, setSelectedIds] = useState<string[]>(() => {
    if (initialMemberIds && initialMemberIds.length > 0) return initialMemberIds;
    return available.slice(0, 2).map((c) => c.id);
  });
  const [chatType, setChatType] = useState<Exclude<PrivacyLevel, 'super_secret'>>('common');
  const [selectedNodeId, setSelectedNodeId] = useState<string>(
    nodes.find((n) => n.isHome)?.id ?? nodes[0]?.id ?? '',
  );

  const toggleContact = (id: string) => {
    setSelectedIds((prev) =>
      prev.includes(id) ? prev.filter((x) => x !== id) : [...prev, id],
    );
  };

  const handleSubmit = (e: React.FormEvent) => {
    e.preventDefault();
    const chosen = available.filter((c) => selectedIds.includes(c.id));
    if (!name.trim() || chosen.length === 0) return;
    const effectiveType = privacyModesEnabled ? chatType : 'common';
    onCreateGroup(
      name.trim(),
      chosen,
      effectiveType,
      effectiveType === 'common' ? selectedNodeId || undefined : undefined,
    );
    onClose();
  };

  return (
    <div className="modal-backdrop" onClick={onClose}>
      <div className="modal-card" role="dialog" aria-modal="true" onClick={(e) => e.stopPropagation()}>
        <div className="modal-head">
          <h2 className="modal-title">{t('createGroupModalTitle')}</h2>
          <button type="button" className="icon-btn" onClick={onClose} aria-label={t('close')}>
            <X size={16} />
          </button>
        </div>

        <form onSubmit={handleSubmit} style={{ display: 'flex', flexDirection: 'column', gap: 14 }}>
          <div>
            <div className="nav-section-title" style={{ paddingLeft: 2, marginBottom: 6 }}>
              {t('groupNameLabel')}
            </div>
            <input
              className="field-input"
              value={name}
              onChange={(e) => setName(e.target.value)}
              placeholder={t('groupNamePlaceholder')}
              autoFocus
            />
          </div>

          <div>
            <div className="nav-section-title" style={{ paddingLeft: 2, marginBottom: 6 }}>
              {t('groupMembersLabel')} ({selectedIds.length})
            </div>
            <div className="contact-vertical-list">
              {available.map((contact) => {
                const selected = selectedIds.includes(contact.id);
                return (
                  <button
                    type="button"
                    key={contact.id}
                    className={`contact-list-row ${selected ? 'active' : ''}`}
                    onClick={() => toggleContact(contact.id)}
                  >
                    <div className="avatar-wrap">
                      <AvatarMark
                        name={contact.displayName}
                        crystalSeed={contact.runeId || contact.id}
                        avatarUrl={contact.avatarUrl}
                        size={26}
                      />
                      <span className={`status-dot ${contact.status}`} style={{ width: 8, height: 8 }} />
                    </div>
                    <div style={{ flex: 1, minWidth: 0 }}>
                      <div className="contact-list-name">
                        {contact.petname || contact.displayName}
                      </div>
                      <div className="contact-list-sub">{statusLabel[contact.status]}</div>
                    </div>
                    {selected && <Check size={14} color="var(--gold-hover)" />}
                  </button>
                );
              })}
            </div>
          </div>

          {privacyModesEnabled && (
            <div>
              <div className="nav-section-title" style={{ paddingLeft: 2, marginBottom: 7 }}>
                {t('groupPrivacyLabel')}
              </div>
              <div style={{ display: 'flex', flexDirection: 'column', gap: 7 }}>
                {GROUP_LEVELS.map((lvl) => {
                  const meta = privacyMeta[lvl];
                  const active = chatType === lvl;
                  return (
                    <button
                      type="button"
                      key={lvl}
                      className="selectable-row"
                      style={{
                        padding: '8px 11px',
                        borderColor: active ? meta.colorVar : 'var(--border)',
                        background: active ? 'var(--bg-active)' : 'var(--bg-canvas)',
                      }}
                      onClick={() => setChatType(lvl)}
                    >
                      <PrivacyIcon level={lvl} size={13.5} />
                      <div>
                        <div style={{ fontSize: 13, fontWeight: 500, color: 'var(--text-strong)' }}>
                          {meta.title}
                        </div>
                        <div style={{ fontSize: 11.5, color: 'var(--text-muted)' }}>
                          {meta.shortDesc}
                        </div>
                      </div>
                    </button>
                  );
                })}
              </div>
            </div>
          )}

          {(chatType === 'common' || !privacyModesEnabled) && nodes.length > 0 && (
            <div>
              <div className="nav-section-title" style={{ paddingLeft: 2, marginBottom: 6 }}>
                {locale === 'en' ? 'Group Storage Node' : 'Нода хранения группы'}
              </div>
              <div style={{ display: 'flex', flexDirection: 'column', gap: 5 }}>
                {nodes.map((node) => {
                  const active = node.id === selectedNodeId;
                  return (
                    <button
                      type="button"
                      key={node.id}
                      className="selectable-row"
                      style={{
                        padding: '6px 10px',
                        borderColor: active ? 'var(--gold-border)' : 'var(--border)',
                        background: active ? 'var(--gold-soft)' : 'var(--bg-canvas)',
                      }}
                      onClick={() => setSelectedNodeId(node.id)}
                    >
                      <Server size={12.5} color={active ? 'var(--gold-hover)' : 'var(--text-muted)'} />
                      <span style={{ fontSize: 12, color: 'var(--text-strong)', flex: 1 }}>
                        {node.name}
                      </span>
                      <span style={{ fontSize: 11, fontFamily: 'var(--font-mono)', color: 'var(--text-muted)' }}>
                        {node.address}
                      </span>
                    </button>
                  );
                })}
              </div>
            </div>
          )}

          <div style={{ display: 'flex', justifyContent: 'flex-end', gap: 8 }}>
            <button type="button" className="btn-ghost" onClick={onClose}>
              {t('cancel')}
            </button>
            <button
              type="submit"
              className="btn-primary"
              disabled={!name.trim() || selectedIds.length === 0}
            >
              {t('createGroupBtn')}
            </button>
          </div>
        </form>
      </div>
    </div>
  );
};

export interface SearchDestination {
  scopeId: string;
  label: string;
  kind: 'guild' | 'dm' | 'group';
  guildId?: string;
}

interface SearchModalProps {
  messagesByScope: Record<string, ChatMessage[]>;
  destinations: Record<string, SearchDestination>;
  secretUnlocked: boolean;
  onJumpToScope: (dest: SearchDestination) => void;
  onClose: () => void;
}

export const SearchModal: React.FC<SearchModalProps> = ({
  messagesByScope,
  destinations,
  secretUnlocked,
  onJumpToScope,
  onClose,
}) => {
  const { t } = useI18n();
  const [query, setQuery] = useState('');
  const [includeSecret, setIncludeSecret] = useState(false);

  const hits = useMemo(() => {
    const q = query.trim().toLowerCase();
    if (!q) return [];
    const results: Array<{ msg: ChatMessage; dest: SearchDestination }> = [];
    for (const [scopeId, list] of Object.entries(messagesByScope)) {
      const dest = destinations[scopeId];
      if (!dest) continue;
      for (const msg of list) {
        if (msg.isSystem || !msg.body) continue;
        if (msg.privacyLevel === 'secret' && (!secretUnlocked || !includeSecret)) continue;
        if (
          msg.body.toLowerCase().includes(q) ||
          msg.senderName.toLowerCase().includes(q)
        ) {
          results.push({ msg, dest });
        }
      }
    }
    return results.slice(0, 30);
  }, [query, messagesByScope, destinations, secretUnlocked, includeSecret]);

  return (
    <div className="modal-backdrop" onClick={onClose}>
      <div className="modal-card wide" role="dialog" aria-modal="true" onClick={(e) => e.stopPropagation()}>
        <div className="modal-head" style={{ marginBottom: 12 }}>
          <h2 className="modal-title">{t('searchModalTitle')}</h2>
          <button type="button" className="icon-btn" onClick={onClose} aria-label={t('close')}>
            <X size={16} />
          </button>
        </div>

        <div className="sidebar-search" style={{ height: 38, marginBottom: 10 }}>
          <Search size={14} />
          <input
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            placeholder={t('searchModalPlaceholder')}
            autoFocus
          />
        </div>

        <div
          style={{
            display: 'flex',
            alignItems: 'center',
            justifyContent: 'space-between',
            marginBottom: 12,
          }}
        >
          <label
            className="checkbox-row"
            style={{ opacity: secretUnlocked ? 1 : 0.48 }}
            title={secretUnlocked ? t('includeSecretUnlockedTitle') : t('includeSecretLockedTitle')}
          >
            <input
              type="checkbox"
              disabled={!secretUnlocked}
              checked={includeSecret && secretUnlocked}
              onChange={(e) => setIncludeSecret(e.target.checked)}
            />
            <span>{t('includeSecretLabel')}</span>
            {!secretUnlocked && <Lock size={11.5} color="var(--text-faint)" />}
          </label>
          <span style={{ fontSize: 11.5, color: 'var(--text-faint)' }}>
            {t('foundCount')}: {hits.length}
          </span>
        </div>

        <div className="search-hits-list">
          {query.trim() === '' ? (
            <div style={{ padding: '26px 0', textAlign: 'center', fontSize: 12.5, color: 'var(--text-faint)' }}>
              {t('searchTypePrompt')}
            </div>
          ) : hits.length === 0 ? (
            <div style={{ padding: '26px 0', textAlign: 'center', fontSize: 12.5, color: 'var(--text-muted)' }}>
              {t('searchNoResults')}
            </div>
          ) : (
            hits.map(({ msg, dest }) => (
              <button
                type="button"
                key={`${dest.scopeId}-${msg.id}`}
                className="search-hit-row"
                onClick={() => {
                  onJumpToScope(dest);
                  onClose();
                }}
              >
                <div className="search-hit-head">
                  <span style={{ display: 'inline-flex', alignItems: 'center', gap: 6 }}>
                    <PrivacyIcon level={msg.privacyLevel} size={11.5} />
                    <strong style={{ color: 'var(--text-strong)', fontWeight: 500 }}>
                      {msg.senderName}
                    </strong>
                    <span style={{ color: 'var(--text-faint)' }}>{t('inPreposition')}</span>
                    <span style={{ color: 'var(--gold-hover)' }}>{dest.label}</span>
                  </span>
                  <span className="msg-time">{msg.createdAt}</span>
                </div>
                <div className="search-hit-body">{msg.body}</div>
              </button>
            ))
          )}
        </div>
      </div>
    </div>
  );
};

interface ForwardModalProps {
  message: ChatMessage;
  dmChats: DirectChat[];
  groups: GroupChat[];
  guilds: Guild[];
  onForward: (
    targetScopeId: string,
    targetLabel: string,
    hideOriginalSender: boolean,
  ) => void;
  onClose: () => void;
}

export const ForwardModal: React.FC<ForwardModalProps> = ({
  message,
  dmChats,
  groups,
  guilds,
  onForward,
  onClose,
}) => {
  const { t, privacyMeta } = useI18n();
  const [hideSender, setHideSender] = useState(false);

  const targets = useMemo(() => {
    const out: Array<{ scopeId: string; label: string; sub: string; icon: 'dm' | 'group' | 'guild' }> = [];
    for (const c of dmChats) {
      out.push({
        scopeId: c.id,
        label: c.peerName,
        sub: `${c.localAlias || c.title || privacyMeta[c.chatType].title} · ${privacyMeta[c.chatType].title}`,
        icon: 'dm',
      });
    }
    for (const g of groups) {
      out.push({
        scopeId: g.id,
        label: g.localAlias || g.name,
        sub: `${t('groupLabelShort')} · ${privacyMeta[g.chatType].title}`,
        icon: 'group',
      });
    }
    for (const guild of guilds) {
      for (const ch of guild.channels.filter((x) => x.kind === 'text')) {
        out.push({
          scopeId: ch.id,
          label: `${guild.name} / #${ch.name}`,
          sub: t('guildChannelShort'),
          icon: 'guild',
        });
      }
    }
    return out;
  }, [dmChats, groups, guilds, privacyMeta, t]);

  return (
    <div className="modal-backdrop" onClick={onClose}>
      <div className="modal-card" role="dialog" aria-modal="true" onClick={(e) => e.stopPropagation()}>
        <div className="modal-head">
          <h2 className="modal-title">{t('forwardModalTitle')}</h2>
          <button type="button" className="icon-btn" onClick={onClose} aria-label={t('close')}>
            <X size={16} />
          </button>
        </div>

        <div className="forward-excerpt-box">
          <div style={{ fontSize: 11.5, color: 'var(--text-muted)', marginBottom: 3 }}>
            {message.senderName} · {message.createdAt}
          </div>
          <div style={{ fontSize: 13, color: 'var(--text-strong)' }}>
            {message.body ||
              (message.voiceNote ? t('voiceMessageLabel') : message.attachment?.filename)}
          </div>
        </div>

        <label className="checkbox-row" style={{ margin: '12px 0' }}>
          <input
            type="checkbox"
            checked={hideSender}
            onChange={(e) => setHideSender(e.target.checked)}
          />
          <span>{t('hideOriginalSender')}</span>
        </label>

        <div className="contact-vertical-list" style={{ maxHeight: 240 }}>
          {targets.map((target) => (
            <button
              type="button"
              key={target.scopeId}
              className="contact-list-row"
              onClick={() => {
                onForward(target.scopeId, target.label, hideSender);
                onClose();
              }}
            >
              <span className="nav-row-icon" style={{ color: 'var(--gold-hover)' }}>
                {target.icon === 'guild' ? (
                  <Hash size={13.5} />
                ) : target.icon === 'group' ? (
                  <Users size={13.5} />
                ) : (
                  <Forward size={13.5} />
                )}
              </span>
              <div style={{ flex: 1, minWidth: 0 }}>
                <div className="contact-list-name">{target.label}</div>
                <div className="contact-list-sub">{target.sub}</div>
              </div>
              <Forward size={13} color="var(--text-muted)" />
            </button>
          ))}
        </div>
      </div>
    </div>
  );
};
