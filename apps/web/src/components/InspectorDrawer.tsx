import React, { useState } from 'react';
import { Crown, LogOut, Shield, UserMinus, UserPlus, X } from 'lucide-react';
import { useI18n } from '../i18n';
import {
  Contact,
  GROUP_PERM,
  GroupChat,
  Guild,
  GuildMember,
} from '../types/rune';
import { AvatarMark } from './RuneEmblem';

interface InspectorDrawerProps {
  mode: 'guild' | 'group';
  guild: Guild | null;
  groupChat: GroupChat | null;
  contacts: Contact[];
  open: boolean;
  selfRuneId?: string;
  onClose?: () => void;
  onSelectMember: (member: GuildMember) => void;
  onToggleGroupPerm: (groupId: string, memberId: string, permBit: number) => void;
  onInviteToGroup: (groupId: string, contact: Contact) => void;
  onKickFromGroup: (groupId: string, memberId: string) => void;
  onLeaveGroup: (groupId: string) => void;
}

export const InspectorDrawer: React.FC<InspectorDrawerProps> = ({
  mode,
  guild,
  groupChat,
  contacts,
  open,
  selfRuneId,
  onClose,
  onSelectMember,
  onToggleGroupPerm,
  onInviteToGroup,
  onKickFromGroup,
  onLeaveGroup,
}) => {
  const { t } = useI18n();
  const [expandedMemberId, setExpandedMemberId] = useState<string | null>(null);
  const [showInvitePicker, setShowInvitePicker] = useState(false);

  const groupPermItems = [
    { bit: GROUP_PERM.INVITE, label: t('permInvite') },
    { bit: GROUP_PERM.KICK, label: t('permKick') },
    { bit: GROUP_PERM.EDIT_META, label: t('permEditMeta') },
    { bit: GROUP_PERM.DELETE_ANY, label: t('permDeleteAny') },
    { bit: GROUP_PERM.DOWNGRADE_PRIVACY, label: t('permDowngrade') },
  ];

  if (mode === 'group' && groupChat) {
    const isOwner = groupChat.ownerId === 'me';
    const meMember = groupChat.members.find((m) => m.id === 'me');
    const canInvite = isOwner || Boolean((meMember?.permissions ?? 0) & GROUP_PERM.INVITE);
    const canKick = isOwner || Boolean((meMember?.permissions ?? 0) & GROUP_PERM.KICK);
    const memberIds = new Set(groupChat.members.map((m) => m.id));
    const invitable = contacts.filter((c) => !c.blocked && !memberIds.has(c.id));

    return (
      <>
        {open && onClose && (
          <div
            className="members-drawer-backdrop"
            onClick={onClose}
            aria-hidden="true"
          />
        )}
        <aside className={`members-drawer-shell ${open ? '' : 'collapsed'}`} aria-hidden={!open}>
        <div className="members-drawer-inner">
          <div className="members-head" style={{ justifyContent: 'space-between' }}>
            <div style={{ display: 'flex', alignItems: 'center', gap: 8 }}>
              <span>{t('membersHeading')}</span>
              <span style={{ fontFamily: 'var(--font-mono)', color: 'var(--text-faint)' }}>
                {groupChat.members.length}
              </span>
            </div>
            <div style={{ display: 'flex', alignItems: 'center', gap: 4 }}>
              {canInvite && invitable.length > 0 && (
                <button
                  type="button"
                  className="icon-btn"
                  style={{ width: 28, height: 28 }}
                  onClick={() => setShowInvitePicker((v) => !v)}
                  title={t('addGroupMemberTitle')}
                >
                  <UserPlus size={13.5} />
                </button>
              )}
              {onClose && (
                <button
                  type="button"
                  className="icon-btn mobile-only-close-btn"
                  onClick={onClose}
                  aria-label={t('close')}
                >
                  <X size={16} />
                </button>
              )}
            </div>
          </div>

          <div className="members-scroll">
            {showInvitePicker && invitable.length > 0 && (
              <div className="group-invite-box">
                <div className="nav-section-title" style={{ paddingLeft: 2, marginBottom: 6 }}>
                  {t('addOneClick')}
                </div>
                {invitable.map((c) => (
                  <button
                    type="button"
                    key={c.id}
                    className="member-row"
                    onClick={() => {
                      onInviteToGroup(groupChat.id, c);
                      setShowInvitePicker(false);
                    }}
                  >
                    <AvatarMark
                      name={c.displayName}
                      crystalSeed={c.runeId || c.id}
                      avatarUrl={c.avatarUrl}
                      size={22}
                    />
                    <span className="member-name">{c.petname || c.displayName}</span>
                    <UserPlus size={12} color="var(--gold-hover)" />
                  </button>
                ))}
              </div>
            )}

            {groupChat.members.map((member) => {
              const isSelf = member.id === 'me';
              const isExpanded = expandedMemberId === member.id && !member.isOwner && isOwner;

              return (
                <div key={member.id} style={{ marginBottom: 4 }}>
                  <button
                    type="button"
                    className={`member-row ${member.status === 'offline' ? 'offline' : ''}`}
                    onClick={() => {
                      if (isOwner && !member.isOwner) {
                        setExpandedMemberId((curr) => (curr === member.id ? null : member.id));
                      }
                    }}
                    title={isOwner && !member.isOwner ? t('memberPermsTitle') : member.displayName}
                  >
                    {isSelf ? (
                      <span style={{ width: 7, flexShrink: 0 }} />
                    ) : (
                      <span className={`inline-status-dot ${member.status}`} />
                    )}
                    <AvatarMark
                      name={member.displayName}
                      crystalSeed={isSelf ? selfRuneId : member.id}
                      avatarUrl={member.avatarUrl}
                      size={26}
                    />
                    <span className="member-name">{member.displayName}</span>
                    {member.isOwner ? (
                      <Crown size={12} color="var(--gold-hover)" />
                    ) : isOwner ? (
                      <Shield size={11.5} color="var(--text-faint)" />
                    ) : null}
                  </button>

                  {isExpanded && (
                    <div className="group-perms-box">
                      <div className="nav-section-title" style={{ paddingLeft: 0, marginBottom: 6 }}>
                        {t('memberPermsHeading')}
                      </div>
                      <div style={{ display: 'flex', flexDirection: 'column', gap: 4 }}>
                        {groupPermItems.map((item) => {
                          const has = Boolean(member.permissions & item.bit);
                          return (
                            <label key={item.bit} className="checkbox-row" style={{ fontSize: 11.5 }}>
                              <input
                                type="checkbox"
                                checked={has}
                                onChange={() =>
                                  onToggleGroupPerm(groupChat.id, member.id, item.bit)
                                }
                              />
                              <span>{item.label}</span>
                            </label>
                          );
                        })}
                      </div>
                      {canKick && (
                        <button
                          type="button"
                          className="btn-danger"
                          style={{ width: '100%', height: 28, fontSize: 11.5, marginTop: 8 }}
                          onClick={() => {
                            onKickFromGroup(groupChat.id, member.id);
                            setExpandedMemberId(null);
                          }}
                        >
                          <UserMinus size={12} />
                          <span>{t('kickFromGroup')}</span>
                        </button>
                      )}
                    </div>
                  )}
                </div>
              );
            })}
          </div>

          <div style={{ padding: '12px', borderTop: '1px solid var(--border)' }}>
            <button
              type="button"
              className="btn-ghost"
              style={{ width: '100%', height: 32, fontSize: 12 }}
              onClick={() => onLeaveGroup(groupChat.id)}
            >
              <LogOut size={12.5} />
              <span>{t('leaveGroup')}</span>
            </button>
          </div>
        </div>
      </aside>
      </>
    );
  }

  if (!guild) return null;

  return (
    <>
      {open && onClose && (
        <div
          className="members-drawer-backdrop"
          onClick={onClose}
          aria-hidden="true"
        />
      )}
      <aside className={`members-drawer-shell ${open ? '' : 'collapsed'}`} aria-hidden={!open}>
      <div className="members-drawer-inner">
        <div className="members-head" style={{ justifyContent: 'space-between' }}>
          <div style={{ display: 'flex', alignItems: 'center', gap: 8 }}>
            <span>{t('membersHeading')}</span>
            <span style={{ fontFamily: 'var(--font-mono)', color: 'var(--text-faint)' }}>
              {guild.members.length}
            </span>
          </div>
          {onClose && (
            <button
              type="button"
              className="icon-btn mobile-only-close-btn"
              onClick={onClose}
              aria-label={t('close')}
            >
              <X size={16} />
            </button>
          )}
        </div>

        <div className="members-scroll">
          {guild.roles.map((role) => {
            const membersInRole = guild.members.filter(
              (m) => typeof m.customPermissions !== 'number' && m.roleId === role.id,
            );
            if (membersInRole.length === 0) return null;

            return (
              <div className="member-group" key={role.id}>
                <div className="nav-section-title">{role.name}</div>

                {membersInRole.map((member) => {
                  const isSelf = member.id === 'me';
                  return (
                    <button
                      type="button"
                      className={`member-row ${member.status === 'offline' ? 'offline' : ''}`}
                      key={member.id}
                      onClick={() => onSelectMember(member)}
                      title={`${t('profileCardTitlePrefix')} ${member.displayName}`}
                    >
                      {isSelf ? (
                        <span style={{ width: 7, flexShrink: 0 }} />
                      ) : (
                        <span className={`inline-status-dot ${member.status}`} />
                      )}
                      <AvatarMark
                        name={member.displayName}
                        crystalSeed={isSelf ? selfRuneId : member.id}
                        avatarUrl={member.avatarUrl}
                        size={26}
                      />
                      <div style={{ minWidth: 0, flex: 1, textAlign: 'left' }}>
                        <div className="member-name">{member.displayName}</div>
                        {member.guildStatus && (
                          <div className="member-guild-status-sub">{member.guildStatus}</div>
                        )}
                      </div>
                      {isSelf && <span className="member-you-tag">{t('you')}</span>}
                    </button>
                  );
                })}
              </div>
            );
          })}

          {(() => {
            const customMembers = guild.members.filter(
              (m) => typeof m.customPermissions === 'number' || !guild.roles.some((r) => r.id === m.roleId),
            );
            if (customMembers.length === 0) return null;
            return (
              <div className="member-group" key="__custom_members__">
                <div className="nav-section-title">Индивидуальные права</div>
                {customMembers.map((member) => {
                  const isSelf = member.id === 'me';
                  return (
                    <button
                      type="button"
                      className={`member-row ${member.status === 'offline' ? 'offline' : ''}`}
                      key={member.id}
                      onClick={() => onSelectMember(member)}
                      title={`${t('profileCardTitlePrefix')} ${member.displayName}`}
                    >
                      {isSelf ? (
                        <span style={{ width: 7, flexShrink: 0 }} />
                      ) : (
                        <span className={`inline-status-dot ${member.status}`} />
                      )}
                      <AvatarMark
                        name={member.displayName}
                        crystalSeed={isSelf ? selfRuneId : member.id}
                        avatarUrl={member.avatarUrl}
                        size={26}
                      />
                      <div style={{ minWidth: 0, flex: 1, textAlign: 'left' }}>
                        <div className="member-name">{member.displayName}</div>
                        {member.guildStatus && (
                          <div className="member-guild-status-sub">{member.guildStatus}</div>
                        )}
                      </div>
                      {isSelf && <span className="member-you-tag">{t('you')}</span>}
                    </button>
                  );
                })}
              </div>
            );
          })()}
        </div>
      </div>
    </aside>
    </>
  );
};
