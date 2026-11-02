/**
 * Task 2.7: RateLimit-Remaining is recorded; below 10 % of RateLimit-Limit a warn event is emitted once
 * (again only after recovering to ≥ 10 %).
 */
import { describe, expect, it, vi } from 'vitest';

import type { SdkEvent } from '../../src/events';
import type { MethodDescriptor } from '../../src/fallback/descriptor';
import { HttpClient } from '../../src/fallback/http-client';
import { RateLimitMonitor } from '../../src/fallback/rate-limit';
import type { SdkLogger } from '../../src/logger';
import { createFakeServer, createTestCredential, fail, ok } from '../helpers/fake-server';

const BASE = 'https://api.example.com';
const GET: MethodDescriptor = { id: 'tenant.hosts.list', method: 'GET', path: '/api/v1/tenant/hosts', idempotent: false };

/**
 * Headers of a response with the given limit / remaining.
 * @param limit RateLimit-Limit
 * @param remaining RateLimit-Remaining
 */
function rl(limit: number | null, remaining: number | null): Headers {
  const h = new Headers();
  if (limit !== null) h.set('RateLimit-Limit', String(limit));
  if (remaining !== null) h.set('RateLimit-Remaining', String(remaining));
  return h;
}

describe('RateLimitMonitor', () => {
  it('should_record_limit_remaining_and_reset', () => {
    const m = new RateLimitMonitor(vi.fn());
    const h = rl(600, 120);
    h.set('RateLimit-Reset', '30');
    m.record(h);
    expect(m.snapshot()).toEqual({ limit: 600, remaining: 120, resetSeconds: 30, ratio: 0.2, low: false });
  });

  it('should_emit_once_while_below_10_percent', () => {
    const onLow = vi.fn();
    const m = new RateLimitMonitor(onLow);
    m.record(rl(100, 9));
    m.record(rl(100, 5));
    m.record(rl(100, 1));
    expect(onLow).toHaveBeenCalledTimes(1);
    expect(onLow).toHaveBeenCalledWith({ limit: 100, remaining: 9, resetSeconds: undefined, ratio: 0.09, low: true });
    expect(m.snapshot().low).toBe(true);
  });

  it('should_emit_again_after_recovering', () => {
    const onLow = vi.fn();
    const m = new RateLimitMonitor(onLow);
    m.record(rl(100, 5));
    m.record(rl(100, 50));
    expect(m.snapshot().low).toBe(false);
    m.record(rl(100, 2));
    expect(onLow).toHaveBeenCalledTimes(2);
  });

  it.each([
    ['exactly 10%', rl(100, 10)],
    ['no limit header', rl(null, 1)],
    ['no remaining header', rl(100, null)],
    ['garbage', new Headers({ 'RateLimit-Limit': 'x', 'RateLimit-Remaining': 'y' })],
    ['zero limit', rl(0, 0)],
  ])('should_not_emit_for_%s', (_n, h) => {
    const onLow = vi.fn();
    new RateLimitMonitor(onLow).record(h);
    expect(onLow).not.toHaveBeenCalled();
  });

  it('should_keep_the_last_snapshot_when_a_response_has_no_headers', () => {
    const m = new RateLimitMonitor(vi.fn());
    m.record(rl(100, 50));
    m.record(new Headers());
    expect(m.snapshot().remaining).toBe(50);
  });
});

describe('pipeline integration', () => {
  it('should_emit_one_warn_event_for_three_low_responses_and_log_warn', async () => {
    const low = { 'RateLimit-Limit': '100', 'RateLimit-Remaining': '5' };
    const server = createFakeServer([
      { respond: { ...ok(), headers: low }, times: 2 },
      { respond: fail(1103, 403, {}, low) },
    ]);
    const events: SdkEvent[] = [];
    const logger: SdkLogger = { debug: vi.fn(), info: vi.fn(), warn: vi.fn() };
    const client = new HttpClient({
      surface: 'tenant',
      baseUrl: BASE,
      credential: createTestCredential(server.fetch, `${BASE}/r`, 't'),
      fetch: server.fetch,
      logger,
      instanceKey: 'tenant|https://api.example.com|',
      onEvent: (e) => events.push(e),
    });
    await client.request(GET, [], undefined, undefined);
    await client.request(GET, [], undefined, undefined);
    await client.request(GET, [], undefined, undefined).catch(() => undefined);
    const lowEvents = events.filter((e) => e.name === 'console.sdk.rate_limit_low');
    expect(lowEvents).toHaveLength(1);
    expect(lowEvents[0]).toMatchObject({ instance: 'tenant|https://api.example.com|', data: { limit: 100, remaining: 5, ratio: 0.05 } });
    expect(vi.mocked(logger.warn).mock.calls.filter(([ev]) => ev === 'console_sdk.rate_limit_low')).toHaveLength(1);
    expect(client.rateLimit().low).toBe(true);
  });
});
