import { setupVueRootValidator } from 'vite-plugin-vue-transition-root-validator/client';
import { createApp } from 'vue';
import { provideConsoleSdk } from '@mp/console-sdk-adapter/vue';
import { setupAppVersionNotification, setupDayjs, setupIconifyOffline, setupLoading, setupNProgress } from './plugins';
import './plugins/assets';
import { getLocale, setupI18n } from './locales';
import { setupStore } from './store';
import { useBrandingStore } from './store/modules/branding';
import { setupPermissions } from './plugins/permissions';
import { getConsoleApi } from './service/request';
import { setupRouter } from './router';
import App from './App.vue';

async function setupApp() {
  setupLoading();

  setupNProgress();

  setupIconifyOffline();

  setupDayjs();

  const app = createApp(App);

  setupStore(app);
  provideConsoleSdk(app, getConsoleApi);
  if (import.meta.env.VITE_MP_BRANDING === 'Y') {
    await useBrandingStore().bootstrapBranding(window.location.hostname);
  }

  await setupRouter(app);

  setupI18n(app);
  setupPermissions(app);

  setupAppVersionNotification();

  setupVueRootValidator(app, {
    lang: getLocale() === 'zh-CN' ? 'zh' : 'en'
  });

  app.mount('#app');
}

setupApp();
