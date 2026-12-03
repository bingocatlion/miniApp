import { expect, it } from 'vitest';
import { router } from '@/router';

it('should register every public page as a local constant route', async () => {
  const pages = {
    '/': 'home',
    '/pricing': 'pricing',
    '/apply': 'apply',
    '/announcements': 'announcements',
    '/account/authorizations': 'account_authorizations',
    '/404': '404'
  };

  for (const [path, name] of Object.entries(pages)) {
    await router.push(path);
    expect(router.currentRoute.value.name).toBe(name);
    expect(router.currentRoute.value.meta.constant).toBe(true);
  }

  await router.push('/missing-public-page');
  expect(router.currentRoute.value.meta.title).toBe('页面不存在');
});
