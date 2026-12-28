/**
 * Single shared offscreen WebGL2 renderer that produces crisp transparent-background
 * 3D `rune-gen` crystal thumbnails (PNG data URLs) for every rune sign, avatar,
 * guild emblem, and device socket across the app — using ONLY ONE WebGL2 context
 * total and zero continuous GPU overhead.
 */

import { generateGem, GemCut, PaletteKind, TriMesh } from './index';

// 384x384 + 4x WebGL2 MSAA produces Retina-crisp personal rune avatars, guild emblems & device icons
const SNAP_SIZE = 384;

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
  const c = Math.cos(a), s = Math.sin(a);
  return new Float32Array([1, 0, 0, 0, 0, c, s, 0, 0, -s, c, 0, 0, 0, 0, 1]);
}
function mat4RotY(a: number): Float32Array {
  const c = Math.cos(a), s = Math.sin(a);
  return new Float32Array([c, 0, -s, 0, 0, 1, 0, 0, s, 0, c, 0, 0, 0, 0, 1]);
}
function mat4RotZ(a: number): Float32Array {
  const c = Math.cos(a), s = Math.sin(a);
  return new Float32Array([c, s, 0, 0, -s, c, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1]);
}
function mat4FromEulerXYZ(rx: number, ry: number, rz: number): Float32Array {
  return mat4Mul(mat4RotZ(rz), mat4Mul(mat4RotY(ry), mat4RotX(rx)));
}
function mat4FromAxisAngle(axis: [number, number, number], rad: number): Float32Array {
  let [x, y, z] = axis;
  const len = Math.hypot(x, y, z) || 1.0;
  x /= len; y /= len; z /= len;
  const c = Math.cos(rad), s = Math.sin(rad), t = 1.0 - c;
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

const FSQ_VS = `#version 300 es
out vec2 vUv;
void main() {
  vec2 p = vec2((gl_VertexID << 1) & 2, gl_VertexID & 2);
  vUv = p;
  gl_Position = vec4(p * 2.0 - 1.0, 0.0, 1.0);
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
    nrm = normalize(vec3(radDir * (nRad * ctw - nY * stw) + tanDir * nTan, nRad * stw + nY * ctw));
    float globalBreathe = 1.0 + 0.095 * clamp(uMorphScale, 0.0, 1.15) * sin(uMorphTime * 0.65);
    float localBreathe = 1.0 + clamp(uMorphScale, 0.0, 1.15) * uSizeMorph.x * sin(uMorphTime * uSizeMorph.y + uSizeMorph.z);
    pos *= globalBreathe * localBreathe;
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
    col = vec3(0.010, 0.012, 0.022) * (0.60 + 0.40 * max(abs(dot(N, L1)), 0.0))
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
    vec3 runeTone = mix(ringCol * 1.32, mix(ringCol, hotCol, 0.32) * 1.52, coreGrad);
    col = runeTone * (1.15 + 0.48 * shimmer) * uIntensity;
  }
  col = mix(col * 0.58, col, depthAtten) * (0.55 + 0.45 * depthAtten);
  fragColor = vec4(col, clamp(0.86 + 0.14 * depthAtten, 0.0, 1.0));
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

vec3 sampleOuterPolish(vec3 dirWorld) {
  vec3 d = normalize(dirWorld);
  vec3 env = vec3(0.015, 0.017, 0.025);
  float p1 = pow(max(dot(d, normalize(vec3(-0.48, 0.76, 0.44))), 0.0), 90.0) * 4.4;
  float p2 = pow(max(dot(d, normalize(vec3(0.74, 0.34, 0.58))), 0.0), 75.0) * 2.8;
  float p3 = pow(max(dot(d, normalize(vec3(0.22, -0.78, 0.58))), 0.0), 65.0) * 2.2;
  float p4 = pow(max(dot(d, normalize(vec3(-0.76, -0.26, 0.59))), 0.0), 80.0) * 2.4;
  env += vec3(1.00, 0.99, 0.98) * (p1 + p4);
  env += vec3(0.90, 0.96, 1.05) * p2;
  env += vec3(1.05, 0.97, 0.90) * p3;
  return env;
}

vec3 sampleInternalGemHDRI(vec3 dirWorld) {
  vec3 d = normalize(dirWorld);
  float az = atan(d.x, d.z);
  float el = asin(clamp(d.y, -1.0, 1.0));
  vec3 env = vec3(0.036, 0.038, 0.048);
  float ribA = smoothstep(0.76, 0.95, abs(sin(az * 4.0 + el * 3.0))) * 1.15;
  float ribB = smoothstep(0.80, 0.96, abs(cos(az * 5.0 - el * 4.0))) * 1.05;
  float crownRing = smoothstep(0.64, 0.88, sin(el * 3.2)) * smoothstep(0.46, 0.82, abs(cos(az * 3.0 + 0.6))) * 1.40;
  float pavRing = smoothstep(0.56, 0.86, -sin(el * 2.8)) * smoothstep(0.48, 0.84, abs(sin(az * 3.5 - 0.4))) * 1.50;
  float s1 = pow(max(dot(d, normalize(vec3(-0.46, 0.78, 0.42))), 0.0), 46.0) * 5.6;
  float s2 = pow(max(dot(d, normalize(vec3(0.74, 0.36, 0.56))), 0.0), 42.0) * 4.8;
  float s3 = pow(max(dot(d, normalize(vec3(0.26, -0.78, 0.56))), 0.0), 38.0) * 4.9;
  float s4 = pow(max(dot(d, normalize(vec3(-0.76, -0.34, -0.55))), 0.0), 38.0) * 4.5;
  env += vec3(1.00, 0.99, 0.98) * (ribA + ribB + crownRing + pavRing + s1 + s3);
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
    accum += throughput * uRingBounce * ringProx * (0.15 * (0.4 + 0.6 * density));
    vec3 nIn = -hitN;
    vec3 dExit = refract(d, nIn, ior);
    if (dot(dExit, dExit) < 0.001) {
      d = reflect(d, nIn);
      throughput *= 0.96;
    } else {
      float cosI = clamp(dot(-d, nIn), 0.0, 1.0);
      float cosT = clamp(dot(dExit, hitN), 0.0, 1.0);
      float F_int = f0 + (1.0 - f0) * pow(1.0 - min(cosI, cosT), 5.0);
      accum += throughput * (1.0 - F_int) * sampleInternalGemHDRI(mat3(uModel) * dExit);
      throughput *= F_int;
      d = reflect(d, nIn);
      if (max(throughput.r, max(throughput.g, throughput.b)) < 0.015) break;
    }
  }
  accum += throughput * (sampleInternalGemHDRI(mat3(uModel) * d) * 0.72 + uInternalFire * (0.20 * density));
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

  vec3 rayG = traceCrystalWavelength(P0, refract(inc, N, 1.0 / uIor), uIor, sigma, shardDensity, minPath, 4);
  vec3 rayR = traceCrystalWavelength(P0, refract(inc, N, 1.0 / max(1.15, uIor - disp)), max(1.15, uIor - disp), sigma, shardDensity, minPath, 2);
  vec3 rayB = traceCrystalWavelength(P0, refract(inc, N, 1.0 / (uIor + disp)), uIor + disp, sigma, shardDensity, minPath, 2);
  vec3 internalFire = vec3(mix(rayG.r, rayR.r, 0.72), rayG.g, mix(rayG.b, rayB.b, 0.72));

  // Slight icon-scale luminous lift so small 24-48px crystals read crisply on #000
  float brightBoost = min(0.88, uCrystalBright * 1.32 + 0.05);
  float coreShade = mix(0.78, 0.62, isColored) * brightBoost;
  float rayShade = mix(0.62, 0.94, isColored) * (0.34 + 0.66 * brightBoost);
  internalFire *= (uIsCore > 0.5 ? (uIsSphere > 0.5 ? coreShade * 0.80 : coreShade) : rayShade);
  internalFire += uEdgeDeep * (0.28 * effDensity + 0.05) * (0.40 + 0.60 * brightBoost);

  vec3 outerSpec = sampleOuterPolish(mat3(uModel) * reflect(inc, N));
  vec3 nWorld = normalize(mat3(uModel) * N);
  vec3 insideCol = internalFire;
  float ringMask = 0.0;

  if (uIsCore > 0.5) {
    float centerWindow = smoothstep(0.08, 0.72, ndotv);
    vec3 smokedHeart = uEdgeDeep * (0.45 * brightBoost) + internalFire * 0.14;
    vec3 calmedFire = mix(internalFire * 0.84, smokedHeart, centerWindow * (0.85 * (1.0 - 0.25 * uXray)));
    vec2 refrRing = -nWorld.xy * (0.011 * (uIor - 1.0) * (1.0 - 0.55 * ndotv));
    vec2 dispRing = nWorld.xy * (0.0020 * uFireScale * (1.05 - ndotv));
    vec4 inCenter = texture(uInnerTex, clamp(uv + refrRing, 0.002, 0.998));
    vec3 inSharp = vec3(
      texture(uInnerTex, clamp(uv + refrRing + dispRing, 0.002, 0.998)).r,
      inCenter.g,
      texture(uInnerTex, clamp(uv + refrRing - dispRing, 0.002, 0.998)).b
    );
    float hStep = 0.0055;
    vec3 inHalo = (
      texture(uInnerTex, clamp(uv + refrRing + vec2(hStep, hStep), 0.002, 0.998)).rgb +
      texture(uInnerTex, clamp(uv + refrRing + vec2(-hStep, hStep), 0.002, 0.998)).rgb +
      texture(uInnerTex, clamp(uv + refrRing + vec2(hStep, -hStep), 0.002, 0.998)).rgb +
      texture(uInnerTex, clamp(uv + refrRing + vec2(-hStep, -hStep), 0.002, 0.998)).rgb
    ) * 0.25;
    ringMask = clamp(inCenter.a, 0.0, 1.0);
    vec3 embeddedRings = inSharp * 1.48 + inHalo * 0.42;
    insideCol = mix(calmedFire, calmedFire * 0.05 + embeddedRings, ringMask * 0.98)
              + inHalo * (1.0 - ringMask) * 0.46;
  } else {
    float distCore = length(vWorldPos);
    vec3 toCore = normalize(-vWorldPos + vec3(1e-4));
    float coreFace = pow(max(dot(nWorld, toCore), 0.0), 1.4);
    float coreProx = exp(-max(distCore - 0.85, 0.0) * 1.9);
    insideCol += mix(uInternalFire, uRingBounce, 0.55) * (0.26 * coreProx * (0.25 + 0.75 * coreFace));
  }

  vec3 rimHue = mix(uBodyTint * 1.38 + uInternalFire * 0.62, vec3(0.80, 0.86, 0.95), 1.0 - isColored);
  vec3 edgeKiss = rimHue * pow(1.0 - ndotv, 2.9) * ((0.30 + 0.62 * brightBoost) * (1.0 - 0.48 * uXray));
  float specWeight = uIsCore > 0.5
    ? (0.02 + 0.98 * pow(1.0 - ndotv, 3.0)) * (1.0 - 0.82 * ringMask) * (0.25 + 0.75 * brightBoost)
    : (0.16 + 0.84 * F_outer) * (0.50 + 0.50 * brightBoost);
  vec3 finalCol = insideCol * (1.0 - F_outer * 0.20) + outerSpec * specWeight * 0.80 + edgeKiss;

  float coreAlpha = mix(max(uShellOpacity, 0.72), 0.28, uXray);
  float rayAlpha = mix(0.98, 0.56, uXray * uXray);
  float baseAlpha = uIsCore > 0.5 ? coreAlpha : rayAlpha;
  float stoneAlpha = clamp(baseAlpha + F_outer * 0.52 + ringMask, 0.0, 1.0);
  fragColor = vec4(finalCol, stoneAlpha);
}`;

const THRESH_FS = `#version 300 es
precision highp float;
in vec2 vUv;
out vec4 fragColor;
uniform sampler2D uScene;
void main() {
  vec4 s = texture(uScene, vUv);
  float luma = dot(s.rgb, vec3(0.2126, 0.7152, 0.0722));
  float knee = smoothstep(0.92, 2.10, luma);
  fragColor = vec4(s.rgb * knee, 1.0);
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

const COMPOSITE_ALPHA_FS = `#version 300 es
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
  vec4 scene = texture(uScene, vUv);
  vec3 n = texture(uScene, vUv + vec2(0.0, uTexel.y)).rgb;
  vec3 s = texture(uScene, vUv - vec2(0.0, uTexel.y)).rgb;
  vec3 e = texture(uScene, vUv + vec2(uTexel.x, 0.0)).rgb;
  vec3 w = texture(uScene, vUv - vec2(uTexel.x, 0.0)).rgb;
  vec3 blur4 = 0.25 * (n + s + e + w);
  vec3 sharp = max(vec3(0.0), scene.rgb + (scene.rgb - blur4) * 0.30);
  vec3 bloom = texture(uBloom, vUv).rgb;
  vec3 hdr = sharp + bloom * 0.38;
  vec3 col = acesFilm(hdr * 1.08);
  col = pow(col, vec3(1.0 / 2.2));
  float bloomAlpha = clamp(max(bloom.r, max(bloom.g, bloom.b)) * 1.05, 0.0, 1.0);
  float outAlpha = clamp(max(scene.a, bloomAlpha), 0.0, 1.0);
  fragColor = vec4(col, outAlpha);
}`;

interface FboTarget {
  fbo: WebGLFramebuffer;
  tex: WebGLTexture;
  rb: WebGLRenderbuffer | null;
  msaaFbo: WebGLFramebuffer | null;
  w: number;
  h: number;
}

interface SharedSnapshotEngine {
  canvas: HTMLCanvasElement;
  gl: WebGL2RenderingContext;
  pEngrave: WebGLProgram;
  pGem: WebGLProgram;
  pThresh: WebGLProgram;
  pBlur: WebGLProgram;
  pComp: WebGLProgram;
  emptyVao: WebGLVertexArrayObject;
  innerFbo: FboTarget;
  sceneFbo: FboTarget;
  bloomA: FboTarget;
  bloomB: FboTarget;
  getLoc: (prog: WebGLProgram, name: string) => WebGLUniformLocation | null;
}

let engine: SharedSnapshotEngine | null | 'failed' = null;
const snapshotCache = new Map<string, string>();

function initEngine(): SharedSnapshotEngine | null {
  if (engine === 'failed') return null;
  if (engine) return engine;
  if (typeof document === 'undefined') {
    engine = 'failed';
    return null;
  }

  const canvas = document.createElement('canvas');
  canvas.width = SNAP_SIZE;
  canvas.height = SNAP_SIZE;

  const gl = canvas.getContext('webgl2', {
    antialias: true,
    alpha: true,
    premultipliedAlpha: false,
    preserveDrawingBuffer: true,
    powerPreference: 'high-performance',
  });
  if (!gl) {
    engine = 'failed';
    return null;
  }

  const useFloat = Boolean(gl.getExtension('EXT_color_buffer_float'));

  const compile = (type: number, src: string): WebGLShader => {
    const sh = gl.createShader(type)!;
    gl.shaderSource(sh, src);
    gl.compileShader(sh);
    if (!gl.getShaderParameter(sh, gl.COMPILE_STATUS)) {
      throw new Error(gl.getShaderInfoLog(sh) ?? 'Snapshot shader compile failed');
    }
    return sh;
  };
  const link = (vs: string, fs: string): WebGLProgram => {
    const p = gl.createProgram()!;
    gl.attachShader(p, compile(gl.VERTEX_SHADER, vs));
    gl.attachShader(p, compile(gl.FRAGMENT_SHADER, fs));
    gl.linkProgram(p);
    if (!gl.getProgramParameter(p, gl.LINK_STATUS)) {
      throw new Error(gl.getProgramInfoLog(p) ?? 'Snapshot shader link failed');
    }
    return p;
  };

  const msaaSamples = Math.min(4, Number(gl.getParameter(gl.MAX_SAMPLES)) || 0);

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
    if (withMsaa && msaaSamples >= 2) {
      msaaFbo = gl.createFramebuffer()!;
      gl.bindFramebuffer(gl.FRAMEBUFFER, msaaFbo);
      const cRb = gl.createRenderbuffer()!;
      gl.bindRenderbuffer(gl.RENDERBUFFER, cRb);
      gl.renderbufferStorageMultisample(gl.RENDERBUFFER, msaaSamples, internalFmt, w, h);
      gl.framebufferRenderbuffer(gl.FRAMEBUFFER, gl.COLOR_ATTACHMENT0, gl.RENDERBUFFER, cRb);
      let dRb: WebGLRenderbuffer | null = null;
      if (withDepth) {
        dRb = gl.createRenderbuffer()!;
        gl.bindRenderbuffer(gl.RENDERBUFFER, dRb);
        gl.renderbufferStorageMultisample(gl.RENDERBUFFER, msaaSamples, gl.DEPTH_COMPONENT24, w, h);
        gl.framebufferRenderbuffer(gl.FRAMEBUFFER, gl.DEPTH_ATTACHMENT, gl.RENDERBUFFER, dRb);
      }
      if (gl.checkFramebufferStatus(gl.FRAMEBUFFER) !== gl.FRAMEBUFFER_COMPLETE) {
        gl.deleteFramebuffer(msaaFbo);
        gl.deleteRenderbuffer(cRb);
        if (dRb) gl.deleteRenderbuffer(dRb);
        msaaFbo = null;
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
    return { fbo, tex, rb, msaaFbo, w, h };
  };

  try {
    const pEngrave = link(ENGRAVE_VS, ENGRAVE_FS);
    const pGem = link(GEM_VS, GEM_FS);
    const pThresh = link(FSQ_VS, THRESH_FS);
    const pBlur = link(FSQ_VS, BLUR_FS);
    const pComp = link(FSQ_VS, COMPOSITE_ALPHA_FS);
    const emptyVao = gl.createVertexArray()!;
    const innerFbo = makeFbo(SNAP_SIZE, SNAP_SIZE, true, true);
    const sceneFbo = makeFbo(SNAP_SIZE, SNAP_SIZE, true, true);
    const bloomA = makeFbo(SNAP_SIZE >> 1, SNAP_SIZE >> 1, false, false);
    const bloomB = makeFbo(SNAP_SIZE >> 1, SNAP_SIZE >> 1, false, false);

    const uniformCache = new Map<WebGLProgram, Map<string, WebGLUniformLocation | null>>();
    const getLoc = (prog: WebGLProgram, name: string): WebGLUniformLocation | null => {
      let progMap = uniformCache.get(prog);
      if (!progMap) {
        progMap = new Map();
        uniformCache.set(prog, progMap);
      }
      if (progMap.has(name)) {
        return progMap.get(name) ?? null;
      }
      const loc = gl.getUniformLocation(prog, name);
      progMap.set(name, loc);
      return loc;
    };

    engine = {
      canvas,
      gl,
      pEngrave,
      pGem,
      pThresh,
      pBlur,
      pComp,
      emptyVao,
      innerFbo,
      sceneFbo,
      bloomA,
      bloomB,
      getLoc,
    };
    return engine;
  } catch (err) {
    console.error('Crystal snapshot engine init failed:', err);
    engine = 'failed';
    return null;
  }
}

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

/**
 * Renders (and caches) a crisp transparent-background 3D `rune-gen` crystal PNG data URL
 * using the single shared offscreen WebGL2 context.
 */
export function getCrystalSnapshotUrl(
  seed: string,
  opts?: { cut?: GemCut; palette?: PaletteKind },
): string | null {
  const cacheKey = `${seed}|${opts?.cut ?? ''}|${opts?.palette ?? ''}`;
  const cached = snapshotCache.get(cacheKey);
  if (cached) return cached;

  const eng = initEngine();
  if (!eng) return null;

  const { gl, canvas, pEngrave, pGem, pThresh, pBlur, pComp, emptyVao, innerFbo, sceneFbo, bloomA, bloomB, getLoc } =
    eng;

  const gem = generateGem(seed, opts);
  const pal = gem.palette;
  const vis = gem.visual;

  const tempMeshes: Array<{
    vao: WebGLVertexArrayObject;
    pb: WebGLBuffer;
    nb: WebGLBuffer;
    ib: WebGLBuffer;
    count: number;
  }> = [];

  const upload = (m: TriMesh) => {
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
    tempMeshes.push(gm);
    return gm;
  };

  try {
    const outerGpu = upload(gem.outerMesh);
    const corePlanes = packPlanes(gem.crystalPlanes);

    const shardCache = new Map<
      TriMesh,
      { gpu: ReturnType<typeof upload>; planesArr: Float32Array; planeCount: number }
    >();
    const gpuShards = gem.floatingShards.map((sh) => {
      let item = shardCache.get(sh.mesh);
      if (!item) {
        const sp = packPlanes(sh.planes);
        item = { gpu: upload(sh.mesh), planesArr: sp.arr, planeCount: sp.count };
        shardCache.set(sh.mesh, item);
      }
      return {
        mesh: item.gpu,
        planesArr: item.planesArr,
        planeCount: item.planeCount,
        anchor: sh.anchor,
        euler: sh.restEuler,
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
      inlay: upload(r.inlayMesh),
      band: upload(r.bandMesh),
      runes: upload(r.runesMesh),
    }));

    const gpuSigil = upload(gem.engraving.coreSigilMesh);
    const gpuHeart = upload(gem.engraving.heartCoreMesh);

    const rb = new Float32Array([
      pal.ringColors.reduce((a, c) => a + c[0], 0) / 5,
      pal.ringColors.reduce((a, c) => a + c[1], 0) / 5,
      pal.ringColors.reduce((a, c) => a + c[2], 0) / 5,
    ]);

    // Deterministic sculptural camera angle per crystal
    const yaw = 0.25 + ((gem.pubkey[0] / 255) - 0.5) * 0.9;
    const pitch = 0.18 + ((gem.pubkey[1] / 255) - 0.5) * 0.35;
    let maxR = 1.1;
    const scanMesh = (positions: ArrayLike<number>): number => {
      let m2 = 0;
      for (let i = 0; i < positions.length; i += 3) {
        const r2 =
          positions[i] * positions[i] +
          positions[i + 1] * positions[i + 1] +
          positions[i + 2] * positions[i + 2];
        if (r2 > m2) m2 = r2;
      }
      return Math.sqrt(m2);
    };
    maxR = Math.max(maxR, scanMesh(gem.outerMesh.positions));
    for (const sh of gem.floatingShards) {
      const aR = Math.hypot(sh.anchor[0], sh.anchor[1], sh.anchor[2]);
      const sR = scanMesh(sh.mesh.positions);
      maxR = Math.max(maxR, aR + sR);
    }
    const dist = Math.max(6.95, (maxR + 0.1) / Math.sin((38 * Math.PI) / 360));
    const ringPhase = 1.4 + (gem.pubkey[2] / 255) * 4.0;
    const t = 2.2;

    const proj = mat4Perspective((38 * Math.PI) / 180, 1.0, 0.1, 30.0);
    const view = mat4Translate(0, 0, -dist);
    const gemModel = mat4Mul(mat4RotX(pitch), mat4RotY(yaw));
    const localCam = mat3TransposeMulVec(gemModel, 0, 0, dist);

    const resolveFbo = (t: FboTarget) => {
      if (!t.msaaFbo) return;
      gl.bindFramebuffer(gl.READ_FRAMEBUFFER, t.msaaFbo);
      gl.bindFramebuffer(gl.DRAW_FRAMEBUFFER, t.fbo);
      gl.blitFramebuffer(0, 0, t.w, t.h, 0, 0, t.w, t.h, gl.COLOR_BUFFER_BIT, gl.NEAREST);
      gl.bindFramebuffer(gl.READ_FRAMEBUFFER, null);
      gl.bindFramebuffer(gl.DRAW_FRAMEBUFFER, null);
    };

    // PASS 1: 5 Astrolabe Rings + Central 3D Bindrune -> innerFbo (4x MSAA)
    gl.bindFramebuffer(gl.FRAMEBUFFER, innerFbo.msaaFbo ?? innerFbo.fbo);
    gl.viewport(0, 0, innerFbo.w, innerFbo.h);
    gl.clearColor(0, 0, 0, 0);
    gl.clear(gl.COLOR_BUFFER_BIT | gl.DEPTH_BUFFER_BIT);
    gl.enable(gl.DEPTH_TEST);
    gl.depthMask(true);
    gl.disable(gl.BLEND);
    gl.disable(gl.CULL_FACE);

    gl.useProgram(pEngrave);
    const drawEng = (
      gpuMesh: ReturnType<typeof upload>,
      model: Float32Array,
      color: number[],
      hotCore: number[],
      intensity: number,
      halfH: number,
      mode: number,
      ringInfo: (typeof gpuRings)[number] | null,
      hueShift: number,
    ) => {
      gl.uniformMatrix4fv(getLoc(pEngrave, 'uModel'), false, model);
      gl.uniformMatrix4fv(getLoc(pEngrave, 'uView'), false, view);
      gl.uniformMatrix4fv(getLoc(pEngrave, 'uProj'), false, proj);
      gl.uniform3fv(getLoc(pEngrave, 'uColor'), color);
      gl.uniform3fv(getLoc(pEngrave, 'uHotCore'), hotCore);
      gl.uniform1f(getLoc(pEngrave, 'uIntensity'), intensity);
      gl.uniform1f(getLoc(pEngrave, 'uCamDist'), dist);
      gl.uniform1f(getLoc(pEngrave, 'uDensity'), vis.density);
      gl.uniform1f(getLoc(pEngrave, 'uHalfH'), halfH);
      gl.uniform1f(getLoc(pEngrave, 'uTime'), t);
      gl.uniform1f(getLoc(pEngrave, 'uHueShift'), hueShift);
      gl.uniform1i(getLoc(pEngrave, 'uMode'), mode);
      gl.uniform1f(getLoc(pEngrave, 'uMorphTime'), ringPhase);
      gl.uniform1f(getLoc(pEngrave, 'uMorphScale'), vis.morphScale);
      if (ringInfo) {
        gl.uniform1i(getLoc(pEngrave, 'uIsRing'), 1);
        gl.uniform1f(getLoc(pEngrave, 'uRingRadius'), ringInfo.radius);
        gl.uniform3fv(getLoc(pEngrave, 'uSizeMorph'), ringInfo.sizeMorph);
        gl.uniform3fv(getLoc(pEngrave, 'uOvalMorph'), ringInfo.ovalMorph);
        gl.uniform3fv(getLoc(pEngrave, 'uMobiusMorph'), ringInfo.mobiusMorph);
      } else {
        gl.uniform1i(getLoc(pEngrave, 'uIsRing'), 0);
        gl.uniform1f(getLoc(pEngrave, 'uRingRadius'), 0.3);
        gl.uniform3f(getLoc(pEngrave, 'uSizeMorph'), 0, 0, 0);
        gl.uniform3f(getLoc(pEngrave, 'uOvalMorph'), 0, 0, 0);
        gl.uniform3f(getLoc(pEngrave, 'uMobiusMorph'), 0, 0, 0);
      }
      gl.bindVertexArray(gpuMesh.vao);
      gl.drawElements(gl.TRIANGLES, gpuMesh.count, gl.UNSIGNED_INT, 0);
    };

    for (let rIdx = 0; rIdx < gpuRings.length; rIdx += 1) {
      const ring = gpuRings[rIdx];
      const tf = ring.tumbleFreq;
      const tp = ring.tumblePhase;
      const rx = ringPhase * tf[0] * 0.55 + Math.sin(ringPhase * tf[1] + tp[0]) * 0.72 * vis.morphScale;
      const ry = ringPhase * tf[1] * 0.48 + Math.cos(ringPhase * tf[2] + tp[1]) * 0.68 * vis.morphScale;
      const rz = ringPhase * tf[2] * 0.42 + Math.sin(ringPhase * tf[0] * 0.8 + tp[2]) * 0.62 * vis.morphScale;
      const ringModel = mat4Mul(
        gemModel,
        mat4Mul(mat4FromEulerXYZ(rx, ry, rz), mat4Mul(mat4FromAxisAngle(ring.axis, ringPhase * ring.speed), ring.tiltMat)),
      );
      const hueShift = ringPhase * ring.hueShiftSpeed * vis.colorShift;
      drawEng(ring.inlay, ringModel, pal.ringColors[rIdx], [1, 0.99, 0.96], 1.15, ring.halfH, 2, ring, hueShift);
      drawEng(ring.band, ringModel, pal.ringMetals[rIdx], pal.ringColors[rIdx], 1.35, ring.halfH, 1, ring, hueShift);
      drawEng(ring.runes, ringModel, pal.ringColors[rIdx], [1, 0.99, 0.98], (1.82 - rIdx * 0.04) * vis.ringGlow, ring.halfH, 0, ring, hueShift);
    }

    const coreModel = mat4Mul(gemModel, mat4RotY(ringPhase * 0.35));
    drawEng(gpuSigil, coreModel, pal.coreGlow, [1, 1, 1], 1.75 * vis.ringGlow, 0.25, 0, null, 0.2);
    drawEng(gpuHeart, coreModel, pal.ringColors[1], pal.coreGlow, 1.45 * vis.ringGlow, 0.25, 1, null, 0.2);
    resolveFbo(innerFbo);

    // PASS 2: Transparent-alpha 3D TIR Crystal Core + Shards -> sceneFbo (4x MSAA)
    gl.bindFramebuffer(gl.FRAMEBUFFER, sceneFbo.msaaFbo ?? sceneFbo.fbo);
    gl.viewport(0, 0, sceneFbo.w, sceneFbo.h);
    gl.clearColor(0, 0, 0, 0);
    gl.clear(gl.COLOR_BUFFER_BIT | gl.DEPTH_BUFFER_BIT);
    gl.enable(gl.DEPTH_TEST);
    gl.depthMask(true);
    gl.enable(gl.CULL_FACE);
    gl.cullFace(gl.BACK);
    gl.enable(gl.BLEND);
    gl.blendFuncSeparate(gl.SRC_ALPHA, gl.ONE_MINUS_SRC_ALPHA, gl.ONE, gl.ONE_MINUS_SRC_ALPHA);

    gl.useProgram(pGem);
    gl.activeTexture(gl.TEXTURE0);
    gl.bindTexture(gl.TEXTURE_2D, innerFbo.tex);
    gl.uniform1i(getLoc(pGem, 'uInnerTex'), 0);
    gl.uniform2f(getLoc(pGem, 'uResolution'), sceneFbo.w, sceneFbo.h);
    gl.uniformMatrix4fv(getLoc(pGem, 'uView'), false, view);
    gl.uniformMatrix4fv(getLoc(pGem, 'uProj'), false, proj);
    gl.uniform3fv(getLoc(pGem, 'uBodyTint'), pal.bodyTint);
    gl.uniform3fv(getLoc(pGem, 'uEdgeDeep'), pal.edgeDeep);
    gl.uniform3fv(getLoc(pGem, 'uInternalFire'), pal.internalFire);
    gl.uniform3fv(getLoc(pGem, 'uRingBounce'), rb);
    gl.uniform1f(getLoc(pGem, 'uIor'), pal.ior);
    gl.uniform1f(getLoc(pGem, 'uDispersion'), pal.dispersion);
    gl.uniform1f(getLoc(pGem, 'uDensity'), vis.density);
    gl.uniform1f(getLoc(pGem, 'uCrystalBright'), vis.crystalBright);
    gl.uniform1f(getLoc(pGem, 'uShellOpacity'), vis.shellOpacity);
    gl.uniform1f(getLoc(pGem, 'uXray'), vis.xray);
    gl.uniform1f(getLoc(pGem, 'uFireScale'), vis.fireScale);

    const pieces = [
      {
        mesh: outerGpu,
        planesArr: corePlanes.arr,
        planeCount: corePlanes.count,
        model: gemModel,
        localCam,
        isCore: 1.0,
        isSphere: gem.coreIsSphere ? 1.0 : 0.0,
        sphereRadius: gem.coreSphereRadius || 0.94,
        vz: -dist,
      },
    ];

    for (const sh of gpuShards) {
      const [ax, ay, az] = sh.anchor;
      const shModel = mat4Mul(
        gemModel,
        mat4Mul(mat4Translate(ax, ay, az), mat4FromEulerXYZ(sh.euler[0], sh.euler[1], sh.euler[2])),
      );
      const wp = mat4TransformPoint(gemModel, ax, ay, az);
      const shLocalCam = mat3TransposeMulVec(shModel, -wp[0], -wp[1], dist - wp[2]);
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
      gl.uniform4fv(getLoc(pGem, 'uPlanes'), pc.planesArr);
      gl.uniform1i(getLoc(pGem, 'uPlaneCount'), pc.planeCount);
      gl.uniform1f(getLoc(pGem, 'uIsCore'), pc.isCore);
      gl.uniform1f(getLoc(pGem, 'uIsSphere'), pc.isSphere);
      gl.uniform1f(getLoc(pGem, 'uSphereRadius'), pc.sphereRadius);
      gl.uniformMatrix4fv(getLoc(pGem, 'uModel'), false, pc.model);
      gl.uniform3fv(getLoc(pGem, 'uLocalCamPos'), pc.localCam);
      gl.bindVertexArray(pc.mesh.vao);
      gl.drawElements(gl.TRIANGLES, pc.mesh.count, gl.UNSIGNED_INT, 0);
    }

    gl.disable(gl.CULL_FACE);
    gl.disable(gl.BLEND);
    gl.disable(gl.DEPTH_TEST);
    resolveFbo(sceneFbo);

    // PASS 3: Selective HDR Bloom
    gl.bindFramebuffer(gl.FRAMEBUFFER, bloomA.fbo);
    gl.viewport(0, 0, bloomA.w, bloomA.h);
    gl.useProgram(pThresh);
    gl.activeTexture(gl.TEXTURE1);
    gl.bindTexture(gl.TEXTURE_2D, null);
    gl.activeTexture(gl.TEXTURE0);
    gl.bindTexture(gl.TEXTURE_2D, sceneFbo.tex);
    gl.uniform1i(getLoc(pThresh, 'uScene'), 0);
    gl.bindVertexArray(emptyVao);
    gl.drawArrays(gl.TRIANGLES, 0, 3);

    gl.useProgram(pBlur);
    gl.uniform1i(getLoc(pBlur, 'uTex'), 0);
    for (let pass = 0; pass < 2; pass += 1) {
      const spread = pass === 0 ? 1.0 : 1.75;
      gl.bindFramebuffer(gl.FRAMEBUFFER, bloomB.fbo);
      gl.bindTexture(gl.TEXTURE_2D, bloomA.tex);
      gl.uniform2f(getLoc(pBlur, 'uDir'), spread / bloomA.w, 0);
      gl.drawArrays(gl.TRIANGLES, 0, 3);

      gl.bindFramebuffer(gl.FRAMEBUFFER, bloomA.fbo);
      gl.bindTexture(gl.TEXTURE_2D, bloomB.tex);
      gl.uniform2f(getLoc(pBlur, 'uDir'), 0, spread / bloomA.h);
      gl.drawArrays(gl.TRIANGLES, 0, 3);
    }

    // PASS 4: Transparent-alpha Crisp ACES Filmic Composite to offscreen canvas
    gl.bindFramebuffer(gl.FRAMEBUFFER, null);
    gl.viewport(0, 0, SNAP_SIZE, SNAP_SIZE);
    gl.clearColor(0, 0, 0, 0);
    gl.clear(gl.COLOR_BUFFER_BIT);
    gl.useProgram(pComp);
    gl.activeTexture(gl.TEXTURE0);
    gl.bindTexture(gl.TEXTURE_2D, sceneFbo.tex);
    gl.uniform1i(getLoc(pComp, 'uScene'), 0);
    gl.activeTexture(gl.TEXTURE1);
    gl.bindTexture(gl.TEXTURE_2D, bloomA.tex);
    gl.uniform1i(getLoc(pComp, 'uBloom'), 1);
    gl.uniform2f(getLoc(pComp, 'uTexel'), 1.0 / SNAP_SIZE, 1.0 / SNAP_SIZE);
    gl.drawArrays(gl.TRIANGLES, 0, 3);

    gl.finish();
    const dataUrl = canvas.toDataURL('image/png');
    // True single-entry LRU eviction instead of wiping all 120 cached crystal snapshots!
    if (snapshotCache.size >= 120) {
      const oldestKey = snapshotCache.keys().next().value;
      if (oldestKey !== undefined) snapshotCache.delete(oldestKey);
    }
    snapshotCache.set(cacheKey, dataUrl);
    return dataUrl;
  } finally {
    gl.bindVertexArray(null);
    for (const m of tempMeshes) {
      gl.deleteVertexArray(m.vao);
      gl.deleteBuffer(m.pb);
      gl.deleteBuffer(m.nb);
      gl.deleteBuffer(m.ib);
    }
  }
}
