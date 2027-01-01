import React, { useEffect, useMemo, useRef, useState } from 'react';
import {
  GeneratedGem,
  generateGem,
  GemCut,
  PaletteKind,
  TriMesh,
} from '../runeGen';

export interface CrystalOpticalOverrides {
  bright?: number;
  density?: number;
  xray?: number;
  ringGlow?: number;
  colorShift?: number;
  morphScale?: number;
  ringSpeed?: number;
  fireScale?: number;
  autoSpin?: boolean;
}

interface RuneCrystal3DProps {
  /** Deterministic account seed or 64-hex public key (same input as `rune-gen`). */
  seed: string;
  cut?: GemCut;
  palette?: PaletteKind;
  /** Optional pre-generated gem object (avoids recomputation if parent already generated it). */
  gem?: GeneratedGem;
  /** Optical & animation overrides (defaults to key-derived `gem.visual`). */
  overrides?: CrystalOpticalOverrides;
  /** Enable pointer drag orbit & wheel zoom. Default `true`. */
  interactive?: boolean;
  /** Initial camera distance (`9.5..12.0`). Default `10.6`. */
  cameraDistance?: number;
  /** Minimum zoom distance to prevent clipping floating shards. Default `8.4`. */
  minDistance?: number;
  /** Maximum zoom-out distance. Default `14.5`. */
  maxDistance?: number;
  /** Optional CSS class for sizing/framing. */
  className?: string;
  style?: React.CSSProperties;
  ariaLabel?: string;
}

// ============================================================================
// Minimal 4x4 Matrix Math (matching `rune-gen/src/viewer.rs`)
// ============================================================================

function mat4Perspective(fovy: number, aspect: number, near: number, far: number): Float32Array {
  const f = 1.0 / Math.tan(fovy * 0.5);
  const nf = 1.0 / (near - far);
  return new Float32Array([
    f / aspect, 0, 0, 0,
    0, f, 0, 0,
    0, 0, (far + near) * nf, -1,
    0, 0, 2 * far * near * nf, 0,
  ]);
}

function mat4Mul(a: Float32Array, b: Float32Array): Float32Array {
  const o = new Float32Array(16);
  for (let c = 0; c < 4; c += 1) {
    for (let r = 0; r < 4; r += 1) {
      o[c * 4 + r] =
        a[r] * b[c * 4] +
        a[4 + r] * b[c * 4 + 1] +
        a[8 + r] * b[c * 4 + 2] +
        a[12 + r] * b[c * 4 + 3];
    }
  }
  return o;
}

function mat4Translate(x: number, y: number, z: number): Float32Array {
  return new Float32Array([1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, x, y, z, 1]);
}
function mat4RotX(a: number): Float32Array {
  const c = Math.cos(a);
  const s = Math.sin(a);
  return new Float32Array([1, 0, 0, 0, 0, c, s, 0, 0, -s, c, 0, 0, 0, 0, 1]);
}
function mat4RotY(a: number): Float32Array {
  const c = Math.cos(a);
  const s = Math.sin(a);
  return new Float32Array([c, 0, -s, 0, 0, 1, 0, 0, s, 0, c, 0, 0, 0, 0, 1]);
}
function mat4RotZ(a: number): Float32Array {
  const c = Math.cos(a);
  const s = Math.sin(a);
  return new Float32Array([c, s, 0, 0, -s, c, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1]);
}
function mat4FromEulerXYZ(rx: number, ry: number, rz: number): Float32Array {
  return mat4Mul(mat4RotZ(rz), mat4Mul(mat4RotY(ry), mat4RotX(rx)));
}
function mat4FromAxisAngle(axis: [number, number, number], rad: number): Float32Array {
  let [x, y, z] = axis;
  const len = Math.hypot(x, y, z) || 1.0;
  x /= len;
  y /= len;
  z /= len;
  const c = Math.cos(rad);
  const s = Math.sin(rad);
  const t = 1.0 - c;
  return new Float32Array([
    t * x * x + c, t * x * y + s * z, t * x * z - s * y, 0,
    t * x * y - s * z, t * y * y + c, t * y * z + s * x, 0,
    t * x * z + s * y, t * y * z - s * x, t * z * z + c, 0,
    0, 0, 0, 1,
  ]);
}
function mat4TransformPoint(m: Float32Array, x: number, y: number, z: number): [number, number, number] {
  return [
    m[0] * x + m[4] * y + m[8] * z + m[12],
    m[1] * x + m[5] * y + m[9] * z + m[13],
    m[2] * x + m[6] * y + m[10] * z + m[14],
  ];
}
function mat3TransposeMulVec(m: Float32Array, x: number, y: number, z: number): [number, number, number] {
  return [
    m[0] * x + m[1] * y + m[2] * z,
    m[4] * x + m[5] * y + m[6] * z,
    m[8] * x + m[9] * y + m[10] * z,
  ];
}

function computeMeshMaxRadius(positions: ArrayLike<number>): number {
  let maxR2 = 0;
  for (let i = 0; i < positions.length; i += 3) {
    const x = positions[i];
    const y = positions[i + 1];
    const z = positions[i + 2];
    const r2 = x * x + y * y + z * z;
    if (r2 > maxR2) maxR2 = r2;
  }
  return Math.sqrt(maxR2);
}

function computeGemBoundingRadius(gem: GeneratedGem): number {
  let maxR = computeMeshMaxRadius(gem.outerMesh.positions);
  for (const sh of gem.floatingShards) {
    const anchorR = Math.hypot(sh.anchor[0], sh.anchor[1], sh.anchor[2]);
    const driftR = Math.abs(sh.floatAnim[0]) * Math.hypot(sh.driftDir[0], sh.driftDir[1], sh.driftDir[2]);
    const shardR = computeMeshMaxRadius(sh.mesh.positions);
    const total = anchorR + driftR + shardR;
    if (total > maxR) maxR = total;
  }
  return Math.max(1.1, maxR);
}

// ============================================================================
// GLSL ES 3.00 Shaders (Exact 1:1 port of `rune-gen/src/viewer.rs`)
// ============================================================================

const FSQ_VS = `#version 300 es
out vec2 vUv;
void main() {
  vec2 p = vec2((gl_VertexID << 1) & 2, gl_VertexID & 2);
  vUv = p;
  gl_Position = vec4(p * 2.0 - 1.0, 0.0, 1.0);
}`;

const BG_FS = `#version 300 es
precision highp float;
in vec2 vUv;
out vec4 fragColor;
uniform vec3 uEdgeDeep;
uniform vec3 uBodyTint;
uniform float uTime;
void main() {
  vec2 p = vUv * 2.0 - 1.0;
  float r = length(p);
  float aura = exp(-r * r * 4.4) * (0.10 + 0.015 * sin(uTime * 1.2));
  vec3 col = (uEdgeDeep * 0.18 + uBodyTint * 0.24) * aura;
  fragColor = vec4(col, 1.0);
}`;

const ENGRAVE_VS = `#version 300 es
layout(location=0) in vec3 aPos;
layout(location=1) in vec3 aNorm;
uniform mat4 uModel;
uniform mat4 uView;
uniform mat4 uProj;
uniform float uRingRadius;
uniform vec3 uSizeMorph;
uniform vec3 uOvalMorph;
uniform vec3 uMobiusMorph;
uniform float uMorphTime;
uniform float uMorphScale;
uniform int uIsRing;
out vec3 vViewNorm;
out vec3 vViewPos;
out vec3 vLocalPos;

void main() {
  vec3 pos = aPos;
  vec3 nrm = normalize(aNorm);
  vLocalPos = aPos;

  if (uIsRing == 1) {
    float rHoriz = max(length(aPos.xz), 1e-5);
    float theta = atan(aPos.z, aPos.x);
    vec2 radDir = aPos.xz / rHoriz;
    vec2 tanDir = vec2(-radDir.y, radDir.x);
    float dr = rHoriz - uRingRadius;
    float dy = aPos.y;

    float oAng = uMorphTime * 0.42 + uOvalMorph.z;
    float ecc = clamp(uMorphScale, 0.0, 1.15) * uOvalMorph.x * sin(uMorphTime * uOvalMorph.y + uOvalMorph.z);
    float ovalR = 1.0 + ecc * cos(2.0 * (theta - oAng));

    float mPhase = uMobiusMorph.z + uMorphTime * uMobiusMorph.y;
    float mBlend = clamp(uMorphScale, 0.0, 1.15) * uMobiusMorph.x * (0.50 + 0.50 * sin(uMorphTime * uMobiusMorph.y * 0.55 + uMobiusMorph.z));
    float tw = mBlend * sin(theta + mPhase);
    float ctw = cos(tw), stw = sin(tw);

    float dr2 = dr * ctw - dy * stw;
    float dy2 = dr * stw + dy * ctw;
    float waveY = uRingRadius * 0.075 * mBlend * sin(2.0 * theta + mPhase * 1.10);

    vec2 xz = radDir * (uRingRadius * ovalR + dr2);
    pos = vec3(xz.x, dy2 + waveY, xz.y);

    float nRad = dot(nrm.xz, radDir);
    float nTan = dot(nrm.xz, tanDir);
    float nY = nrm.y;
    float nRad2 = nRad * ctw - nY * stw;
    float nY2 = nRad * stw + nY * ctw;
    nrm = normalize(vec3(radDir * nRad2 + tanDir * nTan, nY2));

    float globalBreathe = 1.0 + 0.095 * clamp(uMorphScale, 0.0, 1.15) * sin(uMorphTime * 0.65);
    float localBreathe = 1.0 + clamp(uMorphScale, 0.0, 1.15) * uSizeMorph.x * sin(uMorphTime * uSizeMorph.y + uSizeMorph.z);
    pos *= globalBreathe * localBreathe;
  } else {
    float corePulse = 1.0 + 0.07 * clamp(uMorphScale, 0.0, 1.15) * sin(uMorphTime * 0.65);
    pos *= corePulse;
  }

  vec4 wp = uModel * vec4(pos, 1.0);
  vec4 vp = uView * wp;
  vViewPos = vp.xyz;
  vViewNorm = normalize(mat3(uView) * mat3(uModel) * nrm);
  gl_Position = uProj * vp;
}`;

const ENGRAVE_FS = `#version 300 es
precision highp float;
in vec3 vViewNorm;
in vec3 vViewPos;
in vec3 vLocalPos;
out vec4 fragColor;
uniform vec3 uColor;
uniform vec3 uHotCore;
uniform vec3 uStoneTint;
uniform float uIntensity;
uniform float uCamDist;
uniform float uDensity;
uniform float uHalfH;
uniform float uTime;
uniform float uHueShift;
uniform int uMode;

vec3 rotateHue(vec3 c, float a) {
  float cs = cos(a), sn = sin(a);
  vec3 k = vec3(0.57735027);
  return max(c * cs + cross(k, c) * sn + k * dot(k, c) * (1.0 - cs), vec3(0.0));
}

void main() {
  vec3 N = normalize(vViewNorm);
  vec3 V = normalize(-vViewPos);
  float facing = abs(dot(N, V));
  float angle = atan(vLocalPos.z, vLocalPos.x);
  vec3 ringCol = rotateHue(uColor, uHueShift);
  vec3 hotCol = uMode == 1 ? rotateHue(uHotCore, uHueShift) : uHotCore;

  float zRel = (-vViewPos.z) - uCamDist;
  float depthFrac = clamp((zRel + 0.90) / 1.80, 0.0, 1.0);
  float depthAtten = mix(1.0, mix(0.32, 0.78, 1.0 - uDensity), smoothstep(0.16, 0.92, depthFrac));

  vec3 L1 = normalize(vec3(-0.55, 0.72, 0.55));
  vec3 L2 = normalize(vec3(0.70, -0.32, 0.62));
  vec3 H1 = normalize(L1 + V);
  vec3 H2 = normalize(L2 + V);

  vec3 col;
  if (uMode == 2) {
    float yNorm = clamp(abs(vLocalPos.y) / max(uHalfH, 0.01), 0.0, 1.0);
    float ticks = smoothstep(0.84, 0.98, abs(sin(angle * 48.0))) * smoothstep(0.42, 0.85, yNorm);
    float innerEdge = smoothstep(0.76, 0.99, yNorm);
    float spec = pow(max(abs(dot(N, H1)), 0.0), 36.0) * 0.45 + pow(max(abs(dot(N, H2)), 0.0), 24.0) * 0.22;
    vec3 darkEnamel = vec3(0.010, 0.012, 0.022);
    col = darkEnamel * (0.60 + 0.40 * max(abs(dot(N, L1)), 0.0))
        + ringCol * (spec * 0.55 + ticks * 0.72 + innerEdge * 0.65)
        + hotCol * (ticks * 0.22);
    col *= (0.85 + 0.25 * uIntensity);
  } else if (uMode == 1) {
    float diff = 0.24 + 0.76 * max(abs(dot(N, L1)), 0.0);
    float spec1 = pow(max(abs(dot(N, H1)), 0.0), 56.0) * 1.95;
    float spec2 = pow(max(abs(dot(N, H2)), 0.0), 28.0) * 0.85;
    float rim = pow(1.0 - facing, 2.2);
    float sweep = pow(0.5 + 0.5 * sin(angle * 2.0 - uTime * 1.4), 5.0);
    col = ringCol * (0.48 * diff + 0.65 * rim + 0.28)
        + mix(ringCol, hotCol, 0.50) * (spec1 + spec2)
        + hotCol * (0.32 * sweep + 0.20 * rim);
    col *= uIntensity;
  } else {
    float shimmer = pow(0.5 + 0.5 * sin(angle * 2.0 - uTime * 2.1), 4.0);
    float coreGrad = smoothstep(0.28, 0.94, facing);
    vec3 runeTone = mix(ringCol * 1.25, mix(ringCol, hotCol, 0.30) * 1.45, coreGrad);
    col = runeTone * (1.10 + 0.48 * shimmer) * uIntensity;
  }

  col = mix(col * 0.58, col, depthAtten) * (0.55 + 0.45 * depthAtten);
  fragColor = vec4(col, clamp(0.84 + 0.16 * depthAtten, 0.0, 1.0));
}`;

const GEM_VS = `#version 300 es
layout(location=0) in vec3 aPos;
layout(location=1) in vec3 aNorm;
uniform mat4 uModel;
uniform mat4 uView;
uniform mat4 uProj;
out vec3 vLocalPos;
out vec3 vLocalNorm;
out vec3 vWorldPos;
void main() {
  vLocalPos = aPos;
  vLocalNorm = normalize(aNorm);
  vec4 wp = uModel * vec4(aPos, 1.0);
  vWorldPos = wp.xyz;
  gl_Position = uProj * uView * wp;
}`;

const GEM_FS = `#version 300 es
precision highp float;
in vec3 vLocalPos;
in vec3 vLocalNorm;
in vec3 vWorldPos;
out vec4 fragColor;

uniform sampler2D uInnerTex;
uniform vec4 uPlanes[48];
uniform int uPlaneCount;
uniform float uIsCore;
uniform float uIsSphere;
uniform float uSphereRadius;
uniform vec2 uResolution;
uniform mat4 uModel;
uniform vec3 uLocalCamPos;

uniform vec3 uBodyTint;
uniform vec3 uEdgeDeep;
uniform vec3 uInternalFire;
uniform vec3 uRingBounce;
uniform float uIor;
uniform float uDispersion;
uniform float uDensity;
uniform float uCrystalBright;
uniform float uShellOpacity;
uniform float uXray;
uniform float uFireScale;
uniform float uTime;

vec3 sampleOuterPolish(vec3 dirWorld) {
  vec3 d = normalize(dirWorld);
  vec3 env = vec3(0.015, 0.017, 0.025);
  float p1 = pow(max(dot(d, normalize(vec3(-0.48, 0.76, 0.44))), 0.0), 110.0) * 4.2;
  float p2 = pow(max(dot(d, normalize(vec3(0.74, 0.34, 0.58))), 0.0), 85.0) * 2.6;
  float p3 = pow(max(dot(d, normalize(vec3(0.22, -0.78, 0.58))), 0.0), 70.0) * 2.0;
  float p4 = pow(max(dot(d, normalize(vec3(-0.76, -0.26, 0.59))), 0.0), 95.0) * 2.2;
  float thinArc = exp(-pow((d.y - 0.52) * 14.0, 2.0)) * smoothstep(0.15, 0.85, d.z + 0.25) * 0.58;
  env += vec3(1.00, 0.99, 0.98) * (p1 + p4 + thinArc);
  env += vec3(0.90, 0.96, 1.05) * p2;
  env += vec3(1.05, 0.97, 0.90) * p3;
  return env;
}

vec3 sampleInternalGemHDRI(vec3 dirWorld) {
  vec3 d = normalize(dirWorld);
  float az = atan(d.x, d.z);
  float el = asin(clamp(d.y, -1.0, 1.0));
  vec3 env = vec3(0.032, 0.035, 0.044);

  float ribA = smoothstep(0.76, 0.95, abs(sin(az * 4.0 + el * 3.0))) * 1.10;
  float ribB = smoothstep(0.80, 0.96, abs(cos(az * 5.0 - el * 4.0))) * 1.00;
  float crownRing = smoothstep(0.64, 0.88, sin(el * 3.2)) * smoothstep(0.46, 0.82, abs(cos(az * 3.0 + 0.6))) * 1.35;
  float pavRing = smoothstep(0.56, 0.86, -sin(el * 2.8)) * smoothstep(0.48, 0.84, abs(sin(az * 3.5 - 0.4))) * 1.45;

  float s1 = pow(max(dot(d, normalize(vec3(-0.46, 0.78, 0.42))), 0.0), 50.0) * 5.4;
  float s2 = pow(max(dot(d, normalize(vec3(0.74, 0.36, 0.56))), 0.0), 44.0) * 4.6;
  float s3 = pow(max(dot(d, normalize(vec3(0.26, -0.78, 0.56))), 0.0), 40.0) * 4.8;
  float s4 = pow(max(dot(d, normalize(vec3(-0.76, -0.34, -0.55))), 0.0), 40.0) * 4.4;
  float s5 = pow(max(dot(d, normalize(vec3(0.10, 0.42, -0.90))), 0.0), 36.0) * 3.9;

  env += vec3(1.00, 0.99, 0.98) * (ribA + ribB + crownRing + pavRing + s1 + s3 + s5);
  env += vec3(0.86, 0.95, 1.06) * (s2 * 1.08 + ribB * 0.24);
  env += vec3(1.06, 0.98, 0.86) * (s4 * 1.08 + pavRing * 0.20);
  return env;
}

bool hitCrystalExit(vec3 ro, vec3 rd, out float tHit, out vec3 nHit) {
  if (uIsSphere > 0.5) {
    float b = dot(ro, rd);
    float c = dot(ro, ro) - uSphereRadius * uSphereRadius;
    float disc = max(b * b - c, 0.0);
    float t = -b + sqrt(disc);
    if (t > 1e-4) {
      tHit = t;
      nHit = normalize(ro + rd * t);
      return true;
    }
    return false;
  }
  tHit = 1e9;
  nHit = vec3(0.0, 0.0, 1.0);
  for (int i = 0; i < 48; i++) {
    if (i >= uPlaneCount) break;
    vec4 pl = uPlanes[i];
    float denom = dot(rd, pl.xyz);
    if (denom > 1e-5) {
      float t = (pl.w - dot(ro, pl.xyz)) / denom;
      if (t > 1e-4 && t < tHit) {
        tHit = t;
        nHit = pl.xyz;
      }
    }
  }
  return tHit < 1e6;
}

vec3 traceCrystalWavelength(vec3 pEntry, vec3 dEntry, float ior, vec3 sigma, float density, float minPath, int maxBounces) {
  vec3 p = pEntry;
  vec3 d = dEntry;
  vec3 accum = vec3(0.0);
  vec3 throughput = vec3(1.0);
  float f0 = pow((ior - 1.0) / (ior + 1.0), 2.0);

  for (int bounce = 0; bounce < 4; bounce++) {
    if (bounce >= maxBounces) break;
    float tMin;
    vec3 hitN;
    if (!hitCrystalExit(p, d, tMin, hitN)) break;

    vec3 pMid = p + d * (tMin * 0.5);
    float ringProx = exp(-dot(pMid, pMid) * 1.9);

    p += d * tMin;
    vec3 absorb = exp(-max(tMin, minPath) * sigma * (0.88 * density));
    throughput *= absorb;

    accum += throughput * uRingBounce * ringProx * (0.14 * (0.4 + 0.6 * density));

    vec3 nIn = -hitN;
    vec3 dExit = refract(d, nIn, ior);

    if (dot(dExit, dExit) < 0.001) {
      d = reflect(d, nIn);
      throughput *= 0.96;
    } else {
      float cosI = clamp(dot(-d, nIn), 0.0, 1.0);
      float cosT = clamp(dot(dExit, hitN), 0.0, 1.0);
      float F_int = f0 + (1.0 - f0) * pow(1.0 - min(cosI, cosT), 5.0);

      vec3 exitWorld = mat3(uModel) * dExit;
      vec3 env = sampleInternalGemHDRI(exitWorld);
      accum += throughput * (1.0 - F_int) * env;

      throughput *= F_int;
      d = reflect(d, nIn);
      if (max(throughput.r, max(throughput.g, throughput.b)) < 0.015) break;
    }
  }

  vec3 endWorld = mat3(uModel) * d;
  accum += throughput * (sampleInternalGemHDRI(endWorld) * 0.72 + uInternalFire * (0.18 * density));
  return accum;
}

void main() {
  vec2 uv = gl_FragCoord.xy / uResolution;
  vec3 P0 = vLocalPos;
  vec3 N = normalize(vLocalNorm);
  vec3 V = normalize(uLocalCamPos - P0);
  vec3 inc = -V;

  float ndotv = clamp(dot(N, V), 0.001, 1.0);
  float f0 = pow((uIor - 1.0) / (uIor + 1.0), 2.0);
  float F_outer = f0 + (1.0 - f0) * pow(1.0 - ndotv, 4.4);

  float maxC = max(uBodyTint.r, max(uBodyTint.g, uBodyTint.b));
  float isColored = smoothstep(0.012, 0.08, maxC);
  float peakTrans = mix(0.075, 0.88, isColored);
  vec3 normHue = mix(vec3(0.94, 0.96, 1.00), uBodyTint / max(maxC, 0.001), isColored);
  vec3 specTrans = clamp(normHue * peakTrans, vec3(0.012), vec3(0.92));
  vec3 sigma = -log(specTrans);
  float effDensity = mix(max(uDensity, 0.78), uDensity, isColored);

  float shardDensity = effDensity * (uIsCore > 0.5 ? 1.0 : 3.4);
  float minPath = uIsCore > 0.5 ? 0.0 : 0.34;

  float disp = uDispersion * 1.35 * uFireScale;
  vec3 dInG = refract(inc, N, 1.0 / uIor);
  vec3 dInR = refract(inc, N, 1.0 / max(1.15, uIor - disp));
  vec3 dInB = refract(inc, N, 1.0 / (uIor + disp));

  vec3 rayG = traceCrystalWavelength(P0, dInG, uIor, sigma, shardDensity, minPath, 4);
  vec3 rayR = traceCrystalWavelength(P0, dInR, max(1.15, uIor - disp), sigma, shardDensity, minPath, 2);
  vec3 rayB = traceCrystalWavelength(P0, dInB, uIor + disp, sigma, shardDensity, minPath, 2);
  vec3 internalFire = vec3(
    mix(rayG.r, rayR.r, 0.72),
    rayG.g,
    mix(rayG.b, rayB.b, 0.72)
  );
  float coreShade = mix(0.76, 0.58, isColored) * uCrystalBright;
  float rayShade = mix(0.58, 0.88, isColored) * (0.28 + 0.72 * uCrystalBright);
  internalFire *= (uIsCore > 0.5 ? (uIsSphere > 0.5 ? coreShade * 0.78 : coreShade) : rayShade);

  internalFire += uEdgeDeep * (0.26 * effDensity + 0.04) * (0.35 + 0.65 * uCrystalBright);

  vec3 R_world = mat3(uModel) * reflect(inc, N);
  vec3 outerSpec = sampleOuterPolish(R_world);

  vec3 nWorld = normalize(mat3(uModel) * N);
  vec3 insideCol = internalFire;
  float ringMask = 0.0;

  if (uIsCore > 0.5) {
    float centerWindow = smoothstep(0.08, 0.72, ndotv);
    vec3 smokedHeart = uEdgeDeep * (0.45 * uCrystalBright) + internalFire * 0.14;
    vec3 calmedFire = mix(internalFire * 0.82, smokedHeart, centerWindow * (0.88 * (1.0 - 0.25 * uXray)));

    vec2 refrRing = -nWorld.xy * (0.011 * (uIor - 1.0) * (1.0 - 0.55 * ndotv));
    vec2 dispRing = nWorld.xy * (0.0020 * uFireScale * (1.05 - ndotv));

    vec4 inCenter = texture(uInnerTex, clamp(uv + refrRing, 0.002, 0.998));
    vec3 inSharp = vec3(
      texture(uInnerTex, clamp(uv + refrRing + dispRing, 0.002, 0.998)).r,
      inCenter.g,
      texture(uInnerTex, clamp(uv + refrRing - dispRing, 0.002, 0.998)).b
    );
    float hStep = 0.0042;
    vec3 inHalo = (
      texture(uInnerTex, clamp(uv + refrRing + vec2(hStep, hStep), 0.002, 0.998)).rgb +
      texture(uInnerTex, clamp(uv + refrRing + vec2(-hStep, hStep), 0.002, 0.998)).rgb +
      texture(uInnerTex, clamp(uv + refrRing + vec2(hStep, -hStep), 0.002, 0.998)).rgb +
      texture(uInnerTex, clamp(uv + refrRing + vec2(-hStep, -hStep), 0.002, 0.998)).rgb
    ) * 0.25;

    float tFront = clamp(length(P0) - 0.62, 0.10, 0.85);
    vec3 T_front = exp(-tFront * sigma * (0.08 * effDensity));
    ringMask = clamp(inCenter.a, 0.0, 1.0);
    vec3 embeddedRings = (inSharp * 1.42 + inHalo * 0.36) * mix(vec3(1.0), T_front * 1.08, 0.10 * uDensity);

    insideCol = mix(calmedFire, calmedFire * 0.05 + embeddedRings, ringMask * 0.98)
              + inHalo * (1.0 - ringMask) * 0.44;
  } else {
    float distCore = length(vWorldPos);
    vec3 toCore = normalize(-vWorldPos + vec3(1e-4));
    float coreFace = pow(max(dot(nWorld, toCore), 0.0), 1.4);
    float coreProx = exp(-max(distCore - 0.85, 0.0) * 1.9);
    insideCol += mix(uInternalFire, uRingBounce, 0.55) * (0.20 * coreProx * (0.20 + 0.80 * coreFace));
  }

  vec3 rimHue = mix(uBodyTint * 1.30 + uInternalFire * 0.55, vec3(0.75, 0.82, 0.92), 1.0 - isColored);
  vec3 edgeKiss = rimHue * pow(1.0 - ndotv, 3.3) * ((0.22 + 0.56 * uCrystalBright) * (1.0 - 0.55 * uXray));
  float specWeight = uIsCore > 0.5
    ? (0.015 + 0.985 * pow(1.0 - ndotv, 3.2)) * (1.0 - 0.85 * ringMask) * (0.18 + 0.82 * uCrystalBright)
    : (0.12 + 0.88 * F_outer) * (0.45 + 0.55 * uCrystalBright);
  vec3 finalCol = insideCol * (1.0 - F_outer * 0.22) + outerSpec * specWeight * 0.76 + edgeKiss;

  float coreAlpha = mix(uShellOpacity, 0.06, uXray);
  float rayAlpha = mix(0.94, 0.26, uXray * uXray);
  float baseCrystalAlpha = uIsCore > 0.5 ? coreAlpha : rayAlpha;
  float stoneAlpha = clamp(baseCrystalAlpha + F_outer * 0.48 + ringMask, 0.0, 1.0);
  fragColor = vec4(finalCol, stoneAlpha);
}`;

const MOTE_VS = `#version 300 es
layout(location=0) in vec4 aMote;
uniform mat4 uView;
uniform mat4 uProj;
uniform float uTime;
out float vAlpha;
void main() {
  float t = uTime * 0.40 + aMote.w * 6.2831;
  vec3 pos = aMote.xyz + vec3(sin(t) * 0.14, cos(t * 0.8) * 0.16, sin(t * 0.6) * 0.14);
  vec4 vp = uView * vec4(pos, 1.0);
  gl_Position = uProj * vp;
  gl_PointSize = clamp(18.0 / max(-vp.z, 0.5), 1.8, 5.5) * (0.6 + 0.4 * sin(t * 2.1));
  vAlpha = 0.20 + 0.34 * (0.5 + 0.5 * sin(t * 2.1));
}`;

const MOTE_FS = `#version 300 es
precision highp float;
in float vAlpha;
out vec4 fragColor;
uniform vec3 uColor;
void main() {
  vec2 c = gl_PointCoord * 2.0 - 1.0;
  float r = length(c);
  float d = exp(-r * r * 5.0);
  fragColor = vec4(mix(uColor, vec3(1.0), 0.45) * d * 1.15, d * vAlpha);
}`;

const THRESH_FS = `#version 300 es
precision highp float;
in vec2 vUv;
out vec4 fragColor;
uniform sampler2D uScene;
void main() {
  vec3 c = texture(uScene, vUv).rgb;
  float luma = dot(c, vec3(0.2126, 0.7152, 0.0722));
  float knee = smoothstep(1.12, 2.35, luma);
  fragColor = vec4(c * knee, 1.0);
}`;

const BLUR_FS = `#version 300 es
precision highp float;
in vec2 vUv;
out vec4 fragColor;
uniform sampler2D uTex;
uniform vec2 uDir;
void main() {
  const float w[5] = float[](0.227027, 0.1945946, 0.1216216, 0.054054, 0.016216);
  vec3 sum = texture(uTex, vUv).rgb * w[0];
  for (int i = 1; i < 5; i++) {
    vec2 off = uDir * float(i);
    sum += texture(uTex, vUv + off).rgb * w[i];
    sum += texture(uTex, vUv - off).rgb * w[i];
  }
  fragColor = vec4(sum, 1.0);
}`;

const COMPOSITE_FS = `#version 300 es
precision highp float;
in vec2 vUv;
out vec4 fragColor;
uniform sampler2D uScene;
uniform sampler2D uBloom;
uniform vec2 uTexel;
vec3 acesFilm(vec3 x) {
  float a = 2.51, b = 0.03, c = 2.43, d = 0.59, e = 0.14;
  return clamp((x * (a * x + b)) / (x * (c * x + d) + e), 0.0, 1.0);
}
void main() {
  vec3 center = texture(uScene, vUv).rgb;
  vec3 n = texture(uScene, vUv + vec2(0.0, uTexel.y)).rgb;
  vec3 s = texture(uScene, vUv - vec2(0.0, uTexel.y)).rgb;
  vec3 e = texture(uScene, vUv + vec2(uTexel.x, 0.0)).rgb;
  vec3 w = texture(uScene, vUv - vec2(uTexel.x, 0.0)).rgb;
  // Subtle contrast-adaptive unsharp mask for razor-sharp crystal facets & engraved rune lines
  vec3 blur4 = 0.25 * (n + s + e + w);
  vec3 sharp = max(vec3(0.0), center + (center - blur4) * 0.28);
  vec3 col = sharp + texture(uBloom, vUv).rgb * 0.34;
  vec2 q = vUv * 2.0 - 1.0;
  col *= 1.0 - 0.16 * dot(q, q);
  col = acesFilm(col * 1.05);
  col = pow(col, vec3(1.0 / 2.2));
  fragColor = vec4(col, 1.0);
}`;

function packPlanes(planes: [number, number, number, number][]): {
  arr: Float32Array;
  count: number;
} {
  const count = Math.min(48, planes.length);
  const arr = new Float32Array(48 * 4);
  for (let i = 0; i < count; i += 1) {
    arr[i * 4] = planes[i][0];
    arr[i * 4 + 1] = planes[i][1];
    arr[i * 4 + 2] = planes[i][2];
    arr[i * 4 + 3] = planes[i][3];
  }
  return { arr, count };
}

interface GpuMesh {
  vao: WebGLVertexArrayObject;
  pb: WebGLBuffer;
  nb: WebGLBuffer;
  ib: WebGLBuffer;
  count: number;
}

interface FboTarget {
  fbo: WebGLFramebuffer;
  tex: WebGLTexture;
  rb: WebGLRenderbuffer | null;
  msaaFbo: WebGLFramebuffer | null;
  msaaColorRb: WebGLRenderbuffer | null;
  msaaDepthRb: WebGLRenderbuffer | null;
  w: number;
  h: number;
}

export const RuneCrystal3D: React.FC<RuneCrystal3DProps> = ({
  seed,
  cut,
  palette,
  gem: externalGem,
  overrides,
  interactive = true,
  cameraDistance = 10.6,
  minDistance = 8.4,
  maxDistance = 14.5,
  className,
  style,
  ariaLabel = '3D Crystal Rune Relic',
}) => {
  const canvasRef = useRef<HTMLCanvasElement | null>(null);
  const [webglFailed, setWebglFailed] = useState(false);

  const gem = useMemo(
    () => externalGem ?? generateGem(seed, { cut, palette }),
    [externalGem, seed, cut, palette],
  );

  const overridesRef = useRef<CrystalOpticalOverrides | undefined>(overrides);
  overridesRef.current = overrides;

  useEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas) return undefined;

    const isAndroidWebView =
      typeof window !== 'undefined' &&
      Boolean((window as unknown as { __RUNE_ANDROID__?: unknown }).__RUNE_ANDROID__);

    const gl = canvas.getContext('webgl2', {
      antialias: !isAndroidWebView,
      alpha: false,
      powerPreference: isAndroidWebView ? 'default' : 'high-performance',
    });
    if (!gl) {
      setWebglFailed(true);
      return undefined;
    }
    setWebglFailed(false);

    // Avoid RGBA16F + 4x MSAA multi-FBO VRAM spikes on Android WebView GPUs (Adreno/Mali/ANGLE),
    // which otherwise trigger WebView renderer OOM / process kills on unlock.
    const useFloat = !isAndroidWebView && Boolean(gl.getExtension('EXT_color_buffer_float'));

    const shaders: WebGLShader[] = [];
    const programs: WebGLProgram[] = [];
    const meshes: GpuMesh[] = [];
    const buffers: WebGLBuffer[] = [];
    const vaos: WebGLVertexArrayObject[] = [];

    const compile = (type: number, src: string): WebGLShader => {
      const sh = gl.createShader(type);
      if (!sh) throw new Error('Shader creation failed');
      gl.shaderSource(sh, src);
      gl.compileShader(sh);
      if (!gl.getShaderParameter(sh, gl.COMPILE_STATUS)) {
        const log = gl.getShaderInfoLog(sh) ?? 'Unknown shader error';
        gl.deleteShader(sh);
        throw new Error(log);
      }
      shaders.push(sh);
      return sh;
    };

    const link = (vs: string, fs: string): WebGLProgram => {
      const p = gl.createProgram();
      if (!p) throw new Error('Program creation failed');
      gl.attachShader(p, compile(gl.VERTEX_SHADER, vs));
      gl.attachShader(p, compile(gl.FRAGMENT_SHADER, fs));
      gl.linkProgram(p);
      if (!gl.getProgramParameter(p, gl.LINK_STATUS)) {
        const log = gl.getProgramInfoLog(p) ?? 'Unknown link error';
        gl.deleteProgram(p);
        throw new Error(log);
      }
      programs.push(p);
      return p;
    };

    let pBg: WebGLProgram;
    let pEngrave: WebGLProgram;
    let pGem: WebGLProgram;
    let pMote: WebGLProgram;
    let pThresh: WebGLProgram;
    let pBlur: WebGLProgram;
    let pComp: WebGLProgram;

    try {
      pBg = link(FSQ_VS, BG_FS);
      pEngrave = link(ENGRAVE_VS, ENGRAVE_FS);
      pGem = link(GEM_VS, GEM_FS);
      pMote = link(MOTE_VS, MOTE_FS);
      pThresh = link(FSQ_VS, THRESH_FS);
      pBlur = link(FSQ_VS, BLUR_FS);
      pComp = link(FSQ_VS, COMPOSITE_FS);
    } catch (err) {
      console.error('RuneCrystal3D shader error:', err);
      setWebglFailed(true);
      return undefined;
    }

    const emptyVao = gl.createVertexArray();
    if (!emptyVao) {
      setWebglFailed(true);
      return undefined;
    }
    vaos.push(emptyVao);

    const uploadMesh = (m: TriMesh): GpuMesh => {
      const vao = gl.createVertexArray()!;
      gl.bindVertexArray(vao);
      const pb = gl.createBuffer()!;
      gl.bindBuffer(gl.ARRAY_BUFFER, pb);
      gl.bufferData(gl.ARRAY_BUFFER, new Float32Array(m.positions), gl.STATIC_DRAW);
      gl.enableVertexAttribArray(0);
      gl.vertexAttribPointer(0, 3, gl.FLOAT, false, 0, 0);

      const nb = gl.createBuffer()!;
      gl.bindBuffer(gl.ARRAY_BUFFER, nb);
      gl.bufferData(gl.ARRAY_BUFFER, new Float32Array(m.normals), gl.STATIC_DRAW);
      gl.enableVertexAttribArray(1);
      gl.vertexAttribPointer(1, 3, gl.FLOAT, false, 0, 0);

      const ib = gl.createBuffer()!;
      gl.bindBuffer(gl.ELEMENT_ARRAY_BUFFER, ib);
      gl.bufferData(gl.ELEMENT_ARRAY_BUFFER, new Uint32Array(m.indices), gl.STATIC_DRAW);
      gl.bindVertexArray(null);
      const gm = { vao, pb, nb, ib, count: m.indices.length };
      meshes.push(gm);
      return gm;
    };

    // Upload gem geometry (share canonical big/small shard VAO for instant upload!)
    const outerMeshGpu = uploadMesh(gem.outerMesh);
    const corePlanesPack = packPlanes(gem.crystalPlanes);
    const shardMeshCache = new Map<TriMesh, { gpu: GpuMesh; planesArr: Float32Array; planeCount: number }>();

    const gpuShards = gem.floatingShards.map((sh) => {
      let cached = shardMeshCache.get(sh.mesh);
      if (!cached) {
        const sp = packPlanes(sh.planes);
        cached = {
          gpu: uploadMesh(sh.mesh),
          planesArr: sp.arr,
          planeCount: sp.count,
        };
        shardMeshCache.set(sh.mesh, cached);
      }
      return {
        mesh: cached.gpu,
        planesArr: cached.planesArr,
        planeCount: cached.planeCount,
        anchor: sh.anchor,
        drift: sh.driftDir,
        euler: sh.restEuler,
        anim: sh.floatAnim,
      };
    });

    const gpuRings = gem.engraving.rings.map((r) => ({
      axis: r.motion.axis,
      speed: r.motion.speed,
      radius: r.radius,
      halfH: r.halfHeight,
      tumbleFreq: r.motion.tumbleFreq,
      tumblePhase: r.motion.tumblePhase,
      sizeMorph: r.motion.sizeMorph,
      ovalMorph: r.motion.ovalMorph,
      mobiusMorph: r.motion.mobiusMorph,
      hueShiftSpeed: r.motion.hueShiftSpeed,
      tiltMat: mat4FromEulerXYZ(
        r.motion.initialTilt[0],
        r.motion.initialTilt[1],
        r.motion.initialTilt[2],
      ),
      inlay: uploadMesh(r.inlayMesh),
      band: uploadMesh(r.bandMesh),
      runes: uploadMesh(r.runesMesh),
    }));

    const gpuSigil = uploadMesh(gem.engraving.coreSigilMesh);
    const gpuHeart = uploadMesh(gem.engraving.heartCoreMesh);

    // Compute average ring bounce color
    let rb0 = 0;
    let rb1 = 0;
    let rb2 = 0;
    for (const rc of gem.palette.ringColors) {
      rb0 += rc[0];
      rb1 += rc[1];
      rb2 += rc[2];
    }
    const ringBounce = new Float32Array([rb0 / 5, rb1 / 5, rb2 / 5]);

    // Floating stardust motes
    const moteVao = gl.createVertexArray()!;
    vaos.push(moteVao);
    gl.bindVertexArray(moteVao);
    const moteData = new Float32Array(36 * 4);
    for (let i = 0; i < 36; i += 1) {
      const a = i * 2.39996;
      const r = 2.15 + (i % 7) * 0.28;
      moteData[i * 4] = Math.cos(a) * r;
      moteData[i * 4 + 1] = ((i % 11) / 10 - 0.5) * 3.4;
      moteData[i * 4 + 2] = Math.sin(a) * r;
      moteData[i * 4 + 3] = (i * 0.173) % 1.0;
    }
    const moteBuf = gl.createBuffer()!;
    buffers.push(moteBuf);
    gl.bindBuffer(gl.ARRAY_BUFFER, moteBuf);
    gl.bufferData(gl.ARRAY_BUFFER, moteData, gl.STATIC_DRAW);
    gl.enableVertexAttribArray(0);
    gl.vertexAttribPointer(0, 4, gl.FLOAT, false, 0, 0);
    gl.bindVertexArray(null);

    // Uniform location caches
    const uBg = {
      edgeDeep: gl.getUniformLocation(pBg, 'uEdgeDeep'),
      bodyTint: gl.getUniformLocation(pBg, 'uBodyTint'),
      time: gl.getUniformLocation(pBg, 'uTime'),
    };
    const uEng = {
      model: gl.getUniformLocation(pEngrave, 'uModel'),
      view: gl.getUniformLocation(pEngrave, 'uView'),
      proj: gl.getUniformLocation(pEngrave, 'uProj'),
      color: gl.getUniformLocation(pEngrave, 'uColor'),
      hotCore: gl.getUniformLocation(pEngrave, 'uHotCore'),
      stoneTint: gl.getUniformLocation(pEngrave, 'uStoneTint'),
      intensity: gl.getUniformLocation(pEngrave, 'uIntensity'),
      camDist: gl.getUniformLocation(pEngrave, 'uCamDist'),
      density: gl.getUniformLocation(pEngrave, 'uDensity'),
      halfH: gl.getUniformLocation(pEngrave, 'uHalfH'),
      time: gl.getUniformLocation(pEngrave, 'uTime'),
      hueShift: gl.getUniformLocation(pEngrave, 'uHueShift'),
      mode: gl.getUniformLocation(pEngrave, 'uMode'),
      morphTime: gl.getUniformLocation(pEngrave, 'uMorphTime'),
      morphScale: gl.getUniformLocation(pEngrave, 'uMorphScale'),
      isRing: gl.getUniformLocation(pEngrave, 'uIsRing'),
      ringRadius: gl.getUniformLocation(pEngrave, 'uRingRadius'),
      sizeMorph: gl.getUniformLocation(pEngrave, 'uSizeMorph'),
      ovalMorph: gl.getUniformLocation(pEngrave, 'uOvalMorph'),
      mobiusMorph: gl.getUniformLocation(pEngrave, 'uMobiusMorph'),
    };
    const uGem = {
      innerTex: gl.getUniformLocation(pGem, 'uInnerTex'),
      res: gl.getUniformLocation(pGem, 'uResolution'),
      view: gl.getUniformLocation(pGem, 'uView'),
      proj: gl.getUniformLocation(pGem, 'uProj'),
      bodyTint: gl.getUniformLocation(pGem, 'uBodyTint'),
      edgeDeep: gl.getUniformLocation(pGem, 'uEdgeDeep'),
      internalFire: gl.getUniformLocation(pGem, 'uInternalFire'),
      ringBounce: gl.getUniformLocation(pGem, 'uRingBounce'),
      ior: gl.getUniformLocation(pGem, 'uIor'),
      dispersion: gl.getUniformLocation(pGem, 'uDispersion'),
      density: gl.getUniformLocation(pGem, 'uDensity'),
      crystalBright: gl.getUniformLocation(pGem, 'uCrystalBright'),
      shellOpacity: gl.getUniformLocation(pGem, 'uShellOpacity'),
      xray: gl.getUniformLocation(pGem, 'uXray'),
      fireScale: gl.getUniformLocation(pGem, 'uFireScale'),
      time: gl.getUniformLocation(pGem, 'uTime'),
      planes: gl.getUniformLocation(pGem, 'uPlanes'),
      planeCount: gl.getUniformLocation(pGem, 'uPlaneCount'),
      isCore: gl.getUniformLocation(pGem, 'uIsCore'),
      isSphere: gl.getUniformLocation(pGem, 'uIsSphere'),
      sphereRadius: gl.getUniformLocation(pGem, 'uSphereRadius'),
      model: gl.getUniformLocation(pGem, 'uModel'),
      localCam: gl.getUniformLocation(pGem, 'uLocalCamPos'),
    };
    const uMote = {
      view: gl.getUniformLocation(pMote, 'uView'),
      proj: gl.getUniformLocation(pMote, 'uProj'),
      time: gl.getUniformLocation(pMote, 'uTime'),
      color: gl.getUniformLocation(pMote, 'uColor'),
    };
    const uThreshScene = gl.getUniformLocation(pThresh, 'uScene');
    const uBlurTex = gl.getUniformLocation(pBlur, 'uTex');
    const uBlurDir = gl.getUniformLocation(pBlur, 'uDir');
    const uCompScene = gl.getUniformLocation(pComp, 'uScene');
    const uCompBloom = gl.getUniformLocation(pComp, 'uBloom');
    const uCompTexel = gl.getUniformLocation(pComp, 'uTexel');
    const msaaSamples = isAndroidWebView
      ? 0
      : Math.min(4, Number(gl.getParameter(gl.MAX_SAMPLES)) || 0);

    let innerFbo: FboTarget | null = null;
    let sceneFbo: FboTarget | null = null;
    let bloomA: FboTarget | null = null;
    let bloomB: FboTarget | null = null;

    const deleteFbo = (t: FboTarget | null) => {
      if (!t) return;
      gl.deleteFramebuffer(t.fbo);
      gl.deleteTexture(t.tex);
      if (t.rb) gl.deleteRenderbuffer(t.rb);
      if (t.msaaFbo) gl.deleteFramebuffer(t.msaaFbo);
      if (t.msaaColorRb) gl.deleteRenderbuffer(t.msaaColorRb);
      if (t.msaaDepthRb) gl.deleteRenderbuffer(t.msaaDepthRb);
    };

    const resolveFbo = (t: FboTarget) => {
      if (!t.msaaFbo) return;
      gl.bindFramebuffer(gl.READ_FRAMEBUFFER, t.msaaFbo);
      gl.bindFramebuffer(gl.DRAW_FRAMEBUFFER, t.fbo);
      gl.blitFramebuffer(0, 0, t.w, t.h, 0, 0, t.w, t.h, gl.COLOR_BUFFER_BIT, gl.NEAREST);
      gl.bindFramebuffer(gl.READ_FRAMEBUFFER, null);
      gl.bindFramebuffer(gl.DRAW_FRAMEBUFFER, null);
    };

    const makeFbo = (w: number, h: number, withDepth: boolean, withMsaa: boolean): FboTarget => {
      const internalFmt = useFloat ? gl.RGBA16F : gl.RGBA8;
      const fbo = gl.createFramebuffer()!;
      gl.bindFramebuffer(gl.FRAMEBUFFER, fbo);
      const tex = gl.createTexture()!;
      gl.bindTexture(gl.TEXTURE_2D, tex);
      gl.texImage2D(
        gl.TEXTURE_2D,
        0,
        internalFmt,
        w,
        h,
        0,
        gl.RGBA,
        useFloat ? gl.HALF_FLOAT : gl.UNSIGNED_BYTE,
        null,
      );
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.LINEAR);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
      gl.framebufferTexture2D(gl.FRAMEBUFFER, gl.COLOR_ATTACHMENT0, gl.TEXTURE_2D, tex, 0);

      let msaaFbo: WebGLFramebuffer | null = null;
      let msaaColorRb: WebGLRenderbuffer | null = null;
      let msaaDepthRb: WebGLRenderbuffer | null = null;
      if (withMsaa && msaaSamples >= 2) {
        msaaFbo = gl.createFramebuffer()!;
        gl.bindFramebuffer(gl.FRAMEBUFFER, msaaFbo);
        msaaColorRb = gl.createRenderbuffer()!;
        gl.bindRenderbuffer(gl.RENDERBUFFER, msaaColorRb);
        gl.renderbufferStorageMultisample(gl.RENDERBUFFER, msaaSamples, internalFmt, w, h);
        gl.framebufferRenderbuffer(
          gl.FRAMEBUFFER,
          gl.COLOR_ATTACHMENT0,
          gl.RENDERBUFFER,
          msaaColorRb,
        );
        if (withDepth) {
          msaaDepthRb = gl.createRenderbuffer()!;
          gl.bindRenderbuffer(gl.RENDERBUFFER, msaaDepthRb);
          gl.renderbufferStorageMultisample(
            gl.RENDERBUFFER,
            msaaSamples,
            gl.DEPTH_COMPONENT24,
            w,
            h,
          );
          gl.framebufferRenderbuffer(
            gl.FRAMEBUFFER,
            gl.DEPTH_ATTACHMENT,
            gl.RENDERBUFFER,
            msaaDepthRb,
          );
        }
        if (gl.checkFramebufferStatus(gl.FRAMEBUFFER) !== gl.FRAMEBUFFER_COMPLETE) {
          gl.deleteFramebuffer(msaaFbo);
          gl.deleteRenderbuffer(msaaColorRb);
          if (msaaDepthRb) gl.deleteRenderbuffer(msaaDepthRb);
          msaaFbo = null;
          msaaColorRb = null;
          msaaDepthRb = null;
        }
      }

      let rb: WebGLRenderbuffer | null = null;
      if (withDepth && !msaaFbo) {
        gl.bindFramebuffer(gl.FRAMEBUFFER, fbo);
        rb = gl.createRenderbuffer()!;
        gl.bindRenderbuffer(gl.RENDERBUFFER, rb);
        gl.renderbufferStorage(gl.RENDERBUFFER, gl.DEPTH_COMPONENT24, w, h);
        gl.framebufferRenderbuffer(gl.FRAMEBUFFER, gl.DEPTH_ATTACHMENT, gl.RENDERBUFFER, rb);
      }
      gl.bindFramebuffer(gl.FRAMEBUFFER, null);
      return { fbo, tex, rb, msaaFbo, msaaColorRb, msaaDepthRb, w, h };
    };

    const resize = () => {
      try {
        const rect = canvas.getBoundingClientRect();
        // Full native Retina DPR (up to 2.0x) + 4x WebGL2 MSAA on desktop;
        // bounded DPR (1.25x) & RGBA8 without MSAA FBOs on Android WebView to prevent GPU OOM.
        const maxDpr = isAndroidWebView ? 1.25 : 2.0;
        const dpr = Math.min(window.devicePixelRatio || 1, maxDpr);
        const w = Math.max(2, Math.floor((rect.width || 300) * dpr));
        const h = Math.max(2, Math.floor((rect.height || 300) * dpr));
        if (canvas.width === w && canvas.height === h && sceneFbo) return;
        canvas.width = w;
        canvas.height = h;
        deleteFbo(innerFbo);
        deleteFbo(sceneFbo);
        deleteFbo(bloomA);
        deleteFbo(bloomB);
        innerFbo = makeFbo(w, h, true, !isAndroidWebView);
        sceneFbo = makeFbo(w, h, true, !isAndroidWebView);
        bloomA = makeFbo(Math.max(2, w >> 1), Math.max(2, h >> 1), false, false);
        bloomB = makeFbo(Math.max(2, w >> 1), Math.max(2, h >> 1), false, false);
      } catch (err) {
        console.error('RuneCrystal3D FBO resize failed:', err);
        setWebglFailed(true);
      }
    };

    resize();
    const ro = new ResizeObserver(resize);
    ro.observe(canvas);

    const boundingR = computeGemBoundingRadius(gem);
    const halfFovy = (38 * Math.PI) / 360;
    const calcSafeMinDist = (): number => {
      const aspect =
        canvas.width > 0 && canvas.height > 0 ? canvas.width / canvas.height : 1.0;
      const minHalfAngle =
        aspect < 1.0 ? Math.atan(Math.tan(halfFovy) * aspect) : halfFovy;
      const fitDist = (boundingR + 0.16) / Math.sin(Math.max(0.12, minHalfAngle));
      return Math.max(7.8, minDistance, fitDist);
    };

    let yaw = 0.28;
    let pitch = 0.18;
    let effectiveMinDist = calcSafeMinDist();
    let effectiveMaxDist = Math.max(effectiveMinDist + 4.5, maxDistance);
    let dist = Math.max(effectiveMinDist * 1.05, Math.min(effectiveMaxDist, cameraDistance));
    let velYaw = 0;
    let velPitch = 0;
    let dragging = false;
    let lastX = 0;
    let lastY = 0;
    let ringPhase = 0;
    let lastMs = 0;
    let isVisible = true;
    let disposed = false;
    let rafId = 0;

    const refreshBounds = () => {
      effectiveMinDist = calcSafeMinDist();
      effectiveMaxDist = Math.max(effectiveMinDist + 4.5, maxDistance);
      if (dist < effectiveMinDist) dist = effectiveMinDist;
      if (dist > effectiveMaxDist) dist = effectiveMaxDist;
    };

    const resizeWithBounds = () => {
      resize();
      refreshBounds();
    };
    ro.disconnect();
    const roBounds = new ResizeObserver(resizeWithBounds);
    roBounds.observe(canvas);

    const onPointerDown = (e: PointerEvent) => {
      if (!interactive) return;
      dragging = true;
      lastX = e.clientX;
      lastY = e.clientY;
      try {
        canvas.setPointerCapture(e.pointerId);
      } catch {
        // Ignore capture failures.
      }
    };
    const onPointerUp = () => {
      dragging = false;
    };
    const onPointerMove = (e: PointerEvent) => {
      if (!dragging || !interactive) return;
      const dx = e.clientX - lastX;
      const dy = e.clientY - lastY;
      lastX = e.clientX;
      lastY = e.clientY;
      velYaw = dx * 0.009;
      velPitch = dy * 0.009;
      yaw += velYaw;
      pitch = Math.max(-1.35, Math.min(1.35, pitch + velPitch));
    };
    const onWheel = (e: WheelEvent) => {
      if (!interactive) return;
      e.preventDefault();
      dist = Math.max(effectiveMinDist, Math.min(effectiveMaxDist, dist + e.deltaY * 0.0042));
    };

    if (interactive) {
      canvas.addEventListener('pointerdown', onPointerDown);
      canvas.addEventListener('pointerup', onPointerUp);
      canvas.addEventListener('pointercancel', onPointerUp);
      canvas.addEventListener('pointermove', onPointerMove);
      canvas.addEventListener('wheel', onWheel, { passive: false });
    }

    let rafActive = false;
    const scheduleNextFrame = () => {
      if (disposed || rafActive || document.hidden || !isVisible) return;
      rafActive = true;
      rafId = window.requestAnimationFrame(frame);
    };

    const onVisibilityChange = () => {
      if (!document.hidden && isVisible) {
        lastMs = 0;
        scheduleNextFrame();
      }
    };
    const onContextLost = (e: Event) => {
      e.preventDefault();
      isVisible = false;
      if (rafId) {
        window.cancelAnimationFrame(rafId);
        rafId = 0;
        rafActive = false;
      }
    };
    document.addEventListener('visibilitychange', onVisibilityChange);
    canvas.addEventListener('webglcontextlost', onContextLost);

    const io = new IntersectionObserver(
      (entries) => {
        isVisible = entries[0]?.isIntersecting ?? true;
        if (isVisible && !document.hidden) {
          lastMs = 0;
          scheduleNextFrame();
        }
      },
      { threshold: 0.02 },
    );
    io.observe(canvas);

    const pal = gem.palette;
    const vis = gem.visual;
    const whiteWarm = new Float32Array([1.0, 0.99, 0.96]);
    const whitePure = new Float32Array([1.0, 0.99, 0.98]);

    const drawEngraveMesh = (
      gpuMesh: GpuMesh,
      model: Float32Array,
      view: Float32Array,
      proj: Float32Array,
      color: number[] | Float32Array,
      hotCore: number[] | Float32Array,
      intensity: number,
      camDist: number,
      density: number,
      halfH: number,
      time: number,
      mode: number,
      ringInfo: (typeof gpuRings)[number] | null,
      morphTime: number,
      morphScale: number,
      hueShift: number,
    ) => {
      gl.useProgram(pEngrave);
      gl.uniformMatrix4fv(uEng.model, false, model);
      gl.uniformMatrix4fv(uEng.view, false, view);
      gl.uniformMatrix4fv(uEng.proj, false, proj);
      gl.uniform3fv(uEng.color, color);
      gl.uniform3fv(uEng.hotCore, hotCore);
      gl.uniform3fv(uEng.stoneTint, pal.bodyTint);
      gl.uniform1f(uEng.intensity, intensity);
      gl.uniform1f(uEng.camDist, camDist);
      gl.uniform1f(uEng.density, density);
      gl.uniform1f(uEng.halfH, halfH);
      gl.uniform1f(uEng.time, time);
      gl.uniform1f(uEng.hueShift, hueShift);
      gl.uniform1i(uEng.mode, mode);
      gl.uniform1f(uEng.morphTime, morphTime);
      gl.uniform1f(uEng.morphScale, morphScale);
      if (ringInfo) {
        gl.uniform1i(uEng.isRing, 1);
        gl.uniform1f(uEng.ringRadius, ringInfo.radius);
        gl.uniform3fv(uEng.sizeMorph, ringInfo.sizeMorph);
        gl.uniform3fv(uEng.ovalMorph, ringInfo.ovalMorph);
        gl.uniform3fv(uEng.mobiusMorph, ringInfo.mobiusMorph);
      } else {
        gl.uniform1i(uEng.isRing, 0);
        gl.uniform1f(uEng.ringRadius, 0.3);
        gl.uniform3f(uEng.sizeMorph, 0, 0, 0);
        gl.uniform3f(uEng.ovalMorph, 0, 0, 0);
        gl.uniform3f(uEng.mobiusMorph, 0, 0, 0);
      }
      gl.bindVertexArray(gpuMesh.vao);
      gl.drawElements(gl.TRIANGLES, gpuMesh.count, gl.UNSIGNED_INT, 0);
    };

    const frame = (ms: number) => {
      rafActive = false;
      if (disposed) return;
      // Pause rAF completely when offscreen or hidden — ZERO 60-120 Hz CPU/GPU wakeups!
      if (document.hidden || !isVisible || !innerFbo || !sceneFbo || !bloomA || !bloomB) {
        lastMs = 0;
        return;
      }
      scheduleNextFrame();

      const t = ms * 0.001;
      const dt = lastMs ? Math.min((ms - lastMs) * 0.001, 0.05) : 1 / 60;
      lastMs = ms;
      // Frame-rate independent step so 60Hz, 120Hz ProMotion, and 144Hz+ spin at identical speed
      const step60 = dt * 60;

      const ov = overridesRef.current;
      const autoSpin = ov?.autoSpin ?? true;
      const crystalBright = ov?.bright ?? vis.crystalBright;
      const density = ov?.density ?? vis.density;
      const xrayVal = ov?.xray ?? vis.xray;
      const ringGlow = ov?.ringGlow ?? vis.ringGlow;
      const colorShift = ov?.colorShift ?? vis.colorShift;
      const morphScale = ov?.morphScale ?? vis.morphScale;
      const ringSpeedMul = ov?.ringSpeed ?? vis.ringSpeed;
      const fireScale = ov?.fireScale ?? vis.fireScale;

      if (!dragging) {
        yaw += velYaw * step60 + (autoSpin ? 0.0044 * step60 : 0);
        pitch = Math.max(-1.35, Math.min(1.35, pitch + velPitch * step60));
        const damp = Math.pow(0.92, step60);
        velYaw *= damp;
        velPitch *= damp;
      }

      ringPhase += dt * ringSpeedMul;

      const aspect = canvas.width / canvas.height;
      const proj = mat4Perspective((38 * Math.PI) / 180, aspect, 0.1, 35.0);
      const bobY = -0.02 + Math.sin(t * 1.35) * 0.028;
      const view = mat4Translate(0, bobY, -dist);
      const gemModel = mat4Mul(mat4RotX(pitch), mat4RotY(yaw));
      const localCam = mat3TransposeMulVec(gemModel, 0, -bobY, dist);

      // PASS 1: 5 Morphing Astrolabe Rings + Central 3D Bindrune -> innerFbo (4x MSAA)
      gl.bindFramebuffer(gl.FRAMEBUFFER, innerFbo.msaaFbo ?? innerFbo.fbo);
      gl.viewport(0, 0, innerFbo.w, innerFbo.h);
      gl.clearColor(0, 0, 0, 0);
      gl.clear(gl.COLOR_BUFFER_BIT | gl.DEPTH_BUFFER_BIT);
      gl.enable(gl.DEPTH_TEST);
      gl.depthMask(true);
      gl.disable(gl.BLEND);
      gl.disable(gl.CULL_FACE);

      for (let rIdx = 0; rIdx < gpuRings.length; rIdx += 1) {
        const ring = gpuRings[rIdx];
        const tf = ring.tumbleFreq;
        const tp = ring.tumblePhase;
        const rx = ringPhase * tf[0] * 0.55 + Math.sin(ringPhase * tf[1] + tp[0]) * 0.72 * morphScale;
        const ry = ringPhase * tf[1] * 0.48 + Math.cos(ringPhase * tf[2] + tp[1]) * 0.68 * morphScale;
        const rz = ringPhase * tf[2] * 0.42 + Math.sin(ringPhase * tf[0] * 0.8 + tp[2]) * 0.62 * morphScale;
        const tumbleMat = mat4FromEulerXYZ(rx, ry, rz);
        const spinMat = mat4FromAxisAngle(ring.axis, ringPhase * ring.speed);
        const ringModel = mat4Mul(gemModel, mat4Mul(tumbleMat, mat4Mul(spinMat, ring.tiltMat)));

        const rCol = pal.ringColors[rIdx];
        const rMet = pal.ringMetals[rIdx];
        const hueShift = ringPhase * ring.hueShiftSpeed * colorShift;

        drawEngraveMesh(ring.inlay, ringModel, view, proj, rCol, whiteWarm, 1.05 * (0.7 + 0.3 * ringGlow), dist, density, ring.halfH, t, 2, ring, ringPhase, morphScale, hueShift);
        drawEngraveMesh(ring.band, ringModel, view, proj, rMet, rCol, 1.25 * (0.65 + 0.35 * ringGlow), dist, density, ring.halfH, t, 1, ring, ringPhase, morphScale, hueShift);
        drawEngraveMesh(ring.runes, ringModel, view, proj, rCol, whitePure, (1.72 - rIdx * 0.04) * ringGlow, dist, density, ring.halfH, t, 0, ring, ringPhase, morphScale, hueShift);
      }

      const coreModel = mat4Mul(
        gemModel,
        mat4Mul(mat4RotY(ringPhase * 0.35), mat4RotX(Math.sin(ringPhase * 0.42) * 0.25)),
      );
      const coreShift = ringPhase * 0.14 * colorShift;
      drawEngraveMesh(gpuSigil, coreModel, view, proj, pal.coreGlow, whitePure, 1.65 * ringGlow, dist, density, 0.25, t, 0, null, ringPhase, morphScale, coreShift);
      drawEngraveMesh(gpuHeart, coreModel, view, proj, pal.ringColors[1], pal.coreGlow, 1.35 * ringGlow, dist, density, 0.25, t, 1, null, ringPhase, morphScale, coreShift);
      resolveFbo(innerFbo);

      // PASS 2: Cosmic Aura + Stardust Motes + Exact TIR Raytraced Crystal & Floating Rays (4x MSAA)
      gl.bindFramebuffer(gl.FRAMEBUFFER, sceneFbo.msaaFbo ?? sceneFbo.fbo);
      gl.viewport(0, 0, sceneFbo.w, sceneFbo.h);
      gl.clearColor(0, 0, 0, 1);
      gl.clear(gl.COLOR_BUFFER_BIT | gl.DEPTH_BUFFER_BIT);

      gl.disable(gl.DEPTH_TEST);
      gl.disable(gl.CULL_FACE);
      gl.useProgram(pBg);
      gl.uniform3fv(uBg.edgeDeep, pal.edgeDeep);
      gl.uniform3fv(uBg.bodyTint, pal.bodyTint);
      gl.uniform1f(uBg.time, t);
      gl.bindVertexArray(emptyVao);
      gl.drawArrays(gl.TRIANGLES, 0, 3);

      gl.enable(gl.BLEND);
      gl.blendFunc(gl.SRC_ALPHA, gl.ONE);
      gl.useProgram(pMote);
      gl.uniformMatrix4fv(uMote.view, false, view);
      gl.uniformMatrix4fv(uMote.proj, false, proj);
      gl.uniform1f(uMote.time, t);
      gl.uniform3fv(uMote.color, pal.runeGlow);
      gl.bindVertexArray(moteVao);
      gl.drawArrays(gl.POINTS, 0, 36);

      gl.enable(gl.DEPTH_TEST);
      gl.depthMask(true);
      gl.enable(gl.CULL_FACE);
      gl.cullFace(gl.BACK);
      gl.blendFunc(gl.SRC_ALPHA, gl.ONE_MINUS_SRC_ALPHA);

      gl.useProgram(pGem);
      gl.activeTexture(gl.TEXTURE0);
      gl.bindTexture(gl.TEXTURE_2D, innerFbo.tex);
      gl.uniform1i(uGem.innerTex, 0);
      gl.uniform2f(uGem.res, sceneFbo.w, sceneFbo.h);
      gl.uniformMatrix4fv(uGem.view, false, view);
      gl.uniformMatrix4fv(uGem.proj, false, proj);
      gl.uniform3fv(uGem.bodyTint, pal.bodyTint);
      gl.uniform3fv(uGem.edgeDeep, pal.edgeDeep);
      gl.uniform3fv(uGem.internalFire, pal.internalFire);
      gl.uniform3fv(uGem.ringBounce, ringBounce);
      gl.uniform1f(uGem.ior, pal.ior);
      gl.uniform1f(uGem.dispersion, pal.dispersion);
      gl.uniform1f(uGem.density, density);
      gl.uniform1f(uGem.crystalBright, crystalBright);
      gl.uniform1f(uGem.shellOpacity, vis.shellOpacity);
      gl.uniform1f(uGem.xray, xrayVal);
      gl.uniform1f(uGem.fireScale, fireScale);
      gl.uniform1f(uGem.time, t);

      const pieces = [
        {
          mesh: outerMeshGpu,
          planesArr: corePlanesPack.arr,
          planeCount: corePlanesPack.count,
          model: gemModel,
          localCam,
          isCore: 1.0,
          isSphere: gem.coreIsSphere ? 1.0 : 0.0,
          sphereRadius: gem.coreSphereRadius || 0.94,
          vz: -dist,
        },
      ];

      for (let si = 0; si < gpuShards.length; si += 1) {
        const sh = gpuShards[si];
        const lift = sh.anim[0] * Math.sin(t * sh.anim[1] + sh.anim[2]);
        const wob = sh.anim[3] * Math.cos(t * sh.anim[1] * 0.72 + sh.anim[2]);
        const ax = sh.anchor[0] + sh.drift[0] * lift;
        const ay = sh.anchor[1] + sh.drift[1] * lift;
        const az = sh.anchor[2] + sh.drift[2] * lift;
        const localRot = mat4FromEulerXYZ(sh.euler[0] + wob, sh.euler[1] + wob * 0.6, sh.euler[2] - wob * 0.5);
        const shModel = mat4Mul(gemModel, mat4Mul(mat4Translate(ax, ay, az), localRot));
        const wp = mat4TransformPoint(gemModel, ax, ay, az);
        const shLocalCam = mat3TransposeMulVec(shModel, -wp[0], -bobY - wp[1], dist - wp[2]);
        pieces.push({
          mesh: sh.mesh,
          planesArr: sh.planesArr,
          planeCount: sh.planeCount,
          model: shModel,
          localCam: shLocalCam,
          isCore: 0.0,
          isSphere: 0.0,
          sphereRadius: 0.0,
          vz: wp[2] - dist,
        });
      }
      pieces.sort((a, b) => a.vz - b.vz);

      for (const pc of pieces) {
        gl.uniform4fv(uGem.planes, pc.planesArr);
        gl.uniform1i(uGem.planeCount, pc.planeCount);
        gl.uniform1f(uGem.isCore, pc.isCore);
        gl.uniform1f(uGem.isSphere, pc.isSphere);
        gl.uniform1f(uGem.sphereRadius, pc.sphereRadius);
        gl.uniformMatrix4fv(uGem.model, false, pc.model);
        gl.uniform3fv(uGem.localCam, pc.localCam);
        gl.bindVertexArray(pc.mesh.vao);
        gl.drawElements(gl.TRIANGLES, pc.mesh.count, gl.UNSIGNED_INT, 0);
      }

      gl.disable(gl.CULL_FACE);
      gl.disable(gl.BLEND);
      gl.disable(gl.DEPTH_TEST);
      resolveFbo(sceneFbo);

      // PASS 3: Selective HDR Threshold + 2x Separable Gaussian Bloom
      gl.bindFramebuffer(gl.FRAMEBUFFER, bloomA.fbo);
      gl.viewport(0, 0, bloomA.w, bloomA.h);
      gl.useProgram(pThresh);
      gl.activeTexture(gl.TEXTURE1);
      gl.bindTexture(gl.TEXTURE_2D, null);
      gl.activeTexture(gl.TEXTURE0);
      gl.bindTexture(gl.TEXTURE_2D, sceneFbo.tex);
      gl.uniform1i(uThreshScene, 0);
      gl.bindVertexArray(emptyVao);
      gl.drawArrays(gl.TRIANGLES, 0, 3);

      gl.useProgram(pBlur);
      gl.uniform1i(uBlurTex, 0);
      for (let pass = 0; pass < 2; pass += 1) {
        const spread = pass === 0 ? 1.05 : 1.95;
        gl.bindFramebuffer(gl.FRAMEBUFFER, bloomB.fbo);
        gl.bindTexture(gl.TEXTURE_2D, bloomA.tex);
        gl.uniform2f(uBlurDir, spread / bloomA.w, 0);
        gl.drawArrays(gl.TRIANGLES, 0, 3);

        gl.bindFramebuffer(gl.FRAMEBUFFER, bloomA.fbo);
        gl.bindTexture(gl.TEXTURE_2D, bloomB.tex);
        gl.uniform2f(uBlurDir, 0, spread / bloomA.h);
        gl.drawArrays(gl.TRIANGLES, 0, 3);
      }

      // PASS 4: Crisp ACES Filmic Composite to Canvas
      gl.bindFramebuffer(gl.FRAMEBUFFER, null);
      gl.viewport(0, 0, canvas.width, canvas.height);
      gl.useProgram(pComp);
      gl.activeTexture(gl.TEXTURE0);
      gl.bindTexture(gl.TEXTURE_2D, sceneFbo.tex);
      gl.uniform1i(uCompScene, 0);
      gl.activeTexture(gl.TEXTURE1);
      gl.bindTexture(gl.TEXTURE_2D, bloomA.tex);
      gl.uniform1i(uCompBloom, 1);
      gl.uniform2f(uCompTexel, 1.0 / sceneFbo.w, 1.0 / sceneFbo.h);
      gl.drawArrays(gl.TRIANGLES, 0, 3);
    };

    scheduleNextFrame();

    return () => {
      disposed = true;
      if (rafId) window.cancelAnimationFrame(rafId);
      document.removeEventListener('visibilitychange', onVisibilityChange);
      canvas.removeEventListener('webglcontextlost', onContextLost);
      roBounds.disconnect();
      io.disconnect();
      if (interactive) {
        canvas.removeEventListener('pointerdown', onPointerDown);
        canvas.removeEventListener('pointerup', onPointerUp);
        canvas.removeEventListener('pointercancel', onPointerUp);
        canvas.removeEventListener('pointermove', onPointerMove);
        canvas.removeEventListener('wheel', onWheel);
      }
      deleteFbo(innerFbo);
      deleteFbo(sceneFbo);
      deleteFbo(bloomA);
      deleteFbo(bloomB);
      for (const m of meshes) {
        gl.deleteVertexArray(m.vao);
        gl.deleteBuffer(m.pb);
        gl.deleteBuffer(m.nb);
        gl.deleteBuffer(m.ib);
      }
      for (const b of buffers) gl.deleteBuffer(b);
      for (const v of vaos) gl.deleteVertexArray(v);
      for (const p of programs) gl.deleteProgram(p);
      for (const s of shaders) gl.deleteShader(s);
    };
  }, [gem, interactive, cameraDistance, minDistance, maxDistance]);

  if (webglFailed) {
    return (
      <div className={`crystal-3d-fallback ${className ?? ''}`} style={style} role="img" aria-label={ariaLabel}>
        <span style={{ fontSize: 12, color: 'var(--text-muted)' }}>WebGL2 unavailable</span>
      </div>
    );
  }

  return (
    <canvas
      ref={canvasRef}
      className={`rune-crystal-canvas ${interactive ? 'interactive' : ''} ${className ?? ''}`}
      style={style}
      aria-label={ariaLabel}
    />
  );
};
