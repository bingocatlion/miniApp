/**
 * Identifier helpers: UUIDv7 request ids (api-conventions.md §4) and W3C `traceparent` (§6).
 */

/**
 * Fills a byte array from the platform CSPRNG.
 * @param n byte count
 */
function randomBytes(n: number): Uint8Array {
  const b = new Uint8Array(n);
  globalThis.crypto.getRandomValues(b);
  return b;
}

/**
 * Hex-encodes bytes.
 * @param b bytes
 */
function hex(b: Uint8Array): string {
  let s = '';
  for (const x of b) s += x.toString(16).padStart(2, '0');
  return s;
}

/**
 * Generates a UUID version 7 (RFC 9562): 48-bit Unix milliseconds, version 7, variant 10, random rest.
 * @param nowMs timestamp in ms (defaults to `Date.now()`)
 * @returns lower-case canonical UUID string
 */
export function uuidv7(nowMs: number = Date.now()): string {
  const b = randomBytes(16);
  let ms = Math.max(0, Math.floor(nowMs));
  for (let i = 5; i >= 0; i--) {
    b[i] = ms % 256;
    ms = Math.floor(ms / 256);
  }
  b[6] = ((b[6] ?? 0) & 0x0f) | 0x70;
  b[8] = ((b[8] ?? 0) & 0x3f) | 0x80;
  const h = hex(b);
  return `${h.slice(0, 8)}-${h.slice(8, 12)}-${h.slice(12, 16)}-${h.slice(16, 20)}-${h.slice(20)}`;
}

/**
 * Generates a non-zero random hex id of `bytes` bytes.
 * @param bytes byte length
 */
function nonZeroHex(bytes: number): string {
  for (;;) {
    const b = randomBytes(bytes);
    if (b.some((x) => x !== 0)) return hex(b);
  }
}

/** New W3C trace id (32 hex chars). */
export function newTraceId(): string {
  return nonZeroHex(16);
}

/**
 * Builds a sampled `traceparent` header value with a fresh parent (span) id.
 * @param traceId 32-hex trace id shared by all attempts of one call
 */
export function traceparent(traceId: string): string {
  return `00-${traceId}-${nonZeroHex(8)}-01`;
}
