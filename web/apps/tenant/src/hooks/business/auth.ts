import { useAuthStore } from '@/store/modules/auth';
import { useAccessCodes } from './access-codes';

/** Exposes the console session operations and current authorization grants. */
export function useAuth() {
  const authStore = useAuthStore();

  return {
    ...useAccessCodes(),
    login: authStore.login,
    verifyMfa: authStore.verifyMfa,
    logout: authStore.logout,
    refreshUser: authStore.refreshUser
  };
}
