import { ConsoleSdkError, disposeAllConsoleSdks, ERROR_CODES } from '@mp/console-sdk';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { createMpApi, mapSdkError, type MpErrorState } from '../src';

const environment = 'https://example.test/gateway';

/** Supplies replaceable credentials and a response helper for the actual SDK transport. */
function fixture(initial = 'old-access') {
  let token: string | null = initial;
  const refresh = vi.fn<() => Promise<string | null>>().mockResolvedValue(null);
  const clear = vi.fn(() => { token = null; });
  const onLogout = vi.fn(clear);

  return {
    getAccessToken: () => token,
    setAccessToken: (newToken: string) => { token = newToken; },
    refresh,
    clear,
    onLogout
  };
}

/** Models the gateway envelope and headers without mocking the SDK or adapter. */
function envelope(code: number, body: Record<string, unknown> = {}, headers?: HeadersInit) {
  return Response.json({ code, ...body }, { status: ERROR_CODES[code]?.http ?? 500, headers });
}

afterEach(disposeAllConsoleSdks);

describe('the console request adapter', () => {
  it.each([
    ['dev', 'dev'], ['tenant', 'tenant'], ['ops', 'admin']
  ] as const)('calls the generated %s endpoint with exactly one surface prefix', async (surface, prefix) => {
    const credentials = fixture();
    const fetch = vi.fn<typeof globalThis.fetch>().mockImplementation(async () => envelope(0, { data: [{ name: 'home' }] }));
    const mp = await createMpApi({
      surface, baseUrl: `${environment}/api/v1/${prefix}/`, engine: 'ts', ...credentials, fetch
    });

    expect(mp.api).toBe(mp.sdk.management);
    await expect(mp.flat(() => mp.api.auth.menu())).resolves.toEqual({ data: [{ name: 'home' }], error: null });
    expect(String(fetch.mock.calls[0][0])).toBe(`${environment}/api/v1/${prefix}/menu/user`);
    expect(new Headers(fetch.mock.calls[0][1]?.headers).get('authorization')).toBe('Bearer old-access');
    expect(credentials.onLogout).not.toHaveBeenCalled();
  });

  it('returns pending approval separately from data and errors for an ops mutation', async () => {
    const fetch = vi.fn<typeof globalThis.fetch>().mockResolvedValue(envelope(3902, { details: { approval_id: 'approval-1' } }));
    const mp = await createMpApi({ surface: 'ops', baseUrl: environment, ...fixture(), fetch });

    await expect(mp.flat(() => mp.api.signingKeys.rotate(undefined))).resolves.toEqual({
      data: null, error: null, pendingApproval: { approval_id: 'approval-1' }
    });
    expect(fetch).toHaveBeenCalledTimes(1);
  });

  it('maps terminal rate limits and never displays foreign diagnostic text', async () => {
    const fetch = vi.fn<typeof globalThis.fetch>().mockResolvedValue(envelope(1005, {
      request_id: 'trace-123', message: 'internal-only diagnostic', details: { bucket: 'read' }
    }, { 'Retry-After': '120' }));
    const mp = await createMpApi({ surface: 'tenant', baseUrl: environment, ...fixture(), fetch });

    await expect(mp.flat(() => mp.api.auth.menu())).resolves.toEqual({ data: null, error: {
      code: 1005, errorKey: 'error.rate_limited', state: 'rate-limited', requestId: 'trace-123',
      httpStatus: 429, retryAfterMs: 120000, details: { bucket: 'read' }
    } });
    expect(fetch).toHaveBeenCalledTimes(1);
  });

  it('normalizes failed single-flight refresh to 1102 and requests only one logout', async () => {
    const credentials = fixture();
    let finishRefresh!: (token: string | null) => void;
    credentials.refresh.mockImplementation(() => new Promise(resolve => { finishRefresh = resolve; }));
    const fetch = vi.fn<typeof globalThis.fetch>().mockImplementation(async () => envelope(1101));
    const mp = await createMpApi({ surface: 'dev', baseUrl: environment, ...credentials, fetch });
    const calls = Array.from({ length: 12 }, () => mp.flat(() => mp.api.auth.menu()));
    await vi.waitFor(() => expect(fetch).toHaveBeenCalledTimes(12));
    await vi.waitFor(() => expect(credentials.refresh).toHaveBeenCalledOnce());

    finishRefresh(null);

    for (const result of await Promise.all(calls)) {
      expect(result.error).toMatchObject({ code: 1102, errorKey: 'error.auth.token_invalid' });
    }
    expect(credentials.refresh).toHaveBeenCalledOnce();
    expect(credentials.onLogout).toHaveBeenCalledOnce();
  });

  it('does not repeat logout when a wrapped refresh already handled token invalidation', async () => {
    const credentials = fixture();
    const fetch = vi.fn<typeof globalThis.fetch>().mockImplementation(async input => {
      return envelope(String(input).endsWith('/auth/refresh') ? 1102 : 1101);
    });
    const mp = await createMpApi({ surface: 'tenant', baseUrl: environment, ...credentials, fetch });
    credentials.refresh.mockImplementation(async () => {
      await mp.flat(() => mp.api.auth.refresh({ refresh_token: 'fixture-refresh' }));
      return null;
    });

    await expect(mp.flat(() => mp.api.auth.menu())).resolves.toMatchObject({ error: { code: 1102 } });
    expect(fetch).toHaveBeenCalledTimes(2);
    expect(credentials.onLogout).toHaveBeenCalledOnce();
  });

  it('shows one dialog per active error and skips logout for wrong credentials', async () => {
    const credentials = fixture();
    let dismiss!: () => void;
    const onModalLogout = vi.fn(() => new Promise<void>(resolve => { dismiss = resolve; }));
    const fetch = vi.fn<typeof globalThis.fetch>().mockImplementation(async () => envelope(1301));
    const mp = await createMpApi({ surface: 'ops', baseUrl: environment, ...credentials, onModalLogout, fetch });

    const blocked = () => mp.flat(() => mp.api.auth.menu());
    await Promise.all([blocked(), blocked()]);
    await blocked();
    expect(onModalLogout).toHaveBeenCalledOnce();
    expect(onModalLogout).toHaveBeenCalledWith(expect.objectContaining({ code: 1301 }));
    expect(credentials.onLogout).not.toHaveBeenCalled();
    dismiss();
    await vi.waitFor(() => expect(credentials.onLogout).toHaveBeenCalledOnce());

    credentials.setAccessToken('another-session');
    await blocked();
    expect(onModalLogout).toHaveBeenCalledTimes(2);
    credentials.setAccessToken('new-session-before-dialog-close');
    dismiss();

    fetch.mockResolvedValue(envelope(1100));
    await expect(blocked()).resolves.toMatchObject({ error: { code: 1100 } });
    expect(credentials.onLogout).toHaveBeenCalledOnce();
    expect(credentials.getAccessToken()).toBe('new-session-before-dialog-close');
    expect(onModalLogout).toHaveBeenCalledTimes(2);
  });

  it('does not sign out a new session when an old request finishes', async () => {
    const credentials = fixture();
    let respond!: (response: Response) => void;
    const fetch = vi.fn<typeof globalThis.fetch>().mockImplementation(() => new Promise(resolve => { respond = resolve; }));
    const mp = await createMpApi({ surface: 'tenant', baseUrl: environment, ...credentials, fetch });
    const old = mp.flat(() => mp.api.auth.menu());
    credentials.setAccessToken('new-access');
    respond(envelope(1102));

    await expect(old).resolves.toMatchObject({ error: { code: 1102 } });
    expect(credentials.onLogout).not.toHaveBeenCalled();
    expect(credentials.getAccessToken()).toBe('new-access');
  });

  it('deduplicates silent logout on concurrent 1102 and preserves the flat result if the UI hook fails', async () => {
    const credentials = fixture();
    const fetch = vi.fn<typeof globalThis.fetch>().mockImplementation(async () => envelope(1102));
    const mp = await createMpApi({ surface: 'tenant', baseUrl: environment, ...credentials, fetch });
    const run = () => mp.flat(() => mp.api.auth.menu());

    await expect(Promise.all([run(), run()])).resolves.toEqual([
      expect.objectContaining({ error: expect.objectContaining({ code: 1102 }) }),
      expect.objectContaining({ error: expect.objectContaining({ code: 1102 }) })
    ]);
    expect(credentials.onLogout).toHaveBeenCalledOnce();

    credentials.setAccessToken('next-session');
    credentials.onLogout.mockImplementationOnce(() => { throw new Error('UI callback failed'); });
    await expect(run()).resolves.toMatchObject({ error: { code: 1102 } });
    await expect(run()).resolves.toMatchObject({ error: { code: 1102 } });
    expect(credentials.getAccessToken()).toBeNull();
  });

  it('reuses the adapter for one SDK key and rejects a differently scoped gateway URL', async () => {
    const first = await createMpApi({ surface: 'tenant', baseUrl: `${environment}/api/v1/tenant`, ...fixture() });
    const reused = await createMpApi({ surface: 'tenant', baseUrl: environment, ...fixture() });
    expect(reused).toBe(first);
    await expect(createMpApi({ surface: 'dev', baseUrl: `${environment}/api/v1/tenant`, ...fixture() }))
      .rejects.toMatchObject({ code: 1001, details: { reason: 'console_api_surface_mismatch' } });
  });
});

describe('console error mapping', () => {
  const specific: Partial<Record<number, MpErrorState>> = {
    1002: 'not-found', 1005: 'rate-limited', 1103: 'forbidden', 1304: 'quota', 3000: 'not-found',
    3104: 'not-found', 3700: 'quota', 3701: 'quota', 3901: 'conflict', 3902: 'pending-approval'
  };

  it('maps every active catalog error to its key and console state', () => {
    for (const [key, info] of Object.entries(ERROR_CODES)) {
      const code = Number(key);
      if (code === 0) continue;
      expect(mapSdkError(new ConsoleSdkError({ code }))).toMatchObject({
        code, errorKey: info.i18nKey ?? 'error.general', state: specific[code] ?? (info.retryable ? 'retryable' : 'error')
      });
    }
  });

  it('keeps a transport error distinct from offline state and normalizes unexpected exceptions', () => {
    const error = new ConsoleSdkError({ code: 9001 });
    expect(mapSdkError(error).state).toBe('retryable');
    expect(mapSdkError(error, false).state).toBe('offline');
    expect(mapSdkError(new Error('internal-only failure'))).toEqual({
      code: 1000, errorKey: 'error.general', state: 'error'
    });
  });
});
