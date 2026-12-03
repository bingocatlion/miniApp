import { request } from '../request';
import { getConsoleApi } from '../request/console';
import { getToken } from '@/store/modules/auth/shared';

/** Revokes the current console session using its generated surface method. */
export async function fetchLogout(expectedToken: string) {
  const { api, flat } = await getConsoleApi();
  if (getToken() === expectedToken) return flat(() => api.auth.logout({}));
}

/**
 * Login
 *
 * @param userName User name
 * @param password Password
 */
export function fetchLogin(userName: string, password: string) {
  return request<Api.Auth.LoginToken>({
    url: '/auth/login',
    method: 'post',
    data: {
      userName,
      password
    }
  });
}

/** Get user info */
export function fetchGetUserInfo() {
  return request<Api.Auth.UserInfo>({ url: '/auth/getUserInfo' });
}

/**
 * Refresh token
 *
 * @param refreshToken Refresh token
 */
export function fetchRefreshToken(refreshToken: string) {
  return request<Api.Auth.LoginToken>({
    url: '/auth/refreshToken',
    method: 'post',
    data: {
      refreshToken
    }
  });
}
