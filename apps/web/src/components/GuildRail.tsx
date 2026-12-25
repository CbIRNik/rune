import React from 'react';
import { Lock, Plus, Server } from 'lucide-react';
import { useI18n } from '../i18n';
import { Guild } from '../types/rune';
import { GuildMark, RuneBrandMark } from './RuneEmblem';

interface GuildRailProps {
  mode: 'guild' | 'dm' | 'group';
  guilds: Guild[];
  activeGuildId: string | null;
  dmUnreadTotal: number;
  externalNodesCount: number;
  onSelectDmMode: () => void;
  onSelectGuild: (guildId: string) => void;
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
  onSelectDmMode,
  onSelectGuild,
  onOpenAddServer,
  onOpenNodes,
  onLockApp,
}) => {
  const { locale, t } = useI18n();

  return (
    <nav className="guild-rail" aria-label={t('serversAria')}>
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

      <div className="rail-sep" />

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
                title={guild.name}
              >
                <GuildMark seed={guild.runeSeed} size={23} active={isActive} />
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

      <div className="rail-bottom" style={{ display: 'flex', flexDirection: 'column', gap: 6, alignItems: 'center' }}>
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
        <button
          type="button"
          className="icon-btn"
          onClick={onLockApp}
          title={t('lockAppTitle')}
        >
          <Lock size={15} />
        </button>
      </div>
    </nav>
  );
};
