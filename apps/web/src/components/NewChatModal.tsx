import React, { useState } from 'react';
import { X } from 'lucide-react';
import { Contact, PRIVACY_META, PrivacyLevel } from '../types/rune';
import { PrivacyIcon } from './PrivacyIcon';
import { AvatarMark } from './RuneEmblem';

interface NewChatModalProps {
  contacts: Contact[];
  onClose: () => void;
  onCreateChat: (contact: Contact, chatType: PrivacyLevel) => void;
}

const LEVELS: PrivacyLevel[] = ['common', 'shadow', 'secret', 'super_secret'];

export const NewChatModal: React.FC<NewChatModalProps> = ({
  contacts,
  onClose,
  onCreateChat,
}) => {
  const [selectedContactId, setSelectedContactId] = useState(contacts[0]?.id ?? '');
  const [chatType, setChatType] = useState<PrivacyLevel>('common');

  const selectedContact = contacts.find((c) => c.id === selectedContactId) ?? contacts[0];

  const handleCreate = () => {
    if (!selectedContact) return;
    onCreateChat(selectedContact, chatType);
    onClose();
  };

  return (
    <div className="modal-backdrop" onClick={onClose}>
      <div className="modal-card" onClick={(e) => e.stopPropagation()}>
        <div className="modal-head">
          <h2 className="modal-title">Новый чат</h2>
          <button type="button" className="icon-btn" onClick={onClose} aria-label="Закрыть">
            <X size={16} />
          </button>
        </div>

        <div className="nav-section-title" style={{ paddingLeft: 2, marginBottom: 8 }}>
          Собеседник
        </div>

        <div style={{ display: 'flex', flexWrap: 'wrap', gap: 8, marginBottom: 20 }}>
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
                <AvatarMark name={contact.displayName} size={26} />
                <span style={{ fontSize: 13, color: 'var(--text-strong)' }}>
                  {contact.displayName}
                </span>
              </button>
            );
          })}
        </div>

        <div className="nav-section-title" style={{ paddingLeft: 2, marginBottom: 8 }}>
          Тип чата (определяется цветом)
        </div>

        <div style={{ display: 'flex', flexDirection: 'column', gap: 8 }}>
          {LEVELS.map((level) => {
            const meta = PRIVACY_META[level];
            const selected = chatType === level;
            return (
              <button
                type="button"
                key={level}
                className="selectable-row"
                onClick={() => setChatType(level)}
                style={{
                  borderColor: selected ? meta.colorVar : 'var(--border)',
                  background: selected ? 'var(--bg-active)' : 'var(--bg-canvas)',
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
                    {meta.shortDesc}
                  </div>
                </div>
              </button>
            );
          })}
        </div>

        <div style={{ marginTop: 20, display: 'flex', justifyContent: 'flex-end', gap: 8 }}>
          <button type="button" className="btn-ghost" onClick={onClose}>
            Отмена
          </button>
          <button type="button" className="btn-primary" onClick={handleCreate}>
            Открыть чат
          </button>
        </div>
      </div>
    </div>
  );
};
