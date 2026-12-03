/**
 * R2 backoff policy (console-sdk.md §4 step 7, error-codes.md "重试类别"): base 500 ms, factor 2, at most 3
 * retries; `Retry-After`, then `RateLimit-Reset`, override the computed delay. Pure functions plus an abortable
 * sleep.
 */
import type { ConsoleSdkError } from '../errors.js';
import type { MethodDescriptor } from './descriptor.js';

/**
 * Backoff constants. `maxDelayMs` caps server hints: a longer wait is not taken and the error is thrown.
 * `readTransportRetries`: a GET that failed in transport (9001 / 9002, no server answer) is retried this many times
 * after `baseDelayMs`; mutations never are (user decision 2026-11-02, console-sdk.md §4).
 */
export const RETRY_POLICY = { baseDelayMs: 500, factor: 2, maxRetries: 3, maxDelayMs: 60_000, readTransportRetries: 1 } as const;

/**
 * Parses a `Retry-After` value: delta seconds or an HTTP date.
 * @param v header value
 * @param nowMs current time
 * @returns delay in ms, or undefined when unusable
 */
function parseRetryAfter(v: string | null, nowMs: number): number | undefined {
  if (v === null) return undefined;
  const s = v.trim();
  if (/^\d+(\.\d+)?$/.test(s)) return Math.round(Number(s) * 1000);
  if (/^\d/.test(s) || s.startsWith('-')) return undefined;
  const at = Date.parse(s);
  return Number.isNaN(at) ? undefined : Math.max(0, at - nowMs);
}

/**
 * Parses `RateLimit-Reset` (delta seconds, IETF RateLimit headers).
 * @param v header value
 * @returns delay in ms, or undefined when unusable
 */
function parseRateLimitReset(v: string | null): number | undefined {
  if (v === null || !/^\d+(\.\d+)?$/.test(v.trim())) return undefined;
  return Math.round(Number(v.trim()) * 1000);
}

/**
 * Parses the server hint without substituting the local retry policy when headers are absent.
 * @param headers response headers of the failed attempt
 * @param nowMs current time (for HTTP-date `Retry-After`)
 */
export function serverRetryDelayMs(headers: Headers, nowMs: number): number | undefined {
  return parseRetryAfter(headers.get('Retry-After'), nowMs) ?? parseRateLimitReset(headers.get('RateLimit-Reset'));
}

/**
 * Delay before retry number `retryIndex` (0-based).
 * @param retryIndex 0 for the first retry
 * @param headers response headers of the failed attempt
 * @param nowMs current time (for HTTP-date `Retry-After`)
 * @returns delay in ms
 */
export function backoffDelayMs(retryIndex: number, headers: Headers, nowMs: number): number {
  return serverRetryDelayMs(headers, nowMs) ?? RETRY_POLICY.baseDelayMs * RETRY_POLICY.factor ** retryIndex;
}

/**
 * Whether the pipeline may resend automatically: R2 code answered by the server (timeouts and network errors have
 * an unknown outcome and are never resent), and the call is a GET or carries a request id.
 * @param d descriptor
 * @param e error of the attempt
 * @param requestId request id of the call
 * @param enabled false when the caller disabled retries
 */
export function isAutoRetryable(d: MethodDescriptor, e: ConsoleSdkError, requestId: string | undefined, enabled: boolean): boolean {
  if (!enabled || e.retryClass !== 'R2' || e.httpStatus === undefined) return false;
  return d.method === 'GET' || requestId !== undefined;
}

/**
 * Whether a transport failure (network 9001, timeout 9002 — no server answer, outcome unknown) may be retried: only
 * for GET, which has no side effect, and only `RETRY_POLICY.readTransportRetries` times. Mutations keep their
 * request id on the error so the caller can retry explicitly.
 * @param d descriptor
 * @param e error of the attempt
 * @param transportRetries transport retries already made for this call
 * @param enabled false when the caller disabled retries
 */
export function isReadTransportRetryable(d: MethodDescriptor, e: ConsoleSdkError, transportRetries: number, enabled: boolean): boolean {
  if (!enabled || d.method !== 'GET' || e.httpStatus !== undefined) return false;
  return (e.code === 9001 || e.code === 9002) && transportRetries < RETRY_POLICY.readTransportRetries;
}

/**
 * Sleeps `ms`, rejecting early when `signal` aborts.
 * @param ms delay
 * @param signal abort signal
 * @param onAbort maps the abort to the rejection value
 */
export function sleep(ms: number, signal: AbortSignal, onAbort: () => unknown): Promise<void> {
  return new Promise<void>((resolve, reject) => {
    if (signal.aborted) {
      reject(onAbort());
      return;
    }
    const abort = (): void => {
      clearTimeout(timer);
      reject(onAbort());
    };
    const timer = setTimeout(() => {
      signal.removeEventListener('abort', abort);
      resolve();
    }, ms);
    signal.addEventListener('abort', abort, { once: true });
  });
}
