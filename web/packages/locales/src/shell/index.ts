import { errorMessages } from '../errors';
import { stateLabels } from '../labels';
import type { WebLocale } from '../languages';
import { permissionMessages } from '../permissions';
import enUS from './en-us';
import jaJP from './ja-jp';
import zhCN from './zh-cn';
import {
  developerEn, developerJa, developerZh, operationsEn, operationsJa, operationsZh, tenantEn, tenantJa, tenantZh
} from './routes';

const routes = {
  developer: { 'zh-CN': developerZh, 'en-US': developerEn, 'ja-JP': developerJa },
  tenant: { 'zh-CN': tenantZh, 'en-US': tenantEn, 'ja-JP': tenantJa },
  operations: { 'zh-CN': operationsZh, 'en-US': operationsEn, 'ja-JP': operationsJa }
};

const shared = { 'zh-CN': zhCN, 'en-US': enUS, 'ja-JP': jaJP };

/** Combines shared shell translations with the current console's routes and title. */
export function createConsoleMessages<Console extends keyof typeof routes>(console: Console, title: string) {
  /** Builds one independent Vue I18n bundle from the language's source strings. */
  function bundle<Locale extends WebLocale>(locale: Locale) {
    const shell = shared[locale];
    return {
      ...shell,
      ...errorMessages(locale),
      ...permissionMessages(locale),
      labels: stateLabels(locale),
      route: routes[console][locale],
      system: { ...shell.system, title }
    };
  }
  return {
    'zh-CN': bundle('zh-CN'),
    'en-US': bundle('en-US'),
    'ja-JP': bundle('ja-JP')
  };
}
