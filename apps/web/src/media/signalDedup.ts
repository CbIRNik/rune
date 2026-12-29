/**
 * Bounded, TTL-expiring signaling deduplication cache for WebRTC & call lifecycle packets.
 *
 * Persists across `joinRoom()` / `leaveRoom()` / reconnects so replayed or polled
 * `call_leave`, `call_end`, `call_invite`, `offer`, `answer`, `ice`, or `music_cmd` packets
 * are NEVER executed twice even after transient disconnects.
 */

export class SignalDedupCache {
  private entries = new Map<string, number>();
  private readonly maxEntries: number;
  private readonly ttlMs: number;

  constructor(maxEntries = 2048, ttlMs = 120_000) {
    this.maxEntries = maxEntries;
    this.ttlMs = ttlMs;
  }

  /**
   * Records `key` if not yet seen (within `ttlMs`).
   * Returns `true` if `key` is brand-new, or `false` if it is a duplicate.
   */
  public remember(key: string, nowMs = Date.now()): boolean {
    const existing = this.entries.get(key);
    if (existing !== undefined && nowMs - existing < this.ttlMs) {
      return false;
    }
    this.entries.set(key, nowMs);
    if (this.entries.size > this.maxEntries) {
      this.prune(nowMs);
    }
    return true;
  }

  public has(key: string, nowMs = Date.now()): boolean {
    const existing = this.entries.get(key);
    return existing !== undefined && nowMs - existing < this.ttlMs;
  }

  public prune(nowMs = Date.now()): void {
    for (const [k, ts] of this.entries.entries()) {
      if (nowMs - ts >= this.ttlMs) {
        this.entries.delete(k);
      }
    }
    while (this.entries.size > this.maxEntries) {
      const oldest = this.entries.keys().next().value;
      if (oldest === undefined) break;
      this.entries.delete(oldest);
    }
  }

  public size(): number {
    return this.entries.size;
  }
}

export function buildSignalDedupKey(
  sender: string,
  roomId: string,
  kind: string,
  epoch: number | undefined,
  seq: number | undefined,
  fallbackRaw: string,
): string {
  if (typeof seq === 'number' && seq > 0) {
    const ep = typeof epoch === 'number' && epoch > 0 ? epoch : 0;
    return `${sender}|${roomId}|${kind}|e${ep}|s${seq}`;
  }
  return `${sender}|${roomId}|${kind}|${fallbackRaw}`;
}
