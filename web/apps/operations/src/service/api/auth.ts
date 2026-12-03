import type { ConsoleLoginInput } from '@mp/console-sdk-adapter';
import { getConsoleApi } from '../request';
import { getToken } from '@/store/modules/auth/shared';

/** Revokes the current console session using its generated surface method. */
export async function fetchLogout(expectedToken: string) {
  const { api, flat } = await getConsoleApi();
  if (getToken() === expectedToken) return flat(() => api.auth.logout({}));
}

/** Exchanges a password and optional factor proof for a console session. */
export async function fetchLogin(credentials: ConsoleLoginInput) {
  const { api, flat } = await getConsoleApi();
  return flat(() => api.auth.login(credentials));
}

/** Get user info */
export async function fetchGetUserInfo() {
  const { api, flat } = await getConsoleApi();
  return flat(() => api.auth.userInfo());
}
