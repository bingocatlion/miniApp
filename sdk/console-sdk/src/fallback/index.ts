/**
 * `@mp/console-sdk/fallback`: the TS fallback pipeline (used for SSR, Vitest and when wasm cannot load).
 */
export { HttpClient, DEFAULT_TIMEOUT_MS, UPLOAD_TIMEOUT_MS } from './http-client.js';
export type { AuthState, ConsoleCallOptions, HttpClientOptions } from './http-client.js';
export { buildUrl, isMutation, resolvePathTemplate, SURFACE_PREFIX } from './descriptor.js';
export type { MethodDescriptor, QueryValue, Surface } from './descriptor.js';
export { assertRevision, prepareBody } from './mutation.js';
export { RefreshGate } from './refresh-gate.js';
export { backoffDelayMs, isAutoRetryable, RETRY_POLICY } from './retry.js';
export { RATE_LIMIT_LOW_RATIO, RateLimitMonitor } from './rate-limit.js';
export type { RateLimitSnapshot } from './rate-limit.js';
