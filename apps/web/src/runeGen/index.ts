/**
 * Exact 1:1 TypeScript port of `rune-gen/src/lib.rs`:
 * Deterministic 3D Solar Star Public-Key Relic generator + fast lightweight trait extractor
 * for rendering consistent faceted luminous crystal runes everywhere in the Rune UI.
 */

import { ALL_PALETTES, buildGemPalette, GemOpticalPalette, linRgbToCss, PaletteKind } from './color';
import { ALL_CUTS, buildGemMesh, CrystalShard, GemCut, TriMesh } from './gemMesh';
import { resolvePubkey, SeedRng, toHex32 } from './hash';
import { build3dEngraving, InternalEngraving, pubkeyToRuneString } from './keyEngraving';

export * from './color';
export * from './gemMesh';
export * from './hash';
export * from './keyEngraving';

export interface RuneGemOptions {
  cut?: GemCut;
  palette?: PaletteKind;
}

export interface GemVisualProfile {
  crystalBright: number;
  density: number;
  shellOpacity: number;
  xray: number;
  ringGlow: number;
  morphScale: number;
  ringSpeed: number;
  fireScale: number;
  colorShift: number;
  raySides: number;
}

export interface GeneratedGem {
  pubkey: Uint8Array;
  pubkeyHex: string;
  futhark64: string;
  cut: GemCut;
  palette: GemOpticalPalette;
  visual: GemVisualProfile;
  outerMesh: TriMesh;
  crystalPlanes: [number, number, number, number][];
  coreIsSphere: boolean;
  coreSphereRadius: number;
  floatingShards: CrystalShard[];
  engraving: InternalEngraving;
}

/** Fast metadata-only crystal identity (zero 3D mesh allocation!) for 2D crystalline badges & themes. */
export interface CrystalTraitSummary {
  pubkey: Uint8Array;
  pubkeyHex: string;
  futhark64: string;
  cut: GemCut;
  palette: GemOpticalPalette;
  bodyCss: string;
  edgeCss: string;
  fireCss: string;
  rimCss: string;
  ringACss: string;
  ringBCss: string;
  coreCss: string;
}

const traitCache = new Map<string, CrystalTraitSummary>();

/**
 * Computes exact deterministic `rune-gen` cut & gemstone palette for any seed/pubkey without
 * allocating 3D triangle meshes — fast enough to call for every avatar, guild, and device rune.
 */
export function deriveCrystalTraits(
  seedOrHex: string,
  opts?: RuneGemOptions,
): CrystalTraitSummary {
  const cacheKey = `${seedOrHex}|${opts?.cut ?? ''}|${opts?.palette ?? ''}`;
  const hit = traitCache.get(cacheKey);
  if (hit) return hit;

  const pubkey = resolvePubkey(seedOrHex);
  const root = SeedRng.fromBytes(pubkey);
  const choiceRng = root.fork('rune3d:choice');
  const palRng = root.fork('rune3d:palette');

  const cut = opts?.cut ?? ALL_CUTS[choiceRng.rangeUsize(ALL_CUTS.length)];
  const palKind = opts?.palette ?? ALL_PALETTES[choiceRng.rangeUsize(ALL_PALETTES.length)];
  const palette = buildGemPalette(palKind, palRng);

  const summary: CrystalTraitSummary = {
    pubkey,
    pubkeyHex: toHex32(pubkey),
    futhark64: pubkeyToRuneString(pubkey),
    cut,
    palette,
    bodyCss: linRgbToCss(palette.bodyTint, undefined, 1.35),
    edgeCss: linRgbToCss(palette.edgeDeep, undefined, 1.4),
    fireCss: linRgbToCss(palette.internalFire, undefined, 1.15),
    rimCss: linRgbToCss(palette.rimAccent, undefined, 1.1),
    ringACss: linRgbToCss(palette.ringColors[0], undefined, 1.05),
    ringBCss: linRgbToCss(palette.ringColors[1], undefined, 1.05),
    coreCss: linRgbToCss(palette.coreGlow, undefined, 1.0),
  };

  if (traitCache.size > 400) traitCache.clear();
  traitCache.set(cacheKey, summary);
  return summary;
}

const fullGemCache = new Map<string, GeneratedGem>();

/** Generates the complete 3D Solar Star crystal mesh, planes, 26..42 rays, and 5 morphing rings. */
export function generateGem(seedOrHex: string, opts?: RuneGemOptions): GeneratedGem {
  const cacheKey = `${seedOrHex}|${opts?.cut ?? ''}|${opts?.palette ?? ''}`;
  const hit = fullGemCache.get(cacheKey);
  if (hit) return hit;

  const pubkey = resolvePubkey(seedOrHex);
  const root = SeedRng.fromBytes(pubkey);
  const choiceRng = root.fork('rune3d:choice');
  const palRng = root.fork('rune3d:palette');
  const gemRng = root.fork('rune3d:gem');
  const engRng = root.fork('rune3d:engraving');
  const visRng = root.fork('rune3d:visual');

  const cut = opts?.cut ?? ALL_CUTS[choiceRng.rangeUsize(ALL_CUTS.length)];
  const palKind = opts?.palette ?? ALL_PALETTES[choiceRng.rangeUsize(ALL_PALETTES.length)];

  const palette = buildGemPalette(palKind, palRng);
  const built = buildGemMesh(cut, gemRng);
  const engraving = build3dEngraving(pubkey, built.chamber, engRng);

  const visual: GemVisualProfile =
    palKind === 'obsidian'
      ? {
          crystalBright: visRng.rangeF64(0.36, 0.62),
          density: visRng.rangeF64(0.34, 0.68),
          shellOpacity: 0.86,
          xray: visRng.rangeF64(0.0, 0.28),
          ringGlow: visRng.rangeF64(1.5, 1.9),
          morphScale: visRng.rangeF64(0.45, 1.05),
          ringSpeed: visRng.rangeF64(0.55, 1.75),
          fireScale: visRng.rangeF64(1.1, 1.55),
          colorShift: visRng.rangeF64(0.75, 1.35),
          raySides: built.raySides,
        }
      : {
          crystalBright: visRng.rangeF64(0.11, 0.21),
          density: visRng.rangeF64(0.08, 0.2),
          shellOpacity: 0.42,
          xray: visRng.rangeF64(0.34, 0.78),
          ringGlow: visRng.rangeF64(1.55, 1.95),
          morphScale: visRng.rangeF64(0.45, 1.05),
          ringSpeed: visRng.rangeF64(0.55, 1.75),
          fireScale: visRng.rangeF64(1.1, 1.55),
          colorShift: visRng.rangeF64(0.75, 1.35),
          raySides: built.raySides,
        };

  const gem: GeneratedGem = {
    pubkey,
    pubkeyHex: toHex32(pubkey),
    futhark64: pubkeyToRuneString(pubkey),
    cut,
    palette,
    visual,
    outerMesh: built.coreMesh,
    crystalPlanes: built.corePlanes,
    coreIsSphere: built.coreIsSphere,
    coreSphereRadius: built.coreSphereRadius,
    floatingShards: built.floatingShards,
    engraving,
  };

  if (fullGemCache.size > 16) {
    const firstKey = fullGemCache.keys().next().value;
    if (firstKey !== undefined) fullGemCache.delete(firstKey);
  }
  fullGemCache.set(cacheKey, gem);
  return gem;
}
