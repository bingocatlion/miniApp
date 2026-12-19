import { disposeAllConsoleSdks, PERM } from '@mp/console-sdk';
import { effectScope } from 'vue';
import { afterEach, expect, it, vi } from 'vitest';
import { createMpApi } from '../src';
import type { MpApi } from '../src';
import { useMutation } from '../src/vue/mutation';

afterEach(async () => {
  await disposeAllConsoleSdks();
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

/** Uses the actual operations SDK against an in-process transport fixture. */
function fixture(fetch: typeof globalThis.fetch) {
  return createMpApi({
    surface: 'ops', baseUrl: 'https://fixture.test', engine: 'ts', fetch,
    getAccessToken: () => 'fixture-access', refresh: async () => null, clear: vi.fn()
  });
}

/** Uses the generated mutation and passes the composable's request options unchanged. */
function rotate(api: MpApi<'ops'>['api'], _input: undefined, options: { signal: AbortSignal; requestId: string }) {
  return api.signingKeys.rotate(undefined, options);
}

it('blocks a new submission offline and enables the same control after reconnection', async () => {
  const network = { onLine: false };
  const events = new EventTarget();
  vi.stubGlobal('navigator', network);
  vi.stubGlobal('window', events);
  const transport = vi.fn<typeof globalThis.fetch>().mockResolvedValue(Response.json({ code: 0, data: {} }));
  const client = await fixture(transport);
  const scope = effectScope();
  try {
    const mutation = scope.run(() => useMutation(rotate, { sdk: async () => client }))!;
    expect(mutation.disabled.value).toBe(true);
    expect(mutation.run(undefined)).toBeUndefined();
    expect(mutation.state.value).toBe('offline');
    expect(transport).not.toHaveBeenCalled();

    network.onLine = true;
    events.dispatchEvent(new Event('online'));
    expect(mutation.disabled.value).toBe(false);
    await mutation.run(undefined);
    expect(mutation.state.value).toBe('success');
    expect(transport).toHaveBeenCalledOnce();
  } finally {
    scope.stop();
  }
});

it('blocks a missing permission and gives concurrent submissions one promise and UUIDv7', async () => {
  const reply = Promise.withResolvers<Response>();
  const transport = vi.fn<typeof globalThis.fetch>().mockReturnValue(reply.promise);
  const client = await fixture(transport);
  const permission = PERM.admin.signingKeys.rotate;
  const hasAuth = vi.fn<(code: string) => boolean>().mockReturnValue(false);
  const scope = effectScope();
  try {
    const mutation = scope.run(() => useMutation(rotate, { sdk: async () => client, permission, hasAuth }))!;
    expect(mutation.run(undefined)).toBeUndefined();
    expect(mutation.state.value).toBe('forbidden');
    expect(transport).not.toHaveBeenCalled();

    hasAuth.mockReturnValue(true);
    const first = mutation.run(undefined);
    expect(mutation.run(undefined)).toBe(first);
    reply.resolve(Response.json({ code: 0, data: { rotated: true } }));
    await expect(first).resolves.toEqual({ data: { rotated: true }, error: null });
    expect(transport).toHaveBeenCalledOnce();
    const sent = transport.mock.calls[0][1]!;
    const id = new Headers(sent.headers).get('X-Request-Id');
    expect(id).toMatch(/^[0-9a-f-]{14}7[0-9a-f-]{21}$/);
    expect(JSON.parse(String(sent.body)).request_id).toBe(id);
    expect(mutation.requestId.value).toBe(id);
    expect(mutation.state.value).toBe('success');
  } finally {
    scope.stop();
  }
});

it('polls for the exact second approval across pages every 15 seconds until execution', async () => {
  vi.useFakeTimers();
  const transport = vi.fn<typeof globalThis.fetch>().mockImplementation(async (input) => {
    const url = new URL(String(input));
    if (!url.pathname.endsWith('/approvals')) return Response.json({ code: 3902, details: { approval_id: 'apr_target' } }, { status: 202 });
    const page = Number(url.searchParams.get('page'));
    const items = page === 1 ? [{ approval_id: 'apr_other', state: 'executed' }] : [{
      approval_id: 'apr_target', state: transport.mock.calls.length === 3 ? 'approved' : 'executed'
    }];
    return Response.json({ code: 0, data: items, pagination: { page, page_size: 200, total_pages: 2 } });
  });
  const client = await fixture(transport);
  const scope = effectScope();
  try {
    const mutation = scope.run(() => useMutation(rotate, { sdk: async () => client, hasAuth: () => true }))!;
    const action = mutation.run(undefined);
    await expect(action).resolves.toEqual({ data: null, error: null, pendingApproval: { approval_id: 'apr_target' } });
    expect(mutation.state.value).toBe('awaiting_approval');
    await vi.advanceTimersByTimeAsync(14_999);
    expect(transport).toHaveBeenCalledTimes(1);
    await vi.advanceTimersByTimeAsync(1);
    expect(transport).toHaveBeenCalledTimes(3);
    expect(mutation.approval.value).toEqual({ approvalId: 'apr_target', state: 'approved' });
    expect(mutation.run(undefined)).toBe(action);
    await vi.advanceTimersByTimeAsync(15_000);
    expect(transport).toHaveBeenCalledTimes(5);
    expect(mutation.approval.value).toEqual({ approvalId: 'apr_target', state: 'executed' });
    expect(mutation.state.value).toBe('executed');
    expect(String(transport.mock.calls[1][0])).toContain('page_size=200');
    await vi.advanceTimersByTimeAsync(30_000);
    expect(transport).toHaveBeenCalledTimes(5);
  } finally {
    scope.stop();
  }
});

it('stops polling when the view is disposed while an approval request remains in flight', async () => {
  vi.useFakeTimers();
  const poll = Promise.withResolvers<AbortSignal>();
  const transport = vi.fn<typeof globalThis.fetch>()
    .mockResolvedValueOnce(Response.json({ code: 3902, details: { approval_id: 'apr_target' } }, { status: 202 }))
    .mockImplementation(async (_url, init) => {
      const signal = init!.signal!;
      poll.resolve(signal);
      return new Promise((_, reject) => signal.addEventListener('abort', () => reject(signal.reason), { once: true }));
    });
  const client = await fixture(transport);
  const scope = effectScope();
  const mutation = scope.run(() => useMutation(rotate, { sdk: async () => client, hasAuth: () => true }))!;
  await mutation.run(undefined);
  await vi.advanceTimersByTimeAsync(15_000);
  const signal = await poll.promise;
  scope.stop();
  expect(signal.aborted).toBe(true);
  await vi.advanceTimersByTimeAsync(30_000);
  expect(transport).toHaveBeenCalledTimes(2);
});

it('requires an explicit retry after a transport failure and surfaces a revision conflict', async () => {
  const transport = vi.fn<typeof globalThis.fetch>()
    .mockRejectedValueOnce(new TypeError('offline fixture'))
    .mockResolvedValueOnce(Response.json({ code: 3901, details: { current_revision: 3 } }, { status: 409 }));
  const client = await fixture(transport);
  const scope = effectScope();
  try {
    const mutation = scope.run(() => useMutation(rotate, { sdk: async () => client }))!;
    await mutation.run(undefined);
    expect(transport).toHaveBeenCalledOnce();
    expect(mutation.state.value).toBe('error');
    const requestId = mutation.requestId.value;

    await mutation.run(undefined, requestId);

    expect(transport).toHaveBeenCalledTimes(2);
    expect(new Headers(transport.mock.calls[1][1]?.headers).get('X-Request-Id')).toBe(requestId);
    expect(mutation.state.value).toBe('conflict');
    expect(mutation.error.value).toMatchObject({ code: 3901, details: { current_revision: 3 } });
  } finally {
    scope.stop();
  }
});
