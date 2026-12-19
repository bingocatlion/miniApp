import { allowsPermissionRole, useAccessCodes as useConsoleAccessCodes } from '@mp/console-sdk-adapter/vue';
import { $t } from '@/locales';
import { useAuthStore } from '@/store/modules/auth';

const catalogRoles = new Map([
  ['owner', 'DeveloperOwner'], ['admin', 'DeveloperAdmin'], ['editor', 'DeveloperEditor'], ['viewer', 'DeveloperViewer']
]);

/** Adapts the current console's session and translated permission hints. */
export function useAccessCodes() {
  const auth = useAuthStore();
  return useConsoleAccessCodes({
    profile(orgRef) {
      const active = auth.isLogin && !auth.requiresEnrollment;
      const { buttons, roles, orgs } = auth.userInfo;
      if (orgRef === undefined) return { active, buttons, roles };
      const membership = catalogRoles.get(orgs.find(org => org.org_ref === orgRef)?.my_role ?? '');
      const grantedRoles = membership ? ['DeveloperAccount', membership] : ['DeveloperAccount'];
      return {
        active,
        buttons: buttons.filter(code => allowsPermissionRole(code, grantedRoles)),
        roles: membership ? [membership] : []
      };
    },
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
