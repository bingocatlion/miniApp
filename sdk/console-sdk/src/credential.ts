/**
 * Credential provider of one SDK instance (console-sdk.md §2, Bearer mode per D18).
 *
 * [参: agent-code-platform/frontend/packages/sdk/src/services.impl.ts:2358-2392 setExternalTokenGetter /
 * setExternalAuthRefresher / setExternalUnauthorizedHandler] — the module-level setters become one object passed
 * per instance, so two instances never share a token getter or refresher.
 */
export interface CredentialProvider {
  /** Current access token, or null when signed out. Read on every request. */
  getAccessToken(): string | null;
  /**
   * Obtains a new access token (normally by calling `auth.refresh`). The SDK single-flights calls per instance.
   * Resolve null or reject when the session cannot be refreshed.
   */
  refresh(): Promise<string | null>;
  /** Drops stored tokens. */
  clear(): void;
}
