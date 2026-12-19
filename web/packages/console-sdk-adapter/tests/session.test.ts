import { disposeAllConsoleSdks } from '@mp/console-sdk';
import { afterEach, expect, it, vi } from 'vitest';
import { createConsoleSession, type ConsoleSessionTokens } from '../src';

afterEach(disposeAllConsoleSdks);

it.each([['dev', 'dev'], ['tenant', 'tenant'], ['ops', 'admin']] as const)(
  'refreshes the expired %s session and revokes it using the rotated access token',
  async (surface, prefix) => {
    let stored: ConsoleSessionTokens = { accessToken: 'old-access', refreshToken: 'old-refresh', expiresAt: 0 };
    const fetch = vi.fn<typeof globalThis.fetch>()
      .mockResolvedValueOnce(Response.json({ code: 1101 }, { status: 401 }))
      .mockResolvedValueOnce(Response.json({
        code: 0,
        data: { access_token: 'rotated-access', refresh_token: 'rotated-refresh', expires_in: 900 }
      }))
      .mockResolvedValueOnce(Response.json({ code: 0, data: {} }));
    const saveRotation = vi.fn((value: ConsoleSessionTokens) => { stored = value; });
    const getClient = createConsoleSession({
      surface, baseUrl: `https://example.test/api/v1/${prefix}`, engine: 'ts', fetch,
      getAccessToken: () => stored.accessToken,
      getRefreshToken: () => stored.refreshToken,
      saveRotation,
      clear: vi.fn()
    });

    const mp = await getClient();
    await expect(mp.flat(() => mp.api.auth.logout({}))).resolves.toEqual({ data: {}, error: null });
    const calls = fetch.mock.calls;
    expect(calls.map(([url]) => new URL(String(url)).pathname)).toEqual([
      `/api/v1/${prefix}/auth/logout`, `/api/v1/${prefix}/auth/refresh`, `/api/v1/${prefix}/auth/logout`
    ]);
    expect(JSON.parse(String(calls[1][1]?.body)).refresh_token).toBe('old-refresh');
    expect(new Headers(calls[2][1]?.headers).get('authorization')).toBe('Bearer rotated-access');
    expect(saveRotation).toHaveBeenCalledOnce();
    expect(stored.refreshToken).toBe('rotated-refresh');
    expect(stored.expiresAt).toBeGreaterThan(Date.now());
  }
);

it('does not refresh or revoke a replacement session when an old logout returns 1101 late', async () => {
  const { promise: expired, resolve: finishLogout } = Promise.withResolvers<Response>();
  let stored: ConsoleSessionTokens = { accessToken: 'old-access', refreshToken: 'old-refresh', expiresAt: 0 };
  const fetch = vi.fn<typeof globalThis.fetch>()
    .mockImplementationOnce(() => expired)
    .mockResolvedValue(Response.json({ code: 0, data: {} }));
  const saveRotation = vi.fn();
  const getClient = createConsoleSession({
    surface: 'dev', baseUrl: 'https://example.test', engine: 'ts', fetch,
    getAccessToken: () => stored.accessToken,
    getRefreshToken: () => stored.refreshToken,
    saveRotation,
    clear: vi.fn()
  });

  const mp = await getClient();
  const logout = mp.flat(() => mp.api.auth.logout({}));
  expect(fetch).toHaveBeenCalledOnce();
  stored = { accessToken: 'new-access', refreshToken: 'new-refresh', expiresAt: 1000 };
  finishLogout(Response.json({ code: 1101 }, { status: 401 }));
  await expect(logout).resolves.toMatchObject({ error: { code: 1102 } });

  expect(fetch).toHaveBeenCalledOnce();
  expect(saveRotation).not.toHaveBeenCalled();
});
