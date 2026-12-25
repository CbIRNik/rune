#!/usr/bin/env node
/**
 * Generates a crisp, macOS-native 1024x1024 pitch-black obsidian & antique-gold faceted
 * crystal icon for Rune (`packaging/macos/Rune.icns`) using zero external dependencies.
 */
import fs from 'node:fs';
import path from 'node:path';
import zlib from 'node:zlib';
import { fileURLToPath } from 'node:url';

const __dirname = path.dirname(fileURLToPath(import.meta.url));

// Minimal CRC32 + PNG writer
const CRC_TABLE = new Uint32Array(256);
for (let i = 0; i < 256; i++) {
  let c = i;
  for (let k = 0; k < 8; k++) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1;
  CRC_TABLE[i] = c >>> 0;
}
function crc32(buf) {
  let c = 0xffffffff;
  for (let i = 0; i < buf.length; i++) c = CRC_TABLE[(c ^ buf[i]) & 0xff] ^ (c >>> 8);
  return (c ^ 0xffffffff) >>> 0;
}
function pngChunk(type, data) {
  const len = Buffer.alloc(4);
  len.writeUInt32BE(data.length, 0);
  const typeBuf = Buffer.from(type, 'ascii');
  const crc = Buffer.alloc(4);
  crc.writeUInt32BE(crc32(Buffer.concat([typeBuf, data])), 0);
  return Buffer.concat([len, typeBuf, data, crc]);
}
function encodeRgbaPng(width, height, rgba) {
  const ihdr = Buffer.alloc(13);
  ihdr.writeUInt32BE(width, 0);
  ihdr.writeUInt32BE(height, 4);
  ihdr[8] = 8; // bit depth
  ihdr[9] = 6; // RGBA
  ihdr[10] = 0;
  ihdr[11] = 0;
  ihdr[12] = 0;

  const stride = width * 4;
  const raw = Buffer.alloc(height * (stride + 1));
  for (let y = 0; y < height; y++) {
    raw[y * (stride + 1)] = 0; // filter None
    rgba.copy(raw, y * (stride + 1) + 1, y * stride, (y + 1) * stride);
  }
  const compressed = zlib.deflateSync(raw, { level: 9 });
  return Buffer.concat([
    Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]),
    pngChunk('IHDR', ihdr),
    pngChunk('IDAT', compressed),
    pngChunk('IEND', Buffer.alloc(0)),
  ]);
}

function clamp(v, lo, hi) {
  return v < lo ? lo : v > hi ? hi : v;
}
function smoothstep(e0, e1, x) {
  const t = clamp((x - e0) / (e1 - e0), 0, 1);
  return t * t * (3 - 2 * t);
}

// Point-in-triangle + barycentric shading helper
function pointInTri(px, py, ax, ay, bx, by, cx, cy) {
  const v0x = cx - ax;
  const v0y = cy - ay;
  const v1x = bx - ax;
  const v1y = by - ay;
  const v2x = px - ax;
  const v2y = py - ay;
  const dot00 = v0x * v0x + v0y * v0y;
  const dot01 = v0x * v1x + v0y * v1y;
  const dot02 = v0x * v2x + v0y * v2y;
  const dot11 = v1x * v1x + v1y * v1y;
  const dot12 = v1x * v2x + v1y * v2y;
  const inv = 1 / (dot00 * dot11 - dot01 * dot01);
  const u = (dot11 * dot02 - dot01 * dot12) * inv;
  const v = (dot00 * dot12 - dot01 * dot02) * inv;
  return u >= 0 && v >= 0 && u + v <= 1;
}

function distToSegment(px, py, ax, ay, bx, by) {
  const dx = bx - ax;
  const dy = by - ay;
  const len2 = dx * dx + dy * dy;
  const t = len2 > 0 ? clamp(((px - ax) * dx + (py - ay) * dy) / len2, 0, 1) : 0;
  const cx = ax + t * dx;
  const cy = ay + t * dy;
  return Math.hypot(px - cx, py - cy);
}

// Faceted octahedral crystal geometry (normalized coords in [-1, 1])
const TOP = [0, -0.58];
const BOT = [0, 0.58];
const L_UP = [-0.30, -0.22];
const R_UP = [0.30, -0.22];
const L_DN = [-0.30, 0.22];
const R_DN = [0.30, 0.22];
const MID_L = [-0.12, -0.02];
const MID_R = [0.12, -0.02];
const CENTER = [0, 0.04];

// Facets: [a, b, c, [r, g, b]]
const FACETS = [
  // Upper crown facets (warm obsidian-gold specular reflections)
  [TOP, L_UP, MID_L, [224, 194, 126]],
  [TOP, MID_L, MID_R, [246, 224, 168]],
  [TOP, MID_R, R_UP, [178, 146, 86]],
  // Mid girdle facets
  [L_UP, L_DN, MID_L, [140, 112, 62]],
  [MID_L, L_DN, CENTER, [196, 164, 102]],
  [MID_L, CENTER, MID_R, [232, 204, 138]],
  [MID_R, CENTER, R_DN, [132, 106, 58]],
  [R_UP, MID_R, R_DN, [98, 78, 42]],
  // Lower pavilion facets
  [L_DN, BOT, CENTER, [112, 88, 48]],
  [CENTER, BOT, R_DN, [74, 58, 32]],
];

const EDGES = [
  [TOP, L_UP], [TOP, R_UP], [L_UP, L_DN], [R_UP, R_DN],
  [L_DN, BOT], [R_DN, BOT], [TOP, MID_L], [TOP, MID_R],
  [L_UP, MID_L], [R_UP, MID_R], [MID_L, MID_R], [MID_L, CENTER],
  [MID_R, CENTER], [L_DN, CENTER], [R_DN, CENTER], [CENTER, BOT],
];

// Signed distance for macOS Big Sur / Sonoma superellipse squircle
function squircleSdf(nx, ny) {
  const ax = Math.abs(nx);
  const ay = Math.abs(ny);
  const p = 5.0;
  const r = 0.805; // Apple HIG icon safe-zone (~824px inside 1024px canvas)
  return Math.pow(Math.pow(ax, p) + Math.pow(ay, p), 1 / p) - r;
}

function samplePixel(nx, ny) {
  const d = squircleSdf(nx, ny);
  if (d > 0.025) return [0, 0, 0, 0];

  // Soft outer drop shadow in transparent margin
  if (d > 0) {
    const shadowAlpha = (1 - smoothstep(0, 0.025, d)) * 0.42;
    return [0, 0, 0, shadowAlpha * 255];
  }

  // Inside the macOS squircle: pitch-black obsidian radial depth
  const rad = Math.hypot(nx, ny);
  let r = 7 + (1 - clamp(rad * 1.15, 0, 1)) * 11;
  let g = 7 + (1 - clamp(rad * 1.15, 0, 1)) * 10;
  let b = 8 + (1 - clamp(rad * 1.15, 0, 1)) * 9;

  // Subtle warm gold ambient aura right behind the crystal
  const aura = Math.exp(-(rad * rad) / 0.16);
  r += aura * 34;
  g += aura * 26;
  b += aura * 12;

  // Crisp 1-px-equivalent hairline antique-gold inner rim along the squircle edge
  const rimDist = Math.abs(d + 0.012);
  const rim = 1 - smoothstep(0.0, 0.009, rimDist);
  const rimShade = 0.45 + 0.55 * clamp(-ny * 0.8 + 0.5, 0, 1);
  r += rim * 168 * rimShade;
  g += rim * 138 * rimShade;
  b += rim * 76 * rimShade;

  // Faceted crystal body
  let hitCrystal = false;
  for (const [a, bPt, c, col] of FACETS) {
    if (pointInTri(nx, ny, a[0], a[1], bPt[0], bPt[1], c[0], c[1])) {
      // Subtle vertical facet sheen
      const sheen = 0.90 + 0.16 * clamp(-ny + 0.3, 0, 1);
      r = col[0] * sheen;
      g = col[1] * sheen;
      b = col[2] * sheen;
      hitCrystal = true;
      break;
    }
  }

  // Crisp bright bevel edges on the crystal
  let minEdge = 99;
  for (const [a, bPt] of EDGES) {
    const de = distToSegment(nx, ny, a[0], a[1], bPt[0], bPt[1]);
    if (de < minEdge) minEdge = de;
  }
  if (minEdge < 0.011) {
    const k = 1 - smoothstep(0.002, 0.011, minEdge);
    const boost = hitCrystal ? 0.55 : 0.85;
    r = r * (1 - k * boost) + 252 * (k * boost);
    g = g * (1 - k * boost) + 234 * (k * boost);
    b = b * (1 - k * boost) + 186 * (k * boost);
  }

  // Soft anti-aliased squircle mask edge
  const edgeAlpha = 1 - smoothstep(-0.004, 0.002, d);
  return [clamp(r, 0, 255), clamp(g, 0, 255), clamp(b, 0, 255), edgeAlpha * 255];
}

function renderIconPng(size) {
  const rgba = Buffer.alloc(size * size * 4);
  const offsets = size <= 64 ? [-0.33, 0, 0.33] : [-0.25, 0.25];
  const sampleCount = offsets.length * offsets.length;

  for (let y = 0; y < size; y++) {
    for (let x = 0; x < size; x++) {
      let sr = 0, sg = 0, sb = 0, sa = 0;
      for (const oy of offsets) {
        for (const ox of offsets) {
          const nx = ((x + 0.5 + ox) / size) * 2 - 1;
          const ny = ((y + 0.5 + oy) / size) * 2 - 1;
          const [r, g, b, a] = samplePixel(nx, ny);
          sr += r * a;
          sg += g * a;
          sb += b * a;
          sa += a;
        }
      }
      const idx = (y * size + x) * 4;
      if (sa > 0.001) {
        rgba[idx] = Math.round(sr / sa);
        rgba[idx + 1] = Math.round(sg / sa);
        rgba[idx + 2] = Math.round(sb / sa);
        rgba[idx + 3] = Math.round(sa / sampleCount);
      }
    }
  }
  return encodeRgbaPng(size, size, rgba);
}

console.log('Rendering multi-resolution supersampled Rune icons (.icns, .png, .ico)...');
const pngBySize = new Map();
for (const px of [16, 32, 48, 64, 128, 256, 512, 1024]) {
  pngBySize.set(px, renderIconPng(px));
}

// 1. macOS ICNS (OSType PNG chunks)
const ICNS_ENTRIES = [
  ['icp4', 16],   // 16x16
  ['ic11', 32],   // 16x16@2x
  ['icp5', 32],   // 32x32
  ['ic12', 64],   // 32x32@2x
  ['icp6', 64],   // 64x64
  ['ic07', 128],  // 128x128
  ['ic13', 256],  // 128x128@2x
  ['ic08', 256],  // 256x256
  ['ic14', 512],  // 256x256@2x
  ['ic09', 512],  // 512x512
  ['ic10', 1024], // 512x512@2x (1024x1024)
];

const chunks = ICNS_ENTRIES.map(([type, px]) => {
  const data = pngBySize.get(px);
  const header = Buffer.alloc(8);
  header.write(type, 0, 4, 'ascii');
  header.writeUInt32BE(8 + data.length, 4);
  return Buffer.concat([header, data]);
});

const body = Buffer.concat(chunks);
const fileHeader = Buffer.alloc(8);
fileHeader.write('icns', 0, 4, 'ascii');
fileHeader.writeUInt32BE(8 + body.length, 4);

const icnsOut = path.join(__dirname, 'Rune.icns');
fs.writeFileSync(icnsOut, Buffer.concat([fileHeader, body]));
fs.rmSync(path.join(__dirname, 'Rune-1024.png'), { force: true });
fs.rmSync(path.join(__dirname, 'Rune.iconset'), { recursive: true, force: true });
console.log(`Generated ${icnsOut} (${(8 + body.length)} bytes)`);

// 2. Linux PNG (512x512)
const linuxDir = path.resolve(__dirname, '../linux');
fs.mkdirSync(linuxDir, { recursive: true });
const linuxPngOut = path.join(linuxDir, 'rune.png');
fs.writeFileSync(linuxPngOut, pngBySize.get(512));
console.log(`Generated ${linuxPngOut}`);

// 3. Windows multi-size PNG-in-ICO (16, 32, 48, 64, 128, 256)
const winDir = path.resolve(__dirname, '../windows');
fs.mkdirSync(winDir, { recursive: true });
const icoSizes = [16, 32, 48, 64, 128, 256];
const icoHeader = Buffer.alloc(6);
icoHeader.writeUInt16LE(0, 0);               // reserved
icoHeader.writeUInt16LE(1, 2);               // type = ICO
icoHeader.writeUInt16LE(icoSizes.length, 4); // count

let offset = 6 + icoSizes.length * 16;
const dirEntries = [];
const icoImages = [];
for (const px of icoSizes) {
  const img = pngBySize.get(px);
  const entry = Buffer.alloc(16);
  entry[0] = px >= 256 ? 0 : px;
  entry[1] = px >= 256 ? 0 : px;
  entry[2] = 0; // palette
  entry[3] = 0; // reserved
  entry.writeUInt16LE(1, 4);  // color planes
  entry.writeUInt16LE(32, 6); // bpp
  entry.writeUInt32LE(img.length, 8);
  entry.writeUInt32LE(offset, 12);
  dirEntries.push(entry);
  icoImages.push(img);
  offset += img.length;
}
const winIcoOut = path.join(winDir, 'rune.ico');
fs.writeFileSync(winIcoOut, Buffer.concat([icoHeader, ...dirEntries, ...icoImages]));
console.log(`Generated ${winIcoOut}`);
