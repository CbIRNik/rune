import React, { useMemo, useState } from 'react';
import {
  Check,
  CornerUpRight,
  Hash,
  Lock,
  Search,
  Users,
  X,
} from 'lucide-react';
import {
  ChatMessage,
  Contact,
  DirectChat,
  GroupChat,
  Guild,
  PRIVACY_META,
  PrivacyLevel,
  STATUS_LABEL,
} from '../types/rune';
import { PrivacyIcon } from './PrivacyIcon';
import { AvatarMark } from './RuneEmblem';

/* ==========================================================================
   1. Create Group Chat Modal (v2 Group DM in 1 click)
   ========================================================================== */

interface CreateGroupModalProps {
  contacts: Contact[];
  onClose: () => void;
  onCreateGroup: (
    name: string,
    members: Contact[],
    chatType: Exclude<PrivacyLevel, 'super_secret'>,
  ) => void;
}

const GROUP_LEVELS: Array<Exclude<PrivacyLevel, 'super_secret'>> = [
  'common',
  'shadow',
  'secret',
];

export const CreateGroupModal: React.FC<CreateGroupModalProps> = ({
  contacts,
  onClose,
  onCreateGroup,
}) => {
  const available = useMemo(() => contacts.filter((c) => !c.blocked), [contacts]);
  const [name, setName] = useState('');
  const [selectedIds, setSelectedIds] = useState<string[]>(
    available.slice(0, 2).map((c) => c.id),
  );
  const [chatType, setChatType] = useState<Exclude<PrivacyLevel, 'super_secret'>>('shadow');

  const toggleContact = (id: string) => {
    setSelectedIds((prev) =>
      prev.includes(id) ? prev.filter((x) => x !== id) : [...prev, id],
    );
  };

  const handleSubmit = (e: React.FormEvent) => {
    e.preventDefault();
    const chosen = available.filter((c) => selectedIds.includes(c.id));
    if (!name.trim() || chosen.length === 0) return;
    onCreateGroup(name.trim(), chosen, chatType);
    onClose();
  };

  return (
    <div className="modal-backdrop" onClick={onClose}>
      <div className="modal-card" onClick={(e) => e.stopPropagation()}>
        <div className="modal-head">
          <h2 className="modal-title">Новая группа</h2>
          <button type="button" className="icon-btn" onClick={onClose} aria-label="Закрыть">
            <X size={16} />
          </button>
        </div>

        <form onSubmit={handleSubmit} style={{ display: 'flex', flexDirection: 'column', gap: 14 }}>
          <div>
            <div className="nav-section-title" style={{ paddingLeft: 2, marginBottom: 6 }}>
              Название группы
            </div>
            <input
              className="field-input"
              value={name}
              onChange={(e) => setName(e.target.value)}
              placeholder="Например, Команда запуска"
              autoFocus
            />
          </div>

          <div>
            <div className="nav-section-title" style={{ paddingLeft: 2, marginBottom: 6 }}>
              Участники ({selectedIds.length})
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
                        runeId={contact.devices[0]?.runeId}
                        size={26}
                      />
                      <span className={`status-dot ${contact.status}`} style={{ width: 8, height: 8 }} />
                    </div>
                    <div style={{ flex: 1, minWidth: 0 }}>
                      <div className="contact-list-name">
                        {contact.petname || contact.displayName}
                      </div>
                      <div className="contact-list-sub">{STATUS_LABEL[contact.status]}</div>
                    </div>
                    {selected && <Check size={14} color="var(--gold-hover)" />}
                  </button>
                );
              })}
            </div>
          </div>

          <div>
            <div className="nav-section-title" style={{ paddingLeft: 2, marginBottom: 7 }}>
              Уровень приватности группы
            </div>
            <div style={{ display: 'flex', flexDirection: 'column', gap: 7 }}>
              {GROUP_LEVELS.map((lvl) => {
                const meta = PRIVACY_META[lvl];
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

          <div style={{ display: 'flex', justifyContent: 'flex-end', gap: 8 }}>
            <button type="button" className="btn-ghost" onClick={onClose}>
              Отмена
            </button>
            <button
              type="submit"
              className="btn-primary"
              disabled={!name.trim() || selectedIds.length === 0}
            >
              Создать группу
            </button>
          </div>
        </form>
      </div>
    </div>
  );
};

/* ==========================================================================
   2. Local RAM Full-Text Search Modal (v2 SearchMessages)
   ========================================================================== */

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
      <div className="modal-card wide" onClick={(e) => e.stopPropagation()}>
        <div className="modal-head" style={{ marginBottom: 12 }}>
          <h2 className="modal-title">Локальный поиск по сообщениям</h2>
          <button type="button" className="icon-btn" onClick={onClose} aria-label="Закрыть">
            <X size={16} />
          </button>
        </div>

        <div className="sidebar-search" style={{ height: 38, marginBottom: 10 }}>
          <Search size={14} />
          <input
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            placeholder="Поиск в оперативной памяти (без индекса на диске)..."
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
            title={
              secretUnlocked
                ? 'Искать также по расшифрованным секретным сообщениям'
                : 'Сначала разблокируйте секретный слой паролем устройства'
            }
          >
            <input
              type="checkbox"
              disabled={!secretUnlocked}
              checked={includeSecret && secretUnlocked}
              onChange={(e) => setIncludeSecret(e.target.checked)}
            />
            <span>Включая Секретные чаты</span>
            {!secretUnlocked && <Lock size={11.5} color="var(--text-faint)" />}
          </label>
          <span style={{ fontSize: 11.5, color: 'var(--text-faint)' }}>
            Найдено: {hits.length}
          </span>
        </div>

        <div className="search-hits-list">
          {query.trim() === '' ? (
            <div style={{ padding: '26px 0', textAlign: 'center', fontSize: 12.5, color: 'var(--text-faint)' }}>
              Введите слово или имя отправителя
            </div>
          ) : hits.length === 0 ? (
            <div style={{ padding: '26px 0', textAlign: 'center', fontSize: 12.5, color: 'var(--text-muted)' }}>
              Совпадений не найдено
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
                    <span style={{ color: 'var(--text-faint)' }}>в</span>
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

/* ==========================================================================
   3. Forward Message Modal (v2 ForwardMessage — forbidden on Secret/SuperSecret)
   ========================================================================== */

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
  const [hideSender, setHideSender] = useState(false);

  const targets = useMemo(() => {
    const out: Array<{ scopeId: string; label: string; sub: string; icon: 'dm' | 'group' | 'guild' }> = [];
    for (const c of dmChats) {
      out.push({
        scopeId: c.id,
        label: c.peerName,
        sub: `${c.localAlias || c.title || PRIVACY_META[c.chatType].title} · ${PRIVACY_META[c.chatType].title}`,
        icon: 'dm',
      });
    }
    for (const g of groups) {
      out.push({
        scopeId: g.id,
        label: g.localAlias || g.name,
        sub: `Группа · ${PRIVACY_META[g.chatType].title}`,
        icon: 'group',
      });
    }
    for (const guild of guilds) {
      for (const ch of guild.channels.filter((x) => x.kind === 'text')) {
        out.push({
          scopeId: ch.id,
          label: `${guild.name} / #${ch.name}`,
          sub: 'Канал гильдии',
          icon: 'guild',
        });
      }
    }
    return out;
  }, [dmChats, groups, guilds]);

  return (
    <div className="modal-backdrop" onClick={onClose}>
      <div className="modal-card" onClick={(e) => e.stopPropagation()}>
        <div className="modal-head">
          <h2 className="modal-title">Переслать сообщение</h2>
          <button type="button" className="icon-btn" onClick={onClose} aria-label="Закрыть">
            <X size={16} />
          </button>
        </div>

        <div className="forward-excerpt-box">
          <div style={{ fontSize: 11.5, color: 'var(--text-muted)', marginBottom: 3 }}>
            {message.senderName} · {message.createdAt}
          </div>
          <div style={{ fontSize: 13, color: 'var(--text-strong)' }}>
            {message.body || (message.voiceNote ? 'Голосовое сообщение' : message.attachment?.filename)}
          </div>
        </div>

        <label className="checkbox-row" style={{ margin: '12px 0' }}>
          <input
            type="checkbox"
            checked={hideSender}
            onChange={(e) => setHideSender(e.target.checked)}
          />
          <span>Скрыть исходного отправителя</span>
        </label>

        <div className="contact-vertical-list" style={{ maxHeight: 240 }}>
          {targets.map((t) => (
            <button
              type="button"
              key={t.scopeId}
              className="contact-list-row"
              onClick={() => {
                onForward(t.scopeId, t.label, hideSender);
                onClose();
              }}
            >
              <span className="nav-row-icon" style={{ color: 'var(--gold-hover)' }}>
                {t.icon === 'guild' ? (
                  <Hash size={13.5} />
                ) : t.icon === 'group' ? (
                  <Users size={13.5} />
                ) : (
                  <CornerUpRight size={13.5} />
                )}
              </span>
              <div style={{ flex: 1, minWidth: 0 }}>
                <div className="contact-list-name">{t.label}</div>
                <div className="contact-list-sub">{t.sub}</div>
              </div>
              <CornerUpRight size={13} color="var(--text-muted)" />
            </button>
          ))}
        </div>
      </div>
    </div>
  );
};
