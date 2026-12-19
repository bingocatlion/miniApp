import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';
import { createServer } from 'vite';
import { launchTestBrowser } from './browser-test-engine.mjs';

const sdkModuleId = '\0initial-auth-sdk-fixture';
// The SDK supplies a confirmed transport scope. The application still controls Auth and view admission.
const sdkFixture = `
  export default async function initialize() {}
  export const ImEncryption = { Plain: 0 };
  export class AuthManager { free() {} }
  export class MessagingClient {
    set_update_listener() {}
    async configureProtocolRuntimeFromPlatform() {
      const fixture = window.conversationRouteFixture;
      if (fixture) this.connection = fixture.connections = (fixture.connections ?? 0) + 1;
    }
    async getConfirmedImScope() {
      const fixture = window.conversationRouteFixture;
      if (fixture?.lostConnection && this.connection === fixture.lostConnection) return null;
      return { appId: '901', userId: window.conversationRouteFixture?.userId ?? '9007199254740993', deviceRef: 'fixture' };
    }
    async get_local_dialogs_page() {
      const fixture = window.conversationRouteFixture;
      const recovery = fixture?.readRecovery;
      const position = recovery?.position ?? '1';
      const unread = recovery && !recovery.confirmed;
      return { dialogs: fixture ? [{ peer_type_name: 'user', app_id: '901', unread_count: unread ? 1 : 0,
        peer_id: '9007199254740993', top_message: position, read_inbox_max: unread ? '0' : position, read_outbox_max: '0' }] : [], next_offset: null };
    }
    async getImUserProfile(userId) {
      return window.conversationRouteFixture && userId === '9007199254740993'
        ? { userId, username: 'bob0000000000042', displayName: 'Bob' }
        : { userId, username: 'alice00000000041', displayName: 'Alice' };
    }
    async searchImUsers(query) {
      const fixture = window.conversationRouteFixture;
      if (!fixture?.heldDirectoryLink || query !== '新连接联系人') throw new Error('unexpected directory query');
      (fixture.directoryLinks ??= []).push(this.connection);
      const profile = { userId: '9007199254740993', username: 'bob0000000000042', displayName: '新连接联系人' };
      if (this.connection === fixture.heldDirectoryLink) return new Promise((resolve) => {
        fixture.releaseDirectory = () => resolve([{ ...profile, displayName: '退役连接结果' }]);
      });
      return [profile];
    }
    async getHistory(conversation) {
      const fixture = window.conversationRouteFixture;
      if (!fixture) throw new Error('unexpected fixture history read');
      fixture.historyReads++;
      if (conversation !== 'dm:' + fixture.userId + ':9007199254740993') throw new Error('unexpected history scope');
      const content = fixture.privatePhoto && fixture.userId === '41'
        ? { media: fixture.privatePhoto }
        : { text: { text: '当前账号的会话历史' } };
      const messages = [{ ref: { conversation, authorUserId: '9007199254740993', randomId: '1' },
        sender: { userId: '9007199254740993' }, convSeq: fixture.readRecovery?.position ?? '1', out: false, timestampMs: 1000,
        content }];
      if (fixture.delivery?.confirmed) messages.push({ ref: { conversation, authorUserId: fixture.userId, randomId: '2' },
        sender: { userId: fixture.userId }, convSeq: '2', out: true, timestampMs: 2000,
        content: { text: { text: fixture.delivery.text } } });
      return { topConvSeq: messages.at(-1).convSeq, messages };
    }
    async queueWire2Text(conversation, id, text) {
      const fixture = window.conversationRouteFixture;
      if (!fixture?.trackDelivery || conversation !== 'dm:' + fixture.userId + ':9007199254740993') throw new Error('unexpected send');
      fixture.delivery = { id, text, reads: 0, confirmed: false };
    }
    async getWire2OutboxStatus(id) {
      const delivery = window.conversationRouteFixture?.delivery;
      if (delivery?.id !== id) return null;
      delivery.reads++;
      return delivery.confirmed ? { state: 'sent', convSeq: '2', randomId: '2', pts: '2' } : { state: 'queued' };
    }
    async poll_updates() {}
    async uploadWire2Attachment(_origin, _app, _session, _noiseKey, _sign, _conversation, id, _name, bytes) {
      if (!window.conversationRouteFixture?.trackDelivery || bytes.length !== 3) throw new Error('unexpected upload');
      return { fileId: id, kind: 'file' };
    }
    async queueWire2Attachment(_conversation, id, fileId) {
      if (!window.conversationRouteFixture?.trackDelivery || fileId !== id) throw new Error('unexpected attachment');
    }
    async downloadWire2Attachment(_origin, _app, _session, _noiseKey, _sign, fileId) {
      const fixture = window.conversationRouteFixture;
      if (fixture?.userId !== '41' || fixture.privatePhoto?.file.fileId !== fileId) throw new Error('unexpected attachment scope');
      return Uint8Array.from(atob(fixture.privatePhotoBytes), (char) => char.charCodeAt(0));
    }
    async markRead(conversation, position) {
      const fixture = window.conversationRouteFixture;
      const recovery = fixture?.readRecovery;
      if (!recovery) return;
      recovery.calls.push({ link: this.connection, conversation, position });
      if (this.connection === recovery.initialLink) {
        await new Promise((_resolve, reject) => { recovery.failOld = () => reject(new Error('retired read receipt')); });
        return;
      }
      await new Promise((resolve) => {
        recovery.confirm = () => { recovery.confirmed = true; resolve(); };
      });
    }
    async disconnect() {
      const root = document.getElementById('root');
      root.dataset.disconnections = String(Number(root.dataset.disconnections ?? '0') + 1);
    }
    free() {}
  }
`;

/** Uses normal browser key storage, proof creation and login form submission. */
async function submitLogin(page, loginId = 'alice') {
  await page.getByLabel('账号', { exact: true }).fill(loginId);
  await page.getByLabel('密码', { exact: true }).fill('fixture-password');
  await page.getByRole('button', { name: '登录', exact: true }).click();
}

/** Collects only the allowed diagnostic records without changing the application's behavior. */
function collectOperationDiagnostics(page) {
  return page.addInitScript(() => {
    window.operationDiagnostics = [];
    const original = console.debug.bind(console);
    console.debug = (name, ...details) => {
      if (name === 'im_operation') window.operationDiagnostics.push(details[0]);
      original(name, ...details);
    };
  });
}

/** Runs the real login and account pages with a deterministic SDK transport at the module boundary. */
function createAuthFixtureServer(heldResponse) {
  return createServer({
    configFile: fileURLToPath(new URL('../vite.config.ts', import.meta.url)),
    server: { host: '127.0.0.1', port: 0 },
    plugins: [{
      name: 'initial-auth-sdk-fixture',
      enforce: 'pre',
      resolveId(source, importer) {
        if (importer?.endsWith('/src/sdk/browserImRuntime.ts') && source.endsWith('/pkg-web/mp_sdk_wasm.js')) return sdkModuleId;
      },
      load(id) { if (id === sdkModuleId) return sdkFixture; },
      configureServer(server) {
        if (heldResponse) server.middlewares.use(heldResponse.path, heldResponse.handler);
      },
    }],
  });
}

/** Prepares the production push client with a controlled native push transport. */
function preparePushFixture(page, tab) {
  return page.evaluate(async (tab) => {
    const { createBrowserMessagePush } = await import('/src/session/browserMessagePush.ts');
    const expiresAt = new Date(Date.now() + 60_000).toISOString();
    window.pushFixtureUnsubscribed = 0;
    const subscription = { endpoint: 'https://push.example.test/shared', toJSON: () => ({ keys: { p256dh: 'key', auth: 'secret' } }),
      unsubscribe: async () => { window.pushFixtureUnsubscribed++; return true; } };
    const registration = { active: { state: 'activated' }, getNotifications: async () => [], pushManager: {
      subscribe: async () => subscription, getSubscription: async () => subscription,
    } };
    Object.defineProperties(navigator.serviceWorker, {
      getRegistration: { value: async () => registration }, register: { value: async () => registration },
    });
    Object.defineProperty(window, 'Notification', { configurable: true, value: { permission: 'granted' } });
    const push = createBrowserMessagePush(async (operation) => {
      const response = await fetch('/__push-status-fixture', { method: 'POST', body: JSON.stringify({ tab, ...operation }) });
      return response.json();
    }, async () => ({ deviceKeyRef: 'fixture', expiresAt }), () => true, 'shared-push-fixture');
    window.preparedPushFixture = await push.prepare();
    return window.preparedPushFixture.enabled;
  }, tab);
}

test('should preserve Web Push enabled in another tab while an old status request is pending', { timeout: 30000 }, async () => {
  const server = await createAuthFixtureServer();
  let browser;
  const oldStatus = Promise.withResolvers();
  const oldStatusRequested = Promise.withResolvers();
  const publicKey = `B${'A'.repeat(86)}`;
  let version = null;
  let oldTabStatusReads = 0;
  try {
    await server.listen();
    const origin = `http://127.0.0.1:${server.httpServer.address().port}`;
    browser = await launchTestBrowser();
    const context = await browser.newContext();
    await context.route('**/__push-status-fixture', async (route) => {
      const { tab, action, version: requestedVersion } = route.request().postDataJSON();
      if (tab === 'existing' && action === 'status' && ++oldTabStatusReads === 1) {
        oldStatusRequested.resolve();
        await oldStatus.promise;
        return route.fulfill({ json: { publicKey, version: null, enabled: false } });
      }
      if (action === 'enable') version = requestedVersion;
      return route.fulfill({ json: { publicKey, version, enabled: version !== null } });
    });
    const existing = await context.newPage();
    const newlyEnabled = await context.newPage();
    await Promise.all([existing.goto(origin), newlyEnabled.goto(origin)]);

    const pending = preparePushFixture(existing, 'existing');
    await Promise.race([oldStatusRequested.promise, pending]);
    assert.equal(await preparePushFixture(newlyEnabled, 'new'), false);
    await newlyEnabled.evaluate(() => window.preparedPushFixture.enable());
    assert.ok(version);
    oldStatus.resolve();

    assert.equal(await pending, true);
    assert.equal(oldTabStatusReads, 2);
    const binding = await existing.evaluate(async () => (await caches.match('/im/push-binding', { cacheName: 'mp-im-push-v1' })).json());
    assert.equal(binding.version, version);
    assert.ok(binding.expiresAt > Date.now());
  } finally {
    oldStatus.resolve();
    await browser?.close();
    await server.close();
  }
});

test('should preserve Web Push re-enabled before the previous disable receipt arrives', { timeout: 30000 }, async () => {
  const server = await createAuthFixtureServer();
  let browser;
  const oldDisable = Promise.withResolvers();
  const oldDisableRequested = Promise.withResolvers();
  const publicKey = `B${'A'.repeat(86)}`;
  let version = null;
  let enabled = false;
  try {
    await server.listen();
    const origin = `http://127.0.0.1:${server.httpServer.address().port}`;
    browser = await launchTestBrowser();
    const context = await browser.newContext();
    await context.route('**/__push-status-fixture', async (route) => {
      const { action, previous, version: requestedVersion } = route.request().postDataJSON();
      if (action === 'disable') {
        assert.equal(requestedVersion, version);
        enabled = false;
        oldDisableRequested.resolve();
        await oldDisable.promise;
        return route.fulfill({ json: { publicKey, version: requestedVersion, enabled: false } });
      }
      if (action === 'enable') {
        assert.equal(previous, version);
        version = requestedVersion;
        enabled = true;
      }
      return route.fulfill({ json: { publicKey, version, enabled } });
    });
    const existing = await context.newPage();
    const reopened = await context.newPage();
    await Promise.all([existing.goto(origin), reopened.goto(origin)]);

    assert.equal(await preparePushFixture(existing, 'existing'), false);
    await existing.evaluate(() => window.preparedPushFixture.enable());
    const originalVersion = version;
    const disabling = existing.evaluate(async () => {
      try { await window.preparedPushFixture.disable(); return null; }
      catch (error) { return error.status; }
    });
    await Promise.race([oldDisableRequested.promise, disabling]);
    assert.equal(await preparePushFixture(reopened, 'reopened'), false);
    await reopened.evaluate(() => window.preparedPushFixture.enable());
    assert.notEqual(version, originalVersion);
    oldDisable.resolve();

    assert.equal(await disabling, 409);
    assert.equal(await existing.evaluate(() => window.pushFixtureUnsubscribed), 0);
    const binding = await reopened.evaluate(async () => (await caches.match('/im/push-binding', { cacheName: 'mp-im-push-v1' })).json());
    assert.equal(binding.version, version);
    assert.ok(binding.expiresAt > Date.now());
    await reopened.evaluate(() => window.preparedPushFixture.disable());
    assert.equal(await reopened.evaluate(() => window.pushFixtureUnsubscribed), 1);
    assert.equal(await reopened.evaluate(async () => !!await caches.match('/im/push-binding', { cacheName: 'mp-im-push-v1' })), false);
  } finally {
    oldDisable.resolve();
    await browser?.close();
    await server.close();
  }
});

test('should_keep_chat_closed_until_the_initial_native_authority_is_confirmed', { timeout: 30000 }, async () => {
  // given
  const server = await createAuthFixtureServer();
  let browser;
  let completeInspection;
  const firstInspection = new Promise((resolve) => { completeInspection = resolve; });
  try {
    await server.listen();
    const origin = `http://127.0.0.1:${server.httpServer.address().port}`;
    browser = await launchTestBrowser();
    const page = await browser.newPage();
    let issued = 0;
    let inspections = 0;
    let unexpectedCredentials = 0;
    await page.route('**/oauth2/im:credentials', (route) => {
      unexpectedCredentials += 1;
      return route.abort();
    });
    await page.route('**/api/im-auth/**', async (route) => {
      const endpoint = new URL(route.request().url()).pathname;
      if (endpoint === '/api/im-auth/sessions/inspect') {
        inspections += 1;
        if (inspections === 1) {
          await firstInspection;
          return route.fulfill({ status: 401, json: { error: 'revoked fixture device' } });
        }
        return route.fulfill({ json: { deviceKeyRef: 'key', userRef: 'user-fixture', expiresAt: '2099-01-01T00:00:00Z' } });
      }
      const replies = {
        '/api/im-auth/devices': { deviceKeyRef: 'key' },
        '/api/im-auth/devices/key/challenge': { challenge: Buffer.alloc(32).toString('base64url'), issuer: origin },
        '/api/im-auth/sessions/native-login': { userRef: 'user-fixture' },
        '/api/im-auth/config': { wireAppRef: 'fixture' },
      };
      if (endpoint === '/api/im-auth/sessions') {
        return route.fulfill({ json: { deviceSession: `mpdv_fixture_${++issued}`, expiresIn: 60 } });
      }
      const json = replies[endpoint];
      return json ? route.fulfill({ json }) : route.fulfill({ status: 404, json: { error: 'unexpected fixture request' } });
    });
    await page.goto(origin);
    const inspectionRequest = page.waitForRequest((request) => new URL(request.url()).pathname === '/api/im-auth/sessions/inspect');
    await submitLogin(page);

    // when: Wire2 completed, but the browser's initial Auth request has not settled.
    assert.deepEqual((await inspectionRequest).postDataJSON(), { deviceSession: 'mpdv_fixture_1' });
    await page.getByRole('heading', { name: '账号已验证' }).waitFor();
    assert.equal(await page.getByText('已连接', { exact: true }).count(), 0);
    assert.equal(await page.getByRole('log', { name: '聊天记录' }).count(), 0);
    completeInspection();

    // then: explicit revocation closes the SDK and permits a fresh login, without silently authenticating again.
    await page.getByRole('alert').filter({ hasText: '登录状态已失效，请重新登录。' }).waitFor();
    await page.getByRole('heading', { name: '登录消息' }).waitFor();
    assert.equal(await page.locator('#root').getAttribute('data-disconnections'), '1');
    assert.equal(issued, 1);
    assert.equal(inspections, 1);
    await submitLogin(page);
    await page.getByText('已连接', { exact: true }).waitFor();
    assert.equal(issued, 2);
    assert.equal(inspections, 2);
    assert.equal(unexpectedCredentials, 0);
  } finally {
    completeInspection();
    await browser?.close();
    await server.close();
  }
});

/** Uses distinct browser accounts with deterministic Auth and scoped dialog fixtures. */
async function conversationAccount(browser, origin, userId) {
  const page = await browser.newPage({ viewport: { width: 390, height: 844 } });
  await page.addInitScript((id) => { window.conversationRouteFixture = { userId: id, historyReads: 0 }; }, userId);
  await page.route('**/api/im-auth/**', (route) => {
    const endpoint = new URL(route.request().url()).pathname;
    const json = {
      '/api/im-auth/devices': { deviceKeyRef: 'key' },
      '/api/im-auth/devices/key/challenge': { challenge: Buffer.alloc(32).toString('base64url'), issuer: origin },
      '/api/im-auth/sessions': { deviceSession: 'mpdv_fixture_route', expiresIn: 60 },
      '/api/im-auth/sessions/native-login': { userRef: userId },
      '/api/im-auth/config': { wireAppRef: 'fixture' },
      '/api/im-auth/sessions/inspect': { deviceKeyRef: 'key', userRef: userId, expiresAt: '2099-01-01T00:00:00Z' },
      '/api/im-auth/sessions/logout': {},
    }[endpoint];
    return json ? route.fulfill({ json }) : route.fulfill({ status: 404 });
  });
  return page;
}

test('should revoke a committed password login before another tab takes the device after a stalled receipt', { timeout: 30000 }, async () => {
  const started = Promise.withResolvers();
  const cancelled = Promise.withResolvers();
  const loginRequests = [];
  const issuedSessions = [];
  const revokedSessions = new Set();
  const originalCredential = 'mpdv_fixture_login_1';
  let boundUser = null;
  let loginResponse;
  const loginPath = '/api/im-auth/sessions/native-login';
  const server = await createAuthFixtureServer({ path: loginPath,
    handler(request, response) {
      request.resume();
      boundUser = '41';
      loginResponse = response;
      response.once('close', cancelled.resolve);
      response.writeHead(200, { 'content-type': 'application/json' });
      response.write('{"userRef":');
      started.resolve();
    },
  });
  let browser;
  try {
    await server.listen();
    const origin = `http://127.0.0.1:${server.httpServer.address().port}`;
    browser = await launchTestBrowser();
    const context = await browser.newContext();
    await context.route('**/api/im-auth/**', (route) => {
      const endpoint = new URL(route.request().url()).pathname;
      if (endpoint === '/api/im-auth/sessions') {
        const deviceSession = `mpdv_fixture_login_${issuedSessions.length + 1}`;
        issuedSessions.push(deviceSession);
        return route.fulfill({ json: { deviceSession, expiresIn: 60, boundToUser: boundUser !== null } });
      }
      if (endpoint === loginPath) {
        const { loginId, deviceSession } = route.request().postDataJSON();
        loginRequests.push({ loginId, deviceSession });
        if (loginRequests.length === 1) return route.continue();
        if (revokedSessions.has(deviceSession)) return route.fulfill({ status: 401, json: { code: 3414 } });
        if (boundUser !== null && boundUser !== '43') return route.fulfill({ status: 403, json: { code: 1103 } });
        boundUser = '43';
        return route.fulfill({ json: { userRef: boundUser } });
      }
      if (endpoint === '/api/im-auth/sessions/logout') {
        assert.deepEqual(route.request().postDataJSON(), { deviceSession: originalCredential });
        assert.equal(boundUser, '41');
        for (const credential of issuedSessions) revokedSessions.add(credential);
        boundUser = null;
        return route.fulfill({ json: {} });
      }
      if (endpoint === '/api/im-auth/sessions/inspect') {
        const { deviceSession } = route.request().postDataJSON();
        if (revokedSessions.has(deviceSession)) return route.fulfill({ status: 401, json: { code: 3414 } });
        return route.fulfill({ json: { deviceKeyRef: 'key', userRef: boundUser, expiresAt: '2099-01-01T00:00:00Z' } });
      }
      const json = {
        '/api/im-auth/devices': { deviceKeyRef: 'key' },
        '/api/im-auth/devices/key/challenge': { challenge: Buffer.alloc(32).toString('base64url'), issuer: origin },
        '/api/im-auth/config': { wireAppRef: 'fixture' },
      }[endpoint];
      return json ? route.fulfill({ json }) : route.fulfill({ status: 404 });
    });
    const owner = await context.newPage();
    const next = await context.newPage();
    await owner.addInitScript(() => { window.conversationRouteFixture = { userId: '41', historyReads: 0 }; });
    await next.addInitScript(() => { window.conversationRouteFixture = { userId: '43', historyReads: 0 }; });
    await Promise.all([owner.goto(origin), next.goto(origin)]);
    await submitLogin(owner);
    await started.promise;
    assert.equal(boundUser, '41');

    await submitLogin(next, 'carol');
    await next.getByRole('alert').getByText('消息已在同一浏览器的其他标签页打开，请先在该页面退出。').waitFor();
    assert.deepEqual(issuedSessions, [originalCredential]);
    assert.deepEqual(loginRequests, [{ loginId: 'alice', deviceSession: originalCredential }]);

    await owner.getByRole('alert').getByText('身份服务响应超时，请重试。').waitFor({ timeout: 14_000 });
    await cancelled.promise;
    assert.equal(loginResponse.writableEnded, false);
    assert.equal(await owner.getByLabel('密码', { exact: true }).inputValue(), '');
    assert.equal(await owner.evaluate(() => window.conversationRouteFixture.connections ?? 0), 0);
    assert.equal(boundUser, null, 'Auth must clear the old account binding before another tab takes the device');
    assert.ok(revokedSessions.has(originalCredential), 'Auth must revoke the original credential');
    await submitLogin(next, 'carol');
    await next.getByRole('heading', { name: '你的消息' }).waitFor();
    assert.equal(await owner.getByRole('heading', { name: '登录消息' }).count(), 1);
    assert.equal(boundUser, '43');
    assert.deepEqual(loginRequests, [{ loginId: 'alice', deviceSession: originalCredential },
      { loginId: 'carol', deviceSession: 'mpdv_fixture_login_2' }]);
  } finally {
    loginResponse?.destroy();
    await browser?.close();
    await server.close();
  }
});

test('should retry unconfirmed login cleanup without submitting another credential', { timeout: 30000 }, async () => {
  const server = await createAuthFixtureServer();
  const loginRequests = [];
  const retirements = [];
  let issued = 0;
  let boundUser = null;
  let browser;
  try {
    await server.listen();
    const origin = `http://127.0.0.1:${server.httpServer.address().port}`;
    browser = await launchTestBrowser();
    const context = await browser.newContext();
    await context.route('**/api/im-auth/**', (route) => {
      const endpoint = new URL(route.request().url()).pathname;
      if (endpoint === '/api/im-auth/sessions') {
        return route.fulfill({ json: { deviceSession: `mpdv_cleanup_${++issued}`, expiresIn: 60, boundToUser: boundUser !== null } });
      }
      if (endpoint === '/api/im-auth/sessions/native-login') {
        const { loginId, deviceSession } = route.request().postDataJSON();
        loginRequests.push({ loginId, deviceSession });
        if (loginId === 'alice') {
          boundUser = '41';
          return route.fulfill({ status: 200, contentType: 'application/json', body: '{"userRef":' });
        }
        if (boundUser !== null) return route.fulfill({ status: 403, json: { code: 1103 } });
        boundUser = '43';
        return route.fulfill({ json: { userRef: boundUser } });
      }
      if (endpoint === '/api/im-auth/sessions/logout') {
        retirements.push(route.request().postDataJSON());
        if (retirements.length === 1) return route.fulfill({ status: 502, json: {} });
        boundUser = null;
        return route.fulfill({ json: {} });
      }
      const json = {
        '/api/im-auth/devices': { deviceKeyRef: 'key' },
        '/api/im-auth/devices/key/challenge': { challenge: Buffer.alloc(32).toString('base64url'), issuer: origin },
        '/api/im-auth/config': { wireAppRef: 'fixture' },
        '/api/im-auth/sessions/inspect': { deviceKeyRef: 'key', userRef: boundUser, expiresAt: '2099-01-01T00:00:00Z' },
      }[endpoint];
      return json ? route.fulfill({ json }) : route.fulfill({ status: 404 });
    });
    const owner = await context.newPage();
    const next = await context.newPage();
    await next.addInitScript(() => { window.conversationRouteFixture = { userId: '43', historyReads: 0 }; });
    await Promise.all([owner.goto(origin), next.goto(origin)]);
    await submitLogin(owner);
    const retry = owner.getByRole('button', { name: '重试结束登录' });
    await retry.waitFor({ timeout: 5_000 });
    assert.equal(await owner.getByLabel('密码', { exact: true }).count(), 0);
    assert.equal(boundUser, '41');
    assert.deepEqual(retirements, [{ deviceSession: 'mpdv_cleanup_1' }]);

    await submitLogin(next, 'carol');
    await next.getByRole('alert').getByText('消息已在同一浏览器的其他标签页打开，请先在该页面退出。').waitFor();
    assert.equal(issued, 1);

    await retry.click();
    await owner.getByRole('heading', { name: '登录消息' }).waitFor();
    assert.equal(boundUser, null);
    assert.deepEqual(retirements, [{ deviceSession: 'mpdv_cleanup_1' }, { deviceSession: 'mpdv_cleanup_1' }]);
    await submitLogin(next, 'carol');
    await next.getByRole('heading', { name: '你的消息' }).waitFor();
    assert.deepEqual(loginRequests, [{ loginId: 'alice', deviceSession: 'mpdv_cleanup_1' },
      { loginId: 'carol', deviceSession: 'mpdv_cleanup_2' }]);
  } finally {
    await browser?.close();
    await server.close();
  }
});

test('should retry IM configuration after a stalled response without repeating account login', { timeout: 30000 }, async () => {
  const started = Promise.withResolvers();
  const cancelled = Promise.withResolvers();
  let configResponse;
  let configReads = 0;
  let nativeLogins = 0;
  const server = await createAuthFixtureServer({ path: '/api/im-auth/config',
    handler(request, response) {
      request.resume();
      configResponse = response;
      response.once('close', cancelled.resolve);
      response.writeHead(200, { 'content-type': 'application/json' });
      response.write('{"wireAppRef":');
      started.resolve();
    },
  });
  let browser;
  try {
    await server.listen();
    const origin = `http://127.0.0.1:${server.httpServer.address().port}`;
    browser = await launchTestBrowser();
    const page = await conversationAccount(browser, origin, '41');
    page.on('request', (request) => {
      if (new URL(request.url()).pathname === '/api/im-auth/sessions/native-login') ++nativeLogins;
    });
    await page.route('**/api/im-auth/config', (route) => ++configReads === 1 ? route.continue() : route.fallback());
    await page.goto(origin);
    await submitLogin(page);
    await started.promise;
    await page.getByRole('heading', { name: '账号已验证' }).waitFor();
    const retry = page.getByRole('button', { name: '重新连接', exact: true });
    await retry.waitFor({ timeout: 14_000 });
    await cancelled.promise;
    assert.equal(configResponse.writableEnded, false);
    assert.equal(await page.evaluate(() => window.conversationRouteFixture.connections ?? 0), 0);
    assert.equal(await page.getByRole('log', { name: '聊天记录' }).count(), 0);
    assert.equal(nativeLogins, 1);

    await retry.click();
    await page.getByRole('button', { name: /Bob/ }).click();
    await page.getByRole('log', { name: '聊天记录' }).getByText('当前账号的会话历史', { exact: true }).waitFor();
    assert.equal(await page.evaluate(() => window.conversationRouteFixture.connections), 1);
    assert.equal(configReads, 2);
    assert.equal(nativeLogins, 1);
  } finally {
    configResponse?.destroy();
    await browser?.close();
    await server.close();
  }
});

test('should trace login, delivery and reconnection without logging credentials or message content', { timeout: 30000 }, async () => {
  const server = await createAuthFixtureServer();
  let browser;
  try {
    await server.listen();
    const origin = `http://127.0.0.1:${server.httpServer.address().port}`;
    browser = await launchTestBrowser();
    const page = await conversationAccount(browser, origin, '41');
    await collectOperationDiagnostics(page);
    await page.goto(origin);
    await page.evaluate(() => { window.conversationRouteFixture.trackDelivery = true; });
    await submitLogin(page);
    await page.getByRole('button', { name: /Bob/ }).click();
    const text = '只用于发送校验的正文';
    const draft = page.getByRole('textbox', { name: '消息', exact: true });
    await draft.fill(text);
    await draft.press('Enter');
    await page.waitForFunction(() => window.conversationRouteFixture.delivery?.reads > 0);
    assert.equal(await page.evaluate(() => window.operationDiagnostics.some(({ operation }) => operation === 'delivery-confirmation')), false);
    await page.evaluate(() => { window.conversationRouteFixture.delivery.confirmed = true; });
    await page.getByRole('article', { name: '我发送的消息' }).getByText(text, { exact: true }).waitFor();

    const fileName = '只用于测试的文件.bin';
    const picker = page.waitForEvent('filechooser');
    await page.getByRole('button', { name: '添加附件' }).click();
    await (await picker).setFiles({ name: fileName, mimeType: 'application/octet-stream', buffer: Buffer.from([1, 2, 3]) });
    await page.getByRole('button', { name: '发送附件' }).click();
    await page.waitForFunction(() => window.operationDiagnostics.some(({ operation }) => operation === 'attachment-upload'));
    await page.evaluate(() => { window.conversationRouteFixture.lostConnection = window.conversationRouteFixture.connections; });
    await page.waitForFunction(() => window.operationDiagnostics.some(({ operation }) => operation === 'reconnect'));

    const records = await page.evaluate(() => window.operationDiagnostics);
    const names = records.map(({ operation }) => operation);
    for (const expected of ['login', 'history', 'message-submit', 'delivery-confirmation', 'attachment-upload', 'reconnect']) {
      assert.ok(names.includes(expected), expected);
    }
    assert.equal(names.filter((name) => name === 'delivery-confirmation').length, 1);
    assert.equal(new Set(records.map(({ scopeId }) => scopeId)).size, 1);
    assert.equal(new Set(records.map(({ requestId }) => requestId)).size, records.length);
    for (const entry of records) {
      assert.deepEqual(Object.keys(entry).sort(), ['elapsedMs', 'operation', 'outcome', 'requestId', 'scopeId']);
      assert.equal(entry.outcome, 'succeeded');
      assert.ok(Number.isFinite(entry.elapsedMs) && entry.elapsedMs >= 0);
    }
    const serialized = JSON.stringify(records);
    for (const hidden of [text, fileName, 'fixture-password', 'mpdv_fixture_route', '9007199254740993', 'dm:41:']) assert.ok(!serialized.includes(hidden));
  } finally {
    await browser?.close();
    await server.close();
  }
});

test('should finish a pending contact search on the replacement and ignore the delayed directory response', { timeout: 30000 }, async () => {
  const server = await createAuthFixtureServer();
  let browser;
  try {
    await server.listen();
    const origin = `http://127.0.0.1:${server.httpServer.address().port}`;
    browser = await launchTestBrowser();
    const page = await conversationAccount(browser, origin, '41');
    await page.goto(origin);
    await submitLogin(page);
    await page.getByText('已连接', { exact: true }).waitFor();
    await page.evaluate(() => { window.conversationRouteFixture.heldDirectoryLink = window.conversationRouteFixture.connections; });

    const query = '新连接联系人';
    const filter = page.getByRole('searchbox', { name: '搜索会话', exact: true });
    await filter.fill(query);
    await filter.press('Enter');
    await page.waitForFunction(() => typeof window.conversationRouteFixture.releaseDirectory === 'function');
    await page.evaluate(() => { window.conversationRouteFixture.lostConnection = window.conversationRouteFixture.heldDirectoryLink; });

    const result = page.getByRole('button', { name: '与 新连接联系人 聊天', exact: true });
    await result.waitFor({ timeout: 8_000 });
    await page.evaluate(() => window.conversationRouteFixture.releaseDirectory());
    assert.equal(await page.getByRole('button', { name: '与 退役连接结果 聊天', exact: true }).count(), 0);
    assert.equal(await page.getByRole('searchbox', { name: '搜索用户', exact: true }).inputValue(), query);
    const links = await page.evaluate(() => window.conversationRouteFixture.directoryLinks);
    assert.equal(links.length, 2);
    assert.notEqual(links[0], links[1]);
    await result.click();
    await page.getByRole('log', { name: '聊天记录' }).getByText('当前账号的会话历史', { exact: true }).waitFor();
  } finally {
    await browser?.close();
    await server.close();
  }
});

test('should confirm a pending private read on the replacement before clearing unread', { timeout: 30000 }, async () => {
  const server = await createAuthFixtureServer();
  let browser;
  try {
    await server.listen();
    const origin = `http://127.0.0.1:${server.httpServer.address().port}`;
    browser = await launchTestBrowser();
    const page = await conversationAccount(browser, origin, '41');
    await page.setViewportSize({ width: 1280, height: 844 });
    await page.goto(origin);
    const position = '9007199254740994';
    await page.evaluate((sequence) => {
      window.conversationRouteFixture.readRecovery = { position: sequence, calls: [] };
    }, position);
    await submitLogin(page);
    const bob = page.getByRole('button', { name: /Bob/ });
    const unread = bob.getByLabel('1 条未读');
    await unread.waitFor();
    await page.evaluate(() => {
      const fixture = window.conversationRouteFixture;
      fixture.readRecovery.initialLink = fixture.connections;
    });
    await bob.click();
    await page.locator(`article[data-message-sequence="${position}"]`).waitFor();
    await page.waitForFunction(() => typeof window.conversationRouteFixture.readRecovery.failOld === 'function');
    const draft = page.getByRole('textbox', { name: '消息', exact: true });
    await draft.fill('重连期间保留的草稿');
    await page.evaluate(() => {
      const fixture = window.conversationRouteFixture;
      fixture.lostConnection = fixture.readRecovery.initialLink;
    });
    await page.waitForFunction(() => typeof window.conversationRouteFixture.readRecovery.confirm === 'function', undefined, { timeout: 10000 });
    await page.evaluate(() => window.conversationRouteFixture.readRecovery.failOld());
    assert.equal(await unread.isVisible(), true);
    await page.evaluate(() => window.conversationRouteFixture.readRecovery.confirm());
    await unread.waitFor({ state: 'hidden' });
    const calls = await page.evaluate(() => window.conversationRouteFixture.readRecovery.calls);
    assert.equal(calls.length, 2);
    assert.notEqual(calls[0].link, calls[1].link);
    assert.deepEqual(calls.map(({ conversation, position }) => [conversation, position]), Array(2).fill(['dm:41:9007199254740993', position]));
    assert.equal(await page.getByText('消息操作失败，请重试。', { exact: true }).count(), 0);
    assert.equal(await draft.inputValue(), '重连期间保留的草稿');
  } finally {
    await browser?.close();
    await server.close();
  }
});

test('should resume an opaque conversation URL after login and refuse it for another account', { timeout: 30000 }, async () => {
  const server = await createAuthFixtureServer();
  let browser;
  try {
    await server.listen();
    const origin = `http://127.0.0.1:${server.httpServer.address().port}`;
    const token = createHash('sha256').update(JSON.stringify(['web-im-conversation-v1', '901', 'dm:41:9007199254740993'])).digest('hex');
    const pathname = `/im/c/conv_${token}`;
    browser = await launchTestBrowser();
    const owner = await conversationAccount(browser, origin, '41');
    await owner.goto(`${origin}${pathname}?next=https://example.invalid/`);
    await owner.getByRole('heading', { name: '登录消息' }).waitFor();
    assert.equal(await owner.evaluate(() => window.conversationRouteFixture.historyReads), 0);
    await submitLogin(owner);
    const message = owner.getByRole('log', { name: '聊天记录' }).getByText('当前账号的会话历史', { exact: true });
    await message.waitFor({ timeout: 4000 });
    assert.equal(new URL(owner.url()).origin, origin);
    assert.equal(new URL(owner.url()).pathname, pathname);
    await owner.reload();
    await owner.getByRole('heading', { name: '登录消息' }).waitFor();
    assert.equal(await owner.evaluate(() => window.conversationRouteFixture.historyReads), 0);
    await submitLogin(owner);
    await message.waitFor({ timeout: 4000 });
    await owner.getByRole('button', { name: '返回会话列表' }).click();
    assert.equal(new URL(owner.url()).pathname, '/im');
    await owner.goBack();
    await message.waitFor({ timeout: 4000 });
    await owner.goForward();
    await owner.getByRole('button', { name: /Bob/ }).click();
    await owner.waitForURL(origin + pathname, { timeout: 4000 });
    await message.waitFor({ timeout: 4000 });
    await owner.getByRole('button', { name: '返回会话列表' }).click();
    await owner.goBack();
    await message.waitFor({ timeout: 4000 });
    await owner.setViewportSize({ width: 1280, height: 900 });
    await owner.getByRole('button', { name: '退出登录' }).click();
    await owner.getByRole('heading', { name: '登录消息' }).waitFor();
    assert.equal(new URL(owner.url()).pathname, '/im');

    const unrelated = await conversationAccount(browser, origin, '43');
    await unrelated.goto(origin + pathname);
    await submitLogin(unrelated);
    await unrelated.getByRole('alert').getByText('当前账号无法打开此会话链接。').waitFor({ timeout: 4000 });
    assert.equal(await unrelated.evaluate(() => window.conversationRouteFixture.historyReads), 0);
    assert.equal(await unrelated.getByText('当前账号的会话历史', { exact: true }).count(), 0);
  } finally {
    await browser?.close();
    await server.close();
  }
});

test('should release the device lease after Auth confirms a logout with a stalled response body', { timeout: 30000 }, async () => {
  const started = Promise.withResolvers();
  const formerCredential = 'mpdv_first_device_fixture';
  const nextCredential = 'mpdv_next_device_fixture';
  let logoutResponse;
  let revoked = false;
  let reconciliations = 0;
  let issued = 0;
  const logoutRequests = [];
  const loginRequests = [];
  const server = await createAuthFixtureServer({ path: '/api/im-auth/sessions/logout',
    handler(request, response) {
      request.resume();
      revoked = true;
      logoutResponse = response;
      response.writeHead(200, { 'content-type': 'application/json' });
      response.write('{"ok":');
      started.resolve();
    },
  });
  let browser;
  try {
    await server.listen();
    const origin = `http://127.0.0.1:${server.httpServer.address().port}`;
    browser = await launchTestBrowser();
    const context = await browser.newContext();
    await context.route('**/api/im-auth/**', (route) => {
      const endpoint = new URL(route.request().url()).pathname;
      const { deviceSession, loginId } = route.request().postDataJSON();
      if (endpoint === '/api/im-auth/sessions/logout') {
        logoutRequests.push(deviceSession);
        return route.continue();
      }
      if (endpoint === '/api/im-auth/sessions') {
        return route.fulfill({ json: { deviceSession: ++issued === 1 ? formerCredential : nextCredential, expiresIn: 60 } });
      }
      if (endpoint === '/api/im-auth/sessions/native-login') {
        loginRequests.push(loginId);
        return route.fulfill({ json: { userRef: loginId === 'alice' ? '41' : '43' } });
      }
      if (endpoint === '/api/im-auth/sessions/inspect') {
        if (deviceSession === formerCredential && revoked) {
          ++reconciliations;
          return route.fulfill({ status: 401, json: { error: 'device session revoked' } });
        }
        return route.fulfill({ json: { deviceKeyRef: 'key', userRef: deviceSession === formerCredential ? '41' : '43',
          expiresAt: '2099-01-01T00:00:00Z' } });
      }
      const json = {
        '/api/im-auth/devices': { deviceKeyRef: 'key' },
        '/api/im-auth/devices/key/challenge': { challenge: Buffer.alloc(32).toString('base64url'), issuer: origin },
        '/api/im-auth/config': { wireAppRef: 'fixture' },
      }[endpoint];
      return json ? route.fulfill({ json }) : route.fulfill({ status: 404 });
    });
    const owner = await context.newPage();
    const next = await context.newPage();
    await owner.addInitScript(() => { window.conversationRouteFixture = { userId: '41', historyReads: 0 }; });
    await next.addInitScript(() => { window.conversationRouteFixture = { userId: '43', historyReads: 0 }; });
    await Promise.all([owner.goto(origin), next.goto(origin)]);
    await submitLogin(owner);
    await owner.getByRole('button', { name: '退出登录', exact: true }).click();
    await started.promise;
    await owner.getByText('正在结束此浏览器的会话…').waitFor();
    assert.equal(await owner.getByRole('log', { name: '聊天记录' }).count(), 0);

    await submitLogin(next, 'carol');
    await next.getByRole('alert').getByText('消息已在同一浏览器的其他标签页打开，请先在该页面退出。').waitFor();
    assert.deepEqual(loginRequests, ['alice']);
    assert.equal(reconciliations, 0);

    await owner.getByRole('heading', { name: '登录消息' }).waitFor({ timeout: 14_000 });
    assert.equal(reconciliations, 1);
    assert.deepEqual(logoutRequests, [formerCredential]);
    assert.equal(await owner.locator('#root').getAttribute('data-disconnections'), '1');
    await submitLogin(next, 'carol');
    await next.getByRole('heading', { name: '你的消息' }).waitFor();
    assert.deepEqual(loginRequests, ['alice', 'carol']);
  } finally {
    logoutResponse?.destroy();
    await browser?.close();
    await server.close();
  }
});

test('should close the device panel and workspace when Auth reports a different device for the same account', { timeout: 30000 }, async () => {
  const server = await createAuthFixtureServer();
  let browser;
  try {
    await server.listen();
    const origin = `http://127.0.0.1:${server.httpServer.address().port}`;
    browser = await launchTestBrowser();
    const page = await browser.newPage({ viewport: { width: 390, height: 844 } });
    let device = 'known-device';
    let inspections = 0;
    const expiresAt = '2099-05-01T02:00:00Z';
    await page.route('**/api/im-auth/**', async (route) => {
      const endpoint = new URL(route.request().url()).pathname;
      if (endpoint === '/api/im-auth/sessions/inspect') {
        inspections += 1;
        assert.deepEqual(route.request().postDataJSON(), { deviceSession: 'mpdv_known' });
        return route.fulfill({ json: { deviceKeyRef: device, userRef: 'user-fixture', expiresAt } });
      }
      const replies = {
        '/api/im-auth/devices': { deviceKeyRef: 'known-device' },
        '/api/im-auth/devices/known-device/challenge': { challenge: Buffer.alloc(32).toString('base64url'), issuer: origin },
        '/api/im-auth/sessions': { deviceSession: 'mpdv_known', expiresIn: 60 },
        '/api/im-auth/sessions/native-login': { userRef: 'user-fixture' },
        '/api/im-auth/config': { wireAppRef: 'fixture' },
      };
      const json = replies[endpoint];
      return json ? route.fulfill({ json }) : route.fulfill({ status: 404 });
    });
    await page.goto(origin);
    await submitLogin(page);
    const trigger = page.getByRole('button', { name: '账号与设备' });
    await trigger.press('Enter');
    const panel = page.getByRole('dialog', { name: '账号与设备' });
    await panel.getByText('授权有效').waitFor();
    await panel.getByText('alice00000000041', { exact: true }).waitFor();
    assert.equal(await panel.locator('time').getAttribute('datetime'), expiresAt);
    assert.equal(await panel.getByText(/mpdv_known|known-device/).count(), 0);
    await panel.getByRole('button', { name: '关闭' }).press('Escape');
    await panel.waitFor({ state: 'hidden' });
    assert.equal(await trigger.evaluate((node) => document.activeElement === node), true);

    await trigger.press('Enter');
    await panel.getByText('授权有效').waitFor();
    device = 'another-device';
    await panel.getByRole('button', { name: '重新核验' }).click();
    await page.getByRole('heading', { name: '登录消息' }).waitFor();
    assert.equal(await panel.count(), 0);
    assert.equal(await trigger.count(), 0);
    assert.equal(await page.locator('#root').getAttribute('data-disconnections'), '1');
    assert.ok(inspections >= 4);
  } finally {
    await browser?.close();
    await server.close();
  }
});

test('should close the revoked workspace when Auth sends 401 headers with an unfinished body', { timeout: 30000 }, async () => {
  const started = Promise.withResolvers();
  const cancelled = Promise.withResolvers();
  let revoked = false;
  let inspectionResponse;
  const server = await createAuthFixtureServer({ path: '/api/im-auth/sessions/inspect',
    handler(request, response) {
      request.resume();
      inspectionResponse = response;
      response.once('close', cancelled.resolve);
      response.writeHead(401, { 'content-type': 'application/json' });
      response.write('{"error":');
      started.resolve();
    },
  });
  let browser;
  try {
    await server.listen();
    const origin = `http://127.0.0.1:${server.httpServer.address().port}`;
    browser = await launchTestBrowser();
    const page = await conversationAccount(browser, origin, '41');
    await page.setViewportSize({ width: 1280, height: 900 });
    await page.route('**/api/im-auth/sessions/inspect', (route) => {
      if (!revoked) return route.fallback();
      assert.deepEqual(route.request().postDataJSON(), { deviceSession: 'mpdv_fixture_route' });
      return route.continue();
    });
    await page.goto(origin);
    await submitLogin(page);
    await page.getByRole('button', { name: /Bob/ }).click();
    const originalHistory = page.getByRole('log', { name: '聊天记录' }).getByText('当前账号的会话历史', { exact: true });
    await originalHistory.waitFor();
    await page.getByRole('button', { name: '账号与设备' }).click();
    const panel = page.getByRole('dialog', { name: '账号与设备' });
    await panel.getByText('授权有效').waitFor();

    revoked = true;
    await panel.getByRole('button', { name: '重新核验' }).click();
    await started.promise;
    await page.getByRole('heading', { name: '登录消息' }).waitFor({ timeout: 4000 });
    assert.equal(inspectionResponse.writableEnded, false, 'the fixture must leave the 401 body incomplete');
    await cancelled.promise;
    assert.equal(await panel.count(), 0);
    assert.equal(await page.getByText('当前账号的会话历史', { exact: true }).count(), 0);
    assert.equal(await page.locator('#root').getAttribute('data-disconnections'), '1');
  } finally {
    inspectionResponse?.destroy();
    await browser?.close();
    await server.close();
  }
});

test('should revoke an open private attachment URL before another account uses the same browser device', { timeout: 30000 }, async () => {
  const server = await createAuthFixtureServer();
  let browser;
  try {
    await server.listen();
    const origin = `http://127.0.0.1:${server.httpServer.address().port}`;
    browser = await launchTestBrowser();
    const page = await browser.newPage();
    await collectOperationDiagnostics(page);
    await page.clock.install();
    let userId = '41';
    let revokeFirstSession = false;
    let issued = 0;
    await page.route('**/api/im-auth/**', (route) => {
      const endpoint = new URL(route.request().url()).pathname;
      if (endpoint === '/api/im-auth/sessions/inspect' && revokeFirstSession
        && route.request().postDataJSON().deviceSession === 'mpdv_preview_1') {
        return route.fulfill({ status: 401 });
      }
      if (endpoint === '/api/im-auth/sessions/native-login') {
        assert.equal(route.request().postDataJSON().loginId, userId === '41' ? 'alice' : 'carol');
      }
      const replies = {
        '/api/im-auth/devices': { deviceKeyRef: 'key' },
        '/api/im-auth/devices/key/challenge': { challenge: Buffer.alloc(32).toString('base64url'), issuer: origin },
        '/api/im-auth/sessions/native-login': { userRef: userId },
        '/api/im-auth/sessions/inspect': { deviceKeyRef: 'key', userRef: userId, expiresAt: '2099-01-01T00:00:00Z' },
        '/api/im-auth/config': { wireAppRef: 'fixture' },
      };
      if (endpoint === '/api/im-auth/sessions') {
        return route.fulfill({ json: { deviceSession: `mpdv_preview_${++issued}`, expiresIn: 60 } });
      }
      const json = replies[endpoint];
      return json ? route.fulfill({ json }) : route.fulfill({ status: 404 });
    });
    await page.goto(origin);
    await page.evaluate(() => {
      const canvas = document.createElement('canvas');
      canvas.width = canvas.height = 8;
      const privatePhotoBytes = canvas.toDataURL('image/png').split(',')[1];
      window.conversationRouteFixture = {
        userId: '41', historyReads: 0, privatePhotoBytes,
        privatePhoto: { type: 'MEDIA_TYPE_PHOTO',
          file: { fileId: '7f68b841-9d19-4773-8dd3-d2117967f4e9', size: String(atob(privatePhotoBytes).length), mimeType: 'image/png' },
          attributes: { fileName: '私有资料.png' } },
      };
    });
    await submitLogin(page);
    const list = page.getByRole('navigation', { name: '会话列表' });
    await list.getByRole('button', { name: /Bob/ }).click();
    await page.getByRole('button', { name: '预览', exact: true }).click();
    const viewer = page.getByRole('dialog', { name: '私有资料.png' });
    const image = viewer.getByRole('img');
    await image.waitFor();
    const objectUrl = await image.getAttribute('src');
    assert.match(objectUrl, /^blob:/);
    const download = await page.evaluate(() => window.operationDiagnostics.find(({ operation }) => operation === 'attachment-download'));
    assert.equal(download?.outcome, 'succeeded');
    assert.ok(!JSON.stringify(download).includes('私有资料.png'));
    const canReadBlob = (url) => fetch(url).then(async (response) => (await response.arrayBuffer()).byteLength > 0, () => false);
    assert.equal(await page.evaluate(canReadBlob, objectUrl), true);

    revokeFirstSession = true;
    await page.clock.fastForward(15_000);
    await page.getByRole('heading', { name: '登录消息' }).waitFor();
    assert.equal(await viewer.count(), 0);
    assert.equal(await page.evaluate(canReadBlob, objectUrl), false);

    userId = '43';
    await page.evaluate(() => { window.conversationRouteFixture.userId = '43'; });
    await submitLogin(page, 'carol');
    await list.getByRole('button', { name: /Bob/ }).click();
    await page.getByRole('log', { name: '聊天记录' }).getByText('当前账号的会话历史').waitFor();
    assert.equal(await page.getByText('私有资料.png', { exact: true }).count(), 0);
    assert.equal(await page.evaluate(canReadBlob, objectUrl), false);
    assert.equal(issued, 2);
  } finally {
    await browser?.close();
    await server.close();
  }
});
