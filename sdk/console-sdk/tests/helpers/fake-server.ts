/**
 * Rule-based fake HTTP server for pipeline tests and the fixture runner. It replaces `fetch` only (the system
 * boundary); the pipeline under test is real. Rules are tried in order; a rule with `times` is used at most that
 * many times. Unmatched requests are recorded and answered with a 599 so tests can assert on them.
 */
import type { CredentialProvider } from '../../src/credential';

/** A canned answer. */
export type Respond =
  | { status?: number; headers?: Record<string, string>; body?: unknown; raw?: string }
  | { hang: true }
  | { networkError: true };

/** Request matcher: pathname exact, method, and header equality (`null` = header must be absent). */
export interface Match {
  method?: string;
  path?: string;
  headers?: Record<string, string | null>;
}

/** One server rule. */
export interface Rule {
  match?: Match;
  respond: Respond | ((req: RecordedRequest) => Respond);
  times?: number;
}

/** What the server saw. */
export interface RecordedRequest {
  method: string;
  url: URL;
  path: string;
  /** lower-cased header names */
  headers: Record<string, string>;
  /** parsed JSON body, FormData entries as an object, or undefined */
  body: unknown;
  bodyKind: 'none' | 'json' | 'form' | 'other';
  /** `Date.now()` when the request arrived (fake timers make this deterministic) */
  atMs: number;
}

/** The fake server handle. */
export interface FakeServer {
  fetch: typeof fetch;
  requests: RecordedRequest[];
  unmatched: RecordedRequest[];
  /** number of requests whose pathname equals `path` */
  count(path: string): number;
}

/**
 * Normalizes RequestInit headers to a lower-cased record.
 * @param h headers init
 */
function headersOf(h: HeadersInit | undefined): Record<string, string> {
  const out: Record<string, string> = {};
  new Headers(h).forEach((v, k) => {
    out[k.toLowerCase()] = v;
  });
  return out;
}

/**
 * Decodes the request body the pipeline sent.
 * @param body RequestInit body
 */
function bodyOf(body: BodyInit | null | undefined): { body: unknown; kind: RecordedRequest['bodyKind'] } {
  if (body === undefined || body === null) return { body: undefined, kind: 'none' };
  if (typeof body === 'string') return { body: JSON.parse(body) as unknown, kind: 'json' };
  if (body instanceof FormData) {
    const o: Record<string, unknown> = {};
    body.forEach((v, k) => {
      o[k] = typeof v === 'string' ? v : `<file:${v.name}>`;
    });
    return { body: o, kind: 'form' };
  }
  return { body, kind: 'other' };
}

/**
 * Checks a request against a matcher.
 * @param m matcher
 * @param r request
 */
function matches(m: Match | undefined, r: RecordedRequest): boolean {
  if (!m) return true;
  if (m.method && m.method !== r.method) return false;
  if (m.path && m.path !== r.path) return false;
  for (const [k, v] of Object.entries(m.headers ?? {})) {
    const actual = r.headers[k.toLowerCase()];
    if (v === null ? actual !== undefined : actual !== v) return false;
  }
  return true;
}

/**
 * Creates a fake server.
 * @param rules rules tried in order
 */
export function createFakeServer(rules: Rule[]): FakeServer {
  const left = rules.map((r) => r.times ?? Number.POSITIVE_INFINITY);
  const requests: RecordedRequest[] = [];
  const unmatched: RecordedRequest[] = [];

  const fakeFetch = (async (input: RequestInfo | URL, init?: RequestInit): Promise<Response> => {
    const url = new URL(typeof input === 'string' ? input : input instanceof URL ? input.href : input.url);
    const { body, kind } = bodyOf(init?.body);
    const req: RecordedRequest = {
      method: init?.method ?? 'GET',
      url,
      path: url.pathname,
      headers: headersOf(init?.headers),
      body,
      bodyKind: kind,
      atMs: Date.now(),
    };
    requests.push(req);
    const idx = rules.findIndex((rule, i) => (left[i] ?? 0) > 0 && matches(rule.match, req));
    if (idx < 0) {
      unmatched.push(req);
      return new Response('unmatched', { status: 599 });
    }
    left[idx] = (left[idx] ?? 0) - 1;
    const rule = rules[idx] as Rule;
    const r = typeof rule.respond === 'function' ? rule.respond(req) : rule.respond;
    if ('hang' in r) {
      return new Promise<Response>((_, reject) => {
        const signal = init?.signal;
        const abort = (): void => reject(signal?.reason ?? new DOMException('aborted', 'AbortError'));
        if (signal?.aborted) abort();
        signal?.addEventListener('abort', abort, { once: true });
      });
    }
    if ('networkError' in r) throw new TypeError('fetch failed');
    const status = r.status ?? 200;
    const text = r.raw ?? (r.body === undefined ? '' : JSON.stringify(r.body));
    return new Response(status === 204 ? null : text, {
      status,
      headers: { 'content-type': r.raw === undefined ? 'application/json' : 'text/html', ...r.headers },
    });
  }) as typeof fetch;

  return { fetch: fakeFetch, requests, unmatched, count: (p) => requests.filter((r) => r.path === p).length };
}

/** Success envelope. */
export function ok(data: unknown = {}, extra: Record<string, unknown> = {}): { body: unknown } {
  return { body: { code: 0, message: 'ok', data, ...extra } };
}

/** Error envelope with the HTTP status of the code. */
export function fail(code: number, status: number, extra: Record<string, unknown> = {}, headers: Record<string, string> = {}): Respond {
  return { status, headers, body: { code, message: `backend text ${code}`, request_id: `req_${code}`, ...extra } };
}

/** A credential whose refresh() calls `auth.refresh` through the fake server, like a real app would. */
export interface TestCredential extends CredentialProvider {
  token: string | null;
  refreshCalls: number;
  clears: number;
}

/**
 * Creates a test credential.
 * @param fetchImpl fake fetch
 * @param refreshUrl absolute URL of `auth.refresh`
 * @param token initial access token
 */
export function createTestCredential(fetchImpl: typeof fetch, refreshUrl: string, token: string | null): TestCredential {
  const c: TestCredential = {
    token,
    refreshCalls: 0,
    clears: 0,
    getAccessToken: () => c.token,
    refresh: async () => {
      c.refreshCalls += 1;
      const res = await fetchImpl(refreshUrl, { method: 'POST', body: JSON.stringify({ refresh_token: 'rt' }) });
      const env = (await res.json()) as { code: number; data?: { access_token?: string } };
      if (env.code !== 0) throw new Error(`refresh failed ${env.code}`);
      c.token = env.data?.access_token ?? null;
      return c.token;
    },
    clear: () => {
      c.clears += 1;
      c.token = null;
    },
  };
  return c;
}
