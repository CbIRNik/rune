import React, { useState } from 'react';
import { PairedDevice, PresenceStatus, STATUS_LABEL } from '../types/rune';
import { CarvedRuneSlot, getRuneById } from './CarvedRunes';
import { AvatarMark } from './RuneEmblem';

const MAX_DEVICE_SLOTS = 5;

interface ProfileCardProps {
  displayName: string;
  title: string;
  bio: string;
  status: PresenceStatus;
  /** Paired devices of this identity — each device occupies a carved stone rune socket. */
  devices: PairedDevice[];
  selectedSlotIndex?: number | null;
  forgedSlotIndex?: number | null;
  interactiveSlots?: boolean;
  onSelectSlot?: (index: number) => void;
  footerAction?: React.ReactNode;
}

/**
 * Obsidian Profile Card featuring 5 recessed basalt sockets displaying
 * the user's paired Device Runes (DeviceCertificates).
 */
export const ProfileCard: React.FC<ProfileCardProps> = ({
  displayName,
  title,
  bio,
  status,
  devices,
  selectedSlotIndex = null,
  forgedSlotIndex = null,
  interactiveSlots = false,
  onSelectSlot,
  footerAction,
}) => {
  const [hoveredSlot, setHoveredSlot] = useState<number | null>(null);

  const slots: Array<PairedDevice | null> = Array.from(
    { length: MAX_DEVICE_SLOTS },
    (_, idx) => devices[idx] ?? null,
  );

  const inspectedIndex = hoveredSlot ?? selectedSlotIndex ?? 0;
  const inspectedDevice = slots[inspectedIndex] ?? null;
  const inspectedRune = inspectedDevice ? getRuneById(inspectedDevice.runeId) : null;
  const primaryRuneId = devices[0]?.runeId;

  return (
    <div className="rune-profile-card">
      {/* Subtle carved obsidian & glacial-gold banner */}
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
              runeId={primaryRuneId}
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

        {/* Recessed Obsidian Altar — 5 Paired Device Rune Sockets */}
        <div className="rune-altar">
          <div className="rune-altar-head">
            <span>Руны устройств</span>
            <span className="rune-altar-count">
              {Math.min(devices.length, MAX_DEVICE_SLOTS)} / {MAX_DEVICE_SLOTS}
            </span>
          </div>

          <div className="rune-altar-sockets">
            {slots.map((dev, idx) => (
              <div
                key={dev ? dev.id : `empty-${idx}`}
                className="rune-socket-cell"
                onMouseEnter={() => setHoveredSlot(idx)}
                onMouseLeave={() => setHoveredSlot(null)}
              >
                <CarvedRuneSlot
                  runeId={dev ? dev.runeId : null}
                  size={idx === 0 ? 'lg' : 'md'}
                  selected={selectedSlotIndex === idx}
                  justForged={forgedSlotIndex === idx}
                  interactive={interactiveSlots}
                  onClick={() => onSelectSlot?.(idx)}
                />
                <span className="rune-slot-tag">
                  {idx === 0 ? 'Основное' : dev ? `Устр. ${idx + 1}` : 'Свободно'}
                </span>
              </div>
            ))}
          </div>

          {/* Live Paired Device Info Strip */}
          <div className="rune-altar-lore">
            {inspectedDevice && inspectedRune ? (
              <>
                <span className="rune-lore-name">
                  {inspectedDevice.label} · {inspectedRune.name}
                </span>
                <span className="rune-lore-desc">
                  {inspectedDevice.lastSeen}
                  {inspectedDevice.fingerprint ? ` · ${inspectedDevice.fingerprint}` : ''}
                </span>
              </>
            ) : (
              <>
                <span className="rune-lore-name">Свободный слот устройства</span>
                <span className="rune-lore-desc">
                  {interactiveSlots
                    ? 'Подключите новое устройство в разделе «Устройства» — его руна появится здесь'
                    : 'Устройство не привязано'}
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
