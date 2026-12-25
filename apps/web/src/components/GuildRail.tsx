import React from 'react';
import { Lock, Plus } from 'lucide-react';
import { Guild } from '../types/rune';
import { GuildMark, RuneBrandMark } from './RuneEmblem';

interface GuildRailProps {
  mode: 'guild' | 'dm' | 'group';
  guilds: Guild[];
  activeGuildId: string;
  dmUnreadTotal: number;
  onSelectDmMode: () => void;
  onSelectGuild: (guildId: string) => void;
  onOpenAddServer: () => void;
  onLockApp: () => void;
}

/**
 * Left Server Rail — circular servers & home rune, single Lock action at bottom
 * (Settings lives once in the user bar footer so there is zero duplication).
 */
export const GuildRail: React.FC<GuildRailProps> = ({
  mode,
  guilds,
  activeGuildId,
  dmUnreadTotal,
  onSelectDmMode,
  onSelectGuild,
  onOpenAddServer,
  onLockApp,
}) => {
  return (
    <nav className="guild-rail" aria-label="Серверы">
      <div className="rail-slot">
        {mode !== 'guild' && <span className="rail-bar" />}
        {mode === 'guild' && dmUnreadTotal > 0 && <span className="rail-dot" />}
        <button
          type="button"
          className={`rail-circle-btn ${mode !== 'guild' ? 'active' : ''}`}
          onClick={onSelectDmMode}
          title="Личные сообщения и группы"
        >
          <RuneBrandMark size={22} />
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
                <GuildMark seed={guild.runeSeed} size={19} active={isActive} />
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
            title="Создать или войти на сервер"
          >
            <Plus size={17} />
          </button>
        </div>
      </div>

      <div className="rail-bottom">
        <button
          type="button"
          className="icon-btn"
          onClick={onLockApp}
          title="Заблокировать экран"
        >
          <Lock size={15} />
        </button>
      </div>
    </nav>
  );
};
