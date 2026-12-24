import React from 'react';
import { Guild, GuildMember } from '../types/rune';
import { AvatarMark } from './RuneEmblem';

interface InspectorDrawerProps {
  guild: Guild;
  open: boolean;
  selfRuneId?: string;
  onSelectMember: (member: GuildMember) => void;
}

/**
 * Smoothly collapsible Members Drawer (Guild mode ONLY).
 * Clicking any member inspects their carved-rune Profile Card.
 */
export const InspectorDrawer: React.FC<InspectorDrawerProps> = ({
  guild,
  open,
  selfRuneId,
  onSelectMember,
}) => {
  return (
    <aside className={`members-drawer-shell ${open ? '' : 'collapsed'}`} aria-hidden={!open}>
      <div className="members-drawer-inner">
        <div className="members-head">
          <span>Участники</span>
          <span style={{ fontFamily: 'var(--font-mono)', color: 'var(--text-faint)' }}>
            {guild.members.length}
          </span>
        </div>

        <div className="members-scroll">
          {guild.roles.map((role) => {
            const membersInRole = guild.members.filter((m) => m.roleId === role.id);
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
                      title={`Карточка профиля: ${member.displayName}`}
                    >
                      {isSelf ? (
                        <span style={{ width: 7, flexShrink: 0 }} />
                      ) : (
                        <span className={`inline-status-dot ${member.status}`} />
                      )}
                      <AvatarMark
                        name={member.displayName}
                        runeId={isSelf ? selfRuneId : (member.runeSlots[0] ?? undefined)}
                        size={26}
                      />
                      <span className="member-name">{member.displayName}</span>
                      {isSelf && <span className="member-you-tag">ВЫ</span>}
                    </button>
                  );
                })}
              </div>
            );
          })}
        </div>
      </div>
    </aside>
  );
};
