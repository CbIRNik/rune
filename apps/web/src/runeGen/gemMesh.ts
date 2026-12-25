/**
 * Exact 1:1 TypeScript port of `rune-gen/src/gem_mesh.rs`:
 * 6 symmetrical 3D Solar Star crystal archetypes (regular Wulff polyhedra + smooth analytical
 * spheres surrounded by 26..42 strictly non-touching alternating BIG & SMALL faceted/spindle rays).
 */

import { SeedRng } from './hash';

export type GemCut =
  | 'solar32'
  | 'smooth_sun'
  | 'octa_sun'
  | 'smooth_octa'
  | 'radiant30'
  | 'supernova42';

export const ALL_CUTS: readonly GemCut[] = [
  'solar32',
  'smooth_sun',
  'octa_sun',
  'smooth_octa',
  'radiant30',
  'supernova42',
];

export interface Vec3 {
  x: number;
  y: number;
  z: number;
}

export function v3(x: number, y: number, z: number): Vec3 {
  return { x, y, z };
}
export function vAdd(a: Vec3, b: Vec3): Vec3 {
  return { x: a.x + b.x, y: a.y + b.y, z: a.z + b.z };
}
export function vSub(a: Vec3, b: Vec3): Vec3 {
  return { x: a.x - b.x, y: a.y - b.y, z: a.z - b.z };
}
export function vScale(a: Vec3, s: number): Vec3 {
  return { x: a.x * s, y: a.y * s, z: a.z * s };
}
export function vDot(a: Vec3, b: Vec3): number {
  return a.x * b.x + a.y * b.y + a.z * b.z;
}
export function vCross(a: Vec3, b: Vec3): Vec3 {
  return {
    x: a.y * b.z - a.z * b.y,
    y: a.z * b.x - a.x * b.z,
    z: a.x * b.y - a.y * b.x,
  };
}
export function vLen(a: Vec3): number {
  return Math.hypot(a.x, a.y, a.z);
}
export function vNorm(a: Vec3): Vec3 {
  const l = vLen(a);
  return l < 1e-6 ? v3(0, 0, 1) : vScale(a, 1 / l);
}

/** Flat-packed triangle mesh ready for immediate WebGL2 buffer upload. */
export class TriMesh {
  positions: number[] = [];
  normals: number[] = [];
  indices: number[] = [];

  pushTriRaw(a: Vec3, b: Vec3, c: Vec3, n: Vec3): void {
    const base = this.positions.length / 3;
    this.positions.push(a.x, a.y, a.z, b.x, b.y, b.z, c.x, c.y, c.z);
    this.normals.push(n.x, n.y, n.z, n.x, n.y, n.z, n.x, n.y, n.z);
    this.indices.push(base, base + 1, base + 2);
  }

  pushConvexPoly(verts: Vec3[], origin: Vec3): void {
    if (verts.length < 3) return;
    const ordered = verts.slice();
    let fc = v3(0, 0, 0);
    for (const v of ordered) fc = vAdd(fc, v);
    fc = vScale(fc, 1 / ordered.length);

    const nRaw = vCross(vSub(ordered[1], ordered[0]), vSub(ordered[2], ordered[0]));
    if (vDot(nRaw, vSub(fc, origin)) < 0) ordered.reverse();
    const normal = vNorm(vCross(vSub(ordered[1], ordered[0]), vSub(ordered[2], ordered[0])));

    const n = ordered.length;
    if (n === 3) {
      this.pushTriRaw(ordered[0], ordered[1], ordered[2], normal);
    } else {
      for (let i = 0; i < n; i += 1) {
        this.pushTriRaw(fc, ordered[i], ordered[(i + 1) % n], normal);
      }
    }
  }

  pushQuad(a: Vec3, b: Vec3, c: Vec3, d: Vec3, origin: Vec3): void {
    const fc = vScale(vAdd(vAdd(a, b), vAdd(c, d)), 0.25);
    const nRaw = vCross(vSub(b, a), vSub(c, a));
    const [v0, v1, v2, v3p] =
      vDot(nRaw, vSub(fc, origin)) < 0 ? [a, d, c, b] : [a, b, c, d];
    const n = vNorm(vCross(vSub(v1, v0), vSub(v2, v0)));
    const base = this.positions.length / 3;
    for (const v of [v0, v1, v2, v3p]) {
      this.positions.push(v.x, v.y, v.z);
      this.normals.push(n.x, n.y, n.z);
    }
    this.indices.push(base, base + 1, base + 2, base, base + 2, base + 3);
  }

  maxRadius(): number {
    let maxR = 0;
    for (let i = 0; i < this.positions.length; i += 3) {
      const r = Math.hypot(this.positions[i], this.positions[i + 1], this.positions[i + 2]);
      if (r > maxR) maxR = r;
    }
    return maxR;
  }

  extend(other: TriMesh): void {
    const offset = this.positions.length / 3;
    for (let i = 0; i < other.positions.length; i += 1) this.positions.push(other.positions[i]);
    for (let i = 0; i < other.normals.length; i += 1) this.normals.push(other.normals[i]);
    for (let i = 0; i < other.indices.length; i += 1) this.indices.push(other.indices[i] + offset);
  }
}

export interface CrystalShard {
  mesh: TriMesh;
  planes: [number, number, number, number][];
  anchor: [number, number, number];
  driftDir: [number, number, number];
  restEuler: [number, number, number];
  floatAnim: [number, number, number, number];
  isBig: boolean;
  inwardExtent: number;
}

export interface InnerChamber {
  sphereRadius: number;
}

export interface BuiltCrystal {
  coreMesh: TriMesh;
  corePlanes: [number, number, number, number][];
  coreIsSphere: boolean;
  coreSphereRadius: number;
  raySides: number;
  floatingShards: CrystalShard[];
  chamber: InnerChamber;
}

function eulerAlignYTo(dir: Vec3): [number, number, number] {
  const d = vNorm(dir);
  const rx = Math.asin(Math.max(-1, Math.min(1, d.z)));
  const rz = Math.atan2(-d.x, d.y);
  return [rx, 0, rz];
}

function icosahedronDirs(): Vec3[] {
  const phi = (1 + Math.sqrt(5)) * 0.5;
  const raw = [
    v3(0, 1, phi),
    v3(0, -1, phi),
    v3(0, 1, -phi),
    v3(0, -1, -phi),
    v3(1, phi, 0),
    v3(-1, phi, 0),
    v3(1, -phi, 0),
    v3(-1, -phi, 0),
    v3(phi, 0, 1),
    v3(-phi, 0, 1),
    v3(phi, 0, -1),
    v3(-phi, 0, -1),
  ];
  const tilt = Math.atan(1 / phi);
  const s = Math.sin(tilt);
  const c = Math.cos(tilt);
  return raw.map((v) => {
    const n = vNorm(v);
    return vNorm(v3(n.x, n.y * c + n.z * s, -n.y * s + n.z * c));
  });
}

function dodecahedronDirs(): Vec3[] {
  const verts = icosahedronDirs();
  const dirs: Vec3[] = [];
  for (let i = 0; i < verts.length; i += 1) {
    for (let j = i + 1; j < verts.length; j += 1) {
      if (vDot(verts[i], verts[j]) < 0.4) continue;
      for (let k = j + 1; k < verts.length; k += 1) {
        if (vDot(verts[i], verts[k]) > 0.4 && vDot(verts[j], verts[k]) > 0.4) {
          dirs.push(vNorm(vAdd(vAdd(verts[i], verts[j]), verts[k])));
        }
      }
    }
  }
  return dirs;
}

function icosaEdgeMidpointDirs(): Vec3[] {
  const verts = icosahedronDirs();
  const dirs: Vec3[] = [];
  for (let i = 0; i < verts.length; i += 1) {
    for (let j = i + 1; j < verts.length; j += 1) {
      if (vDot(verts[i], verts[j]) > 0.4) {
        dirs.push(vNorm(vAdd(verts[i], verts[j])));
      }
    }
  }
  return dirs;
}

function octa26BipartiteRays(): Array<[Vec3, boolean]> {
  const out: Array<[Vec3, boolean]> = [];
  for (const [x, y, z] of [
    [1, 0, 0],
    [-1, 0, 0],
    [0, 1, 0],
    [0, -1, 0],
    [0, 0, 1],
    [0, 0, -1],
  ]) {
    out.push([v3(x, y, z), true]);
  }
  for (const sx of [-1, 1]) {
    for (const sy of [-1, 1]) {
      for (const sz of [-1, 1]) {
        out.push([vNorm(v3(sx, sy, sz)), true]);
      }
    }
  }
  for (const s1 of [-1, 1]) {
    for (const s2 of [-1, 1]) {
      out.push([vNorm(v3(s1, s2, 0)), false]);
      out.push([vNorm(v3(s1, 0, s2)), false]);
      out.push([vNorm(v3(0, s1, s2)), false]);
    }
  }
  return out;
}

function multiTier30Rays(): Array<[Vec3, boolean]> {
  const out: Array<[Vec3, boolean]> = [
    [v3(0, 1, 0), true],
    [v3(0, -1, 0), true],
  ];
  for (let i = 0; i < 12; i += 1) {
    const a = (i * Math.PI * 2) / 12;
    out.push([v3(Math.cos(a), 0, Math.sin(a)), i % 2 === 0]);
  }
  const el = (44 * Math.PI) / 180;
  const sel = Math.sin(el);
  const cel = Math.cos(el);
  for (const signY of [1, -1]) {
    const phase = signY > 0 ? Math.PI / 8 : 0;
    for (let i = 0; i < 8; i += 1) {
      const a = phase + (i * Math.PI * 2) / 8;
      out.push([vNorm(v3(cel * Math.cos(a), signY * sel, cel * Math.sin(a))), i % 2 === 0]);
    }
  }
  return out;
}

function buildRegularOrb32(dIn: number) {
  const pl: Array<[Vec3, number]> = [];
  for (const dir of icosahedronDirs()) pl.push([dir, dIn * 1.02]);
  for (const dir of dodecahedronDirs()) pl.push([dir, dIn]);
  return buildWulffCrystal(pl);
}

function buildRegularOrb26(dIn: number) {
  const pl: Array<[Vec3, number]> = octa26BipartiteRays().map(([d]) => [d, dIn]);
  return buildWulffCrystal(pl);
}

function buildRegularIcosahedron(dIn: number) {
  const pl: Array<[Vec3, number]> = dodecahedronDirs().map((d) => [d, dIn]);
  return buildWulffCrystal(pl);
}

function buildSmoothSphere(radius: number, subdivs: number): TriMesh {
  const verts = icosahedronDirs();
  let tris: Array<[Vec3, Vec3, Vec3]> = [];
  for (let i = 0; i < verts.length; i += 1) {
    for (let j = i + 1; j < verts.length; j += 1) {
      if (vDot(verts[i], verts[j]) < 0.4) continue;
      for (let k = j + 1; k < verts.length; k += 1) {
        if (vDot(verts[i], verts[k]) > 0.4 && vDot(verts[j], verts[k]) > 0.4) {
          let tri: [Vec3, Vec3, Vec3] = [verts[i], verts[j], verts[k]];
          const n = vCross(vSub(tri[1], tri[0]), vSub(tri[2], tri[0]));
          const c = vAdd(vAdd(tri[0], tri[1]), tri[2]);
          if (vDot(n, c) < 0) tri = [tri[0], tri[2], tri[1]];
          tris.push(tri);
        }
      }
    }
  }
  for (let s = 0; s < subdivs; s += 1) {
    const next: Array<[Vec3, Vec3, Vec3]> = [];
    for (const [a, b, c] of tris) {
      const ab = vNorm(vAdd(a, b));
      const bc = vNorm(vAdd(b, c));
      const ca = vNorm(vAdd(c, a));
      next.push([a, ab, ca], [b, bc, ab], [c, ca, bc], [ab, bc, ca]);
    }
    tris = next;
  }
  const mesh = new TriMesh();
  for (const [a, b, c] of tris) {
    const base = mesh.positions.length / 3;
    for (const v of [a, b, c]) {
      mesh.positions.push(v.x * radius, v.y * radius, v.z * radius);
      mesh.normals.push(v.x, v.y, v.z);
    }
    mesh.indices.push(base, base + 1, base + 2);
  }
  return mesh;
}

function buildFacetedRayGeometry(
  sides: number,
  lenTip: number,
  lenBase: number,
  halfW: number,
): [TriMesh, [number, number, number, number][]] {
  const n = Math.max(5, Math.min(8, sides));
  const step = (Math.PI * 2) / n;
  const pl: Array<[Vec3, number]> = [];
  const rad = 1 / Math.max(0.05, halfW);

  for (let k = 0; k < n; k += 1) {
    const angUp = k * step;
    const nUpRaw = v3(Math.cos(angUp) * rad, 1 / Math.max(0.1, lenTip), Math.sin(angUp) * rad);
    const lenUp = vLen(nUpRaw);
    pl.push([vScale(nUpRaw, 1 / lenUp), 1 / lenUp]);

    const angLo = angUp + step * 0.5;
    const nLoRaw = v3(Math.cos(angLo) * rad, -1 / Math.max(0.06, lenBase), Math.sin(angLo) * rad);
    const lenLo = vLen(nLoRaw);
    pl.push([vScale(nLoRaw, 1 / lenLo), 1 / lenLo]);
  }
  const [mesh, planes] = buildWulffCrystal(pl);
  return [mesh, planes];
}

function buildSmoothRayGeometry(
  lenTip: number,
  lenBase: number,
  halfW: number,
): [TriMesh, [number, number, number, number][]] {
  const segs = 16;
  const step = (Math.PI * 2) / segs;
  const profile: Array<[number, number]> = [
    [-lenBase, 0],
    [-lenBase * 0.52, halfW * 0.78],
    [0, halfW],
    [lenTip * 0.28, halfW * 0.78],
    [lenTip * 0.64, halfW * 0.4],
    [lenTip, 0],
  ];

  const profSlope = (idx: number): [number, number] => {
    const i0 = Math.max(0, idx - 1);
    const i1 = Math.min(profile.length - 1, idx + 1);
    const dy = profile[i1][0] - profile[i0][0];
    const dr = profile[i1][1] - profile[i0][1];
    const l = Math.max(1e-5, Math.hypot(dy, dr));
    return [dy / l, -dr / l];
  };

  const mesh = new TriMesh();
  const ringVerts: Array<Array<[Vec3, Vec3]>> = profile.map(([y, r], pIdx) => {
    const [nr, ny] = profSlope(pIdx);
    const ring: Array<[Vec3, Vec3]> = [];
    for (let s = 0; s < segs; s += 1) {
      const a = s * step;
      const ca = Math.cos(a);
      const sa = Math.sin(a);
      const pos = v3(ca * r, y, sa * r);
      const nrm = r < 1e-5 ? v3(0, y >= 0 ? 1 : -1, 0) : vNorm(v3(ca * nr, ny, sa * nr));
      ring.push([pos, nrm]);
    }
    return ring;
  });

  const pushSmoothTri = (a: [Vec3, Vec3], b: [Vec3, Vec3], c: [Vec3, Vec3]) => {
    const faceN = vCross(vSub(b[0], a[0]), vSub(c[0], a[0]));
    const avgN = vAdd(vAdd(a[1], b[1]), c[1]);
    const verts = vDot(faceN, avgN) < 0 ? [a, c, b] : [a, b, c];
    const base = mesh.positions.length / 3;
    for (const [pos, nrm] of verts) {
      const nn = vNorm(nrm);
      mesh.positions.push(pos.x, pos.y, pos.z);
      mesh.normals.push(nn.x, nn.y, nn.z);
    }
    mesh.indices.push(base, base + 1, base + 2);
  };

  const botTip: [Vec3, Vec3] = [v3(0, -lenBase, 0), v3(0, -1, 0)];
  for (let s = 0; s < segs; s += 1) {
    const sn = (s + 1) % segs;
    pushSmoothTri(botTip, ringVerts[1][sn], ringVerts[1][s]);
  }
  for (let rIdx = 1; rIdx < 4; rIdx += 1) {
    for (let s = 0; s < segs; s += 1) {
      const sn = (s + 1) % segs;
      const a = ringVerts[rIdx][s];
      const b = ringVerts[rIdx][sn];
      const c = ringVerts[rIdx + 1][sn];
      const d = ringVerts[rIdx + 1][s];
      pushSmoothTri(a, b, c);
      pushSmoothTri(a, c, d);
    }
  }
  const topTip: [Vec3, Vec3] = [v3(0, lenTip, 0), v3(0, 1, 0)];
  for (let s = 0; s < segs; s += 1) {
    const sn = (s + 1) % segs;
    pushSmoothTri(ringVerts[4][s], ringVerts[4][sn], topTip);
  }

  const [, planes] = buildFacetedRayGeometry(8, lenTip, lenBase, halfW * 1.04);
  return [mesh, planes];
}

interface PolyFace {
  normal: Vec3;
  d: number;
  verts: Vec3[];
}

function dedupRing(pts: Vec3[], tol: number): Vec3[] {
  const tol2 = tol * tol;
  const out: Vec3[] = [];
  for (const p of pts) {
    if (out.length > 0) {
      const prev = out[out.length - 1];
      const d = vSub(p, prev);
      if (vDot(d, d) < tol2) continue;
    }
    out.push(p);
  }
  while (out.length >= 2) {
    const d = vSub(out[0], out[out.length - 1]);
    if (vDot(d, d) < tol2) out.pop();
    else break;
  }
  return out;
}

function dedupPoints(pts: Vec3[], tol: number): Vec3[] {
  const tol2 = tol * tol;
  const out: Vec3[] = [];
  for (const p of pts) {
    let dup = false;
    for (const q of out) {
      const d = vSub(p, q);
      if (vDot(d, d) < tol2) {
        dup = true;
        break;
      }
    }
    if (!dup) out.push(p);
  }
  return out;
}

function sortPolygonCcw(pts: Vec3[], normal: Vec3): Vec3[] {
  let c = v3(0, 0, 0);
  for (const p of pts) c = vAdd(c, p);
  c = vScale(c, 1 / pts.length);
  const refAxis = Math.abs(normal.y) < 0.9 ? v3(0, 1, 0) : v3(1, 0, 0);
  const u = vNorm(vCross(refAxis, normal));
  const v = vNorm(vCross(normal, u));
  return pts
    .map((p) => {
      const rel = vSub(p, c);
      return { ang: Math.atan2(vDot(rel, v), vDot(rel, u)), p };
    })
    .sort((a, b) => a.ang - b.ang)
    .map((x) => x.p);
}

function polygonArea(verts: Vec3[], normal: Vec3): number {
  if (verts.length < 3) return 0;
  let acc = v3(0, 0, 0);
  const p0 = verts[0];
  for (let i = 1; i < verts.length - 1; i += 1) {
    acc = vAdd(acc, vCross(vSub(verts[i], p0), vSub(verts[i + 1], p0)));
  }
  return 0.5 * Math.abs(vDot(acc, normal));
}

function buildWulffCrystal(
  rawPlanes: Array<[Vec3, number]>,
): [TriMesh, [number, number, number, number][], InnerChamber] {
  const s = 4.0;
  let faces: PolyFace[] = [
    { normal: v3(1, 0, 0), d: s, verts: [v3(s, -s, s), v3(s, -s, -s), v3(s, s, -s), v3(s, s, s)] },
    { normal: v3(-1, 0, 0), d: s, verts: [v3(-s, -s, -s), v3(-s, -s, s), v3(-s, s, s), v3(-s, s, -s)] },
    { normal: v3(0, 1, 0), d: s, verts: [v3(-s, s, s), v3(s, s, s), v3(s, s, -s), v3(-s, s, -s)] },
    { normal: v3(0, -1, 0), d: s, verts: [v3(-s, -s, -s), v3(s, -s, -s), v3(s, -s, s), v3(-s, -s, s)] },
    { normal: v3(0, 0, 1), d: s, verts: [v3(-s, -s, s), v3(s, -s, s), v3(s, s, s), v3(-s, s, s)] },
    { normal: v3(0, 0, -1), d: s, verts: [v3(s, -s, -s), v3(-s, -s, -s), v3(-s, s, -s), v3(s, s, -s)] },
  ];

  const EPS = 1e-5;
  for (const [nRaw, d] of rawPlanes) {
    const n = vNorm(nRaw);
    if (d <= 0.02) continue;

    const nextFaces: PolyFace[] = [];
    const cutPts: Vec3[] = [];
    let clippedAny = false;

    for (const face of faces) {
      const len = face.verts.length;
      if (len < 3) continue;
      const outVerts: Vec3[] = [];
      for (let i = 0; i < len; i += 1) {
        const a = face.verts[i];
        const b = face.verts[(i + 1) % len];
        const da = vDot(n, a) - d;
        const db = vDot(n, b) - d;
        const inA = da <= EPS;
        const inB = db <= EPS;
        if (!inA || !inB) clippedAny = true;
        if (inA) {
          outVerts.push(a);
          if (Math.abs(da) <= EPS) cutPts.push(a);
        }
        if (inA !== inB) {
          const denom = da - db;
          const t = Math.abs(denom) > 1e-8 ? Math.max(0, Math.min(1, da / denom)) : 0.5;
          const p = vAdd(a, vScale(vSub(b, a), t));
          outVerts.push(p);
          cutPts.push(p);
        }
      }
      const cleaned = dedupRing(outVerts, 1e-4);
      if (cleaned.length >= 3) {
        nextFaces.push({ normal: face.normal, d: face.d, verts: cleaned });
      }
    }

    if (clippedAny) {
      const uniqueCut = dedupPoints(cutPts, 1e-4);
      if (uniqueCut.length >= 3) {
        const sorted = sortPolygonCcw(uniqueCut, n);
        if (polygonArea(sorted, n) > 1e-6) {
          nextFaces.push({ normal: n, d, verts: sorted });
        }
      }
    }
    faces = nextFaces;
  }

  const mesh = new TriMesh();
  const activePlanes: [number, number, number, number][] = [];
  const origin = v3(0, 0, 0);
  let minD = Infinity;

  for (const face of faces) {
    if (face.verts.length < 3 || polygonArea(face.verts, face.normal) < 1e-5) continue;
    const n = vNorm(face.normal);
    activePlanes.push([n.x, n.y, n.z, face.d]);
    if (face.d < minD) minD = face.d;
    mesh.pushConvexPoly(face.verts, origin);
  }

  const safeR = Math.max(0.68, Math.min(0.76, minD * 0.8));
  return [mesh, activePlanes, { sphereRadius: safeR }];
}

export function buildGemMesh(cut: GemCut, rng: SeedRng): BuiltCrystal {
  const bigLen = rng.rangeF64(0.92, 1.04);
  const smallLen = bigLen * rng.rangeF64(0.41, 0.46);
  const bigW = rng.rangeF64(0.132, 0.148);
  const smallW = bigW * 0.66;

  const keyFacetSides = [5, 6, 7, 8][rng.rangeUsize(4)];

  let coreMesh: TriMesh;
  let corePlanes: [number, number, number, number][];
  let coreIsSphere = false;
  let coreSphereRadius = 0;
  let chamber: InnerChamber;
  let raySpecs: Array<[Vec3, boolean]> = [];
  let raySmooth = false;

  switch (cut) {
    case 'solar32': {
      [coreMesh, corePlanes, chamber] = buildRegularOrb32(0.92);
      for (const d of icosahedronDirs()) raySpecs.push([d, true]);
      for (const d of dodecahedronDirs()) raySpecs.push([d, false]);
      break;
    }
    case 'smooth_sun': {
      const r = 0.94;
      coreMesh = buildSmoothSphere(r, 2);
      corePlanes = [];
      coreIsSphere = true;
      coreSphereRadius = r;
      chamber = { sphereRadius: Math.max(0.68, Math.min(0.76, r * 0.8)) };
      for (const d of icosahedronDirs()) raySpecs.push([d, true]);
      for (const d of dodecahedronDirs()) raySpecs.push([d, false]);
      raySmooth = true;
      break;
    }
    case 'octa_sun': {
      [coreMesh, corePlanes, chamber] = buildRegularOrb26(0.92);
      raySpecs = octa26BipartiteRays();
      break;
    }
    case 'smooth_octa': {
      const r = 0.94;
      coreMesh = buildSmoothSphere(r, 2);
      corePlanes = [];
      coreIsSphere = true;
      coreSphereRadius = r;
      chamber = { sphereRadius: Math.max(0.68, Math.min(0.76, r * 0.8)) };
      raySpecs = octa26BipartiteRays();
      raySmooth = true;
      break;
    }
    case 'radiant30': {
      [coreMesh, corePlanes, chamber] = buildRegularIcosahedron(0.9);
      raySpecs = multiTier30Rays();
      break;
    }
    case 'supernova42': {
      [coreMesh, corePlanes, chamber] = buildRegularOrb32(0.92);
      for (const d of icosahedronDirs()) raySpecs.push([d, true]);
      for (const d of icosaEdgeMidpointDirs()) raySpecs.push([d, false]);
      raySmooth = rng.chance(0.25);
      break;
    }
  }

  const raySides = raySmooth ? 0 : keyFacetSides;
  const coreOuterR = Math.max(coreMesh.maxRadius(), coreSphereRadius);
  const bigBase = 0.15;
  const smallBase = 0.1;
  const gap = rng.rangeF64(0.16, 0.21);
  const breatheAmp = 0.036;
  const baseFreq = rng.rangeF64(1.05, 1.35);
  const waveMode = rng.rangeUsize(3);
  const widthScale = raySpecs.length >= 40 ? 0.86 : 1.0;

  const [bigMesh, bigPlanes] = raySmooth
    ? buildSmoothRayGeometry(bigLen, bigBase, bigW * widthScale)
    : buildFacetedRayGeometry(keyFacetSides, bigLen, bigBase, bigW * widthScale);
  const [smallMesh, smallPlanes] = raySmooth
    ? buildSmoothRayGeometry(smallLen, smallBase, smallW * widthScale)
    : buildFacetedRayGeometry(keyFacetSides, smallLen, smallBase, smallW * widthScale);

  const floatingShards: CrystalShard[] = raySpecs.map(([dir, isBig]) => {
    const d = vNorm(dir);
    const inwardExtent = isBig ? bigBase : smallBase;
    const anchorR = coreOuterR + gap + inwardExtent + breatheAmp;
    const phase =
      waveMode === 0
        ? (isBig ? 0 : Math.PI) + d.y * 0.65
        : waveMode === 1
          ? d.y * 2.4 + (isBig ? 0 : 1.2)
          : Math.atan2(d.z, d.x) + d.y * 1.4;
    const anchor = vScale(d, anchorR);
    return {
      mesh: isBig ? bigMesh : smallMesh,
      planes: isBig ? bigPlanes : smallPlanes,
      anchor: [anchor.x, anchor.y, anchor.z],
      driftDir: [d.x, d.y, d.z],
      restEuler: eulerAlignYTo(d),
      floatAnim: [breatheAmp, baseFreq, phase, 0],
      isBig,
      inwardExtent,
    };
  });

  return {
    coreMesh,
    corePlanes,
    coreIsSphere,
    coreSphereRadius,
    raySides,
    floatingShards,
    chamber,
  };
}
