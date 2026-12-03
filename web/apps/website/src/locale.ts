import { computed } from 'vue';
import { useRoute } from 'vue-router';
import { browserLanguages, resolveWebLocale, websiteMessages } from '@mp/web-locales/website';

/** Validates the public page's explicit language selection. */
export function publicLocale(query: unknown) {
  return resolveWebLocale({ query, browser: browserLanguages() });
}

/** Keeps the public site's copy in sync with navigation. */
export function useWebsiteLocale() {
  const route = useRoute();
  const locale = computed(() => publicLocale(route.query.lang));
  const messages = computed(() => websiteMessages(locale.value));
  return { locale, messages };
}
