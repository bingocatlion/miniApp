import { localStg } from '@/utils/storage';
import type { ConsoleSessionTokens } from '@mp/console-sdk-adapter';

/** Get token */
export function getToken() {
  return localStg.get('token') || '';
}

/** Saves a newly issued or rotated console session. */
export function saveConsoleTokens({ accessToken, refreshToken, expiresAt }: ConsoleSessionTokens) {
  localStg.set('token', accessToken);
  localStg.set('refreshToken', refreshToken);
  localStg.set('tokenExpiresAt', expiresAt);
}

/** Clear auth storage */
export function clearAuthStorage() {
  localStg.remove('token');
  localStg.remove('refreshToken');
  localStg.remove('tokenExpiresAt');
}
