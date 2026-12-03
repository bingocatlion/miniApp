import { useAuthStore } from '@/store/modules/auth';

/** Exposes the console session operations and current authorization grants. */
export function useAuth() {
  const authStore = useAuthStore();

  /** Checks whether the signed-in account has any of the requested grants. */
  function hasAuth(codes: string | string[]) {
    if (!authStore.isLogin) {
      return false;
    }

    if (typeof codes === 'string') {
      return authStore.userInfo.buttons.includes(codes);
    }

    return codes.some(code => authStore.userInfo.buttons.includes(code));
  }

  return {
    hasAuth,
    login: authStore.login,
    verifyMfa: authStore.verifyMfa,
    logout: authStore.logout,
    refreshUser: authStore.refreshUser
  };
}
