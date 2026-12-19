import { nextTick } from 'vue';
import { describe, expect, it, vi } from 'vitest';
import { $t } from '@/locales';
import { useAuth } from '@/hooks/business/auth';
import { router } from '@/router';
import { fetchGetUserInfo, fetchGetUserRoutes, fetchLogin, fetchLogout, fetchMfaEnrollment, fetchVerifyMfa } from '@/service/api';
import { useAppStore } from '@/store/modules/app';
import { useAuthStore } from '@/store/modules/auth';
import { useRouteStore } from '@/store/modules/route';
import { useTabStore } from '@/store/modules/tab';
import { useThemeStore } from '@/store/modules/theme';
import { localStg } from '@/utils/storage';
import { PERM } from '../../packages/shared/src';
import { useConsoleHarness } from './harness';

const account = {
  user_ref: 'u1', username: 'Ada', roles: ['R_SUPER'], buttons: [PERM.auth.userInfo], home_path: '/home', locale: 'zh-CN', orgs: []
};

useConsoleHarness();

describe('authentication and routing', () => {
  it('explains a denied dangerous operation using its catalog role and the current role', () => {
    useAppStore().changeLocale('zh-CN');
    const store = useAuthStore();
    store.token = 'existing-access';
    store.userInfo.roles = ['DeveloperEditor'];
    const auth = useAuth();
    const rotate = PERM.dev.apps.secret.rotate;

    expect(auth.hasAuth(rotate)).toBe(false);
    expect(auth.gateReason(rotate)).toBe('需要 DeveloperAdmin（当前 DeveloperEditor）');
    store.userInfo.buttons = [rotate];
    expect(auth.hasAuth(rotate)).toBe(true);
    expect(auth.gateReason(rotate)).toBeUndefined();
  });

  it('refreshes the signed-in profile through useAuth and applies the updated grants and language', async () => {
    const store = useAuthStore();
    const auth = useAuth();
    localStg.set('token', 'existing-access');
    localStg.set('refreshToken', 'existing-refresh');
    vi.mocked(fetchGetUserInfo).mockResolvedValueOnce({ data: account, error: null }).mockResolvedValueOnce({
      data: { ...account, username: 'Updated Ada', roles: [], buttons: [PERM.auth.password.change], locale: 'en-US' }, error: null
    });
    await store.initUserInfo();
    expect(auth.hasAuth(PERM.auth.userInfo)).toBe(true);

    await expect(auth.refreshUser()).resolves.toBe(true);

    expect(store.userInfo.userName).toBe('Updated Ada');
    expect(auth.hasAuth(PERM.auth.userInfo)).toBe(false);
    expect(auth.hasAuth(PERM.auth.password.change)).toBe(true);
    expect(useAppStore().locale).toBe('en-US');
    expect(localStg.get('refreshToken')).toBe('existing-refresh');
  });

  it('keeps the URL language ahead of the signed-in profile and relocalizes the loaded menus', async () => {
    await router.push('/home?lang=ja-JP');
    const auth = useAuthStore();
    const routeStore = useRouteStore();
    const menuUpdate = vi.spyOn(routeStore, 'updateGlobalMenusByLocale');
    localStg.set('token', 'existing-access');
    vi.mocked(fetchGetUserInfo).mockResolvedValue({ data: { ...account, locale: 'en-US' }, error: null });
    try {
      await auth.initUserInfo();
      await nextTick();
      expect(auth.userInfo.locale).toBe('en-US');
      expect(useAppStore().locale).toBe('ja-JP');
      expect(document.documentElement.lang).toBe('ja-JP');
      expect(menuUpdate).toHaveBeenCalledOnce();
    } finally {
      menuUpdate.mockRestore();
    }
  });

  it('shares concurrent profile refreshes and discards their result when signing out', async () => {
    const store = useAuthStore();
    const auth = useAuth();
    localStg.set('token', 'existing-access');
    vi.mocked(fetchGetUserInfo).mockResolvedValueOnce({ data: account, error: null });
    await store.initUserInfo();
    const reply = Promise.withResolvers<Awaited<ReturnType<typeof fetchGetUserInfo>>>();
    vi.mocked(fetchGetUserInfo).mockReturnValueOnce(reply.promise);

    const refresh = [auth.refreshUser(), auth.refreshUser()];
    expect(fetchGetUserInfo).toHaveBeenCalledTimes(2);
    await store.resetStore();
    reply.resolve({ data: { ...account, username: 'Late profile', buttons: [PERM.auth.password.change] }, error: null });

    await expect(Promise.all(refresh)).resolves.toEqual([false, false]);
    expect(store.userInfo.userName).toBe('');
    expect(auth.hasAuth(PERM.auth.password.change)).toBe(false);
  });

  it('stores the console grant and switches to the authenticated profile language', async () => {
    const auth = useAuthStore();
    const credentials = { username: 'Ada', password: 'local-test-password', captcha: 'local-proof' };
    const organizations = [{ org_ref: 'org_ada', name: 'Ada Studio', my_role: 'owner' }];
    const startedAt = Date.now();
    vi.mocked(fetchLogin).mockResolvedValue({
      data: { access_token: 'new-access', refresh_token: 'new-refresh', expires_in: 900, user: 'u1' }, error: null
    });
    vi.mocked(fetchGetUserInfo).mockResolvedValue({
      data: {
        user_ref: 'u1', username: 'Ada', roles: ['R_SUPER'], buttons: [PERM.auth.userInfo], home_path: '/reports',
        locale: 'en-US', orgs: organizations
      },
      error: null
    });

    await expect(useAuth().login(credentials)).resolves.toBe('ok');

    expect(fetchLogin).toHaveBeenCalledWith(credentials);
    expect(auth.token).toBe('new-access');
    expect(localStg.get('refreshToken')).toBe('new-refresh');
    expect(localStg.get('tokenExpiresAt')).toBeGreaterThanOrEqual(startedAt + 900_000);
    expect(auth.userInfo).toMatchObject({ userId: 'u1', userName: 'Ada', homePath: '/reports', locale: 'en-US', orgs: organizations });
    expect(useAppStore().locale).toBe('en-US');
    expect(auth.loginLoading).toBe(false);
  });

  it('preserves a pending MFA challenge without installing credentials', async () => {
    const auth = useAuthStore();
    vi.mocked(fetchLogin).mockResolvedValue({
      data: null,
      error: { code: 1104, errorKey: 'error.auth.mfa_required', state: 'error', details: { challenge_id: 'fixture-challenge' } }
    });

    await expect(useAuth().login({ username: 'Ada', password: 'some password' })).resolves.toBe('mfa_required');

    expect(auth.loginChallenge).toBe('fixture-challenge');
    expect(auth.isLogin).toBe(false);
    expect(localStg.get('token')).toBeNull();
    expect(fetchGetUserInfo).not.toHaveBeenCalled();
  });

  it('retries an incorrect factor against the same challenge and completes sign-in on success', async () => {
    const auth = useAuthStore();
    vi.mocked(fetchLogin).mockResolvedValue({
      data: null, error: { code: 1104, errorKey: 'error.auth.mfa_required', state: 'error', details: { challenge_id: 'fixture-challenge' } }
    });
    vi.mocked(fetchVerifyMfa).mockResolvedValueOnce({
      data: null, error: { code: 1100, errorKey: 'error.auth.failed', state: 'error' }
    }).mockResolvedValueOnce({
      data: { access_token: 'signed-in', refresh_token: 'verified-refresh', expires_in: 900, user: 'u1' }, error: null
    });
    vi.mocked(fetchGetUserInfo).mockResolvedValue({ data: account, error: null });

    await auth.login({ username: 'Ada', password: 'local-test-password' });
    await auth.verifyMfa({ totp: '000000' });
    expect(auth.loginChallenge).toBe('fixture-challenge');
    expect(auth.loginError?.code).toBe(1100);
    expect(localStg.get('token')).toBeNull();

    await expect(auth.verifyMfa({ totp: '123456' })).resolves.toBe('ok');
    expect(fetchVerifyMfa).toHaveBeenNthCalledWith(2, { challenge_id: 'fixture-challenge', totp: '123456' });
    expect(auth.loginChallenge).toBeNull();
    expect(localStg.get('token')).toBe('signed-in');
    expect(localStg.get('refreshToken')).toBe('verified-refresh');
  });

  it('upgrades a restricted session after enrolling and reloads its authorized menu', async () => {
    vi.stubEnv('VITE_AUTH_ROUTE_MODE', 'dynamic');
    const auth = useAuthStore();
    const setup = {
      challenge_id: 'enrollment-challenge',
      otpauth_uri: 'otpauth://totp/Fixture?secret=JBSWY3DPEHPK3PXP',
      recovery_codes: ['fixture-code'],
      expires_in: 600
    };
    vi.mocked(fetchLogin).mockResolvedValue({
      data: { access_token: 'restricted', refresh_token: 'same-refresh', expires_in: 900, user: 'u1' }, error: null
    });
    vi.mocked(fetchGetUserInfo).mockResolvedValue({ data: account, error: null });
    vi.mocked(fetchGetUserRoutes).mockResolvedValueOnce({
      data: null, error: { code: 1103, errorKey: 'error.permission.denied', state: 'forbidden' }
    }).mockResolvedValueOnce({
      data: [{ id: 1, name: 'home', path: '/home', component: 'view.home', meta: { title: 'Home' } }], error: null
    });
    vi.mocked(fetchMfaEnrollment).mockResolvedValue({ data: setup, error: null });
    vi.mocked(fetchVerifyMfa).mockResolvedValue({ data: { access_token: 'upgraded', expires_in: 900 }, error: null });

    await expect(auth.login({ username: 'Ada', password: 'local-test-password' })).resolves.toBe('enrollment_required');
    expect(auth.requiresEnrollment).toBe(true);
    await expect(auth.beginMfaEnrollment()).resolves.toMatchObject({ challengeId: setup.challenge_id, recoveryCodes: setup.recovery_codes });
    await expect(auth.confirmMfaEnrollment(setup.challenge_id, '123456')).resolves.toBe('ok');

    expect(fetchVerifyMfa).toHaveBeenCalledWith({ challenge_id: setup.challenge_id, totp: '123456' });
    expect(auth.requiresEnrollment).toBe(false);
    expect(localStg.get('token')).toBe('upgraded');
    expect(localStg.get('refreshToken')).toBe('same-refresh');
    expect(fetchGetUserRoutes).toHaveBeenCalledTimes(2);
    expect(useRouteStore().isInitAuthRoute).toBe(true);
  });

  it('discards a login response when the session was reset during the request', async () => {
    const auth = useAuthStore();
    const reply = Promise.withResolvers<Awaited<ReturnType<typeof fetchLogin>>>();
    vi.mocked(fetchLogin).mockReturnValue(reply.promise);
    vi.mocked(fetchGetUserInfo).mockResolvedValue({ data: account, error: null });

    const signingIn = auth.login({ username: 'Ada', password: 'local-test-password' });
    await auth.resetStore();
    reply.resolve({ data: { access_token: 'late', refresh_token: 'late-refresh', expires_in: 900, user: 'u1' }, error: null });
    await signingIn;

    expect(localStg.get('token')).toBeNull();
    expect(fetchGetUserInfo).not.toHaveBeenCalled();
  });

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

  it('revokes a replacement session while the previous logout is still pending', async () => {
    const store = useAuthStore();
    const auth = useAuth();
    localStg.set('token', 'old-access');
    vi.mocked(fetchGetUserInfo).mockResolvedValue({ data: account, error: null });
    await store.initUserInfo();
    const old = Promise.withResolvers<Awaited<ReturnType<typeof fetchLogout>>>();
    vi.mocked(fetchLogout).mockReturnValueOnce(old.promise).mockResolvedValueOnce(undefined);
    vi.mocked(fetchLogin).mockResolvedValue({
      data: { access_token: 'new-access', refresh_token: 'new-refresh', expires_in: 900, user: 'u1' }, error: null
    });

    const previousLogout = auth.logout();
    await Promise.resolve();
    expect(fetchLogout).toHaveBeenNthCalledWith(1, 'old-access');
    await store.resetStore();
    await auth.login({ username: 'Ada', password: 'local-test-password' });
    const currentLogout = auth.logout();
    await Promise.resolve();
    expect(fetchLogout).toHaveBeenNthCalledWith(2, 'new-access');

    await currentLogout;
    old.resolve(undefined);
    await previousLogout;
    expect(store.isLogin).toBe(false);
    expect(localStg.get('token')).toBeNull();
  });

  it('restores an existing session, applies button grants and clears the session on logout', async () => {
    const auth = useAuthStore();
    const grants = useAuth();
    expect(grants.hasAuth(PERM.auth.userInfo)).toBe(false);
    localStg.set('token', 'existing-access');
    localStg.set('refreshToken', 'existing-refresh');
    vi.mocked(fetchGetUserInfo).mockResolvedValue({ data: account, error: null });

    await auth.initUserInfo();

    expect(auth.token).toBe('existing-access');
    expect(auth.isStaticSuper).toBe(true);
    expect(grants.hasAuth(PERM.auth.userInfo)).toBe(true);
    expect(grants.hasAuth([PERM.auth.password.change, PERM.auth.userInfo])).toBe(true);
    expect(grants.hasAuth([PERM.auth.password.change])).toBe(false);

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
    vi.mocked(fetchLogin).mockResolvedValue({
      data: { access_token: 'new-access', refresh_token: 'new-refresh', expires_in: 900, user: 'u1' }, error: null
    });
    vi.mocked(fetchGetUserInfo).mockResolvedValue({ data: account, error: null });

    const credentials = { username: 'Ada', password: 'local-test-password' };
    await auth.login(credentials);

    expect(fetchLogin).toHaveBeenCalledWith(credentials);
    expect(localStg.get('refreshToken')).toBe('new-refresh');
    expect(auth.isLogin).toBe(true);
    expect(auth.loginLoading).toBe(false);
    expect(router.currentRoute.value.path).toBe('/files');

    tabs.addTab(router.resolve('/settings'), false);
    tabs.cacheTabs();
    localStg.set('lastLoginUserId', 'another-account');
    await router.push('/login/pwd-login?redirect=/files');
    await auth.login(credentials);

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

  it('updates the dynamic home and registers only known routes granted by the menu API', async () => {
    vi.stubEnv('VITE_AUTH_ROUTE_MODE', 'dynamic');
    vi.mocked(fetchGetUserRoutes).mockResolvedValue({
      data: {
        home: 'home',
        routes: [{
          id: 1,
          route_name: 'home',
          route_path: '/home',
          component: 'view.home',
          i18n_key: 'route.home',
          keep_alive: true
        }]
      },
      error: null
    });
    useAuthStore().userInfo.userId = 'dynamic-test-user';
    const routes = useRouteStore();
    await routes.initConstantRoute();
    await routes.initAuthRoute();

    expect(routes.isInitAuthRoute).toBe(true);
    expect(routes.routeHome).toBe('home');
    expect(routes.cacheRoutes).toContain('home');
    expect(router.getRoutes().find(route => route.name === 'root')?.redirect).toBe('/home');
    expect(await routes.getIsAuthRouteExist('/home')).toBe(true);
    expect(fetchGetUserRoutes).toHaveBeenCalledOnce();
    expect(await routes.getIsAuthRouteExist('/never-registered')).toBe(false);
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
