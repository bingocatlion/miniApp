import type { Router } from 'vue-router';
import { matchWebLocale } from '@mp/web-locales/languages';

/** Carries an explicit language through navigation and applies it after a successful route change. */
export function setupConsoleLocaleGuard(router: Router, apply: (lang: unknown) => void) {
  router.beforeEach((to, from) => {
    const explicit = matchWebLocale(from.query.lang);
    if (to.query.lang === undefined && explicit) {
      return { path: to.path, query: { ...to.query, lang: explicit }, hash: to.hash };
    }
  });
  router.afterEach((to, _from, failure) => {
    if (!failure) apply(to.query.lang);
  });
}
