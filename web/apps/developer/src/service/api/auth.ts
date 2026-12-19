import type { ConsoleLoginInput, ConsoleMfaChallenge } from '@mp/console-sdk-adapter';
import { getConsoleApi } from '../request';
import { getToken } from '@/store/modules/auth/shared';

type RegisterRequest = NonNullable<Parameters<Awaited<ReturnType<typeof getConsoleApi>>['api']['auth']['register']>[0]>;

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

/** Starts developer registration and requests the verification link. */
export async function fetchRegister(body: RegisterRequest, signal: AbortSignal) {
  const { api, flat } = await getConsoleApi();
  return flat(() => api.auth.register(body, { signal }));
}

/** Redeems the email verification link for the developer audience. */
export async function fetchVerifyEmail(token: string, signal: AbortSignal) {
  const { api, flat } = await getConsoleApi();
  return flat(() => api.auth.verifyEmail({ token }, { signal }));
}

/** Get user info */
export async function fetchGetUserInfo() {
  const { api, flat } = await getConsoleApi();
  return flat(() => api.auth.userInfo());
}

/** Begins authenticator enrollment for the current restricted session. */
export async function fetchMfaEnrollment() {
  const { api, flat } = await getConsoleApi();
  return flat(() => api.auth.mfa.enroll({}));
}

/** Verifies login challenges or upgrades a restricted enrollment session. */
export async function fetchVerifyMfa(challenge: ConsoleMfaChallenge) {
  const { api, flat } = await getConsoleApi();
  return flat(() => api.auth.mfa.verify(challenge));
}
