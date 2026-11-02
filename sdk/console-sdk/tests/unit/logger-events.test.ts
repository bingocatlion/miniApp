/**
 * Secret redaction of logged headers, and the event hub isolating broken listeners.
 */
import { describe, expect, it, vi } from 'vitest';

import { EventHub } from '../../src/events';
import type { MethodDescriptor } from '../../src/fallback/descriptor';
import { HttpClient } from '../../src/fallback/http-client';
import { redactHeaders, type SdkLogger } from '../../src/logger';
import { createFakeServer, createTestCredential, ok } from '../helpers/fake-server';

describe('redactHeaders', () => {
  it.each([
    [{ Authorization: 'Bearer eyJ.secret' }, { Authorization: 'Bearer ***' }],
    [{ authorization: 'secret-no-scheme' }, { authorization: '***' }],
    [{ Cookie: 'sid=1' }, { Cookie: '***' }],
    [{ 'X-CSRF-Token': 'abc' }, { 'X-CSRF-Token': '***' }],
    [{ 'X-Request-Id': 'r1', Accept: 'application/json' }, { 'X-Request-Id': 'r1', Accept: 'application/json' }],
  ])('should_mask_secret_headers_%#', (input, expected) => {
    expect(redactHeaders(input)).toEqual(expected);
  });
});

describe('pipeline logging never leaks the token or the body', () => {
  it('should_not_log_the_access_token_or_body_values', async () => {
    const records: unknown[] = [];
    const sink = (event: string, fields?: Record<string, unknown>): void => {
      records.push({ event, fields });
    };
    const logger: SdkLogger = { debug: sink, info: sink, warn: sink };
    const server = createFakeServer([{ respond: ok({ id: 'x' }) }]);
    const client = new HttpClient({
      surface: 'tenant',
      baseUrl: 'https://api.example.com',
      credential: createTestCredential(server.fetch, 'https://api.example.com/r', 'SECRET-TOKEN-123'),
      fetch: server.fetch,
      logger,
    });
    const d: MethodDescriptor = { id: 'auth.password.change', method: 'POST', path: '/api/v1/tenant/auth/password:change', idempotent: false };
    await client.request(d, [], { old_password: 'PLAINTEXT-PW' }, undefined);
    const dump = JSON.stringify(records);
    expect(records.length).toBeGreaterThan(0);
    expect(dump).not.toContain('SECRET-TOKEN-123');
    expect(dump).not.toContain('PLAINTEXT-PW');
  });
});

describe('EventHub', () => {
  it('should_deliver_to_all_listeners_even_if_one_throws_and_report_the_error', () => {
    const onErr = vi.fn();
    const hub = new EventHub(onErr);
    const good = vi.fn();
    hub.on(() => {
      throw new Error('bad listener');
    });
    hub.on(good);
    hub.emit({ name: 'console.sdk.fallback', data: {} });
    expect(good).toHaveBeenCalledTimes(1);
    expect(onErr).toHaveBeenCalledTimes(1);
  });

  it('should_stop_delivering_after_unsubscribe_and_clear', () => {
    const hub = new EventHub();
    const a = vi.fn();
    const b = vi.fn();
    const offA = hub.on(a);
    hub.on(b);
    offA();
    hub.emit({ name: 'console.sdk.fallback', data: {} });
    hub.clear();
    hub.emit({ name: 'console.sdk.fallback', data: {} });
    expect(a).not.toHaveBeenCalled();
    expect(b).toHaveBeenCalledTimes(1);
  });
});
