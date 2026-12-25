import React, { useId, useMemo } from 'react';
import { CARVED_RUNES, getRuneById } from './CarvedRunes';
import { RuneCrystalIcon } from './RuneCrystalIcon';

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
 * Flagship 3D `rune-gen` Solar Star brand relic on pitch-black obsidian.
 */
export const RuneBrandMark: React.FC<RuneBrandMarkProps> = ({ size = 26 }) => {
  return (
    <RuneCrystalIcon
      seed="rune-flagship-brand-citrine"
      cut="solar32"
      palette="citrine"
      size={Math.round(size * 1.28)}
    />
  );
};

interface GuildMarkProps {
  seed: string;
  avatarUrl?: string;
  size?: number;
  active?: boolean;
}

/**
 * Deterministic 3D `rune-gen` crystal emblem unique to each Guild, or custom guild avatar when set.
 */
export const GuildMark: React.FC<GuildMarkProps> = ({
  seed,
  avatarUrl,
  size = 24,
  active = false,
}) => {
  if (avatarUrl) {
    return (
      <img
        src={avatarUrl}
        alt=""
        style={{
          width: '100%',
          height: '100%',
          objectFit: 'cover',
          borderRadius: 'inherit',
          display: 'block',
          opacity: active ? 1 : 0.88,
        }}
      />
    );
  }
  return (
    <RuneCrystalIcon
      seed={`guild:${seed}`}
      size={Math.round(size * 1.38)}
      dimmed={!active}
    />
  );
};

interface AvatarMarkProps {
  name: string;
  /** User's personal identity seed / RuneId — renders the exact generated personal 3D crystal. */
  crystalSeed?: string;
  /** Optional custom uploaded avatar image (replaces crystal fallback in circular avatar slot). */
  avatarUrl?: string;
  runeId?: string;
  size?: number;
  ringColor?: string;
}

/**
 * Minimalist circular obsidian medallion cradling a custom avatar or real WebGL2-rendered 3D `rune-gen` crystal.
 */
export const AvatarMark: React.FC<AvatarMarkProps> = ({
  name,
  crystalSeed,
  avatarUrl,
  runeId,
  size = 34,
  ringColor,
}) => {
  const rune = runeId
    ? getRuneById(runeId)
    : CARVED_RUNES[hashSeed(name) % CARVED_RUNES.length];
  const crystalSize = Math.round(size * 0.88);
  const usePersonalSeed = Boolean(crystalSeed && crystalSeed.trim().length > 0);

  return (
    <div
      style={{
        width: size,
        height: size,
        borderRadius: '9999px',
        background:
          'radial-gradient(circle at 34% 28%, rgba(255, 255, 255, 0.045) 0%, rgba(6, 6, 8, 0.98) 74%)',
        border: ringColor
          ? `1.4px solid ${ringColor}`
          : '1px solid rgba(255, 255, 255, 0.11)',
        boxShadow: 'inset 0 2px 6px rgba(0, 0, 0, 0.9)',
        display: 'flex',
        alignItems: 'center',
        justifyContent: 'center',
        flexShrink: 0,
        userSelect: 'none',
        overflow: 'hidden',
        transition: 'border-color 0.18s ease',
      }}
      aria-hidden="true"
    >
      {avatarUrl ? (
        <img
          src={avatarUrl}
          alt={name}
          style={{ width: '100%', height: '100%', objectFit: 'cover', display: 'block' }}
        />
      ) : usePersonalSeed ? (
        <RuneCrystalIcon seed={crystalSeed!} size={crystalSize} />
      ) : (
        <RuneCrystalIcon
          seed={runeId ? `rune-archetype:${rune.id}` : `user:${name}`}
          cut={runeId ? rune.crystalCut : undefined}
          palette={runeId ? rune.crystalPalette : undefined}
          size={crystalSize}
        />
      )}
    </div>
  );
};

interface RunicQrSvgProps {
  value: string;
  size?: number;
  variant?: 'crystal' | 'compact';
  emblemRuneId?: string;
}

/** 7×7 crisp pixel-art bitmaps for each of the 8 Rune archetypes. */
const PIXEL_ART_RUNES: Record<string, readonly string[]> = {
  othala: [
    '...#...',
    '..#.#..',
    '.#...#.',
    '..#.#..',
    '...#...',
    '..#.#..',
    '.#...#.',
  ],
  algiz: [
    '#..#..#',
    '#..#..#',
    '.#.#.#.',
    '..###..',
    '...#...',
    '...#...',
    '...#...',
  ],
  thurisaz: [
    '..#....',
    '..##...',
    '..#.#..',
    '..#..#.',
    '..#.#..',
    '..##...',
    '..#....',
  ],
  ansuz: [
    '..#....',
    '..##...',
    '..#.#..',
    '..##.#.',
    '..#.#..',
    '..#..#.',
    '..#....',
  ],
  tiwaz: [
    '...#...',
    '..###..',
    '.#.#.#.',
    '...#...',
    '...#...',
    '...#...',
    '...#...',
  ],
  ingwaz: [
    '...#...',
    '..#.#..',
    '.#...#.',
    '#.....#',
    '.#...#.',
    '..#.#..',
    '...#...',
  ],
  sowilo: [
    '....#..',
    '...#...',
    '..#....',
    '..###..',
    '....#..',
    '...#...',
    '..#....',
  ],
  raidho: [
    '..#....',
    '..##...',
    '..#.#..',
    '..##...',
    '..#.#..',
    '..#..#.',
    '..#..#.',
  ],
};

/**
 * Clean square rounded-pixel QR code with a centered 7×7 pixel-art rune emblem.
 */
export const RunicQrSvg: React.FC<RunicQrSvgProps> = ({
  value,
  size = 248,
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

  const pixelArt = PIXEL_ART_RUNES[centerRune.id] ?? PIXEL_ART_RUNES.othala;

  const grid = useMemo(() => {
    const dim = 25;
    let state = seedHash;
    const cells: boolean[][] = Array.from({ length: dim }, () => Array(dim).fill(false));

    const inFinder = (r: number, c: number) =>
      (r < 8 && c < 8) || (r < 8 && c >= dim - 8) || (r >= dim - 8 && c < 8);
    const inAlign = (r: number, c: number) => r >= 18 && r <= 22 && c >= 18 && c <= 22;
    const inCenter = (r: number, c: number) => r >= 8 && r <= 16 && c >= 8 && c <= 16;

    for (let r = 0; r < dim; r += 1) {
      for (let c = 0; c < dim; c += 1) {
        if (inFinder(r, c) || inAlign(r, c) || inCenter(r, c)) continue;
        if (r === 6 || c === 6) {
          cells[r][c] = (r + c) % 2 === 0;
          continue;
        }
        state = (Math.imul(state, 1664525) + 1013904223) >>> 0;
        cells[r][c] = ((state >>> 24) & 0xff) > 118;
      }
    }
    return { dim, cells };
  }, [seedHash]);

  const vb = 264;
  const pad = 18;
  const cell = (vb - pad * 2) / grid.dim;
  const dotSize = cell * 0.84;
  const dotOffset = (cell - dotSize) * 0.5;
  const dotRadius = dotSize * 0.42;

  const renderFinder = (gx: number, gy: number) => {
    const x = pad + gx * cell;
    const y = pad + gy * cell;
    const outerSide = 7 * cell;
    const strokeW = cell * 0.96;
    const innerSide = 3 * cell;

    return (
      <g key={`finder-${gx}-${gy}`}>
        <rect
          x={x + strokeW * 0.5}
          y={y + strokeW * 0.5}
          width={outerSide - strokeW}
          height={outerSide - strokeW}
          rx={cell * 1.65}
          fill="none"
          stroke="#E4E0D8"
          strokeWidth={strokeW}
        />
        <rect
          x={x + 2 * cell + cell * 0.06}
          y={y + 2 * cell + cell * 0.06}
          width={innerSide - cell * 0.12}
          height={innerSide - cell * 0.12}
          rx={cell * 0.88}
          fill="#E4E0D8"
        />
      </g>
    );
  };

  const renderAlign = () => {
    const x = pad + 18 * cell;
    const y = pad + 18 * cell;
    const side = 5 * cell;
    const strokeW = cell * 0.88;
    return (
      <g>
        <rect
          x={x + strokeW * 0.5}
          y={y + strokeW * 0.5}
          width={side - strokeW}
          height={side - strokeW}
          rx={cell * 1.15}
          fill="none"
          stroke="#E4E0D8"
          strokeWidth={strokeW}
        />
        <rect
          x={x + 2 * cell + dotOffset}
          y={y + 2 * cell + dotOffset}
          width={dotSize}
          height={dotSize}
          rx={dotRadius}
          fill="#E4E0D8"
        />
      </g>
    );
  };

  return (
    <svg
      width={size}
      height={size}
      viewBox={`0 0 ${vb} ${vb}`}
      fill="none"
      xmlns="http://www.w3.org/2000/svg"
      role="img"
      aria-label="QR-код личной руны"
      style={{ display: 'block' }}
    >
      <defs>
        <linearGradient id={`runePixelGold-${uid}`} x1="0%" y1="0%" x2="0%" y2="100%">
          <stop offset="0%" stopColor="#EAD08E" />
          <stop offset="55%" stopColor="#C8A75C" />
          <stop offset="100%" stopColor="#9B7B38" />
        </linearGradient>
        <filter id={`runePixelGlow-${uid}`} x="-25%" y="-25%" width="150%" height="150%">
          <feGaussianBlur stdDeviation="2.2" result="blur" />
          <feMerge>
            <feMergeNode in="blur" />
            <feMergeNode in="SourceGraphic" />
          </feMerge>
        </filter>
      </defs>

      {/* Clean minimalist obsidian QR tile */}
      <rect
        x="1"
        y="1"
        width={vb - 2}
        height={vb - 2}
        rx="18"
        fill="#050507"
        stroke="rgba(255, 255, 255, 0.11)"
        strokeWidth="1.2"
      />

      {/* Standard 3 rounded QR finder patterns + bottom-right alignment marker */}
      {renderFinder(0, 0)}
      {renderFinder(grid.dim - 7, 0)}
      {renderFinder(0, grid.dim - 7)}
      {renderAlign()}

      {/* Rounded pixel QR data modules */}
      {grid.cells.map((row, r) =>
        row.map((active, c) => {
          if (!active) return null;
          return (
            <rect
              key={`${r}-${c}`}
              x={pad + c * cell + dotOffset}
              y={pad + r * cell + dotOffset}
              width={dotSize}
              height={dotSize}
              rx={dotRadius}
              fill="#E4E0D8"
              opacity="0.93"
            />
          );
        }),
      )}

      {/* Centered 7×7 Pixel-Art Rune (exact same rounded-pixel style in warm gold) */}
      <g filter={`url(#runePixelGlow-${uid})`}>
        {pixelArt.map((rowStr, pr) =>
          Array.from(rowStr).map((ch, pc) => {
            if (ch !== '#') return null;
            const gx = 9 + pc;
            const gy = 9 + pr;
            const pxSize = cell * 0.90;
            const pxOff = (cell - pxSize) * 0.5;
            return (
              <rect
                key={`rune-${pr}-${pc}`}
                x={pad + gx * cell + pxOff}
                y={pad + gy * cell + pxOff}
                width={pxSize}
                height={pxSize}
                rx={pxSize * 0.36}
                fill={`url(#runePixelGold-${uid})`}
              />
            );
          }),
        )}
      </g>
    </svg>
  );
};
