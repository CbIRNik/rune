/**
 * Exact 1:1 TypeScript port of `rune-gen/src/color.rs`:
 * 12 curated precious gemstone optical palettes with key-randomized 5-ring arcane jewel harmonies.
 */

import { SeedRng } from './hash';

export type PaletteKind =
  | 'sapphire'
  | 'amethyst'
  | 'emerald'
  | 'ruby'
  | 'aquamarine'
  | 'citrine'
  | 'tanzanite'
  | 'obsidian'
  | 'tourmaline'
  | 'opal'
  | 'garnet'
  | 'jade';

export const ALL_PALETTES: readonly PaletteKind[] = [
  'sapphire',
  'amethyst',
  'emerald',
  'ruby',
  'aquamarine',
  'citrine',
  'tanzanite',
  'obsidian',
  'tourmaline',
  'opal',
  'garnet',
  'jade',
];

export type LinRgb = [number, number, number];

export interface GemOpticalPalette {
  kind: PaletteKind;
  bodyTint: LinRgb;
  edgeDeep: LinRgb;
  internalFire: LinRgb;
  runeGlow: LinRgb;
  ringColors: [LinRgb, LinRgb, LinRgb, LinRgb, LinRgb];
  ringMetals: [LinRgb, LinRgb, LinRgb, LinRgb, LinRgb];
  coreGlow: LinRgb;
  rimAccent: LinRgb;
  ior: number;
  dispersion: number;
}

function mod360(deg: number): number {
  return ((deg % 360) + 360) % 360;
}

function oklchToLinearRaw(l: number, c: number, hDeg: number): [number, number, number] {
  const hRad = (hDeg * Math.PI) / 180;
  const a = c * Math.cos(hRad);
  const b = c * Math.sin(hRad);

  const l_ = l + 0.3963377774 * a + 0.2158037573 * b;
  const m_ = l - 0.1055613458 * a - 0.0638541728 * b;
  const s_ = l - 0.0894841775 * a - 1.291485548 * b;

  const l3 = l_ * l_ * l_;
  const m3 = m_ * m_ * m_;
  const s3 = s_ * s_ * s_;

  return [
    4.0767416621 * l3 - 3.3077115913 * m3 + 0.2309699292 * s3,
    -1.2684380046 * l3 + 2.6097574011 * m3 - 0.3413193965 * s3,
    -0.0041960863 * l3 - 0.7034186147 * m3 + 1.707614701 * s3,
  ];
}

function inGamut(r: number, g: number, b: number): boolean {
  return (
    r >= -1e-4 &&
    r <= 1 + 1e-4 &&
    g >= -1e-4 &&
    g <= 1 + 1e-4 &&
    b >= -1e-4 &&
    b <= 1 + 1e-4
  );
}

export function oklchLin(l: number, c: number, hDeg: number): LinRgb {
  const lc = Math.max(0, Math.min(1, l));
  const cc = Math.max(0, c);
  let [lr, lg, lb] = oklchToLinearRaw(lc, cc, hDeg);
  if (!inGamut(lr, lg, lb)) {
    let lo = 0;
    let hi = cc;
    for (let i = 0; i < 14; i += 1) {
      const mid = 0.5 * (lo + hi);
      const [tr, tg, tb] = oklchToLinearRaw(lc, mid, hDeg);
      if (inGamut(tr, tg, tb)) lo = mid;
      else hi = mid;
    }
    [lr, lg, lb] = oklchToLinearRaw(lc, lo, hDeg);
  }
  return [
    Math.max(0, Math.min(1, lr)),
    Math.max(0, Math.min(1, lg)),
    Math.max(0, Math.min(1, lb)),
  ];
}

/** Converts linear RGB `[0..1]` to CSS `rgb(r, g, b)` or `rgba(r, g, b, a)` (sRGB gamma 2.2). */
export function linRgbToCss(c: LinRgb, alpha?: number, boost = 1.0): string {
  const toSrgb = (v: number) =>
    Math.round(Math.pow(Math.max(0, Math.min(1, v * boost)), 1 / 2.2) * 255);
  const r = toSrgb(c[0]);
  const g = toSrgb(c[1]);
  const b = toSrgb(c[2]);
  return alpha === undefined ? `rgb(${r}, ${g}, ${b})` : `rgba(${r}, ${g}, ${b}, ${alpha})`;
}

const STONE_HUE: Record<PaletteKind, number> = {
  sapphire: 258,
  amethyst: 298,
  emerald: 154,
  ruby: 20,
  aquamarine: 206,
  citrine: 62,
  tanzanite: 274,
  obsidian: -1,
  tourmaline: 344,
  opal: 216,
  garnet: 30,
  jade: 148,
};

export function buildGemPalette(kind: PaletteKind, rng: SeedRng): GemOpticalPalette {
  const jitter = rng.rangeF64(-10, 10);
  const h = (deg: number) => mod360(deg + jitter);

  const stoneHue = STONE_HUE[kind];
  let baseRingHue = rng.rangeF64(0, 360);
  if (stoneHue >= 0) {
    const diff = mod360(baseRingHue - stoneHue + 540) - 180;
    if (Math.abs(diff) < 72) {
      const push = diff >= 0 ? 118 : -118;
      baseRingHue = mod360(stoneHue + push + rng.rangeF64(-24, 24));
    }
  }

  const offsetChoice = rng.rangeUsize(4);
  const offsets: [number, number, number, number, number] =
    offsetChoice === 0
      ? [0, 74, 152, 224, 294]
      : offsetChoice === 1
        ? [0, 138, 212, 62, 286]
        : offsetChoice === 2
          ? [0, 178, 96, 268, 44]
          : [0, 114, 232, 56, 172];
  const dir = rng.chance(0.5) ? 1 : -1;

  const ringColors: LinRgb[] = [];
  const ringMetals: LinRgb[] = [];
  for (let i = 0; i < 5; i += 1) {
    const hue = mod360(baseRingHue + dir * offsets[i] + rng.rangeF64(-12, 12));
    const chroma = rng.rangeF64(0.26, 0.31);
    ringColors.push(oklchLin(0.72, chroma, hue));
    ringMetals.push(oklchLin(0.5, chroma * 0.78, hue));
  }

  const coreHue = mod360(baseRingHue + dir * 165 + rng.rangeF64(-18, 18));
  const coreGlow = oklchLin(0.88, 0.16, coreHue);
  const runeGlow = ringColors[0];
  const rc = ringColors as [LinRgb, LinRgb, LinRgb, LinRgb, LinRgb];
  const rm = ringMetals as [LinRgb, LinRgb, LinRgb, LinRgb, LinRgb];

  switch (kind) {
    case 'sapphire':
      return {
        kind,
        bodyTint: oklchLin(0.36, 0.26, h(258)),
        edgeDeep: oklchLin(0.04, 0.1, h(268)),
        internalFire: oklchLin(0.68, 0.24, h(232)),
        runeGlow,
        ringColors: rc,
        ringMetals: rm,
        coreGlow,
        rimAccent: oklchLin(0.74, 0.22, h(216)),
        ior: 1.84,
        dispersion: 0.048,
      };
    case 'amethyst':
      return {
        kind,
        bodyTint: oklchLin(0.34, 0.26, h(298)),
        edgeDeep: oklchLin(0.04, 0.09, h(286)),
        internalFire: oklchLin(0.66, 0.27, h(318)),
        runeGlow,
        ringColors: rc,
        ringMetals: rm,
        coreGlow,
        rimAccent: oklchLin(0.72, 0.24, h(276)),
        ior: 1.78,
        dispersion: 0.05,
      };
    case 'emerald':
      return {
        kind,
        bodyTint: oklchLin(0.36, 0.22, h(154)),
        edgeDeep: oklchLin(0.035, 0.08, h(170)),
        internalFire: oklchLin(0.68, 0.24, h(142)),
        runeGlow,
        ringColors: rc,
        ringMetals: rm,
        coreGlow,
        rimAccent: oklchLin(0.74, 0.2, h(168)),
        ior: 1.76,
        dispersion: 0.044,
      };
    case 'ruby':
      return {
        kind,
        bodyTint: oklchLin(0.33, 0.25, h(20)),
        edgeDeep: oklchLin(0.035, 0.09, h(8)),
        internalFire: oklchLin(0.64, 0.28, h(28)),
        runeGlow,
        ringColors: rc,
        ringMetals: rm,
        coreGlow,
        rimAccent: oklchLin(0.7, 0.25, h(350)),
        ior: 1.88,
        dispersion: 0.052,
      };
    case 'aquamarine':
      return {
        kind,
        bodyTint: oklchLin(0.4, 0.2, h(206)),
        edgeDeep: oklchLin(0.04, 0.09, h(234)),
        internalFire: oklchLin(0.72, 0.2, h(188)),
        runeGlow,
        ringColors: rc,
        ringMetals: rm,
        coreGlow,
        rimAccent: oklchLin(0.76, 0.18, h(220)),
        ior: 1.78,
        dispersion: 0.046,
      };
    case 'citrine':
      return {
        kind,
        bodyTint: oklchLin(0.42, 0.22, h(62)),
        edgeDeep: oklchLin(0.05, 0.09, h(32)),
        internalFire: oklchLin(0.74, 0.22, h(80)),
        runeGlow,
        ringColors: rc,
        ringMetals: rm,
        coreGlow,
        rimAccent: oklchLin(0.74, 0.22, h(48)),
        ior: 1.8,
        dispersion: 0.048,
      };
    case 'tanzanite':
      return {
        kind,
        bodyTint: oklchLin(0.33, 0.26, h(274)),
        edgeDeep: oklchLin(0.04, 0.1, h(282)),
        internalFire: oklchLin(0.64, 0.25, h(250)),
        runeGlow,
        ringColors: rc,
        ringMetals: rm,
        coreGlow,
        rimAccent: oklchLin(0.7, 0.25, h(312)),
        ior: 1.86,
        dispersion: 0.054,
      };
    case 'obsidian':
      return {
        kind,
        bodyTint: oklchLin(0.08, 0.006, h(260)),
        edgeDeep: oklchLin(0.012, 0.004, h(260)),
        internalFire: oklchLin(0.22, 0.02, h(250)),
        runeGlow,
        ringColors: rc,
        ringMetals: rm,
        coreGlow,
        rimAccent: oklchLin(0.55, 0.04, h(240)),
        ior: 1.98,
        dispersion: 0.046,
      };
    case 'tourmaline':
      return {
        kind,
        bodyTint: oklchLin(0.36, 0.25, h(344)),
        edgeDeep: oklchLin(0.04, 0.09, h(314)),
        internalFire: oklchLin(0.68, 0.25, h(356)),
        runeGlow,
        ringColors: rc,
        ringMetals: rm,
        coreGlow,
        rimAccent: oklchLin(0.76, 0.2, h(192)),
        ior: 1.8,
        dispersion: 0.052,
      };
    case 'opal':
      return {
        kind,
        bodyTint: oklchLin(0.42, 0.16, h(216)),
        edgeDeep: oklchLin(0.05, 0.09, h(254)),
        internalFire: oklchLin(0.74, 0.2, h(166)),
        runeGlow,
        ringColors: rc,
        ringMetals: rm,
        coreGlow,
        rimAccent: oklchLin(0.8, 0.22, h(330)),
        ior: 1.82,
        dispersion: 0.064,
      };
    case 'garnet':
      return {
        kind,
        bodyTint: oklchLin(0.33, 0.23, h(30)),
        edgeDeep: oklchLin(0.04, 0.08, h(16)),
        internalFire: oklchLin(0.66, 0.24, h(46)),
        runeGlow,
        ringColors: rc,
        ringMetals: rm,
        coreGlow,
        rimAccent: oklchLin(0.7, 0.23, h(18)),
        ior: 1.88,
        dispersion: 0.052,
      };
    case 'jade':
      return {
        kind,
        bodyTint: oklchLin(0.38, 0.18, h(148)),
        edgeDeep: oklchLin(0.035, 0.07, h(168)),
        internalFire: oklchLin(0.7, 0.2, h(132)),
        runeGlow,
        ringColors: rc,
        ringMetals: rm,
        coreGlow,
        rimAccent: oklchLin(0.76, 0.18, h(166)),
        ior: 1.76,
        dispersion: 0.042,
      };
  }
}
