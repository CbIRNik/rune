import React, { useEffect, useMemo, useRef, useState } from 'react';
import {
  ArrowRightLeft,
  Check,
  Copy,
  Image as ImageIcon,
  Plus,
  Server,
  Shield,
  SlidersHorizontal,
  Sparkles,
  Trash2,
  UserCheck,
  UserMinus,
  UserPlus,
  UserX,
  Users,
  X,
} from 'lucide-react';
import { useI18n } from '../i18n';
import { generateGem } from '../runeGen';
import {
  Contact,
  Guild,
  GuildRole,
  NodeDescriptor,
  ROLE_PERM,
} from '../types/rune';
import { AvatarCropModal } from './AvatarCropModal';
import { RuneCrystal3D } from './RuneCrystal3D';
import { AvatarMark, GuildMark, RunicQrSvg } from './RuneEmblem';

export type GuildSettingsSection = 'overview' | 'roles' | 'members' | 'nodes';

interface GuildSettingsPageProps {
  guild: Guild;
  contacts: Contact[];
  nodes: NodeDescriptor[];
  advancedMode?: boolean;
  onClose: () => void;
  onSaveOverview: (patch: {
    name: string;
    description: string;
    avatarUrl?: string;
    joinPolicy: Guild['joinPolicy'];
    historyVisibility: 'Strict' | 'Shared';
  }) => Promise<void>;
  onSaveRoles: (roles: GuildRole[], defaultRolePermissions: number) => Promise<void>;
  onAssignMemberAccess: (params: {
    memberId: string;
    mode: 'role' | 'custom';
    roleId?: string;
    customPermissions?: number;
  }) => Promise<void>;
  onSaveMemberStatus: (memberId: string, statusText: string) => Promise<void>;
  onBanMember: (memberId: string, displayName: string) => void;
  onInviteContact: (contact: Contact) => void;
  onApproveKnock: (knockId: string) => void;
  onRejectKnock: (knockId: string) => void;
  onToggleAutoFailover: () => void;
  onMigrateGuildNode: (newPrimaryAddress: string) => void;
  onNotify: (msg: string) => void;
}

const POLICIES: Guild['joinPolicy'][] = ['Закрытая', 'По заявке', 'Открытая'];

export const GuildSettingsPage: React.FC<GuildSettingsPageProps> = ({
  guild,
  contacts,
  nodes,
  advancedMode = false,
  onClose,
  onSaveOverview,
  onSaveRoles,
  onAssignMemberAccess,
  onSaveMemberStatus,
  onBanMember,
  onInviteContact,
  onApproveKnock,
  onRejectKnock,
  onToggleAutoFailover,
  onMigrateGuildNode,
  onNotify,
}) => {
  const { locale, t, policyLabel } = useI18n();
  const [section, setSection] = useState<GuildSettingsSection>('overview');

  // Overview state
  const [name, setName] = useState(guild.name);
  const [description, setDescription] = useState(guild.description ?? '');
  const [avatarUrl, setAvatarUrl] = useState<string | undefined>(guild.avatarUrl);
  const [joinPolicy, setJoinPolicy] = useState<Guild['joinPolicy']>(guild.joinPolicy);
  const [historyVisibility, setHistoryVisibility] = useState<'Strict' | 'Shared'>(
    guild.historyVisibility,
  );
  const [savingOverview, setSavingOverview] = useState(false);
  const [cropAvatarFile, setCropAvatarFile] = useState<File | null>(null);
  const avatarInputRef = useRef<HTMLInputElement | null>(null);
  const contentScrollRef = useRef<HTMLDivElement | null>(null);

  useEffect(() => {
    contentScrollRef.current?.scrollTo({ top: 0 });
  }, [section]);
  const [statusDrafts, setStatusDrafts] = useState<Record<string, string>>({});
  const [customPermDrafts, setCustomPermDrafts] = useState<Record<string, number>>({});
  const [expandedCustomMemberId, setExpandedCustomMemberId] = useState<string | null>(null);

  // Roles state
  const defaultRoleId = guild.defaultRoleId ?? '1';
  const [draftRoles, setDraftRoles] = useState<GuildRole[]>(() =>
    guild.roles.map((r) => ({
      ...r,
      permissions: r.permissions ?? ROLE_PERM.DEFAULT_MEMBER,
    })),
  );
  const [selectedRoleId, setSelectedRoleId] = useState<string>(defaultRoleId);
  const [newRoleName, setNewRoleName] = useState('');
  const [savingRoles, setSavingRoles] = useState(false);

  // Invite state
  const [copied, setCopied] = useState(false);
  const [invitedIds, setInvitedIds] = useState<string[]>([]);

  useEffect(() => {
    setName(guild.name);
    setDescription(guild.description ?? '');
    setAvatarUrl(guild.avatarUrl);
    setJoinPolicy(guild.joinPolicy);
    setHistoryVisibility(guild.historyVisibility);
    setDraftRoles(
      guild.roles.map((r) => ({
        ...r,
        permissions: r.permissions ?? ROLE_PERM.DEFAULT_MEMBER,
      })),
    );
  }, [guild]);

  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === 'Escape') onClose();
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, [onClose]);

  const guildGem = useMemo(() => generateGem(`guild:${guild.runeSeed}`), [guild.runeSeed]);
  const inviteLink = `rune://guild/${guild.id}@${guild.primaryNode}`;
  const memberIds = new Set(guild.members.map((m) => m.id));
  const invitableContacts = contacts.filter((c) => !c.blocked && !memberIds.has(c.id));
  const knocks = guild.knockRequests ?? [];

  const permList: Array<{ bit: number; label: string; desc: string }> = [
    {
      bit: ROLE_PERM.WRITE,
      label: locale === 'en' ? 'Send messages' : 'Отправлять сообщения',
      desc:
        locale === 'en'
          ? 'Write in text channels and upload files'
          : 'Писать в текстовые каналы и загружать файлы',
    },
    {
      bit: ROLE_PERM.SPEAK,
      label: locale === 'en' ? 'Speak in voice rooms' : 'Говорить в голосовых комнатах',
      desc:
        locale === 'en'
          ? 'Join voice channels and stream screen'
          : 'Входить в голосовые каналы и запускать стримы',
    },
    {
      bit: ROLE_PERM.CREATE_INVITE,
      label: locale === 'en' ? 'Invite members' : 'Приглашать участников',
      desc:
        locale === 'en'
          ? 'Issue invites and approve knock requests'
          : 'Создавать инвайты и одобрять заявки',
    },
    {
      bit: ROLE_PERM.DELETE_ANY,
      label: locale === 'en' ? 'Delete any messages' : 'Удалять чужие сообщения',
      desc:
        locale === 'en'
          ? 'Moderate and delete messages in guild channels'
          : 'Модерировать и удалять сообщения в каналах',
    },
    {
      bit: ROLE_PERM.KICK_BAN,
      label: locale === 'en' ? 'Kick & ban members' : 'Исключать и банить',
      desc:
        locale === 'en'
          ? 'Remove members and rotate MLS epoch keys'
          : 'Исключать участников с ротацией MLS-ключей',
    },
    {
      bit: ROLE_PERM.MANAGE_CHANNELS,
      label: locale === 'en' ? 'Manage channels' : 'Управлять каналами',
      desc:
        locale === 'en'
          ? 'Create and remove text/voice channels'
          : 'Создавать и удалять текстовые и голосовые каналы',
    },
    {
      bit: ROLE_PERM.MANAGE_CONFIG,
      label: locale === 'en' ? 'Administrator (Manage Guild)' : 'Администратор (Настройки гильдии)',
      desc:
        locale === 'en'
          ? 'Sign GuildConfig updates, manage roles and nodes'
          : 'Подписывать конфиг гильдии, управлять ролями и нодами',
    },
  ];

  const selectedRole =
    draftRoles.find((r) => r.id === selectedRoleId) ?? draftRoles[0] ?? null;

  const handleAvatarFileChange = (file: File) => {
    setCropAvatarFile(file);
  };

  const handleSaveOverviewClick = async () => {
    if (!name.trim() || savingOverview) return;
    setSavingOverview(true);
    try {
      await onSaveOverview({
        name: name.trim(),
        description,
        avatarUrl,
        joinPolicy,
        historyVisibility,
      });
    } finally {
      setSavingOverview(false);
    }
  };

  const handleAddRole = () => {
    const trimmed = newRoleName.trim();
    if (!trimmed) return;
    const maxNumeric = draftRoles.reduce((acc, r) => {
      const n = Number(r.id);
      return Number.isFinite(n) && n > acc ? n : acc;
    }, 3);
    const nextId = String(maxNumeric + 1);
    const created: GuildRole = {
      id: nextId,
      name: trimmed,
      permissions: ROLE_PERM.DEFAULT_MEMBER,
      color: null,
    };
    setDraftRoles((prev) => [...prev, created]);
    setSelectedRoleId(nextId);
    setNewRoleName('');
  };

  const handleToggleRolePerm = (roleId: string, bit: number) => {
    setDraftRoles((prev) =>
      prev.map((r) =>
        r.id === roleId
          ? { ...r, permissions: (r.permissions ?? 0) ^ bit }
          : r,
      ),
    );
  };

  const handleRenameRole = (roleId: string, nextName: string) => {
    setDraftRoles((prev) =>
      prev.map((r) => (r.id === roleId ? { ...r, name: nextName } : r)),
    );
  };

  const handleDeleteRole = (roleId: string) => {
    if (roleId === defaultRoleId) return;
    setDraftRoles((prev) => prev.filter((r) => r.id !== roleId));
    if (selectedRoleId === roleId) setSelectedRoleId(defaultRoleId);
  };

  const handleSaveRolesClick = async () => {
    if (savingRoles) return;
    setSavingRoles(true);
    try {
      const defRole = draftRoles.find((r) => r.id === defaultRoleId);
      await onSaveRoles(draftRoles, defRole?.permissions ?? ROLE_PERM.DEFAULT_MEMBER);
    } finally {
      setSavingRoles(false);
    }
  };

  const navBtn = (
    id: GuildSettingsSection,
    label: string,
    icon: React.ReactNode,
    badge?: React.ReactNode,
  ) => (
    <button
      type="button"
      className={`nav-row ${section === id ? 'active' : ''}`}
      onClick={() => setSection(id)}
    >
      {section === id && (
        <span className="nav-row-accent" style={{ backgroundColor: 'var(--gold)' }} />
      )}
      <span className="nav-row-icon">{icon}</span>
      <span className="nav-row-label">{label}</span>
      {badge}
    </button>
  );

  return (
    <div
      className="profile-page-overlay"
      role="dialog"
      aria-modal="true"
      aria-label={locale === 'en' ? 'Guild Settings' : 'Настройки гильдии'}
    >
      <input
        ref={avatarInputRef}
        type="file"
        accept="image/*"
        style={{ display: 'none' }}
        onChange={(e) => {
          const f = e.target.files?.[0];
          if (f) void handleAvatarFileChange(f);
          e.target.value = '';
        }}
      />

      <div className="profile-page-layout">
        <div className="profile-mobile-header">
          <div style={{ minWidth: 0, paddingRight: 8 }}>
            <div className="profile-mobile-header-title" style={{ paddingRight: 0 }}>
              {guild.name}
            </div>
            <div style={{ fontSize: 11, color: 'var(--text-faint)', fontFamily: 'var(--font-mono)' }}>
              v{guild.mlsEpoch} · {policyLabel(guild.joinPolicy)}
            </div>
          </div>
          <button
            type="button"
            className="icon-btn"
            onClick={onClose}
            aria-label={t('close')}
          >
            <X size={18} />
          </button>
        </div>
        <nav className="profile-page-nav">
          <div
            className="guild-nav-identity-block"
            style={{ display: 'flex', alignItems: 'center', gap: 10, padding: '0 8px 14px' }}
          >
            <div
              className="rail-circle-btn active"
              style={{ width: 34, height: 34, pointerEvents: 'none', flexShrink: 0 }}
            >
              <GuildMark seed={guild.runeSeed} avatarUrl={avatarUrl} size={18} active />
            </div>
            <div style={{ minWidth: 0 }}>
              <div
                style={{
                  fontSize: 13.5,
                  fontWeight: 600,
                  color: 'var(--text-strong)',
                  overflow: 'hidden',
                  textOverflow: 'ellipsis',
                  whiteSpace: 'nowrap',
                }}
              >
                {guild.name}
              </div>
              <div style={{ fontSize: 11, color: 'var(--text-faint)', fontFamily: 'var(--font-mono)' }}>
                v{guild.mlsEpoch} · {policyLabel(guild.joinPolicy)}
              </div>
            </div>
          </div>

          <div className="nav-section-title" style={{ paddingLeft: 10, marginBottom: 8 }}>
            {locale === 'en' ? 'Guild' : 'Гильдия'}
          </div>

          {navBtn(
            'overview',
            locale === 'en' ? 'Overview & Rune' : 'Обзор и руна',
            <Sparkles size={14} />,
          )}
          {navBtn(
            'roles',
            locale === 'en' ? 'Roles & Permissions' : 'Роли и права',
            <Shield size={14} />,
            <span className="nav-unread" style={{ color: 'var(--text-muted)' }}>
              {draftRoles.length}
            </span>,
          )}
          {navBtn(
            'members',
            locale === 'en' ? 'Members & Invites' : 'Участники и инвайты',
            <Users size={14} />,
            knocks.length > 0 ? (
              <span className="nav-unread">{knocks.length}</span>
            ) : (
              <span className="nav-unread" style={{ color: 'var(--text-muted)' }}>
                {guild.members.length}
              </span>
            ),
          )}
          {advancedMode &&
            navBtn(
              'nodes',
              locale === 'en' ? 'Nodes & Failover' : 'Ноды и миграция',
              <Server size={14} />,
            )}
        </nav>

        <div className="profile-page-content" ref={contentScrollRef}>
          <div className="profile-close-anchor">
            <button
              type="button"
              className="profile-esc-btn"
              onClick={onClose}
              aria-label={t('close')}
            >
              <X size={17} />
            </button>
            <span className="profile-esc-label">ESC</span>
          </div>

          {/* ==================== OVERVIEW & 3D GUILD RUNE ==================== */}
          {section === 'overview' && (
            <div className="profile-section-view" key="overview">
              <h1 className="profile-page-heading">
                {locale === 'en' ? 'Overview & Guild Rune' : 'Обзор и руна гильдии'}
              </h1>
              <p className="profile-page-lead">
                {locale === 'en'
                  ? 'Every guild has an immutable 3D Rune generated from its cryptographic key, plus an optional custom avatar.'
                  : 'У каждой гильдии есть уникальная 3D-руна, порождённая её криптографическим ключом, и отдельный пользовательский аватар.'}
              </p>

              <div className="profile-editor-grid">
                <div className="profile-editor-col">
                  <div className="editor-field">
                    <label className="nav-section-title" style={{ paddingLeft: 2 }}>
                      {locale === 'en' ? 'Guild Avatar' : 'Аватар гильдии'}
                    </label>
                    <div style={{ display: 'flex', alignItems: 'center', gap: 12 }}>
                      <div
                        className="rail-circle-btn active"
                        style={{ width: 52, height: 52, pointerEvents: 'none', flexShrink: 0 }}
                      >
                        <GuildMark seed={guild.runeSeed} avatarUrl={avatarUrl} size={28} active />
                      </div>
                      <div style={{ display: 'flex', gap: 8, flexWrap: 'wrap' }}>
                        <button
                          type="button"
                          className="btn-ghost"
                          style={{ height: 32, fontSize: 12 }}
                          disabled={!guild.isOwner}
                          onClick={() => avatarInputRef.current?.click()}
                        >
                          <ImageIcon size={13} />
                          <span>{locale === 'en' ? 'Upload avatar' : 'Загрузить аватар'}</span>
                        </button>
                        {avatarUrl && guild.isOwner && (
                          <button
                            type="button"
                            className="btn-ghost"
                            style={{ height: 32, fontSize: 12 }}
                            onClick={() => setAvatarUrl(undefined)}
                          >
                            <Trash2 size={13} />
                            <span>{locale === 'en' ? 'Reset to Rune' : 'Сбросить на руну'}</span>
                          </button>
                        )}
                      </div>
                    </div>
                  </div>

                  <div className="editor-field">
                    <label className="nav-section-title" style={{ paddingLeft: 2 }}>
                      {t('nameLabel')}
                    </label>
                    <input
                      className="field-input"
                      value={name}
                      disabled={!guild.isOwner}
                      onChange={(e) => setName(e.target.value)}
                    />
                  </div>

                  <div className="editor-field">
                    <label className="nav-section-title" style={{ paddingLeft: 2 }}>
                      {locale === 'en' ? 'Description' : 'Описание гильдии'}
                    </label>
                    <textarea
                      className="field-textarea"
                      rows={3}
                      value={description}
                      disabled={!guild.isOwner}
                      onChange={(e) => setDescription(e.target.value)}
                      placeholder={
                        locale === 'en'
                          ? 'Describe your guild charter and purpose…'
                          : 'Расскажите об уставе и целях гильдии…'
                      }
                    />
                  </div>

                  <div className="editor-field">
                    <div className="nav-section-title" style={{ paddingLeft: 2, marginBottom: 8 }}>
                      {t('joinPolicyLabel')}
                    </div>
                    <div style={{ display: 'flex', gap: 8 }}>
                      {POLICIES.map((p) => (
                        <button
                          type="button"
                          key={p}
                          disabled={!guild.isOwner}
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
                          ? 'Hidden from Explore search. Entry only via signed invite rune.'
                          : 'Скрыта из поиска. Вход строго по личному инвайту (руне).'
                        : joinPolicy === 'По заявке'
                          ? locale === 'en'
                            ? 'Visible in Explore search. Users submit a knock request; admins approve entry.'
                            : 'Видна в «Обзоре». Пользователи подают заявку, а админ одобряет вход.'
                          : locale === 'en'
                            ? 'Visible in Explore search. Open 1-click entry without approval.'
                            : 'Видна в «Обзоре». Мгновенный вход в 1 клик без одобрения.'}
                    </div>
                  </div>

                  <div className="editor-field">
                    <div className="nav-section-title" style={{ paddingLeft: 2, marginBottom: 8 }}>
                      {t('historyVisLabel')}
                    </div>
                    <div style={{ display: 'grid', gridTemplateColumns: '1fr 1fr', gap: 8 }}>
                      <button
                        type="button"
                        disabled={!guild.isOwner}
                        className={`profile-btn ${historyVisibility === 'Strict' ? 'active' : ''}`}
                        style={{ justifyContent: 'center', fontSize: 12, padding: '7px 10px' }}
                        onClick={() => setHistoryVisibility('Strict')}
                      >
                        {t('historyStrict')}
                      </button>
                      <button
                        type="button"
                        disabled={!guild.isOwner}
                        className={`profile-btn ${historyVisibility === 'Shared' ? 'active' : ''}`}
                        style={{ justifyContent: 'center', fontSize: 12, padding: '7px 10px' }}
                        onClick={() => setHistoryVisibility('Shared')}
                      >
                        {t('historyShared')}
                      </button>
                    </div>
                  </div>

                  {guild.isOwner && (
                    <div style={{ display: 'flex', justifyContent: 'flex-start', marginTop: 4 }}>
                      <button
                        type="button"
                        className="btn-primary"
                        disabled={savingOverview || !name.trim()}
                        onClick={() => void handleSaveOverviewClick()}
                      >
                        <Check size={14} />
                        <span>
                          {savingOverview
                            ? locale === 'en'
                              ? 'Signing config…'
                              : 'Подпись конфига…'
                            : t('save')}
                        </span>
                      </button>
                    </div>
                  )}
                </div>

                {/* Right column: Interactive 3D Guild Rune */}
                <div className="profile-preview-col">
                  <div className="rune-profile-card">
                    <div className="profile-card-banner with-3d-rune" style={{ height: 220 }}>
                      <div className="profile-banner-crystal">
                        <RuneCrystal3D
                          seed={`guild:${guild.runeSeed}`}
                          cameraDistance={10.4}
                          minDistance={8.6}
                          interactive
                          ariaLabel={guild.name}
                        />
                      </div>
                    </div>
                    <div className="profile-card-body">
                      <div className="profile-card-identity">
                        <h3 className="profile-card-name">{name || guild.name}</h3>
                        <div className="profile-card-meta">
                          <span>{guildGem.cut}</span>
                          <span className="profile-card-dot">·</span>
                          <span>{guildGem.palette.kind}</span>
                          <span className="profile-card-dot">·</span>
                          <span>{guild.members.length} {t('membersShort')}</span>
                        </div>
                      </div>
                      {description && <p className="profile-card-bio">{description}</p>}
                      <div
                        style={{
                          fontSize: 11,
                          fontFamily: 'var(--font-mono)',
                          color: 'var(--text-faint)',
                          wordBreak: 'break-all',
                        }}
                      >
                        {guild.id}
                      </div>
                    </div>
                  </div>
                </div>
              </div>
            </div>
          )}

          {/* ==================== ROLES & PERMISSIONS (INCLUDING @everyone) ==================== */}
          {section === 'roles' && (
            <div className="profile-section-view" key="roles">
              <h1 className="profile-page-heading">
                {locale === 'en' ? 'Roles & Granular Permissions' : 'Роли и права доступа'}
              </h1>
              <p className="profile-page-lead">
                {locale === 'en'
                  ? 'Configure default permissions for members without extra roles (@everyone) or create custom roles enforced cryptographically by GuildConfig.'
                  : 'Настраивайте базовые права для участников без ролей (@everyone) и создавайте собственные роли — права проверяются криптографически на каждом узле.'}
              </p>

              <div className="guild-roles-grid">
                <div className="guild-roles-list-col">
                  <div className="nav-section-title" style={{ paddingLeft: 2, marginBottom: 8 }}>
                    {locale === 'en' ? 'Guild Roles' : 'Роли гильдии'}
                  </div>

                  <div style={{ display: 'flex', flexDirection: 'column', gap: 5 }}>
                    {draftRoles.map((role) => {
                      const isDefault = role.id === defaultRoleId;
                      const active = selectedRole?.id === role.id;
                      return (
                        <button
                          key={role.id}
                          type="button"
                          className={`selectable-row ${active ? 'active' : ''}`}
                          style={{
                            padding: '8px 11px',
                            borderColor: active ? 'var(--gold-border)' : 'var(--border)',
                            background: active ? 'var(--gold-soft)' : 'var(--bg-canvas)',
                            justifyContent: 'space-between',
                          }}
                          onClick={() => setSelectedRoleId(role.id)}
                        >
                          <div style={{ display: 'flex', alignItems: 'center', gap: 8, minWidth: 0 }}>
                            <Shield
                              size={13}
                              color={active ? 'var(--gold-hover)' : 'var(--text-muted)'}
                            />
                            <span
                              style={{
                                fontSize: 13,
                                color: 'var(--text-strong)',
                                fontWeight: active ? 500 : 400,
                                overflow: 'hidden',
                                textOverflow: 'ellipsis',
                                whiteSpace: 'nowrap',
                              }}
                            >
                              {isDefault
                                ? `${role.name} (${locale === 'en' ? 'default / no role' : 'без роли'})`
                                : role.name}
                            </span>
                          </div>
                          {!isDefault && guild.isOwner && (
                            <span
                              role="button"
                              tabIndex={0}
                              onClick={(e) => {
                                e.stopPropagation();
                                handleDeleteRole(role.id);
                              }}
                              title={locale === 'en' ? 'Delete role' : 'Удалить роль'}
                              style={{ color: 'var(--text-faint)', display: 'inline-flex' }}
                            >
                              <Trash2 size={12.5} />
                            </span>
                          )}
                        </button>
                      );
                    })}
                  </div>

                  {guild.isOwner && (
                    <div style={{ display: 'flex', gap: 6, marginTop: 12 }}>
                      <input
                        className="field-input"
                        style={{ height: 33, fontSize: 12.5 }}
                        value={newRoleName}
                        onChange={(e) => setNewRoleName(e.target.value)}
                        placeholder={locale === 'en' ? 'New custom role…' : 'Новая роль…'}
                        onKeyDown={(e) => {
                          if (e.key === 'Enter') {
                            e.preventDefault();
                            handleAddRole();
                          }
                        }}
                      />
                      <button
                        type="button"
                        className="btn-ghost"
                        style={{ height: 33, padding: '0 10px', fontSize: 12 }}
                        disabled={!newRoleName.trim()}
                        onClick={handleAddRole}
                      >
                        <Plus size={13} />
                      </button>
                    </div>
                  )}
                </div>

                {selectedRole && (
                  <div className="guild-roles-editor-col">
                    <div className="editor-field" style={{ marginBottom: 14 }}>
                      <label className="nav-section-title" style={{ paddingLeft: 2 }}>
                        {selectedRole.id === defaultRoleId
                          ? locale === 'en'
                            ? 'Default Role Name (applies to everyone without extra roles)'
                            : 'Базовая роль (действует для всех участников без ролей)'
                          : locale === 'en'
                            ? 'Role Name'
                            : 'Название роли'}
                      </label>
                      <input
                        className="field-input"
                        value={selectedRole.name}
                        disabled={!guild.isOwner}
                        onChange={(e) => handleRenameRole(selectedRole.id, e.target.value)}
                      />
                    </div>

                    <div className="nav-section-title" style={{ paddingLeft: 2, marginBottom: 8 }}>
                      {locale === 'en' ? 'Permission Flags' : 'Права доступа'}
                    </div>

                    <div style={{ display: 'flex', flexDirection: 'column', gap: 6 }}>
                      {permList.map((perm) => {
                        const checked = Boolean((selectedRole.permissions ?? 0) & perm.bit);
                        return (
                          <label
                            key={perm.bit}
                            className="security-block"
                            style={{
                              display: 'flex',
                              alignItems: 'center',
                              justifyContent: 'space-between',
                              gap: 12,
                              padding: '10px 12px',
                              cursor: guild.isOwner ? 'pointer' : 'default',
                            }}
                          >
                            <div>
                              <div style={{ fontSize: 13, fontWeight: 500, color: 'var(--text-strong)' }}>
                                {perm.label}
                              </div>
                              <div style={{ fontSize: 11.5, color: 'var(--text-muted)', marginTop: 2 }}>
                                {perm.desc}
                              </div>
                            </div>
                            <input
                              type="checkbox"
                              checked={checked}
                              disabled={!guild.isOwner}
                              onChange={() => handleToggleRolePerm(selectedRole.id, perm.bit)}
                            />
                          </label>
                        );
                      })}
                    </div>

                    {guild.isOwner && (
                      <div style={{ display: 'flex', justifyContent: 'flex-end', marginTop: 16 }}>
                        <button
                          type="button"
                          className="btn-primary"
                          disabled={savingRoles}
                          onClick={() => void handleSaveRolesClick()}
                        >
                          <SlidersHorizontal size={13.5} />
                          <span>
                            {savingRoles
                              ? locale === 'en'
                                ? 'Signing roles…'
                                : 'Сохранение ролей…'
                              : locale === 'en'
                                ? 'Save Role Permissions'
                                : 'Сохранить роли и права'}
                          </span>
                        </button>
                      </div>
                    )}
                  </div>
                )}
              </div>
            </div>
          )}

          {/* ==================== MEMBERS, INVITES & KNOCKS ==================== */}
          {section === 'members' && (
            <div className="profile-section-view" key="members">
              <h1 className="profile-page-heading">
                {locale === 'en' ? 'Members, Roles & Invites' : 'Участники, роли и приглашения'}
              </h1>
              <p className="profile-page-lead">
                {locale === 'en'
                  ? 'Share the Guild Rune or assign fine-grained roles per member.'
                  : 'Делитесь руной гильдии, приглашайте друзей и назначайте роли участникам.'}
              </p>

              <div className="security-block" style={{ marginBottom: 18 }}>
                <div style={{ display: 'flex', gap: 18, alignItems: 'center', flexWrap: 'wrap' }}>
                  <RunicQrSvg value={inviteLink} size={126} variant="compact" />
                  <div style={{ flex: 1, minWidth: 220 }}>
                    <div className="nav-section-title" style={{ paddingLeft: 0, marginBottom: 6 }}>
                      {locale === 'en' ? 'Guild Invite Rune' : 'Руна приглашения в гильдию'}
                    </div>
                    <div className="mono-copy-strip" style={{ width: '100%' }}>
                      <span className="mono-copy-text">{inviteLink}</span>
                      <button
                        type="button"
                        className="btn-primary"
                        style={{ height: 30, padding: '0 12px', fontSize: 12 }}
                        onClick={() => {
                          navigator.clipboard?.writeText(inviteLink).catch(() => {});
                          setCopied(true);
                          onNotify(t('toastGuildInviteCopied'));
                          window.setTimeout(() => setCopied(false), 1600);
                        }}
                      >
                        {copied ? <Check size={13} /> : <Copy size={13} />}
                        <span>{copied ? t('copied') : t('copy')}</span>
                      </button>
                    </div>
                  </div>
                </div>
              </div>

              {invitableContacts.length > 0 && (
                <div style={{ marginBottom: 20 }}>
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
                              avatarUrl={contact.avatarUrl}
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
                            {sent ? <Check size={12.5} /> : <UserPlus size={12.5} />}
                            <span>{sent ? t('sentBtn') : t('inviteBtn')}</span>
                          </button>
                        </div>
                      );
                    })}
                  </div>
                </div>
              )}

              {knocks.length > 0 && (
                <div style={{ marginBottom: 20 }}>
                  <div className="nav-section-title" style={{ paddingLeft: 2, marginBottom: 8 }}>
                    {t('tabKnocks')} ({knocks.length})
                  </div>
                  <div style={{ display: 'flex', flexDirection: 'column', gap: 8 }}>
                    {knocks.map((k) => (
                      <div key={k.id} className="security-block">
                        <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between' }}>
                          <div>
                            <div style={{ fontSize: 13.5, fontWeight: 500, color: 'var(--text-strong)' }}>
                              {k.applicantName}
                            </div>
                            <div style={{ fontSize: 12, color: 'var(--text-muted)', marginTop: 2 }}>
                              {k.introText}
                            </div>
                          </div>
                          <div style={{ display: 'flex', gap: 6 }}>
                            <button
                              type="button"
                              className="btn-ghost"
                              style={{ height: 28, padding: '0 10px', fontSize: 12 }}
                              onClick={() => onRejectKnock(k.id)}
                            >
                              <UserX size={13} />
                            </button>
                            <button
                              type="button"
                              className="btn-primary"
                              style={{ height: 28, padding: '0 10px', fontSize: 12 }}
                              onClick={() => onApproveKnock(k.id)}
                            >
                              <UserCheck size={13} />
                            </button>
                          </div>
                        </div>
                      </div>
                    ))}
                  </div>
                </div>
              )}

              <div>
                <div className="nav-section-title" style={{ paddingLeft: 2, marginBottom: 8 }}>
                  {t('membersHeading')} ({guild.members.length})
                </div>
                <div style={{ fontSize: 12, color: 'var(--text-muted)', marginBottom: 12, lineHeight: 1.45 }}>
                  {locale === 'en'
                    ? 'Each member has either 1 shared role (with fixed permissions) OR custom individual permissions without a role, plus an optional personal guild status.'
                    : 'У каждого участника либо 1 общая роль (с фиксированным набором прав), либо «Без роли» с индивидуальным набором прав — а личный статус в гильдии задаётся отдельно.'}
                </div>
                <div style={{ display: 'flex', flexDirection: 'column', gap: 10 }}>
                  {guild.members.map((member) => {
                    const isSelf = member.id === 'me';
                    const isCustomMode =
                      typeof member.customPermissions === 'number' ||
                      expandedCustomMemberId === member.id;
                    const activeCustomMask =
                      customPermDrafts[member.id] ??
                      member.customPermissions ??
                      ROLE_PERM.DEFAULT_MEMBER;
                    const activeRoleId = isCustomMode
                      ? '__custom__'
                      : (member.roleId || defaultRoleId);
                    const statusVal =
                      statusDrafts[member.id] !== undefined
                        ? statusDrafts[member.id]
                        : (member.guildStatus ?? '');

                    return (
                      <div key={member.id} className="security-block" style={{ padding: '12px 14px' }}>
                        <div
                          style={{
                            display: 'flex',
                            alignItems: 'center',
                            justifyContent: 'space-between',
                            gap: 10,
                            marginBottom: guild.isOwner ? 10 : 0,
                          }}
                        >
                          <div style={{ display: 'flex', alignItems: 'center', gap: 10, minWidth: 0 }}>
                            <AvatarMark
                              name={member.displayName}
                              crystalSeed={member.id}
                              avatarUrl={member.avatarUrl}
                              size={32}
                            />
                            <div style={{ minWidth: 0 }}>
                              <div style={{ display: 'flex', alignItems: 'center', gap: 7, flexWrap: 'wrap' }}>
                                <span style={{ fontSize: 13.5, fontWeight: 500, color: 'var(--text-strong)' }}>
                                  {member.displayName} {isSelf ? `(${t('you')})` : ''}
                                </span>
                                {member.guildStatus && (
                                  <span className="member-status-pill">{member.guildStatus}</span>
                                )}
                              </div>
                              <div style={{ fontSize: 11, color: 'var(--text-faint)', fontFamily: 'var(--font-mono)' }}>
                                {isSelf ? member.title : `${member.id.slice(0, 14)}…`}
                              </div>
                            </div>
                          </div>

                          {guild.isOwner && !isSelf && (
                            <button
                              type="button"
                              className="btn-danger"
                              style={{ height: 28, padding: '0 10px', fontSize: 11.5, flexShrink: 0 }}
                              onClick={() => onBanMember(member.id, member.displayName)}
                            >
                              <UserMinus size={12} />
                              <span>{t('banMemberBtn')}</span>
                            </button>
                          )}
                        </div>

                        {/* Personal Guild Status (available for any member, separate from role/perms) */}
                        {guild.isOwner && (
                          <div className="guild-member-status-row" style={{ marginBottom: !isSelf ? 10 : 0 }}>
                            <input
                              className="field-input"
                              style={{ height: 30, fontSize: 12, flex: 1, minWidth: 0 }}
                              value={statusVal}
                              onChange={(e) =>
                                setStatusDrafts((prev) => ({ ...prev, [member.id]: e.target.value }))
                              }
                              placeholder={
                                locale === 'en'
                                  ? 'Guild status (e.g. Architect)…'
                                  : 'Личный статус (напр. Архитектор)…'
                              }
                            />
                            <button
                              type="button"
                              className="btn-ghost"
                              style={{ height: 30, padding: '0 11px', fontSize: 11.5, whiteSpace: 'nowrap', flexShrink: 0 }}
                              onClick={() => void onSaveMemberStatus(member.id, statusVal)}
                            >
                              <Check size={12} />
                              <span>{locale === 'en' ? 'Save' : 'Сохранить'}</span>
                            </button>
                          </div>
                        )}

                        {/* Single Role OR Custom Individual Permissions */}
                        {guild.isOwner && !isSelf && (
                          <div style={{ display: 'flex', flexDirection: 'column', gap: 8 }}>
                            <div style={{ display: 'flex', flexWrap: 'wrap', gap: 6 }}>
                              {guild.roles.map((role) => {
                                const selected = activeRoleId === role.id;
                                const isDef = role.id === defaultRoleId;
                                return (
                                  <button
                                    key={role.id}
                                    type="button"
                                    className={`profile-btn ${selected ? 'active' : ''}`}
                                    style={{
                                      flex: '0 0 auto',
                                      padding: '4px 10px',
                                      fontSize: 11.5,
                                      gap: 5,
                                    }}
                                    onClick={() => {
                                      setExpandedCustomMemberId((cur) =>
                                        cur === member.id ? null : cur,
                                      );
                                      void onAssignMemberAccess({
                                        memberId: member.id,
                                        mode: 'role',
                                        roleId: role.id,
                                      });
                                    }}
                                  >
                                    {selected && <Check size={11} color="var(--gold-hover)" />}
                                    <span>
                                      {isDef
                                        ? `${role.name} (${locale === 'en' ? 'base' : 'базовая'})`
                                        : role.name}
                                    </span>
                                  </button>
                                );
                              })}

                              <button
                                type="button"
                                className={`profile-btn ${isCustomMode ? 'active' : ''}`}
                                style={{
                                  flex: '0 0 auto',
                                  padding: '4px 10px',
                                  fontSize: 11.5,
                                  gap: 5,
                                }}
                                onClick={() => {
                                  setExpandedCustomMemberId(member.id);
                                  if (customPermDrafts[member.id] === undefined) {
                                    setCustomPermDrafts((prev) => ({
                                      ...prev,
                                      [member.id]: member.customPermissions ?? ROLE_PERM.DEFAULT_MEMBER,
                                    }));
                                  }
                                }}
                              >
                                <SlidersHorizontal size={11} color="var(--gold-hover)" />
                                <span>
                                  {locale === 'en'
                                    ? 'No role (custom permissions)'
                                    : 'Без роли (личные права)'}
                                </span>
                              </button>
                            </div>

                            {isCustomMode && (
                              <div className="custom-perms-box">
                                <div className="custom-perms-grid">
                                  {permList.map((perm) => {
                                    const checked = Boolean(activeCustomMask & perm.bit);
                                    return (
                                      <label key={perm.bit} className="checkbox-row" style={{ fontSize: 12 }}>
                                        <input
                                          type="checkbox"
                                          checked={checked}
                                          onChange={() =>
                                            setCustomPermDrafts((prev) => ({
                                              ...prev,
                                              [member.id]:
                                                (prev[member.id] ??
                                                  member.customPermissions ??
                                                  ROLE_PERM.DEFAULT_MEMBER) ^ perm.bit,
                                            }))
                                          }
                                        />
                                        <span>{perm.label}</span>
                                      </label>
                                    );
                                  })}
                                </div>
                                <div style={{ display: 'flex', justifyContent: 'flex-end', marginTop: 8 }}>
                                  <button
                                    type="button"
                                    className="btn-primary"
                                    style={{ height: 28, padding: '0 12px', fontSize: 11.5 }}
                                    onClick={() =>
                                      void onAssignMemberAccess({
                                        memberId: member.id,
                                        mode: 'custom',
                                        customPermissions: activeCustomMask,
                                      })
                                    }
                                  >
                                    <Check size={12} />
                                    <span>
                                      {locale === 'en'
                                        ? 'Apply custom permissions'
                                        : 'Применить личные права'}
                                    </span>
                                  </button>
                                </div>
                              </div>
                            )}
                          </div>
                        )}
                      </div>
                    );
                  })}
                </div>
              </div>
            </div>
          )}

          {/* ==================== NODES & FAILOVER ==================== */}
          {section === 'nodes' && (
            <div className="profile-section-view" key="nodes">
              <h1 className="profile-page-heading">{t('tabNodesMigration')}</h1>
              <p className="profile-page-lead">
                {locale === 'en'
                  ? 'Switch primary storage node seamlessly without losing history or resetting invites.'
                  : 'Переключайте основную ноду хранения бесшовно — участники автоматически последуют за подписанным конфигом.'}
              </p>

              <div className="security-block" style={{ marginBottom: 16 }}>
                <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between' }}>
                  <div>
                    <div style={{ fontSize: 13.5, fontWeight: 500, color: 'var(--text-strong)' }}>
                      {locale === 'en' ? 'Primary node' : 'Основная нода'}: {guild.primaryNode}
                    </div>
                    <div style={{ fontSize: 12, color: 'var(--text-muted)', marginTop: 2 }}>
                      {t('autoFailoverCheck')}
                    </div>
                  </div>
                  <button
                    type="button"
                    className={`toggle-pill ${guild.autoFailover ? 'on' : ''}`}
                    disabled={!guild.isOwner}
                    onClick={onToggleAutoFailover}
                  >
                    <span className="toggle-knob" />
                  </button>
                </div>
              </div>

              {guild.isOwner && nodes.length > 0 && (
                <div>
                  <div className="nav-section-title" style={{ paddingLeft: 2, marginBottom: 8 }}>
                    {locale === 'en' ? 'Migrate to another connected node' : 'Мигрировать на другую ноду'}
                  </div>
                  <div style={{ display: 'flex', flexDirection: 'column', gap: 8 }}>
                    {nodes.map((node) => {
                      const isCurrent =
                        guild.primaryNode === node.name ||
                        guild.primaryNode === node.address ||
                        node.address.includes(guild.primaryNode);
                      return (
                        <div
                          key={node.id}
                          className="selectable-row"
                          style={{ justifyContent: 'space-between', padding: '10px 12px' }}
                        >
                          <div style={{ display: 'flex', alignItems: 'center', gap: 10 }}>
                            <Server
                              size={14}
                              color={isCurrent ? 'var(--gold-hover)' : 'var(--text-muted)'}
                            />
                            <div>
                              <div style={{ fontSize: 13, fontWeight: 500, color: 'var(--text-strong)' }}>
                                {node.name}
                              </div>
                              <div style={{ fontSize: 11.5, fontFamily: 'var(--font-mono)', color: 'var(--text-muted)' }}>
                                {node.address}
                              </div>
                            </div>
                          </div>
                          <button
                            type="button"
                            className={isCurrent ? 'btn-ghost' : 'btn-primary'}
                            style={{ height: 30, padding: '0 12px', fontSize: 12 }}
                            disabled={isCurrent}
                            onClick={() => onMigrateGuildNode(node.address)}
                          >
                            <ArrowRightLeft size={12.5} />
                            <span>
                              {isCurrent
                                ? locale === 'en'
                                  ? 'Active'
                                  : 'Активна'
                                : locale === 'en'
                                  ? 'Migrate'
                                  : 'Перенести'}
                            </span>
                          </button>
                        </div>
                      );
                    })}
                  </div>
                </div>
              )}
            </div>
          )}
        </div>
      </div>

      {cropAvatarFile && (
        <AvatarCropModal
          file={cropAvatarFile}
          title={locale === 'en' ? 'Crop Guild Avatar' : 'Обрезка аватара гильдии'}
          onCancel={() => setCropAvatarFile(null)}
          onConfirm={(dataUrl) => {
            setCropAvatarFile(null);
            setAvatarUrl(dataUrl);
            onNotify(
              locale === 'en'
                ? 'Guild avatar adjusted — click Save to apply'
                : 'Аватар обрезан — нажмите «Сохранить»',
            );
          }}
        />
      )}
    </div>
  );
};
