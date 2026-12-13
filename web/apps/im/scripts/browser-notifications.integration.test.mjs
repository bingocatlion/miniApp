import assert from 'node:assert/strict';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';
import { login, openPeer, ownUsername, signIn, startFullWidthGateway } from './browser-dm-fixture.mjs';
import { withLocalBrowserRuntime } from './local-browser-fixture.mjs';

/** Records browser-owned notification objects without replacing the underlying Notifications API. */
async function observeNotifications(page, origin) {
  await page.context().grantPermissions(['notifications'], { origin });
  await page.evaluate(() => {
    const native = window.Notification;
    window.observedImNotifications = [];
    window.imVisibility = 'visible';
    // Headless Chromium reports every automated tab as visible on this runner.
    Object.defineProperty(document, 'visibilityState', { get: () => window.imVisibility, configurable: true });
    window.Notification = new Proxy(native, {
      construct(target, args) {
        const notification = Reflect.construct(target, args);
        const record = { notification, shown: false, failed: false, closed: false };
        notification.addEventListener('show', () => { record.shown = true; });
        notification.addEventListener('error', () => { record.failed = true; });
        notification.addEventListener('close', () => { record.closed = true; });
        window.observedImNotifications.push(record);
        return notification;
      },
      get(target, key) {
        const value = Reflect.get(target, key);
        return typeof value === 'function' ? value.bind(target) : value;
      },
    });
  });
}

/** Drives the visibility boundary independently from actual permission, transport and notification display. */
async function setVisibility(page, value) {
  await page.evaluate((state) => {
    window.imVisibility = state;
    document.dispatchEvent(new Event('visibilitychange'));
  }, value);
}

/** Sends committed text through the normal browser composer and live Wire2 SDK. */
async function send(page, text) {
  const input = page.getByLabel('消息', { exact: true });
  await input.fill(text);
  await input.press('Enter');
  await page.waitForFunction(() => document.querySelector('#message-draft')?.value === '');
}

test('should open the exact older Wire2 message from a real private notification and disarm it on account change', { timeout: 180_000 }, async (t) => {
  await withLocalBrowserRuntime(async ({ browser, webOrigin, runtime }) => {
    const [aliceUser, bobUser, carolUser] = runtime.receipt.users;
    const bob = await login(browser, webOrigin, bobUser, (page) => observeNotifications(page, webOrigin));
    const alice = await login(browser, webOrigin, aliceUser);
    try {
      await openPeer(alice.page, await ownUsername(bob.page), 'bob');
      const row = bob.page.getByRole('navigation', { name: '会话列表' }).getByRole('button', { name: /alice/ });
      await setVisibility(bob.page, 'hidden');
      await send(alice.page, '后台未开启通知');
      await row.getByLabel('1 条未读').waitFor();
      assert.equal(await bob.page.evaluate(() => window.observedImNotifications.length), 0);

      await setVisibility(bob.page, 'visible');
      assert.equal(await bob.page.evaluate(() => Notification.permission), 'granted');
      await bob.page.getByRole('button', { name: '开启消息通知' }).click();
      await bob.page.getByRole('button', { name: '关闭消息通知' }).waitFor();
      await send(alice.page, '前台消息不打扰');
      await row.getByLabel('2 条未读').waitFor();
      assert.equal(await bob.page.evaluate(() => window.observedImNotifications.length), 0);

      await setVisibility(bob.page, 'hidden');
      await send(alice.page, '后台私聊全文仅聊天内可见');
      await bob.page.waitForFunction(() => window.observedImNotifications.length === 1);
      await bob.page.waitForFunction(() => window.observedImNotifications[0].shown || window.observedImNotifications[0].failed);
      const alert = await bob.page.evaluate(() => {
        const { notification, shown, failed } = window.observedImNotifications[0];
        return { title: notification.title, body: notification.body, data: notification.data, shown, failed };
      });
      assert.deepEqual(alert, { title: '你有一条新消息', body: '', data: null, shown: true, failed: false });
      // Retain the original notification while newer incoming messages exceed one history page.
      await setVisibility(bob.page, 'visible');
      for (let index = 1; index <= 51; index += 1) await send(alice.page, `通知之后的私聊 ${index}`);
      await row.getByLabel('54 条未读').waitFor();
      assert.equal(await bob.page.evaluate(() => window.observedImNotifications.length), 1);
      const history = bob.page.getByRole('log', { name: '聊天记录' });
      const message = history.getByText('后台私聊全文仅聊天内可见', { exact: true });
      assert.equal(await bob.page.getByRole('heading', { name: '你的消息', exact: true }).isVisible(), true);
      assert.equal(await message.count(), 0);
      await bob.page.evaluate(() => window.observedImNotifications[0].notification.dispatchEvent(new Event('click', { cancelable: true })));
      await message.waitFor();
      const sequence = await message.evaluate((element) => element.closest('[data-message-sequence]').dataset.messageSequence);
      assert.ok(BigInt(sequence) > 2n ** 53n);
      await bob.page.waitForFunction((sequence) => document.activeElement?.dataset.messageSequence === sequence, sequence);
      await row.getByLabel('54 条未读').waitFor();
      await bob.page.waitForFunction(() => window.observedImNotifications[0].closed);
      await bob.page.getByRole('button', { name: '返回最新' }).click();
      await history.getByText('通知之后的私聊 51', { exact: true }).waitFor();
      assert.equal(await message.count(), 0);

      await setVisibility(bob.page, 'hidden');
      await send(alice.page, '退出后作废的私聊通知');
      await bob.page.waitForFunction(() => window.observedImNotifications[1]?.shown);
      await bob.page.bringToFront();
      await setVisibility(bob.page, 'visible');
      await bob.page.getByRole('button', { name: '退出登录' }).click();
      await bob.page.getByRole('heading', { name: '登录消息' }).waitFor();
      await bob.page.waitForFunction(() => window.observedImNotifications[1].closed);
      await signIn(bob.page, carolUser);
      await bob.page.getByRole('button', { name: '开启消息通知' }).waitFor();
      await bob.page.evaluate(() => window.observedImNotifications[1].notification.dispatchEvent(new Event('click', { cancelable: true })));
      assert.equal(await bob.page.getByRole('heading', { name: '你的消息', exact: true }).isVisible(), true);
      assert.equal(await history.getByText('退出后作废的私聊通知', { exact: true }).count(), 0);
      assert.equal(await bob.page.evaluate(() => window.observedImNotifications.length), 2);
      t.diagnostic(JSON.stringify({ notification: { shown: true, pageVisibilityEmulated: true, clickEventDispatched: true,
        browserPermission: 'granted', preOptInSuppressed: true, visiblePageSuppressed: true, privateContentExcluded: true,
        fullWidthSequence: sequence, newerMessages: 51, exactFocus: true, unreadPreserved: true, pendingNoticeDisarmed: true,
        newAccountOptInIsolated: true } }));
    } finally {
      await alice.context.close();
      await bob.context.close();
    }
  }, { staticWebDirectory: fileURLToPath(new URL('../dist', import.meta.url)),
    setupRuntime: (options) => startFullWidthGateway(options, 9007199254741001n) });
});
