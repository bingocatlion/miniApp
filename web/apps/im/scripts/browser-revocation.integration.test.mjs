import assert from 'node:assert/strict';
import { once } from 'node:events';
import { test } from 'node:test';
import { mkdir } from 'node:fs/promises';
import { fileURLToPath } from 'node:url';
import { openPeer, ownUsername } from './browser-dm-fixture.mjs';
import { checkManagedDeviceLogout, watchGateway } from './browser-managed-device-fixture.mjs';
import { newLoopbackGatewayContext } from './browser-test-engine.mjs';
import { withLocalBrowserRuntime } from './local-browser-fixture.mjs';
import { startLocalGatewayRuntime } from './local-gateway-runtime.mjs';
import { startLocalManagedDeviceGateway } from './local-managed-device-runtime.mjs';

const browserEngine = process.env.MP_BROWSER_ENGINE ?? 'chromium';

/** Waits for an actual close event even if the browser observes a socket error first. */
async function requireClosed(socket) {
  if (!socket.isClosed()) await once(socket, 'close', { signal: AbortSignal.timeout(20_000) });
  assert.equal(socket.isClosed(), true);
}

/** Uses the real native login form; the browser owns all device proof material. */
async function submit(page, user) {
  await page.getByLabel('账号', { exact: true }).fill(user.login_id);
  await page.getByLabel('密码', { exact: true }).fill(user.password);
  await page.getByRole('button', { name: '登录', exact: true }).click();
}

/** Waits for the application to admit a normally authorized session. */
async function login(page, user) {
  await submit(page, user);
  await page.getByText('已连接', { exact: true }).waitFor();
}

test('should remotely log out only the selected device and preserve the caller Wire2 session', { timeout: 120_000 }, async () => {
  await withLocalBrowserRuntime(async ({ browser, webOrigin, runtime, additional }) => {
    const result = await checkManagedDeviceLogout({ browser, webOrigin, gatewayOrigin: additional.origin, accounts: runtime.receipt.users });
    process.stdout.write(`im_managed_device_acceptance ${JSON.stringify(result)}\n`);
  }, { browserEngine, staticWebDirectory: fileURLToPath(new URL('../dist', import.meta.url)), setupRuntime: startLocalManagedDeviceGateway });
});

test('should reconcile the device list when a committed remote logout loses its Auth response', { timeout: 120_000 }, async (t) => {
  await withLocalBrowserRuntime(async ({ browser, webOrigin, runtime, additional }) => {
    const result = await checkManagedDeviceLogout({ browser, webOrigin, gatewayOrigin: additional.origin,
      accounts: runtime.receipt.users, dropLogoutResponse: true, reportPhase: (phase) => t.diagnostic(`device_logout_phase ${phase}`) });
    t.diagnostic(JSON.stringify(result));
  }, { browserEngine, staticWebDirectory: fileURLToPath(new URL('../dist', import.meta.url)), setupRuntime: startLocalManagedDeviceGateway });
});

test('should_end_a_revoked_device_session_clear_the_chat_and_allow_explicit_reauthentication', { timeout: 120_000 }, async () => {
  let sql;
  await withLocalBrowserRuntime(async ({ browser, webOrigin, runtime, additional }) => {
    assert.equal(browser.browserType().name(), browserEngine);
    const context = await newLoopbackGatewayContext(browser, webOrigin, additional.origin);
    const peerContext = await newLoopbackGatewayContext(browser, webOrigin, additional.origin);
    try {
      const page = await context.newPage();
      /** Records phase timing without request payloads or credentials. */
      const checkpoint = (phase) => process.stdout.write(`im_revocation_phase ${phase} ${new Date().toISOString()}\n`);
      checkpoint('started');
      page.on('console', (message) => { if (message.text().startsWith('im_authority') || message.text().startsWith('im_expired')) process.stdout.write(`${message.text()}\n`); });
      page.on('response', (response) => {
        if (new URL(response.url()).pathname === '/api/im-auth/sessions/inspect') process.stdout.write(`im_authority_http_status ${response.status()}\n`);
      });
      const sockets = watchGateway(page, additional.origin);
      const credentials = [];
      page.on('request', (request) => { if (new URL(request.url()).pathname === '/oauth2/im:credentials') credentials.push(request.method()); });
      await page.goto(webOrigin);
      const issued = page.waitForResponse((response) => new URL(response.url()).pathname === '/api/im-auth/sessions');
      await login(page, runtime.receipt.users[0]);
      const initialSession = await (await issued).json();
      const active = await page.request.post(`${webOrigin}/api/im-auth/sessions/inspect`, {
        headers:{origin:webOrigin},data:{deviceSession:initialSession.deviceSession},
      });
      assert.equal(active.status(),200);
      const identity = await active.json();
      assert.equal(identity.userRef,runtime.receipt.users[0].user_ref);
      assert.deepEqual(Object.keys(identity).sort(),['deviceKeyRef','expiresAt','userRef']);
      checkpoint('active_authority_verified');
      const peer = await peerContext.newPage();
      const peerSockets = watchGateway(peer, additional.origin);
      await peer.goto(webOrigin); await login(peer, runtime.receipt.users[1]);
      const peerUsername = await ownUsername(peer);
      await openPeer(page, peerUsername, 'bob');
      await openPeer(peer, await ownUsername(page), 'alice');
      await page.getByRole('button', { name: '联系人资料', exact: true }).click();
      const contactProfile = page.getByRole('dialog', { name: '联系人资料' });
      await contactProfile.getByText(peerUsername, { exact: true }).waitFor();
      await contactProfile.getByText('bob', { exact: true }).waitFor();
      assert.equal(await contactProfile.getByText(runtime.receipt.users[1].user_ref, { exact: true }).count(), 0);
      await contactProfile.getByRole('button', { name: '关闭', exact: true }).click();
      await contactProfile.waitFor({ state: 'detached' });
      checkpoint('contact_profile_verified');
      const sentText = '撤销后必须隐藏的私聊内容';
      const receivedText = '已收到这条中文消息';
      await page.getByLabel('消息', { exact:true }).fill(sentText);
      await page.getByRole('button', { name:'发送',exact:true }).click();
      await peer.bringToFront();
      await peer.getByRole('log', { name: '聊天记录' }).getByText(sentText, { exact: true }).waitFor();
      await page.getByRole('article', { name: '我发送的消息' }).filter({ hasText: sentText }).getByText('已读', { exact: true }).waitFor();
      await peer.getByLabel('消息', { exact: true }).fill(receivedText);
      await peer.getByRole('button', { name: '发送', exact: true }).click();
      await page.bringToFront();
      await page.getByRole('log', { name: '聊天记录' }).getByText(receivedText, { exact: true }).waitFor();
      await peer.getByRole('article', { name: '我发送的消息' }).filter({ hasText: receivedText }).getByText('已读', { exact: true }).waitFor();
      checkpoint('bidirectional_private_delivery_verified');
      await page.getByLabel('消息', { exact:true }).fill('撤销时尚未发送的草稿');
      await page.getByRole('button', { name: '账号与设备', exact: true }).click();
      const devicePanel = page.getByRole('dialog', { name: '账号与设备' });
      await devicePanel.getByText('授权有效', { exact: true }).waitFor();
      await devicePanel.getByText('alice', { exact: true }).waitFor();
      assert.equal(await devicePanel.locator('time').getAttribute('datetime'), identity.expiresAt);
      assert.equal(await devicePanel.getByText(identity.deviceKeyRef, { exact: true }).count(), 0);
      checkpoint('private_history_loaded');
      assert.equal(sockets.length, 1);
      // when: an external administrator revokes the authenticated device session in this isolated database.
      const user = runtime.receipt.users[0];
      assert.match(user.user_ref, /^[a-zA-Z0-9_]+$/);
      const changed = await sql(`UPDATE mp_auth.device_session SET revoked_at=now()
        WHERE user_id=(SELECT id FROM mp_auth.mp_user WHERE user_ref='${user.user_ref}') AND revoked_at IS NULL RETURNING 1;`);
      assert.match(changed, /1/);
      checkpoint('revoked_in_database');
      // then: the page removes all authenticated views, closes the bearer and does not silently renew it.
      await page.getByRole('alert').getByText('登录状态已失效，请重新登录。', { exact: true }).waitFor({ timeout: 40_000 });
      await requireClosed(sockets[0]);
      process.stdout.write('im_revocation_gateway_closed\n');
      await page.getByRole('heading', { name: '登录消息' }).waitFor();
      checkpoint('expired_view_cleared');
      assert.equal(await devicePanel.count(), 0);
      assert.equal(await page.getByRole('log', { name: '聊天记录' }).count(), 0);
      assert.equal(await page.getByLabel('我的用户名', { exact: true }).count(), 0);
      assert.equal(await page.getByText(sentText, { exact:true }).count(),0);
      assert.equal(await page.getByText(receivedText, { exact:true }).count(),0);
      assert.equal(await page.getByLabel('消息', { exact:true }).count(),0);
      assert.equal(await peer.getByText('已连接', { exact:true }).count(),1);
      assert.equal(peerSockets.length, 1);
      assert.equal(peerSockets[0].isClosed(), false);
      assert.equal(await page.getByText('已连接', { exact: true }).count(), 0);
      assert.equal(credentials.length, 1);
      const screenshotName = browserEngine === 'webkit' ? 'authorization-expired-webkit.png' : 'authorization-expired.png';
      const screenshot = new URL(`../../../../output/standalone-web-im/${screenshotName}`, import.meta.url);
      await mkdir(new URL('.', screenshot), {recursive:true});
      await page.screenshot({path:fileURLToPath(screenshot),fullPage:true});
      await login(page, user);
      assert.equal(credentials.length, 2);
      assert.equal(sockets.length, 2);
      await page.getByRole('navigation', { name:'会话列表' }).getByRole('button', { name:/bob/ }).click();
      await page.getByRole('log', { name:'聊天记录' }).getByText(sentText, { exact:true }).waitFor();
      await page.getByRole('log', { name:'聊天记录' }).getByText(receivedText, { exact:true }).waitFor();
      assert.equal(await page.getByLabel('消息', { exact:true }).inputValue(),'');
      const retired = await page.request.post(`${webOrigin}/api/im-auth/sessions/inspect`, {
        headers:{origin:webOrigin},data:{deviceSession:initialSession.deviceSession},
      });
      assert.equal(retired.status(),401,'Explicit relogin must not reactivate the revoked token');
      checkpoint('explicit_reauthentication_verified');
    } finally { await context.close(); await peerContext.close(); }
  }, { browserEngine, setupRuntime: async (options) => { sql = options.sql; return startLocalGatewayRuntime(options); } });
});

test('should never publish a chat workspace when the real initial Auth check finds the device revoked', { timeout: 120_000 }, async () => {
  let sql;
  await withLocalBrowserRuntime(async ({ browser, webOrigin, runtime, additional }) => {
    assert.equal(browser.browserType().name(), browserEngine);
    const context = await newLoopbackGatewayContext(browser, webOrigin, additional.origin);
    const page = await context.newPage();
    const reached = Promise.withResolvers();
    const released = Promise.withResolvers();
    const sockets = watchGateway(page, additional.origin);
    let credentials = 0;
    page.on('request', (request) => { if (new URL(request.url()).pathname === '/oauth2/im:credentials') credentials++; });
    await page.route('**/api/im-auth/sessions/inspect', async (route) => {
      reached.resolve();
      await released.promise;
      await route.continue();
    });
    try {
      const user = runtime.receipt.users[0];
      await page.goto(webOrigin);
      await submit(page, user);
      await reached.promise;
      assert.equal(sockets.length, 1, 'The gateway must have opened before the Auth admission check');
      assert.equal(await page.getByRole('log', { name: '聊天记录' }).count(), 0);
      assert.equal(await page.getByText('已连接', { exact: true }).count(), 0);
      assert.match(user.user_ref, /^[a-zA-Z0-9_]+$/);
      const changed = await sql(`UPDATE mp_auth.device_session SET revoked_at=now()
        WHERE user_id=(SELECT id FROM mp_auth.mp_user WHERE user_ref='${user.user_ref}') AND revoked_at IS NULL RETURNING 1;`);
      assert.match(changed, /1/);
      released.resolve();
      await page.getByRole('alert').getByText('登录状态已失效，请重新登录。', { exact: true }).waitFor();
      await requireClosed(sockets[0]);
      await page.getByRole('heading', { name: '登录消息' }).waitFor();
      assert.equal(await page.getByRole('log', { name: '聊天记录' }).count(), 0);
      assert.equal(await page.getByText('已连接', { exact: true }).count(), 0);
      assert.equal(credentials, 1, 'An admission revoked by Auth must not request a replacement credential');
    } finally {
      released.resolve();
      await context.close();
    }
  }, { browserEngine, setupRuntime: async (options) => { sql = options.sql; return startLocalGatewayRuntime(options); } });
});

test('should finish logout after a missing response and let the same device sign in to another account', { timeout: 120_000 }, async () => {
  await withLocalBrowserRuntime(async ({ browser, webOrigin, runtime, additional }) => {
    assert.equal(browser.browserType().name(), browserEngine);
    const context = await newLoopbackGatewayContext(browser, webOrigin, additional.origin);
    try {
      const page = await context.newPage();
      const sockets = watchGateway(page, additional.origin);
      await page.goto(webOrigin);
      const issued = page.waitForResponse((response) => new URL(response.url()).pathname === '/api/im-auth/sessions');
      await login(page, runtime.receipt.users[0]);
      const { deviceSession } = await (await issued).json();
      const initialUsername = await ownUsername(page);
      const inspect = (credential) => page.request.post(`${webOrigin}/api/im-auth/sessions/inspect`, {
        headers: { origin: webOrigin }, data: { deviceSession: credential },
      });
      const initialIdentity = await inspect(deviceSession);
      assert.equal(initialIdentity.status(), 200);
      const { deviceKeyRef } = await initialIdentity.json();
      const history = page.getByRole('log', { name: '聊天记录' });
      const isInspection = (response) => new URL(response.url()).pathname === '/api/im-auth/sessions/inspect';
      let logoutRequests = 0;
      await page.route(`${webOrigin}/api/im-auth/sessions/logout`, async (route) => {
        assert.ok(route.request().postDataJSON()?.deviceSession === deviceSession, 'Retry must use the original device session');
        logoutRequests += 1;
        if (logoutRequests === 1) return route.fulfill({ status: 503, json: { error: 'simulated upstream unavailable' } });
        const upstream = await route.fetch();
        assert.equal(upstream.status(), 200);
        return route.abort('failed');
      });

      const stillActive = page.waitForResponse(isInspection, { timeout: 8_000 });
      await page.getByRole('button', { name: '退出登录', exact: true }).click();
      assert.equal((await stillActive).status(), 200);
      await requireClosed(sockets[0]);
      assert.equal(await history.count(), 0);
      assert.equal(await page.getByLabel('我的用户名', { exact: true }).count(), 0);
      await page.getByRole('alert').getByText('暂时无法确认已退出，请重试。', { exact: true }).waitFor();
      assert.equal(await page.getByRole('heading', { name: '登录消息' }).count(), 0);

      const second = await context.newPage();
      const secondSockets = watchGateway(second, additional.origin);
      let registrations = 0;
      second.on('request', (request) => { if (new URL(request.url()).pathname === '/api/im-auth/devices') registrations += 1; });
      await second.goto(webOrigin);
      await submit(second, runtime.receipt.users[1]);
      await second.getByRole('alert').getByText('消息已在同一浏览器的其他标签页打开，请先在该页面退出。', { exact: true }).waitFor();
      assert.equal(registrations, 0);
      assert.equal(secondSockets.length, 0);

      const revoked = page.waitForResponse(isInspection, { timeout: 8_000 });
      await page.getByRole('button', { name: '重试退出' }).click();
      assert.equal((await revoked).status(), 401);
      await page.getByRole('heading', { name: '登录消息' }).waitFor();
      assert.equal(logoutRequests, 2);
      assert.equal(sockets.length, 1);
      const newlyIssued = second.waitForResponse((response) => new URL(response.url()).pathname === '/api/im-auth/sessions');
      await login(second, runtime.receipt.users[1]);
      assert.notEqual(await ownUsername(second), initialUsername);
      assert.equal(registrations, 1);
      assert.equal(secondSockets.length, 1);
      const replacementSession = (await (await newlyIssued).json()).deviceSession;
      assert.ok(replacementSession !== deviceSession, 'Sign-in must issue a fresh device session');
      const replacement = await inspect(replacementSession);
      assert.equal(replacement.status(), 200);
      const replacementIdentity = await replacement.json();
      assert.equal(replacementIdentity.deviceKeyRef, deviceKeyRef);
      assert.equal(replacementIdentity.userRef, runtime.receipt.users[1].user_ref);
      assert.equal((await inspect(deviceSession)).status(), 401);
    } finally { await context.close(); }
  }, { browserEngine, staticWebDirectory: fileURLToPath(new URL('../dist', import.meta.url)), setupRuntime: startLocalGatewayRuntime });
});
