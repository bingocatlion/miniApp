import assert from 'node:assert/strict';
import { test } from 'node:test';
import { withLocalBrowserRuntime } from './local-browser-fixture.mjs';
import { newLoopbackGatewayContext } from './browser-test-engine.mjs';
import { startMailGatewayRuntime } from './local-mail-fixture.mjs';

test('should_register_with_delivered_mail_and_message_the_assigned_username_from_another_account', { timeout: 120_000 }, async (t) => {
  const email = 'registered-browser@example.test';
  const password = 'test-only-browser-password';
  const browserEngine = process.env.MP_BROWSER_ENGINE ?? 'chromium';
  await withLocalBrowserRuntime(async ({ browser, webOrigin, runtime, additional }) => {
    const device = await newLoopbackGatewayContext(browser, webOrigin, additional.origin);
    const peer = await newLoopbackGatewayContext(browser, webOrigin, additional.origin);
    const { sql, codeFor } = additional;
    try {
      // Given an unused email and the visible login page on a fresh browser device.
      const account = await device.newPage();
      await account.setViewportSize({ width: 390, height: 844 });
      const requests = new Map();
      account.on('request', (request) => {
        const endpoint = new URL(request.url()).pathname;
        requests.set(endpoint, (requests.get(endpoint) ?? 0) + 1);
      });
      await account.goto(webOrigin);
      await account.getByRole('heading', { name: '登录消息' }).waitFor();
      const register = account.getByRole('button', { name: '注册账号', exact: true });
      assert.equal(await register.count(), 1, 'registration entry on the real Web IM login page');
      await register.click();
      await account.getByLabel('邮箱', { exact: true }).fill(email);
      await account.getByRole('button', { name: '获取验证码', exact: true }).click();
      await account.getByLabel('验证码', { exact: true }).waitFor();

      // When a second tab attempts to take the pending device, the first tab keeps its mail flow.
      const competingTab = await device.newPage();
      await competingTab.goto(webOrigin);
      await competingTab.getByLabel('账号', { exact: true }).fill(runtime.receipt.users[0].login_id);
      await competingTab.getByLabel('密码', { exact: true }).fill(runtime.receipt.users[0].password);
      await competingTab.getByRole('button', { name: '登录', exact: true }).click();
      await competingTab.getByRole('alert').getByText('消息已在同一浏览器的其他标签页打开，请先在该页面退出。', { exact: true }).waitFor();
      await competingTab.close();

      const code = await codeFor(email);
      const wrong = code === '111111' ? '000000' : '111111';
      await account.getByLabel('验证码', { exact: true }).fill(wrong);
      await account.getByLabel('设置密码', { exact: true }).fill(password);
      await account.getByRole('button', { name: '完成注册', exact: true }).click();
      await account.getByRole('alert').waitFor();
      assert.equal(await account.getByLabel('设置密码', { exact: true }).inputValue(), '');
      await account.getByLabel('验证码', { exact: true }).fill(code);
      await account.getByLabel('设置密码', { exact: true }).fill(password);
      await account.getByRole('button', { name: '完成注册', exact: true }).click();

      // Then the new account connects to Wire2 and a second account can find its public username.
      await account.getByText('已连接', { exact: true }).waitFor();
      await account.waitForFunction(() => /^[a-z0-9]{16}$/.test(document.querySelector('.public-username-label input')?.value ?? ''));
      const username = await account.getByLabel('我的用户名', { exact: true }).inputValue();
      assert.match(username, /^(?=.*[a-z])(?=.*[0-9])[a-z0-9]{16}$/);
      assert.equal(username, await sql(`SELECT username FROM mp_auth.mp_user WHERE source='native' AND login_id='${email}'`));
      assert.equal(requests.get('/api/im-auth/devices'), 1);
      assert.equal(requests.get('/api/im-auth/sessions'), 1);
      assert.equal(requests.get('/api/im-auth/sessions/native-otp'), 1);
      assert.equal(requests.get('/api/im-auth/sessions/native-register'), 2);
      assert.equal(requests.get('/api/im-auth/sessions/native-login') ?? 0, 0);
      assert.equal(await sql("SELECT to_regclass('mp_auth.ix_mfa_native_otp_subject_recent') IS NOT NULL"), 't');
      assert.equal(await sql(`SELECT state || ':' || (params ? 'code')::text FROM mp_notify.mail_queue
        WHERE to_addr = '${email}' AND template = 'native_registration_otp'`), 'sent:false');

      await account.getByRole('button', { name: '退出登录', exact: true }).click();
      await account.getByRole('heading', { name: '登录消息' }).waitFor();

      const contact = await peer.newPage();
      await contact.goto(webOrigin);
      await contact.getByLabel('账号', { exact: true }).fill(runtime.receipt.users[0].login_id);
      await contact.getByLabel('密码', { exact: true }).fill(runtime.receipt.users[0].password);
      await contact.getByRole('button', { name: '登录', exact: true }).click();
      await contact.getByText('已连接', { exact: true }).waitFor();
      const displayedUsername = `@${username.toUpperCase()}`;
      const filter = contact.getByRole('searchbox', { name: '搜索会话', exact: true });
      await filter.fill(displayedUsername);
      await filter.press('Enter');
      const search = contact.getByRole('searchbox', { name: '搜索用户', exact: true });
      await search.waitFor();
      assert.equal(await search.inputValue(), displayedUsername);
      await contact.getByText(`@${username}`, { exact: true }).click();
      const sentText = '按注册用户名找到新联系人';
      await contact.getByRole('textbox', { name: '消息', exact: true }).fill(sentText);
      await contact.getByRole('button', { name: '发送', exact: true }).click();
      const sent = contact.getByRole('article', { name: '我发送的消息' }).filter({ hasText: sentText });
      await sent.waitFor();

      await account.bringToFront();
      await account.getByLabel('账号', { exact: true }).fill(email);
      await account.getByLabel('密码', { exact: true }).fill(password);
      await account.getByRole('button', { name: '登录', exact: true }).click();
      await account.getByText('已连接', { exact: true }).waitFor();
      await account.waitForFunction((expected) => document.querySelector('.public-username-label input')?.value === expected, username);
      await account.getByRole('navigation', { name: '会话列表' }).getByRole('button', { name: /alice/ }).click();
      await account.getByRole('log', { name: '聊天记录' }).getByText(sentText, { exact: true }).waitFor();
      await sent.getByText('已读', { exact: true }).waitFor();
      t.diagnostic(JSON.stringify({ browserEngine, smtpDelivered: true, queueScrubbed: true, tabLeaseChecked: true,
        usernameLength: username.length, mixedAsciiUsername: true, foundByUsername: true, prefixedUppercaseUsername: true,
        foundWhileSignedOut: true, messageCommittedWhileSignedOut: true, realMessageAndRead: true, sameUsernameAfterRelogin: true }));
    } finally {
      await peer.close();
      await device.close();
    }
  }, { browserEngine, setupRuntime: startMailGatewayRuntime });
});
