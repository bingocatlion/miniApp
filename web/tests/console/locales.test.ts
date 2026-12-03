import { readFileSync } from 'node:fs';
import { URL as FileUrl } from 'node:url';
import { expect, it } from 'vitest';
import { $t, getLocale, setLocale, translateError } from '@/locales';
import messages from '@/locales/locale';
import { naiveDateLocales, naiveLocales } from '@/locales/naive';
import { resolveWebLocale } from '../../packages/locales/src/languages';

/** Recursively records every translated leaf, including copies defined in nested namespaces. */
function messageKeys(tree: Record<string, unknown>, path = ''): string[] {
  return Object.entries(tree).flatMap(([key, value]) => {
    const name = `${path}${key}`;
    return typeof value === 'object' && value !== null
      ? messageKeys(value as Record<string, unknown>, `${name}.`)
      : [name];
  }).sort();
}

it('ships the same console message keys and valid component locales in all three languages', () => {
  expect(Object.keys(messages).sort()).toEqual(['en-US', 'ja-JP', 'zh-CN']);
  for (const [locale, words] of Object.entries(messages)) {
    expect(messageKeys(words)).toEqual(messageKeys(messages['zh-CN']));
    expect(naiveLocales[locale as keyof typeof naiveLocales]).toBeDefined();
    expect(naiveDateLocales[locale as keyof typeof naiveDateLocales]).toBeDefined();
  }
});

it('translates every server error and every documented local SDK error', () => {
  const dictionary = JSON.parse(readFileSync(new FileUrl('../../../docs/contracts/error-codes.json', import.meta.url), 'utf8')) as {
    codes: { i18n_key: string }[];
  };
  const sdk = readFileSync(new FileUrl('../../../docs/detailed-design/sdk/mp-sdk-core.md', import.meta.url), 'utf8');
  const keys = [
    ...dictionary.codes.map(code => code.i18n_key).filter(key => key?.startsWith('error.')),
    ...[...sdk.matchAll(/^\| 90\d\d \| [^|]+ \| `(sdk\.[^`]+)`/gm)].map(([, key]) => key)
  ];
  expect(keys.length).toBeGreaterThan(80);
  for (const words of Object.values(messages)) {
    expect(messageKeys(words)).toEqual(expect.arrayContaining(keys));
  }
});

it('includes a localized permission label for every catalog method', () => {
  const catalog = JSON.parse(readFileSync(new FileUrl('../../../docs/contracts/catalog.json', import.meta.url), 'utf8')) as {
    methods: { id: string }[];
  };
  const keys = catalog.methods.map(method => `perm.${method.id}`);
  for (const words of Object.values(messages)) {
    expect(messageKeys(words)).toEqual(expect.arrayContaining(keys));
  }
  expect(messages['ja-JP']).toHaveProperty(['labels', 'version_state', 'tenant_review'], 'テナント審査中');
});

it('uses the active language for the displayed error key and handles unknown keys safely', () => {
  const previous = getLocale();
  try {
    setLocale('ja-JP');
    expect(translateError('error.tenant.quota_exceeded')).toBe('テナントの利用上限を超えました。');
    expect(translateError('__proto__')).toBe('操作を完了できませんでした。時間を置いて再試行してください。');
    expect($t('perm.admin.signing_keys.rotate')).toBe('ローテーション · 署名鍵');
    expect($t('labels.version_state.tenant_review')).toBe('テナント審査中');
    expect(document.documentElement.lang).toBe('ja-JP');
  } finally {
    setLocale(previous);
  }
});

it('orders URL, profile, browser preferences and tenant default before the platform fallback', () => {
  const englishBrowser = ['fr-CA', 'en-GB'];
  expect(resolveWebLocale({ query: ' JA-jp ', profile: 'zh-CN', browser: englishBrowser })).toBe('ja-JP');
  expect(resolveWebLocale({ query: 'fr-FR', profile: 'zh-Hant', browser: englishBrowser })).toBe('zh-CN');
  expect(resolveWebLocale({ browser: englishBrowser, tenantDefault: 'ja-JP' })).toBe('en-US');
  expect(resolveWebLocale({ browser: ['fr-CA'], tenantDefault: 'ja' })).toBe('ja-JP');
  expect(resolveWebLocale({ query: ['en-US', 'ja-JP'], profile: 'de-DE', browser: ['*'] })).toBe('zh-CN');
});
