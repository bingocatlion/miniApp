import type { Router } from 'vue-router';
import { setupConsoleLocaleGuard } from '@mp/web-shared/locale-router';
import { useAppStore } from '@/store/modules/app';
import { createProgressGuard } from './progress';
import { createRouteGuard } from './route';
import { createDocumentTitleGuard } from './title';

/**
 * Router guard
 *
 * @param router - Router instance
 */
export function createRouterGuard(router: Router) {
  setupConsoleLocaleGuard(router, locale => useAppStore().applyRouteLocale(locale));
  createProgressGuard(router);
  createRouteGuard(router);
  createDocumentTitleGuard(router);
}
