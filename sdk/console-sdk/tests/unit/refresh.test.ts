/**
 * Task 2.4: instance-level RefreshGate single-flight refresh (R1) and refresh failure → onUnauthorized.
 */
import { describe, expect, it, vi } from 'vitest';

import { isConsoleSdkError } from '../../src/errors';
import type { MethodDescriptor } from '../../src/fallback/descriptor';
import { HttpClient } from '../../src/fallback/http-client';
import { RefreshGate } from '../../src/fallback/refresh-gate';
import { createFakeServer, createTestCredential, fail, ok, type Rule } from '../helpers/fake-server';

const BASE = 'https://api.example.com';
const REFRESH_PATH = '/api/v1/tenant/auth/refresh';
const LIST: MethodDescriptor = { id: 'tenant.hosts.list', method: 'GET', path: '/api/v1/tenant/hosts', idempotent: false };

/**
 * Builds a tenant client whose credential refreshes through the fake server.
 * @param rules server rules
 * @param onUnauthorized handler
 */
function setup(rules: Rule[], onUnauthorized = vi.fn()) {
  const server = createFakeServer(rules);
  const credential = createTestCredential(server.fetch, `${BASE}${REFRESH_PATH}`, 'old');
  const onEvent = vi.fn();
  const client = new HttpClient({ surface: 'tenant', baseUrl: BASE, credential, fetch: server.fetch, onUnauthorized, onEvent });
  return { server, credential, client, onUnauthorized, onEvent };
}

/** Rules: `old` token → 1101, `new` token → ok; refresh endpoint answers with `refresh`. */
function expiredTokenRules(refresh: Rule['respond']): Rule[] {
  return [
    { match: { path: REFRESH_PATH }, respond: refresh },
    { match: { headers: { authorization: 'Bearer old' } }, respond: fail(1101, 401) },
    { match: { headers: { authorization: 'Bearer new' } }, respond: (r) => ok({ path: r.path }) },
  ];
}

describe('RefreshGate', () => {
  it('should_run_the_refresher_once_for_concurrent_callers', async () => {
    const gate = new RefreshGate();
    let resolve!: (v: string) => void;
    const refresher = vi.fn(() => new Promise<string | null>((r) => (resolve = r)));
    const all = Promise.all(Array.from({ length: 5 }, () => gate.run(refresher)));
    expect(gate.inflight).toBe(true);
    resolve('t2');
    await expect(all).resolves.toEqual(['t2', 't2', 't2', 't2', 't2']);
    expect(refresher).toHaveBeenCalledTimes(1);
    expect(gate.inflight).toBe(false);
  });

  it('should_start_a_new_flight_after_the_previous_one_settled', async () => {
    const gate = new RefreshGate();
    const refresher = vi.fn(async () => 't');
    await gate.run(refresher);
    await gate.run(refresher);
    expect(refresher).toHaveBeenCalledTimes(2);
  });

  it.each([
    ['rejects', () => Promise.reject(new Error('x'))],
    ['returns null', () => Promise.resolve(null)],
    ['returns blank', () => Promise.resolve('  ')],
  ])('should_resolve_null_and_call_onFailure_once_when_refresher_%s', async (_n, impl) => {
    const gate = new RefreshGate();
    const onFailure = vi.fn();
    const out = await Promise.all([gate.run(impl, onFailure), gate.run(impl, onFailure), gate.run(impl, onFailure)]);
    expect(out).toEqual([null, null, null]);
    expect(onFailure).toHaveBeenCalledTimes(1);
  });

  it('should_trim_the_new_token', async () => {
    await expect(new RefreshGate().run(async () => ' t2 ')).resolves.toBe('t2');
  });
});

describe('R1 single-flight refresh in the pipeline', () => {
  it('should_refresh_once_and_replay_each_of_20_concurrent_1101_requests_once', async () => {
    // Given 20 concurrent calls carrying an expired token (CS-06)
    const { server, credential, client, onUnauthorized } = setup(expiredTokenRules(ok({ access_token: 'new' })));
    // When
    const results = await Promise.all(Array.from({ length: 20 }, () => client.request(LIST, [], undefined, undefined)));
    // Then
    expect(server.count(REFRESH_PATH)).toBe(1);
    expect(credential.refreshCalls).toBe(1);
    expect(results).toHaveLength(20);
    expect(server.requests.filter((r) => r.headers.authorization === 'Bearer old')).toHaveLength(20);
    expect(server.requests.filter((r) => r.headers.authorization === 'Bearer new')).toHaveLength(20);
    expect(server.unmatched).toHaveLength(0);
    expect(onUnauthorized).not.toHaveBeenCalled();
    expect(client.authState()).toBe('authenticated');
  });

  it('replays a late response for a rotated bearer without rotating the new credential again', async () => {
    const server = createFakeServer(expiredTokenRules(ok({ access_token: 'new' })));
    const credential = createTestCredential(server.fetch, `${BASE}${REFRESH_PATH}`, 'old');
    const late = Promise.withResolvers<void>();
    const client = new HttpClient({
      surface: 'tenant', baseUrl: BASE, credential,
      fetch: async (input, init) => {
        const response = await server.fetch(input, init);
        if (String(input).includes('?late=true') && response.status === 401) await late.promise;
        return response;
      },
    });
    const first = client.request(LIST, [], undefined, { query: { late: true } });
    await client.request(LIST, [], undefined, undefined);
    late.resolve();
    await expect(first).resolves.toEqual({ path: LIST.path });
    expect(server.count(REFRESH_PATH)).toBe(1);
  });

  it('does not refresh or replay a late response from a session that was replaced', async () => {
    const server = createFakeServer(expiredTokenRules(ok({ access_token: 'new' })));
    const credential = createTestCredential(server.fetch, `${BASE}${REFRESH_PATH}`, 'old');
    const late = Promise.withResolvers<void>();
    const client = new HttpClient({
      surface: 'tenant', baseUrl: BASE, credential,
      fetch: async (input, init) => {
        const response = await server.fetch(input, init);
        await late.promise;
        return response;
      },
    });
    const original = client.request(LIST, [], undefined, undefined);
    credential.token = 'replacement';
    late.resolve();
    await expect(original).rejects.toMatchObject({ code: 1101 });
    expect(server.requests).toHaveLength(1);
    expect(credential.refreshCalls).toBe(0);
    expect(credential.token).toBe('replacement');
  });

  it('should_call_onUnauthorized_once_and_enter_reauth_required_when_refresh_returns_1101', async () => {
    const { server, client, onUnauthorized, onEvent } = setup(expiredTokenRules(fail(1101, 401)));
    const settled = await Promise.allSettled(Array.from({ length: 20 }, () => client.request(LIST, [], undefined, undefined)));
    expect(server.count(REFRESH_PATH)).toBe(1);
    expect(onUnauthorized).toHaveBeenCalledTimes(1);
    expect(client.authState()).toBe('reauth_required');
    expect(onEvent.mock.calls.filter(([e]) => (e as { name: string }).name === 'console.sdk.reauth_required')).toHaveLength(1);
    for (const s of settled) {
      expect(s.status).toBe('rejected');
      const reason: unknown = s.status === 'rejected' ? s.reason : undefined;
      expect(isConsoleSdkError(reason) && reason.code).toBe(1101);
      expect(isConsoleSdkError(reason) && reason.retryClass).toBe('R1');
    }
    // no replay happened
    expect(server.requests.filter((r) => r.path !== REFRESH_PATH)).toHaveLength(20);
  });

  it('should_leave_reauth_required_after_a_later_successful_refresh', async () => {
    let refreshOk = false;
    const { client } = setup(expiredTokenRules(() => (refreshOk ? ok({ access_token: 'new' }) : fail(1101, 401))));
    await client.request(LIST, [], undefined, undefined).catch(() => undefined);
    expect(client.authState()).toBe('reauth_required');
    refreshOk = true;
    await client.request(LIST, [], undefined, undefined);
    expect(client.authState()).toBe('authenticated');
  });

  it('should_not_refresh_again_when_the_replay_also_gets_1101', async () => {
    const { server, client } = setup([
      { match: { path: REFRESH_PATH }, respond: ok({ access_token: 'new' }) },
      { respond: fail(1101, 401) },
    ]);
    await expect(client.request(LIST, [], undefined, undefined)).rejects.toMatchObject({ code: 1101 });
    expect(server.count(REFRESH_PATH)).toBe(1);
    expect(server.requests.filter((r) => r.path === LIST.path)).toHaveLength(2);
  });

  it('should_not_recurse_when_auth_refresh_itself_gets_1101', async () => {
    const onUnauthorized = vi.fn();
    const { server, credential, client } = setup([{ respond: fail(1101, 401) }], onUnauthorized);
    const refreshDesc: MethodDescriptor = { id: 'auth.refresh', method: 'POST', path: REFRESH_PATH, idempotent: false };
    await expect(client.request(refreshDesc, [], { refresh_token: 'rt' }, undefined)).rejects.toMatchObject({ code: 1101 });
    expect(credential.refreshCalls).toBe(0);
    expect(server.requests).toHaveLength(1);
  });

  it('should_not_refresh_on_other_401_codes', async () => {
    const { credential, client } = setup([{ respond: fail(1102, 401) }]);
    await expect(client.request(LIST, [], undefined, undefined)).rejects.toMatchObject({ code: 1102 });
    expect(credential.refreshCalls).toBe(0);
  });

  it('should_replay_a_mutation_with_the_same_request_id', async () => {
    const { server, client } = setup(expiredTokenRules(ok({ access_token: 'new' })));
    await client.request({ id: 'tenant.hosts.create', method: 'POST', path: '/api/v1/tenant/hosts', idempotent: true }, [], { n: 1 }, undefined);
    const ids = server.requests.filter((r) => r.path === '/api/v1/tenant/hosts').map((r) => r.headers['x-request-id']);
    expect(ids).toHaveLength(2);
    expect(ids[0]).toBe(ids[1]);
  });

  it('should_report_anonymous_without_a_token', () => {
    const { credential, client } = setup([]);
    credential.token = null;
    expect(client.authState()).toBe('anonymous');
  });
});
