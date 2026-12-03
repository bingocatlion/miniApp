import { nextTick } from 'vue';
import { describe, expect, it, vi } from 'vitest';
import { $t } from '@/locales';
import { useAuth } from '@/hooks/business/auth';
import { router } from '@/router';
import { fetchGetUserInfo, fetchGetUserRoutes, fetchIsRouteExist, fetchLogin, fetchLogout } from '@/service/api';
import { useAppStore } from '@/store/modules/app';
import { useAuthStore } from '@/store/modules/auth';
import { useRouteStore } from '@/store/modules/route';
import { useTabStore } from '@/store/modules/tab';
import { useThemeStore } from '@/store/modules/theme';
import { localStg } from '@/utils/storage';
import { useConsoleHarness } from './harness';

const account = { userId: 'u1', userName: 'Ada', roles: ['R_SUPER'], buttons: ['reports.read'] };

useConsoleHarness();

describe('authentication and routing', () => {
  it('revokes the server session once and clears local auth even if the request fails', async () => {
    const auth = useAuthStore();
    localStg.set('token', 'existing-access');
    localStg.set('refreshToken', 'existing-refresh');
    vi.mocked(fetchGetUserInfo).mockResolvedValue({ data: account, error: null });
    await auth.initUserInfo();
    vi.mocked(fetchLogout).mockImplementation(async () => {
      expect(localStg.get('token')).toBe('existing-access');
      expect(localStg.get('refreshToken')).toBe('existing-refresh');
      throw new Error('network unavailable');
    });

    await Promise.all([auth.logout(), auth.logout()]);

    expect(fetchLogout).toHaveBeenCalledTimes(1);
    expect(localStg.get('token')).toBeNull();
    expect(localStg.get('refreshToken')).toBeNull();
    expect(auth.isLogin).toBe(false);
  });

  it('restores an existing session, applies button grants and clears the session on logout', async () => {
    const auth = useAuthStore();
    const grants = useAuth();
    expect(grants.hasAuth('reports.read')).toBe(false);
    localStg.set('token', 'existing-access');
    localStg.set('refreshToken', 'existing-refresh');
    vi.mocked(fetchGetUserInfo).mockResolvedValue({ data: account, error: null });

    await auth.initUserInfo();

    expect(auth.token).toBe('existing-access');
    expect(auth.isStaticSuper).toBe(true);
    expect(grants.hasAuth('reports.read')).toBe(true);
    expect(grants.hasAuth(['reports.write', 'reports.read'])).toBe(true);
    expect(grants.hasAuth(['reports.write'])).toBe(false);

    await auth.resetStore();

    expect(auth.isLogin).toBe(false);
    expect(localStg.get('token')).toBeNull();
    expect(localStg.get('refreshToken')).toBeNull();
    expect(localStg.get('lastLoginUserId')).toBe('u1');
    expect(router.currentRoute.value.name).toBe('login');
  });

  it('redirects a returning account and replaces a previous account’s tab cache', async () => {
    const auth = useAuthStore();
    const tabs = useTabStore();
    tabs.initHomeTab();
    await router.push('/login/pwd-login?redirect=/files');
    localStg.set('lastLoginUserId', 'u1');
    vi.mocked(fetchLogin).mockResolvedValue({ data: { token: 'new-access', refreshToken: 'new-refresh' }, error: null });
    vi.mocked(fetchGetUserInfo).mockResolvedValue({ data: account, error: null });

    await auth.login('Ada', 'local-test-password');

    expect(fetchLogin).toHaveBeenCalledWith('Ada', 'local-test-password');
    expect(localStg.get('refreshToken')).toBe('new-refresh');
    expect(auth.isLogin).toBe(true);
    expect(auth.loginLoading).toBe(false);
    expect(router.currentRoute.value.path).toBe('/files');

    tabs.addTab(router.resolve('/settings'), false);
    tabs.cacheTabs();
    localStg.set('lastLoginUserId', 'another-account');
    await router.push('/login/pwd-login?redirect=/files');
    await auth.login('Ada', 'local-test-password');

    expect(tabs.tabs.map(tab => tab.id)).toEqual(['/home']);
    expect(localStg.get('globalTabs')).toBeNull();
    expect(router.currentRoute.value.name).toBe('home');
  });

  it('registers generated static routes and resets a cached route for one tick', async () => {
    const routes = useRouteStore();
    useAuthStore().userInfo.userId = 'static-test-user';
    await routes.initConstantRoute();
    await routes.initConstantRoute();
    await routes.initAuthRoute();

    expect(routes.isInitConstantRoute).toBe(true);
    expect(routes.isInitAuthRoute).toBe(true);
    expect(router.hasRoute('home')).toBe(true);
    expect(await routes.getIsAuthRouteExist('/home')).toBe(true);
    expect(await routes.getIsAuthRouteExist('/never-registered')).toBe(false);
    expect(routes.searchMenus).toEqual(expect.arrayContaining([expect.objectContaining({ key: 'home' })]));
    expect(routes.getSelectedMenuKeyPath('home')).toEqual(['home']);
    const reset = routes.resetRouteCache('home');
    expect(routes.excludeCacheRoutes).toEqual(['home']);
    await reset;
    expect(routes.excludeCacheRoutes).toEqual([]);
  });

  it('updates the dynamic home and checks route existence through the API boundary', async () => {
    vi.stubEnv('VITE_AUTH_ROUTE_MODE', 'dynamic');
    vi.mocked(fetchGetUserRoutes).mockResolvedValue({
      data: {
        home: 'home',
        routes: [{
          name: 'home',
          path: '/home',
          component: 'layout.base$view.home',
          meta: { title: 'Home', keepAlive: true }
        }]
      },
      error: null
    });
    vi.mocked(fetchIsRouteExist).mockResolvedValue({ data: true, error: null });
    useAuthStore().userInfo.userId = 'dynamic-test-user';
    const routes = useRouteStore();
    await routes.initConstantRoute();
    await routes.initAuthRoute();

    expect(routes.isInitAuthRoute).toBe(true);
    expect(routes.routeHome).toBe('home');
    expect(routes.cacheRoutes).toContain('home');
    expect(router.getRoutes().find(route => route.name === 'root')?.redirect).toBe('/home');
    expect(await routes.getIsAuthRouteExist('/home')).toBe(true);
    expect(fetchIsRouteExist).toHaveBeenCalledWith('home');
  });
});

describe('shell preferences and tabs', () => {
  it('applies theme colours, accessibility modes, layout and watermark settings', async () => {
    vi.stubEnv('PROD', true);
    const theme = useThemeStore();
    theme.setThemeScheme('light');
    theme.toggleThemeScheme();
    theme.setGrayscale(true);
    theme.setColourWeakness(true);
    theme.recommendColor = false;
    theme.updateThemeColors('primary', '#112244');
    theme.updateThemeColors('success', '#227744');
    theme.setThemeLayout('horizontal');
    theme.setNaiveThemeOverrides({ common: { primaryColor: '#332255' } });
    useAuthStore().userInfo.userName = 'Ada';
    theme.setWatermarkEnableUserName(true);
    await nextTick();

    expect(theme.darkMode).toBe(true);
    expect(document.documentElement.classList.contains('dark')).toBe(true);
    expect(document.documentElement.style.filter).toBe('grayscale(100%) invert(80%)');
    expect(theme.themeColors).toMatchObject({ primary: '#112244', success: '#227744' });
    expect(theme.naiveTheme.common?.primaryColor).toBe('#332255');
    expect(localStg.get('themeColor')).toBe('#112244');
    expect(theme.watermarkContent).toBe('Ada');
    theme.setWatermarkEnableTime(true);
    expect(theme.watermark.enableUserName).toBe(false);
    expect(theme.watermarkContent).toMatch(/\d/);
    window.dispatchEvent(new Event('beforeunload'));
    expect(localStg.get('themeSettings')?.layout.mode).toBe('horizontal');
    expect(JSON.parse(theme.settingsJson).layout.mode).toBe('horizontal');
    theme.resetStore();
    expect(theme.themeColor).not.toBe('#112244');
  });

  it('preserves fixed tabs, changes their labels and opens a neighboring route when closing the active tab', async () => {
    const tabs = useTabStore();
    tabs.initHomeTab();
    tabs.addTab(router.resolve('/files'));
    tabs.addTab(router.resolve('/settings'));
    tabs.addTab(router.resolve('/settings'));
    tabs.fixTab('/settings');
    expect(tabs.tabs.map(tab => tab.id)).toEqual(['/home', '/settings', '/files']);
    tabs.setTabLabel('Workspace settings');
    expect(tabs.tabs[1].label).toBe('Workspace settings');
    tabs.resetTabLabel('/settings');
    expect(tabs.tabs[1].label).toBe('Settings');
    await tabs.clearTabs();
    expect(tabs.tabs.map(tab => tab.id)).toEqual(['/home', '/settings']);

    tabs.unfixTab('/settings');
    tabs.addTab(router.resolve('/files'));
    tabs.cacheTabs();
    expect(localStg.get('globalTabs')?.map(tab => tab.id)).toEqual(['/settings', '/files']);
    tabs.initTabStore(router.resolve('/settings'));
    await tabs.removeActiveTab();
    expect(tabs.activeTabId).toBe('/files');
    expect(router.currentRoute.value.name).toBe('files');
    await tabs.removeTab('/files');
    expect(tabs.activeTabId).toBe('/home');
  });

  it('changes locale, persists sidebar preferences and reloads the current view', async () => {
    const app = useAppStore();
    const theme = useThemeStore();
    const routes = useRouteStore();
    theme.page.animate = true;
    app.openThemeDrawer();
    expect(app.themeDrawerVisible).toBe(true);
    app.closeThemeDrawer();
    app.toggleFullContent();
    app.setContentXScrollable(true);
    app.toggleMixSiderFixed();
    window.dispatchEvent(new Event('beforeunload'));
    expect(localStg.get('mixSiderFixed')).toBe('Y');
    expect(app.fullContent).toBe(true);
    expect(app.contentXScrollable).toBe(true);

    app.changeLocale('en-US');
    await nextTick();
    expect(localStg.get('lang')).toBe('en-US');
    expect($t('common.check')).toBe('Check');

    vi.useFakeTimers();
    const reload = app.reloadPage(15);
    expect(app.reloadFlag).toBe(false);
    await vi.advanceTimersByTimeAsync(15);
    await reload;
    expect(app.reloadFlag).toBe(true);
    expect(routes.excludeCacheRoutes).toEqual([]);
  });
});
