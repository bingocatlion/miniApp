/**
 * Task 2.2: request assembly of the TS fallback pipeline (URL, headers, timeouts, envelope parsing).
 */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

import { isConsoleSdkError, type ConsoleSdkError } from '../../src/errors';
import type { MethodDescriptor } from '../../src/fallback/descriptor';
import { HttpClient, type HttpClientOptions } from '../../src/fallback/http-client';
import { createTenant } from '../../src/generated/tenant';
import { createOps } from '../../src/generated/ops';
import { SDK_VERSION } from '../../src/version';
import { createFakeServer, createTestCredential, fail, ok, type Rule } from '../helpers/fake-server';

const BASE = 'https://api.example.com/';
const GET_APPS: MethodDescriptor = { id: 'dev.apps.get', method: 'GET', path: '/api/v1/dev/apps/{app}', idempotent: false };

/**
 * Builds a client over a fake server.
 * @param rules server rules
 * @param o option overrides
 */
function setup(rules: Rule[], o: Partial<HttpClientOptions> = {}) {
  const server = createFakeServer(rules);
  const credential = createTestCredential(server.fetch, `${BASE}api/v1/${o.surface ?? 'dev'}/auth/refresh`, 'tok-1');
  const client = new HttpClient({ surface: 'dev', baseUrl: BASE, credential, locale: 'en-US', fetch: server.fetch, ...o });
  return { server, credential, client };
}

/**
 * Awaits a rejection and returns it as ConsoleSdkError.
 * @param p promise expected to reject
 */
async function rejectionOf(p: Promise<unknown>): Promise<ConsoleSdkError> {
  const e = await p.then(
    () => {
      throw new Error('expected rejection');
    },
    (err: unknown) => err,
  );
  if (!isConsoleSdkError(e)) throw e;
  return e;
}

describe('URL assembly', () => {
  it('should_join_baseUrl_and_full_generated_path_with_encoded_path_args_and_query', async () => {
    const { server, client } = setup([{ respond: ok({ id: 'a' }) }]);
    await client.request(GET_APPS, ['app 1/x'], undefined, { query: { lang: 'en', page: 2, skip: undefined, on: true } });
    expect(server.requests[0]?.url.href).toBe('https://api.example.com/api/v1/dev/apps/app%201%2Fx?lang=en&page=2&on=true');
  });

  it.each([
    ['dev', '/api/v1/dev/apps'],
    ['tenant', '/api/v1/tenant/apps'],
    ['ops', '/api/v1/admin/apps'],
  ] as const)('should_prefix_catalog_relative_path_for_%s', async (surface, expected) => {
    const { server, client } = setup([{ respond: ok([]) }], { surface });
    await client.request({ id: 'x.apps.list', method: 'GET', path: '/apps', idempotent: false }, [], undefined, undefined);
    expect(server.requests[0]?.path).toBe(expected);
  });

  it('should_keep_a_base_path_prefix', async () => {
    const { server, client } = setup([{ respond: ok() }], { baseUrl: 'https://gw.example.com/owl/' });
    await client.request(GET_APPS, ['a'], undefined, undefined);
    expect(server.requests[0]?.path).toBe('/owl/api/v1/dev/apps/a');
  });

  it('should_reject_with_9012_and_send_nothing_when_path_belongs_to_another_surface', async () => {
    const { server, client } = setup([{ respond: ok() }], { surface: 'tenant' });
    const e = await rejectionOf(client.request(GET_APPS, ['a'], undefined, undefined));
    expect(e.code).toBe(9012);
    expect(server.requests).toHaveLength(0);
  });

  it('should_allow_public_paths_on_any_surface', async () => {
    const { server, client } = setup([{ respond: ok() }], { surface: 'tenant' });
    await client.request({ id: 'public.locales.get', method: 'GET', path: '/api/v1/public/locales', idempotent: false }, [], undefined, undefined);
    expect(server.requests[0]?.path).toBe('/api/v1/public/locales');
  });

  it.each([[[]], [['a', 'b']]])('should_reject_with_1001_when_path_arg_count_mismatches_%#', async (args) => {
    const { server, client } = setup([{ respond: ok() }]);
    const e = await rejectionOf(client.request(GET_APPS, args, undefined, undefined));
    expect(e.code).toBe(1001);
    expect(server.requests).toHaveLength(0);
  });
});

describe('headers', () => {
  it('should_send_accept_language_sdk_version_traceparent_and_bearer', async () => {
    const { server, client } = setup([{ respond: ok() }]);
    await client.request(GET_APPS, ['a'], undefined, undefined);
    const h = server.requests[0]?.headers ?? {};
    expect(h['accept-language']).toBe('en-US');
    expect(h['x-sdk-version']).toBe(SDK_VERSION);
    expect(h['traceparent']).toMatch(/^00-[0-9a-f]{32}-[0-9a-f]{16}-01$/);
    expect(h['traceparent']).not.toMatch(/^00-0{32}-/);
    expect(h['authorization']).toBe('Bearer tok-1');
    expect(h['accept']).toBe('application/json');
  });

  it('should_default_accept_language_to_platform_default_when_no_locale_and_no_navigator', async () => {
    const { server, client } = setup([{ respond: ok() }], { locale: undefined });
    vi.stubGlobal('navigator', undefined);
    await client.request(GET_APPS, ['a'], undefined, undefined);
    vi.unstubAllGlobals();
    expect(server.requests[0]?.headers['accept-language']).toBe('zh-CN');
  });

  it('should_omit_authorization_when_no_token', async () => {
    const { server, credential, client } = setup([{ respond: ok() }]);
    credential.token = null;
    await client.request(GET_APPS, ['a'], undefined, undefined);
    expect(server.requests[0]?.headers['authorization']).toBeUndefined();
  });

  it('should_read_the_token_per_request', async () => {
    const { server, credential, client } = setup([{ respond: ok() }]);
    await client.request(GET_APPS, ['a'], undefined, undefined);
    credential.token = 'tok-2';
    await client.request(GET_APPS, ['a'], undefined, undefined);
    expect(server.requests.map((r) => r.headers['authorization'])).toEqual(['Bearer tok-1', 'Bearer tok-2']);
  });

  it('should keep an in-progress retry in the tenant where the call started', async () => {
    vi.useFakeTimers();
    try {
      const target = { id: 'admin.apps.list', method: 'GET', path: '/apps', idempotent: false } as const;
      const { client, server } = setup([{ respond: fail(1005, 429), times: 1 }, { respond: ok([]) }], {
        surface: 'ops', tenantId: 'mp_tnt_a',
      });
      const previous = client.request(target, [], undefined, undefined);
      client.setTenant('mp_tnt_b');
      await vi.runAllTimersAsync();
      await previous;
      await client.request(target, [], undefined, undefined);

      expect(server.requests.map(request => request.headers['x-tenant-id'])).toEqual(['mp_tnt_a', 'mp_tnt_a', 'mp_tnt_b']);
    } finally {
      vi.useRealTimers();
    }
  });

  it('should_send_x_tenant_id_only_on_ops_with_a_tenant', async () => {
    const ops = setup([{ respond: ok() }], { surface: 'ops', tenantId: 'tnt_1' });
    await ops.client.request({ id: 'admin.apps.list', method: 'GET', path: '/api/v1/admin/apps', idempotent: false }, [], undefined, undefined);
    expect(ops.server.requests[0]?.headers['x-tenant-id']).toBe('tnt_1');

    const opsNoTenant = setup([{ respond: ok() }], { surface: 'ops' });
    await opsNoTenant.client.request({ id: 'admin.apps.list', method: 'GET', path: '/apps', idempotent: false }, [], undefined, undefined);
    expect(opsNoTenant.server.requests[0]?.headers['x-tenant-id']).toBeUndefined();
  });

  it('should_never_send_x_tenant_id_from_a_dev_instance', async () => {
    const { server, client } = setup([{ respond: ok() }], { surface: 'dev', tenantId: 'tnt_1' });
    await client.request(GET_APPS, ['a'], undefined, undefined);
    expect(server.requests[0]?.headers['x-tenant-id']).toBeUndefined();
  });

  it('should_switch_x_tenant_id_after_setTenant', async () => {
    const { server, client } = setup([{ respond: ok() }], { surface: 'ops', tenantId: 'tnt_1' });
    const d: MethodDescriptor = { id: 'admin.apps.list', method: 'GET', path: '/apps', idempotent: false };
    await client.request(d, [], undefined, undefined);
    client.setTenant('tnt_2');
    await client.request(d, [], undefined, undefined);
    client.setTenant(null);
    await client.request(d, [], undefined, undefined);
    expect(server.requests.map((r) => r.headers['x-tenant-id'])).toEqual(['tnt_1', 'tnt_2', undefined]);
  });

  it('should_send_no_body_no_content_type_and_no_request_id_on_get', async () => {
    const { server, client } = setup([{ respond: ok() }]);
    await client.request(GET_APPS, ['a'], { ignored: true }, undefined);
    const r = server.requests[0];
    expect(r?.bodyKind).toBe('none');
    expect(r?.headers['content-type']).toBeUndefined();
    expect(r?.headers['x-request-id']).toBeUndefined();
  });

  it('should_send_json_content_type_on_json_mutation', async () => {
    const { server, client } = setup([{ respond: ok() }]);
    await client.request({ id: 'dev.apps.update', method: 'PATCH', path: '/api/v1/dev/apps/{app}', idempotent: true }, ['a'], { name: 'n' }, undefined);
    expect(server.requests[0]?.headers['content-type']).toBe('application/json');
  });
});

describe('timeouts', () => {
  beforeEach(() => {
    vi.useFakeTimers();
  });
  afterEach(() => {
    vi.useRealTimers();
  });

  it('should_time_out_a_request_after_30s_with_9002', async () => {
    const { server, client } = setup([{ respond: { hang: true } }]);
    // One attempt: the single GET transport retry is covered in retry.test.ts.
    const p = rejectionOf(client.request(GET_APPS, ['a'], undefined, { retry: false }));
    let settled = false;
    void p.then(() => {
      settled = true;
    });
    await vi.advanceTimersByTimeAsync(29_999);
    expect(settled).toBe(false);
    await vi.advanceTimersByTimeAsync(1);
    const e = await p;
    expect(e.code).toBe(9002);
    expect(server.requests).toHaveLength(1);
  });

  it('should_allow_10_minutes_for_a_multipart_upload', async () => {
    const { client } = setup([{ respond: { hang: true } }]);
    const form = new FormData();
    form.append('file', new Blob(['x']), 'pkg.zip');
    const p = rejectionOf(client.request({ id: 'dev.versions.upload', method: 'POST', path: '/api/v1/dev/apps/{app}/versions', idempotent: false }, ['a'], form, undefined));
    let settled = false;
    void p.then(() => {
      settled = true;
    });
    await vi.advanceTimersByTimeAsync(599_999);
    expect(settled).toBe(false);
    await vi.advanceTimersByTimeAsync(1);
    expect((await p).code).toBe(9002);
  });

  it('should_use_upload_timeout_when_descriptor_says_upload', async () => {
    const { client } = setup([{ respond: { hang: true } }]);
    const p = rejectionOf(client.request({ id: 'dev.versions.upload', method: 'POST', path: '/api/v1/dev/apps/{app}/versions', idempotent: false, upload: true }, ['a'], { x: 1 }, undefined));
    let settled = false;
    void p.then(() => {
      settled = true;
    });
    await vi.advanceTimersByTimeAsync(30_000);
    expect(settled).toBe(false);
    await vi.advanceTimersByTimeAsync(570_000);
    expect((await p).code).toBe(9002);
  });

  it('should_map_caller_abort_to_9003', async () => {
    const { client } = setup([{ respond: { hang: true } }]);
    const ac = new AbortController();
    const p = rejectionOf(client.request(GET_APPS, ['a'], undefined, { signal: ac.signal }));
    ac.abort();
    expect((await p).code).toBe(9003);
  });
});

describe('envelope parsing', () => {
  it('should_return_data_of_a_success_envelope', async () => {
    const { client } = setup([{ respond: ok({ id: 'app_1' }) }]);
    await expect(client.request(GET_APPS, ['a'], undefined, undefined)).resolves.toEqual({ id: 'app_1' });
  });

  it('should_return_a_page_when_envelope_has_pagination', async () => {
    const pagination = { page: 1, page_size: 20, total: 1, total_pages: 1 };
    const { client } = setup([{ respond: ok([{ id: 'x' }], { pagination }) }]);
    await expect(client.request({ id: 'dev.apps.list', method: 'GET', path: '/apps', idempotent: false }, [], undefined, undefined)).resolves.toEqual({
      items: [{ id: 'x' }],
      pagination,
    });
  });

  it('sends the typed search query and returns items, fallback and pagination together', async () => {
    const pagination = { page: 2, page_size: 20, total: 21, total_pages: 2 };
    const items = [{ kind: 'org', org_id: 'mp_org_01K4K37TAQFPTC7Z4H18K12EZV', name: '天気', highlight: [] }];
    const { server, client } = setup([{ respond: ok({ items, fallback: true }, { pagination }) }], { surface: 'tenant' });
    const api = createTenant(client.call);

    await expect(api.search({ q: '天気 + 地図', type: 'orgs', page: 2 })).resolves.toEqual({ items, fallback: true, pagination });
    const request = server.requests[0];
    expect(request?.url.pathname).toBe('/api/v1/tenant/search');
    expect(Object.fromEntries(request?.url.searchParams ?? [])).toEqual({ q: '天気 + 地図', type: 'orgs', page: '2' });
  });

  it('should_throw_console_sdk_error_with_envelope_fields', async () => {
    const { client } = setup([{ respond: fail(1103, 403, { error_key: 'error.permission.denied', details: { need: 'x' } }) }]);
    const e = await rejectionOf(client.request(GET_APPS, ['a'], undefined, undefined));
    expect(e.code).toBe(1103);
    expect(e.errorKey).toBe('error.permission.denied');
    expect(e.requestId).toBe('req_1103');
    expect(e.details).toEqual({ need: 'x' });
    expect(e.httpStatus).toBe(403);
    expect(e.retryClass).toBe('R0');
  });

  it.each([
    [500, 1000],
    [404, 1000],
    [502, 1003],
    [503, 1003],
    [504, 1003],
    [429, 1005],
  ])('should_map_non_envelope_http_%i_to_%i', async (status, code) => {
    const { client } = setup([{ respond: { status, raw: '<html>gateway</html>' } }, { respond: ok() }]);
    const e = await rejectionOf(client.request({ ...GET_APPS, method: 'POST', idempotent: false }, ['a'], undefined, { retry: false }));
    expect(e.code).toBe(code);
    expect(e.httpStatus).toBe(status);
  });

  it('should_take_request_id_from_response_header_when_body_has_none', async () => {
    const { client } = setup([{ respond: { status: 403, headers: { 'X-Request-Id': 'req_h' }, body: { code: 1103, message: 'm' } } }]);
    const e = await rejectionOf(client.request(GET_APPS, ['a'], undefined, undefined));
    expect(e.requestId).toBe('req_h');
  });

  it('should_map_network_failure_to_9001', async () => {
    const { client } = setup([{ respond: { networkError: true } }]);
    const e = await rejectionOf(client.request(GET_APPS, ['a'], undefined, { retry: false }));
    expect(e.code).toBe(9001);
  });
});

describe('generated namespaces', () => {
  it('should_drive_tenant_namespace_through_call', async () => {
    const { server, client } = setup([{ respond: ok([], { pagination: { page: 1, page_size: 20, total: 0, total_pages: 0 } }) }], { surface: 'tenant' });
    await createTenant(client.call).reviews.list(undefined, { query: { page: 1 } });
    expect(server.requests[0]?.url.pathname).toBe('/api/v1/tenant/reviews');
    expect(server.requests[0]?.url.search).toBe('?page=1');
  });

  it('should_map_ops_namespace_to_admin_paths', async () => {
    const { server, client } = setup([{ respond: ok([]) }], { surface: 'ops' });
    await createOps(client.call).approvals.list();
    expect(server.requests[0]?.path).toBe('/api/v1/admin/approvals');
  });
});
