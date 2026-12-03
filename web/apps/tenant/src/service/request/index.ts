import { createConsoleSession } from '@mp/console-sdk-adapter';
import { useAuthStore } from '@/store/modules/auth';
import { useRouteStore } from '@/store/modules/route';
import { $t, translateError } from '@/locales';
import { clearAuthStorage, saveConsoleTokens } from '@/store/modules/auth/shared';
import { getServiceBaseURL } from '@/utils/service';
import { localStg } from '@/utils/storage';

const useProxy = import.meta.env.DEV && import.meta.env.VITE_HTTP_PROXY === 'Y';
const { baseURL } = getServiceBaseURL(import.meta.env, useProxy);

/** Reads the workspace's configured session error codes. */
function codes(value: string) {
  return value.split(',').map(Number).filter(code => Number.isInteger(code) && code > 0);
}

/** Gets the console SDK configured for this app and the current stored session. */
export const getConsoleApi = createConsoleSession({
  surface: 'tenant',
  baseUrl: baseURL,
  engine: import.meta.env.VITE_MP_SDK_WASM === 'Y' ? 'auto' : 'ts',
  wasmAssetBase: `${import.meta.env.BASE_URL}console-wasm/`,
  canLoadWasm: () => useRouteStore().isInitAuthRoute && !useAuthStore().requiresEnrollment,
  getAccessToken: () => localStg.get('token'),
  getRefreshToken: () => localStg.get('refreshToken'),
  clear: clearAuthStorage,
  logoutCodes: codes(import.meta.env.VITE_SERVICE_LOGOUT_CODES),
  modalLogoutCodes: codes(import.meta.env.VITE_SERVICE_MODAL_LOGOUT_CODES),
  onLogout: () => { void useAuthStore().resetStore(); },
  onModalLogout(error) {
    return new Promise<void>(resolve => {
      if (!window.$dialog) {
        resolve();
        return;
      }
      window.$dialog.error({
        title: $t('common.error'),
        content: translateError(error.errorKey),
        positiveText: $t('common.confirm'),
        maskClosable: false,
        closeOnEsc: false,
        onPositiveClick: () => resolve(),
        onClose: () => resolve()
      });
    });
  },
  saveRotation(tokens) {
    saveConsoleTokens(tokens);
    useAuthStore().token = tokens.accessToken;
  }
});
