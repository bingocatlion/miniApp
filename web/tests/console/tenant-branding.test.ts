import { expect, it, vi } from 'vitest';
import { useBrandingStore } from '@/store/modules/branding';
import { contrastRatio, readableBrandText } from '@/store/modules/branding/contrast';
import { useAppStore } from '@/store/modules/app';
import { useThemeStore } from '@/store/modules/theme';
import { useConsoleHarness } from './harness';

useConsoleHarness();

it('uses the public branding response to set the title, primary color, logo and allowed languages', async () => {
  const branding = useBrandingStore();
  const load = vi.fn().mockResolvedValue({ code: 0, data: {
    tenant_ref: 'mp_tnt_fixture', name: 'Acme', primary_color: '#0a7cff', logo_url: '/acme.png',
    locales: ['ja-JP', 'en-US'], auth_issuer: 'https://identity.acme.invalid'
  } });

  await branding.bootstrapBranding('console.acme.invalid', load);
  expect(load).toHaveBeenCalledExactlyOnceWith('console.acme.invalid');
  expect(branding).toMatchObject({ status: 'loaded', name: 'Acme', primaryColor: '#0a7cff', locales: ['ja-JP', 'en-US'] });
  expect(document.title).toBe('Acme');
  expect(document.querySelector('link[rel="icon"]')?.getAttribute('href')).toBe(branding.logoUrl);
  expect(branding.logoUrl).toContain('/acme.png');
});

it('retains the exact brand primary and chooses readable text for each primary button state', async () => {
  const branding = useBrandingStore();
  const theme = useThemeStore();
  await branding.bootstrapBranding('console.acme.invalid', async () => ({ code: 0, data: {
    name: 'Acme', primary_color: '#fb0', locales: ['ja-JP', 'en-US']
  } }));
  const common = theme.naiveTheme.common;
  const button = theme.naiveTheme.Button;
  expect(common?.primaryColor).toBe('#ffbb00');
  expect(button?.textColorPrimary).toBe('#000000');
  expect(contrastRatio(button!.textColorHoverPrimary!, common!.primaryColorHover!)).toBeGreaterThanOrEqual(4.5);
  expect(contrastRatio(button!.textColorPressedPrimary!, common!.primaryColorPressed!)).toBeGreaterThanOrEqual(4.5);
  expect(readableBrandText('#ffffff', '#000000')).toBe('#ffffff');
  expect(readableBrandText('#ffbb00', '#ffffff')).toBe('#000000');

  const app = useAppStore();
  app.applyRouteLocale('zh-CN');
  expect(app.localeOptions.map(option => option.key)).toEqual(['en-US', 'ja-JP']);
  expect(app.locale).not.toBe('zh-CN');
});

it('falls back after three failed brand reads but treats an unbound domain as definitive', async () => {
  const branding = useBrandingStore();
  const load = vi.fn().mockRejectedValue(new Error('timed out'));
  await branding.bootstrapBranding('console.acme.invalid', load);
  expect(load).toHaveBeenCalledTimes(3);
  expect(branding.status).toBe('unavailable');
  expect(branding.name).toBe(import.meta.env.VITE_APP_TITLE);

  const unbound = vi.fn().mockResolvedValue({ code: 1300 });
  await branding.bootstrapBranding('unbound.invalid', unbound);
  expect(unbound).toHaveBeenCalledOnce();
  expect(branding.status).toBe('unbound');
});
