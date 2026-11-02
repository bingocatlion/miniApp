/**
 * `@mp/console-sdk/fallback`: the TS fallback pipeline (used for SSR, Vitest and when wasm cannot load).
 */
export { HttpClient, DEFAULT_TIMEOUT_MS, UPLOAD_TIMEOUT_MS } from './http-client';
export type { AuthState, ConsoleCallOptions, HttpClientOptions } from './http-client';
export { buildUrl, isMutation, resolvePathTemplate, SURFACE_PREFIX } from './descriptor';
export type { MethodDescriptor, QueryValue, Surface } from './descriptor';
export { assertRevision, prepareBody } from './mutation';
export { RefreshGate } from './refresh-gate';
export { backoffDelayMs, isAutoRetryable, RETRY_POLICY } from './retry';
export { RATE_LIMIT_LOW_RATIO, RateLimitMonitor } from './rate-limit';
export type { RateLimitSnapshot } from './rate-limit';
