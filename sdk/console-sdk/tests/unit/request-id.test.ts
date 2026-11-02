/**
 * Task 2.3: mutation request_id (UUIDv7, header + body, reused on retry) and local 1001 for revisioned
 * mutations without expected_revision (no network request).
 */
import { describe, expect, it } from 'vitest';

import { isConsoleSdkError } from '../../src/errors';
import type { MethodDescriptor } from '../../src/fallback/descriptor';
import { HttpClient } from '../../src/fallback/http-client';
import { uuidv7 } from '../../src/ids';
import { createFakeServer, createTestCredential, ok, type Rule } from '../helpers/fake-server';

const BASE = 'https://api.example.com';
const UUID_V7 = /^[0-9a-f]{8}-[0-9a-f]{4}-7[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/;
const DECIDE: MethodDescriptor = { id: 'tenant.reviews.decide', method: 'POST', path: '/api/v1/tenant/reviews/{id}:decide', idempotent: true, revisioned: true };

/**
 * Builds a tenant client over a fake server.
 * @param rules server rules
 */
function setup(rules: Rule[] = [{ respond: ok() }]) {
  const server = createFakeServer(rules);
  const credential = createTestCredential(server.fetch, `${BASE}/api/v1/tenant/auth/refresh`, 'tok');
  return { server, client: new HttpClient({ surface: 'tenant', baseUrl: BASE, credential, fetch: server.fetch }) };
}

describe('uuidv7', () => {
  it('should_produce_version_7_variant_10_uuids', () => {
    for (let i = 0; i < 50; i++) expect(uuidv7()).toMatch(UUID_V7);
  });

  it('should_encode_the_millisecond_timestamp_in_the_first_48_bits', () => {
    const id = uuidv7(0x0123_4567_89ab);
    expect(id.slice(0, 13).replace('-', '')).toBe('0123456789ab');
  });

  it('should_sort_by_creation_time_across_milliseconds', () => {
    const a = uuidv7(1_700_000_000_000);
    const b = uuidv7(1_700_000_000_001);
    expect(a < b).toBe(true);
  });

  it('should_be_unique', () => {
    const s = new Set(Array.from({ length: 1000 }, () => uuidv7(1)));
    expect(s.size).toBe(1000);
  });
});

describe('mutation request_id', () => {
  it('should_write_the_same_uuidv7_to_header_and_body', async () => {
    const { server, client } = setup();
    await client.request({ id: 'tenant.hosts.create', method: 'POST', path: '/api/v1/tenant/hosts', idempotent: true }, [], { name: 'h' }, undefined);
    const r = server.requests[0];
    const id = r?.headers['x-request-id'];
    expect(id).toMatch(UUID_V7);
    expect(r?.body).toEqual({ name: 'h', request_id: id });
  });

  it('should_generate_one_for_a_non_idempotent_mutation_too', async () => {
    const { server, client } = setup();
    await client.request({ id: 'auth.logout', method: 'POST', path: '/api/v1/tenant/auth/logout', idempotent: false }, [], undefined, undefined);
    const r = server.requests[0];
    expect(r?.headers['x-request-id']).toMatch(UUID_V7);
    expect(r?.body).toEqual({ request_id: r?.headers['x-request-id'] });
  });

  it('should_use_a_fresh_id_per_call', async () => {
    const { server, client } = setup();
    const d: MethodDescriptor = { id: 'tenant.hosts.create', method: 'POST', path: '/api/v1/tenant/hosts', idempotent: true };
    await client.request(d, [], {}, undefined);
    await client.request(d, [], {}, undefined);
    expect(server.requests[0]?.headers['x-request-id']).not.toBe(server.requests[1]?.headers['x-request-id']);
  });

  it('should_use_the_caller_request_id_from_opts_for_an_explicit_retry', async () => {
    const { server, client } = setup();
    await client.request({ id: 'tenant.hosts.create', method: 'POST', path: '/api/v1/tenant/hosts', idempotent: true }, [], { a: 1 }, { requestId: 'r-explicit' });
    expect(server.requests[0]?.headers['x-request-id']).toBe('r-explicit');
    expect(server.requests[0]?.body).toEqual({ a: 1, request_id: 'r-explicit' });
  });

  it('should_reuse_a_request_id_already_in_the_body', async () => {
    const { server, client } = setup();
    await client.request({ id: 'tenant.hosts.create', method: 'POST', path: '/api/v1/tenant/hosts', idempotent: true }, [], { request_id: 'r-body' }, undefined);
    expect(server.requests[0]?.headers['x-request-id']).toBe('r-body');
  });

  it('should_not_mutate_the_caller_body', async () => {
    const { client } = setup();
    const body = { a: 1 };
    await client.request({ id: 'tenant.hosts.create', method: 'POST', path: '/api/v1/tenant/hosts', idempotent: true }, [], body, undefined);
    expect(body).toEqual({ a: 1 });
  });

  it('should_add_request_id_as_a_form_field_for_multipart_without_touching_the_caller_form', async () => {
    const { server, client } = setup();
    const form = new FormData();
    form.append('file', new Blob(['x']), 'pkg.zip');
    await client.request({ id: 'dev.versions.upload', method: 'POST', path: '/api/v1/tenant/upload', idempotent: false }, [], form, undefined);
    const r = server.requests[0];
    expect(r?.bodyKind).toBe('form');
    expect(r?.headers['x-request-id']).toMatch(UUID_V7);
    expect((r?.body as Record<string, string>).request_id).toBe(r?.headers['x-request-id']);
    expect(r?.headers['content-type']).toBeUndefined();
    expect(form.has('request_id')).toBe(false);
  });

  it('should_send_delete_with_header_only', async () => {
    const { server, client } = setup();
    await client.request({ id: 'tenant.hosts.delete', method: 'DELETE', path: '/api/v1/tenant/hosts/{h}', idempotent: true }, ['h1'], undefined, undefined);
    expect(server.requests[0]?.headers['x-request-id']).toMatch(UUID_V7);
    expect(server.requests[0]?.bodyKind).toBe('none');
  });

  it('should_not_send_request_id_on_get', async () => {
    const { server, client } = setup();
    await client.request({ id: 'tenant.hosts.list', method: 'GET', path: '/api/v1/tenant/hosts', idempotent: false }, [], undefined, { requestId: 'x' });
    expect(server.requests[0]?.headers['x-request-id']).toBeUndefined();
  });
});

describe('expected_revision precheck', () => {
  it('should_throw_1001_locally_with_zero_network_requests_when_expected_revision_is_missing', async () => {
    // Given a revisioned mutation without expected_revision
    const { server, client } = setup();
    // When
    const e: unknown = await client.request(DECIDE, ['rv_1'], { decision: 'approve' }, undefined).catch((x: unknown) => x);
    // Then
    expect(isConsoleSdkError(e) && e.code).toBe(1001);
    expect(isConsoleSdkError(e) && e.details).toEqual({ fields: ['expected_revision'], method_id: 'tenant.reviews.decide' });
    expect(server.requests).toHaveLength(0);
  });

  it.each([[undefined], [null], [{}], [{ expected_revision: null }], [{ expected_revision: '7' }]])(
    'should_reject_invalid_body_%#',
    async (body) => {
      const { server, client } = setup();
      await expect(client.request(DECIDE, ['rv_1'], body, undefined)).rejects.toMatchObject({ code: 1001 });
      expect(server.requests).toHaveLength(0);
    },
  );

  it.each([[0], [7]])('should_send_when_expected_revision_is_%i', async (rev) => {
    const { server, client } = setup();
    await client.request(DECIDE, ['rv_1'], { decision: 'approve', expected_revision: rev }, undefined);
    expect(server.requests).toHaveLength(1);
    expect((server.requests[0]?.body as Record<string, unknown>).expected_revision).toBe(rev);
  });

  it('should_not_require_expected_revision_on_a_revisioned_get', async () => {
    const { server, client } = setup();
    await client.request({ id: 'tenant.reviews.get', method: 'GET', path: '/api/v1/tenant/reviews/{id}', idempotent: false, revisioned: true }, ['rv_1'], undefined, undefined);
    expect(server.requests).toHaveLength(1);
  });

  it('should_accept_expected_revision_as_a_multipart_field', async () => {
    const { server, client } = setup();
    const form = new FormData();
    form.append('expected_revision', '3');
    await client.request({ ...DECIDE }, ['rv_1'], form, undefined);
    expect(server.requests).toHaveLength(1);
  });
});
