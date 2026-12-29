import React, { useMemo, useState } from 'react';
import { Check, Link2, Plus, Search, Server, X } from 'lucide-react';
import { useI18n } from '../i18n';
import { Contact, NodeDescriptor, PrivacyLevel } from '../types/rune';
import { PrivacyIcon } from './PrivacyIcon';
import { AvatarMark } from './RuneEmblem';

interface NewChatModalProps {
  contacts: Contact[];
  nodes: NodeDescriptor[];
  privacyModesEnabled?: boolean;
  existingDmCountByPeer?: Record<string, number>;
  initialPeerId?: string;
  onClose: () => void;
  onCreateChat: (
    contact: Contact,
    chatType: PrivacyLevel,
    title?: string,
    selectedNodeId?: string,
  ) => void;
  onImportContactRune: (link: string) => Promise<Contact | null> | Contact | null;
}

const LEVELS: PrivacyLevel[] = ['common', 'shadow', 'secret', 'super_secret'];

export const NewChatModal: React.FC<NewChatModalProps> = ({
  contacts,
  nodes,
  privacyModesEnabled = false,
  existingDmCountByPeer,
  initialPeerId,
  onClose,
  onCreateChat,
  onImportContactRune,
}) => {
  const { locale, t, privacyMeta, statusLabel } = useI18n();
  const availableContacts = useMemo(() => contacts.filter((c) => !c.blocked), [contacts]);
  const [selectedContactId, setSelectedContactId] = useState(
    initialPeerId ?? availableContacts[0]?.id ?? '',
  );
  const [contactSearch, setContactSearch] = useState('');
  const [chatType, setChatType] = useState<PrivacyLevel>('common');
  const [chatTitle, setChatTitle] = useState('');
  const [selectedNodeId, setSelectedNodeId] = useState<string>(
    nodes.find((n) => n.isHome)?.id ?? nodes[0]?.id ?? '',
  );
  const [showImportRune, setShowImportRune] = useState(availableContacts.length === 0);
  const [runeLinkInput, setRuneLinkInput] = useState('');
  const [importing, setImporting] = useState(false);

  const filteredContacts = useMemo(() => {
    const q = contactSearch.trim().toLowerCase();
    if (!q) return availableContacts;
    return availableContacts.filter((c) =>
      (c.petname || c.displayName).toLowerCase().includes(q),
    );
  }, [availableContacts, contactSearch]);

  const selectedContact =
    availableContacts.find((c) => c.id === selectedContactId) ?? availableContacts[0];
  const peerPrivacyActive = Boolean(
    privacyModesEnabled && selectedContact?.privacyModesEnabled,
  );

  const suggestedTitle = useMemo(() => {
    const count = selectedContact ? (existingDmCountByPeer?.[selectedContact.id] ?? 0) : 0;
    if (count === 0) return locale === 'en' ? 'Main' : 'Основной';
    return locale === 'en' ? `Chat #${count + 1}` : `Чат #${count + 1}`;
  }, [existingDmCountByPeer, locale, selectedContact]);

  const handleCreate = () => {
    if (!selectedContact) return;
    const effectiveType: PrivacyLevel = peerPrivacyActive ? chatType : 'common';
    onCreateChat(
      selectedContact,
      effectiveType,
      peerPrivacyActive ? chatTitle.trim() || suggestedTitle : undefined,
      effectiveType === 'common' ? selectedNodeId || undefined : undefined,
    );
    onClose();
  };

  const handleAddContact = async (e: React.FormEvent) => {
    e.preventDefault();
    const trimmed = runeLinkInput.trim();
    if (!trimmed || importing) return;
    setImporting(true);
    try {
      const added = await onImportContactRune(trimmed);
      setRuneLinkInput('');
      if (added) {
        setSelectedContactId(added.id);
        setShowImportRune(false);
      }
    } finally {
      setImporting(false);
    }
  };

  return (
    <div className="modal-backdrop" onClick={onClose}>
      <div className="modal-card" role="dialog" aria-modal="true" onClick={(e) => e.stopPropagation()}>
        <div className="modal-head">
          <h2 className="modal-title">{t('newDmModalTitle')}</h2>
          <button type="button" className="icon-btn" onClick={onClose} aria-label={t('close')}>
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
            {t('peerHeading')}
          </div>
          <button
            type="button"
            className="lock-link-btn"
            onClick={() => setShowImportRune((v) => !v)}
          >
            <Link2 size={12} />
            <span>{showImportRune ? t('hideBtn') : t('addByRuneBtn')}</span>
          </button>
        </div>

        {showImportRune && (
          <form
            onSubmit={(e) => void handleAddContact(e)}
            style={{ display: 'flex', gap: 6, marginBottom: 10, animation: 'slideDown 0.16s var(--ease-out)' }}
          >
            <input
              className="field-input"
              style={{ height: 34, fontSize: 12.5 }}
              value={runeLinkInput}
              onChange={(e) => setRuneLinkInput(e.target.value)}
              placeholder={t('addByRunePlaceholder')}
              autoFocus
            />
            <button
              type="submit"
              className="btn-primary"
              style={{ height: 34, padding: '0 12px', fontSize: 12 }}
              disabled={importing || !runeLinkInput.trim()}
            >
              <Plus size={13} />
              <span>{t('add')}</span>
            </button>
          </form>
        )}

        {availableContacts.length > 4 && (
          <div className="sidebar-search" style={{ marginBottom: 8 }}>
            <Search size={13} />
            <input
              value={contactSearch}
              onChange={(e) => setContactSearch(e.target.value)}
              placeholder={t('findFriendPlaceholder')}
            />
          </div>
        )}

        <div className="contact-vertical-list" role="listbox" aria-label={t('peerHeading')}>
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
                    crystalSeed={contact.runeId || contact.id}
                    avatarUrl={contact.avatarUrl}
                    size={28}
                  />
                  <span className={`status-dot ${contact.status}`} style={{ width: 8.5, height: 8.5 }} />
                </div>
                <div style={{ flex: 1, minWidth: 0 }}>
                  <div className="contact-list-name">{display}</div>
                  <div className="contact-list-sub">{statusLabel[contact.status]}</div>
                </div>
                {active && <Check size={14} color="var(--gold-hover)" />}
              </button>
            );
          })}
          {filteredContacts.length === 0 && (
            <div style={{ padding: '14px', textAlign: 'center', fontSize: 12, color: 'var(--text-faint)' }}>
              {t('nobodyFound')}
            </div>
          )}
        </div>

        {privacyModesEnabled && selectedContact && !selectedContact.privacyModesEnabled && (
          <div className="auth-hint-banner" style={{ marginTop: 12 }}>
            <span>
              {locale === 'en'
                ? 'This friend has privacy modes turned off — only a Common E2EE chat is available with them.'
                : 'У собеседника выключены режимы приватности — с ним доступен только обычный E2EE-чат.'}
            </span>
          </div>
        )}

        {peerPrivacyActive && (
          <>
            <div style={{ marginTop: 14 }}>
              <div className="nav-section-title" style={{ paddingLeft: 2, marginBottom: 6 }}>
                {t('chatBranchLabel')}
              </div>
              <input
                className="field-input"
                style={{ height: 34, fontSize: 13 }}
                value={chatTitle}
                onChange={(e) => setChatTitle(e.target.value)}
                placeholder={suggestedTitle}
              />
            </div>

            <div className="nav-section-title" style={{ paddingLeft: 2, marginTop: 14, marginBottom: 8 }}>
              {t('chatPrivacyHeading')}
            </div>

            <div style={{ display: 'flex', flexDirection: 'column', gap: 7 }}>
              {LEVELS.map((level) => {
                const meta = privacyMeta[level];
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
                        {disabledOfflineSuper ? t('offlineSuperDesc') : meta.shortDesc}
                      </div>
                    </div>
                  </button>
                );
              })}
            </div>
          </>
        )}

        {(chatType === 'common' || !peerPrivacyActive) && nodes.length > 0 && (
          <div style={{ marginTop: 12 }}>
            <div className="nav-section-title" style={{ paddingLeft: 2, marginBottom: 6 }}>
              {locale === 'en' ? 'Delivery & History Node' : 'Нода доставки и истории ЛС'}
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

        <p style={{ margin: '10px 0 0', fontSize: 11.5, color: 'var(--text-muted)' }}>
          {t('newDmFooterHint')}
        </p>

        <div style={{ marginTop: 16, display: 'flex', justifyContent: 'flex-end', gap: 8 }}>
          <button type="button" className="btn-ghost" onClick={onClose}>
            {t('cancel')}
          </button>
          <button
            type="button"
            className="btn-primary"
            disabled={!selectedContact}
            onClick={handleCreate}
          >
            {!privacyModesEnabled &&
            selectedContact &&
            (existingDmCountByPeer?.[selectedContact.id] ?? 0) > 0
              ? locale === 'en'
                ? 'Open chat'
                : 'Открыть чат'
              : t('createChatBtn')}
          </button>
        </div>
      </div>
    </div>
  );
};
