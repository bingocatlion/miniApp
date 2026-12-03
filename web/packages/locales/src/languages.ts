export const languageOptions = [
  { key: 'zh-CN', label: '中文' },
  { key: 'en-US', label: 'English' },
  { key: 'ja-JP', label: '日本語' }
] as const;

export type WebLocale = (typeof languageOptions)[number]['key'];

export const languageIndex: Record<WebLocale, 0 | 1 | 2> = { 'zh-CN': 0, 'en-US': 1, 'ja-JP': 2 };

/** Checks whether the requested language has a complete website and console bundle. */
export function isWebLocale(value: unknown): value is WebLocale {
  return typeof value === 'string' && Object.hasOwn(languageIndex, value);
}

/** Matches an exact tag or a supported primary language. */
export function matchWebLocale(value: unknown): WebLocale | undefined {
  if (typeof value !== 'string') return;
  const tag = value.trim().toLowerCase();
  const primary = tag.split(/[-_]/, 1)[0];
  return languageOptions.find(option => option.key.toLowerCase().split('-', 1)[0] === primary)?.key;
}

interface LocaleSources {
  query?: unknown;
  profile?: unknown;
  browser?: readonly string[];
  tenantDefault?: unknown;
  available?: readonly WebLocale[];
}

/** Chooses the first supported language in the console's documented precedence order. */
export function resolveWebLocale({ query, profile, browser = [], tenantDefault, available }: LocaleSources): WebLocale {
  /** Matches only a language the current surface offers. */
  function pick(value: unknown) {
    const locale = matchWebLocale(value);
    return locale && (!available?.length || available.includes(locale)) ? locale : undefined;
  }
  return pick(query) ?? pick(profile) ?? browser.map(pick).find(locale => locale !== undefined)
    ?? pick(tenantDefault) ?? pick('zh-CN') ?? available?.[0] ?? 'zh-CN';
}

/** Reads the browser's ordered language list, including older clients with only one language. */
export function browserLanguages(): readonly string[] {
  const browser = globalThis.navigator;
  return browser?.languages?.length ? browser.languages : browser?.language ? [browser.language] : [];
}
