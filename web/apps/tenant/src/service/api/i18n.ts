import type { WebLocale } from '@mp/web-locales';
import { getConsoleApi } from '../request';

/** Reads tenant display overrides for one locale with the current bearer session. */
export async function fetchLocaleOverrides(locale: WebLocale, signal: AbortSignal) {
  const { api, flat } = await getConsoleApi();
  return flat(() => api.i18nOverrides.list(undefined, { query: { locale }, signal }));
}
