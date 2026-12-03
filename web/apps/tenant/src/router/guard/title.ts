import type { RouteMeta, Router } from 'vue-router';
import { useTitle } from '@vueuse/core';
import { $t } from '@/locales';
import { useBrandingStore } from '@/store/modules/branding';

/** Keeps the application name in the tab when the route or locale changes. */
export function updateDocumentTitle({ i18nKey, title }: RouteMeta) {
  const routeTitle = i18nKey ? $t(i18nKey) : title;
  const branding = useBrandingStore();
  if (branding.status === 'unbound') {
    useTitle($t('page.branding.unbound'));
    return;
  }
  useTitle(branding.status === 'loaded' || !routeTitle ? branding.name : `${routeTitle} · ${branding.name}`);
}

/** Updates the browser tab after navigation. */
export function createDocumentTitleGuard(router: Router) {
  router.afterEach(to => updateDocumentTitle(to.meta));
}
