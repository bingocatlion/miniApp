import assert from 'node:assert/strict';
import { test } from 'node:test';
import { withLocalBrowserRuntime } from './local-browser-fixture.mjs';
import { newLoopbackGatewayContext } from './browser-test-engine.mjs';
import { startMailGatewayRuntime } from './local-mail-fixture.mjs';

const browserEngine = process.env.MP_BROWSER_ENGINE ?? 'chromium';

test('should sign in directly with a delivered email code and no password', { timeout: 120_000 }, async (t) => {
  await withLocalBrowserRuntime(async ({ browser, webOrigin, runtime, additional }) => {
    const context = await newLoopbackGatewayContext(browser, webOrigin, additional.origin);
    try {
      const user = runtime.receipt.users[0];
      const page = await context.newPage();
      await page.setViewportSize({ width: 390, height: 844 });
      const issued = [];
      page.on('request', (request) => {
        if (new URL(request.url()).pathname === '/api/im-auth/sessions') issued.push(request);
      });
      await page.goto(webOrigin);
      await page.getByRole('button', { name: '使用邮箱验证码', exact: true }).click();
      await page.getByLabel('邮箱', { exact: true }).fill(user.login_id);
      const sending = page.waitForResponse((response) => new URL(response.url()).pathname === '/api/im-auth/sessions/native-otp');
      await page.getByRole('button', { name: '获取验证码', exact: true }).click();
      const request = await sending;
      assert.equal(request.status(), 200);
      const requestBody = request.request().postDataJSON();
      assert.equal(requestBody.purpose, 'login');
      const code = await additional.codeFor(user.login_id);
      const field = page.getByLabel('验证码', { exact: true });
      await field.fill(code);
      const confirming = page.waitForResponse((response) => new URL(response.url()).pathname === '/api/im-auth/sessions/native-login');
      await page.getByRole('button', { name: '验证并登录', exact: true }).click();
      const result = await confirming;
      assert.equal(result.status(), 200);
      const confirmation = result.request().postDataJSON();
      assert.ok(requestBody.deviceSession && confirmation.deviceSession === requestBody.deviceSession, 'verification reuses the proven session');
      assert.equal(Object.hasOwn(confirmation, 'password'), false);
      assert.equal(issued.length, 1);
      await page.getByText('已连接', { exact: true }).waitFor();
      assert.match(user.user_ref, /^[A-Za-z0-9_]+$/);
      const username = await additional.sql(`SELECT username FROM mp_auth.mp_user WHERE user_ref = '${user.user_ref}'`);
      await page.waitForFunction((expected) => document.querySelector('.public-username-label input')?.value === expected, username);
      assert.equal(await additional.sql("SELECT state || ':' || (params ? 'code')::text FROM mp_notify.mail_queue WHERE template='native_login_otp'"), 'sent:false');
      t.diagnostic(JSON.stringify({ browserEngine, directOtp: true, smtpDelivered: true, queueScrubbed: true,
        proofReused: true, sameAccountConnected: true }));
    } finally { await context.close(); }
  }, { browserEngine, setupRuntime: startMailGatewayRuntime });
});

test('should_keep_the_proven_device_and_connect_to_wire2_after_five_bad_passwords_and_email_otp', { timeout: 120_000 }, async (t) => {
  await withLocalBrowserRuntime(async ({ browser, webOrigin, runtime, additional }) => {
    const context = await newLoopbackGatewayContext(browser, webOrigin, additional.origin);
    const { sql, codeFor } = additional;
    try {
      const user = runtime.receipt.users[0];
      const page = await context.newPage();
      await page.setViewportSize({ width: 390, height: 844 });
      const issued = [];
      let challengedSession;
      await page.goto(webOrigin);
      page.on('request', (request) => {
        if (new URL(request.url()).pathname === '/api/im-auth/sessions') issued.push(request);
      });

      for (let failure = 0; failure < 5; failure += 1) {
        const reply = await submitPassword(page, user.login_id, 'invalid-local-password');
        assert.equal(reply.status(), 401);
        await page.getByRole('alert').waitFor();
      }
      const challenged = await submitPassword(page, user.login_id, user.password);
      assert.equal(challenged.status(), 401);
      assert.equal((await challenged.json()).code, 1104);
      challengedSession = challenged.request().postDataJSON().deviceSession;
      assert.ok(challengedSession, 'password challenge has a proven session');
      await page.getByRole('heading', { name: '验证码登录' }).waitFor();
      assert.equal(await page.getByLabel('邮箱', { exact: true }).inputValue(), user.login_id);
      assert.equal(await page.getByRole('log', { name: '聊天记录' }).count(), 0);

      const requested = page.waitForResponse((response) => new URL(response.url()).pathname === '/api/im-auth/sessions/native-otp');
      await page.getByRole('button', { name: '获取验证码', exact: true }).click();
      const receipt = await requested;
      assert.equal(receipt.status(), 200);
      const request = receipt.request().postDataJSON();
      assert.ok(request.deviceSession === challengedSession, 'OTP request reuses the password challenge device credential');
      assert.equal(request.purpose, 'login');
      const code = await codeFor(user.login_id);
      await page.getByLabel('验证码', { exact: true }).fill(code);
      const confirmation = page.waitForResponse((response) => new URL(response.url()).pathname === '/api/im-auth/sessions/native-login');
      await page.getByRole('button', { name: '验证并登录', exact: true }).click();
      const verified = await confirmation;
      assert.equal(verified.status(), 200);
      assert.ok(verified.request().postDataJSON().deviceSession === challengedSession, 'verification reuses the OTP request session');
      assert.equal(issued.length, 6, 'switching to OTP does not issue another device session');
      await page.getByText('已连接', { exact: true }).waitFor();
      assert.match(user.user_ref, /^[A-Za-z0-9_]+$/);
      const username = await sql(`SELECT username FROM mp_auth.mp_user WHERE user_ref = '${user.user_ref}'`);
      assert.match(username, /^[a-z0-9]{16}$/);
      await page.waitForFunction((expected) => document.querySelector('.public-username-label input')?.value === expected, username);
      assert.equal(await sql("SELECT failures FROM mp_auth.sign_in_throttle WHERE failures <> 0"), '');
      assert.equal(await sql("SELECT state || ':' || (params ? 'code')::text FROM mp_notify.mail_queue WHERE template='native_login_otp'"), 'sent:false');
      t.diagnostic(JSON.stringify({ browserEngine, passwordChallenge: true, smtpDelivered: true,
        proofReused: true, throttleCleared: true, queueScrubbed: true, sameAccountConnected: true }));
    } finally {
      await context.close();
    }
  }, { browserEngine, setupRuntime: startMailGatewayRuntime });
});

/** Submits a password through the UI and pairs the response to the corresponding Auth request. */
async function submitPassword(page, loginId, password) {
  const statuses = [];
  const observe = (response) => {
    const pathname = new URL(response.url()).pathname;
    if (pathname.startsWith('/api/im-auth/')) statuses.push(`${response.status()} ${pathname}`);
  };
  page.on('response', observe);
  try {
    const button = page.getByRole('button', { name: '登录', exact: true });
    await button.waitFor();
    await page.getByLabel('账号', { exact: true }).fill(loginId);
    const field = page.getByLabel('密码', { exact: true });
    await field.fill(password);
    const [response] = await Promise.all([
      page.waitForResponse((entry) => new URL(entry.url()).pathname === '/api/im-auth/sessions/native-login', { timeout: 12_000 }),
      button.click(),
    ]);
    return response;
  } catch (cause) {
    const alerts = await page.getByRole('alert').allTextContents();
    throw new Error(`Password submission recorded [${statuses.join(', ')}], alerts: ${alerts.join(', ')}`, { cause });
  } finally {
    page.off('response', observe);
  }
}
