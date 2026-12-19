import { nextTick } from 'vue';
import { expect, it, vi } from 'vitest';
import { $t, setLocale, translateError } from '@/locales';
import { fetchGetUserInfo } from '@/service/api';
import { fetchLocaleOverrides } from '@/service/api/i18n';
import { useAuthStore } from '@/store/modules/auth';
import { localStg } from '@/utils/storage';
import { PERM } from '../../packages/shared/src';
import { useConsoleHarness } from './harness';

vi.mock('@/service/api/i18n', () => ({ fetchLocaleOverrides: vi.fn() }));

useConsoleHarness();

const staff = {
  user_ref: 'usr_tenant_staff', username: 'Tenant Auditor', roles: ['tenant_auditor'],
  buttons: [PERM.tenant.i18nOverrides.list], home_path: '/', locale: 'en-US', orgs: [], i18n_override_etag: 'current-etag'
};

it('loads current tenant display overrides after profile hydration and preserves platform error text', async () => {
  localStg.set('token', 'tenant-access');
  vi.mocked(fetchGetUserInfo).mockResolvedValue({ data: staff, error: null });
  vi.mocked(fetchLocaleOverrides).mockResolvedValue({ data: {
    locale: 'en-US', etag: staff.i18n_override_etag, messages: {
      'page.login.common.signIn': 'Tenant sign-in',
      'labels.version_state.dev': 'Being prepared',
      'error.general': 'Unexpected tenant text'
    }
  }, error: null });

  const auth = useAuthStore();
  await auth.initUserInfo();
  await nextTick();
  expect(fetchLocaleOverrides).toHaveBeenCalledWith('en-US', expect.any(AbortSignal));
  await vi.waitFor(() => expect($t('page.login.common.signIn')).toBe('Tenant sign-in'));
  expect($t('labels.version_state.dev')).toBe('Being prepared');
  expect(translateError('error.general')).toBe('The operation could not be completed. Try again later.');
});

it('reuses cached translations when the account, locale and profile ETag match', async () => {
  localStg.set('token', 'tenant-access');
  localStg.set('localeOverrides', { actor: staff.user_ref, locales: {
    'en-US': { locale: 'en-US', etag: staff.i18n_override_etag, messages: { 'page.login.common.signIn': 'Cached sign-in' } }
  } });
  vi.mocked(fetchGetUserInfo).mockResolvedValue({ data: staff, error: null });

  await useAuthStore().initUserInfo();
  await nextTick();
  expect($t('page.login.common.signIn')).toBe('Cached sign-in');
  expect(fetchLocaleOverrides).not.toHaveBeenCalled();
});

it('does not apply a former staff account’s cache or query without a current grant', async () => {
  localStg.set('token', 'tenant-access');
  localStg.set('localeOverrides', { actor: 'usr_former_staff', locales: {
    'en-US': { locale: 'en-US', etag: staff.i18n_override_etag, messages: { 'page.login.common.signIn': 'Former tenant sign-in' } }
  } });
  vi.mocked(fetchGetUserInfo).mockResolvedValueOnce({ data: { ...staff, buttons: [] }, error: null });
  vi.mocked(fetchGetUserInfo).mockResolvedValueOnce({ data: staff, error: null });
  vi.mocked(fetchLocaleOverrides).mockResolvedValue({ data: null, error: {
    code: 1003, errorKey: 'error.service.unavailable', state: 'retryable'
  } });

  const auth = useAuthStore();
  await auth.initUserInfo();
  await nextTick();
  expect(fetchLocaleOverrides).not.toHaveBeenCalled();
  expect($t('page.login.common.signIn')).toBe('Sign in');

  await auth.refreshUser();
  await nextTick();
  expect(fetchLocaleOverrides).toHaveBeenCalledOnce();
  expect($t('page.login.common.signIn')).toBe('Sign in');
});

it('replaces the prior overlay on an ETag change and keeps the ETag from the data response', async () => {
  localStg.set('token', 'tenant-access');
  vi.mocked(fetchGetUserInfo).mockResolvedValueOnce({ data: staff, error: null }).mockResolvedValueOnce({
    data: { ...staff, i18n_override_etag: 'second-etag' }, error: null
  });
  vi.mocked(fetchLocaleOverrides).mockResolvedValueOnce({ data: {
    locale: 'en-US', etag: staff.i18n_override_etag, messages: { 'page.login.common.signIn': 'Tenant sign-in' }
  }, error: null }).mockResolvedValueOnce({ data: {
    locale: 'en-US', etag: 'etag-at-read', messages: {}
  }, error: null });

  const auth = useAuthStore();
  await auth.initUserInfo();
  await vi.waitFor(() => expect($t('page.login.common.signIn')).toBe('Tenant sign-in'));
  await auth.refreshUser();
  await vi.waitFor(() => expect(localStg.get('localeOverrides')?.locales['en-US']?.etag).toBe('etag-at-read'));
  expect(fetchLocaleOverrides).toHaveBeenCalledTimes(2);
  expect($t('page.login.common.signIn')).toBe('Sign in');
});

it('cancels a pending locale read and clears the active overlay when the staff session ends', async () => {
  localStg.set('token', 'tenant-access');
  vi.mocked(fetchGetUserInfo).mockResolvedValue({ data: staff, error: null });
  const previous = Promise.withResolvers<Awaited<ReturnType<typeof fetchLocaleOverrides>>>();
  vi.mocked(fetchLocaleOverrides).mockReturnValueOnce(previous.promise).mockResolvedValueOnce({ data: {
    locale: 'ja-JP', etag: staff.i18n_override_etag, messages: { 'page.login.common.signIn': 'テナントにログイン' }
  }, error: null });

  const auth = useAuthStore();
  await auth.initUserInfo();
  const signal = vi.mocked(fetchLocaleOverrides).mock.calls[0][1];
  setLocale('ja-JP');
  await vi.waitFor(() => expect($t('page.login.common.signIn')).toBe('テナントにログイン'));
  expect(signal.aborted).toBe(true);
  previous.resolve({ data: { locale: 'en-US', etag: staff.i18n_override_etag, messages: {
    'page.login.common.signIn': 'Late response from previous language'
  } }, error: null });
  await nextTick();
  expect(localStg.get('localeOverrides')?.locales['en-US']).toBeUndefined();

  await auth.resetStore();
  setLocale('ja-JP');
  await nextTick();
  expect($t('page.login.common.signIn')).toBe('ログイン');
});
