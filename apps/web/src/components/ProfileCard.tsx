import React, { useState } from 'react';
import { useI18n } from '../i18n';
import { PairedDevice, PresenceStatus } from '../types/rune';
import { CarvedRuneSlot } from './CarvedRunes';
import { AvatarMark } from './RuneEmblem';

const MAX_DEVICE_SLOTS = 5;

interface ProfileCardProps {
  displayName: string;
  title: string;
  bio: string;
  status: PresenceStatus;
  devices: PairedDevice[];
  selectedSlotIndex?: number | null;
  forgedSlotIndex?: number | null;
  interactiveSlots?: boolean;
  onSelectSlot?: (index: number) => void;
  footerAction?: React.ReactNode;
}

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
  const { t, statusLabel, runeName } = useI18n();
  const [hoveredSlot, setHoveredSlot] = useState<number | null>(null);

  const slots: Array<PairedDevice | null> = Array.from(
    { length: MAX_DEVICE_SLOTS },
    (_, idx) => devices[idx] ?? null,
  );

  const inspectedIndex = hoveredSlot ?? selectedSlotIndex ?? 0;
  const inspectedDevice = slots[inspectedIndex] ?? null;
  const primaryRuneId = devices[0]?.runeId;

  return (
    <div className="rune-profile-card">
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
            <span className="profile-card-status-text">{statusLabel[status]}</span>
          </div>
        </div>

        {bio && <p className="profile-card-bio">{bio}</p>}

        {/* Recessed Obsidian Altar — 5 Paired Device Rune Sockets */}
        <div className="rune-altar">
          <div className="rune-altar-head">
            <span>{t('deviceRunesTitle')}</span>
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
                  {idx === 0
                    ? t('slotPrimary')
                    : dev
                      ? `${t('slotDevicePrefix')} ${idx + 1}`
                      : t('slotFree')}
                </span>
              </div>
            ))}
          </div>

          <div className="rune-altar-lore">
            {inspectedDevice ? (
              <>
                <span className="rune-lore-name">
                  {inspectedDevice.label} · {runeName(inspectedDevice.runeId)}
                </span>
                <span className="rune-lore-desc">
                  {inspectedDevice.lastSeen}
                  {inspectedDevice.fingerprint ? ` · ${inspectedDevice.fingerprint}` : ''}
                </span>
              </>
            ) : (
              <>
                <span className="rune-lore-name">{t('freeDeviceSlotTitle')}</span>
                <span className="rune-lore-desc">
                  {interactiveSlots ? t('freeDeviceSlotHintOwn') : t('freeDeviceSlotHintPeer')}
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
