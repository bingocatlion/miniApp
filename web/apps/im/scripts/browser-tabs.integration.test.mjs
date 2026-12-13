import assert from 'node:assert/strict';
import { test } from 'node:test';
import { withLocalBrowserRuntime } from './local-browser-fixture.mjs';
import { startLocalGatewayRuntime } from './local-gateway-runtime.mjs';

/** Completes the native form using only the visible browser entry. */
async function submit(page, user) {
  await page.getByLabel('账号', { exact: true }).fill(user.login_id);
  await page.getByLabel('密码', { exact: true }).fill(user.password);
  await page.getByRole('button', { name: '登录', exact: true }).click();
}

test('should_keep_one_active_device_session_across_tabs_and_allow_login_after_the_owner_logs_out', { timeout: 120_000 }, async () => {
  await withLocalBrowserRuntime(async ({ browser, webOrigin, runtime }) => {
    const context = await browser.newContext();
    try {
      const first = await context.newPage();
      await first.goto(webOrigin);
      await submit(first, runtime.receipt.users[0]);
      await first.getByText('已连接', { exact: true }).waitFor();
      const second = await context.newPage();
      const registrations = [], sockets = [];
      second.on('request', (request) => {
        if (new URL(request.url()).pathname === '/api/im-auth/devices') registrations.push({ method: request.method(), resource: request.resourceType() });
      });
      second.on('websocket', (socket) => { if (new URL(socket.url()).pathname === '/ws/integrated') sockets.push(socket); });
      await second.goto(webOrigin);
      // when: the same persistent device is already owned by another live tab.
      await submit(second, runtime.receipt.users[0]);
      await second.getByRole('alert').getByText('消息已在同一浏览器的其他标签页打开，请先在该页面退出。', { exact: true }).waitFor();
      // then: no second Auth mutation or socket is created, and the first tab stays usable.
      assert.equal(registrations.length, 0, JSON.stringify(registrations));
      assert.equal(sockets.length, 0, JSON.stringify(sockets.map((socket) => new URL(socket.url()).pathname)));
      assert.equal(await first.getByRole('log', { name: '聊天记录' }).count(), 1);
      assert.equal(await second.getByLabel('密码', { exact: true }).inputValue(), '');
      await first.getByRole('button', { name: '退出登录', exact: true }).click();
      await first.getByRole('heading', { name: '登录消息' }).waitFor();
      await submit(second, runtime.receipt.users[0]);
      await second.getByText('已连接', { exact: true }).waitFor();
      assert.equal(registrations.length, 1);
      assert.equal(sockets.length, 1);
    } finally { await context.close(); }
  }, { setupRuntime: startLocalGatewayRuntime });
});

test('should_release_device_ownership_after_a_failed_native_login_so_another_tab_can_authenticate', { timeout: 120_000 }, async () => {
  await withLocalBrowserRuntime(async ({ browser, webOrigin, runtime }) => {
    const context = await browser.newContext();
    try {
      const first = await context.newPage();
      const registrations = [], sockets = [];
      first.on('request', (request) => { if (new URL(request.url()).pathname === '/api/im-auth/devices') registrations.push(request.method()); });
      first.on('websocket', (socket) => { if (new URL(socket.url()).pathname === '/ws/integrated') sockets.push(socket); });
      await first.goto(webOrigin);
      await submit(first, { ...runtime.receipt.users[0], password: 'incorrect-local-fixture-password' });
      await first.getByRole('alert').waitFor();
      assert.equal(registrations.length, 1);
      assert.equal(sockets.length, 0);
      assert.equal(await first.getByLabel('密码', { exact: true }).inputValue(), '');
      // when: a different tab submits the correct native password on the same persistent device.
      const second = await context.newPage();
      await second.goto(webOrigin); await submit(second, runtime.receipt.users[0]);
      await second.getByText('已连接', { exact: true }).waitFor();
      // then: the failed attempt has released ownership; the successful tab now owns it.
      await submit(first, runtime.receipt.users[0]);
      await first.getByRole('alert').getByText('消息已在同一浏览器的其他标签页打开，请先在该页面退出。', { exact: true }).waitFor();
      assert.equal(registrations.length, 1);
      assert.equal(sockets.length, 0);
    } finally { await context.close(); }
  }, { setupRuntime: startLocalGatewayRuntime });
});

test('should_release_device_ownership_when_the_active_page_closes_and_recover_the_same_account_in_another_tab', { timeout: 120_000 }, async () => {
  await withLocalBrowserRuntime(async ({ browser, webOrigin, runtime }) => {
    const context = await browser.newContext();
    try {
      const first = await context.newPage();
      const firstSockets = [];
      first.on('websocket', (socket) => { if (new URL(socket.url()).pathname === '/ws/integrated') firstSockets.push(socket); });
      await first.goto(webOrigin); await submit(first, runtime.receipt.users[0]);
      await first.getByText('已连接', { exact: true }).waitFor();
      await first.waitForFunction(() => /^[a-z0-9]{16}$/.test(document.querySelector('.public-username-label input')?.value ?? ''));
      const username = await first.getByLabel('我的用户名', { exact: true }).inputValue();
      const second = await context.newPage();
      await second.goto(webOrigin); await submit(second, runtime.receipt.users[0]);
      await second.getByRole('alert').getByText('消息已在同一浏览器的其他标签页打开，请先在该页面退出。', { exact: true }).waitFor();
      assert.equal(firstSockets.length, 1);
      // when: the owner disappears without running an application logout callback.
      await first.close();
      assert.equal(first.isClosed(), true);
      await submit(second, runtime.receipt.users[0]);
      // then: browser lock teardown permits a fresh connection with the persisted device/account.
      await second.getByText('已连接', { exact: true }).waitFor();
      await second.waitForFunction(() => /^[a-z0-9]{16}$/.test(document.querySelector('.public-username-label input')?.value ?? ''));
      assert.equal(await second.getByLabel('我的用户名', { exact: true }).inputValue(), username);
    } finally { await context.close(); }
  }, { setupRuntime: startLocalGatewayRuntime });
});
