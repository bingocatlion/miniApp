/**
 * Single-flight token refresh, one gate per SDK instance (f8 design D3, console-sdk.md §4 "单飞刷新").
 *
 * [搬: agent-code-platform/frontend/packages/sdk/src/services.impl.ts:2366 `inflightAuthRefreshPromise`,
 * 3404-3418 the `externalAuthRefresher` single-flight block] — the module-level promise becomes an instance
 * field so two SDK instances (two environments on one page) never wait on each other's refresh (P-ENV-ISO).
 * Added: an `onFailure` hook run once per failed flight (ReauthRequired → onUnauthorized).
 */
export class RefreshGate {
  private flight: Promise<string | null> | null = null;

  /** True while a refresh is in progress. */
  get inflight(): boolean {
    return this.flight !== null;
  }

  /**
   * Joins the running refresh or starts one. Errors and blank tokens resolve to null.
   * @param refresher obtains a new access token
   * @param onFailure run once when this flight ends without a token
   * @returns the new token, or null when the session cannot be refreshed
   */
  run(refresher: () => Promise<string | null>, onFailure?: () => void): Promise<string | null> {
    if (!this.flight) {
      let started: Promise<string | null>;
      try {
        started = Promise.resolve(refresher());
      } catch (err) {
        started = Promise.reject(err);
      }
      this.flight = started
        .then((t) => (typeof t === 'string' && t.trim().length > 0 ? t.trim() : null))
        .catch(() => null)
        .then((t) => {
          if (t === null) onFailure?.();
          return t;
        })
        .finally(() => {
          this.flight = null;
        });
    }
    return this.flight;
  }
}
