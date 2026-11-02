/**
 * Rate-limit observation (console-sdk.md §4 step 8, api-conventions.md §5). Records `RateLimit-Limit`,
 * `RateLimit-Remaining`, `RateLimit-Reset` of every response; when remaining drops below 10 % of the limit it
 * reports once, and again only after the ratio has recovered to ≥ 10 %. `useList` (later f8 task) reads
 * {@link RateLimitSnapshot.low} to double its poll interval (design D7).
 */

/** Threshold below which the instance is "low" (exclusive). */
export const RATE_LIMIT_LOW_RATIO = 0.1;

/** Last observed rate-limit state. */
export interface RateLimitSnapshot {
  limit?: number;
  remaining?: number;
  resetSeconds?: number;
  ratio?: number;
  low: boolean;
}

/**
 * Parses a non-negative integer header.
 * @param v header value
 */
function intHeader(v: string | null): number | undefined {
  if (v === null || !/^\d+$/.test(v.trim())) return undefined;
  return Number(v.trim());
}

/** Per-instance monitor. */
export class RateLimitMonitor {
  private state: RateLimitSnapshot = { low: false };

  /**
   * @param onLow called on each transition into the low state
   */
  constructor(private readonly onLow: (s: RateLimitSnapshot) => void) {}

  /**
   * Records the headers of one response; responses without both limit and remaining are ignored.
   * @param h response headers
   */
  record(h: Headers): void {
    const limit = intHeader(h.get('RateLimit-Limit'));
    const remaining = intHeader(h.get('RateLimit-Remaining'));
    if (limit === undefined || remaining === undefined || limit === 0) return;
    const ratio = remaining / limit;
    const low = ratio < RATE_LIMIT_LOW_RATIO;
    const wasLow = this.state.low;
    this.state = { limit, remaining, resetSeconds: intHeader(h.get('RateLimit-Reset')), ratio, low };
    if (low && !wasLow) this.onLow(this.snapshot());
  }

  /** Copy of the last observed state. */
  snapshot(): RateLimitSnapshot {
    return { ...this.state };
  }
}
