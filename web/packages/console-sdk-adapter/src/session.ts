import type { Surface } from '@mp/console-sdk';
import { createMpApi, type CreateMpApiOptions, type MpApi } from './request';

export type ConsoleLoginInput = NonNullable<Parameters<MpApi<'dev'>['api']['auth']['login']>[0]>;
export type ConsoleProfile = Awaited<ReturnType<MpApi<'dev'>['api']['auth']['userInfo']>>;

interface ConsoleAccessToken {
  accessToken: string;
  expiresAt: number;
}

export interface ConsoleSessionTokens extends ConsoleAccessToken {
  refreshToken: string;
}

interface ConsoleSessionOptions<S extends Surface> extends Omit<CreateMpApiOptions<S>, 'refresh'> {
  getRefreshToken(): string | null;
  saveRotation(tokens: ConsoleSessionTokens): void;
}

/** Reads a signed access token and its absolute expiry, including a partial MFA grant. */
export function readConsoleAccessToken(value: unknown): ConsoleAccessToken | null {
  if (typeof value !== 'object' || value === null) return null;
  const { access_token, expires_in } = value as Record<string, unknown>;
  if (typeof access_token !== 'string' || !access_token) return null;
  if (typeof expires_in !== 'number' || !Number.isSafeInteger(expires_in) || expires_in <= 0) return null;
  const expiresAt = Date.now() + expires_in * 1000;
  return Number.isSafeInteger(expiresAt) ? { accessToken: access_token, expiresAt } : null;
}

/** Reads the token fields common to login and refresh responses. */
export function readConsoleTokens(value: unknown): ConsoleSessionTokens | null {
  const access = readConsoleAccessToken(value);
  const refresh = (value as { refresh_token?: unknown } | null)?.refresh_token;
  return access && typeof refresh === 'string' && refresh ? { ...access, refreshToken: refresh } : null;
}

/** Lazily opens a console surface and wires its SDK refresh gate to session storage. */
export function createConsoleSession<S extends Surface>(options: ConsoleSessionOptions<S>) {
  const { getRefreshToken, saveRotation, ...adapterOptions } = options;
  let client: Promise<MpApi<S>> | undefined;

  /** Uses the generated refresh method directly so the parent call handles refresh failure. */
  async function refresh(): Promise<string | null> {
    const refreshToken = getRefreshToken();
    if (!refreshToken) return null;
    const { api } = await getClient();
    const rotated = readConsoleTokens(await api.auth.refresh({ refresh_token: refreshToken }));
    if (!rotated || getRefreshToken() !== refreshToken) return null;
    saveRotation(rotated);
    return rotated.accessToken;
  }

  /** Shares an initialization promise and permits a later attempt if initialization failed. */
  function getClient(): Promise<MpApi<S>> {
    client ??= createMpApi({ ...adapterOptions, refresh }).catch(error => {
      client = undefined;
      throw error;
    });
    return client;
  }

  return getClient;
}
