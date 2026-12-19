import { defineComponent, h, resolveDirective, withDirectives } from 'vue';
import { PERM } from '@mp/console-sdk';
import { GatedButton } from '@mp/console-sdk-adapter/vue';
import { useRouter } from 'vue-router';
import { useAuthStore } from '/src/store/modules/auth/index.ts';

const controls = {
  dev: { ordinary: PERM.dev.apps.update, dangerous: PERM.dev.apps.secret.rotate },
  tenant: { ordinary: PERM.tenant.hostApps.update, dangerous: PERM.tenant.hostApps.suspend },
  admin: { ordinary: PERM.admin.apps.restore, dangerous: PERM.admin.apps.forceOffline }
};

/** Renders the installed app directive and the shared danger control with a real session. */
export default defineComponent({
  name: 'LivePermissionControls',
  setup() {
    const params = new URL(import.meta.url).searchParams;
    const surface = params.get('surface');
    const menu = params.get('menu');
    const { ordinary, dangerous } = controls[surface];
    const directive = resolveDirective('auth');
    const auth = useAuthStore();
    const router = useRouter();
    if (!directive) throw new Error('Console did not install v-auth');

    return () => {
      const orgRef = surface === 'dev' ? auth.userInfo.orgs[0]?.org_ref : undefined;
      return h('section', { 'data-testid': 'live-permission-controls', 'data-menu-installed': String(router.hasRoute(menu)) }, [
        withDirectives(h('button', { type: 'button', 'data-testid': 'ordinary' }, 'Ordinary action'),
          [[directive, ordinary, orgRef]]),
        h(GatedButton, { code: dangerous, orgRef, 'data-testid': 'dangerous' }, { default: () => 'Dangerous action' })
      ]);
    };
  }
});
