import { expect, it, vi } from 'vitest';
import { createMemoryHistory, createRouter } from 'vue-router';
import { setupConsoleLocaleGuard } from '../src/locale-router';

it('carries a selected language through navigation, preserves route data, and skips aborted changes', async () => {
  const component = { render: () => null };
  const router = createRouter({ history: createMemoryHistory(), routes: [
    { path: '/login', component }, { path: '/apps/:app', component }, { path: '/unavailable', component }
  ] });
  const apply = vi.fn();
  setupConsoleLocaleGuard(router, apply);
  router.beforeEach(to => to.path !== '/unavailable');

  await router.push('/login?lang=ja-JP');
  await router.push('/apps/app-1?tab=versions#files');
  expect(router.currentRoute.value.fullPath).toBe('/apps/app-1?tab=versions&lang=ja-JP#files');
  expect(apply).toHaveBeenLastCalledWith('ja-JP');
  await router.push('/unavailable?lang=en-US');
  expect(apply).toHaveBeenCalledTimes(2);
  await router.replace('/apps/app-1?lang=en-US');
  expect(apply).toHaveBeenLastCalledWith('en-US');
});
