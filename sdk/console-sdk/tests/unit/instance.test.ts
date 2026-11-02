/**
 * Task 2.6: instance registry keyed by (surface, baseUrl, tenantId?), initConsoleSdk, readiness(), setTenant,
 * dispose. CS-05: two environments on one page do not share tokens, base URLs or refresh state.
 */
import { afterEach, describe, expect, it, vi } from 'vitest';

import { isConsoleSdkError } from '../../src/errors';
import type { SdkEvent } from '../../src/events';
import { disposeAllConsoleSdks, getConsoleSdk, initConsoleSdk, instanceKey, listConsoleSdks } from '../../src/instance';
import { createFakeServer, createTestCredential, fail, ok, type Rule } from '../helpers/fake-server';

const STAGING = 'https://staging.example.com';
const PROD = 'https://api.example.com';

/**
 * Credential + server pair for one environment.
 * @param base base URL
 * @param surface path segment of the refresh endpoint
 * @param rules server rules
 * @param token initial token
 */
function env(base: string, surface: string, rules: Rule[], token: string | null = 'tok') {
  const server = createFakeServer(rules);
  const credential = createTestCredential(server.fetch, `${base}/api/v1/${surface}/auth/refresh`, token);
  return { server, credential };
}

afterEach(async () => {
  await disposeAllConsoleSdks();
});

describe('instanceKey', () => {
  it.each([
    ['tenant', 'https://a.example.com/', undefined, 'tenant|https://a.example.com|'],
    ['tenant', 'https://a.example.com', null, 'tenant|https://a.example.com|'],
    ['ops', 'https://a.example.com//', 'tnt_1', 'ops|https://a.example.com|tnt_1'],
  ] as const)('should_normalize_%s_%s_%s', (surface, base, tenant, expected) => {
    expect(instanceKey(surface, base, tenant)).toBe(expected);
  });
});

describe('initConsoleSdk', () => {
  it('should_create_a_ts_instance_with_generated_management_namespace', async () => {
    const { server, credential } = env(PROD, 'tenant', [{ respond: ok([]) }]);
    const sdk = await initConsoleSdk({ surface: 'tenant', baseUrl: PROD, credential, engine: 'ts', fetch: server.fetch });
    expect(sdk.surface).toBe('tenant');
    expect(sdk.engine).toBe('ts');
    expect(sdk.realtime).toBeUndefined();
    await sdk.management.reviews.list();
    expect(server.requests[0]?.url.href).toBe(`${PROD}/api/v1/tenant/reviews`);
  });

  it('should_map_ops_management_to_admin_paths', async () => {
    const { server, credential } = env(PROD, 'admin', [{ respond: ok([]) }]);
    const sdk = await initConsoleSdk({ surface: 'ops', baseUrl: PROD, credential, engine: 'ts', fetch: server.fetch });
    await sdk.management.approvals.list();
    expect(server.requests[0]?.path).toBe('/api/v1/admin/approvals');
  });

  it('should_fall_back_to_ts_and_report_console_sdk_fallback_once_for_engine_auto', async () => {
    const { server, credential } = env(PROD, 'dev', []);
    const events: SdkEvent[] = [];
    const sdk = await initConsoleSdk({ surface: 'dev', baseUrl: PROD, credential, engine: 'auto', fetch: server.fetch, onEvent: (e) => events.push(e) });
    expect(sdk.engine).toBe('ts');
    expect(sdk.readiness().engine).toBe('ts');
    expect(events.filter((e) => e.name === 'console.sdk.fallback')).toHaveLength(1);
    expect(server.requests).toHaveLength(0);
  });

  it('should_default_engine_to_auto', async () => {
    const { server, credential } = env(PROD, 'dev', []);
    const onEvent = vi.fn();
    const sdk = await initConsoleSdk({ surface: 'dev', baseUrl: PROD, credential, fetch: server.fetch, onEvent });
    expect(sdk.engine).toBe('ts');
    expect(onEvent).toHaveBeenCalledTimes(1);
  });

  it('should_not_report_fallback_for_engine_ts', async () => {
    const { server, credential } = env(PROD, 'dev', []);
    const onEvent = vi.fn();
    await initConsoleSdk({ surface: 'dev', baseUrl: PROD, credential, engine: 'ts', fetch: server.fetch, onEvent });
    expect(onEvent).not.toHaveBeenCalled();
  });

  it('should_reject_engine_wasm_with_9012_until_the_wasm_build_exists', async () => {
    const { server, credential } = env(PROD, 'dev', []);
    const e: unknown = await initConsoleSdk({ surface: 'dev', baseUrl: PROD, credential, engine: 'wasm', fetch: server.fetch }).catch((x: unknown) => x);
    expect(isConsoleSdkError(e) && e.code).toBe(9012);
    expect(listConsoleSdks()).toHaveLength(0);
  });

  it('should_return_the_registered_instance_for_the_same_key', async () => {
    const { server, credential } = env(PROD, 'tenant', []);
    const a = await initConsoleSdk({ surface: 'tenant', baseUrl: PROD, credential, engine: 'ts', fetch: server.fetch });
    const b = await initConsoleSdk({ surface: 'tenant', baseUrl: `${PROD}/`, credential, engine: 'ts', fetch: server.fetch });
    expect(b).toBe(a);
    expect(getConsoleSdk('tenant', PROD)).toBe(a);
  });

  it('should_return_one_instance_for_concurrent_inits_of_the_same_key', async () => {
    const { server, credential } = env(PROD, 'tenant', []);
    const [a, b] = await Promise.all([
      initConsoleSdk({ surface: 'tenant', baseUrl: PROD, credential, engine: 'ts', fetch: server.fetch }),
      initConsoleSdk({ surface: 'tenant', baseUrl: PROD, credential, engine: 'ts', fetch: server.fetch }),
    ]);
    expect(a).toBe(b);
    expect(listConsoleSdks()).toHaveLength(1);
  });

  it('should_keep_distinct_instances_per_surface_baseUrl_and_tenant', async () => {
    const { server, credential } = env(PROD, 'x', []);
    const o = { credential, engine: 'ts' as const, fetch: server.fetch };
    const a = await initConsoleSdk({ ...o, surface: 'tenant', baseUrl: PROD });
    const b = await initConsoleSdk({ ...o, surface: 'dev', baseUrl: PROD });
    const c = await initConsoleSdk({ ...o, surface: 'tenant', baseUrl: STAGING });
    const d = await initConsoleSdk({ ...o, surface: 'ops', baseUrl: PROD, tenantId: 't1' });
    const e = await initConsoleSdk({ ...o, surface: 'ops', baseUrl: PROD, tenantId: 't2' });
    expect(new Set([a, b, c, d, e]).size).toBe(5);
    expect(listConsoleSdks()).toHaveLength(5);
  });

  it('should_ignore_tenantId_in_the_key_of_non_ops_surfaces', async () => {
    const { server, credential } = env(PROD, 'tenant', []);
    const sdk = await initConsoleSdk({ surface: 'tenant', baseUrl: PROD, credential, engine: 'ts', fetch: server.fetch, tenantId: 'tnt_x' });
    expect(sdk.key).toBe('tenant|https://api.example.com|');
  });
});

describe('CS-05 two environments on one page', () => {
  it('should_not_share_token_baseUrl_or_refresh_state', async () => {
    // Given staging whose token expired (refresh will hang) and production with a valid token
    let releaseRefresh!: () => void;
    const staging = env(STAGING, 'tenant', [
      {
        match: { path: '/api/v1/tenant/auth/refresh' },
        respond: ok({ access_token: 'stg-new' }),
      },
      { match: { headers: { authorization: 'Bearer stg-old' } }, respond: fail(1101, 401) },
      { respond: ok({ env: 'staging' }) },
    ], 'stg-old');
    const gatedRefresh = staging.credential.refresh;
    staging.credential.refresh = async () => {
      await new Promise<void>((r) => (releaseRefresh = r));
      return gatedRefresh();
    };
    const production = env(PROD, 'tenant', [{ respond: ok({ env: 'production' }) }], 'prod-tok');
    const stg = await initConsoleSdk({ surface: 'tenant', baseUrl: STAGING, credential: staging.credential, engine: 'ts', fetch: staging.server.fetch });
    const prod = await initConsoleSdk({ surface: 'tenant', baseUrl: PROD, credential: production.credential, engine: 'ts', fetch: production.server.fetch });

    // When staging triggers a refresh that is still pending
    const stgCall = stg.management.apps.list();
    await vi.waitFor(() => expect(releaseRefresh).toBeTypeOf('function'));

    // Then production completes with its own token and base URL without waiting
    await expect(prod.management.apps.list()).resolves.toEqual({ env: 'production' });
    expect(production.server.requests[0]?.headers.authorization).toBe('Bearer prod-tok');
    expect(production.server.requests[0]?.url.origin).toBe(PROD);
    expect(production.server.requests.every((r) => r.url.origin === PROD)).toBe(true);
    expect(staging.server.requests.every((r) => r.url.origin === STAGING)).toBe(true);
    expect(prod.readiness().management).toBe('authenticated');

    releaseRefresh();
    await expect(stgCall).resolves.toEqual({ env: 'staging' });
    expect(staging.server.requests.at(-1)?.headers.authorization).toBe('Bearer stg-new');
    expect(production.credential.refreshCalls).toBe(0);
  });
});

describe('readiness', () => {
  it('should_report_anonymous_authenticated_and_reauth_required', async () => {
    const e = env(PROD, 'tenant', [
      { match: { path: '/api/v1/tenant/auth/refresh' }, respond: fail(1101, 401) },
      { respond: fail(1101, 401) },
    ], null);
    const onUnauthorized = vi.fn();
    const sdk = await initConsoleSdk({ surface: 'tenant', baseUrl: PROD, credential: e.credential, engine: 'ts', fetch: e.server.fetch, onUnauthorized });
    expect(sdk.readiness()).toEqual({ engine: 'ts', foundation: 'ready', management: 'anonymous', realtime: undefined });
    e.credential.token = 'tok';
    expect(sdk.readiness().management).toBe('authenticated');
    await sdk.management.apps.list().catch(() => undefined);
    expect(sdk.readiness().management).toBe('reauth_required');
    expect(onUnauthorized).toHaveBeenCalledTimes(1);
  });
});

describe('setTenant', () => {
  it('should_switch_x_tenant_id_and_rekey_the_ops_instance', async () => {
    const { server, credential } = env(PROD, 'admin', [{ respond: ok([]) }]);
    const sdk = await initConsoleSdk({ surface: 'ops', baseUrl: PROD, credential, engine: 'ts', fetch: server.fetch, tenantId: 't1' });
    await sdk.management.approvals.list();
    sdk.setTenant('t2');
    await sdk.management.approvals.list();
    sdk.setTenant(null);
    await sdk.management.approvals.list();
    expect(server.requests.map((r) => r.headers['x-tenant-id'])).toEqual(['t1', 't2', undefined]);
    expect(sdk.key).toBe('ops|https://api.example.com|');
    expect(getConsoleSdk('ops', PROD)).toBe(sdk);
    expect(getConsoleSdk('ops', PROD, 't1')).toBeUndefined();
  });

  it('should_reject_a_switch_onto_the_key_of_another_live_instance', async () => {
    const { server, credential } = env(PROD, 'admin', []);
    await initConsoleSdk({ surface: 'ops', baseUrl: PROD, credential, engine: 'ts', fetch: server.fetch, tenantId: 't2' });
    const sdk = await initConsoleSdk({ surface: 'ops', baseUrl: PROD, credential, engine: 'ts', fetch: server.fetch, tenantId: 't1' });
    expect(() => sdk.setTenant('t2')).toThrow(expect.objectContaining({ code: 1001 }));
    expect(sdk.tenantId).toBe('t1');
  });

  it.each(['dev', 'tenant'] as const)('should_reject_setTenant_on_%s_with_9012', async (surface) => {
    const { server, credential } = env(PROD, surface, []);
    const sdk = await initConsoleSdk({ surface, baseUrl: PROD, credential, engine: 'ts', fetch: server.fetch });
    expect(() => sdk.setTenant('t1')).toThrow(expect.objectContaining({ code: 9012 }));
  });
});

describe('dispose', () => {
  it('should_unregister_abort_in_flight_and_reject_later_calls_with_9010', async () => {
    const { server, credential } = env(PROD, 'tenant', [{ respond: { hang: true } }]);
    const sdk = await initConsoleSdk({ surface: 'tenant', baseUrl: PROD, credential, engine: 'ts', fetch: server.fetch });
    const inflight = sdk.management.apps.list().catch((e: unknown) => e);
    await vi.waitFor(() => expect(server.requests).toHaveLength(1));
    await sdk.dispose();
    const e1 = await inflight;
    expect(isConsoleSdkError(e1) && e1.code).toBe(9010);
    expect(getConsoleSdk('tenant', PROD)).toBeUndefined();
    expect(sdk.readiness().foundation).toBe('disposed');
    const e2: unknown = await sdk.management.apps.list().catch((x: unknown) => x);
    expect(isConsoleSdkError(e2) && e2.code).toBe(9010);
    expect(server.requests).toHaveLength(1);
    await sdk.dispose();
  });

  it('should_create_a_fresh_instance_after_dispose', async () => {
    const { server, credential } = env(PROD, 'tenant', []);
    const a = await initConsoleSdk({ surface: 'tenant', baseUrl: PROD, credential, engine: 'ts', fetch: server.fetch });
    await a.dispose();
    const b = await initConsoleSdk({ surface: 'tenant', baseUrl: PROD, credential, engine: 'ts', fetch: server.fetch });
    expect(b).not.toBe(a);
  });
});
