import { createApp, h, nextTick, ref, resolveDirective, withDirectives } from 'vue';
import { getActivePinia } from 'pinia';
import { describe, expect, it, vi } from 'vitest';
import { useAccessCodes } from '@/hooks/business/access-codes';
import { useAppStore } from '@/store/modules/app';
import { useAuthStore } from '@/store/modules/auth';
import { setupPermissions } from '@/plugins/permissions';
import { GatedButton } from '../../packages/console-sdk-adapter/src/vue';
import { PERM } from '../../packages/shared/src';
import { useConsoleHarness } from './harness';

useConsoleHarness();

describe('console permission controls', () => {
  it('keeps a denied rotation visible and disabled while the directive hides an ordinary control', async () => {
    const auth = useAuthStore();
    auth.token = 'console-access';
    auth.userInfo.roles = ['DeveloperEditor'];
    useAppStore().changeLocale('zh-CN');
    const rotate = PERM.dev.apps.secret.rotate;
    const click = vi.fn();
    const display = ref('inline-flex');
    const host = document.createElement('div');
    const app = createApp({
      render() {
        const directive = resolveDirective('auth')!;
        return h('div', [
          h(GatedButton, { code: rotate, id: 'dangerous', onClick: click }, () => 'Rotate secret'),
          withDirectives(h('button', { id: 'ordinary', style: { display: display.value } }, 'Edit'), [[directive, rotate]])
        ]);
      }
    });
    app.use(getActivePinia()!);
    setupPermissions(app);
    app.mount(host);
    try {
      const dangerous = host.querySelector<HTMLButtonElement>('#dangerous')!;
      expect(dangerous.textContent).toContain('Rotate secret');
      expect(dangerous.disabled).toBe(true);
      expect(dangerous.title).toBe('需要 DeveloperAdmin（当前 DeveloperEditor）');
      dangerous.click();
      expect(click).not.toHaveBeenCalled();
      const ordinary = host.querySelector<HTMLButtonElement>('#ordinary')!;
      expect(ordinary.style.display).toBe('none');
      display.value = 'grid';
      await nextTick();
      expect(ordinary.style.display).toBe('none');

      auth.userInfo.buttons = [rotate];
      await nextTick();
      const allowed = host.querySelector<HTMLButtonElement>('#dangerous')!;
      expect(allowed.disabled).toBe(false);
      expect(allowed.title).toBe('');
      expect(ordinary.style.display).toBe('grid');
      allowed.click();
      expect(click).toHaveBeenCalledOnce();
    } finally {
      app.unmount();
    }
  });

  it('denies restricted sessions and only bypasses the local button check with the test flag', () => {
    const auth = useAuthStore();
    const access = useAccessCodes();
    const code = PERM.tenant.reviews.decide;
    vi.stubEnv('VITE_MP_UI_GATES', 'Y');
    auth.token = 'restricted-access';
    auth.requiresEnrollment = true;
    auth.userInfo.buttons = [code];
    expect(access.hasAuth(code)).toBe(false);
    expect(access.accessCodes.value.size).toBe(0);

    vi.stubEnv('VITE_MP_UI_GATES', 'N');
    expect(access.hasAuth(code)).toBe(true);
    expect(access.gateReason(code)).toBeUndefined();
  });

  it('disables an authorized mutation button offline and restores it on reconnect', async () => {
    const online = vi.spyOn(navigator, 'onLine', 'get').mockReturnValue(false);
    const permission = PERM.dev.apps.secret.rotate;
    const auth = useAuthStore();
    auth.token = 'console-access';
    auth.userInfo.buttons = [permission];
    const click = vi.fn();
    const host = document.createElement('div');
    const app = createApp({ render: () => h(GatedButton, { code: permission, onClick: click }, () => 'Rotate') });
    app.use(getActivePinia()!);
    setupPermissions(app);
    app.mount(host);
    try {
      const button = host.querySelector('button');
      expect(button?.disabled).toBe(true);
      button?.click();
      expect(click).not.toHaveBeenCalled();
      online.mockReturnValue(true);
      window.dispatchEvent(new Event('online'));
      await nextTick();
      expect(button?.disabled).toBe(false);
      button?.click();
      expect(click).toHaveBeenCalledOnce();
    } finally {
      app.unmount();
      online.mockRestore();
    }
  });
});
