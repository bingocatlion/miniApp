import { computed } from 'vue';
import { useRoute } from 'vue-router';
import { defineStore } from 'pinia';
import { useAuth } from '@mp/console-sdk-adapter/vue';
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
  const routeStore = useRouteStore();
  const tabStore = useTabStore();
  const { toLogin, redirectFromLogin } = useRouterPush(false);

  const auth = useAuth({
    api: {
      login: fetchLogin,
      verifyMfa: fetchVerifyMfa,
      beginMfaEnrollment: fetchMfaEnrollment,
      logout: fetchLogout,
      profile: fetchGetUserInfo
    },
    storage: {
      accessToken: getToken,
      refreshToken: () => localStg.get('refreshToken'),
      save: saveConsoleTokens,
      clear: clearAuthStorage
    },
    effects: {
      /** Installs the server-authorized menu in dynamic mode. */
      async prepareRoutes() {
        if (import.meta.env.VITE_AUTH_ROUTE_MODE === 'dynamic') await routeStore.initAuthRoute();
      },
      /** Retains tabs and the requested redirect only for the returning account. */
      async redirectAfterSignIn(userId, redirect) {
        const switchedAccount = userId !== localStg.get('lastLoginUserId');
        if (switchedAccount) {
          localStg.remove('globalTabs');
          void tabStore.clearTabs();
        }
        localStg.remove('lastLoginUserId');
        await redirectFromLogin(redirect && !switchedAccount);
      },
      /** Shows confirmation after the authenticated navigation completes. */
      signedIn(userName) {
        window.$notification?.success({
          title: $t('page.login.common.loginSuccess'),
          content: $t('page.login.common.welcomeBack', { userName }),
          duration: 4500
        });
      },
      /** Applies the profile language if this console has its locale bundle. */
      profileLocale(locale) {
        const appStore = useAppStore();
        const language = appStore.localeOptions.find(option => option.key === locale)?.key;
        if (language && language !== appStore.locale) appStore.changeLocale(language);
      },
      /** Resets navigation after sign-out while leaving a replacement session alone. */
      async resetShell(previousUserId, sessionVersion) {
        if (previousUserId) localStg.set('lastLoginUserId', previousUserId);
        if (!route.meta.constant) await toLogin();
        if (auth.getSessionVersion() !== sessionVersion) return;
        tabStore.cacheTabs();
        await routeStore.resetStore();
      }
    }
  });

  const isStaticSuper = computed(() => {
    const { VITE_AUTH_ROUTE_MODE, VITE_STATIC_SUPER_ROLE } = import.meta.env;
    return VITE_AUTH_ROUTE_MODE === 'static' && auth.userInfo.roles.includes(VITE_STATIC_SUPER_ROLE);
  });

  return { ...auth, isStaticSuper };
});
