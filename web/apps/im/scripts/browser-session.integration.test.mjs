import assert from 'node:assert/strict';
import { test } from 'node:test';
import { withLocalBrowserRuntime } from './local-browser-fixture.mjs';
import { startLocalGatewayRuntime } from './local-gateway-runtime.mjs';

test('should_show_connected_only_after_real_wire2_and_close_the_socket_on_logout', { timeout: 120_000 }, async () => {
  await withLocalBrowserRuntime(async ({ browser, webOrigin, runtime }) => {
    const page = await browser.newPage();
    const sockets = [];
    page.on('websocket', (socket) => {
      if (new URL(socket.url()).pathname === '/ws/integrated') sockets.push(socket);
    });
    await page.goto(webOrigin);
    await page.getByLabel('账号').fill(runtime.receipt.users[0].login_id);
    await page.getByLabel('密码').fill(runtime.receipt.users[0].password);
    await page.getByRole('button', { name: '登录' }).click();
    await page.getByText('已连接', { exact: true }).waitFor({ timeout: 15_000 });
    assert.equal(sockets.length, 1);
    const closed = sockets[0].waitForEvent('close');
    await page.getByRole('button', { name: '退出登录' }).click();
    await closed;
    await page.getByRole('heading', { name: '登录消息' }).waitFor();
    assert.equal(await page.getByText('尚未连接', { exact: true }).count(), 1);
    await page.reload();
    await page.getByRole('heading', { name: '登录消息' }).waitFor();
    assert.equal(await page.getByText('已连接', { exact: true }).count(), 0);
  }, { setupRuntime: startLocalGatewayRuntime });
});
