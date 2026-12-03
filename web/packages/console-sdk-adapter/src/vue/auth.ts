import { computed, reactive, ref } from 'vue';
import { mapSdkError } from '../sdk-error';
import type { MpFlatError } from '../sdk-error';
import { readConsoleAccessToken, readConsoleTokens } from '../session';
import type { ConsoleLoginInput, ConsoleProfile, ConsoleSessionTokens } from '../session';
import { readConsoleMfaSetup } from '../mfa';
import type { ConsoleMfaChallenge, ConsoleMfaProof } from '../mfa';
import type { FlatResult } from '../request';

export interface ConsoleUserInfo {
  userId: string;
  userName: string;
  roles: string[];
  buttons: string[];
  homePath: string;
  locale: string;
  i18nOverrideEtag: string;
  orgs: ConsoleProfile['orgs'];
}

export interface ConsoleAuthOptions {
  api: {
    login(credentials: ConsoleLoginInput): Promise<FlatResult<unknown>>;
    verifyMfa(challenge: ConsoleMfaChallenge): Promise<FlatResult<unknown>>;
    beginMfaEnrollment(): Promise<FlatResult<unknown>>;
    logout(expectedToken: string): Promise<unknown>;
    profile(): Promise<FlatResult<ConsoleProfile>>;
  };
  storage: {
    accessToken(): string;
    refreshToken(): string | null;
    save(tokens: ConsoleSessionTokens): void;
    clear(): void;
  };
  effects: {
    prepareRoutes(): Promise<void>;
    redirectAfterSignIn(userId: string, redirect: boolean): Promise<void>;
    signedIn(userName: string): void;
    profileLocale(locale: string): void;
    resetShell(previousUserId: string, sessionVersion: number): Promise<void>;
  };
}

/** Supplies independent defaults for each instance and each reset. */
function emptyProfile(): ConsoleUserInfo {
  return { userId: '', userName: '', roles: [], buttons: [], homePath: '/', locale: '', i18nOverrideEtag: '', orgs: [] };
}

/** Manages one console's sign-in, MFA, profile refresh and revocation lifecycle. */
export function useAuth({ api, storage, effects }: ConsoleAuthOptions) {
  const token = ref('');
  const loginError = ref<MpFlatError | null>(null);
  const loginChallenge = ref<string | null>(null);
  const requiresEnrollment = ref(false);
  let sessionVersion = 0;
  let activeLogin: symbol | undefined;
  let logoutRequest: { version: number; promise: Promise<void> } | undefined;
  let profileRequest: { version: number; promise: Promise<boolean> } | undefined;
  const loginLoading = ref(false);

  const userInfo = reactive(emptyProfile());
  const isLogin = computed(() => Boolean(token.value));

  /** Clears local credentials and auth state before resetting the application shell. */
  async function resetStore(error: MpFlatError | null = null) {
    const version = ++sessionVersion;
    const previousUserId = userInfo.userId;
    activeLogin = undefined;
    storage.clear();
    token.value = '';
    loginLoading.value = false;
    loginError.value = error;
    loginChallenge.value = null;
    requiresEnrollment.value = false;
    Object.assign(userInfo, emptyProfile());
    await effects.resetShell(previousUserId, version);
  }

  /** Submits the password and starts the authorized sign-in flow. */
  function login(credentials: ConsoleLoginInput, redirect = true) {
    if (loginLoading.value) return;
    loginChallenge.value = null;
    return authenticate(() => api.login(credentials), redirect);
  }

  /** Exchanges a second factor for the full grant associated with the pending login. */
  function verifyMfa(proof: ConsoleMfaProof, redirect = true) {
    const challengeId = loginChallenge.value;
    if (!challengeId || storage.accessToken()) return;
    return authenticate(() => api.verifyMfa({ ...proof, challenge_id: challengeId }), redirect);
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
    loginLoading.value = true;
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
        loginLoading.value = false;
      }
    }
  }

  /** Loads the current session's menu and navigates only after permission checks pass. */
  async function finishSignIn(redirect: boolean) {
    const version = sessionVersion;
    await effects.prepareRoutes();
    if (version !== sessionVersion || !token.value) return;
    if (requiresEnrollment.value) return 'enrollment_required' as const;
    await effects.redirectAfterSignIn(userInfo.userId, redirect);
    if (version !== sessionVersion) return;
    effects.signedIn(userInfo.userName);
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
    storage.save(tokens);
    requiresEnrollment.value = false;
    if (await refreshUser() && version === sessionVersion) {
      token.value = storage.accessToken();
      return true;
    }
    if (version === sessionVersion) {
      await resetStore(mapSdkError(null));
    }
    return false;
  }

  /** Loads a profile for the same session and applies its available language. */
  async function getUserInfo(version: number) {
    try {
      const { data: info } = await api.profile();
      if (!info?.user_ref || version !== sessionVersion || !storage.accessToken()) return false;
      Object.assign(userInfo, {
        userId: info.user_ref, userName: info.username, roles: info.roles, buttons: info.buttons,
        homePath: info.home_path, locale: info.locale, i18nOverrideEtag: info.i18n_override_etag ?? '', orgs: info.orgs
      });
      effects.profileLocale(info.locale);
      return true;
    } catch {
      return false;
    }
  }

  /** Updates the current profile without letting an older session overwrite it. */
  function refreshUser(): Promise<boolean> {
    if (!storage.accessToken()) return Promise.resolve(false);
    const version = sessionVersion;
    if (profileRequest?.version === version) return profileRequest.promise;
    const promise = getUserInfo(version).finally(() => {
      if (profileRequest?.promise === promise) profileRequest = undefined;
    });
    profileRequest = { version, promise };
    return promise;
  }

  /** Restores a stored session using the current console profile. */
  async function initUserInfo() {
    const maybeToken = storage.accessToken();

    if (maybeToken) {
      const version = sessionVersion;
      token.value = maybeToken;
      const pass = await refreshUser();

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
      const { data, error } = await api.beginMfaEnrollment();
      if (version !== sessionVersion) return;
      const setup = readConsoleMfaSetup(data);
      if (!setup) loginError.value = error ?? mapSdkError(null);
      return setup ?? undefined;
    });
  }

  /** Confirms the authenticator for a restricted session. */
  function confirmMfaEnrollment(challengeId: string, code: string) {
    return runEnrollment(async version => {
      const { data, error } = await api.verifyMfa({ challenge_id: challengeId, totp: code });
      if (version !== sessionVersion) return;
      const access = readConsoleAccessToken(data);
      const refreshToken = storage.refreshToken();
      if (!access || !refreshToken) {
        loginError.value = error ?? mapSdkError(null);
        return;
      }
      storage.save({ ...access, refreshToken });
      token.value = access.accessToken;
      requiresEnrollment.value = false;
      return finishSignIn(true);
    });
  }

  /** Serializes enrollment actions and ignores responses after sign-out. */
  async function runEnrollment<T>(action: (version: number) => Promise<T>) {
    if (loginLoading.value || !requiresEnrollment.value || !storage.accessToken()) return;
    const version = sessionVersion;
    loginLoading.value = true;
    loginError.value = null;
    try {
      return await action(version);
    } catch (cause) {
      if (version === sessionVersion) loginError.value = mapSdkError(cause);
    } finally {
      if (version === sessionVersion) loginLoading.value = false;
    }
  }

  /** Revokes the active session before clearing its local state, even if the request fails. */
  function logout(): Promise<void> {
    const version = sessionVersion;
    if (logoutRequest?.version === version) return logoutRequest.promise;
    const accessToken = storage.accessToken();
    const promise = Promise.resolve()
      .then(() => accessToken && sessionVersion === version ? api.logout(accessToken) : undefined)
      .catch(() => undefined)
      .then(async () => {
        if (sessionVersion === version) await resetStore();
      })
      .finally(() => {
        if (logoutRequest?.promise === promise) logoutRequest = undefined;
      });
    logoutRequest = { version, promise };
    return promise;
  }

  return {
    token,
    userInfo,
    isLogin,
    loginLoading,
    loginError,
    loginChallenge,
    requiresEnrollment,
    resetStore,
    logout,
    login,
    initUserInfo,
    refreshUser,
    beginMfaEnrollment,
    confirmMfaEnrollment,
    verifyMfa,
    cancelMfaChallenge,
    getSessionVersion
  };
}
