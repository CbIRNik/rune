import React, { useId, useMemo } from 'react';
import { CARVED_RUNES, CarvedRuneGlyph } from './CarvedRunes';

function hashSeed(seed: string): number {
  let h = 0x811c9dc5;
  for (let i = 0; i < seed.length; i += 1) {
    h ^= seed.charCodeAt(i);
    h = Math.imul(h, 0x01000193);
  }
  return h >>> 0;
}

interface RuneBrandMarkProps {
  size?: number;
}

/**
 * Chiseled flagship Rune crest in antique gold (tapered carved strokes, NOT thin sticks).
 */
export const RuneBrandMark: React.FC<RuneBrandMarkProps> = ({ size = 22 }) => {
  const uid = useId().replace(/:/g, '');
  const gradId = `brand-gold-${uid}`;

  return (
    <svg
      width={size}
      height={size}
      viewBox="0 0 32 32"
      fill="none"
      xmlns="http://www.w3.org/2000/svg"
      aria-label="RUNE"
    >
      <defs>
        <linearGradient id={gradId} x1="16" y1="3" x2="16" y2="29" gradientUnits="userSpaceOnUse">
          <stop offset="0%" stopColor="#DFC47F" />
          <stop offset="52%" stopColor="#AE8E4A" />
          <stop offset="100%" stopColor="#6E5726" />
        </linearGradient>
      </defs>
      <path
        d="M12.6 4.4L16 8.2L19.4 4.4L22.2 7.2L20.7 8.7L19.3 7.3L17.4 9.5L23 15.8L26.2 19.6L24.5 21L21.8 17.8L17.3 19.9V21.7L21.4 24.7L20.1 26.4L17.3 24.3V28.2L16 29.4L14.7 28.2V24.3L11.9 26.4L10.6 24.7L14.7 21.7V19.9L10.2 17.8L7.5 21L5.8 19.6L9 15.8L14.6 9.5L12.7 7.3L11.3 8.7L9.8 7.2L12.6 4.4ZM16 11.4L12.1 15.8L16 17.6L19.9 15.8L16 11.4Z"
        fill={`url(#${gradId})`}
        fillRule="evenodd"
        clipRule="evenodd"
      />
    </svg>
  );
};

interface GuildMarkProps {
  seed: string;
  size?: number;
  active?: boolean;
}

/**
 * Chiseled circular guild rune crest.
 */
export const GuildMark: React.FC<GuildMarkProps> = ({
  seed,
  size = 19,
  active = false,
}) => {
  const rune = CARVED_RUNES[hashSeed(seed) % CARVED_RUNES.length];

  return (
    <svg
      width={size}
      height={size}
      viewBox="0 0 24 24"
      fill="none"
      xmlns="http://www.w3.org/2000/svg"
      aria-hidden="true"
    >
      <path
        d={rune.chiselPath}
        fill={active ? '#C4A55E' : 'currentColor'}
        fillRule="evenodd"
        clipRule="evenodd"
      />
    </svg>
  );
};

interface AvatarMarkProps {
  name: string;
  runeId?: string;
  size?: number;
  ringColor?: string;
}

/**
 * Circular recessed obsidian medallion with a chiseled antique-gold rune carved inside.
 */
export const AvatarMark: React.FC<AvatarMarkProps> = ({
  name,
  runeId,
  size = 34,
  ringColor,
}) => {
  const resolvedRuneId =
    runeId ?? CARVED_RUNES[hashSeed(name) % CARVED_RUNES.length].id;
  const glyphSize = Math.round(size * 0.56);

  return (
    <div
      style={{
        width: size,
        height: size,
        borderRadius: '9999px',
        background:
          'radial-gradient(circle at 32% 28%, rgba(255, 255, 255, 0.055) 0%, rgba(12, 12, 14, 0.96) 72%)',
        border: ringColor
          ? `1.4px solid ${ringColor}`
          : '1px solid rgba(255, 255, 255, 0.11)',
        boxShadow: 'inset 0 2px 5px rgba(0, 0, 0, 0.85)',
        display: 'flex',
        alignItems: 'center',
        justifyContent: 'center',
        flexShrink: 0,
        userSelect: 'none',
        transition: 'border-color 0.18s ease',
      }}
      aria-hidden="true"
    >
      <CarvedRuneGlyph runeId={resolvedRuneId} size={glyphSize} glowing={size >= 34} />
    </div>
  );
};

interface RunicQrSvgProps {
  value: string;
  size?: number;
  /** 'crystal' renders the sculpted hexagonal-diamond Personal Rune Crystal (spec §8.2). */
  variant?: 'crystal' | 'compact';
  emblemRuneId?: string;
}

/**
 * Spec §8.2 Runic Crystal QR:
 * Standard QR structure rendered inside a faceted obsidian-and-gold crystal silhouette,
 * with diamond/rhombus carved modules, faceted runic-shield finder patterns, and a
 * procedural glowing Rune crest in the center.
 */
export const RunicQrSvg: React.FC<RunicQrSvgProps> = ({
  value,
  size = 248,
  variant = 'crystal',
  emblemRuneId,
}) => {
  const uid = useId().replace(/:/g, '');
  const seedHash = useMemo(() => hashSeed(value), [value]);
  const centerRune = useMemo(
    () =>
      emblemRuneId
        ? CARVED_RUNES.find((r) => r.id === emblemRuneId) ?? CARVED_RUNES[0]
        : CARVED_RUNES[seedHash % CARVED_RUNES.length],
    [emblemRuneId, seedHash],
  );

  const grid = useMemo(() => {
    const dim = 21;
    let state = seedHash;
    const cells: boolean[][] = Array.from({ length: dim }, () => Array(dim).fill(false));

    const inFinder = (r: number, c: number) =>
      (r < 7 && c < 7) || (r < 7 && c >= dim - 7) || (r >= dim - 7 && c < 7);

    const inCenter = (r: number, c: number) => r >= 8 && r <= 12 && c >= 8 && c <= 12;

    for (let r = 0; r < dim; r += 1) {
      for (let c = 0; c < dim; c += 1) {
        if (inFinder(r, c) || inCenter(r, c)) continue;
        if (r === 6 || c === 6) {
          cells[r][c] = (r + c) % 2 === 0;
          continue;
        }
        state = (Math.imul(state, 1664525) + 1013904223) >>> 0;
        cells[r][c] = ((state >>> 24) & 0xff) > 120;
      }
    }
    return { dim, cells };
  }, [seedHash]);

  // Coordinate space for the faceted crystal silhouette (tall vertical runic quartz crystal)
  const isCrystal = variant === 'crystal';
  const vbW = isCrystal ? 320 : 244;
  const vbH = isCrystal ? 376 : 244;
  const qrCell = isCrystal ? 8.2 : 9.4;
  const qrSide = grid.dim * qrCell;
  const qrX = (vbW - qrSide) / 2;
  const qrY = isCrystal ? (vbH - qrSide) / 2 + 2 : (vbH - qrSide) / 2;

  const renderShieldFinder = (gx: number, gy: number) => {
    const x = qrX + gx * qrCell;
    const y = qrY + gy * qrCell;
    const w = 7 * qrCell;
    const cut = qrCell * 1.15;
    const innerPad = qrCell * 2.05;
    const iw = w - innerPad * 2;
    const ic = qrCell * 0.65;

    // Octagonal beveled runic shield outer ring + carved diamond-bevel inner core
    const outerPath = `M ${x + cut} ${y} H ${x + w - cut} L ${x + w} ${y + cut} V ${y + w - cut} L ${x + w - cut} ${y + w} H ${x + cut} L ${x} ${y + w - cut} V ${y + cut} Z`;
    const ix = x + innerPad;
    const iy = y + innerPad;
    const innerPath = `M ${ix + ic} ${iy} H ${ix + iw - ic} L ${ix + iw} ${iy + ic} V ${iy + iw - ic} L ${ix + iw - ic} ${iy + iw} H ${ix + ic} L ${ix} ${iy + iw - ic} V ${iy + ic} Z`;

    return (
      <g key={`f-${gx}-${gy}`}>
        <path
          d={outerPath}
          fill="rgba(5, 7, 10, 0.92)"
          stroke={`url(#goldEdge-${uid})`}
          strokeWidth={isCrystal ? 3.2 : 3.8}
        />
        <path d={innerPath} fill="#DEDAD2" opacity="0.94" />
      </g>
    );
  };

  const widthPx = size;
  const heightPx = Math.round(size * (vbH / vbW));

  return (
    <svg
      width={widthPx}
      height={heightPx}
      viewBox={`0 0 ${vbW} ${vbH}`}
      fill="none"
      xmlns="http://www.w3.org/2000/svg"
      role="img"
      aria-label="Кристалл личной руны"
      style={{ display: 'block', overflow: 'visible' }}
    >
      <defs>
        <linearGradient id={`crystalBody-${uid}`} x1="50%" y1="0%" x2="50%" y2="100%">
          <stop offset="0%" stopColor="#161b24" />
          <stop offset="28%" stopColor="#0b0d12" />
          <stop offset="72%" stopColor="#07080b" />
          <stop offset="100%" stopColor="#12161f" />
        </linearGradient>
        <linearGradient id={`facetTopLeft-${uid}`} x1="0%" y1="0%" x2="100%" y2="100%">
          <stop offset="0%" stopColor="rgba(166, 198, 228, 0.16)" />
          <stop offset="100%" stopColor="rgba(166, 198, 228, 0)" />
        </linearGradient>
        <linearGradient id={`facetTopRight-${uid}`} x1="100%" y1="0%" x2="0%" y2="100%">
          <stop offset="0%" stopColor="rgba(218, 184, 106, 0.22)" />
          <stop offset="100%" stopColor="rgba(218, 184, 106, 0)" />
        </linearGradient>
        <linearGradient id={`goldEdge-${uid}`} x1="0%" y1="0%" x2="100%" y2="100%">
          <stop offset="0%" stopColor="#E6CB86" />
          <stop offset="48%" stopColor="#AE8E4A" />
          <stop offset="100%" stopColor="#6D5627" />
        </linearGradient>
        <radialGradient id={`crystalGlow-${uid}`} cx="50%" cy="50%" r="50%">
          <stop offset="0%" stopColor="rgba(186, 152, 82, 0.26)" />
          <stop offset="52%" stopColor="rgba(120, 148, 180, 0.08)" />
          <stop offset="100%" stopColor="rgba(0, 0, 0, 0)" />
        </radialGradient>
        <filter id={`softGlow-${uid}`} x="-25%" y="-25%" width="150%" height="150%">
          <feGaussianBlur stdDeviation="4" result="blur" />
          <feMerge>
            <feMergeNode in="blur" />
            <feMergeNode in="SourceGraphic" />
          </feMerge>
        </filter>
      </defs>

      {isCrystal ? (
        <>
          {/* Ambient glacial + molten gold aura behind the crystal */}
          <ellipse cx="160" cy="188" rx="146" ry="172" fill={`url(#crystalGlow-${uid})`} />

          {/* Outer sculpted hex-diamond crystal silhouette */}
          <polygon
            points="160,10 286,78 302,188 286,298 160,366 34,298 18,188 34,78"
            fill={`url(#crystalBody-${uid})`}
            stroke={`url(#goldEdge-${uid})`}
            strokeWidth="1.6"
          />

          {/* Upper & lower crystal crown facets */}
          <polygon
            points="160,10 34,78 64,96 160,44"
            fill={`url(#facetTopLeft-${uid})`}
          />
          <polygon
            points="160,10 286,78 256,96 160,44"
            fill={`url(#facetTopRight-${uid})`}
          />
          <polygon
            points="160,366 34,298 64,280 160,332"
            fill={`url(#facetTopRight-${uid})`}
            opacity="0.55"
          />
          <polygon
            points="160,366 286,298 256,280 160,332"
            fill={`url(#facetTopLeft-${uid})`}
            opacity="0.7"
          />

          {/* Internal precision facet ridge lines */}
          <path
            d="M160 10V44M160 332V366M34 78L64 96M286 78L256 96M34 298L64 280M286 298L256 280M18 188H46M302 188H274"
            stroke="rgba(196, 165, 94, 0.34)"
            strokeWidth="1"
          />

          {/* Inner beveled chamber holding the Runic QR */}
          <polygon
            points="160,44 256,96 274,188 256,280 160,332 64,280 46,188 64,96"
            fill="rgba(2, 3, 5, 0.88)"
            stroke="rgba(206, 220, 236, 0.14)"
            strokeWidth="1.1"
          />

          {/* Subtle top & bottom apex diamonds */}
          <polygon
            points="160,22 167,30 160,38 153,30"
            fill={`url(#goldEdge-${uid})`}
            opacity="0.88"
          />
          <polygon
            points="160,338 167,346 160,354 153,346"
            fill={`url(#goldEdge-${uid})`}
            opacity="0.78"
          />
        </>
      ) : (
        <polygon
          points="20,4 224,4 240,20 240,224 224,240 20,240 4,224 4,20"
          fill="#030406"
          stroke={`url(#goldEdge-${uid})`}
          strokeWidth="1.3"
        />
      )}

      {/* Faceted Runic Shield Finder Patterns */}
      {renderShieldFinder(0, 0)}
      {renderShieldFinder(grid.dim - 7, 0)}
      {renderShieldFinder(0, grid.dim - 7)}

      {/* Carved Diamond / Rhombus QR Modules (spec §8.2) */}
      {grid.cells.map((row, r) =>
        row.map((active, c) => {
          if (!active) return null;
          const cx = qrX + (c + 0.5) * qrCell;
          const cy = qrY + (r + 0.5) * qrCell;
          const rad = qrCell * 0.44;
          const isGold = (r * 3 + c * 5) % 7 === 0;
          return (
            <polygon
              key={`${r}-${c}`}
              points={`${cx},${cy - rad} ${cx + rad},${cy} ${cx},${cy + rad} ${cx - rad},${cy}`}
              fill={isGold ? '#C4A55E' : '#DEDAD2'}
              opacity={isGold ? 0.96 : 0.84}
            />
          );
        }),
      )}

      {/* Central Octagonal Crest with Procedural Carved Rune */}
      <g
        transform={`translate(${qrX + 10.5 * qrCell}, ${qrY + 10.5 * qrCell})`}
        filter={`url(#softGlow-${uid})`}
      >
        <polygon
          points="0,-24 17,-17 24,0 17,17 0,24 -17,17 -24,0 -17,-17"
          fill="#040507"
          stroke={`url(#goldEdge-${uid})`}
          strokeWidth="1.5"
        />
        <g transform="translate(-12, -12)">
          <path
            d={centerRune.chiselPath}
            fill={`url(#goldEdge-${uid})`}
            fillRule="evenodd"
            clipRule="evenodd"
          />
        </g>
      </g>
    </svg>
  );
};
