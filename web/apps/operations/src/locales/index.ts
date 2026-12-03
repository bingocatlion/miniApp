import type { App } from 'vue';
import { createI18n } from 'vue-i18n';
import { errorMessage, isWebLocale } from '@mp/web-locales';
import { localStg } from '@/utils/storage';
import messages from './locale';

const storedLocale = localStg.get('lang');
const i18n = createI18n({
  locale: isWebLocale(storedLocale) ? storedLocale : 'zh-CN',
  fallbackLocale: 'en-US',
  messages,
  legacy: false
});

/**
 * Setup plugin i18n
 *
 * @param app
 */
export function setupI18n(app: App) {
  app.use(i18n);
  setLocale(getLocale());
}

export const $t = i18n.global.t as App.I18n.$T;

export function setLocale(locale: App.I18n.LangType) {
  i18n.global.locale.value = locale;

  document?.querySelector('html')?.setAttribute('lang', locale);
}

export function getLocale(): App.I18n.LangType {
  return i18n.global.locale.value as App.I18n.LangType;
}

/** Translates the public error key in the active console language. */
export function translateError(key: string) {
  return errorMessage(getLocale(), key);
}
