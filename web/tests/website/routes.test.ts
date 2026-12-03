import { expect, it } from 'vitest';
import { createApp, h, nextTick } from 'vue';
import { RouterView } from 'vue-router';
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

it('renders the same public route and title in Japanese and English', async () => {
  const element = document.createElement('div');
  const app = createApp({ render: () => h(RouterView) });
  app.use(router);
  app.mount(element);
  try {
    await router.push('/pricing?lang=ja-JP');
    await nextTick();
    expect(element.querySelector('h1')?.textContent).toBe('プランと料金');
    expect(document.title).toContain('プランと料金');
    expect(document.documentElement.lang).toBe('ja-JP');

    await router.push('/pricing?lang=en-US');
    await nextTick();
    expect(element.querySelector('h1')?.textContent).toBe('Plans and pricing');
    expect(document.documentElement.lang).toBe('en-US');
  } finally {
    app.unmount();
    await router.push('/');
  }
});
