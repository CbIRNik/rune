import React, { useId } from 'react';

export interface CarvedRuneDef {
  id: string;
  name: string;
  title: string;
  description: string;
  /** Chiseled tapered filled SVG path (24x24 viewBox) — sculpted bevel strokes, NOT stick lines */
  chiselPath: string;
}

/**
 * Collection of chiseled, tapered wedge-cut Nordic runes (solid sculpted paths,
 * mimicking runes carved deep into dark basalt stone with a chisel).
 */
export const CARVED_RUNES: CarvedRuneDef[] = [
  {
    id: 'othala',
    name: 'Одал',
    title: 'Хранитель Цитадели',
    description: 'Символ наследия, защищённого дома и ключа гильдии',
    chiselPath:
      'M12 2.4L17.4 8.6L13.3 13.5L17.8 19.2L15.6 20.6L12 15.6L8.4 20.6L6.2 19.2L10.7 13.5L6.6 8.6L12 2.4ZM12 5.9L9.4 8.8L12 11.9L14.6 8.8L12 5.9Z',
  },
  {
    id: 'algiz',
    name: 'Альгиз',
    title: 'Щит Тишины',
    description: 'Оберег сквозного шифрования и прямой P2P-связи',
    chiselPath:
      'M12 2.4L13.4 4.2V9.8L18 5.2L19.4 6.8L13.4 12.8V20.6L12 22L10.6 20.6V12.8L4.6 6.8L6 5.2L10.6 9.8V4.2L12 2.4Z',
  },
  {
    id: 'thurisaz',
    name: 'Турисаз',
    title: 'Молот Кузни',
    description: 'Руна кузнецов протокола и несокрушимой защиты',
    chiselPath:
      'M8.6 2.5L10.2 4.1V7.2L17.8 11.8L10.2 16.5V20.2L8.6 21.8L7.2 20.2V4.1L8.6 2.5ZM10.2 10V13.7L13.6 11.8L10.2 10Z',
  },
  {
    id: 'ansuz',
    name: 'Ансуз',
    title: 'Голос Севера',
    description: 'Знак чистого сигнала, слова и живого общения',
    chiselPath:
      'M8.2 2.5L9.8 4V6.2L17.5 10.1L16.3 12.2L9.8 8.9V12.1L16.8 15.6L15.6 17.7L9.8 14.8V20.2L8.2 21.8L6.8 20.2V4L8.2 2.5Z',
  },
  {
    id: 'tiwaz',
    name: 'Тейваз',
    title: 'Северная Звезда',
    description: 'Направленный клинок решимости и верности маршрута',
    chiselPath:
      'M12 2.2L18.6 8.8L17 10.4L13.4 6.8V20.4L12 21.8L10.6 20.4V6.8L7 10.4L5.4 8.8L12 2.2Z',
  },
  {
    id: 'ingwaz',
    name: 'Ингуз',
    title: 'Сердце Сейфа',
    description: 'Запечатанный кристалл сохранённых ключей и памяти',
    chiselPath:
      'M12 2.4L18.8 12L12 21.6L5.2 12L12 2.4ZM12 6.5L8.2 12L12 17.5L15.8 12L12 6.5Z',
  },
  {
    id: 'sowilo',
    name: 'Соулу',
    title: 'Искра Горна',
    description: 'Вспышка раскалённого золота во тьме зимней ночи',
    chiselPath:
      'M15.4 2.4L17 3.8L11.1 11.2L16.6 11.2L8.6 21.6L7 20.2L12.7 13.1L7.3 13.1L15.4 2.4Z',
  },
  {
    id: 'raidho',
    name: 'Райдо',
    title: 'Прямой Путь',
    description: 'Руна путников и бесшовного маршрута без посредников',
    chiselPath:
      'M7.8 2.5L9.4 4V4.8L17.2 9.4L11.8 13.1L17.4 19.6L15.4 21.2L9.4 14.2V20.2L7.8 21.8L6.4 20.2V4L7.8 2.5ZM9.4 7.7V11.6L13.2 9.5L9.4 7.7Z',
  },
];

export function getRuneById(id: string): CarvedRuneDef {
  return CARVED_RUNES.find((r) => r.id === id) ?? CARVED_RUNES[0];
}

interface CarvedRuneGlyphProps {
  runeId: string;
  size?: number;
  glowing?: boolean;
}

/**
 * Renders a sculpted, chisel-carved rune with beveled shadow groove and molten antique-gold fill.
 */
export const CarvedRuneGlyph: React.FC<CarvedRuneGlyphProps> = ({
  runeId,
  size = 26,
  glowing = true,
}) => {
  const rune = getRuneById(runeId);
  const uid = useId().replace(/:/g, '');
  const gradId = `cg-${runeId}-${uid}`;

  return (
    <svg
      width={size}
      height={size}
      viewBox="0 0 24 24"
      fill="none"
      xmlns="http://www.w3.org/2000/svg"
      style={{
        display: 'block',
        filter: glowing
          ? 'drop-shadow(0 1px 1px rgba(0, 0, 0, 0.95)) drop-shadow(0 0 6px rgba(186, 152, 82, 0.42))'
          : 'drop-shadow(0 1px 1px rgba(0, 0, 0, 0.9))',
      }}
      aria-hidden="true"
    >
      <defs>
        <linearGradient id={gradId} x1="12" y1="2" x2="12" y2="22" gradientUnits="userSpaceOnUse">
          <stop offset="0%" stopColor="#DEC27A" />
          <stop offset="48%" stopColor="#B4934E" />
          <stop offset="100%" stopColor="#725A26" />
        </linearGradient>
      </defs>
      {/* Deep recessed dark groove bevel */}
      <path d={rune.chiselPath} fill="#000000" transform="translate(0, 0.7)" opacity="0.75" />
      {/* Sculpted antique-gold rune core */}
      <path d={rune.chiselPath} fill={`url(#${gradId})`} fillRule="evenodd" clipRule="evenodd" />
      {/* Subtle hot inner crest */}
      <path
        d={rune.chiselPath}
        fill="rgba(255, 240, 198, 0.28)"
        fillRule="evenodd"
        clipRule="evenodd"
        transform="translate(0, -0.35)"
      />
    </svg>
  );
};

interface CarvedRuneSlotProps {
  runeId: string | null;
  size?: 'md' | 'lg';
  selected?: boolean;
  justForged?: boolean;
  interactive?: boolean;
  onClick?: () => void;
}

/**
 * Game-like recessed obsidian stone socket with a faceted basalt runestone carved inside.
 */
export const CarvedRuneSlot: React.FC<CarvedRuneSlotProps> = ({
  runeId,
  size = 'md',
  selected = false,
  justForged = false,
  interactive = true,
  onClick,
}) => {
  const rune = runeId ? getRuneById(runeId) : null;
  const uid = useId().replace(/:/g, '');
  const cavityId = `sc-${uid}`;
  const basaltId = `bs-${uid}`;
  const emberId = `se-${uid}`;
  const dim = size === 'lg' ? 68 : 52;
  const glyphSize = size === 'lg' ? 32 : 24;

  return (
    <button
      type="button"
      className={`rune-socket ${size} ${rune ? 'filled' : 'empty'} ${selected ? 'selected' : ''} ${justForged ? 'forged' : ''}`}
      style={{
        width: dim,
        height: dim,
        cursor: interactive ? 'pointer' : 'default',
      }}
      onClick={interactive ? onClick : undefined}
      title={rune ? `${rune.name} — ${rune.title}` : 'Пустой слот — нажмите, чтобы высечь руну'}
    >
      {/* Octagonal recessed stone cavity frame */}
      <svg
        className="rune-socket-bg"
        viewBox="0 0 80 80"
        fill="none"
        xmlns="http://www.w3.org/2000/svg"
        aria-hidden="true"
      >
        <defs>
          <linearGradient id={cavityId} x1="12" y1="6" x2="68" y2="74" gradientUnits="userSpaceOnUse">
            <stop offset="0%" stopColor="#040507" />
            <stop offset="100%" stopColor="#0e1217" />
          </linearGradient>
          <linearGradient id={basaltId} x1="18" y1="12" x2="62" y2="68" gradientUnits="userSpaceOnUse">
            <stop offset="0%" stopColor="#20252d" />
            <stop offset="50%" stopColor="#121419" />
            <stop offset="100%" stopColor="#060709" />
          </linearGradient>
          <radialGradient id={emberId} cx="50%" cy="50%" r="48%">
            <stop offset="0%" stopColor="#c4a154" stopOpacity="0.28" />
            <stop offset="65%" stopColor="#85682c" stopOpacity="0.06" />
            <stop offset="100%" stopColor="#000000" stopOpacity="0" />
          </radialGradient>
        </defs>

        {/* Outer chiseled octagonal recess */}
        <path
          d="M23 3H57L77 23V57L57 77H23L3 57V23L23 3Z"
          fill={`url(#${cavityId})`}
          stroke={selected ? 'rgba(184, 155, 90, 0.7)' : 'rgba(206, 220, 236, 0.12)'}
          strokeWidth="1.4"
        />
        {/* Inner shadow bevel (sunken slot depth) */}
        <path
          d="M25.5 7.5H54.5L72.5 25.5V54.5L54.5 72.5H25.5L7.5 54.5V25.5L25.5 7.5Z"
          fill={rune ? `url(#${basaltId})` : '#040507'}
          stroke={rune ? 'rgba(160, 132, 71, 0.30)' : 'rgba(255, 255, 255, 0.055)'}
          strokeWidth="1.1"
        />
        {/* Subtle inner bevel highlight along top-left frost-basalt stone facet */}
        {rune && (
          <>
            <path
              d="M26 9.5H54L70.5 26"
              stroke="rgba(220, 234, 248, 0.14)"
              strokeWidth="1"
              strokeLinecap="round"
            />
            <circle cx="40" cy="40" r="28" fill={`url(#${emberId})`} className="socket-glow-layer" />
          </>
        )}
      </svg>

      {/* The carved rune itself OR subtle recessed empty mark */}
      <span className="rune-socket-glyph">
        {rune ? (
          <CarvedRuneGlyph runeId={rune.id} size={glyphSize} glowing />
        ) : (
          <span className="rune-empty-diamond" />
        )}
      </span>
    </button>
  );
};
