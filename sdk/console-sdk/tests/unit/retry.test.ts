/**
 * Task 2.5: R2 backoff (GET or mutation with request_id, 500 ms ×2, 3 retries, Retry-After / RateLimit-Reset
 * first), R3 3901, R4 3902 → PendingApproval, timeouts never auto-resent. Fake clock throughout.
 */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

import { isConsoleSdkError, isPendingApproval, type ConsoleSdkError } from '../../src/errors';
import type { MethodDescriptor, Surface } from '../../src/fallback/descriptor';
import { HttpClient } from '../../src/fallback/http-client';
import { backoffDelayMs, RETRY_POLICY } from '../../src/fallback/retry';
import { createFakeServer, createTestCredential, fail, ok, type Rule } from '../helpers/fake-server';

const BASE = 'https://api.example.com';
const T0 = Date.UTC(2026, 10, 2, 0, 0, 0);
const GET: MethodDescriptor = { id: 'tenant.hosts.list', method: 'GET', path: '/api/v1/tenant/hosts', idempotent: false };
const POST: MethodDescriptor = { id: 'tenant.hosts.create', method: 'POST', path: '/api/v1/tenant/hosts', idempotent: true };

/**
 * Builds a client over a fake server.
 * @param rules server rules
 * @param surface instance surface
 */
function setup(rules: Rule[], surface: Surface = 'tenant') {
  const server = createFakeServer(rules);
  const credential = createTestCredential(server.fetch, `${BASE}/api/v1/${surface}/auth/refresh`, 'tok');
  return { server, client: new HttpClient({ surface, baseUrl: BASE, credential, fetch: server.fetch }) };
}

/**
 * Runs a call to completion under fake timers.
 * @param p the call
 */
async function settle<T>(p: Promise<T>): Promise<{ value?: T; error?: ConsoleSdkError }> {
  const out = p.then(
    (value) => ({ value }),
    (e: unknown) => {
      if (!isConsoleSdkError(e)) throw e;
      return { error: e };
    },
  );
  await vi.runAllTimersAsync();
  return out;
}

beforeEach(() => {
  vi.useFakeTimers();
  vi.setSystemTime(T0);
});
afterEach(() => {
  vi.useRealTimers();
});

describe('backoffDelayMs', () => {
  it('should_follow_500ms_times_2', () => {
    const h = new Headers();
    expect([0, 1, 2].map((i) => backoffDelayMs(i, h, T0))).toEqual([500, 1000, 2000]);
    expect(RETRY_POLICY.maxRetries).toBe(3);
  });

  it.each([
    [{ 'Retry-After': '2' }, 2000],
    [{ 'Retry-After': '0' }, 0],
    [{ 'Retry-After': new Date(T0 + 4000).toUTCString() }, 4000],
    [{ 'RateLimit-Reset': '3' }, 3000],
    [{ 'Retry-After': '1', 'RateLimit-Reset': '9' }, 1000],
    [{ 'Retry-After': 'soon' }, 500],
    [{ 'Retry-After': '-5' }, 500],
    [{ 'RateLimit-Reset': 'x' }, 500],
  ])('should_prefer_server_hints_%#', (headers, expected) => {
    expect(backoffDelayMs(0, new Headers(headers), T0)).toBe(expected);
  });
});

describe('R2 retry', () => {
  it('should_retry_a_get_three_times_at_500_1000_2000_then_succeed', async () => {
    const { server, client } = setup([{ respond: fail(1003, 503), times: 3 }, { respond: ok({ n: 1 }) }]);
    const r = await settle(client.request(GET, [], undefined, undefined));
    expect(r.value).toEqual({ n: 1 });
    expect(server.requests.map((x) => x.atMs - T0)).toEqual([0, 500, 1500, 3500]);
  });

  it('should_throw_the_last_error_after_three_retries', async () => {
    const { server, client } = setup([{ respond: fail(3501, 503) }]);
    const r = await settle(client.request(GET, [], undefined, undefined));
    expect(r.error?.code).toBe(3501);
    expect(server.requests).toHaveLength(4);
  });

  it('should_retry_a_mutation_1003_with_the_same_request_id (CS-07)', async () => {
    const { server, client } = setup([{ respond: fail(1003, 503), times: 1 }, { respond: ok({ id: 'h1' }) }]);
    const r = await settle(client.request(POST, [], { name: 'h' }, undefined));
    expect(r.value).toEqual({ id: 'h1' });
    expect(server.requests).toHaveLength(2);
    const [a, b] = server.requests;
    expect(a?.headers['x-request-id']).toBe(b?.headers['x-request-id']);
    expect((a?.body as Record<string, unknown>).request_id).toBe((b?.body as Record<string, unknown>).request_id);
  });

  it.each([[1005, 429], [3601, 503]])('should_retry_code_%i', async (code, status) => {
    const { server, client } = setup([{ respond: fail(code, status), times: 1 }, { respond: ok() }]);
    await settle(client.request(GET, [], undefined, undefined));
    expect(server.requests).toHaveLength(2);
  });

  it.each([[1000, 500], [1001, 400], [1103, 403], [3900, 409]])('should_not_retry_R0_code_%i', async (code, status) => {
    const { server, client } = setup([{ respond: fail(code, status) }]);
    const r = await settle(client.request(GET, [], undefined, undefined));
    expect(r.error?.code).toBe(code);
    expect(server.requests).toHaveLength(1);
  });

  it('should_honour_retry_after_instead_of_500ms (CS-12)', async () => {
    const { server, client } = setup([{ respond: fail(1005, 429, {}, { 'Retry-After': '2' }), times: 1 }, { respond: ok() }]);
    await settle(client.request(GET, [], undefined, undefined));
    expect(server.requests.map((x) => x.atMs - T0)).toEqual([0, 2000]);
  });

  it('should_honour_ratelimit_reset_when_no_retry_after', async () => {
    const { server, client } = setup([{ respond: fail(1005, 429, {}, { 'RateLimit-Reset': '5' }), times: 1 }, { respond: ok() }]);
    await settle(client.request(GET, [], undefined, undefined));
    expect(server.requests.map((x) => x.atMs - T0)).toEqual([0, 5000]);
  });

  it('should_not_wait_longer_than_the_cap_and_throw_instead', async () => {
    const { server, client } = setup([{ respond: fail(1005, 429, {}, { 'Retry-After': '3600' }) }]);
    const r = await settle(client.request(GET, [], undefined, undefined));
    expect(r.error?.code).toBe(1005);
    expect(server.requests).toHaveLength(1);
  });

  it('should_not_retry_when_opts_retry_is_false', async () => {
    const { server, client } = setup([{ respond: fail(1003, 503) }]);
    await settle(client.request(GET, [], undefined, { retry: false }));
    expect(server.requests).toHaveLength(1);
  });

  it('should_stop_waiting_when_the_caller_aborts_during_backoff', async () => {
    const { server, client } = setup([{ respond: fail(1003, 503) }]);
    const ac = new AbortController();
    const p = client.request(GET, [], undefined, { signal: ac.signal }).catch((e: unknown) => e);
    await vi.advanceTimersByTimeAsync(100);
    ac.abort();
    await vi.runAllTimersAsync();
    const e = await p;
    expect(isConsoleSdkError(e) && e.code).toBe(9003);
    expect(server.requests).toHaveLength(1);
  });
});

describe('unknown outcome: mutations are never auto-resent after a timeout or network error', () => {
  it('should_send_a_timed_out_mutation_once_and_throw_9002_with_its_request_id (CS-07)', async () => {
    const { server, client } = setup([{ respond: { hang: true } }]);
    const r = await settle(client.request(POST, [], { name: 'h' }, undefined));
    expect(r.error?.code).toBe(9002);
    expect(r.error?.retryClass).toBe('R2');
    expect(server.requests).toHaveLength(1);
    expect(r.error?.requestId).toBe(server.requests[0]?.headers['x-request-id']);
    await vi.advanceTimersByTimeAsync(600_000);
    expect(server.requests).toHaveLength(1);
  });

  it('should_let_the_caller_retry_explicitly_with_the_same_request_id', async () => {
    const { server, client } = setup([{ respond: { hang: true }, times: 1 }, { respond: { status: 200, headers: { 'X-Idempotent-Replay': 'true' }, ...ok({ id: 'h1' }) } }]);
    const first = await settle(client.request(POST, [], { name: 'h' }, undefined));
    const again = await settle(client.request(POST, [], { name: 'h' }, { requestId: first.error?.requestId as string }));
    expect(again.value).toEqual({ id: 'h1' });
    expect(server.requests[1]?.headers['x-request-id']).toBe(server.requests[0]?.headers['x-request-id']);
  });

  it('should_retry_a_get_once_after_a_network_error_and_return_its_result', async () => {
    const { server, client } = setup([{ respond: { networkError: true }, times: 1 }, { respond: { status: 200, ...ok({ items: [] }) } }]);
    const r = await settle(client.request(GET, [], undefined, undefined));
    expect(r.value).toEqual({ items: [] });
    expect(server.requests).toHaveLength(2);
  });

  it('should_retry_a_timed_out_get_only_once', async () => {
    const { server, client } = setup([{ respond: { hang: true } }]);
    const r = await settle(client.request(GET, [], undefined, undefined));
    expect(r.error?.code).toBe(9002);
    expect(server.requests).toHaveLength(1 + RETRY_POLICY.readTransportRetries);
    await vi.advanceTimersByTimeAsync(600_000);
    expect(server.requests).toHaveLength(2);
  });

  it('should_not_retry_a_get_transport_error_when_retries_are_disabled', async () => {
    const { server, client } = setup([{ respond: { networkError: true } }]);
    const r = await settle(client.request(GET, [], undefined, { retry: false }));
    expect(r.error?.code).toBe(9001);
    expect(server.requests).toHaveLength(1);
  });

  it('should_throw_9001_once_on_network_failure_of_a_mutation', async () => {
    const { server, client } = setup([{ respond: { networkError: true } }]);
    const r = await settle(client.request(POST, [], {}, undefined));
    expect(r.error?.code).toBe(9001);
    expect(r.error?.requestId).toBe(server.requests[0]?.headers['x-request-id']);
    expect(server.requests).toHaveLength(1);
  });
});

describe('R3 / R4 (CS-08)', () => {
  it('should_throw_3901_without_retry_and_keep_current_revision', async () => {
    const { server, client } = setup([{ respond: fail(3901, 409, { details: { current_revision: 9 } }) }]);
    const r = await settle(client.request({ ...POST, revisioned: true }, [], { expected_revision: 7 }, undefined));
    expect(r.error?.code).toBe(3901);
    expect(r.error?.retryClass).toBe('R3');
    expect(r.error?.details).toEqual({ current_revision: 9 });
    expect(server.requests).toHaveLength(1);
  });

  it('should_resolve_3902_on_ops_as_pending_approval', async () => {
    const { server, client } = setup([{ respond: fail(3902, 202, { details: { approval_id: 'apr_1' } }) }], 'ops');
    const r = await settle(client.request({ id: 'admin.tenants.suspend', method: 'POST', path: '/api/v1/admin/tenants/{t}:suspend', idempotent: true }, ['t1'], {}, undefined));
    expect(r.value).toEqual({ kind: 'pending_approval', approval_id: 'apr_1' });
    expect(isPendingApproval(r.value)).toBe(true);
    expect(server.requests).toHaveLength(1);
  });

  it('should_throw_3902_on_a_non_ops_surface', async () => {
    const { client } = setup([{ respond: fail(3902, 202, { details: { approval_id: 'apr_1' } }) }], 'tenant');
    const r = await settle(client.request(POST, [], {}, undefined));
    expect(r.error?.code).toBe(3902);
    expect(r.error?.retryClass).toBe('R4');
  });

  it('should_throw_3902_without_approval_id_on_ops', async () => {
    const { client } = setup([{ respond: fail(3902, 202) }], 'ops');
    const r = await settle(client.request({ id: 'admin.x.y', method: 'POST', path: '/api/v1/admin/x', idempotent: true }, [], {}, undefined));
    expect(r.error?.code).toBe(3902);
  });
});
