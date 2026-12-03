import { computed, reactive, ref } from 'vue';
import { useRoute } from 'vue-router';
import { defineStore } from 'pinia';
import { useLoading } from '@sa/hooks';
import { mapSdkError, readConsoleAccessToken, readConsoleMfaSetup, readConsoleTokens } from '@mp/console-sdk-adapter';
import type { ConsoleLoginInput, ConsoleMfaProof, FlatResult, MpFlatError } from '@mp/console-sdk-adapter';
import { localStg } from '@/utils/storage';
import { fetchGetUserInfo, fetchLogin, fetchLogout, fetchMfaEnrollment, fetchVerifyMfa } from '@/service/api';
import { $t } from '@/locales';
import { useRouterPush } from '@/hooks/common/router';
import { SetupStoreId } from '@/enum';
import { useAppStore } from '../app';
import { useRouteStore } from '../route';
import { useTabStore } from '../tab';
import { clearAuthStorage, getToken, saveConsoleTokens } from './shared';

export const useAuthStore = defineStore(SetupStoreId.Auth, () => {
  const route = useRoute();
  const authStore = useAuthStore();
  const routeStore = useRouteStore();
  const tabStore = useTabStore();
  const { toLogin, redirectFromLogin } = useRouterPush(false);
  const { loading: loginLoading, startLoading, endLoading } = useLoading();

  const token = ref('');
  const loginError = ref<MpFlatError | null>(null);
  const loginChallenge = ref<string | null>(null);
  const requiresEnrollment = ref(false);
  let sessionVersion = 0;
  let activeLogin: symbol | undefined;
  let logoutRequest: Promise<void> | undefined;

  const userInfo: Api.Auth.UserInfo = reactive({
    userId: '',
    userName: '',
    roles: [],
    buttons: [],
    homePath: '/',
    locale: '',
    orgs: []
  });

  /** is super role in static route */
  const isStaticSuper = computed(() => {
    const { VITE_AUTH_ROUTE_MODE, VITE_STATIC_SUPER_ROLE } = import.meta.env;

    return VITE_AUTH_ROUTE_MODE === 'static' && userInfo.roles.includes(VITE_STATIC_SUPER_ROLE);
  });

  /** Is login */
  const isLogin = computed(() => Boolean(token.value));

  /** Reset auth store */
  async function resetStore() {
    sessionVersion++;
    activeLogin = undefined;
    recordUserId();

    clearAuthStorage();

    authStore.$reset();

    if (!route.meta.constant) {
      await toLogin();
    }

    tabStore.cacheTabs();
    routeStore.resetStore();
  }

  /** Record the user ID of the previous login session Used to compare with the current user ID on next login */
  function recordUserId() {
    if (!userInfo.userId) {
      return;
    }

    // Store current user ID locally for next login comparison
    localStg.set('lastLoginUserId', userInfo.userId);
  }

  /**
   * Check if current login user is different from previous login user If different, clear all tabs
   *
   * @returns {boolean} Whether to clear all tabs
   */
  function checkTabClear(): boolean {
    if (!userInfo.userId) {
      return false;
    }

    const lastLoginUserId = localStg.get('lastLoginUserId');

    // Clear all tabs if current user is different from previous user
    if (!lastLoginUserId || lastLoginUserId !== userInfo.userId) {
      localStg.remove('globalTabs');
      tabStore.clearTabs();

      localStg.remove('lastLoginUserId');
      return true;
    }

    localStg.remove('lastLoginUserId');
    return false;
  }

  /** Submits the password and starts the authorized sign-in flow. */
  function login(credentials: ConsoleLoginInput, redirect = true) {
    if (loginLoading.value) return;
    loginChallenge.value = null;
    return authenticate(() => fetchLogin(credentials), redirect);
  }

  /** Exchanges a second factor for the full grant associated with the pending login. */
  function verifyMfa(proof: ConsoleMfaProof, redirect = true) {
    const challengeId = loginChallenge.value;
    if (!challengeId || getToken()) return;
    return authenticate(() => fetchVerifyMfa({ ...proof, challenge_id: challengeId }), redirect);
  }

  /** Returns to the password form and discards the pending challenge. */
  function cancelMfaChallenge() {
    if (loginLoading.value) return;
    loginChallenge.value = null;
    loginError.value = null;
  }

  /** Handles either a password or factor submission with the same session installation rules. */
  async function authenticate(request: () => Promise<FlatResult<unknown>>, redirect: boolean) {
    if (loginLoading.value) return;
    const attempt = Symbol();
    activeLogin = attempt;
    startLoading();
    loginError.value = null;
    try {
      const { data, error } = await request();
      if (activeLogin !== attempt) return;
      if (error) {
        const challenge = error.details?.challenge_id;
        if (error.code === 1104 && typeof challenge === 'string' && challenge) {
          loginChallenge.value = challenge;
          return 'mfa_required' as const;
        }
        loginError.value = error;
        return;
      }
      if (await loginByToken(data) && activeLogin === attempt) {
        loginChallenge.value = null;
        return await finishSignIn(redirect);
      }
    } catch (cause) {
      if (activeLogin === attempt) loginError.value = mapSdkError(cause);
    } finally {
      if (activeLogin === attempt) {
        activeLogin = undefined;
        endLoading();
      }
    }
  }

  /** Loads the current session's menu and navigates only after permission checks pass. */
  async function finishSignIn(redirect: boolean) {
    const version = sessionVersion;
    if (import.meta.env.VITE_AUTH_ROUTE_MODE === 'dynamic') {
      await routeStore.initAuthRoute();
      if (version !== sessionVersion || !token.value) return;
      if (requiresEnrollment.value) return 'enrollment_required' as const;
    }
    await redirectFromLogin(!checkTabClear() && redirect);
    if (version !== sessionVersion) return;
    window.$notification?.success({
      title: $t('page.login.common.loginSuccess'),
      content: $t('page.login.common.welcomeBack', { userName: userInfo.userName }),
      duration: 4500
    });
    return 'ok' as const;
  }

  /** Installs the grant for the profile request and clears it if profile validation fails. */
  async function loginByToken(grant: unknown) {
    const tokens = readConsoleTokens(grant);
    if (!tokens) {
      loginError.value = mapSdkError(null);
      return false;
    }
    const version = ++sessionVersion;
    saveConsoleTokens(tokens);
    if (await getUserInfo(version)) {
      token.value = getToken();
      return true;
    }
    if (version === sessionVersion) {
      await resetStore();
      loginError.value = mapSdkError(null);
    }
    return false;
  }

  /** Loads a profile for the same session and applies its available language. */
  async function getUserInfo(version: number) {
    try {
      const { data: info } = await fetchGetUserInfo();
      if (!info?.user_ref || version !== sessionVersion || !getToken()) return false;
      Object.assign(userInfo, {
        userId: info.user_ref, userName: info.username, roles: info.roles, buttons: info.buttons,
        homePath: info.home_path, locale: info.locale, orgs: info.orgs
      });
      const appStore = useAppStore();
      const language = appStore.localeOptions.find(option => option.key === info.locale)?.key;
      if (language && language !== appStore.locale) appStore.changeLocale(language);
      return true;
    } catch {
      return false;
    }
  }

  /** Restores a stored session using the current console profile. */
  async function initUserInfo() {
    const maybeToken = getToken();

    if (maybeToken) {
      const version = sessionVersion;
      token.value = maybeToken;
      const pass = await getUserInfo(version);

      if (!pass && version === sessionVersion) {
        void resetStore();
      }
    }
  }

  /** Identifies the current account session across access-token rotations. */
  function getSessionVersion() {
    return sessionVersion;
  }

  /** Requests setup details for the login component to hold in memory. */
  function beginMfaEnrollment() {
    return runEnrollment(async version => {
      const { data, error } = await fetchMfaEnrollment();
      if (version !== sessionVersion) return;
      const setup = readConsoleMfaSetup(data);
      if (!setup) loginError.value = error ?? mapSdkError(null);
      return setup ?? undefined;
    });
  }

  /** Confirms the authenticator for a restricted session. */
  function confirmMfaEnrollment(challengeId: string, code: string) {
    return runEnrollment(async version => {
      const { data, error } = await fetchVerifyMfa({ challenge_id: challengeId, totp: code });
      if (version !== sessionVersion) return;
      const access = readConsoleAccessToken(data);
      const refreshToken = localStg.get('refreshToken');
      if (!access || !refreshToken) {
        loginError.value = error ?? mapSdkError(null);
        return;
      }
      saveConsoleTokens({ ...access, refreshToken });
      token.value = access.accessToken;
      requiresEnrollment.value = false;
      return finishSignIn(true);
    });
  }

  /** Serializes enrollment actions and ignores responses after sign-out. */
  async function runEnrollment<T>(action: (version: number) => Promise<T>) {
    if (loginLoading.value || !requiresEnrollment.value || !getToken()) return;
    const version = sessionVersion;
    startLoading();
    loginError.value = null;
    try {
      return await action(version);
    } catch (cause) {
      if (version === sessionVersion) loginError.value = mapSdkError(cause);
    } finally {
      if (version === sessionVersion) endLoading();
    }
  }

  /** Revokes the active session before clearing its local state, even if the request fails. */
  function logout(): Promise<void> {
    if (logoutRequest) return logoutRequest;
    const version = sessionVersion;
    const accessToken = getToken();
    logoutRequest = Promise.resolve()
      .then(() => accessToken && sessionVersion === version ? fetchLogout(accessToken) : undefined)
      .catch(() => undefined)
      .then(async () => {
        if (sessionVersion === version) await resetStore();
      })
      .finally(() => { logoutRequest = undefined; });
    return logoutRequest;
  }

  return {
    token,
    userInfo,
    isStaticSuper,
    isLogin,
    loginLoading,
    loginError,
    loginChallenge,
    requiresEnrollment,
    resetStore,
    logout,
    login,
    initUserInfo,
    beginMfaEnrollment,
    confirmMfaEnrollment,
    verifyMfa,
    cancelMfaChallenge,
    getSessionVersion
  };
});
