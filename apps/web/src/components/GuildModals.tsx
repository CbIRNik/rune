import React, { useState } from 'react';
import {
  ArrowRightLeft,
  Check,
  Copy,
  FileArchive,
  Globe,
  Hash,
  Lock,
  MessagesSquare,
  Radio,
  Server,
  Shield,
  Trash2,
  UserCheck,
  UserPlus,
  UserX,
  Volume2,
  X,
} from 'lucide-react';
import { useI18n } from '../i18n';
import {
  ChannelKind,
  Contact,
  Guild,
  GuildChannel,
  LargeFileStrategyChoice,
  NodeDescriptor,
  PrivacyLevel,
} from '../types/rune';
import { PrivacyIcon } from './PrivacyIcon';
import { AvatarMark, RunicQrSvg } from './RuneEmblem';

interface CreateChannelModalProps {
  guildName: string;
  initialKind?: ChannelKind;
  privacyModesEnabled?: boolean;
  onClose: () => void;
  onCreateChannel: (name: string, kind: ChannelKind, privacyType: PrivacyLevel) => void;
}

const CHANNEL_PRIVACY_LEVELS: PrivacyLevel[] = ['common', 'shadow', 'secret', 'super_secret'];

export const CreateChannelModal: React.FC<CreateChannelModalProps> = ({
  guildName,
  initialKind = 'text',
  privacyModesEnabled = true,
  onClose,
  onCreateChannel,
}) => {
  const { locale, t, privacyMeta } = useI18n();
  const [name, setName] = useState('');
  const [kind, setKind] = useState<ChannelKind>(initialKind);
  const [privacyType, setPrivacyType] = useState<PrivacyLevel>('common');

  const handleSubmit = (e: React.FormEvent) => {
    e.preventDefault();
    const cleaned = name
      .trim()
      .toLowerCase()
      .replace(/\s+/g, '-')
      .replace(/[^a-zа-яё0-9_-]/gi, '');
    if (!cleaned) return;
    onCreateChannel(
      kind === 'voice' ? name.trim() : cleaned,
      kind,
      privacyModesEnabled ? privacyType : 'common',
    );
    onClose();
  };

  return (
    <div className="modal-backdrop" onClick={onClose}>
      <div className="modal-card" role="dialog" aria-modal="true" onClick={(e) => e.stopPropagation()}>
        <div className="modal-head">
          <div>
            <h2 className="modal-title">{t('newChannelTitle')}</h2>
            <div style={{ fontSize: 12, color: 'var(--text-muted)', marginTop: 2 }}>
              {t('guildPrefix')} «{guildName}»
            </div>
          </div>
          <button type="button" className="icon-btn" onClick={onClose} aria-label={t('close')}>
            <X size={16} />
          </button>
        </div>

        <form onSubmit={handleSubmit} style={{ display: 'flex', flexDirection: 'column', gap: 16 }}>
          <div>
            <div className="nav-section-title" style={{ paddingLeft: 2, marginBottom: 8 }}>
              {t('channelKindLabel')}
            </div>
            <div style={{ display: 'grid', gridTemplateColumns: '1fr 1fr 1fr', gap: 8 }}>
              <button
                type="button"
                className="selectable-row"
                onClick={() => setKind('text')}
                style={{
                  flexDirection: 'column',
                  alignItems: 'flex-start',
                  gap: 5,
                  padding: '10px 11px',
                  borderColor: kind === 'text' ? 'var(--gold-border)' : 'var(--border)',
                  background: kind === 'text' ? 'var(--gold-soft)' : 'var(--bg-canvas)',
                }}
              >
                <Hash size={15} color={kind === 'text' ? 'var(--gold-hover)' : 'var(--text-muted)'} />
                <div>
                  <div style={{ fontSize: 12.5, fontWeight: 500, color: 'var(--text-strong)' }}>
                    {t('kindText')}
                  </div>
                  <div style={{ fontSize: 11, color: 'var(--text-muted)' }}>{t('kindTextDesc')}</div>
                </div>
              </button>

              <button
                type="button"
                className="selectable-row"
                onClick={() => setKind('voice')}
                style={{
                  flexDirection: 'column',
                  alignItems: 'flex-start',
                  gap: 5,
                  padding: '10px 11px',
                  borderColor: kind === 'voice' ? 'var(--gold-border)' : 'var(--border)',
                  background: kind === 'voice' ? 'var(--gold-soft)' : 'var(--bg-canvas)',
                }}
              >
                <Volume2
                  size={15}
                  color={kind === 'voice' ? 'var(--gold-hover)' : 'var(--text-muted)'}
                />
                <div>
                  <div style={{ fontSize: 12.5, fontWeight: 500, color: 'var(--text-strong)' }}>
                    {t('kindVoice')}
                  </div>
                  <div style={{ fontSize: 11, color: 'var(--text-muted)' }}>{t('kindVoiceDesc')}</div>
                </div>
              </button>

              <button
                type="button"
                className="selectable-row"
                onClick={() => setKind('forum')}
                style={{
                  flexDirection: 'column',
                  alignItems: 'flex-start',
                  gap: 5,
                  padding: '10px 11px',
                  borderColor: kind === 'forum' ? 'var(--gold-border)' : 'var(--border)',
                  background: kind === 'forum' ? 'var(--gold-soft)' : 'var(--bg-canvas)',
                }}
              >
                <MessagesSquare
                  size={15}
                  color={kind === 'forum' ? 'var(--gold-hover)' : 'var(--text-muted)'}
                />
                <div>
                  <div style={{ fontSize: 12.5, fontWeight: 500, color: 'var(--text-strong)' }}>
                    {locale === 'en' ? 'Forum' : 'Форум'}
                  </div>
                  <div style={{ fontSize: 11, color: 'var(--text-muted)' }}>
                    {locale === 'en' ? 'Topics & threads' : 'Темы и ветки'}
                  </div>
                </div>
              </button>
            </div>
          </div>

          <div>
            <div className="nav-section-title" style={{ paddingLeft: 2, marginBottom: 6 }}>
              {t('nameLabel')}
            </div>
            <input
              className="field-input"
              value={name}
              onChange={(e) => setName(e.target.value)}
              placeholder={
                kind === 'voice'
                  ? t('channelVoicePlaceholder')
                  : kind === 'forum'
                    ? locale === 'en'
                      ? 'discussions-and-ideas'
                      : 'обсуждения-и-идеи'
                    : t('channelTextPlaceholder')
              }
              autoFocus
            />
          </div>

          {kind === 'text' && privacyModesEnabled && (
            <div>
              <div className="nav-section-title" style={{ paddingLeft: 2, marginBottom: 8 }}>
                {t('channelPrivacyLabel')}
              </div>
              <div style={{ display: 'grid', gridTemplateColumns: '1fr 1fr', gap: 7 }}>
                {CHANNEL_PRIVACY_LEVELS.map((lvl) => {
                  const meta = privacyMeta[lvl];
                  const active = privacyType === lvl;
                  return (
                    <button
                      type="button"
                      key={lvl}
                      className="selectable-row"
                      style={{
                        padding: '8px 10px',
                        borderColor: active ? meta.colorVar : 'var(--border)',
                        background: active ? 'var(--bg-active)' : 'var(--bg-canvas)',
                      }}
                      onClick={() => setPrivacyType(lvl)}
                    >
                      <PrivacyIcon level={lvl} size={13} />
                      <span style={{ fontSize: 12.5, color: 'var(--text-strong)' }}>
                        {meta.title}
                      </span>
                    </button>
                  );
                })}
              </div>
            </div>
          )}

          <div style={{ display: 'flex', justifyContent: 'flex-end', gap: 8, marginTop: 4 }}>
            <button type="button" className="btn-ghost" onClick={onClose}>
              {t('cancel')}
            </button>
            <button type="submit" className="btn-primary" disabled={!name.trim()}>
              {t('createChannelBtn')}
            </button>
          </div>
        </form>
      </div>
    </div>
  );
};

interface ChannelSettingsModalProps {
  guild: Guild;
  channel: GuildChannel;
  onClose: () => void;
  onSaveChannel: (params: {
    channelId: string;
    name: string;
    allowedRoleIds: string[] | null;
  }) => Promise<void>;
  onDeleteChannel: (channelId: string) => Promise<void>;
}

export const ChannelSettingsModal: React.FC<ChannelSettingsModalProps> = ({
  guild,
  channel,
  onClose,
  onSaveChannel,
  onDeleteChannel,
}) => {
  const { locale, t } = useI18n();
  const [name, setName] = useState(channel.name);
  const [restricted, setRestricted] = useState(
    Boolean(channel.allowedRoleIds && channel.allowedRoleIds.length > 0),
  );
  const [selectedRoleIds, setSelectedRoleIds] = useState<string[]>(
    channel.allowedRoleIds ?? [],
  );
  const [confirmDelete, setConfirmDelete] = useState(false);
  const [saving, setSaving] = useState(false);

  const toggleRole = (rid: string) => {
    setSelectedRoleIds((prev) =>
      prev.includes(rid) ? prev.filter((x) => x !== rid) : [...prev, rid],
    );
  };

  const handleSave = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!name.trim() || saving) return;
    setSaving(true);
    try {
      await onSaveChannel({
        channelId: channel.id,
        name: name.trim(),
        allowedRoleIds: restricted ? selectedRoleIds : null,
      });
      onClose();
    } finally {
      setSaving(false);
    }
  };

  const kindLabel =
    channel.kind === 'voice'
      ? locale === 'en'
        ? 'Voice channel'
        : 'Голосовой канал'
      : channel.kind === 'forum'
        ? locale === 'en'
          ? 'Forum channel'
          : 'Форум'
        : locale === 'en'
          ? 'Text channel'
          : 'Текстовый канал';

  return (
    <div className="modal-backdrop" onClick={onClose}>
      <div className="modal-card" role="dialog" aria-modal="true" onClick={(e) => e.stopPropagation()}>
        <div className="modal-head">
          <div>
            <h2 className="modal-title">
              {locale === 'en' ? 'Channel Settings' : 'Настройки канала'}
            </h2>
            <div style={{ fontSize: 12, color: 'var(--text-muted)', marginTop: 2 }}>
              {kindLabel} · {guild.name}
            </div>
          </div>
          <button type="button" className="icon-btn" onClick={onClose} aria-label={t('close')}>
            <X size={16} />
          </button>
        </div>

        <form onSubmit={(e) => void handleSave(e)} style={{ display: 'flex', flexDirection: 'column', gap: 14 }}>
          <div>
            <div className="nav-section-title" style={{ paddingLeft: 2, marginBottom: 6 }}>
              {t('nameLabel')}
            </div>
            <input
              className="field-input"
              value={name}
              disabled={!guild.isOwner}
              onChange={(e) => setName(e.target.value)}
            />
          </div>

          <div className="security-block" style={{ padding: '11px 12px' }}>
            <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: 10 }}>
              <div style={{ display: 'flex', alignItems: 'center', gap: 8 }}>
                <Lock size={14} color={restricted ? 'var(--gold-hover)' : 'var(--text-muted)'} />
                <div>
                  <div style={{ fontSize: 13, fontWeight: 500, color: 'var(--text-strong)' }}>
                    {locale === 'en' ? 'Private channel access' : 'Ограниченный доступ по ролям'}
                  </div>
                  <div style={{ fontSize: 11.5, color: 'var(--text-muted)' }}>
                    {locale === 'en'
                      ? 'Only selected roles (and owner) can access this channel'
                      : 'Доступ только выбранным ролям и владельцу гильдии'}
                  </div>
                </div>
              </div>
              <button
                type="button"
                className={restricted ? 'btn-primary' : 'btn-ghost'}
                style={{ height: 28, fontSize: 12 }}
                disabled={!guild.isOwner}
                onClick={() => setRestricted((v) => !v)}
              >
                {restricted ? t('on') : t('off')}
              </button>
            </div>

            {restricted && (
              <div style={{ display: 'flex', flexWrap: 'wrap', gap: 6, marginTop: 10 }}>
                {guild.roles.map((role) => {
                  const active = selectedRoleIds.includes(role.id);
                  return (
                    <button
                      key={role.id}
                      type="button"
                      disabled={!guild.isOwner}
                      className={`profile-btn ${active ? 'active' : ''}`}
                      style={{ flex: '0 0 auto', padding: '4px 10px', fontSize: 12, gap: 5 }}
                      onClick={() => toggleRole(role.id)}
                    >
                      <Shield size={11.5} color={active ? 'var(--gold-hover)' : 'var(--text-muted)'} />
                      <span>{role.name}</span>
                    </button>
                  );
                })}
              </div>
            )}
          </div>

          {guild.isOwner && (
            <div className="security-block" style={{ padding: '10px 12px', borderColor: 'rgba(201, 59, 59, 0.35)' }}>
              {!confirmDelete ? (
                <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between' }}>
                  <span style={{ fontSize: 12.5, color: 'var(--text-secondary)' }}>
                    {locale === 'en' ? 'Delete this channel permanently' : 'Удалить канал навсегда'}
                  </span>
                  <button
                    type="button"
                    className="btn-danger"
                    style={{ height: 28, padding: '0 10px', fontSize: 12 }}
                    onClick={() => setConfirmDelete(true)}
                  >
                    <Trash2 size={12.5} />
                    <span>{t('deleteTitle')}</span>
                  </button>
                </div>
              ) : (
                <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: 8 }}>
                  <span style={{ fontSize: 12, color: '#f09595' }}>
                    {locale === 'en' ? `Delete «${channel.name}»?` : `Точно удалить «${channel.name}»?`}
                  </span>
                  <div style={{ display: 'flex', gap: 6 }}>
                    <button
                      type="button"
                      className="btn-ghost"
                      style={{ height: 28, padding: '0 10px', fontSize: 12 }}
                      onClick={() => setConfirmDelete(false)}
                    >
                      {t('cancel')}
                    </button>
                    <button
                      type="button"
                      className="btn-danger"
                      style={{ height: 28, padding: '0 10px', fontSize: 12 }}
                      onClick={() => {
                        void onDeleteChannel(channel.id).then(onClose);
                      }}
                    >
                      {t('deleteTitle')}
                    </button>
                  </div>
                </div>
              )}
            </div>
          )}

          <div style={{ display: 'flex', justifyContent: 'flex-end', gap: 8 }}>
            <button type="button" className="btn-ghost" onClick={onClose}>
              {t('cancel')}
            </button>
            {guild.isOwner && (
              <button type="submit" className="btn-primary" disabled={!name.trim() || saving}>
                <Check size={14} />
                <span>{t('save')}</span>
              </button>
            )}
          </div>
        </form>
      </div>
    </div>
  );
};

interface GuildInviteModalProps {
  guild: Guild;
  contacts: Contact[];
  nodes: NodeDescriptor[];
  onClose: () => void;
  onInviteContact: (contact: Contact) => void;
  onApproveKnock: (knockId: string) => void;
  onRejectKnock: (knockId: string) => void;
  onToggleAutoFailover: () => void;
  onMigrateGuildNode: (newPrimaryAddress: string) => void;
  onNotify: (msg: string) => void;
}

export const GuildInviteModal: React.FC<GuildInviteModalProps> = ({
  guild,
  contacts,
  nodes,
  onClose,
  onInviteContact,
  onApproveKnock,
  onRejectKnock,
  onToggleAutoFailover,
  onMigrateGuildNode,
  onNotify,
}) => {
  const { t, policyLabel } = useI18n();
  const [tab, setTab] = useState<'invite' | 'knocks' | 'nodes'>('invite');
  const [copied, setCopied] = useState(false);
  const [invitedIds, setInvitedIds] = useState<string[]>([]);

  const inviteLink = `rune://guild/${guild.id}@${guild.primaryNode}`;
  const memberIds = new Set(guild.members.map((m) => m.id));
  const invitableContacts = contacts.filter((c) => !c.blocked && !memberIds.has(c.id));
  const knocks = guild.knockRequests ?? [];

  const handleCopy = () => {
    navigator.clipboard?.writeText(inviteLink).catch(() => {});
    setCopied(true);
    onNotify(t('toastGuildInviteCopied'));
    window.setTimeout(() => setCopied(false), 1600);
  };

  return (
    <div className="modal-backdrop" onClick={onClose}>
      <div className="modal-card wide" role="dialog" aria-modal="true" onClick={(e) => e.stopPropagation()}>
        <div className="modal-head">
          <div>
            <h2 className="modal-title">
              {t('guildPrefix')} «{guild.name}»
            </h2>
            <div style={{ fontSize: 12, color: 'var(--text-muted)', marginTop: 2 }}>
              {t('accessPrefix')} {policyLabel(guild.joinPolicy)} · {t('nodePrefix')}{' '}
              {guild.primaryNode}
            </div>
          </div>
          <button type="button" className="icon-btn" onClick={onClose} aria-label={t('close')}>
            <X size={16} />
          </button>
        </div>

        <div className="modal-tabs">
          <button
            type="button"
            className={`modal-tab ${tab === 'invite' ? 'active' : ''}`}
            onClick={() => setTab('invite')}
          >
            {t('tabInvite')}
          </button>
          <button
            type="button"
            className={`modal-tab ${tab === 'knocks' ? 'active' : ''}`}
            onClick={() => setTab('knocks')}
          >
            {t('tabKnocks')}
            {knocks.length > 0 ? ` (${knocks.length})` : ''}
          </button>
          <button
            type="button"
            className={`modal-tab ${tab === 'nodes' ? 'active' : ''}`}
            onClick={() => setTab('nodes')}
          >
            {t('tabNodesMigration')}
          </button>
        </div>

        {tab === 'invite' && (
          <div className="modal-tab-body" key="invite">
            <div className="qr-frame" style={{ padding: 16 }}>
              <RunicQrSvg value={inviteLink} size={186} variant="crystal" />
              <div className="mono-copy-strip" style={{ marginTop: 14, width: '100%' }}>
                <span className="mono-copy-text">{inviteLink}</span>
                <button
                  type="button"
                  className="btn-primary"
                  style={{ height: 30, padding: '0 12px', fontSize: 12 }}
                  onClick={handleCopy}
                >
                  {copied ? <Check size={13} /> : <Copy size={13} />}
                  <span>{copied ? t('copied') : t('copy')}</span>
                </button>
              </div>
            </div>

            {invitableContacts.length > 0 && (
              <div style={{ marginTop: 14 }}>
                <div className="nav-section-title" style={{ paddingLeft: 2, marginBottom: 8 }}>
                  {t('inviteFriendsDirect')}
                </div>
                <div style={{ display: 'flex', flexDirection: 'column', gap: 6 }}>
                  {invitableContacts.map((contact) => {
                    const sent = invitedIds.includes(contact.id);
                    return (
                      <div
                        key={contact.id}
                        className="selectable-row"
                        style={{ justifyContent: 'space-between', padding: '8px 12px' }}
                      >
                        <div style={{ display: 'flex', alignItems: 'center', gap: 10 }}>
                          <AvatarMark
                            name={contact.displayName}
                            crystalSeed={contact.runeId || contact.id}
                            size={28}
                          />
                          <span style={{ fontSize: 13, color: 'var(--text-strong)' }}>
                            {contact.petname || contact.displayName}
                          </span>
                        </div>
                        <button
                          type="button"
                          className={sent ? 'btn-ghost' : 'btn-primary'}
                          style={{ height: 28, padding: '0 11px', fontSize: 12 }}
                          disabled={sent}
                          onClick={() => {
                            setInvitedIds((prev) => [...prev, contact.id]);
                            onInviteContact(contact);
                          }}
                        >
                          {sent ? (
                            <>
                              <Check size={12.5} />
                              <span>{t('sentBtn')}</span>
                            </>
                          ) : (
                            <>
                              <UserPlus size={12.5} />
                              <span>{t('inviteBtn')}</span>
                            </>
                          )}
                        </button>
                      </div>
                    );
                  })}
                </div>
              </div>
            )}
          </div>
        )}

        {tab === 'knocks' && (
          <div className="modal-tab-body" key="knocks">
            {knocks.length === 0 ? (
              <div style={{ padding: '32px 0', textAlign: 'center', fontSize: 13, color: 'var(--text-muted)' }}>
                {t('noKnocks')}
              </div>
            ) : (
              <div style={{ display: 'flex', flexDirection: 'column', gap: 10 }}>
                {knocks.map((k) => (
                  <div key={k.id} className="security-block">
                    <div
                      style={{
                        display: 'flex',
                        alignItems: 'center',
                        justifyContent: 'space-between',
                        marginBottom: 6,
                      }}
                    >
                      <div style={{ display: 'flex', alignItems: 'center', gap: 9 }}>
                        <AvatarMark name={k.applicantName} size={28} />
                        <div>
                          <div style={{ fontSize: 13.5, fontWeight: 500, color: 'var(--text-strong)' }}>
                            {k.applicantName}
                          </div>
                          <div style={{ fontSize: 11, color: 'var(--text-muted)' }}>
                            {t('submittedAt')} {k.createdAt}
                          </div>
                        </div>
                      </div>

                      <div style={{ display: 'flex', gap: 6 }}>
                        <button
                          type="button"
                          className="btn-ghost"
                          style={{ height: 30, padding: '0 11px', fontSize: 12 }}
                          onClick={() => onRejectKnock(k.id)}
                        >
                          <UserX size={13} />
                          <span>{t('rejectBtn')}</span>
                        </button>
                        <button
                          type="button"
                          className="btn-primary"
                          style={{ height: 30, padding: '0 12px', fontSize: 12 }}
                          onClick={() => onApproveKnock(k.id)}
                        >
                          <UserCheck size={13} />
                          <span>{t('approveBtn')}</span>
                        </button>
                      </div>
                    </div>
                    <p style={{ margin: 0, fontSize: 12.5, color: 'var(--text-secondary)' }}>
                      {k.introText}
                    </p>
                  </div>
                ))}
              </div>
            )}
          </div>
        )}

        {tab === 'nodes' && (
          <div className="modal-tab-body" key="nodes">
            <div className="setting-row" style={{ paddingTop: 0 }}>
              <div>
                <div style={{ fontSize: 13.5, color: 'var(--text-strong)' }}>
                  {t('autoFailoverTitle')}
                </div>
                <div style={{ fontSize: 12, color: 'var(--text-muted)' }}>
                  {t('autoFailoverDesc')}
                </div>
              </div>
              <button
                type="button"
                className={guild.autoFailover ? 'btn-primary' : 'btn-ghost'}
                style={{ height: 30, fontSize: 12 }}
                onClick={onToggleAutoFailover}
              >
                {guild.autoFailover ? t('enabled') : t('disabled')}
              </button>
            </div>

            <div style={{ marginTop: 12 }}>
              <div className="nav-section-title" style={{ paddingLeft: 0, marginBottom: 8 }}>
                {t('migrateManualHeading')}
              </div>
              <div style={{ display: 'flex', flexDirection: 'column', gap: 7 }}>
                {nodes.map((node) => {
                  const host = node.address.split(':')[0];
                  const isCurrent = guild.primaryNode === host || guild.primaryNode === node.address;
                  return (
                    <div
                      key={node.id}
                      className="selectable-row"
                      style={{
                        justifyContent: 'space-between',
                        padding: '9px 12px',
                        borderColor: isCurrent ? 'var(--gold-border)' : 'var(--border)',
                      }}
                    >
                      <div>
                        <div style={{ fontSize: 13, fontWeight: 500, color: 'var(--text-strong)' }}>
                          {node.name}{' '}
                          <span style={{ fontFamily: 'var(--font-mono)', fontSize: 11.5, color: 'var(--text-muted)' }}>
                            {host}
                          </span>
                        </div>
                        <div style={{ fontSize: 11.5, color: 'var(--text-muted)' }}>
                          {node.pingMs} {t('msUnit')} · {t('upToWord')} {node.maxBlobMb}{' '}
                          {t('mbUnit')} · {t('uptimeWord')} {node.uptime}
                        </div>
                      </div>

                      {isCurrent ? (
                        <span style={{ fontSize: 12, color: 'var(--gold-hover)' }}>
                          {t('primaryNodeBadge')}
                        </span>
                      ) : (
                        <button
                          type="button"
                          className="btn-ghost"
                          style={{ height: 28, padding: '0 11px', fontSize: 12 }}
                          onClick={() => onMigrateGuildNode(host)}
                        >
                          <ArrowRightLeft size={12} />
                          <span>{t('migrateHereBtn')}</span>
                        </button>
                      )}
                    </div>
                  );
                })}
              </div>
            </div>
          </div>
        )}
      </div>
    </div>
  );
};

interface LargeFileModalProps {
  filename: string;
  sizeLabel: string;
  sizeMb: number;
  nodeLimitMb: number;
  nodes: NodeDescriptor[];
  onClose: () => void;
  onConfirm: (strategy: LargeFileStrategyChoice, selectedNode?: NodeDescriptor) => void;
}

export const LargeFileModal: React.FC<LargeFileModalProps> = ({
  filename,
  sizeLabel,
  sizeMb,
  nodeLimitMb,
  nodes,
  onClose,
  onConfirm,
}) => {
  const { t } = useI18n();
  const eligibleNodes = nodes.filter((n) => n.maxBlobMb >= sizeMb);
  const [strategy, setStrategy] = useState<LargeFileStrategyChoice>('p2p_only');
  const [manualNodeId, setManualNodeId] = useState<string>(eligibleNodes[0]?.id ?? '');

  const selectedNode = eligibleNodes.find((n) => n.id === manualNodeId);

  return (
    <div className="modal-backdrop" onClick={onClose}>
      <div className="modal-card" role="dialog" aria-modal="true" onClick={(e) => e.stopPropagation()}>
        <div className="modal-head">
          <h2 className="modal-title">{t('largeFileTitle')}</h2>
          <button type="button" className="icon-btn" onClick={onClose} aria-label={t('close')}>
            <X size={16} />
          </button>
        </div>

        <div className="large-file-summary">
          <div className="file-icon">
            <FileArchive size={16} />
          </div>
          <div style={{ minWidth: 0, flex: 1 }}>
            <div className="file-name">{filename}</div>
            <div className="file-size">
              {sizeLabel} · {t('nodeLimitText')} {nodeLimitMb} {t('mbUnit')}
            </div>
          </div>
        </div>

        <p style={{ margin: '12px 0 14px', fontSize: 12.5, color: 'var(--text-muted)' }}>
          {t('largeFileLead')}
        </p>

        <div style={{ display: 'flex', flexDirection: 'column', gap: 8 }}>
          <button
            type="button"
            className="selectable-row"
            onClick={() => setStrategy('p2p_only')}
            style={{
              borderColor: strategy === 'p2p_only' ? 'var(--priv-shadow)' : 'var(--border)',
              background: strategy === 'p2p_only' ? 'var(--bg-active)' : 'var(--bg-canvas)',
            }}
          >
            <span className="strategy-icon-circle" style={{ borderColor: 'var(--priv-shadow)' }}>
              <Radio size={14} color="var(--priv-shadow)" />
            </span>
            <div style={{ minWidth: 0 }}>
              <div style={{ fontSize: 13.5, fontWeight: 500, color: 'var(--text-strong)' }}>
                {t('stratP2pTitle')}
              </div>
              <div style={{ fontSize: 12, color: 'var(--text-muted)', marginTop: 1 }}>
                {t('stratP2pDesc')}
              </div>
            </div>
          </button>

          <button
            type="button"
            className="selectable-row"
            onClick={() => setStrategy('auto_public_node')}
            style={{
              borderColor: strategy === 'auto_public_node' ? 'var(--gold-border)' : 'var(--border)',
              background: strategy === 'auto_public_node' ? 'var(--bg-active)' : 'var(--bg-canvas)',
            }}
          >
            <span className="strategy-icon-circle" style={{ borderColor: 'var(--gold-border)' }}>
              <Globe size={14} color="var(--gold-hover)" />
            </span>
            <div style={{ minWidth: 0 }}>
              <div style={{ fontSize: 13.5, fontWeight: 500, color: 'var(--text-strong)' }}>
                {t('stratAutoTitle')}
              </div>
              <div style={{ fontSize: 12, color: 'var(--text-muted)', marginTop: 1 }}>
                {t('stratAutoDesc')}
              </div>
            </div>
          </button>

          <button
            type="button"
            className="selectable-row"
            disabled={eligibleNodes.length === 0}
            onClick={() => setStrategy('manual_node')}
            style={{
              borderColor: strategy === 'manual_node' ? 'var(--gold-border)' : 'var(--border)',
              background: strategy === 'manual_node' ? 'var(--bg-active)' : 'var(--bg-canvas)',
              opacity: eligibleNodes.length === 0 ? 0.45 : 1,
            }}
          >
            <span className="strategy-icon-circle">
              <Server size={14} color="var(--text-secondary)" />
            </span>
            <div style={{ minWidth: 0 }}>
              <div style={{ fontSize: 13.5, fontWeight: 500, color: 'var(--text-strong)' }}>
                {t('stratManualTitle')}
              </div>
              <div style={{ fontSize: 12, color: 'var(--text-muted)', marginTop: 1 }}>
                {eligibleNodes.length > 0
                  ? `${t('stratManualCount')} ${eligibleNodes.length}`
                  : t('stratManualNone')}
              </div>
            </div>
          </button>
        </div>

        {strategy === 'manual_node' && eligibleNodes.length > 0 && (
          <div style={{ marginTop: 12, display: 'flex', flexDirection: 'column', gap: 6 }}>
            {eligibleNodes.map((node) => {
              const active = node.id === manualNodeId;
              return (
                <button
                  type="button"
                  key={node.id}
                  className="selectable-row"
                  style={{
                    padding: '8px 11px',
                    justifyContent: 'space-between',
                    borderColor: active ? 'var(--gold-border)' : 'var(--border)',
                  }}
                  onClick={() => setManualNodeId(node.id)}
                >
                  <span style={{ fontSize: 12.5, color: 'var(--text-strong)' }}>
                    {node.name}{' '}
                    <span style={{ color: 'var(--text-muted)', fontFamily: 'var(--font-mono)' }}>
                      ({node.address})
                    </span>
                  </span>
                  <span style={{ fontSize: 11.5, fontFamily: 'var(--font-mono)', color: 'var(--gold-hover)' }}>
                    {t('upToWord')} {node.maxBlobMb} {t('mbUnit')}
                  </span>
                </button>
              );
            })}
          </div>
        )}

        <div style={{ marginTop: 20, display: 'flex', justifyContent: 'flex-end', gap: 8 }}>
          <button type="button" className="btn-ghost" onClick={onClose}>
            {t('cancel')}
          </button>
          <button
            type="button"
            className="btn-primary"
            disabled={strategy === 'manual_node' && !selectedNode}
            onClick={() => onConfirm(strategy, selectedNode)}
          >
            {t('sendFileBtn')}
          </button>
        </div>
      </div>
    </div>
  );
};
