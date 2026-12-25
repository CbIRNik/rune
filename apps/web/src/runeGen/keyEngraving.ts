/**
 * Exact 1:1 TypeScript port of `rune-gen/src/key_engraving.rs`:
 * 5 disjoint morphing Möbius astrolabe rings encoding all 64 Elder Futhark nibbles (= 256 bits)
 * + key-derived 3D Bindrune + sacred frame + central faceted heart crystal.
 */

import { InnerChamber, TriMesh, v3, vAdd, vCross, vLen, vNorm, vScale, vSub, Vec3 } from './gemMesh';
import { SeedRng, sha256, utf8Bytes } from './hash';

export type RuneStroke2D = [[number, number], [number, number]];

export const RUNE_CHARS = [
  'ᚠ', 'ᚢ', 'ᚦ', 'ᚨ', 'ᚱ', 'ᚲ', 'ᚷ', 'ᚹ', 'ᚺ', 'ᚾ', 'ᛁ', 'ᛃ', 'ᛇ', 'ᛉ', 'ᛏ', 'ᛟ',
] as const;

export function encodePubkeyNibbles(pubkey: Uint8Array): Uint8Array {
  const out = new Uint8Array(64);
  for (let i = 0; i < 32; i += 1) {
    out[i * 2] = (pubkey[i] >> 4) & 0x0f;
    out[i * 2 + 1] = pubkey[i] & 0x0f;
  }
  return out;
}

export function pubkeyToRuneString(pubkey: Uint8Array): string {
  const nibs = encodePubkeyNibbles(pubkey);
  let out = '';
  for (let i = 0; i < 64; i += 1) out += RUNE_CHARS[nibs[i]];
  return out;
}

const NIBBLE_STROKES: RuneStroke2D[][] = [
  [[[-0.4, -0.9], [-0.4, 0.9]], [[-0.4, 0.1], [0.55, 0.85]], [[-0.4, -0.35], [0.45, 0.25]]],
  [[[-0.5, -0.9], [-0.5, 0.9]], [[-0.5, 0.9], [0.45, 0.35]], [[0.45, 0.35], [0.5, -0.9]]],
  [[[-0.35, -0.9], [-0.35, 0.9]], [[-0.35, 0.45], [0.55, 0.0]], [[0.55, 0.0], [-0.35, -0.45]]],
  [[[-0.4, -0.9], [-0.4, 0.9]], [[-0.4, 0.85], [0.55, 0.25]], [[-0.4, 0.25], [0.55, -0.35]]],
  [[[-0.4, -0.9], [-0.4, 0.9]], [[-0.4, 0.9], [0.5, 0.42]], [[0.5, 0.42], [-0.4, -0.05]], [[-0.4, -0.05], [0.55, -0.9]]],
  [[[0.45, 0.85], [-0.5, 0.0]], [[-0.5, 0.0], [0.45, -0.85]]],
  [[[-0.55, -0.85], [0.55, 0.85]], [[0.55, -0.85], [-0.55, 0.85]]],
  [[[-0.4, -0.9], [-0.4, 0.9]], [[-0.4, 0.9], [0.5, 0.35]], [[0.5, 0.35], [-0.4, -0.15]]],
  [[[-0.5, -0.9], [-0.5, 0.9]], [[0.5, -0.9], [0.5, 0.9]], [[-0.5, 0.4], [0.5, -0.4]]],
  [[[0.0, -0.9], [0.0, 0.9]], [[-0.55, 0.45], [0.55, -0.45]]],
  [[[0.0, -0.9], [0.0, 0.9]], [[-0.35, 0.9], [0.35, 0.9]], [[-0.35, -0.9], [0.35, -0.9]]],
  [[[-0.15, 0.85], [0.45, 0.3]], [[0.45, 0.3], [-0.15, -0.15]], [[0.15, 0.15], [-0.45, -0.3]], [[-0.45, -0.3], [0.15, -0.85]]],
  [[[0.0, -0.9], [0.0, 0.9]], [[0.0, 0.9], [0.5, 0.45]], [[0.0, -0.9], [-0.5, -0.45]]],
  [[[0.0, -0.9], [0.0, 0.9]], [[0.0, 0.2], [-0.55, 0.88]], [[0.0, 0.2], [0.55, 0.88]]],
  [[[0.0, -0.9], [0.0, 0.9]], [[0.0, 0.9], [-0.55, 0.35]], [[0.0, 0.9], [0.55, 0.35]]],
  [[[0.0, 0.9], [0.52, 0.35]], [[0.52, 0.35], [-0.48, -0.85]], [[0.0, 0.9], [-0.52, 0.35]], [[-0.52, 0.35], [0.48, -0.85]]],
];

export interface RingMotion {
  axis: [number, number, number];
  speed: number;
  initialTilt: [number, number, number];
  tumbleFreq: [number, number, number];
  tumblePhase: [number, number, number];
  sizeMorph: [number, number, number];
  ovalMorph: [number, number, number];
  mobiusMorph: [number, number, number];
  hueShiftSpeed: number;
}

export interface GyroRuneRing {
  name: string;
  bandMesh: TriMesh;
  inlayMesh: TriMesh;
  runesMesh: TriMesh;
  radius: number;
  halfHeight: number;
  motion: RingMotion;
}

export interface InternalEngraving {
  rings: [GyroRuneRing, GyroRuneRing, GyroRuneRing, GyroRuneRing, GyroRuneRing];
  coreSigilMesh: TriMesh;
  heartCoreMesh: TriMesh;
}

type RingOrnamentStyle = 'celestial' | 'chevron' | 'starlight';

const TAU = Math.PI * 2;

function addThinEnamelRibbon(
  mesh: TriMesh,
  radius: number,
  halfH: number,
  halfThick: number,
  segs: number,
): void {
  const profile = (ang: number): [Vec3, Vec3, Vec3, Vec3] => {
    const s = Math.sin(ang);
    const c = Math.cos(ang);
    const ro = radius + halfThick;
    const ri = radius - halfThick;
    return [
      v3(c * ro, halfH, s * ro),
      v3(c * ro, -halfH, s * ro),
      v3(c * ri, -halfH, s * ri),
      v3(c * ri, halfH, s * ri),
    ];
  };
  for (let i = 0; i < segs; i += 1) {
    const a0 = (i * TAU) / segs;
    const a1 = ((i + 1) * TAU) / segs;
    const am = 0.5 * (a0 + a1);
    const center = v3(Math.cos(am) * radius, 0, Math.sin(am) * radius);
    const p0 = profile(a0);
    const p1 = profile(a1);
    for (let k = 0; k < 4; k += 1) {
      const kn = (k + 1) % 4;
      mesh.pushQuad(p0[k], p1[k], p1[kn], p0[kn], center);
    }
  }
}

function addContinuousBevelRing(
  mesh: TriMesh,
  radius: number,
  yCenter: number,
  halfH: number,
  halfR: number,
  segs: number,
): void {
  const profile = (ang: number): [Vec3, Vec3, Vec3, Vec3] => {
    const s = Math.sin(ang);
    const c = Math.cos(ang);
    const outR = radius + halfR;
    const inR = radius - halfR;
    return [
      v3(c * outR, yCenter, s * outR),
      v3(c * radius, yCenter + halfH, s * radius),
      v3(c * inR, yCenter, s * inR),
      v3(c * radius, yCenter - halfH, s * radius),
    ];
  };
  for (let i = 0; i < segs; i += 1) {
    const a0 = (i * TAU) / segs;
    const a1 = ((i + 1) * TAU) / segs;
    const am = 0.5 * (a0 + a1);
    const center = v3(Math.cos(am) * radius, yCenter, Math.sin(am) * radius);
    const p0 = profile(a0);
    const p1 = profile(a1);
    for (let k = 0; k < 4; k += 1) {
      const kn = (k + 1) % 4;
      mesh.pushQuad(p0[k], p1[k], p1[kn], p0[kn], center);
    }
  }
}

function buildOctaStar(
  center: Vec3,
  u: Vec3,
  v: Vec3,
  w: Vec3,
  su: number,
  sv: number,
  sw: number,
): TriMesh {
  const mesh = new TriMesh();
  const top = vAdd(center, vScale(v, sv));
  const bot = vSub(center, vScale(v, sv));
  const eq = [
    vAdd(center, vScale(u, su)),
    vAdd(center, vScale(w, sw)),
    vSub(center, vScale(u, su)),
    vSub(center, vScale(w, sw)),
  ];
  for (let i = 0; i < 4; i += 1) {
    const j = (i + 1) % 4;
    mesh.pushConvexPoly([top, eq[i], eq[j]], center);
    mesh.pushConvexPoly([bot, eq[j], eq[i]], center);
  }
  return mesh;
}

function add3dBeam(mesh: TriMesh, a: Vec3, b: Vec3, radius: number): void {
  const dir = vSub(b, a);
  const len = vLen(dir);
  if (len < 1e-5) return;
  const axis = vScale(dir, 1 / len);
  const refUp = Math.abs(axis.z) < 0.9 ? v3(0, 0, 1) : v3(0, 1, 0);
  const u = vScale(vNorm(vCross(axis, refUp)), radius);
  const v = vScale(vNorm(vCross(axis, u)), radius);

  const ringA = [vAdd(a, u), vAdd(a, v), vSub(a, u), vSub(a, v)];
  const ringB = [vAdd(b, u), vAdd(b, v), vSub(b, u), vSub(b, v)];
  const tipA = vSub(a, vScale(axis, radius * 1.15));
  const tipB = vAdd(b, vScale(axis, radius * 1.15));
  const center = vScale(vAdd(a, b), 0.5);

  for (let k = 0; k < 4; k += 1) {
    const kn = (k + 1) % 4;
    mesh.pushQuad(ringA[k], ringB[k], ringB[kn], ringA[kn], center);
    mesh.pushConvexPoly([tipA, ringA[kn], ringA[k]], center);
    mesh.pushConvexPoly([tipB, ringB[k], ringB[kn]], center);
  }
}

function buildOrnateRing(
  name: string,
  nibbles: Uint8Array,
  radius: number,
  halfHeight: number,
  railR: number,
  runeBeamR: number,
  style: RingOrnamentStyle,
  motion: RingMotion,
): GyroRuneRing {
  const bandMesh = new TriMesh();
  const inlayMesh = new TriMesh();
  const runesMesh = new TriMesh();
  const segs = 40;

  const inlayHalfH =
    style === 'celestial'
      ? halfHeight * 0.72
      : style === 'chevron'
        ? halfHeight * 0.58
        : halfHeight * 0.5;
  addThinEnamelRibbon(inlayMesh, radius, inlayHalfH, runeBeamR * 0.42, segs);

  addContinuousBevelRing(bandMesh, radius, halfHeight, railR, railR * 1.45, segs);
  addContinuousBevelRing(bandMesh, radius, -halfHeight, railR, railR * 1.45, segs);

  const fineR = railR * 0.56;
  const innerRimY = inlayHalfH + fineR * 0.9;
  addContinuousBevelRing(bandMesh, radius, innerRimY, fineR, fineR * 1.35, segs);
  addContinuousBevelRing(bandMesh, radius, -innerRimY, fineR, fineR * 1.35, segs);

  const up = v3(0, 1, 0);
  if (style === 'celestial') {
    for (let k = 0; k < 4; k += 1) {
      const ang = k * (Math.PI * 0.5);
      const nOut = v3(Math.cos(ang), 0, Math.sin(ang));
      const tang = v3(-Math.sin(ang), 0, Math.cos(ang));
      for (const signY of [1, -1]) {
        const pos = vAdd(vScale(nOut, radius + railR * 0.6), vScale(up, signY * halfHeight * 1.12));
        bandMesh.extend(
          buildOctaStar(pos, tang, up, nOut, halfHeight * 0.24, halfHeight * 0.36, railR * 1.85),
        );
      }
      bandMesh.extend(
        buildOctaStar(
          vScale(nOut, radius + railR * 0.8),
          tang,
          up,
          nOut,
          halfHeight * 0.16,
          halfHeight * 1.02,
          railR * 1.15,
        ),
      );
    }
    const count = nibbles.length;
    for (let i = 0; i < count; i += 1) {
      const ang = ((i + 0.5) * TAU) / count;
      const nOut = v3(Math.cos(ang), 0, Math.sin(ang));
      const tang = v3(-Math.sin(ang), 0, Math.cos(ang));
      for (const signY of [1, -1]) {
        const pipPos = vAdd(
          vScale(nOut, radius),
          vScale(up, signY * (inlayHalfH + halfHeight) * 0.5),
        );
        bandMesh.extend(
          buildOctaStar(pipPos, tang, up, nOut, railR * 1.05, railR * 1.15, railR * 1.1),
        );
      }
    }
  } else if (style === 'chevron') {
    const laceSegs = 32;
    for (const signY of [1, -1]) {
      for (let s = 0; s < laceSegs; s += 1) {
        const a0 = (s * TAU) / laceSegs;
        const a1 = ((s + 1) * TAU) / laceSegs;
        const y0 = signY * (s % 2 === 0 ? innerRimY : halfHeight);
        const y1 = signY * (s % 2 === 0 ? halfHeight : innerRimY);
        add3dBeam(
          bandMesh,
          v3(Math.cos(a0) * radius, y0, Math.sin(a0) * radius),
          v3(Math.cos(a1) * radius, y1, Math.sin(a1) * radius),
          fineR * 0.72,
        );
      }
    }
    for (let k = 0; k < 4; k += 1) {
      const ang = k * (Math.PI * 0.5) + Math.PI * 0.25;
      const nOut = v3(Math.cos(ang), 0, Math.sin(ang));
      const tang = v3(-Math.sin(ang), 0, Math.cos(ang));
      bandMesh.extend(
        buildOctaStar(
          vScale(nOut, radius + railR * 0.55),
          tang,
          up,
          nOut,
          halfHeight * 0.22,
          halfHeight * 1.16,
          railR * 1.55,
        ),
      );
    }
  } else {
    for (let k = 0; k < 10; k += 1) {
      const ang = (k * TAU) / 10;
      const nOut = v3(Math.cos(ang), 0, Math.sin(ang));
      const tang = v3(-Math.sin(ang), 0, Math.cos(ang));
      const scale = k % 2 === 0 ? 1.55 : 1.05;
      for (const signY of [1, -1]) {
        const pos = vAdd(
          vScale(nOut, radius + railR * 0.45),
          vScale(up, signY * halfHeight * 1.04),
        );
        bandMesh.extend(
          buildOctaStar(
            pos,
            tang,
            up,
            nOut,
            railR * 1.15 * scale,
            railR * 1.55 * scale,
            railR * 1.25 * scale,
          ),
        );
      }
    }
  }

  const count = nibbles.length;
  const glyphH = inlayHalfH * 0.78;
  const glyphW = ((TAU * radius) / count) * 0.26;

  for (let idx = 0; idx < count; idx += 1) {
    const nib = nibbles[idx];
    const ang = (idx * TAU) / count;
    const normalOut = v3(Math.cos(ang), 0, Math.sin(ang));
    const tangent = v3(-Math.sin(ang), 0, Math.cos(ang));
    const center = vScale(normalOut, radius);

    for (const [a, b] of NIBBLE_STROKES[nib & 0x0f]) {
      const pa = vAdd(vAdd(center, vScale(tangent, a[0] * glyphW)), vScale(up, a[1] * glyphH));
      const pb = vAdd(vAdd(center, vScale(tangent, b[0] * glyphW)), vScale(up, b[1] * glyphH));
      add3dBeam(runesMesh, pa, pb, runeBeamR);
    }

    if (idx === 0) {
      const anchor = vAdd(
        vScale(normalOut, radius + railR * 1.1),
        vScale(up, halfHeight * 1.32),
      );
      runesMesh.extend(
        buildOctaStar(
          anchor,
          tangent,
          up,
          normalOut,
          glyphH * 0.24,
          glyphH * 0.36,
          runeBeamR * 1.45,
        ),
      );
    }
  }

  return { name, bandMesh, inlayMesh, runesMesh, radius, halfHeight, motion };
}

export function buildMasterBindruneStrokes(
  pubkey: Uint8Array,
  digest: Uint8Array,
): [RuneStroke2D[], RuneStroke2D[]] {
  const s: RuneStroke2D[] = [];
  const frame: RuneStroke2D[] = [];

  const staveStyle = (digest[0] ^ pubkey[0]) & 0x03;
  const upperNib = ((digest[1] ^ pubkey[7]) >> 4) & 0x0f;
  const midNib = (digest[2] ^ pubkey[15]) & 0x0f;
  const lowerNib = ((digest[3] ^ pubkey[23]) >> 4) & 0x0f;
  const frameStyle = (digest[4] ^ pubkey[31]) % 6;
  const mt = ((digest[5] ^ pubkey[11]) & 1) === 0 ? 1 : -1;
  const mb = ((digest[5] ^ pubkey[19]) & 2) === 0 ? 1 : -1;
  const notchMask = digest[6] ^ pubkey[3];

  const w = 0.72;
  const wi = 0.44;
  const wm = 0.24;

  if (staveStyle === 0) {
    s.push([[0, -0.96], [0, 0.96]]);
  } else if (staveStyle === 1) {
    s.push([[-wm, -0.92], [-wm, 0.92]], [[wm, -0.92], [wm, 0.92]], [[-wm, 0], [wm, 0]]);
  } else if (staveStyle === 2) {
    s.push(
      [[0, 0.96], [0, 0.36]],
      [[0, -0.36], [0, -0.96]],
      [[0, 0.36], [0.34, 0]],
      [[0.34, 0], [0, -0.36]],
      [[0, -0.36], [-0.34, 0]],
      [[-0.34, 0], [0, 0.36]],
    );
  } else {
    s.push([[0, -0.96], [0, 0.96]], [[-0.54, -0.78], [0.54, 0.78]], [[0.54, -0.78], [-0.54, 0.78]]);
  }

  switch (upperNib) {
    case 0x0:
      s.push([[0, 0.26], [-w, 0.88]], [[0, 0.26], [w, 0.88]]);
      break;
    case 0x1:
      s.push(
        [[0, 0.96], [-w * 0.85, 0.44]],
        [[0, 0.96], [w * 0.85, 0.44]],
        [[0, 0.66], [-wi, 0.3]],
        [[0, 0.66], [wi, 0.3]],
      );
      break;
    case 0x2:
      s.push([[0, 0.48], [mt * w, 0.92]], [[0, 0.16], [mt * w * 0.86, 0.6]]);
      break;
    case 0x3:
      s.push([[0, 0.92], [mt * w, 0.56]], [[0, 0.58], [mt * w, 0.22]]);
      break;
    case 0x4:
      s.push(
        [[0, 0.96], [wi, 0.58]],
        [[wi, 0.58], [0, 0.22]],
        [[0, 0.22], [-wi, 0.58]],
        [[-wi, 0.58], [0, 0.96]],
      );
      break;
    case 0x5:
      s.push(
        [[0, 0.94], [mt * w * 0.9, 0.58]],
        [[mt * w * 0.9, 0.58], [0, 0.26]],
        [[0, 0.66], [-mt * wi, 0.9]],
      );
      break;
    case 0x6:
      s.push(
        [[-w * 0.78, 0.28], [-w * 0.78, 0.88]],
        [[w * 0.78, 0.28], [w * 0.78, 0.88]],
        [[-w * 0.78, 0.88], [0, 0.42]],
        [[w * 0.78, 0.88], [0, 0.42]],
      );
      break;
    case 0x7:
      s.push(
        [[0, 0.38], [-w * 0.9, 0.62]],
        [[-w * 0.9, 0.62], [-wi * 0.7, 0.94]],
        [[0, 0.38], [w * 0.9, 0.62]],
        [[w * 0.9, 0.62], [wi * 0.7, 0.94]],
      );
      break;
    case 0x8:
      s.push(
        [[0, 0.94], [mt * wi * 1.15, 0.66]],
        [[mt * wi * 1.15, 0.66], [0, 0.42]],
        [[0, 0.42], [mt * w * 0.95, 0.14]],
      );
      break;
    case 0x9:
      s.push(
        [[-w * 0.85, 0.78], [w * 0.85, 0.78]],
        [[-w * 0.85, 0.78], [-w * 0.55, 0.46]],
        [[w * 0.85, 0.78], [w * 0.55, 0.46]],
      );
      break;
    case 0xa:
      s.push(
        [[mt * w * 0.85, 0.9], [-mt * wi * 0.6, 0.56]],
        [[-mt * wi * 0.6, 0.56], [mt * w * 0.85, 0.24]],
      );
      break;
    case 0xb:
      s.push(
        [[-wi, 0.86], [-w * 0.82, 0.62]],
        [[-w * 0.82, 0.62], [-w * 0.82, 0.28]],
        [[wi, 0.86], [w * 0.82, 0.62]],
        [[w * 0.82, 0.62], [w * 0.82, 0.28]],
      );
      break;
    case 0xc:
      s.push(
        [[0, 0.94], [mt * w * 0.88, 0.52]],
        [[mt * w * 0.88, 0.52], [mt * wi * 0.7, 0.24]],
        [[0, 0.72], [-mt * wi, 0.46]],
      );
      break;
    case 0xd:
      s.push(
        [[0, 0.44], [-w * 0.92, 0.82]],
        [[0, 0.44], [w * 0.92, 0.82]],
        [[-wi * 0.9, 0.66], [wi * 0.9, 0.66]],
      );
      break;
    case 0xe:
      s.push(
        [[0, 0.96], [wi * 0.75, 0.72]],
        [[wi * 0.75, 0.72], [0, 0.48]],
        [[0, 0.48], [-wi * 0.75, 0.72]],
        [[-wi * 0.75, 0.72], [0, 0.96]],
        [[-w * 0.82, 0.48], [w * 0.82, 0.48]],
      );
      break;
    default:
      s.push(
        [[-mt * wi, 0.92], [mt * w * 0.82, 0.62]],
        [[mt * w * 0.82, 0.62], [-mt * w * 0.65, 0.34]],
      );
  }

  switch (midNib) {
    case 0x0:
      s.push([[0, 0.34], [wi, 0]], [[wi, 0], [0, -0.34]], [[0, -0.34], [-wi, 0]], [[-wi, 0], [0, 0.34]]);
      break;
    case 0x1:
      s.push(
        [[-w * 0.78, 0.32], [w * 0.78, -0.32]],
        [[-w * 0.78, -0.32], [w * 0.78, 0.32]],
        [[-w * 0.78, 0.32], [-w * 0.78, -0.32]],
        [[w * 0.78, 0.32], [w * 0.78, -0.32]],
      );
      break;
    case 0x2:
      s.push([[-w * 0.88, mt * 0.34], [w * 0.88, -mt * 0.34]], [[-wi * 0.7, -mt * 0.16], [wi * 0.7, mt * 0.16]]);
      break;
    case 0x3:
      s.push(
        [[0, 0.36], [mt * w * 0.84, 0.18]],
        [[mt * w * 0.84, 0.18], [0, 0]],
        [[0, 0], [mt * w * 0.84, -0.18]],
        [[mt * w * 0.84, -0.18], [0, -0.36]],
      );
      break;
    case 0x4:
      s.push([[-w * 0.75, 0.3], [w * 0.75, -0.3]], [[w * 0.75, 0.3], [-w * 0.75, -0.3]]);
      break;
    case 0x5:
      s.push(
        [[-wi * 0.4, 0.34], [-w * 0.86, 0]],
        [[-w * 0.86, 0], [-wi * 0.4, -0.34]],
        [[wi * 0.4, 0.34], [w * 0.86, 0]],
        [[w * 0.86, 0], [wi * 0.4, -0.34]],
      );
      break;
    case 0x6:
      s.push([[-w * 0.86, 0.18], [w * 0.86, 0.18]], [[-w * 0.86, -0.18], [w * 0.86, -0.18]]);
      break;
    case 0x7: {
      const rx = w * 0.72;
      const ry = 0.32;
      s.push(
        [[0, ry], [rx, ry * 0.5]],
        [[rx, ry * 0.5], [rx, -ry * 0.5]],
        [[rx, -ry * 0.5], [0, -ry]],
        [[0, -ry], [-rx, -ry * 0.5]],
        [[-rx, -ry * 0.5], [-rx, ry * 0.5]],
        [[-rx, ry * 0.5], [0, ry]],
      );
      break;
    }
    case 0x8:
      s.push(
        [[0, 0.34], [mt * w * 0.92, 0]],
        [[mt * w * 0.92, 0], [0, -0.34]],
        [[-mt * wi, 0.18], [-mt * wi, -0.18]],
      );
      break;
    case 0x9:
      s.push(
        [[-w * 0.68, 0.34], [-w * 0.68, -0.34]],
        [[w * 0.68, 0.34], [w * 0.68, -0.34]],
        [[-w * 0.68, mt * 0.22], [w * 0.68, -mt * 0.22]],
      );
      break;
    case 0xa:
      s.push(
        [[-w * 0.95, 0], [w * 0.95, 0]],
        [[-wi * 0.8, 0.26], [-w * 0.95, 0]],
        [[-wi * 0.8, -0.26], [-w * 0.95, 0]],
        [[wi * 0.8, 0.26], [w * 0.95, 0]],
        [[wi * 0.8, -0.26], [w * 0.95, 0]],
      );
      break;
    case 0xb:
      s.push(
        [[0, 0.38], [w * 0.76, 0]],
        [[w * 0.76, 0], [0, -0.38]],
        [[0, -0.38], [-w * 0.76, 0]],
        [[-w * 0.76, 0], [0, 0.38]],
        [[-wi, 0], [wi, 0]],
      );
      break;
    case 0xc:
      s.push(
        [[-mt * w * 0.78, 0.28], [mt * w * 0.78, 0.28]],
        [[mt * w * 0.78, 0.28], [-mt * w * 0.78, -0.28]],
        [[-mt * w * 0.78, -0.28], [mt * w * 0.78, -0.28]],
      );
      break;
    case 0xd:
      s.push(
        [[-w * 0.82, 0.28], [0, 0.06]],
        [[0, 0.06], [w * 0.82, 0.28]],
        [[-w * 0.82, -0.28], [0, -0.06]],
        [[0, -0.06], [w * 0.82, -0.28]],
      );
      break;
    case 0xe:
      s.push([[-wi, 0.28], [wi, 0.28]], [[wi, 0.28], [wi, -0.28]], [[wi, -0.28], [-wi, -0.28]], [[-wi, -0.28], [-wi, 0.28]]);
      break;
    default:
      s.push(
        [[-w * 0.86, 0.16], [0, 0.34]],
        [[0, 0.34], [w * 0.86, 0.16]],
        [[-w * 0.86, -0.16], [0, -0.34]],
        [[0, -0.34], [w * 0.86, -0.16]],
      );
  }

  switch (lowerNib) {
    case 0x0:
      s.push([[0, -0.26], [-w, -0.88]], [[0, -0.26], [w, -0.88]]);
      break;
    case 0x1:
      s.push([[0, -0.96], [-w * 0.84, -0.46]], [[0, -0.96], [w * 0.84, -0.46]]);
      break;
    case 0x2:
      s.push(
        [[0, -0.28], [wi, -0.62]],
        [[wi, -0.62], [0, -0.96]],
        [[0, -0.96], [-wi, -0.62]],
        [[-wi, -0.62], [0, -0.28]],
      );
      break;
    case 0x3:
      s.push([[0, -0.22], [mb * w, -0.68]], [[0, -0.52], [mb * wi * 1.15, -0.92]]);
      break;
    case 0x4:
      s.push([[-wi * 0.85, -0.34], [w * 0.82, -0.92]], [[wi * 0.85, -0.34], [-w * 0.82, -0.92]]);
      break;
    case 0x5:
      s.push(
        [[0, -0.94], [-w * 0.78, -0.68]],
        [[-w * 0.78, -0.68], [-w * 0.56, -0.42]],
        [[0, -0.94], [w * 0.78, -0.68]],
        [[w * 0.78, -0.68], [w * 0.56, -0.42]],
      );
      break;
    case 0x6:
      s.push([[-w * 0.84, -0.64], [w * 0.84, -0.64]], [[-wi, -0.88], [wi, -0.88]]);
      break;
    case 0x7:
      s.push([[0, -0.94], [mb * w * 0.88, -0.54]], [[0, -0.42], [-mb * wi, -0.78]]);
      break;
    case 0x8:
      s.push(
        [[-w * 0.76, -0.32], [-w * 0.76, -0.88]],
        [[w * 0.76, -0.32], [w * 0.76, -0.88]],
        [[-w * 0.76, -0.88], [0, -0.46]],
        [[w * 0.76, -0.88], [0, -0.46]],
      );
      break;
    case 0x9:
      s.push(
        [[-wi * 0.9, -0.36], [-wi * 0.9, -0.92]],
        [[wi * 0.9, -0.36], [wi * 0.9, -0.92]],
        [[-wi * 0.9, -0.64], [wi * 0.9, -0.64]],
      );
      break;
    case 0xa:
      s.push(
        [[0, -0.32], [mb * wi * 1.15, -0.58]],
        [[mb * wi * 1.15, -0.58], [0, -0.88]],
        [[0, -0.56], [-mb * w * 0.8, -0.9]],
      );
      break;
    case 0xb:
      s.push(
        [[0, -0.32], [-w * 0.86, -0.86]],
        [[0, -0.32], [w * 0.86, -0.86]],
        [[-w * 0.86, -0.86], [w * 0.86, -0.86]],
      );
      break;
    case 0xc:
      s.push([[0, -0.92], [-mb * w * 0.82, -0.5]], [[-mb * w * 0.82, -0.5], [-mb * wi * 0.65, -0.26]]);
      break;
    case 0xd:
      s.push(
        [[0, -0.42], [-w * 0.9, -0.84]],
        [[0, -0.42], [w * 0.9, -0.84]],
        [[-wi * 0.85, -0.68], [wi * 0.85, -0.68]],
      );
      break;
    case 0xe:
      s.push(
        [[-w * 0.78, -0.42], [-wi * 0.7, -0.88]],
        [[w * 0.78, -0.42], [wi * 0.7, -0.88]],
        [[-wi * 0.7, -0.88], [wi * 0.7, -0.88]],
      );
      break;
    default:
      s.push(
        [[-mb * w * 0.72, -0.38], [mb * w * 0.72, -0.64]],
        [[mb * w * 0.72, -0.64], [-mb * wi * 0.85, -0.94]],
      );
  }

  for (let bit = 0; bit < 4; bit += 1) {
    if ((notchMask & (1 << bit)) !== 0) {
      const y = -0.72 + bit * 0.48;
      const side = (digest[7 + bit] & 1) === 0 ? 1 : -1;
      const len = 0.22 + (digest[11 + bit] & 0x07) * 0.035;
      const dy = (digest[15 + bit] & 1) === 0 ? 0.11 : -0.11;
      s.push([[0, y], [side * len, y + dy]]);
    }
  }

  if (frameStyle === 0) {
    const pts: [number, number][] = [[0, 1.15], [0.76, 0], [0, -1.15], [-0.76, 0]];
    for (let k = 0; k < 4; k += 1) frame.push([pts[k], pts[(k + 1) % 4]]);
  } else if (frameStyle === 1) {
    const pts: [number, number][] = [
      [0, 1.14], [0.74, 0.56], [0.74, -0.56], [0, -1.14], [-0.74, -0.56], [-0.74, 0.56],
    ];
    for (let k = 0; k < 6; k += 1) frame.push([pts[k], pts[(k + 1) % 6]]);
  } else if (frameStyle === 2) {
    const dPts: [number, number][] = [[0, 1.14], [0.76, 0], [0, -1.14], [-0.76, 0]];
    const rPts: [number, number][] = [[-0.64, 0.72], [0.64, 0.72], [0.64, -0.72], [-0.64, -0.72]];
    for (let k = 0; k < 4; k += 1) {
      frame.push([dPts[k], dPts[(k + 1) % 4]], [rPts[k], rPts[(k + 1) % 4]]);
    }
  } else if (frameStyle === 3) {
    for (const signX of [-1, 1]) {
      const arc: [number, number][] = [
        [signX * 0.44, 0.96],
        [signX * 0.78, 0.48],
        [signX * 0.86, 0],
        [signX * 0.78, -0.48],
        [signX * 0.44, -0.96],
      ];
      for (let k = 0; k < 4; k += 1) frame.push([arc[k], arc[k + 1]]);
    }
  } else if (frameStyle === 4) {
    const dir = (digest[20] & 1) === 0 ? 1 : -1;
    const tri: [number, number][] = [[0, dir * 1.16], [0.86, -dir * 0.84], [-0.86, -dir * 0.84]];
    for (let k = 0; k < 3; k += 1) frame.push([tri[k], tri[(k + 1) % 3]]);
  } else {
    for (const [sx, sy] of [[-1, 1], [1, 1], [1, -1], [-1, -1]]) {
      frame.push([[sx * 0.76, sy * 0.56], [sx * 0.76, sy * 0.92]], [[sx * 0.76, sy * 0.92], [sx * 0.42, sy * 0.92]]);
    }
  }

  return [s, frame];
}

function buildKeyHeartCrystal(digest: Uint8Array, coreScale: number): TriMesh {
  const origin = v3(0, 0, 0);
  const ux = v3(1, 0, 0);
  const uy = v3(0, 1, 0);
  const uz = v3(0, 0, 1);
  const kind = digest[24] & 0x03;
  if (kind === 0) {
    return buildOctaStar(origin, ux, uy, uz, coreScale * 0.16, coreScale * 0.3, coreScale * 0.16);
  }
  if (kind === 1) {
    const m = buildOctaStar(origin, ux, uy, uz, coreScale * 0.14, coreScale * 0.32, coreScale * 0.14);
    m.extend(buildOctaStar(origin, uy, ux, uz, coreScale * 0.12, coreScale * 0.26, coreScale * 0.12));
    return m;
  }
  if (kind === 2) {
    return buildOctaStar(origin, ux, uy, uz, coreScale * 0.22, coreScale * 0.24, coreScale * 0.22);
  }
  const s45 = Math.SQRT1_2;
  return buildOctaStar(
    origin,
    v3(s45, 0, s45),
    uy,
    v3(-s45, 0, s45),
    coreScale * 0.18,
    coreScale * 0.34,
    coreScale * 0.18,
  );
}

export function build3dEngraving(
  pubkey: Uint8Array,
  chamber: InnerChamber,
  rng: SeedRng,
): InternalEngraving {
  const nibbles = encodePubkeyNibbles(pubkey);
  const rMax = chamber.sphereRadius;

  const specs: Array<{
    name: string;
    lo: number;
    hi: number;
    rad: number;
    hhRatio: number;
    railR: number;
    runeR: number;
    style: RingOrnamentStyle;
    baseSpd: number;
  }> = [
    { name: 'OuterRuneRing', lo: 0, hi: 16, rad: rMax * 1.0, hhRatio: 0.138, railR: 0.007, runeR: 0.0068, style: 'celestial', baseSpd: 0.34 },
    { name: 'UpperMidRuneRing', lo: 16, hi: 30, rad: rMax * 0.82, hhRatio: 0.144, railR: 0.0062, runeR: 0.0062, style: 'chevron', baseSpd: -0.44 },
    { name: 'MidRuneRing', lo: 30, hi: 42, rad: rMax * 0.65, hhRatio: 0.15, railR: 0.0056, runeR: 0.0056, style: 'starlight', baseSpd: 0.56 },
    { name: 'LowerMidRuneRing', lo: 42, hi: 54, rad: rMax * 0.5, hhRatio: 0.156, railR: 0.005, runeR: 0.005, style: 'chevron', baseSpd: -0.66 },
    { name: 'InnerRuneRing', lo: 54, hi: 64, rad: rMax * 0.36, hhRatio: 0.164, railR: 0.0044, runeR: 0.0044, style: 'starlight', baseSpd: 0.78 },
  ];

  const built: GyroRuneRing[] = specs.map((sp, idx) => {
    const sign = rng.chance(0.5) ? 1 : -1;
    const ax = vNorm(
      v3(rng.rangeF64(-0.9, 0.9), rng.rangeF64(-0.9, 0.9), rng.rangeF64(-0.9, 0.9)),
    );
    const motion: RingMotion = {
      axis: [ax.x, ax.y, ax.z],
      speed: sp.baseSpd * sign,
      initialTilt: [
        rng.rangeF64(-1.25, 1.25),
        rng.rangeF64(-1.25, 1.25),
        rng.rangeF64(-1.1, 1.1),
      ],
      tumbleFreq: [
        rng.rangeF64(0.24, 0.54) * (idx % 2 === 0 ? 1 : -1),
        rng.rangeF64(0.3, 0.64) * (idx % 3 === 0 ? -1 : 1),
        rng.rangeF64(0.18, 0.46),
      ],
      tumblePhase: [rng.rangeF64(0, TAU), rng.rangeF64(0, TAU), rng.rangeF64(0, TAU)],
      sizeMorph: [rng.rangeF64(0.015, 0.025), rng.rangeF64(0.45, 0.75), rng.rangeF64(0, TAU)],
      ovalMorph: [rng.rangeF64(0.048, 0.064), rng.rangeF64(0.36, 0.68), rng.rangeF64(0, TAU)],
      mobiusMorph: [rng.rangeF64(0.58, 0.78), rng.rangeF64(0.3, 0.58), rng.rangeF64(0, TAU)],
      hueShiftSpeed: rng.rangeF64(0.16, 0.42) * (idx % 2 === 0 ? 1 : -1),
    };
    return buildOrnateRing(
      sp.name,
      nibbles.subarray(sp.lo, sp.hi),
      sp.rad,
      sp.rad * sp.hhRatio,
      sp.railR,
      sp.runeR,
      sp.style,
      motion,
    );
  });

  const coreScale = rMax * 0.275;
  const prefix = utf8Bytes('rune3d:center-bindrune:v2:');
  const sigilSeed = new Uint8Array(prefix.length + pubkey.length);
  sigilSeed.set(prefix, 0);
  sigilSeed.set(pubkey, prefix.length);
  const sigilDigest = sha256(sigilSeed);

  const [strokes, frameStrokes] = buildMasterBindruneStrokes(pubkey, sigilDigest);
  const coreSigilMesh = new TriMesh();
  for (const [a, b] of strokes) {
    add3dBeam(
      coreSigilMesh,
      v3(a[0] * coreScale * 0.78, a[1] * coreScale, 0),
      v3(b[0] * coreScale * 0.78, b[1] * coreScale, 0),
      0.0064,
    );
    add3dBeam(
      coreSigilMesh,
      v3(0, a[1] * coreScale * 0.9, a[0] * coreScale * 0.72),
      v3(0, b[1] * coreScale * 0.9, b[0] * coreScale * 0.72),
      0.0044,
    );
  }
  for (const [a, b] of frameStrokes) {
    add3dBeam(
      coreSigilMesh,
      v3(a[0] * coreScale, a[1] * coreScale, 0),
      v3(b[0] * coreScale, b[1] * coreScale, 0),
      0.0038,
    );
  }

  return {
    rings: built as [GyroRuneRing, GyroRuneRing, GyroRuneRing, GyroRuneRing, GyroRuneRing],
    coreSigilMesh,
    heartCoreMesh: buildKeyHeartCrystal(sigilDigest, coreScale),
  };
}
