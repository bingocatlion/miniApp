/**
 * Pipeline fixture runner (f8 task 2.8). Each `cases/*.json` fixture describes one pipeline behavior as a request /
 * response sequence; the same files are meant to be replayed against the wasm engine later (CS-09), so the format
 * is engine-neutral JSON:
 *
 * ```jsonc
 * {
 *   "name": "…", "behavior": "…",                       // id + the rule it pins (CS-xx / R-class)
 *   "surface": "dev|tenant|ops", "baseUrl": "https://…", "tenantId": "…"?, "locale": "…"?,
 *   "token": "…" | null,                                 // initial access token
 *   "server": [ { "match": {method?, path?, headers?}, "respond": {status?, headers?, body?} | {"hang":true} | {"networkError":true}, "times"?: n } ],
 *   "calls": [ { "descriptor": {id, method, path, idempotent, revisioned?, upload?}, "pathArgs"?: [], "body"?: …,
 *                "opts"?: {query?, requestId?, retry?}, "repeat"?: n,           // repeat = n concurrent copies
 *                "expect": {"ok": data} | {"error": {code, retryClass?, details?, requestIdFromRequest?: i}} } ],
 *   "expect": {
 *     "requestCount"?: n, "requestCountByPath"?: {path: n},
 *     "requests"?: [ {method?, path?, query?, headers?: {name: value|null|matcher}, body?: value|matcher, atMs?: n} ],
 *     "refreshCalls"?: n, "unauthorized"?: n, "events"?: {name: n}, "authState"?: "authenticated|reauth_required|anonymous"
 *   }
 * }
 * ```
 *
 * Matchers: `{"$match": "<regex>"}`, `{"$absent": true}`, `{"$sameAs": [requestIndex, "header"|"body", "<name>"]}`.
 * Objects match as subsets, arrays and scalars exactly. `atMs` is relative to the fixture start (fake clock).
 * The refresh endpoint is `{baseUrl}/api/v1/{dev|tenant|admin}/auth/refresh`; the credential reads
 * `data.access_token` from it and fails on any non-zero code.
 */
import { expect, vi } from 'vitest';

import { isConsoleSdkError } from '../../src/errors';
import type { SdkEvent } from '../../src/events';
import { SURFACE_PREFIX, type MethodDescriptor, type Surface } from '../../src/fallback/descriptor';
import { HttpClient, type AuthState, type ConsoleCallOptions } from '../../src/fallback/http-client';
import { createFakeServer, createTestCredential, type RecordedRequest, type Rule } from '../helpers/fake-server';

/** One call of a fixture. */
export interface FixtureCall {
  descriptor: MethodDescriptor;
  pathArgs?: string[];
  body?: unknown;
  opts?: Omit<ConsoleCallOptions, 'signal'>;
  repeat?: number;
  expect: { ok: unknown } | { error: { code: number; retryClass?: string; details?: unknown; requestIdFromRequest?: number } };
}

/** Expected request shape. */
export interface RequestExpectation {
  method?: string;
  path?: string;
  query?: Record<string, string>;
  headers?: Record<string, unknown>;
  body?: unknown;
  atMs?: number;
}

/** A pipeline fixture. */
export interface Fixture {
  name: string;
  behavior: string;
  surface: Surface;
  baseUrl: string;
  tenantId?: string | null;
  locale?: string;
  token: string | null;
  server: Rule[];
  calls: FixtureCall[];
  expect: {
    requestCount?: number;
    requestCountByPath?: Record<string, number>;
    requests?: RequestExpectation[];
    refreshCalls?: number;
    unauthorized?: number;
    events?: Record<string, number>;
    authState?: AuthState;
  };
}

/** Fixed fake-clock origin so `atMs` and HTTP dates are deterministic. */
export const FIXTURE_EPOCH_MS = Date.UTC(2026, 10, 2, 0, 0, 0);

/**
 * Reads a matcher reference `[requestIndex, "header"|"body", name]`.
 * @param requests recorded requests
 * @param ref reference
 */
function deref(requests: RecordedRequest[], ref: unknown): unknown {
  const [i, where, name] = ref as [number, 'header' | 'body', string];
  const r = requests[i];
  if (!r) return undefined;
  return where === 'header' ? r.headers[name.toLowerCase()] : (r.body as Record<string, unknown> | undefined)?.[name];
}

/**
 * Asserts `actual` matches `expected` (subset / matcher semantics, see file header).
 * @param expected expected value or matcher
 * @param actual actual value
 * @param at location for messages
 * @param requests recorded requests (for `$sameAs`)
 */
export function assertMatches(expected: unknown, actual: unknown, at: string, requests: RecordedRequest[]): void {
  if (expected !== null && typeof expected === 'object' && !Array.isArray(expected)) {
    const m = expected as Record<string, unknown>;
    if ('$absent' in m) {
      expect(actual, `${at} should be absent`).toBeUndefined();
      return;
    }
    if ('$match' in m) {
      expect(typeof actual, `${at} should be a string`).toBe('string');
      expect(actual as string, at).toMatch(new RegExp(m.$match as string));
      return;
    }
    if ('$sameAs' in m) {
      const ref = deref(requests, m.$sameAs);
      expect(ref, `${at} reference must exist`).toBeDefined();
      expect(actual, at).toEqual(ref);
      return;
    }
    expect(actual !== null && typeof actual === 'object', `${at} should be an object`).toBe(true);
    for (const [k, v] of Object.entries(m)) assertMatches(v, (actual as Record<string, unknown>)[k], `${at}.${k}`, requests);
    return;
  }
  if (expected === null && at.includes('.headers.')) {
    expect(actual, `${at} should be absent`).toBeUndefined();
    return;
  }
  expect(actual, at).toEqual(expected);
}

/**
 * Runs one fixture under fake timers and asserts every expectation.
 * @param fx fixture
 */
export async function runFixture(fx: Fixture): Promise<void> {
  vi.useFakeTimers();
  vi.setSystemTime(FIXTURE_EPOCH_MS);
  try {
    const server = createFakeServer(fx.server);
    const base = fx.baseUrl.replace(/\/+$/, '');
    const credential = createTestCredential(server.fetch, `${base}${SURFACE_PREFIX[fx.surface]}/auth/refresh`, fx.token);
    const events: SdkEvent[] = [];
    let unauthorized = 0;
    const client = new HttpClient({
      surface: fx.surface,
      baseUrl: fx.baseUrl,
      credential,
      fetch: server.fetch,
      locale: fx.locale ?? 'zh-CN',
      tenantId: fx.tenantId ?? null,
      onUnauthorized: () => {
        unauthorized += 1;
      },
      onEvent: (e) => events.push(e),
    });

    const runs = fx.calls.flatMap((c, ci) =>
      Array.from({ length: c.repeat ?? 1 }, () => ({
        ci,
        p: client.request(c.descriptor, c.pathArgs ?? [], c.body, c.opts).then(
          (value) => ({ ok: true as const, value }),
          (error: unknown) => ({ ok: false as const, error }),
        ),
      })),
    );
    await vi.runAllTimersAsync();
    const outcomes = await Promise.all(runs.map((r) => r.p.then((o) => ({ ci: r.ci, o }))));

    for (const { ci, o } of outcomes) {
      const exp = (fx.calls[ci] as FixtureCall).expect;
      const at = `${fx.name}: call[${ci}]`;
      if ('ok' in exp) {
        expect(o.ok ? undefined : o.error, `${at} should resolve`).toBeUndefined();
        if (o.ok) expect(o.value, at).toEqual(exp.ok);
      } else {
        expect(o.ok, `${at} should reject`).toBe(false);
        const err = o.ok ? undefined : o.error;
        if (!isConsoleSdkError(err)) throw err;
        expect(err.code, `${at}.code`).toBe(exp.error.code);
        if (exp.error.retryClass !== undefined) expect(err.retryClass, `${at}.retryClass`).toBe(exp.error.retryClass);
        if (exp.error.details !== undefined) expect(err.details, `${at}.details`).toEqual(exp.error.details);
        if (exp.error.requestIdFromRequest !== undefined) {
          expect(err.requestId, `${at}.requestId`).toBe(server.requests[exp.error.requestIdFromRequest]?.headers['x-request-id']);
        }
      }
    }

    const e = fx.expect;
    expect(server.unmatched.map((r) => `${r.method} ${r.path}`), `${fx.name}: unmatched requests`).toEqual([]);
    if (e.requestCount !== undefined) expect(server.requests, `${fx.name}: request count`).toHaveLength(e.requestCount);
    for (const [path, n] of Object.entries(e.requestCountByPath ?? {})) expect(server.count(path), `${fx.name}: count ${path}`).toBe(n);
    (e.requests ?? []).forEach((re, i) => {
      const r = server.requests[i];
      const at = `${fx.name}: requests[${i}]`;
      expect(r, `${at} should exist`).toBeDefined();
      if (!r) return;
      if (re.method !== undefined) expect(r.method, `${at}.method`).toBe(re.method);
      if (re.path !== undefined) expect(r.path, `${at}.path`).toBe(re.path);
      if (re.query !== undefined) expect(Object.fromEntries(r.url.searchParams), `${at}.query`).toEqual(re.query);
      if (re.atMs !== undefined) expect(r.atMs - FIXTURE_EPOCH_MS, `${at}.atMs`).toBe(re.atMs);
      for (const [h, v] of Object.entries(re.headers ?? {})) assertMatches(v, r.headers[h.toLowerCase()], `${at}.headers.${h}`, server.requests);
      if (re.body !== undefined) assertMatches(re.body, r.body, `${at}.body`, server.requests);
    });
    if (e.refreshCalls !== undefined) expect(credential.refreshCalls, `${fx.name}: refresh calls`).toBe(e.refreshCalls);
    if (e.unauthorized !== undefined) expect(unauthorized, `${fx.name}: onUnauthorized`).toBe(e.unauthorized);
    for (const [name, n] of Object.entries(e.events ?? {})) {
      expect(events.filter((x) => x.name === name), `${fx.name}: events ${name}`).toHaveLength(n);
    }
    if (e.authState !== undefined) expect(client.authState(), `${fx.name}: authState`).toBe(e.authState);
    client.dispose();
  } finally {
    vi.useRealTimers();
  }
}
