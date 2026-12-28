import React, { useState } from 'react';
import { Lock, LogOut, Plus, Server, Settings, Users } from 'lucide-react';
import { useI18n } from '../i18n';
import { Guild } from '../types/rune';
import { ContextMenu, ContextMenuState } from './ContextMenu';
import { GuildMark, RuneBrandMark } from './RuneEmblem';

interface GuildRailProps {
  mode: 'guild' | 'dm' | 'group';
  guilds: Guild[];
  activeGuildId: string | null;
  dmUnreadTotal: number;
  externalNodesCount: number;
  advancedMode?: boolean;
  onSelectDmMode: () => void;
  onSelectGuild: (guildId: string) => void;
  onManageGuild: (guildId: string) => void;
  onLeaveGuild: (guildId: string) => void;
  onOpenAddServer: () => void;
  onOpenNodes: () => void;
  onLockApp: () => void;
}

export const GuildRail: React.FC<GuildRailProps> = ({
  mode,
  guilds,
  activeGuildId,
  dmUnreadTotal,
  externalNodesCount,
  advancedMode = false,
  onSelectDmMode,
  onSelectGuild,
  onManageGuild,
  onLeaveGuild,
  onOpenAddServer,
  onOpenNodes,
  onLockApp,
}) => {
  const { locale, t } = useI18n();
  const [ctxMenu, setCtxMenu] = useState<ContextMenuState | null>(null);

  return (
    <nav className="guild-rail" aria-label={t('serversAria')}>
      <div className="rail-top">
        <div className="rail-slot">
          {mode !== 'guild' && <span className="rail-bar" />}
          {mode === 'guild' && dmUnreadTotal > 0 && <span className="rail-dot" />}
          <button
            type="button"
            className={`rail-circle-btn ${mode !== 'guild' ? 'active' : ''}`}
            onClick={onSelectDmMode}
            title={t('dmAndGroupsTitle')}
          >
            <RuneBrandMark size={25} />
            {dmUnreadTotal > 0 && (
              <span className="rail-unread-badge">{dmUnreadTotal}</span>
            )}
          </button>
        </div>
      </div>

      <div className="rail-list">
        {guilds.map((guild) => {
          const isActive = mode === 'guild' && activeGuildId === guild.id;
          return (
            <div className="rail-slot" key={guild.id}>
              {isActive && <span className="rail-bar" />}
              {!isActive && guild.unreadTotal > 0 && <span className="rail-dot" />}
              <button
                type="button"
                className={`rail-circle-btn ${isActive ? 'active' : ''}`}
                onClick={() => onSelectGuild(guild.id)}
                onContextMenu={(e) => {
                  e.preventDefault();
                  setCtxMenu({
                    x: e.clientX,
                    y: e.clientY,
                    items: [
                      {
                        id: 'open-g',
                        label: guild.localAlias || guild.name,
                        icon: <Users size={13} />,
                        onClick: () => onSelectGuild(guild.id),
                      },
                      {
                        id: 'manage-g',
                        label: t('guildManageTitle'),
                        icon: <Settings size={13} color="var(--gold-hover)" />,
                        onClick: () => onManageGuild(guild.id),
                      },
                      {
                        id: 'leave-g',
                        label: locale === 'en' ? 'Leave guild' : 'Покинуть гильдию',
                        icon: <LogOut size={13} />,
                        danger: true,
                        dividerBefore: true,
                        onClick: () => onLeaveGuild(guild.id),
                      },
                    ],
                  });
                }}
                title={guild.name}
              >
                <GuildMark
                  seed={guild.runeSeed}
                  avatarUrl={guild.avatarUrl}
                  size={23}
                  active={isActive}
                />
                {guild.unreadTotal > 0 && (
                  <span className="rail-unread-badge">{guild.unreadTotal}</span>
                )}
              </button>
            </div>
          );
        })}

        <div className="rail-slot" style={{ marginTop: 2 }}>
          <button
            type="button"
            className="rail-circle-btn dashed"
            onClick={onOpenAddServer}
            title={t('addServerTitle')}
          >
            <Plus size={17} />
          </button>
        </div>
      </div>

      {advancedMode && (
        <div className="rail-extra-bottom">
          <button
            type="button"
            className="icon-btn"
            style={{ position: 'relative' }}
            onClick={onOpenNodes}
            title={locale === 'en' ? 'Connected Nodes' : 'Подключённые ноды'}
          >
            <Server size={15} color={externalNodesCount > 0 ? 'var(--gold-hover)' : undefined} />
            {externalNodesCount > 0 && <span className="mini-dot-badge" />}
          </button>
        </div>
      )}

      <div className="rail-bottom">
        <button
          type="button"
          className="icon-btn"
          onClick={onLockApp}
          title={t('lockAppTitle')}
        >
          <Lock size={15} />
        </button>
      </div>
      <ContextMenu menu={ctxMenu} onClose={() => setCtxMenu(null)} />
    </nav>
  );
};
