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
}

/**
 * Clean antique-gold & warm-bone QR code for Personal Rune / Device Pairing.
 */
export const RunicQrSvg: React.FC<RunicQrSvgProps> = ({ value, size = 192 }) => {
  const grid = useMemo(() => {
    const dim = 21;
    let state = hashSeed(value);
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
        cells[r][c] = ((state >>> 24) & 0xff) > 122;
      }
    }
    return { dim, cells };
  }, [value]);

  const cell = 10;
  const pad = 14;
  const total = grid.dim * cell + pad * 2;

  const renderFinder = (gx: number, gy: number) => {
    const x = pad + gx * cell;
    const y = pad + gy * cell;
    return (
      <g key={`f-${gx}-${gy}`}>
        <rect
          x={x + 2}
          y={y + 2}
          width={66}
          height={66}
          rx={14}
          fill="none"
          stroke="#A08447"
          strokeWidth="5.5"
        />
        <rect x={x + 21} y={y + 21} width={28} height={28} rx={7} fill="#D8D5CE" />
      </g>
    );
  };

  return (
    <svg
      width={size}
      height={size}
      viewBox={`0 0 ${total} ${total}`}
      fill="none"
      xmlns="http://www.w3.org/2000/svg"
      role="img"
      aria-label="Рунический QR-код"
    >
      <rect width={total} height={total} rx="14" fill="#000000" />
      {renderFinder(0, 0)}
      {renderFinder(grid.dim - 7, 0)}
      {renderFinder(0, grid.dim - 7)}

      {grid.cells.map((row, r) =>
        row.map((active, c) => {
          if (!active) return null;
          const x = pad + c * cell + 1.5;
          const y = pad + r * cell + 1.5;
          return (
            <rect
              key={`${r}-${c}`}
              x={x}
              y={y}
              width={7}
              height={7}
              rx={2}
              fill={(r + c) % 4 === 0 ? '#A08447' : '#D8D5CE'}
              opacity={(r + c) % 4 === 0 ? 0.95 : 0.82}
            />
          );
        }),
      )}

      <g transform={`translate(${pad + 7.5 * cell}, ${pad + 7.5 * cell})`}>
        <circle
          cx={30}
          cy={30}
          r={29}
          fill="#000000"
          stroke="rgba(160, 132, 71, 0.42)"
          strokeWidth="1.5"
        />
        <g transform="translate(13, 13)">
          <RuneBrandMark size={34} />
        </g>
      </g>
    </svg>
  );
};
