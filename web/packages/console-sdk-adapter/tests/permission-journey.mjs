import { defineComponent, h, inject, onMounted, ref, resolveDirective, withDirectives } from 'vue';
import { PERM } from '@mp/console-sdk';
import { consoleAccessKey, GatedButton, useList, useMutation, useSdk } from '@mp/console-sdk-adapter/vue';

const item = 'fixture-item';
const revision = { expected_revision: 1 };
const controls = {
  dev: {
    read: (api, opts) => api.apps.list(undefined, opts),
    extra: { code: PERM.dev.apps.hostBindings.list, run: (api, opts) => api.apps.hostBindings.list(item, undefined, opts) },
    ordinary: { code: PERM.dev.apps.update, run: (api, _, opts) => api.apps.update(item, revision, opts) },
    dangerous: { code: PERM.dev.apps.secret.rotate, run: (api, _, opts) => api.apps.secret.rotate(item, undefined, opts) }
  },
  tenant: {
    read: (api, opts) => api.hostApps.list(undefined, opts),
    extra: { code: PERM.tenant.settings.get, run: (api, opts) => api.settings.get(undefined, opts) },
    ordinary: { code: PERM.tenant.hostApps.update, run: (api, _, opts) => api.hostApps.update(item, revision, opts) },
    dangerous: { code: PERM.tenant.hostApps.suspend, run: (api, _, opts) => api.hostApps.suspend(item, revision, opts) }
  },
  ops: {
    read: (api, opts) => api.apps.list(undefined, opts),
    extra: { code: PERM.admin.tenants.get, run: (api, opts) => api.tenants.get(item, undefined, opts) },
    ordinary: { code: PERM.admin.apps.restore, run: (api, _, opts) => api.apps.restore(item, revision, opts) },
    dangerous: { code: PERM.admin.apps.forceOffline, run: (api, _, opts) => api.apps.forceOffline(item, revision, opts) }
  }
};

/** Renders the real console controls in the router's application scope during the browser test. */
export default defineComponent({
  name: 'ConsolePermissionJourney',
  setup() {
    const surface = new URL(import.meta.url).searchParams.get('surface');
    const config = controls[surface];
    if (!config) throw new Error('Unknown permission fixture surface: ' + surface);
    const sdk = useSdk(surface);
    const access = inject(consoleAccessKey);
    const directive = resolveDirective('auth');
    if (!access || !directive) throw new Error('The console did not provide its access codes and auth directive');

    const engine = ref('loading');
    const read = useList(config.read, { sdk, immediate: false });
    const extra = useList(config.extra.run, { sdk, immediate: false });
    const ordinary = useMutation(config.ordinary.run, { sdk, permission: config.ordinary.code });
    const dangerous = useMutation(config.dangerous.run, { sdk, permission: config.dangerous.code });

    onMounted(async () => {
      const checks = [read.refresh()];
      if (access.hasAuth(config.extra.code)) checks.push(extra.refresh());
      await Promise.all(checks);
      engine.value = (await sdk()).sdk.readiness().engine;
    });

    return () => h('section', { 'data-testid': 'console-permission-journey' }, [
      h('output', { 'data-testid': 'console-engine' }, engine.value),
      h('output', { 'data-testid': 'console-list' }, read.data.value?.operation ?? ''),
      access.hasAuth(config.extra.code) ? h('output', { 'data-testid': 'privileged-read' }, extra.data.value?.operation ?? '') : null,
      withDirectives(h('button', {
        type: 'button',
        onClick: () => ordinary.run(undefined)
      }, 'Ordinary action'), [[directive, config.ordinary.code]]),
      h(GatedButton, {
        code: config.dangerous.code,
        onClick: () => dangerous.run(undefined)
      }, { default: () => 'Dangerous action' }),
      h('output', { 'data-testid': 'ordinary-state' }, ordinary.state.value),
      h('output', { 'data-testid': 'dangerous-state' }, dangerous.state.value)
    ]);
  }
});
