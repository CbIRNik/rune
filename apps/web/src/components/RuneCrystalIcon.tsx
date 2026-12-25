import React, { useMemo } from 'react';
import { GemCut, PaletteKind } from '../runeGen';
import { getCrystalSnapshotUrl } from '../runeGen/crystalSnapshots';

interface RuneCrystalIconProps {
  seed: string;
  cut?: GemCut;
  palette?: PaletteKind;
  size?: number;
  dimmed?: boolean;
  className?: string;
}

/**
 * Displays a crisp transparent-background 3D `rune-gen` crystal icon rendered via
 * the shared offscreen WebGL2 TIR raytracer (cached per seed/cut/palette).
 */
export const RuneCrystalIcon: React.FC<RuneCrystalIconProps> = ({
  seed,
  cut,
  palette,
  size = 28,
  dimmed = false,
  className,
}) => {
  const src = useMemo(
    () => getCrystalSnapshotUrl(seed, { cut, palette }),
    [seed, cut, palette],
  );

  if (!src) {
    return (
      <span
        className={className}
        style={{
          width: size,
          height: size,
          borderRadius: '9999px',
          display: 'inline-block',
          background: 'radial-gradient(circle, rgba(196,165,94,0.6), rgba(20,20,24,0.9))',
          flexShrink: 0,
        }}
        aria-hidden="true"
      />
    );
  }

  return (
    <img
      src={src}
      alt=""
      width={size}
      height={size}
      draggable={false}
      className={className}
      style={{
        width: size,
        height: size,
        objectFit: 'contain',
        display: 'block',
        flexShrink: 0,
        userSelect: 'none',
        pointerEvents: 'none',
        opacity: dimmed ? 0.72 : 1,
        filter: dimmed ? 'saturate(0.85)' : undefined,
        transition: 'opacity 0.16s ease, transform 0.18s ease, filter 0.18s ease',
      }}
      aria-hidden="true"
    />
  );
};
