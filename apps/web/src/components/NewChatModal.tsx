import React, { useMemo, useState } from 'react';
import { Check, Link2, Plus, Search, X } from 'lucide-react';
import { Contact, PRIVACY_META, PrivacyLevel, STATUS_LABEL } from '../types/rune';
import { PrivacyIcon } from './PrivacyIcon';
import { AvatarMark } from './RuneEmblem';

interface NewChatModalProps {
  contacts: Contact[];
  initialPeerId?: string;
  onClose: () => void;
  onCreateChat: (contact: Contact, chatType: PrivacyLevel, title?: string) => void;
  onImportContactRune: (link: string) => Contact | null;
}

const LEVELS: PrivacyLevel[] = ['common', 'shadow', 'secret', 'super_secret'];

export const NewChatModal: React.FC<NewChatModalProps> = ({
  contacts,
  initialPeerId,
  onClose,
  onCreateChat,
  onImportContactRune,
}) => {
  const availableContacts = useMemo(() => contacts.filter((c) => !c.blocked), [contacts]);
  const [selectedContactId, setSelectedContactId] = useState(
    initialPeerId ?? availableContacts[0]?.id ?? '',
  );
  const [contactSearch, setContactSearch] = useState('');
  const [chatType, setChatType] = useState<PrivacyLevel>('common');
  const [chatTitle, setChatTitle] = useState('');
  const [showImportRune, setShowImportRune] = useState(false);
  const [runeLinkInput, setRuneLinkInput] = useState('');

  const filteredContacts = useMemo(() => {
    const q = contactSearch.trim().toLowerCase();
    if (!q) return availableContacts;
    return availableContacts.filter((c) =>
      (c.petname || c.displayName).toLowerCase().includes(q),
    );
  }, [availableContacts, contactSearch]);

  const selectedContact =
    availableContacts.find((c) => c.id === selectedContactId) ?? availableContacts[0];

  const handleCreate = () => {
    if (!selectedContact) return;
    onCreateChat(selectedContact, chatType, chatTitle.trim() || undefined);
    onClose();
  };

  const handleAddContact = (e: React.FormEvent) => {
    e.preventDefault();
    const trimmed = runeLinkInput.trim();
    if (!trimmed) return;
    const added = onImportContactRune(trimmed);
    if (added) {
      setSelectedContactId(added.id);
      setRuneLinkInput('');
      setShowImportRune(false);
    }
  };

  return (
    <div className="modal-backdrop" onClick={onClose}>
      <div className="modal-card" onClick={(e) => e.stopPropagation()}>
        <div className="modal-head">
          <h2 className="modal-title">Новый личный чат</h2>
          <button type="button" className="icon-btn" onClick={onClose} aria-label="Закрыть">
            <X size={16} />
          </button>
        </div>

        <div
          style={{
            display: 'flex',
            alignItems: 'center',
            justifyContent: 'space-between',
            marginBottom: 8,
          }}
        >
          <div className="nav-section-title" style={{ paddingLeft: 2, paddingBottom: 0 }}>
            Собеседник
          </div>
          <button
            type="button"
            className="lock-link-btn"
            onClick={() => setShowImportRune((v) => !v)}
          >
            <Link2 size={12} />
            <span>{showImportRune ? 'Скрыть' : 'Добавить по руне'}</span>
          </button>
        </div>

        {showImportRune && (
          <form
            onSubmit={handleAddContact}
            style={{ display: 'flex', gap: 6, marginBottom: 10, animation: 'slideDown 0.16s var(--ease-out)' }}
          >
            <input
              className="field-input"
              style={{ height: 34, fontSize: 12.5 }}
              value={runeLinkInput}
              onChange={(e) => setRuneLinkInput(e.target.value)}
              placeholder="rune://user/... или имя#тег"
              autoFocus
            />
            <button
              type="submit"
              className="btn-primary"
              style={{ height: 34, padding: '0 12px', fontSize: 12 }}
              disabled={!runeLinkInput.trim()}
            >
              <Plus size={13} />
              <span>Добавить</span>
            </button>
          </form>
        )}

        {/* Vertical scrollable list of contacts (per comment #7: "списком надо") */}
        {availableContacts.length > 4 && (
          <div className="sidebar-search" style={{ marginBottom: 8 }}>
            <Search size={13} />
            <input
              value={contactSearch}
              onChange={(e) => setContactSearch(e.target.value)}
              placeholder="Найти друга..."
            />
          </div>
        )}

        <div className="contact-vertical-list" role="listbox" aria-label="Список собеседников">
          {filteredContacts.map((contact) => {
            const active = contact.id === selectedContact?.id;
            const display = contact.petname || contact.displayName;
            return (
              <button
                type="button"
                role="option"
                aria-selected={active}
                key={contact.id}
                className={`contact-list-row ${active ? 'active' : ''}`}
                onClick={() => setSelectedContactId(contact.id)}
              >
                <div className="avatar-wrap">
                  <AvatarMark
                    name={contact.displayName}
                    runeId={contact.devices[0]?.runeId}
                    size={28}
                  />
                  <span className={`status-dot ${contact.status}`} style={{ width: 8.5, height: 8.5 }} />
                </div>
                <div style={{ flex: 1, minWidth: 0 }}>
                  <div className="contact-list-name">{display}</div>
                  <div className="contact-list-sub">{STATUS_LABEL[contact.status]}</div>
                </div>
                {active && <Check size={14} color="var(--gold-hover)" />}
              </button>
            );
          })}
          {filteredContacts.length === 0 && (
            <div style={{ padding: '14px', textAlign: 'center', fontSize: 12, color: 'var(--text-faint)' }}>
              Никого не найдено
            </div>
          )}
        </div>

        <div style={{ marginTop: 14 }}>
          <div className="nav-section-title" style={{ paddingLeft: 2, marginBottom: 6 }}>
            Название ветки чата (необязательно)
          </div>
          <input
            className="field-input"
            style={{ height: 34, fontSize: 13 }}
            value={chatTitle}
            onChange={(e) => setChatTitle(e.target.value)}
            placeholder="Например, Рабочие ключи"
          />
        </div>

        <div className="nav-section-title" style={{ paddingLeft: 2, marginTop: 14, marginBottom: 8 }}>
          Уровень приватности чата
        </div>

        <div style={{ display: 'flex', flexDirection: 'column', gap: 7 }}>
          {LEVELS.map((level) => {
            const meta = PRIVACY_META[level];
            const selected = chatType === level;
            const disabledOfflineSuper =
              level === 'super_secret' && selectedContact?.status === 'offline';
            return (
              <button
                type="button"
                key={level}
                className="selectable-row"
                onClick={() => setChatType(level)}
                style={{
                  padding: '9px 12px',
                  borderColor: selected ? meta.colorVar : 'var(--border)',
                  background: selected ? 'var(--bg-active)' : 'var(--bg-canvas)',
                  opacity: disabledOfflineSuper ? 0.65 : 1,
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
                  }}
                >
                  <PrivacyIcon level={level} size={13} />
                </span>
                <div style={{ minWidth: 0 }}>
                  <div style={{ fontSize: 13.5, fontWeight: 500, color: 'var(--text-strong)' }}>
                    {meta.title}
                  </div>
                  <div style={{ fontSize: 12, color: 'var(--text-muted)', marginTop: 1 }}>
                    {disabledOfflineSuper
                      ? 'Собеседник не в сети — эфемерный чат заработает при выходе в сеть'
                      : meta.shortDesc}
                  </div>
                </div>
              </button>
            );
          })}
        </div>

        <p style={{ margin: '10px 0 0', fontSize: 11.5, color: 'var(--text-muted)' }}>
          Чат создаётся сразу в один клик в подсписке друга. Понизить уровень можно позже прямо из
          поля ввода.
        </p>

        <div style={{ marginTop: 16, display: 'flex', justifyContent: 'flex-end', gap: 8 }}>
          <button type="button" className="btn-ghost" onClick={onClose}>
            Отмена
          </button>
          <button
            type="button"
            className="btn-primary"
            disabled={!selectedContact}
            onClick={handleCreate}
          >
            Создать чат
          </button>
        </div>
      </div>
    </div>
  );
};
