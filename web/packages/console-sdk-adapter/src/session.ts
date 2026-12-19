import { readConsoleTokens } from '@mp/console-sdk';
import type { ConsoleSessionTokens, Surface } from '@mp/console-sdk';
import { createMpApi, type CreateMpApiOptions, type MpApi } from './request';

export { readConsoleAccessToken, readConsoleTokens } from '@mp/console-sdk';
export type { ConsoleLoginInput, ConsoleProfile, ConsoleSessionTokens } from '@mp/console-sdk';

interface ConsoleSessionOptions<S extends Surface> extends Omit<CreateMpApiOptions<S>, 'refresh'> {
  getRefreshToken(): string | null;
  saveRotation(tokens: ConsoleSessionTokens): void;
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
