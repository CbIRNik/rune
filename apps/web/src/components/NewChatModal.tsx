import React, { useState } from 'react';
import { Link2, Plus, X } from 'lucide-react';
import { Contact, PRIVACY_META, PrivacyLevel } from '../types/rune';
import { PrivacyIcon } from './PrivacyIcon';
import { AvatarMark } from './RuneEmblem';

interface NewChatModalProps {
  contacts: Contact[];
  onClose: () => void;
  onCreateChat: (contact: Contact, chatType: PrivacyLevel) => void;
  onImportContactRune: (link: string) => Contact | null;
}

const LEVELS: PrivacyLevel[] = ['common', 'shadow', 'secret', 'super_secret'];

export const NewChatModal: React.FC<NewChatModalProps> = ({
  contacts,
  onClose,
  onCreateChat,
  onImportContactRune,
}) => {
  const [selectedContactId, setSelectedContactId] = useState(contacts[0]?.id ?? '');
  const [chatType, setChatType] = useState<PrivacyLevel>('common');
  const [showImportRune, setShowImportRune] = useState(false);
  const [runeLinkInput, setRuneLinkInput] = useState('');

  const selectedContact = contacts.find((c) => c.id === selectedContactId) ?? contacts[0];

  const handleCreate = () => {
    if (!selectedContact) return;
    onCreateChat(selectedContact, chatType);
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
            style={{ display: 'flex', gap: 6, marginBottom: 12, animation: 'slideDown 0.16s var(--ease-out)' }}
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

        <div style={{ display: 'flex', flexWrap: 'wrap', gap: 8, marginBottom: 18 }}>
          {contacts.map((contact) => {
            const active = contact.id === selectedContact?.id;
            return (
              <button
                type="button"
                key={contact.id}
                className={`profile-btn ${active ? 'active' : ''}`}
                style={{ flex: '0 0 auto', paddingRight: 14 }}
                onClick={() => setSelectedContactId(contact.id)}
              >
                <div className="avatar-wrap">
                  <AvatarMark name={contact.displayName} size={26} />
                  <span className={`status-dot ${contact.status}`} style={{ width: 8, height: 8 }} />
                </div>
                <span style={{ fontSize: 13, color: 'var(--text-strong)' }}>
                  {contact.displayName}
                </span>
              </button>
            );
          })}
        </div>

        <div className="nav-section-title" style={{ paddingLeft: 2, marginBottom: 8 }}>
          Единый уровень приватности чата
        </div>

        <div style={{ display: 'flex', flexDirection: 'column', gap: 8 }}>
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
                      ? 'Собеседник оффлайн — Super Secret заработает, когда он выйдет в сеть'
                      : meta.shortDesc}
                  </div>
                </div>
              </button>
            );
          })}
        </div>

        <p style={{ margin: '12px 0 0', fontSize: 11.5, color: 'var(--text-muted)' }}>
          Обе стороны согласуют единый уровень чата. Понизить уровень можно позже по согласию, а
          для повышения всегда открывается отдельный чат.
        </p>

        <div style={{ marginTop: 18, display: 'flex', justifyContent: 'flex-end', gap: 8 }}>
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
