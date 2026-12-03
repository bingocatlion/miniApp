import { watch } from 'vue';
import type { ConsoleUserInfo } from '@mp/console-sdk-adapter/vue';
import type { WebLocale } from '@mp/web-locales';
import { PERM } from '@mp/web-shared';
import { fetchLocaleOverrides } from '@/service/api/i18n';
import { localStg } from '@/utils/storage';
import { getLocale, setTenantLocaleOverrides } from './index';

export interface TenantLocaleOverrides {
  etag: string;
  locale: WebLocale;
  messages: Record<string, string>;
}

/** Validates the remote or cached payload and retains only allowed string messages. */
function readOverrides(value: unknown, locale: WebLocale): TenantLocaleOverrides | undefined {
  if (!value || typeof value !== 'object') return;
  const candidate = value as { etag?: unknown; locale?: unknown; messages?: unknown };
  if (candidate.locale !== locale || typeof candidate.etag !== 'string' || !candidate.etag
    || !candidate.messages || typeof candidate.messages !== 'object' || Array.isArray(candidate.messages)) return;

  const messages: Record<string, string> = Object.fromEntries(
    Object.entries(candidate.messages).filter((entry): entry is [string, string] =>
      typeof entry[1] === 'string' && (entry[0].startsWith('page.') || entry[0].startsWith('labels.')))
  );
  return { etag: candidate.etag, locale, messages };
}

/** Loads overrides for the active staff account and prevents stale responses from changing other sessions. */
export function useTenantLocaleOverrides(profile: ConsoleUserInfo) {
  watch([
    () => profile.userId,
    () => profile.i18nOverrideEtag,
    getLocale,
    () => profile.buttons.includes(PERM.tenant.i18nOverrides.list)
  ], async ([actor, etag, locale, allowed], _previous, onCleanup) => {
    if (!actor || !etag || !allowed) return;
    const controller = new AbortController();
    onCleanup(() => {
      controller.abort();
      setTenantLocaleOverrides(locale);
    });

    const cache = localStg.get('localeOverrides');
    const cached = cache?.actor === actor ? readOverrides(cache.locales?.[locale], locale) : undefined;
    if (cached?.etag === etag) {
      setTenantLocaleOverrides(locale, cached.messages);
      return;
    }

    try {
      const result = await fetchLocaleOverrides(locale, controller.signal);
      if (controller.signal.aborted || result.error) return;
      const resolved = readOverrides(result.data, locale);
      if (!resolved) return;
      setTenantLocaleOverrides(locale, resolved.messages);
      const current = localStg.get('localeOverrides');
      const locales = current?.actor === actor ? current.locales : {};
      localStg.set('localeOverrides', { actor, locales: { ...locales, [locale]: resolved } });
    } catch {
      // The built-in messages remain available while the optional override request or cache is unavailable.
    }
  }, { immediate: true });
}
