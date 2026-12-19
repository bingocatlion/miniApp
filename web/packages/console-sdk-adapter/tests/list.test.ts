import { disposeAllConsoleSdks } from '@mp/console-sdk';
import { createApp, effectScope } from 'vue';
import { afterEach, expect, it, vi } from 'vitest';
import { createMpApi } from '../src';
import type { MpApi } from '../src';
import { useList } from '../src/vue/list';
import { provideConsoleSdk, useSdk } from '../src/vue/sdk';

afterEach(async () => {
  await disposeAllConsoleSdks();
  vi.useRealTimers();
});

/** Makes the generated developer API use the supplied local test transport. */
function fixture(fetch: typeof globalThis.fetch) {
  return createMpApi({
    surface: 'dev', baseUrl: 'https://fixture.test', engine: 'ts', fetch,
    getAccessToken: () => 'fixture-access', refresh: async () => null, clear: vi.fn()
  });
}

/** Uses the same generated query in the polling and cancellation tests. */
function query(api: MpApi<'dev'>['api'], options: { signal: AbortSignal }) {
  return api.auth.userInfo(undefined, options);
}

it('keeps the app SDK lazy and verifies the requested surface', async () => {
  const app = createApp({});
  const client = await fixture(vi.fn());
  const source = vi.fn(async () => client);
  provideConsoleSdk(app, source);
  const getDev = app.runWithContext(() => useSdk('dev'));
  const getOps = app.runWithContext(() => useSdk('ops'));
  expect(source).not.toHaveBeenCalled();
  await expect(getDev()).resolves.toBe(client);
  await expect(getOps()).rejects.toThrow('configured for dev');
});

it('aborts the actual SDK request when its Vue scope is removed', async () => {
  const received = Promise.withResolvers<AbortSignal>();
  const transport = vi.fn<typeof globalThis.fetch>().mockImplementation(async (_url, init) => {
    const signal = init!.signal!;
    received.resolve(signal);
    return new Promise((_, reject) => signal.addEventListener('abort', () => reject(signal.reason), { once: true }));
  });
  const client = await fixture(transport);
  const scope = effectScope();

  scope.run(() => useList(query, { sdk: async () => client }));
  const signal = await received.promise;
  expect(signal.aborted).toBe(false);
  scope.stop();
  expect(signal.aborted).toBe(true);
  expect(transport).toHaveBeenCalledOnce();
});

it('doubles polling below ten percent and restores the interval after headers recover', async () => {
  vi.useFakeTimers();
  const profile = {
    user_ref: 'user_fixture', username: 'Ada', roles: [], buttons: [], home_path: '/', locale: 'en-US', orgs: []
  };
  const transport = vi.fn<typeof globalThis.fetch>().mockImplementation(async () => Response.json(
    { code: 0, data: profile }, { headers: { 'RateLimit-Limit': '100', 'RateLimit-Remaining': transport.mock.calls.length === 1 ? '5' : '10' } }
  ));
  const client = await fixture(transport);
  const observer = vi.fn();
  client.sdk.on(observer);
  const scope = effectScope();

  try {
    const list = scope.run(() => useList(query, { sdk: async () => client, pollMs: 15_000, immediate: false }))!;
    await list.refresh();
    expect(list.data.value).toMatchObject(profile);
    expect(observer).toHaveBeenCalledOnce();
    expect(observer.mock.calls[0][0].name).toBe('console.sdk.rate_limit_low');
    await vi.advanceTimersByTimeAsync(29_999);
    expect(transport).toHaveBeenCalledTimes(1);
    await vi.advanceTimersByTimeAsync(1);
    expect(transport).toHaveBeenCalledTimes(2);
    await vi.advanceTimersByTimeAsync(14_999);
    expect(transport).toHaveBeenCalledTimes(2);
    await vi.advanceTimersByTimeAsync(1);
    expect(transport).toHaveBeenCalledTimes(3);
  } finally {
    scope.stop();
  }
  await vi.advanceTimersByTimeAsync(30_000);
  expect(transport).toHaveBeenCalledTimes(3);
});

it('preserves the last successful result when a refresh is denied', async () => {
  const transport = vi.fn<typeof globalThis.fetch>()
    .mockResolvedValueOnce(Response.json({ code: 0, data: { username: 'Ada' } }))
    .mockResolvedValueOnce(Response.json({ code: 1103 }, { status: 403 }));
  const client = await fixture(transport);
  const scope = effectScope();
  try {
    const list = scope.run(() => useList(query, { sdk: async () => client, immediate: false }))!;
    await list.refresh();
    await list.refresh();
    expect(list.data.value).toEqual({ username: 'Ada' });
    expect(list.error.value).toMatchObject({ code: 1103 });
    expect(list.loading.value).toBe(false);
  } finally {
    scope.stop();
  }
});
