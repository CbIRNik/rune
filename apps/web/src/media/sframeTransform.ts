/**
 * Real WebRTC Encoded Insertable Streams SFrame E2EE frame transform (AES-256-GCM).
 *
 * Frame layout (13-byte compact header + AES-GCM ciphertext + 16-byte tag):
 *   [0]     magic byte `0x52` ('R')
 *   [1]     version `0x01`
 *   [2]     keyEpoch (u8)
 *   [3..8]  5-byte random per-sender session salt (prevents AES-GCM nonce collisions across peers sharing an MLS key!)
 *   [8..13] 5-byte (40-bit) monotonic frame counter (up to 1.09 trillion frames per sender)
 *
 * Truthfulness invariant:
 * - `isActive()` returns `true` ONLY when BOTH:
 *   1. A 32-byte MLS-derived SFrame key has been imported into WebCrypto, AND
 *   2. At least one RTCRtpSender/RTCRtpReceiver has been bound with an active Encoded Streams transform!
 * - On engines without Insertable Streams or DM calls without an MLS group key, `isActive()` returns
 *   `false` so the UI honestly displays `DTLS-SRTP E2EE` rather than claiming `SFrame`!
 */

const SFRAME_MAGIC = 0x52;
const SFRAME_VERSION = 0x01;
const SFRAME_HEADER_LEN = 13;

interface EncodedFrameLike {
  data: ArrayBuffer;
}

interface SenderWithEncodedStreams extends RTCRtpSender {
  createEncodedStreams?: () => {
    readable: ReadableStream<EncodedFrameLike>;
    writable: WritableStream<EncodedFrameLike>;
  };
}

interface ReceiverWithEncodedStreams extends RTCRtpReceiver {
  createEncodedStreams?: () => {
    readable: ReadableStream<EncodedFrameLike>;
    writable: WritableStream<EncodedFrameLike>;
  };
}

function decodeBase64Bytes(b64: string): Uint8Array | null {
  try {
    const binary = atob(b64.trim());
    const out = new Uint8Array(binary.length);
    for (let i = 0; i < binary.length; i += 1) {
      out[i] = binary.charCodeAt(i);
    }
    return out;
  } catch {
    return null;
  }
}

function randomSenderSalt(): Uint8Array {
  const salt = new Uint8Array(5);
  if (typeof crypto !== 'undefined' && typeof crypto.getRandomValues === 'function') {
    crypto.getRandomValues(salt);
  } else {
    for (let i = 0; i < salt.length; i += 1) {
      salt[i] = Math.floor(Math.random() * 256);
    }
  }
  return salt;
}

function buildIv(keyEpoch: number, senderSalt: Uint8Array, counter: number): Uint8Array<ArrayBuffer> {
  const iv = new Uint8Array(new ArrayBuffer(12));
  iv[0] = SFRAME_MAGIC;
  iv[1] = keyEpoch & 0xff;
  // 5-byte random sender salt (bytes 2..7) guarantees unique IVs across ALL peers sharing an MLS key!
  iv.set(senderSalt.subarray(0, 5), 2);
  // 5-byte (40-bit) big-endian monotonic frame counter (bytes 7..12)
  const highByte = Math.floor(counter / 0x1_0000_0000) & 0xff;
  const low = counter >>> 0;
  iv[7] = highByte;
  iv[8] = (low >>> 24) & 0xff;
  iv[9] = (low >>> 16) & 0xff;
  iv[10] = (low >>> 8) & 0xff;
  iv[11] = low & 0xff;
  return iv;
}

export function isInsertableStreamsSupported(): boolean {
  if (typeof RTCRtpSender === 'undefined') return false;
  return typeof (RTCRtpSender.prototype as SenderWithEncodedStreams).createEncodedStreams === 'function';
}

export class SFrameContext {
  private cryptoKey: CryptoKey | null = null;
  private keyEpoch = 1;
  private senderSalt: Uint8Array = randomSenderSalt();
  private txCounter = 0;
  private boundSenders = new WeakSet<RTCRtpSender>();
  private boundReceivers = new WeakSet<RTCRtpReceiver>();
  private activeTransforms = 0;

  public async setKeyBase64(keyB64: string | null): Promise<boolean> {
    if (!keyB64 || typeof crypto === 'undefined' || !crypto.subtle) {
      this.cryptoKey = null;
      return false;
    }
    const raw = decodeBase64Bytes(keyB64);
    if (!raw || raw.length !== 32) {
      this.cryptoKey = null;
      return false;
    }
    try {
      const keyBuf = new ArrayBuffer(32);
      new Uint8Array(keyBuf).set(raw);
      this.cryptoKey = await crypto.subtle.importKey(
        'raw',
        keyBuf,
        { name: 'AES-GCM' },
        false,
        ['encrypt', 'decrypt'],
      );
      this.keyEpoch = (this.keyEpoch % 250) + 1;
      // Rotate per-sender salt and reset counter on every key load so two contexts with the same
      // MLS key NEVER emit identical AES-256-GCM IVs!
      this.senderSalt = randomSenderSalt();
      this.txCounter = 0;
      return true;
    } catch {
      this.cryptoKey = null;
      return false;
    }
  }

  public hasKey(): boolean {
    return this.cryptoKey !== null;
  }

  public isActive(): boolean {
    return this.cryptoKey !== null && this.activeTransforms > 0;
  }

  public reset(): void {
    this.cryptoKey = null;
    this.senderSalt = randomSenderSalt();
    this.txCounter = 0;
    this.activeTransforms = 0;
  }

  /** Encrypts a single media frame payload buffer using AES-256-GCM. */
  public async encryptFrameBytes(plain: Uint8Array): Promise<Uint8Array | null> {
    const key = this.cryptoKey;
    if (!key) return null;
    this.txCounter += 1;
    const epoch = this.keyEpoch & 0xff;
    const iv = buildIv(epoch, this.senderSalt, this.txCounter);

    const header = new Uint8Array(new ArrayBuffer(SFRAME_HEADER_LEN));
    header[0] = SFRAME_MAGIC;
    header[1] = SFRAME_VERSION;
    header[2] = epoch;
    header.set(iv.subarray(2), 3);

    const plainBuf = new ArrayBuffer(plain.byteLength);
    new Uint8Array(plainBuf).set(plain);
    try {
      const ctBuf = await crypto.subtle.encrypt(
        { name: 'AES-GCM', iv, additionalData: header },
        key,
        plainBuf,
      );
      const ct = new Uint8Array(ctBuf);
      const out = new Uint8Array(SFRAME_HEADER_LEN + ct.byteLength);
      out.set(header, 0);
      out.set(ct, SFRAME_HEADER_LEN);
      return out;
    } catch {
      return null;
    }
  }

  /** Decrypts a single SFrame-encrypted media frame buffer, returning `null` if invalid/tampered. */
  public async decryptFrameBytes(frame: Uint8Array): Promise<Uint8Array | null> {
    const key = this.cryptoKey;
    if (!key || frame.byteLength <= SFRAME_HEADER_LEN + 16) return null;
    if (frame[0] !== SFRAME_MAGIC || frame[1] !== SFRAME_VERSION) return null;
    const epoch = frame[2];
    const header = new Uint8Array(new ArrayBuffer(SFRAME_HEADER_LEN));
    header.set(frame.subarray(0, SFRAME_HEADER_LEN));
    const iv = new Uint8Array(new ArrayBuffer(12));
    iv[0] = SFRAME_MAGIC;
    iv[1] = epoch;
    iv.set(frame.subarray(3, SFRAME_HEADER_LEN), 2);
    const ctBuf = new ArrayBuffer(frame.byteLength - SFRAME_HEADER_LEN);
    new Uint8Array(ctBuf).set(frame.subarray(SFRAME_HEADER_LEN));
    try {
      const plainBuf = await crypto.subtle.decrypt(
        { name: 'AES-GCM', iv, additionalData: header },
        key,
        ctBuf,
      );
      return new Uint8Array(plainBuf);
    } catch {
      return null;
    }
  }

  public attachToSender(sender: RTCRtpSender): boolean {
    if (!this.cryptoKey || this.boundSenders.has(sender)) return false;
    const s = sender as SenderWithEncodedStreams;
    if (typeof s.createEncodedStreams !== 'function') return false;
    try {
      const { readable, writable } = s.createEncodedStreams();
      this.boundSenders.add(sender);
      this.activeTransforms += 1;
      const transform = new TransformStream<EncodedFrameLike, EncodedFrameLike>({
        transform: async (frame, controller) => {
          if (frame.data.byteLength === 0) {
            controller.enqueue(frame);
            return;
          }
          // Fail closed once bound for SFrame E2EE: NEVER leak plaintext frames if key was cleared
          // or AES-GCM encryption fails!
          if (!this.cryptoKey) {
            return;
          }
          const enc = await this.encryptFrameBytes(new Uint8Array(frame.data));
          if (!enc) {
            return;
          }
          frame.data = enc.buffer.slice(enc.byteOffset, enc.byteOffset + enc.byteLength);
          controller.enqueue(frame);
        },
      });
      void readable.pipeThrough(transform).pipeTo(writable).catch(() => {});
      return true;
    } catch {
      return false;
    }
  }

  public attachToReceiver(receiver: RTCRtpReceiver): boolean {
    if (!this.cryptoKey || this.boundReceivers.has(receiver)) return false;
    const r = receiver as ReceiverWithEncodedStreams;
    if (typeof r.createEncodedStreams !== 'function') return false;
    try {
      const { readable, writable } = r.createEncodedStreams();
      this.boundReceivers.add(receiver);
      this.activeTransforms += 1;
      // Downgrade protection latch: once this receiver has successfully authenticated & decrypted
      // at least one SFrame frame, ALL subsequent unencrypted (cleartext) frames from this receiver
      // MUST be dropped rather than passed through!
      let authenticatedSFrameSeen = false;
      const transform = new TransformStream<EncodedFrameLike, EncodedFrameLike>({
        transform: async (frame, controller) => {
          if (frame.data.byteLength === 0) {
            controller.enqueue(frame);
            return;
          }
          if (!this.cryptoKey) {
            if (!authenticatedSFrameSeen) {
              controller.enqueue(frame);
            }
            return;
          }
          const raw = new Uint8Array(frame.data);
          const hasSFrameHeader =
            raw.byteLength > SFRAME_HEADER_LEN &&
            raw[0] === SFRAME_MAGIC &&
            raw[1] === SFRAME_VERSION;
          if (!hasSFrameHeader) {
            // Allow cleartext frames ONLY before this receiver has seen a valid SFrame frame
            // (initial handshake transition); drop all cleartext once SFrame is active!
            if (!authenticatedSFrameSeen) {
              controller.enqueue(frame);
            }
            return;
          }
          const dec = await this.decryptFrameBytes(raw);
          if (dec) {
            authenticatedSFrameSeen = true;
            frame.data = dec.buffer.slice(dec.byteOffset, dec.byteOffset + dec.byteLength);
            controller.enqueue(frame);
          }
        },
      });
      void readable.pipeThrough(transform).pipeTo(writable).catch(() => {});
      return true;
    } catch {
      return false;
    }
  }
}
