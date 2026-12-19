import { createApp, type App } from 'vue';
import { disposePinia, type Pinia } from 'pinia';
import { afterEach, beforeEach, vi } from 'vitest';
import { router } from '@/router';
import { setupStore } from '@/store';

/** Installs the production store plugins against fresh browser storage and memory history. */
export function useConsoleHarness() {
  let app: App;
  let pinia: Pinia;
  const component = { render: () => null };

  beforeEach(async () => {
    vi.resetAllMocks();
    vi.stubEnv('VITE_ROUTE_HOME', 'home');
    vi.stubEnv('VITE_AUTH_ROUTE_MODE', 'static');
    vi.stubEnv('VITE_STATIC_SUPER_ROLE', 'R_SUPER');
    localStorage.clear();
    router.clearRoutes();
    router.addRoute({ path: '/', name: 'root', redirect: '/home' });
    router.addRoute({ path: '/home', name: 'home', component, meta: { title: 'Home' } });
    router.addRoute({ path: '/login/:module?', name: 'login', component, meta: { constant: true } });
    router.addRoute({
      path: '/reports/:id?',
      name: 'reports',
      component,
      meta: { title: 'Reports', query: [{ key: 'scope', value: 'mine' }], multiTab: true }
    });
    router.addRoute({ path: '/files', name: 'files', component, meta: { title: 'Files' } });
    router.addRoute({ path: '/settings', name: 'settings', component, meta: { title: 'Settings' } });
    await router.push('/home');

    app = createApp(component);
    setupStore(app);
    app.use(router);
    app.mount(document.createElement('div'));
    pinia = app.config.globalProperties.$pinia;
  });

  afterEach(() => {
    app.unmount();
    disposePinia(pinia);
    vi.useRealTimers();
    vi.unstubAllGlobals();
    vi.unstubAllEnvs();
  });
}
