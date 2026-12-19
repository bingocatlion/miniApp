import { computed, shallowRef } from 'vue';
import { useRoute } from 'vue-router';
import { browserLanguages, languageOptions, resolveWebLocale, websiteMessages } from '@mp/web-locales/website';
import { fetchWebsiteLocales } from './public-api';
import type { WebsiteLocales } from './public-api';

const configuration = shallowRef<WebsiteLocales>({
  supported: languageOptions.map(option => option.key),
  default: 'zh-CN'
});

/** Applies the public locale catalog after the static shell has mounted. */
export async function loadWebsiteLocales() {
  const available = await fetchWebsiteLocales();
  if (available) configuration.value = available;
}

/** Keeps the public site's copy and available languages in sync with navigation and the catalog. */
export function useWebsiteLocale() {
  const route = useRoute();
  const locale = computed(() => resolveWebLocale({
    query: route.query.lang,
    browser: browserLanguages(),
    available: configuration.value.supported,
    tenantDefault: configuration.value.default
  }));
  const defaultLocale = computed(() => configuration.value.default);
  const options = computed(() => languageOptions.filter(option => configuration.value.supported.includes(option.key)));
  const messages = computed(() => websiteMessages(locale.value));
  return { locale, defaultLocale, options, messages };
}
