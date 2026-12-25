/**
 * Exact 1:1 TypeScript port of `rune-gen/src/hash.rs`:
 * FIPS 180-4 SHA-256, 32-byte public-key hex helpers, and exact 64-bit Xoshiro256** PRNG
 * using BigInt so every seed/pubkey produces the exact same crystal cut, palette, 5 rings,
 * and central 3D Bindrune as the Rust `rune-gen` binary.
 */

const SHA256_K = new Uint32Array([
  0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
  0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
  0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
  0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
  0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
  0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
  0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
  0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
]);

const textEncoder = new TextEncoder();

function rotr32(x: number, n: number): number {
  return ((x >>> n) | (x << (32 - n))) >>> 0;
}

export function sha256(data: Uint8Array): Uint8Array {
  const h = new Uint32Array([
    0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a,
    0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
  ]);

  const bitLen = BigInt(data.length) * 8n;
  const rem = (data.length + 1) % 64;
  const padZero = rem <= 56 ? 56 - rem : 64 + 56 - rem;
  const padded = new Uint8Array(data.length + 1 + padZero + 8);
  padded.set(data, 0);
  padded[data.length] = 0x80;

  const dv = new DataView(padded.buffer);
  dv.setUint32(padded.length - 8, Number((bitLen >> 32n) & 0xffffffffn), false);
  dv.setUint32(padded.length - 4, Number(bitLen & 0xffffffffn), false);

  const w = new Uint32Array(64);
  for (let offset = 0; offset < padded.length; offset += 64) {
    for (let i = 0; i < 16; i += 1) {
      w[i] = dv.getUint32(offset + i * 4, false);
    }
    for (let i = 16; i < 64; i += 1) {
      const s0 = (rotr32(w[i - 15], 7) ^ rotr32(w[i - 15], 18) ^ (w[i - 15] >>> 3)) >>> 0;
      const s1 = (rotr32(w[i - 2], 17) ^ rotr32(w[i - 2], 19) ^ (w[i - 2] >>> 10)) >>> 0;
      w[i] = (w[i - 16] + s0 + w[i - 7] + s1) >>> 0;
    }

    let a = h[0];
    let b = h[1];
    let c = h[2];
    let d = h[3];
    let e = h[4];
    let f = h[5];
    let g = h[6];
    let hh = h[7];

    for (let i = 0; i < 64; i += 1) {
      const s1 = (rotr32(e, 6) ^ rotr32(e, 11) ^ rotr32(e, 25)) >>> 0;
      const ch = ((e & f) ^ (~e & g)) >>> 0;
      const temp1 = (hh + s1 + ch + SHA256_K[i] + w[i]) >>> 0;
      const s0 = (rotr32(a, 2) ^ rotr32(a, 13) ^ rotr32(a, 22)) >>> 0;
      const maj = ((a & b) ^ (a & c) ^ (b & c)) >>> 0;
      const temp2 = (s0 + maj) >>> 0;

      hh = g;
      g = f;
      f = e;
      e = (d + temp1) >>> 0;
      d = c;
      c = b;
      b = a;
      a = (temp1 + temp2) >>> 0;
    }

    h[0] = (h[0] + a) >>> 0;
    h[1] = (h[1] + b) >>> 0;
    h[2] = (h[2] + c) >>> 0;
    h[3] = (h[3] + d) >>> 0;
    h[4] = (h[4] + e) >>> 0;
    h[5] = (h[5] + f) >>> 0;
    h[6] = (h[6] + g) >>> 0;
    h[7] = (h[7] + hh) >>> 0;
  }

  const out = new Uint8Array(32);
  const outView = new DataView(out.buffer);
  for (let i = 0; i < 8; i += 1) {
    outView.setUint32(i * 4, h[i], false);
  }
  return out;
}

export function utf8Bytes(str: string): Uint8Array {
  return textEncoder.encode(str);
}

function hexNibble(code: number): number {
  if (code >= 48 && code <= 57) return code - 48;
  if (code >= 97 && code <= 102) return code - 97 + 10;
  if (code >= 65 && code <= 70) return code - 65 + 10;
  return -1;
}

export function parseHex32(input: string): Uint8Array | null {
  const trimmed = input.trim();
  const clean = trimmed.startsWith('0x') ? trimmed.slice(2) : trimmed;
  if (clean.length !== 64) return null;
  const out = new Uint8Array(32);
  for (let i = 0; i < 32; i += 1) {
    const hi = hexNibble(clean.charCodeAt(i * 2));
    const lo = hexNibble(clean.charCodeAt(i * 2 + 1));
    if (hi < 0 || lo < 0) return null;
    out[i] = (hi << 4) | lo;
  }
  return out;
}

export function resolvePubkey(seedOrHex: string): Uint8Array {
  return parseHex32(seedOrHex) ?? sha256(utf8Bytes(seedOrHex));
}

export function toHex32(bytes: Uint8Array): string {
  let s = '';
  for (let i = 0; i < 32; i += 1) {
    s += bytes[i].toString(16).padStart(2, '0');
  }
  return s;
}

const MASK64 = 0xffffffffffffffffn;
const GOLDEN = 0x9e3779b97f4a7c15n;

function rotl64(x: bigint, k: bigint): bigint {
  return (((x << k) & MASK64) | (x >> (64n - k))) & MASK64;
}

function splitmix64(xIn: bigint): bigint {
  const x = (xIn + GOLDEN) & MASK64;
  let z = x;
  z = ((z ^ (z >> 30n)) * 0xbf58476d1ce4e5b9n) & MASK64;
  z = ((z ^ (z >> 27n)) * 0x94d049bb133111ebn) & MASK64;
  return (z ^ (z >> 31n)) & MASK64;
}

function readU64Le(bytes: Uint8Array, offset: number): bigint {
  let v = 0n;
  for (let i = 7; i >= 0; i -= 1) {
    v = (v << 8n) | BigInt(bytes[offset + i]);
  }
  return v;
}

function writeU64Le(out: Uint8Array, offset: number, v: bigint): void {
  let cur = v;
  for (let i = 0; i < 8; i += 1) {
    out[offset + i] = Number(cur & 0xffn);
    cur >>= 8n;
  }
}

const INV_2_53 = 1.0 / 9007199254740992.0;

/** Deterministic Xoshiro256** PRNG matching `rune-gen/src/hash.rs` bit-for-bit. */
export class SeedRng {
  private s: [bigint, bigint, bigint, bigint];

  constructor(s: [bigint, bigint, bigint, bigint]) {
    this.s = s;
  }

  static fromBytes(bytes: Uint8Array): SeedRng {
    const s: [bigint, bigint, bigint, bigint] = [0n, 0n, 0n, 0n];
    for (let i = 0; i < 4; i += 1) {
      const raw = readU64Le(bytes, i * 8);
      const mix = (GOLDEN * BigInt(i + 1)) & MASK64;
      s[i] = splitmix64(raw ^ mix);
    }
    if (s[0] === 0n && s[1] === 0n && s[2] === 0n && s[3] === 0n) {
      s[0] = 1n;
    }
    return new SeedRng(s);
  }

  fork(domain: string): SeedRng {
    const domBytes = utf8Bytes(domain);
    const buf = new Uint8Array(32 + domBytes.length);
    for (let i = 0; i < 4; i += 1) {
      writeU64Le(buf, i * 8, this.s[i]);
    }
    buf.set(domBytes, 32);
    return SeedRng.fromBytes(sha256(buf));
  }

  nextU64(): bigint {
    const s = this.s;
    const result = (rotl64((s[1] * 5n) & MASK64, 7n) * 9n) & MASK64;
    const t = (s[1] << 17n) & MASK64;
    s[2] ^= s[0];
    s[3] ^= s[1];
    s[1] ^= s[2];
    s[0] ^= s[3];
    s[2] ^= t;
    s[3] = rotl64(s[3], 45n);
    return result;
  }

  nextF64(): number {
    return Number(this.nextU64() >> 11n) * INV_2_53;
  }

  rangeF64(min: number, max: number): number {
    return min + (max - min) * this.nextF64();
  }

  rangeUsize(bound: number): number {
    if (bound <= 1) return 0;
    return Number(this.nextU64() % BigInt(bound));
  }

  chance(prob: number): boolean {
    return this.nextF64() < prob;
  }
}
