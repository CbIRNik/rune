import React, { useState } from 'react';
import { PresenceStatus } from '../types/rune';
import { CarvedRuneSlot, getRuneById } from './CarvedRunes';
import { AvatarMark } from './RuneEmblem';

interface ProfileCardProps {
  displayName: string;
  title: string;
  bio: string;
  status: PresenceStatus;
  runeSlots: Array<string | null>;
  selectedSlotIndex?: number | null;
  forgedSlotIndex?: number | null;
  interactiveSlots?: boolean;
  onSelectSlot?: (index: number) => void;
  footerAction?: React.ReactNode;
}

const STATUS_LABEL: Record<PresenceStatus, string> = {
  online: 'В сети',
  idle: 'Нет на месте',
  dnd: 'Не беспокоить',
  offline: 'Не в сети',
};

/**
 * Game-inspired obsidian Profile Card featuring 5 recessed basalt sockets
 * where chiseled antique-gold runes sit carved into stone slots.
 */
export const ProfileCard: React.FC<ProfileCardProps> = ({
  displayName,
  title,
  bio,
  status,
  runeSlots,
  selectedSlotIndex = null,
  forgedSlotIndex = null,
  interactiveSlots = false,
  onSelectSlot,
  footerAction,
}) => {
  const [hoveredSlot, setHoveredSlot] = useState<number | null>(null);

  const inspectedIndex = hoveredSlot ?? selectedSlotIndex ?? 0;
  const inspectedRuneId = runeSlots[inspectedIndex] ?? null;
  const inspectedRune = inspectedRuneId ? getRuneById(inspectedRuneId) : null;
  const keystoneRuneId = runeSlots[0] ?? undefined;

  return (
    <div className="rune-profile-card">
      {/* Subtle carved obsidian banner with fine geometric diamond lines */}
      <div className="profile-card-banner">
        <svg
          className="profile-card-filigree"
          viewBox="0 0 380 96"
          fill="none"
          preserveAspectRatio="none"
          aria-hidden="true"
        >
          <path
            d="M0 78H126L146 58H234L254 78H380"
            stroke="rgba(160, 132, 71, 0.22)"
            strokeWidth="1"
          />
          <path
            d="M190 14L204 28L190 42L176 28L190 14Z"
            stroke="rgba(160, 132, 71, 0.18)"
            strokeWidth="1"
          />
          <path
            d="M190 20L198 28L190 36L182 28L190 20Z"
            fill="rgba(160, 132, 71, 0.12)"
          />
        </svg>

        <div className="profile-card-avatar-anchor">
          <div className="avatar-wrap">
            <AvatarMark
              name={displayName}
              runeId={keystoneRuneId}
              size={72}
              ringColor="rgba(160, 132, 71, 0.45)"
            />
            <span
              className={`status-dot ${status}`}
              style={{ width: 14, height: 14, borderWidth: 3 }}
            />
          </div>
        </div>
      </div>

      <div className="profile-card-body">
        <div className="profile-card-identity">
          <h3 className="profile-card-name">{displayName}</h3>
          <div className="profile-card-meta">
            <span className="profile-card-title">{title}</span>
            <span className="profile-card-dot">·</span>
            <span className="profile-card-status-text">{STATUS_LABEL[status]}</span>
          </div>
        </div>

        {bio && <p className="profile-card-bio">{bio}</p>}

        {/* Recessed Obsidian Rune Altar — 5 Carved Basalt Sockets */}
        <div className="rune-altar">
          <div className="rune-altar-head">
            <span>Слоты рун</span>
            <span className="rune-altar-count">
              {runeSlots.filter(Boolean).length} / {runeSlots.length}
            </span>
          </div>

          <div className="rune-altar-sockets">
            {runeSlots.map((slotRuneId, idx) => (
              <div
                key={idx}
                className="rune-socket-cell"
                onMouseEnter={() => setHoveredSlot(idx)}
                onMouseLeave={() => setHoveredSlot(null)}
              >
                <CarvedRuneSlot
                  runeId={slotRuneId}
                  size={idx === 0 ? 'lg' : 'md'}
                  selected={selectedSlotIndex === idx}
                  justForged={forgedSlotIndex === idx}
                  interactive={interactiveSlots}
                  onClick={() => onSelectSlot?.(idx)}
                />
                <span className="rune-slot-tag">
                  {idx === 0 ? 'Перворуна' : `Слот ${idx}`}
                </span>
              </div>
            ))}
          </div>

          {/* Live Carved Rune Lore Strip */}
          <div className="rune-altar-lore">
            {inspectedRune ? (
              <>
                <span className="rune-lore-name">
                  {inspectedRune.name} — {inspectedRune.title}
                </span>
                <span className="rune-lore-desc">{inspectedRune.description}</span>
              </>
            ) : (
              <>
                <span className="rune-lore-name">Пустой каменный слот</span>
                <span className="rune-lore-desc">
                  {interactiveSlots
                    ? 'Нажмите на слот, чтобы высечь в него руну'
                    : 'Руна ещё не высечена'}
                </span>
              </>
            )}
          </div>
        </div>

        {footerAction && <div className="profile-card-footer">{footerAction}</div>}
      </div>
    </div>
  );
};
