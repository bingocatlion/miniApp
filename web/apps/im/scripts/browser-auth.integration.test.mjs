import assert from 'node:assert/strict';
import { test } from 'node:test';
import { withLocalBrowserRuntime } from './local-browser-fixture.mjs';

test('should_log_three_isolated_browsers_into_real_native_auth_through_the_same_origin_host', { timeout: 120_000 }, async () => {
  await withLocalBrowserRuntime(async ({ browser, webOrigin, runtime }) => {
    for (const user of runtime.receipt.users) {
      const context = await browser.newContext();
      try {
        const page = await context.newPage();
        const requests = [];
        page.on('response', (response) => {
          const url = new URL(response.url());
          if (url.pathname.startsWith('/api/im-auth/')) requests.push(`${url.pathname}: ${response.status()}`);
        });
        await page.goto(webOrigin);
        await page.getByLabel('账号').fill(user.login_id);
        await page.getByLabel('密码').fill(user.password);
        await page.getByRole('button', { name: '登录' }).click();
        await Promise.race([
          page.getByRole('heading', { name: '账号已验证' }).waitFor(),
          page.getByRole('alert').waitFor().then(async () => {
            throw new Error(`Browser login rejected: ${await page.getByRole('alert').textContent()} (${requests.join(', ')})`);
          }),
        ]);
        assert.equal(await page.getByText(`用户：${user.user_ref}`).count(), 1);
        await page.getByRole('button', { name: '退出登录' }).click();
        await page.getByRole('heading', { name: '登录消息' }).waitFor();
      } finally { await context.close(); }
    }
  });
});
