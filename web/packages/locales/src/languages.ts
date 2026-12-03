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
