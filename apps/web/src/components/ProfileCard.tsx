import React, { useMemo, useState } from 'react';
import { useI18n } from '../i18n';
import { generateGem } from '../runeGen';
import { PairedDevice, PresenceStatus } from '../types/rune';
import { CarvedRuneSlot } from './CarvedRunes';
import { RuneCrystal3D } from './RuneCrystal3D';
import { AvatarMark } from './RuneEmblem';

const MAX_DEVICE_SLOTS = 5;

interface ProfileCardProps {
  displayName: string;
  title: string;
  bio: string;
  avatarUrl?: string;
  status: PresenceStatus;
  devices: PairedDevice[];
  /** Deterministic account seed / RuneId for the interactive 3D personal crystal. */
  crystalSeed?: string;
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
  avatarUrl,
  status,
  devices,
  crystalSeed,
  selectedSlotIndex = null,
  forgedSlotIndex = null,
  interactiveSlots = false,
  onSelectSlot,
  footerAction,
}) => {
  const { t, statusLabel } = useI18n();
  const [hoveredSlot, setHoveredSlot] = useState<number | null>(null);

  const slots: Array<PairedDevice | null> = Array.from(
    { length: MAX_DEVICE_SLOTS },
    (_, idx) => devices[idx] ?? null,
  );

  const inspectedIndex = hoveredSlot ?? selectedSlotIndex ?? 0;
  const inspectedDevice = slots[inspectedIndex] ?? null;
  const inspectedGem = useMemo(
    () => (inspectedDevice ? generateGem(`device:${inspectedDevice.id}`) : null),
    [inspectedDevice],
  );
  const seed = crystalSeed ?? displayName;

  return (
    <div className="rune-profile-card">
      <div className="profile-card-banner with-3d-rune">
        <div className="profile-banner-crystal">
          <RuneCrystal3D
            seed={seed}
            cameraDistance={10.4}
            minDistance={8.6}
            interactive
            ariaLabel={`${t('crystalPersonalRelicTag')} — ${displayName}`}
          />
        </div>

        <div className="profile-card-avatar-anchor">
          <div className="avatar-wrap">
            <AvatarMark
              name={displayName}
              crystalSeed={seed}
              avatarUrl={avatarUrl}
              size={64}
              ringColor="rgba(160, 132, 71, 0.45)"
            />
            <span
              className={`status-dot ${status}`}
              style={{ width: 13, height: 13, borderWidth: 2.5 }}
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
                  runeId={null}
                  deviceSeed={dev ? dev.id : null}
                  deviceLabel={dev?.label}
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
                  {inspectedDevice.label}
                  {inspectedGem ? ` · ${inspectedGem.cut} / ${inspectedGem.palette.kind}` : ''}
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
