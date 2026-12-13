import assert from 'node:assert/strict';
import { createECDH, createHash, randomBytes, randomUUID } from 'node:crypto';
import { mkdtemp, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';
import { setTimeout as delay } from 'node:timers/promises';
import { chromium } from 'playwright-core';
import { openPeer, ownUsername } from './browser-dm-fixture.mjs';
import { newLoopbackGatewayContext } from './browser-test-engine.mjs';
import { withDockerBrowserRuntime } from './docker-browser-fixture.mjs';
import { withLocalBrowserRuntime } from './local-browser-fixture.mjs';
import { startLocalGatewayRuntime } from './local-gateway-runtime.mjs';
import { chromiumVendorOrigin, createLocalPushSettings, openPush, startPushProvider } from './local-web-push-fixture.mjs';

const allowedOrigin = 'https://push.example.test';
const dockerVendor = process.env.IM_DOCKER_WEB_PUSH === 'fcm';
const actualVendor = dockerVendor || process.env.MP_TEST_WEB_PUSH_VENDOR === 'chromium';
const browserEngine = process.env.MP_BROWSER_ENGINE ?? 'chromium';

/** Starts the real gateway with an ephemeral VAPID key and a fixture-only push destination. */
async function startPushGateway(options, provider) {
  const { webPush, vapidPublicKey } = await createLocalPushSettings(options.runtime.directory,
    provider?.origin ?? allowedOrigin, provider?.caFile);
  return { ...await startLocalGatewayRuntime({ ...options, webPush }), vapidPublicKey, sql: options.sql };
}

/** Isolates Chromium's native Web Push credentials in the current run's temporary profile. */
function openChromiumPushProfile(directory, args) {
  return chromium.launchPersistentContext(join(directory, 'worker-browser'), {
    executablePath: process.env.MP_CHROMIUM_PATH ?? (process.platform === 'darwin' ? '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome' : undefined),
    args,
    ...(actualVendor && { ignoreDefaultArgs: ['--disable-background-networking'] }),
  });
}

/** Keeps a same-origin worker observer open after the real chat tab closes. */
async function openPushWorkerProbe(context, webOrigin) {
  const witness = context.pages()[0] ?? await context.newPage();
  const url = `${webOrigin}/worker-probe`;
  await witness.route(url, (route) => route.fulfill({ contentType: 'text/html', body: '<title>Worker observer</title>' }));
  await witness.goto(url);
  return witness;
}

/** Best-effort teardown for a provider subscription owned by a disposable test profile. */
async function releaseNativePushSubscription(context, webOrigin) {
  const page = context.pages().find((tab) => tab.url().startsWith(`${webOrigin}/`));
  await page?.evaluate(async () => {
    const registration = await navigator.serviceWorker.getRegistration('/im/');
    for (const notification of await registration?.getNotifications() ?? []) notification.close();
    const subscription = await registration?.pushManager.getSubscription();
    if (subscription) await Promise.race([subscription.unsubscribe(), new Promise((resolve) => setTimeout(resolve, 2000))]);
  }).catch(() => {});
}

/** Obtains the browser's real Device credential and waits for its authenticated Wire2 session. */
async function signIn(page, webOrigin, user) {
  const credentialStatuses = [];
  const recordStatus = (response) => {
    if (new URL(response.url()).pathname === '/oauth2/im:credentials') credentialStatuses.push(response.status());
  };
  page.on('response', recordStatus);
  try {
    await page.goto(webOrigin);
    await page.getByLabel('账号', { exact: true }).fill(user.login_id);
    await page.getByLabel('密码', { exact: true }).fill(user.password);
    const [issued] = await Promise.all([
      page.waitForResponse((response) => new URL(response.url()).pathname === '/api/im-auth/sessions'),
      page.getByRole('button', { name: '登录', exact: true }).click(),
    ]);
    try { await page.getByText('已连接', { exact: true }).waitFor({ timeout: 18_000 }); }
    catch (cause) {
      throw new Error(`Wire2 not ready, credential HTTP statuses ${JSON.stringify(credentialStatuses)}`, { cause });
    }
    return (await issued.json()).deviceSession;
  } finally { page.off('response', recordStatus); }
}

/** Calls the deployed same-origin route from inside the signed-in browser. */
function send(page, deviceSession, args) {
  return page.evaluate(async (payload) => {
    const response = await fetch('/api/im-auth/web-push/subscription', {
      method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify(payload),
    });
    return { status: response.status, cache: response.headers.get('cache-control'), data: await response.json() };
  }, { deviceSession, ...args });
}

test('should transfer a push subscription to the same browser after reopening and prove the previous version', { timeout: 90_000 }, async (t) => {
  await withLocalBrowserRuntime(async ({ browser, webOrigin, runtime, additional }) => {
    const context = await newLoopbackGatewayContext(browser, webOrigin, additional.origin);
    const otherDevice = await newLoopbackGatewayContext(browser, webOrigin, additional.origin);
    try {
      const user = runtime.receipt.users[0];
      const originalPage = await context.newPage();
      const original = await signIn(originalPage, webOrigin, user);
      const version = randomUUID();
      const replacement = randomUUID();
      const keys = createECDH('prime256v1');
      const request = { action: 'enable', endpoint: `${allowedOrigin}/reopened`,
        p256dh: keys.generateKeys().toString('base64url'), auth: randomBytes(16).toString('base64url') };
      assert.equal((await send(originalPage, original, { ...request, version })).status, 200);
      await originalPage.close();

      const reopened = await context.newPage();
      const current = await signIn(reopened, webOrigin, user);
      assert.equal(original === current, false, 'reopening issued a fresh device session');
      assert.equal((await send(reopened, original, { action: 'status' })).data.version, version);
      assert.equal((await send(reopened, current, { action: 'status' })).data.version, null);
      assert.equal((await send(reopened, current, { ...request, version: replacement })).status, 409);
      const transferred = await send(reopened, current, { ...request, previous: version, version: replacement });
      assert.equal(transferred.status, 200, 'the newer session must be able to prove the previous version');
      assert.deepEqual(transferred.data, { publicKey: additional.vapidPublicKey, enabled: true, version: replacement });
      assert.deepEqual(await send(reopened, current, { ...request, previous: version, version: replacement }), transferred);
      assert.equal((await send(reopened, original, { ...request, previous: replacement, version: randomUUID() })).status, 409);
      assert.equal((await send(reopened, original, { action: 'disable', version })).status, 409);
      assert.equal((await send(reopened, original, { action: 'disable', version: replacement })).status, 409);
      assert.deepEqual(await send(reopened, current, { action: 'status' }), transferred);
      await reopened.close();

      const otherPage = await otherDevice.newPage();
      const unrelatedDevice = await signIn(otherPage, webOrigin, user);
      assert.equal((await send(otherPage, unrelatedDevice, { action: 'disable', version: replacement })).status, 409);

      const laterPage = await context.newPage();
      const later = await signIn(laterPage, webOrigin, user);
      assert.equal((await send(laterPage, later, { action: 'disable', version })).status, 409);
      assert.equal((await send(laterPage, current, { action: 'status' })).data.enabled, true);
      const retired = await send(laterPage, later, { action: 'disable', version: replacement });
      assert.equal(retired.status, 200);
      assert.deepEqual(retired.data, { publicKey: additional.vapidPublicKey, enabled: false, version: replacement });
      assert.deepEqual(await send(laterPage, later, { action: 'disable', version: replacement }), retired);
      const staleEnrollment = await send(laterPage, current, { ...request, previous: replacement, version: randomUUID() });
      assert.equal(staleEnrollment.status, 409, 'the former owner cannot enroll again after a newer session opts out');
      assert.deepEqual(await send(laterPage, later, { action: 'status' }), retired);
      t.diagnostic(JSON.stringify({ previousVersionRequired: true, previousSessionStillAuthorized: true,
        freshSessionCanTransfer: true, replayStable: true, oldSessionCannotReplaceOrDisable: true,
        unrelatedDeviceCannotDisable: true, freshSessionCanRetireExactActiveVersion: true, exactDisableReplayStable: true,
        formerOwnerCannotEnrollAfterOptOut: true }));
    } finally { await Promise.all([context.close(), otherDevice.close()]); }
  }, { browserEngine, staticWebDirectory: fileURLToPath(new URL('../dist', import.meta.url)), setupRuntime: startPushGateway });
});

test('should bind and disable only the authorized browser device push subscription', { timeout: 120_000 }, async () => {
  await withLocalBrowserRuntime(async ({ browser, webOrigin, runtime, additional }) => {
    const first = await newLoopbackGatewayContext(browser, webOrigin, additional.origin);
    const second = await newLoopbackGatewayContext(browser, webOrigin, additional.origin);
    try {
      const page = await first.newPage();
      const otherPage = await second.newPage();
      const firstDevice = await signIn(page, webOrigin, runtime.receipt.users[0]);
      const otherDevice = await signIn(otherPage, webOrigin, runtime.receipt.users[1]);
      const state = (version, enabled) => ({ status: 200, cache: 'no-store',
        data: { publicKey: additional.vapidPublicKey, version, enabled } });
      assert.deepEqual(await send(page, firstDevice, { action: 'status' }), state(null, false));

      const version = randomUUID();
      const keys = createECDH('prime256v1');
      const endpoint = `${allowedOrigin}/unique-fixture-subscription`;
      const enable = { action: 'enable', version, endpoint, p256dh: keys.generateKeys().toString('base64url'),
        auth: randomBytes(16).toString('base64url') };
      assert.equal((await send(page, firstDevice, { ...enable, endpoint: 'https://unconfigured.example.test/subscribe' })).status, 400);
      assert.deepEqual(await send(page, firstDevice, enable), state(version, true));
      assert.deepEqual(await send(page, firstDevice, enable), state(version, true));
      assert.deepEqual(await send(otherPage, otherDevice, { action: 'status' }), state(null, false));
      assert.equal((await send(otherPage, otherDevice, { action: 'disable', version })).status, 409);
      assert.equal((await send(page, `mpdv_${randomBytes(32).toString('base64url')}`, { action: 'status' })).status, 401);
      const persisted = await additional.sql(`SELECT count(*) || ':' || bool_and(sealed_subscription IS NOT NULL
        AND position(convert_to('unique-fixture-subscription','UTF8') in sealed_subscription) = 0)
        FROM ab_im.web_push_subscriptions;`);
      assert.equal(persisted, '1:true');
      assert.deepEqual(await send(page, firstDevice, { action: 'disable', version }), state(version, false));
      assert.equal((await send(page, firstDevice, enable)).status, 409);
      const replacement = randomUUID();
      assert.deepEqual(await send(page, firstDevice, { ...enable, previous: version, version: replacement }), state(replacement, true));
      assert.equal((await send(page, firstDevice, { action: 'disable', version })).status, 409);
      const response = await page.evaluate(async (deviceSession) => (await fetch('/api/im-auth/sessions/logout', {
        method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify({ deviceSession }),
      })).status, firstDevice);
      assert.equal(response, 200);
      assert.equal((await send(page, firstDevice, { action: 'status' })).status, 401);
      assert.deepEqual(await send(otherPage, otherDevice, { action: 'status' }), state(null, false));
      process.stdout.write(`web_push_subscription_acceptance ${JSON.stringify({ engine: browserEngine,
        configuredPublicKey: true, exactOrigin: true, encryptedStorage: true, staleVersionStatus: 409,
        revokedDeviceStatus: 401, secondAccountIsolated: true })}\n`);
    } finally {
      await first.close();
      await second.close();
    }
  }, { browserEngine, staticWebDirectory: fileURLToPath(new URL('../dist', import.meta.url)), setupRuntime: startPushGateway });
});

/** Terminates both test processes even if gateway startup or shutdown fails. */
async function startDeliveryGateway(options, providerStatus) {
  const provider = await startPushProvider(options.runtime.directory, providerStatus);
  try {
    const gateway = await startPushGateway(options, provider);
    return { ...gateway, provider, async stop() {
      try { await gateway.stop(); } finally { await provider.stop(); }
    } };
  } catch (error) {
    await provider.stop();
    throw error;
  }
}

/** Waits on persisted or observed test state with a bounded deadline. */
async function waitFor(check, message, timeout = 9000) {
  const deadline = Date.now() + timeout;
  while (Date.now() < deadline) {
    if (await check()) return;
    await delay(100);
  }
  assert.fail(message);
}

test('should send committed private messages to offline Web Push with durable retry and exact binding', { timeout: 120_000 }, async () => {
  await withLocalBrowserRuntime(async ({ browser, webOrigin, runtime, additional }) => {
    const sender = await newLoopbackGatewayContext(browser, webOrigin, additional.origin);
    const recipient = await newLoopbackGatewayContext(browser, webOrigin, additional.origin);
    const { provider, sql } = additional;
    try {
      const senderPage = await sender.newPage();
      const recipientPage = await recipient.newPage();
      await signIn(senderPage, webOrigin, runtime.receipt.users[0]);
      const deviceSession = await signIn(recipientPage, webOrigin, runtime.receipt.users[1]);
      await openPeer(senderPage, await ownUsername(recipientPage), 'bob');
      await openPeer(recipientPage, await ownUsername(senderPage), 'alice');
      const receiver = createECDH('prime256v1');
      const auth = randomBytes(16);
      const version = randomUUID();
      const settings = { action: 'enable', version, endpoint: `${provider.origin}/web-im-receiver`,
        p256dh: receiver.generateKeys().toString('base64url'), auth: auth.toString('base64url') };
      assert.equal((await send(recipientPage, deviceSession, settings)).status, 200);
      const publish = async (message, position) => {
        await senderPage.getByLabel('消息', { exact: true }).fill(message);
        await senderPage.getByRole('button', { name: '发送', exact: true }).click();
        await waitFor(async () => await sql(`SELECT count(*) FROM ab_im.im_messages WHERE conv_seq = ${position};`) === '1',
          'the canonical private message must commit');
      };
      await publish('Online Web Push fixture', 1);
      await recipientPage.getByRole('log', { name: '聊天记录' }).getByText('Online Web Push fixture', { exact: true }).waitFor();
      await delay(800);
      assert.equal(provider.posts.length, 0);
      await recipientPage.close();
      await delay(600);
      await publish('Private body stays off the provider', 2);
      await waitFor(() => provider.posts.length >= 2, 'the offline committed message must reach HTTPS and retry');
      const address = await sql('SELECT push_ref FROM ab_im.im_conversations;');
      const conversation = await sql('SELECT conversation_id FROM ab_im.im_conversations;');
      const expectedLink = 'conv_' + createHash('sha256')
        .update(JSON.stringify(['web-im-conversation-v1', String(runtime.receipt.app_id), conversation])).digest('hex');
      assert.match(address, /[0-9a-f-]{36}/);
      const initial = openPush(provider.posts[0], receiver, auth);
      assert.deepEqual(initial, {
        version, sequence: '2', sessionRef: initial.sessionRef, conversationLink: expectedLink,
      });
      const crockford = '0123456789ABCDEFGHJKMNPQRSTVWXYZ';
      assert.match(initial.sessionRef, /^conv_[0-7][0-9A-HJKMNP-TV-Z]{25}$/);
      const opaqueRef = [...initial.sessionRef.slice(5)].reduce((bits, digit) => bits * 32n + BigInt(crockford.indexOf(digit)), 0n);
      assert.equal(opaqueRef, BigInt(`0x${address.replaceAll('-', '')}`));
      assert.deepEqual(openPush(provider.posts[1], receiver, auth), initial);
      await waitFor(async () => await sql(`SELECT status FROM ab_im.external_push_failures WHERE provider='web-push';`) === 'succeeded',
        'transient provider failure must settle the durable retry');

      await publish('Expired subscription receives a final attempt', 3);
      await waitFor(() => provider.posts.length >= 3, 'the provider must receive the third attempt');
      await waitFor(async () => (await send(senderPage, deviceSession, { action: 'status' })).data.enabled === false,
        'provider 410 must retire the exact browser subscription');
      await publish('Retired subscription does not receive a push', 4);
      await delay(900);
      assert.equal(provider.posts.length, 3);
      const replacement = randomUUID();
      assert.equal((await send(senderPage, deviceSession, { ...settings, version: replacement, previous: version })).status, 200);
      const logoutStatus = await senderPage.evaluate(async (deviceSession) => (await fetch('/api/im-auth/sessions/logout', {
        method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify({ deviceSession }),
      })).status, deviceSession);
      assert.equal(logoutStatus, 200);
      await publish('Revoked device does not receive a push', 5);
      await delay(1300);
      assert.equal(provider.posts.length, 3);
      process.stdout.write(`web_push_delivery_acceptance ${JSON.stringify({ engine: browserEngine, onlineSuppressed: true,
        httpsRequests: 3, encryptedCoordinatesOnly: true, durableRetry: true, retired410: true, retiredSuppressed: true,
        revokedSuppressed: true })}\n`);
    } finally {
      await sender.close();
      await recipient.close();
    }
  }, { browserEngine, staticWebDirectory: fileURLToPath(new URL('../dist', import.meta.url)), setupRuntime: startDeliveryGateway });
});

test('should terminate a revoked device push retry and preserve another device subscription', { timeout: 120_000 }, async (t) => {
  const firstOutcome = Promise.withResolvers();
  await withLocalBrowserRuntime(async ({ browser, webOrigin, runtime, additional }) => {
    const contexts = [];
    const { provider, sql } = additional;
    const [senderUser, recipientUser] = runtime.receipt.users;
    const inspectUrl = `${webOrigin}/api/im-auth/sessions/inspect`;

    /** Opens an independent real authentication session and returns its browser and credential. */
    const loginDevice = async (user) => {
      const context = await newLoopbackGatewayContext(browser, webOrigin, additional.origin);
      contexts.push(context);
      const page = await context.newPage();
      return { context, page, deviceSession: await signIn(page, webOrigin, user) };
    };

    /** Registers a version with a unique endpoint and its own receiver key. */
    const subscribe = async (device, endpoint) => {
      const key = createECDH('prime256v1');
      const auth = randomBytes(16);
      const version = randomUUID();
      const result = await send(device.page, device.deviceSession, { action: 'enable', version,
        endpoint: `${provider.origin}${endpoint}`, p256dh: key.generateKeys().toString('base64url'),
        auth: auth.toString('base64url') });
      assert.equal(result.status, 200, 'the gateway must accept the browser subscription');
      assert.equal(result.data.version, version);
      return { endpoint, version, key, auth };
    };

    /** Reads the device identifier from the active Auth session rather than the browser profile. */
    const readDeviceRef = async (page, deviceSession) => {
      const response = await page.request.post(inspectUrl, { headers: { origin: webOrigin }, data: { deviceSession } });
      assert.equal(response.status(), 200);
      const { deviceKeyRef } = await response.json();
      assert.ok(deviceKeyRef);
      return deviceKeyRef;
    };

    try {
      const sender = await loginDevice(senderUser);
      const caller = await loginDevice(recipientUser);
      const target = await loginDevice(recipientUser);
      const deviceKeyRef = await readDeviceRef(target.page, target.deviceSession);
      assert.notEqual(deviceKeyRef, await readDeviceRef(caller.page, caller.deviceSession));
      const targetSubscription = await subscribe(target, '/target');
      const callerSubscription = await subscribe(caller, '/caller');
      await openPeer(sender.page, await ownUsername(caller.page), 'bob');

      /** Submits through the real composer and waits for the exact sequence to commit. */
      const publish = async (message, position) => {
        await sender.page.getByLabel('消息', { exact: true }).fill(message);
        await sender.page.getByRole('button', { name: '发送', exact: true }).click();
        await waitFor(async () => await sql(`SELECT count(*) FROM ab_im.im_messages WHERE conv_seq = ${position};`) === '1',
          'the canonical private message must commit');
      };

      await target.page.close();
      await delay(600);
      await publish('远程退出前，推送服务尚未确认', 1);
      await waitFor(() => provider.posts.some((post) => post.url === '/target'), 'offline target must reach the provider');
      assert.deepEqual(provider.posts.map(({ url }) => url), ['/target']);
      const first = openPush(provider.posts[0], targetSubscription.key, targetSubscription.auth);
      assert.equal(first.version, targetSubscription.version);
      assert.equal(first.sequence, '1');

      await caller.page.getByRole('button', { name: '账号与设备', exact: true }).click();
      const dialog = caller.page.getByRole('dialog', { name: '账号与设备' });
      await dialog.getByRole('button', { name: `退出 浏览器 ${deviceKeyRef.slice(-6)}`, exact: true }).click();
      const logout = caller.page.waitForResponse((response) => new URL(response.url()).pathname === '/api/im-auth/sessions/remove-device');
      await dialog.getByRole('button', { name: '确认退出设备', exact: true }).click();
      assert.equal((await logout).status(), 200);
      assert.equal((await send(caller.page, target.deviceSession, { action: 'status' })).status, 401);
      assert.equal((await send(caller.page, caller.deviceSession, { action: 'status' })).data.version, callerSubscription.version);
      firstOutcome.resolve(503);

      await waitFor(async () => await sql(`SELECT status || ':' || last_error FROM ab_im.external_push_failures
        WHERE provider = 'web-push' AND event_id_or_msg_id LIKE '%:web:${targetSubscription.version}';`) === 'failed:browser_subscription_inactive',
      'the retry must become terminal because its original subscription is unauthorized');
      assert.equal(provider.posts.length, 1);

      await caller.page.close();
      await delay(600);
      await publish('另一台设备仍可收到离线推送', 2);
      await waitFor(() => provider.posts.some((post) => post.url === callerSubscription.endpoint), 'the active sibling must receive Web Push');
      assert.deepEqual(provider.posts.map(({ url }) => url), ['/target', '/caller']);
      const second = openPush(provider.posts[1], callerSubscription.key, callerSubscription.auth);
      assert.equal(second.version, callerSubscription.version);
      assert.equal(second.sequence, '2');
      assert.equal(second.conversationLink, first.conversationLink);

      const reopened = await target.context.newPage();
      const current = await signIn(reopened, webOrigin, recipientUser);
      assert.notEqual(current, target.deviceSession);
      assert.equal(await readDeviceRef(reopened, current), deviceKeyRef);
      const replacement = await subscribe({ page: reopened, deviceSession: current }, '/target-reopened');
      await reopened.close();
      await delay(600);
      await publish('目标设备复登后使用新版本接收', 3);
      await waitFor(() => provider.posts.some((post) => post.url === replacement.endpoint), 'new target version must receive Web Push');
      await waitFor(() => provider.posts.filter((post) => post.url === callerSubscription.endpoint).length === 2,
        'the active sibling still receives the third committed message');
      const third = openPush(provider.posts.find((post) => post.url === replacement.endpoint), replacement.key, replacement.auth);
      assert.equal(third.version, replacement.version);
      assert.equal(third.sequence, '3');
      assert.equal(third.conversationLink, first.conversationLink);
      assert.equal(provider.posts.filter((post) => post.url === '/target').length, 1);
      t.diagnostic(JSON.stringify({ browserEngine, remoteLogoutStatus: 200, revokedSubscriptionStatus: 401,
        failedRetry: 'browser_subscription_inactive', siblingDelivered: true, reopenedSameDevice: true, reopenedVersionDelivered: true,
        oldEndpointRequests: 1, providerRequests: provider.posts.length }));
    } finally {
      firstOutcome.resolve(503);
      await Promise.all(contexts.map((context) => context.close()));
    }
  }, { browserEngine, staticWebDirectory: fileURLToPath(new URL('../dist', import.meta.url)),
    setupRuntime: (options) => startDeliveryGateway(options, ({ url }) => url === '/target' ? firstOutcome.promise : 201) });
});

test('should recover a committed push opt-out when its receipt is lost before browser reload', {
  timeout: 120_000,
  skip: actualVendor && browserEngine !== 'chromium' && 'Native FCM uses Chromium',
}, async (t) => {
  await withLocalBrowserRuntime(async ({ browser, webOrigin, runtime, additional }) => {
    const sender = await newLoopbackGatewayContext(browser, webOrigin, additional.origin);
    const recipient = actualVendor
      ? await openChromiumPushProfile(runtime.directory, additional.browserArgs)
      : await newLoopbackGatewayContext(browser, webOrigin, additional.origin);
    const committed = Promise.withResolvers();
    const dropReceipt = Promise.withResolvers();
    const disables = [];
    const binding = (page) => page.evaluate(async () => {
      const response = await caches.match('/im/push-binding', { cacheName: 'mp-im-push-v1' });
      return response ? response.json() : null;
    });
    const nativeSubscribed = (page) => page.evaluate(async () => {
      const registration = await navigator.serviceWorker.getRegistration('/im/');
      return !!await registration?.pushManager.getSubscription();
    });
    try {
      await recipient.addInitScript(() => {
        window.pageNotices = [];
        window.pageVisibility = 'visible';
        Object.defineProperty(document, 'visibilityState', { get: () => window.pageVisibility, configurable: true });
        window.Notification = class extends EventTarget {
          static permission = 'granted';
          closed = false;
          constructor() { super(); window.pageNotices.push(this); }
          close() { this.closed = true; }
        };
      });
      if (actualVendor) await recipient.grantPermissions(['notifications'], { origin: webOrigin });
      else {
        const keys = createECDH('prime256v1');
        await recipient.addInitScript(({ endpoint, p256dh, auth }) => {
          const subscriptionKey = '__persisted_push_fixture';
          const subscription = {
            endpoint, toJSON: () => ({ endpoint, keys: { p256dh, auth } }),
            unsubscribe: async () => { localStorage.removeItem(subscriptionKey); return true; },
          };
          Object.defineProperties(PushManager.prototype, {
            getSubscription: { value: async () => localStorage.getItem(subscriptionKey) ? subscription : null },
            subscribe: { value: async () => { localStorage.setItem(subscriptionKey, '1'); return subscription; } },
          });
        }, { endpoint: `${allowedOrigin}/opt-out-recovery`, p256dh: keys.generateKeys().toString('base64url'),
          auth: randomBytes(16).toString('base64url') });
      }
      await recipient.route('**/api/im-auth/web-push/subscription', async (route) => {
        const { action, version } = route.request().postDataJSON();
        if (action !== 'disable') return route.continue();
        disables.push(version);
        if (disables.length !== 1) return route.continue();
        const response = await route.fetch({ timeout: 5000 });
        committed.resolve({ status: response.status(), data: await response.json() });
        await dropReceipt.promise;
        await route.abort('failed');
      });
      const senderPage = await sender.newPage();
      const page = await recipient.newPage();
      const [senderUser, recipientUser] = runtime.receipt.users;
      await signIn(senderPage, webOrigin, senderUser);
      const firstCredential = await signIn(page, webOrigin, recipientUser);
      await openPeer(senderPage, await ownUsername(page), 'bob');
      const pushState = (version, enabled) => ({ publicKey: additional.vapidPublicKey, version, enabled });
      const publish = (body) => senderPage.getByLabel('消息', { exact: true }).fill(body)
        .then(() => senderPage.getByRole('button', { name: '发送', exact: true }).click());
      const contacts = page.getByRole('navigation', { name: '会话列表' });
      const disable = page.getByRole('button', { name: '关闭消息通知' });
      const enable = page.getByRole('button', { name: '开启消息通知' });
      await enable.click();
      await disable.waitFor();
      const enrollment = (await send(page, firstCredential, { action: 'status' })).data;
      assert.equal(enrollment.enabled, true);
      assert.equal((await binding(page))?.version, enrollment.version);
      assert.equal(await nativeSubscribed(page), true);
      if (actualVendor) {
        const origin = await page.evaluate(async () => {
          const registration = await navigator.serviceWorker.getRegistration('/im/');
          const subscription = await registration.pushManager.getSubscription();
          return new URL(subscription.endpoint).origin;
        });
        assert.equal(origin, chromiumVendorOrigin);
      }

      await page.evaluate(() => { window.pageVisibility = 'hidden'; });
      await publish('关闭后台通知前收到的私聊');
      await contacts.getByLabel('1 条未读').waitFor();
      await page.waitForFunction(() => window.pageNotices.length === 1);
      const inbox = page.url();
      await disable.click();
      const receipt = await Promise.race([committed.promise, delay(7000, null)]);
      assert.deepEqual(receipt, { status: 200, data: pushState(enrollment.version, false) });
      assert.equal((await send(page, firstCredential, { action: 'status' })).data.enabled, false);
      assert.equal(await additional.sql('SELECT count(*) FROM ab_im.web_push_subscriptions WHERE sealed_subscription IS NOT NULL;'), '0');
      assert.equal(await binding(page), null);
      assert.equal(await nativeSubscribed(page), true, 'browser has not received the committed disable receipt');
      await publish('后台退订已提交但回执仍在等待');
      await contacts.getByLabel('2 条未读').waitFor({ timeout: 5000 });
      assert.deepEqual(await page.evaluate(() => {
        const [old] = window.pageNotices;
        old.dispatchEvent(new Event('click', { cancelable: true }));
        return { count: window.pageNotices.length, closed: old.closed };
      }), { count: 1, closed: true });
      assert.equal(page.url(), inbox);

      dropReceipt.resolve();
      await page.getByText('后台通知关闭还未确认，请重试。').waitFor();
      const currentCredential = await signIn(page, webOrigin, recipientUser);
      assert.notEqual(currentCredential, firstCredential, 'real reload obtains a fresh Auth session');
      const retry = page.getByRole('button', { name: '重试关闭后台通知' });
      await retry.click();
      await retry.waitFor({ state: 'detached', timeout: 7000 });
      assert.equal(await nativeSubscribed(page), false, 'retry must release the native subscription after a real reload');
      assert.deepEqual(disables, [enrollment.version, enrollment.version]);
      assert.equal(await binding(page), null);
      assert.deepEqual((await send(page, firstCredential, { action: 'status' })).data, pushState(null, false));
      assert.deepEqual((await send(page, currentCredential, { action: 'status' })).data, pushState(enrollment.version, false));
      if (actualVendor) {
        await enable.click();
        await disable.waitFor();
        const replacement = (await send(page, currentCredential, { action: 'status' })).data;
        assert.equal(replacement.enabled, true);
        assert.notEqual(replacement.version, enrollment.version);
        const witness = await openPushWorkerProbe(recipient, webOrigin);
        await page.close();
        await delay(650);
        await publish('重开后台通知并关闭标签页后接收的私聊');
        const notices = () => witness.evaluate(async () => {
          const registration = await navigator.serviceWorker.getRegistration('/im/');
          return (await registration.getNotifications()).map(({ tag, body, data }) => ({ tag, body, data }));
        });
        await waitFor(async () => (await notices()).some((notice) => notice.data?.version === replacement.version),
          'FCM must deliver to the real worker after re-enrollment and closing the chat tab', 35_000);
        const [notice] = await notices();
        assert.equal(notice.tag, `im-push:${replacement.version}`);
        assert.equal(notice.body, '');
        assert.equal(notice.data.sequence, '3');
      }
      t.diagnostic(JSON.stringify({ browserEngine, enrollment: actualVendor ? 'native-fcm' : 'controlled',
        originalGatewayCommit: true, dismissedBeforeReceipt: true,
        messageArrivedWhileReceiptHeld: true, workerBindingRemoved: true, freshAuthSession: true,
        exactVersionRetry: true, nativeSubscriptionReleased: true,
        ...(actualVendor && { replacementNativeFcmDelivered: true }) }));
    } finally {
      dropReceipt.resolve();
      if (actualVendor) await releaseNativePushSubscription(recipient, webOrigin);
      await Promise.all([sender.close(), recipient.close()]);
    }
  }, { browserEngine, staticWebDirectory: fileURLToPath(new URL('../dist', import.meta.url)),
    setupRuntime: actualVendor ? (options) => startPushGateway(options, { origin: chromiumVendorOrigin }) : startPushGateway });
});

test('should keep open-page notifications when the browser denies only Web Push', { timeout: 120_000 }, async (t) => {
  await withLocalBrowserRuntime(async ({ browser, webOrigin, runtime, additional }) => {
    const sender = await newLoopbackGatewayContext(browser, webOrigin, additional.origin);
    const recipient = await newLoopbackGatewayContext(browser, webOrigin, additional.origin);
    await recipient.addInitScript(() => {
      window.pushAttempts = 0;
      window.pageNotices = [];
      window.pageVisibility = 'visible';
      Object.defineProperty(document, 'visibilityState', { get: () => window.pageVisibility, configurable: true });
      Object.defineProperty(PushManager.prototype, 'subscribe', { value: async () => {
        window.pushAttempts += 1;
        throw new DOMException('Push permission denied', 'NotAllowedError');
      } });
      window.Notification = class extends EventTarget {
        static permission = 'granted';
        constructor(title, options) {
          super();
          window.pageNotices.push({ title, body: options?.body ?? '' });
        }
        close() {}
      };
    });
    try {
      const senderPage = await sender.newPage();
      const recipientPage = await recipient.newPage();
      const [senderUser, recipientUser] = runtime.receipt.users;
      const pushMutations = [];
      recipientPage.on('request', (request) => {
        if (new URL(request.url()).pathname === '/api/im-auth/web-push/subscription') {
          const { action } = request.postDataJSON();
          if (action !== 'status') pushMutations.push(action);
        }
      });
      await signIn(senderPage, webOrigin, senderUser);
      await signIn(recipientPage, webOrigin, recipientUser);
      await openPeer(senderPage, await ownUsername(recipientPage), 'bob');
      const enable = recipientPage.getByRole('button', { name: '开启消息通知' });
      const disable = recipientPage.getByRole('button', { name: '关闭消息通知' });
      const limited = recipientPage.getByText('仅在聊天页打开时接收通知。', { exact: true });
      await enable.click();
      await recipientPage.waitForFunction(() => window.pushAttempts === 1);
      await limited.waitFor({ timeout: 6000 });
      await disable.waitFor();

      const contacts = recipientPage.getByRole('navigation', { name: '会话列表' });
      const publish = (body) => senderPage.getByLabel('消息', { exact: true }).fill(body)
        .then(() => senderPage.getByRole('button', { name: '发送', exact: true }).click());
      await recipientPage.evaluate(() => { window.pageVisibility = 'hidden'; });
      await publish('仅保留打开页面时的通知');
      await contacts.getByLabel('1 条未读').waitFor();
      await recipientPage.waitForFunction(() => window.pageNotices.length === 1);
      assert.deepEqual(await recipientPage.evaluate(() => window.pageNotices), [{ title: '你有一条新消息', body: '' }]);

      await signIn(recipientPage, webOrigin, recipientUser);
      await limited.waitFor();
      await disable.waitFor();
      assert.equal(await recipientPage.evaluate(() => window.pushAttempts), 0);
      await disable.click();
      await enable.waitFor();
      await limited.waitFor({ state: 'detached' });
      await recipientPage.evaluate(() => { window.pageVisibility = 'hidden'; });
      await publish('关闭后只增加私聊未读');
      await contacts.getByLabel('2 条未读').waitFor();
      assert.deepEqual(await recipientPage.evaluate(() => window.pageNotices), []);
      assert.deepEqual(pushMutations, []);
      t.diagnostic(JSON.stringify({ browserEngine, openPageNotice: true, contentHidden: true,
        pagePreferenceRestored: true, localOptOut: true, gatewaySubscriptionWrites: 0 }));
    } finally {
      await sender.close();
      await recipient.close();
    }
  }, { browserEngine, staticWebDirectory: fileURLToPath(new URL('../dist', import.meta.url)), setupRuntime: startPushGateway });
});

test('should enroll from the notification toggle and display a push with the chat page closed', {
  timeout: dockerVendor ? 180_000 : 130_000,
  skip: !dockerVendor && browserEngine !== 'chromium' && 'Closed-page PushEvent observation uses Chromium DevTools',
}, async () => {
  /** Exercises the same browser and service worker against either acceptance stack. */
  async function exercise({ browser, webOrigin, users, gatewayOrigin, directory, browserArgs, provider, build }) {
    const sender = await newLoopbackGatewayContext(browser, webOrigin, gatewayOrigin);
    const outsider = await newLoopbackGatewayContext(browser, webOrigin, gatewayOrigin);
    const recipient = await openChromiumPushProfile(directory, browserArgs);
    try {
      await recipient.grantPermissions(['notifications'], { origin: webOrigin });
      const receiver = createECDH('prime256v1');
      const auth = randomBytes(16);
      if (!actualVendor) await recipient.addInitScript(({ endpoint, p256dh, auth }) => {
        const expected = { notifications: [], current: null };
        window.pushEnrollment = expected;
        Object.defineProperties(PushManager.prototype, {
          getSubscription: { value: async () => expected.current },
          subscribe: { value: async (options) => {
            expected.notifications.push({ userVisibleOnly: options.userVisibleOnly, applicationKeyLength: options.applicationServerKey.byteLength });
            const subscription = { endpoint, toJSON: () => ({ endpoint, keys: { p256dh, auth } }),
              unsubscribe: async () => { expected.current = null; return true; } };
            expected.current = subscription;
            return subscription;
          } },
        });
      }, { endpoint: `${provider.origin}/worker-test`, p256dh: receiver.generateKeys().toString('base64url'), auth: auth.toString('base64url') });
      const witness = await openPushWorkerProbe(recipient, webOrigin);
      const cdp = await recipient.newCDPSession(witness);
      const registrations = new Map();
      const workerErrors = [];
      cdp.on('ServiceWorker.workerErrorReported', ({ errorMessage }) => workerErrors.push(errorMessage.errorMessage));
      cdp.on('ServiceWorker.workerRegistrationUpdated', (event) => {
        for (const registration of event.registrations) {
          if (!registration.isDeleted) registrations.set(registration.scopeURL, registration.registrationId);
        }
      });
      await cdp.send('ServiceWorker.enable');
      const senderPage = await sender.newPage();
      const recipientPage = await recipient.newPage();
      await signIn(senderPage, webOrigin, users[0]);
      const recipientCredential = await signIn(recipientPage, webOrigin, users[1]);
      await openPeer(senderPage, await ownUsername(recipientPage), 'bob');
      const toggle = recipientPage.getByRole('button', { name: '开启消息通知' });
      await toggle.click();
      await recipientPage.getByRole('button', { name: '关闭消息通知' }).waitFor();
      if (actualVendor) {
        await recipientPage.getByRole('button', { name: '关闭消息通知' }).click();
        await recipientPage.getByRole('button', { name: '开启消息通知', disabled: false }).waitFor();
        assert.equal((await send(recipientPage, recipientCredential, { action: 'status' })).data.enabled, false);
        assert.equal(await recipientPage.evaluate(async () => {
          const registration = await navigator.serviceWorker.getRegistration('/im/');
          return (await registration.pushManager.getSubscription()) === null;
        }), true);
        await toggle.click();
        await recipientPage.getByRole('button', { name: '关闭消息通知' }).waitFor();
      }
      if (actualVendor) {
        const origin = await recipientPage.evaluate(async () => {
          const registration = await navigator.serviceWorker.getRegistration('/im/');
          const subscription = await registration.pushManager.getSubscription();
          return new URL(subscription.endpoint).origin;
        });
        assert.equal(origin, chromiumVendorOrigin);
      } else {
        assert.deepEqual(await recipientPage.evaluate(() => window.pushEnrollment.notifications),
          [{ userVisibleOnly: true, applicationKeyLength: 65 }]);
      }
      const originalBinding = await send(recipientPage, recipientCredential, { action: 'status' });
      assert.equal(originalBinding.data.enabled, true);
      await waitFor(() => registrations.has(`${webOrigin}/im/`), 'the real browser must activate the IM service worker');
      await recipientPage.close();
      const renewedPage = await recipient.newPage();
      const renewedCredential = await signIn(renewedPage, webOrigin, users[1]);
      assert.equal(renewedCredential === recipientCredential, false);
      const enableAgain = renewedPage.getByRole('button', { name: '开启消息通知' });
      await enableAgain.waitFor();
      await waitFor(() => witness.evaluate(async (version) => {
        const cached = await (await caches.match('/im/push-binding', { cacheName: 'mp-im-push-v1' }))?.json();
        return cached?.version === version && cached.expiresAt === 0;
      }, originalBinding.data.version), 'the original worker version must be inactive before renewed opt-in');
      await enableAgain.click();
      await renewedPage.getByRole('button', { name: '关闭消息通知' }).waitFor();
      const binding = await send(renewedPage, renewedCredential, { action: 'status' });
      assert.equal(binding.data.enabled, true);
      assert.notEqual(binding.data.version, originalBinding.data.version);
      assert.equal((await send(renewedPage, recipientCredential, { action: 'status' })).data.version, null);
      await renewedPage.close();
      await delay(650);
      const message = '关页通知的原消息';
      await senderPage.getByLabel('消息', { exact: true }).fill(message);
      await senderPage.getByRole('button', { name: '发送', exact: true }).click();
      assert.equal(recipient.pages().length, 1, 'the only remaining recipient page is the non-IM observer');
      const armed = await witness.evaluate(async () => (await (await caches.match('/im/push-binding', { cacheName: 'mp-im-push-v1' }))?.json())?.version);
      assert.equal(armed, binding.data.version, 'the closed page must retain its current worker scope');
      if (!actualVendor) {
        await waitFor(() => provider.posts.length >= 2, 'the gateway must deliver the worker message to the HTTPS fixture');
        const payload = openPush(provider.posts[1], receiver, auth);
        assert.equal(payload.version, binding.data.version);
        await cdp.send('ServiceWorker.deliverPushMessage', { origin: webOrigin,
          registrationId: registrations.get(`${webOrigin}/im/`), data: JSON.stringify(payload) });
      }
      const visible = () => witness.evaluate(async () => {
        const registration = await navigator.serviceWorker.getRegistration('/im/');
        return (await registration.getNotifications()).filter((notice) => notice.tag.startsWith('im-push:')).map(
          (notice) => ({ title: notice.title, body: notice.body, data: notice.data }));
      });
      await waitFor(async () => {
        assert.deepEqual(workerErrors, [], 'the browser must not report worker exceptions');
        return (await visible()).length === 1;
      }, 'the real service worker must display a notification', actualVendor ? 35_000 : 9000);
      const [notice] = await visible();
      assert.equal(notice.title, '你有一条新消息');
      assert.equal(notice.body, '');
      assert.equal(notice.data.sequence, '1');
      assert.equal(notice.data.version, binding.data.version);

      const address = `${webOrigin}/im/c/${notice.data.conversationLink}#message=${notice.data.sequence}`;
      const reopened = await recipient.newPage();
      const reopenedCredential = await signIn(reopened, address, users[1]);
      const exactMessage = reopened.getByRole('log', { name: '聊天记录' }).getByText(message, { exact: true });
      await exactMessage.waitFor();
      await reopened.waitForFunction((sequence) => document.activeElement?.getAttribute('data-message-sequence') === sequence,
        notice.data.sequence);
      await reopened.getByRole('button', { name: '开启消息通知', disabled: false }).click();
      await reopened.getByRole('button', { name: '关闭消息通知', disabled: false }).waitFor();
      const clickBinding = await send(reopened, reopenedCredential, { action: 'status' });
      assert.equal(clickBinding.data.enabled, true);
      assert.notEqual(clickBinding.data.version, notice.data.version);

      // Deliver the click route from the native Worker to the existing app window. The OS click is outside this fixture.
      const worker = recipient.serviceWorkers().find((candidate) => candidate.url() === `${webOrigin}/im-push-worker.js`);
      assert.ok(worker, 'the real IM worker must be available to send its click destination');
      const existingWindow = await reopened.evaluate(() => {
        history.replaceState(null, '', '/im/');
        window.dispatchEvent(new PopStateEvent('popstate'));
        return { url: location.href, length: history.length };
      });
      const target = new URL(address);
      const path = target.pathname + target.hash;
      const sendToWindow = (version) => worker.evaluate(async ({ path, version }) => {
        const windows = await self.clients.matchAll({ type: 'window', includeUncontrolled: true });
        const client = windows.find((window) => new URL(window.url).pathname.startsWith('/im/'));
        if (!client) throw new Error('Expected to receive the push address in the existing window');
        return new Promise((resolve, reject) => {
          const channel = new MessageChannel();
          const timeout = setTimeout(() => {
            channel.port1.close();
            reject(new Error('Expected the IM page to acknowledge its delivery decision'));
          }, 5000);
          channel.port1.onmessage = (event) => {
            clearTimeout(timeout);
            channel.port1.close();
            resolve(event.data);
          };
          client.postMessage({ type: 'mp-im-push-open', path, version }, [channel.port2]);
        });
      }, { path, version });
      await reopened.getByRole('heading', { name: '你的消息', exact: true }).waitFor();
      assert.equal(await sendToWindow(notice.data.version), 'mp-im-push-open-declined');
      assert.equal(reopened.url(), existingWindow.url);
      assert.equal(await sendToWindow(clickBinding.data.version), 'mp-im-push-open-received');
      await reopened.waitForURL(address);
      await exactMessage.waitFor();
      await reopened.waitForFunction((sequence) => document.activeElement?.getAttribute('data-message-sequence') === sequence,
        notice.data.sequence);
      assert.equal(await reopened.evaluate(() => history.length), existingWindow.length + 1);
      assert.equal(await sendToWindow(clickBinding.data.version), 'mp-im-push-open-received');
      assert.equal(await reopened.evaluate(() => history.length), existingWindow.length + 1,
        'the same destination must not add another browser history entry');
      await reopened.goBack();
      await reopened.getByRole('heading', { name: '你的消息', exact: true }).waitFor();
      assert.equal(reopened.url(), existingWindow.url);

      const unrelated = await outsider.newPage();
      await signIn(unrelated, address, users[2]);
      await unrelated.getByText('当前账号无法打开此会话链接。', { exact: true }).waitFor();
      assert.equal(await unrelated.getByText(message, { exact: true }).count(), 0);
      process.stdout.write(`web_push_worker_acceptance ${JSON.stringify({ ...build, engine: browserEngine, nativeWorker: true,
        pushTransport: actualVendor ? 'fcm' : 'chromium-devtools', noRecipientChatPage: true,
        enrollment: actualVendor ? 'native-push-manager' : 'controlled-push-manager',
        nativeUnsubscribeConfirmed: actualVendor,
        renewedAfterReopen: true, originalVersionDisarmed: true,
        noticeBodyOmitted: true, reopenedMessageFocused: true, unrelatedAccountDenied: true,
        existingWindowWorkerMessage: true, staleWorkerVersionDeclined: true, duplicateClickHistoryPreserved: true })}\n`);
    } finally {
      if (actualVendor) await releaseNativePushSubscription(recipient, webOrigin);
      await sender.close();
      await recipient.close();
      await outsider.close();
    }
  }
  if (dockerVendor) {
    assert.equal(browserEngine, 'chromium', 'Docker FCM acceptance requires Chromium');
    await withDockerBrowserRuntime(browserEngine, async (fixture) => {
      assert.equal(fixture.pushOrigin, chromiumVendorOrigin, 'the Docker runtime must enable the real FCM origin');
      const directory = await mkdtemp(join(tmpdir(), 'web-im-chromium-push-'));
      try {
        await exercise({ ...fixture, directory });
      } finally {
        await rm(directory, { recursive: true, force: true });
      }
    });
  } else {
    await withLocalBrowserRuntime(({ browser, webOrigin, runtime, additional }) => exercise({
      browser, webOrigin, users: runtime.receipt.users, gatewayOrigin: additional.origin,
      directory: runtime.directory, browserArgs: additional.browserArgs, provider: additional.provider,
    }), { browserEngine, staticWebDirectory: fileURLToPath(new URL('../dist', import.meta.url)),
      setupRuntime: actualVendor ? (options) => startPushGateway(options, { origin: chromiumVendorOrigin }) : startDeliveryGateway });
  }
});
