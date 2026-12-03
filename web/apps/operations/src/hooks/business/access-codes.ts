import { useAccessCodes as useConsoleAccessCodes } from '@mp/console-sdk-adapter/vue';
import { $t } from '@/locales';
import { useAuthStore } from '@/store/modules/auth';

/** Adapts the current console's session and translated permission hints. */
export function useAccessCodes() {
  const auth = useAuthStore();
  return useConsoleAccessCodes({
    profile: () => ({
      active: auth.isLogin && !auth.requiresEnrollment,
      buttons: auth.userInfo.buttons,
      roles: auth.userInfo.roles
    }),
    bypass: () => import.meta.env.VITE_MP_UI_GATES === 'N',
    explain(required, current) {
      if (!required.length) return $t('common.permissionRequired');
      return $t('common.permissionRequiredRole', {
        required: required.join(' / '),
        current: current.length ? current.join(' / ') : $t('common.noPermissionRole')
      });
    }
  });
}
