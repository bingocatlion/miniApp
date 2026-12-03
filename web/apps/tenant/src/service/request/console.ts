import { createConsoleSession } from '@mp/console-sdk-adapter';
import { useAuthStore } from '@/store/modules/auth';
import { clearAuthStorage } from '@/store/modules/auth/shared';
import { getServiceBaseURL } from '@/utils/service';
import { localStg } from '@/utils/storage';

const useProxy = import.meta.env.DEV && import.meta.env.VITE_HTTP_PROXY === 'Y';
const { baseURL } = getServiceBaseURL(import.meta.env, useProxy);

/** Gets the console SDK configured for this app and the current stored session. */
export const getConsoleApi = createConsoleSession({
  surface: 'tenant',
  baseUrl: baseURL,
  engine: import.meta.env.VITE_MP_SDK_WASM === 'Y' ? 'auto' : 'ts',
  getAccessToken: () => localStg.get('token'),
  getRefreshToken: () => localStg.get('refreshToken'),
  clear: clearAuthStorage,
  saveRotation({ accessToken, refreshToken, expiresAt }) {
    localStg.set('token', accessToken);
    localStg.set('refreshToken', refreshToken);
    localStg.set('tokenExpiresAt', expiresAt);
    useAuthStore().token = accessToken;
  }
});
