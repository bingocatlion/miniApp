import assert from 'node:assert/strict';
import { execFile } from 'node:child_process';
import { createECDH, randomBytes, randomUUID } from 'node:crypto';
import { once } from 'node:events';
import { readFile } from 'node:fs/promises';
import path from 'node:path';
import { promisify } from 'node:util';
import { setTimeout as delay } from 'node:timers/promises';
import { test } from 'node:test';
import { openPeer, ownUsername, sendConsecutiveTexts, signIn } from './browser-dm-fixture.mjs';
import { checkManagedDeviceLogout, watchGateway } from './browser-managed-device-fixture.mjs';
import { newLoopbackGatewayContext } from './browser-test-engine.mjs';
import { openPush } from './local-web-push-fixture.mjs';
import { withDockerBrowserRuntime } from './docker-browser-fixture.mjs';
import { checkBrowserPrivateReply, firstBrowserReplySequence } from './browser-private-reply-fixture.mjs';
import { requireBrowserSdkExports } from './browser-sdk-requirements.mjs';

const run = promisify(execFile);
const browserEngine = process.env.MP_BROWSER_ENGINE ?? 'chromium';

test('should replay a committed private read after its receipt is lost on the Docker gateway connection', { timeout: 140_000 }, async (t) => {
  const firstSequence = 9007199254741049n;
  const position = firstSequence.toString();
  const conversation = 'dm:9007199254740993:9007199254740994';
  const report = await withDockerBrowserRuntime(browserEngine, async ({ browser, webOrigin, gatewayOrigin, users, build, sql }) => {
    const senderContext = await newLoopbackGatewayContext(browser, webOrigin, gatewayOrigin);
    const readerContext = await newLoopbackGatewayContext(browser, webOrigin, gatewayOrigin);
    try {
      const sender = await senderContext.newPage();
      const reader = await readerContext.newPage();
      let closeReaderLink;
      let readerLinks = 0;
      let blockReplacement = false;
      await reader.exposeFunction('allowPrivateReadReplayLink', () => { blockReplacement = false; });
      await reader.routeWebSocket('**/ws/integrated', (socket) => {
        if (blockReplacement) {
          socket.close({ code: 1013, reason: 'waiting for the replacement SDK instance' });
          return;
        }
        const gateway = socket.connectToServer();
        readerLinks++;
        closeReaderLink = () => {
          gateway.close({ code: 1012, reason: 'fixture lost private read receipt' });
          socket.close({ code: 1012, reason: 'fixture lost private read receipt' });
        };
      });
      for (const [page, user] of [[sender, users[0]], [reader, users[1]]]) {
        await page.goto(webOrigin);
        await signIn(page, user);
      }
      await openPeer(sender, await ownUsername(reader), 'bob');
      await openPeer(reader, await ownUsername(sender), 'alice');
      await reader.evaluate(async ({ conversation, position }) => {
        const manifest = await fetch('/SHA256SUMS');
        if (!manifest.ok) throw new Error('The static release manifest is unavailable');
        const asset = /^[a-f0-9]{64}  (assets\/mp_sdk_wasm-[\w-]+\.js)$/m.exec(await manifest.text())?.[1];
        if (!asset) throw new Error('The built Web SDK JavaScript must appear in the manifest');
        const { MessagingClient } = await import(`/${asset}`);
        const original = MessagingClient.prototype.markRead;
        const configure = MessagingClient.prototype.configureProtocolRuntimeFromPlatform;
        const clients = new WeakMap();
        let serial = 0;
        let originalReader;
        const state = { attempts: [] };
        window.privateReadReplayFixture = state;
        // The old socket may try to recover on its own. Admit a new link when the page configures a replacement SDK.
        MessagingClient.prototype.configureProtocolRuntimeFromPlatform = async function (...args) {
          if (originalReader && this !== originalReader) await window.allowPrivateReadReplayLink();
          return configure.apply(this, args);
        };
        // Observe real Wire2 calls and delay only the already committed first result before it reaches the UI.
        MessagingClient.prototype.markRead = async function (key, sequence) {
          if (key !== conversation || sequence !== position) return original.call(this, key, sequence);
          if (!clients.has(this)) clients.set(this, ++serial);
          const attempt = { client: clients.get(this), key, sequence };
          state.attempts.push(attempt);
          attempt.scope = await this.getConfirmedImScope();
          const receipt = await original.call(this, key, sequence);
          attempt.receipt = receipt;
          if (state.attempts[0] === attempt) {
            originalReader = this;
            await new Promise((_resolve, reject) => {
              state.loseReceipt = () => reject(new Error('The retired link did not deliver its read receipt'));
            });
          }
          return receipt;
        };
      }, { conversation, position });

      const draft = reader.getByRole('textbox', { name: '消息', exact: true });
      await draft.fill('等待已读回执时保留的草稿');
      await sender.getByLabel('消息', { exact: true }).fill('等待重连的真实已读消息');
      await sender.getByRole('button', { name: '发送', exact: true }).click();
      const senderRow = sender.locator(`article[data-message-sequence="${position}"]`);
      await senderRow.getByText('等待重连的真实已读消息', { exact: true }).waitFor();
      await reader.bringToFront();
      await reader.locator(`article[data-message-sequence="${position}"]`).waitFor();
      await reader.waitForFunction(() => typeof window.privateReadReplayFixture.loseReceipt === 'function');
      const reads = () => sql(`SELECT read_inbox_max_conv_seq
        FROM ab_im.im_dialogs WHERE conversation_id='${conversation}' AND user_id=9007199254740994;`);
      assert.equal(await reads(), position);
      const beforeDisconnect = readerLinks;
      assert.equal(typeof closeReaderLink, 'function');
      blockReplacement = true;
      closeReaderLink();
      await reader.waitForFunction(() => window.privateReadReplayFixture.attempts[1]?.receipt !== undefined);
      await reader.getByText('已连接', { exact: true }).waitFor();
      assert.ok(readerLinks > beforeDisconnect, 'the replay must follow a real WSS reconnect');
      const attempts = await reader.evaluate(() => {
        window.privateReadReplayFixture.loseReceipt();
        return window.privateReadReplayFixture.attempts;
      });
      assert.equal(attempts.length, 2);
      const [original, replay] = attempts;
      assert.notEqual(original.client, replay.client);
      assert.ok(original.scope?.appId && original.scope?.userId && original.scope?.deviceRef);
      assert.deepEqual(replay.scope, original.scope);
      assert.deepEqual(attempts.map(({ key, sequence }) => [key, sequence]), [[conversation, position], [conversation, position]]);
      assert.equal(original.receipt.ptsCount, 1);
      assert.equal(replay.receipt.ptsCount, 0);
      assert.equal(replay.receipt.pts, original.receipt.pts);
      assert.equal(await reads(), position);
      assert.equal(await draft.inputValue(), '等待已读回执时保留的草稿');
      assert.equal(await reader.getByText('消息操作失败，请重试。', { exact: true }).count(), 0);
      await senderRow.getByText('已读', { exact: true }).waitFor();
      return { ...build, browserEngine, position, sameAccountAndDevice: true, realGatewayLinks: readerLinks,
        originalPtsCount: 1, replayPtsCount: 0, readCursorUnchangedAfterReplay: true, draftRetained: true };
    } finally {
      await Promise.all([senderContext.close(), readerContext.close()]);
    }
  }, { firstPrivateSequence: firstSequence });
  t.diagnostic(JSON.stringify(report));
});

test('should keep IME candidate keys in the narrow composer and send the committed Chinese text once', { timeout: 140_000 }, async (t) => {
  const report = await withDockerBrowserRuntime(browserEngine, async ({ browser, gatewayOrigin, webOrigin, users, build }) => {
    const [aliceContext, bobContext] = await Promise.all([newLoopbackGatewayContext(browser, webOrigin, gatewayOrigin),
      newLoopbackGatewayContext(browser, webOrigin, gatewayOrigin)]);
    try {
      const alice = await aliceContext.newPage();
      const bob = await bobContext.newPage();
      await alice.setViewportSize({ width: 390, height: 844 });
      for (const [page, user] of [[alice, users[0]], [bob, users[1]]]) {
        await page.goto(webOrigin);
        await signIn(page, user);
      }
      await openPeer(bob, await ownUsername(alice), 'alice');
      await alice.bringToFront();
      await openPeer(alice, await ownUsername(bob), 'bob');

      const composer = alice.getByLabel('消息', { exact: true });
      const ownMessages = alice.getByRole('log', { name: '聊天记录' }).getByRole('article');
      const received = bob.getByRole('log', { name: '聊天记录' }).getByRole('article');
      const address = alice.url();
      const committed = '候选确认后的中文';
      let browserComposition = false;
      await composer.focus();
      if (browserEngine === 'chromium') {
        await composer.evaluate((input) => {
          input.addEventListener('compositionstart', (event) => { input.dataset.started = String(event.isTrusted); }, { once: true });
          input.addEventListener('compositionend', (event) => { input.dataset.committed = event.data; }, { once: true });
        });
        const cdp = await aliceContext.newCDPSession(alice);
        try {
          await cdp.send('Input.imeSetComposition', { text: 'houxuan', selectionStart: 7, selectionEnd: 7 });
          assert.equal(await composer.inputValue(), 'houxuan');
          assert.equal(await composer.getAttribute('data-started'), 'true');
          assert.equal(await ownMessages.count(), 0);
          await cdp.send('Input.insertText', { text: committed });
          assert.equal(await composer.getAttribute('data-committed'), committed);
          browserComposition = true;
        } finally { await cdp.detach(); }
      } else {
        await composer.fill(committed);
        await composer.dispatchEvent('compositionend', { data: committed });
      }

      for (const key of ['Enter', 'Escape']) {
        await composer.evaluate((input, candidate) => {
          const event = new KeyboardEvent('keydown', { key: candidate, bubbles: true, cancelable: true });
          Object.defineProperty(event, 'keyCode', { value: 229 });
          input.dispatchEvent(event);
        }, key);
      }
      assert.equal(alice.url(), address, 'Ending an IME candidate must not navigate away from the private conversation');
      assert.equal(await composer.isVisible(), true);
      assert.equal(await composer.inputValue(), committed);
      assert.equal(await ownMessages.count(), 0);
      assert.equal(await received.count(), 0);

      await composer.press('Shift+Enter');
      assert.equal(await composer.inputValue(), committed + '\n');
      await alice.keyboard.insertText('保留第二行');
      const multilineText = await composer.inputValue();
      await composer.press('Enter');
      await ownMessages.first().waitFor();
      assert.equal(await composer.evaluate((input) => document.activeElement === input), true);
      await bob.bringToFront();
      await received.first().waitFor();
      await ownMessages.first().getByText('已读', { exact: true }).waitFor();
      assert.deepEqual(await received.locator('p').allTextContents(), [multilineText]);
      assert.deepEqual(await ownMessages.locator('p').allTextContents(), [multilineText]);
      assert.equal(await received.first().getAttribute('data-message-sequence'),
        await ownMessages.first().getAttribute('data-message-sequence'));
      await alice.bringToFront();
      await composer.press('Escape');
      await alice.getByRole('navigation', { name: '会话列表' }).waitFor();
      return { ...build, browserEngine, browserComposition, lateCandidateKeysRetainedChat: true, normalEscapeReturnedToList: true,
        shiftEnterPreservedNewline: true, onlyOneMessageDelivered: true, readReceipt: true };
    } finally { await Promise.all([aliceContext.close(), bobContext.close()]); }
  });
  t.diagnostic(JSON.stringify(report));
});

test('should preserve the exact message link through login and keyboard jumps in a fresh Docker stack', { timeout: 140_000 }, async (t) => {
  const firstSequence = 9_007_199_254_741_101n;
  const report = await withDockerBrowserRuntime(browserEngine, async ({ browser, gatewayOrigin, webOrigin, users, build }) => {
    const senderContext = await newLoopbackGatewayContext(browser, webOrigin, gatewayOrigin);
    const readerContext = await newLoopbackGatewayContext(browser, webOrigin, gatewayOrigin);
    try {
      const sender = await senderContext.newPage();
      const reader = await readerContext.newPage();
      await sender.goto(webOrigin);
      await signIn(sender, users[0]);
      await reader.goto(webOrigin);
      await signIn(reader, users[1]);
      await openPeer(sender, await ownUsername(reader), 'bob');
      const text = '通知定位所指向的原消息';
      const sent = await sendText(sender, text);
      assert.equal(await sent.getAttribute('data-message-sequence'), firstSequence.toString());
      await sendText(sender, '原消息之后的文本');
      await sender.waitForURL(/\/im\/c\/conv_[0-9a-f]{64}$/);

      const address = `${sender.url()}#message=${firstSequence}`;
      const listSkip = reader.getByRole('link', { name: '跳转到会话列表' });
      await reader.goto(address);
      await reader.getByRole('heading', { name: '登录消息', exact: true }).waitFor();
      const loginHistoryLength = await reader.evaluate(() => history.length);
      await listSkip.press('Enter');
      assert.equal(reader.url(), address);
      assert.equal(await reader.evaluate(() => history.length), loginHistoryLength);

      await signIn(reader, users[1]);
      const timeline = reader.getByRole('log', { name: '聊天记录' });
      const exactMessage = timeline.locator(`[data-message-sequence="${firstSequence}"]`);
      await exactMessage.getByText(text, { exact: true }).waitFor();
      await reader.waitForFunction((sequence) => document.activeElement?.dataset.messageSequence === sequence, firstSequence.toString());
      const chatHistoryLength = await reader.evaluate(() => history.length);
      await listSkip.press('Enter');
      assert.equal(await reader.evaluate(() => document.activeElement?.id), 'conversation-list');
      assert.equal(reader.url(), address);
      assert.equal(await reader.evaluate(() => history.length), chatHistoryLength);

      await reader.getByRole('heading', { name: 'alice', exact: true }).focus();
      await reader.keyboard.press('Tab');
      const composerSkip = reader.getByRole('link', { name: '跳转到消息输入框' });
      assert.equal(await composerSkip.evaluate((link) => link === document.activeElement), true);
      await reader.keyboard.press('Enter');
      await sendConsecutiveTexts(reader, ['从消息定位直接输入的回信']);
      await sender.getByRole('log', { name: '聊天记录' }).getByText('从消息定位直接输入的回信', { exact: true }).waitFor();
      assert.equal(reader.url(), address);
      assert.equal(await reader.evaluate(() => history.length), chatHistoryLength);
      return { ...build, browserEngine, fullWidthSequence: firstSequence.toString(), loginLocatorPreserved: true,
        selectedMessageFocused: true, desktopListFocus: true, composerFocus: true, returnTextReceived: true };
    } finally {
      await senderContext.close();
      await readerContext.close();
    }
  }, { firstPrivateSequence: firstSequence });
  t.diagnostic(JSON.stringify(report));
});

test('should recreate the full local Docker stack and verify private conversation delivery and restoration', { timeout: 240_000 }, async (t) => {
  const attempts = [];
  let previous;
  for (let index = 0; index < 2; index++) {
    const attempt = await withDockerBrowserRuntime(browserEngine, async ({ browser, build, users, webOrigin, storageOrigin, gatewayOrigin }) => {
      const { project } = build;
      assert.equal((await fetch(`${storageOrigin}/minio/health/live`)).status, 200);
      const { stdout } = await run('docker', ['ps', '--filter', `label=com.docker.compose.project=${project}`,
        '--format', '{{.Label "com.docker.compose.service"}}'], { timeout: 5000 });
      assert.deepEqual(stdout.trim().split('\n').sort(), ['minio', 'postgres', 'redis', 'runtime']);
      const passwords = users.map(({ password }) => password);
      assert.equal(new Set(passwords).size, 3);
      if (previous) assert.ok(passwords.every((password) => !previous.includes(password)), 'new run needs fresh passwords');
      previous = passwords;
      assert.equal(browser.browserType().name(), browserEngine);
      const pages = [];
      for (const user of users) {
        const context = await newLoopbackGatewayContext(browser, webOrigin, gatewayOrigin);
        const page = await context.newPage();
        page.setDefaultTimeout(12_000);
        await page.goto(webOrigin);
        await signIn(page, user);
        pages.push(page);
      }
      assert.equal(new Set(await Promise.all(pages.map(ownUsername))).size, 3);
      const [alice, bob, outsider] = pages;
      const attachmentUploadOrigin = await alice.evaluate(async () => {
        const config = await fetch('/api/im-auth/config', {
          method: 'POST', headers: { 'content-type': 'application/json' }, body: '{}',
        });
        return (await config.json()).attachmentUploadOrigin;
      });
      assert.equal(attachmentUploadOrigin, storageOrigin);
      assert.equal(await alice.locator('.conversation-row').count(), 0);
      const text = index === 0 ? 'Docker 独立环境你好' : 'Docker 重新启动后你好';
      const response = index === 0 ? '收到这条独立环境消息' : '重启后的消息已收到';
      const bobUsername = await ownUsername(bob);
      await openPeer(alice, bobUsername, 'bob');
      await alice.getByRole('button', { name: '联系人资料', exact: true }).click();
      const profile = alice.getByRole('dialog', { name: '联系人资料' });
      await profile.getByText(bobUsername, { exact: true }).waitFor();
      await profile.getByText('bob', { exact: true }).waitFor();
      await profile.getByRole('button', { name: '关闭', exact: true }).click();
      await profile.waitFor({ state: 'detached' });
      await openPeer(bob, await ownUsername(alice), 'alice');
      await alice.bringToFront();
      const sent = await sendText(alice, text);
      await bob.bringToFront();
      const inbound = bob.getByRole('article', { name: '收到的消息' }).filter({ hasText: text });
      await inbound.getByText(text, { exact: true }).waitFor();
      const firstSequence = await inbound.getAttribute('data-message-sequence');
      assert.match(firstSequence, /^[1-9]\d*$/);
      assert.equal(await sent.getAttribute('data-message-sequence'), firstSequence);
      await sent.getByText('已读', { exact: true }).waitFor();

      const acknowledged = await sendText(bob, response);
      await alice.bringToFront();
      const inboundResponse = alice.getByRole('article', { name: '收到的消息' }).filter({ hasText: response });
      await inboundResponse.getByText(response, { exact: true }).waitFor();
      const secondSequence = await inboundResponse.getAttribute('data-message-sequence');
      assert.equal(secondSequence, String(BigInt(firstSequence) + 1n));
      await acknowledged.getByText('已读', { exact: true }).waitFor();

      const consecutive = ['连续消息一', '连续消息二 👋', '连续消息三'];
      await alice.getByRole('textbox', { name: '消息', exact: true }).focus();
      await sendConsecutiveTexts(alice, consecutive);
      await bob.bringToFront();
      const bobHistory = bob.getByRole('log', { name: '聊天记录' });
      await bobHistory.getByText(consecutive.at(-1), { exact: true }).waitFor();
      assert.deepEqual(await bobHistory.locator('article p').allTextContents(), [text, response, ...consecutive]);
      const positions = consecutive.map((_, index) => String(BigInt(secondSequence) + BigInt(index + 1)));
      for (const [index, body] of consecutive.entries()) {
        const received = bobHistory.getByRole('article').filter({ hasText: body });
        assert.equal(await received.getAttribute('data-message-sequence'), positions[index]);
      }
      await alice.getByRole('article').filter({ hasText: consecutive.at(-1) }).getByText('已读', { exact: true }).waitFor();

      await alice.waitForURL(/\/im\/c\/conv_[0-9a-f]{64}$/);
      const address = alice.url();
      await alice.setViewportSize({ width: 390, height: 844 });
      await alice.reload();
      await signIn(alice, users[0]);
      await sent.getByText(text, { exact: true }).waitFor();
      await inboundResponse.getByText(response, { exact: true }).waitFor();
      assert.equal(await sent.getAttribute('data-message-sequence'), firstSequence);
      assert.equal(await inboundResponse.getAttribute('data-message-sequence'), secondSequence);
      const restored = alice.getByRole('log', { name: '聊天记录' }).getByRole('article');
      assert.deepEqual(await restored.locator('p').allTextContents(), [text, response, ...consecutive]);
      assert.deepEqual(await restored.evaluateAll((rows) => rows.map((row) => row.dataset.messageSequence)),
        [firstSequence, secondSequence, ...positions]);
      assert.equal(alice.url(), address);

      await outsider.goto(address);
      await signIn(outsider, users[2]);
      await outsider.getByRole('alert').getByText('当前账号无法打开此会话链接。', { exact: true }).waitFor();
      assert.equal(await outsider.getByRole('article').count(), 0);

      const again = '第二台设备退出后，第一台仍可收发';
      await checkIndependentDeviceLogout({ browser, webOrigin, gatewayOrigin, address, users,
        initialMessage: text, peerUsername: bobUsername, firstUsername: await ownUsername(alice), nextUsername: await ownUsername(outsider),
        whileLoggedOut: async () => {
          await alice.bringToFront();
          const row = await sendText(alice, again);
          await bob.bringToFront();
          await bobHistory.getByText(again, { exact: true }).waitFor();
          await row.getByText('已读', { exact: true }).waitFor();
        } });
      return { ...build, browserEngine, accountCount: users.length,
        contactProfileVerified: true, bidirectionalText: true, readReceipts: true,
        consecutiveSendCount: 3, mobileReloginRestoredHistory: true, unauthorizedLinkDenied: true,
        secondDeviceAuthRevokedAfterLostResponse: true, primaryDeviceDeliveryAndReadPreserved: true,
        accountSwitchOnSameDeviceIsolated: true };
    });
    attempts.push(attempt);
  }
  t.diagnostic(JSON.stringify({ dockerAcceptance: attempts }));
});

test('should send a private reply from the browser in a fresh Linux Docker stack', {
  skip: process.env.IM_VERIFY_DOCKER_CONTENT !== '1', timeout: 180_000,
}, async (t) => {
  requireBrowserSdkExports('Docker 浏览器私聊回复', ['queueWire2TextReply']);
  const report = await withDockerBrowserRuntime(browserEngine, async (fixture) => {
    const result = await checkBrowserPrivateReply(fixture);
    const stored = await fixture.sql(`SELECT string_agg(concat_ws(':', conv_seq, reply_count, as_of_conv_seq), '|' ORDER BY conv_seq)
      FROM ab_im.im_messages WHERE conversation_id = 'dm:9007199254740993:9007199254740994';`);
    assert.equal(stored, `${result.originalSequence}:1:${result.replySequence}|${result.replySequence}:0:0`);
    return { ...fixture.build, browserEngine, ...result, storedReplyAnnotation: true };
  }, { firstPrivateSequence: firstBrowserReplySequence });
  t.diagnostic(JSON.stringify(report));
});

/** Verifies the Linux Auth routes and device revocation against one clean Compose project. */
async function verifyDockerDeviceLogout(t, dropLogoutResponse = false) {
  const report = await withDockerBrowserRuntime(browserEngine, async ({ browser, webOrigin, gatewayOrigin, users, build }) => {
    const { stdout: routes } = await run('docker', ['exec', `${build.project}-runtime-1`, 'mp-server', 'routes', '--json'], { timeout: 5000 });
    const registered = new Set(JSON.parse(routes).map(({ id }) => id));
    const deviceRoutes = ['oauth.session.devices', 'oauth.session.devices.logout'];
    for (const route of deviceRoutes) assert.ok(registered.has(route), `The Linux Auth binary must register ${route}`);
    const result = await checkManagedDeviceLogout({ browser, webOrigin, gatewayOrigin, accounts: users, dropLogoutResponse,
      reportPhase: (phase) => t.diagnostic(`device_logout_phase ${phase}`) });
    assert.equal(result.engine, browserEngine);
    assert.equal(result.lostLogoutResponseReconciled, dropLogoutResponse);
    return { ...build, deviceRoutes, ...result };
  });
  t.diagnostic(JSON.stringify(report));
}

const deviceLogoutOptions = { skip: process.env.IM_VERIFY_DOCKER_DEVICES !== '1', timeout: 180_000 };
test('should remotely log out only the selected device in a fresh Linux Docker stack', deviceLogoutOptions,
  (t) => verifyDockerDeviceLogout(t));
test('should reconcile a committed remote device logout with a lost response in a fresh Linux Docker stack', deviceLogoutOptions,
  (t) => verifyDockerDeviceLogout(t, true));

test('should dispatch encrypted offline Web Push in a fresh Linux Docker stack', {
  skip: process.env.IM_DOCKER_WEB_PUSH !== '1', timeout: 180_000,
}, async (t) => {
  const report = await withDockerBrowserRuntime(browserEngine, async ({ browser, build, users, webOrigin, gatewayOrigin, pushOrigin, receiptDirectory }) => {
    const config = await fetch(`${webOrigin}/api/im-auth/config`, {
      method: 'POST', headers: { 'content-type': 'application/json', origin: webOrigin }, body: '{}',
    });
    assert.equal(config.status, 200);
    assert.equal((await config.json()).browserPush, true, 'the running Linux Auth host must advertise Web Push');
    assert.match(pushOrigin, /^https:\/\/localhost:\d+$/);
    const senderContext = await newLoopbackGatewayContext(browser, webOrigin, gatewayOrigin);
    const recipientContext = await newLoopbackGatewayContext(browser, webOrigin, gatewayOrigin);
    const sender = await senderContext.newPage();
    const recipient = await recipientContext.newPage();
    await sender.goto(webOrigin);
    await recipient.goto(webOrigin);
    await signIn(sender, users[0]);
    const [issued] = await Promise.all([
      recipient.waitForResponse((response) => new URL(response.url()).pathname === '/api/im-auth/sessions'),
      signIn(recipient, users[1]),
    ]);
    assert.equal(issued.status(), 200);
    const { deviceSession } = await issued.json();
    const receiver = createECDH('prime256v1');
    const auth = randomBytes(16);
    const version = randomUUID();
    const enable = await recipient.request.post(`${webOrigin}/api/im-auth/web-push/subscription`, {
      headers: { origin: webOrigin }, data: { action: 'enable', deviceSession, version, endpoint: `${pushOrigin}/recipient`,
        p256dh: receiver.generateKeys().toString('base64url'), auth: auth.toString('base64url') },
    });
    assert.equal(enable.status(), 200);
    assert.equal((await enable.json()).version, version);
    await openPeer(sender, await ownUsername(recipient), 'bob');
    await openPeer(recipient, await ownUsername(sender), 'alice');

    /** Reads the encrypted provider transcript from the disposable Compose receipt directory. */
    const posts = async () => (await readFile(path.join(receiptDirectory, 'push-requests.jsonl'), 'utf8')).trim()
      .split('\n').filter(Boolean).map((line) => JSON.parse(line));
    /** Waits for the actual HTTPS request rather than relying on a sender-side enqueue. */
    const waitForPosts = async (count) => {
      const deadline = Date.now() + 14_000;
      while (Date.now() < deadline) {
        const observed = await posts();
        if (observed.length >= count) return observed;
        await delay(100);
      }
      assert.fail(`The local provider did not observe ${count} Web Push requests`);
    };

    const online = 'Linux 在线时由 Wire2 收到消息';
    await sendText(sender, online);
    await recipient.getByRole('log', { name: '聊天记录' }).getByText(online, { exact: true }).waitFor();
    assert.deepEqual(await posts(), []);
    await recipient.close();
    await delay(600);

    const offline = 'Linux 离线消息正文只在聊天中可见';
    const sent = await sendText(sender, offline);
    const sequence = await sent.getAttribute('data-message-sequence');
    assert.match(sequence ?? '', /^[1-9]\d*$/);
    await sender.waitForURL(/\/im\/c\/conv_[0-9a-f]{64}$/);
    const conversationLink = new URL(sender.url()).pathname.split('/').at(-1);
    const observed = await waitForPosts(2);
    assert.deepEqual(observed.map(({ url, status }) => [url, status]), [['/recipient', 503], ['/recipient', 201]]);
    for (const post of observed) {
      const opened = openPush({ ...post, body: Buffer.from(post.body, 'base64') }, receiver, auth);
      assert.deepEqual(opened, { version, sequence, conversationLink, sessionRef: opened.sessionRef });
      assert.match(opened.sessionRef, /^conv_[0-7][0-9A-HJKMNP-TV-Z]{25}$/);
    }
    const expired = 'Linux 测试推送端点过期';
    await sendText(sender, expired);
    assert.equal((await waitForPosts(3))[2].status, 410);
    const deadline = Date.now() + 8000;
    let retired = false;
    while (Date.now() < deadline && !retired) {
      const status = await sender.request.post(`${webOrigin}/api/im-auth/web-push/subscription`, {
        headers: { origin: webOrigin }, data: { action: 'status', deviceSession },
      });
      assert.equal(status.status(), 200);
      retired = (await status.json()).enabled === false;
      if (!retired) await delay(100);
    }
    assert.equal(retired, true, 'provider 410 must retire this subscription');
    await sendText(sender, '端点失效后不再派发');
    await delay(800);
    assert.equal((await posts()).length, 3);
    const { project, imageId, browserVersion } = build;
    return { project, imageId, browserEngine, browserVersion,
      onlineViaWire2: true, offlineRetried: true, encryptedCoordinatesOnly: true, retiredAfter410: true };
  });
  t.diagnostic(JSON.stringify(report));
});

/** Recovers a committed logout with a missing reply on another browser enrollment. */
async function checkIndependentDeviceLogout({ browser, webOrigin, gatewayOrigin, address, users,
  initialMessage, peerUsername, firstUsername, nextUsername, whileLoggedOut }) {
  const context = await newLoopbackGatewayContext(browser, webOrigin, gatewayOrigin);
  try {
    const page = await context.newPage();
    const sockets = watchGateway(page, gatewayOrigin);
    const inspectUrl = `${webOrigin}/api/im-auth/sessions/inspect`;
    const logoutUrl = `${webOrigin}/api/im-auth/sessions/logout`;
    /** Gets the Auth binding using only the credential issued to this disposable browser. */
    const inspect = (deviceSession) => page.request.post(inspectUrl, { headers: { origin: webOrigin }, data: { deviceSession } });
    /** Uses the primary login form and obtains the credential from its actual session response. */
    const signInDevice = async (user) => {
      await page.goto(address);
      const issued = page.waitForResponse((response) => new URL(response.url()).pathname === '/api/im-auth/sessions');
      await signIn(page, user);
      return (await (await issued).json()).deviceSession;
    };

    const previous = await signInDevice(users[0]);
    assert.equal(await ownUsername(page), firstUsername);
    const initial = await inspect(previous);
    assert.equal(initial.status(), 200);
    const { deviceKeyRef, userRef } = await initial.json();
    const history = page.getByRole('log', { name: '聊天记录' });
    await history.getByText(initialMessage, { exact: true }).waitFor();
    await page.getByRole('textbox', { name: '消息', exact: true }).fill('第二台设备的原账号草稿');
    assert.equal(sockets.length, 1);

    await page.route(logoutUrl, async (route) => {
      assert.ok(route.request().postDataJSON().deviceSession === previous, 'Logout must revoke the second device credential');
      assert.equal((await route.fetch()).status(), 200);
      await route.abort('failed');
    });
    const inspection = page.waitForResponse((response) => response.url() === inspectUrl && response.status() === 401);
    await page.getByRole('button', { name: '退出登录', exact: true }).click();
    await inspection;
    await page.getByRole('heading', { name: '登录消息' }).waitFor();
    if (!sockets[0].isClosed()) await once(sockets[0], 'close', { signal: AbortSignal.timeout(10_000) });
    assert.equal(await history.count(), 0);
    assert.equal((await inspect(previous)).status(), 401);
    await whileLoggedOut();

    const next = await signInDevice(users[2]);
    assert.equal(await ownUsername(page), nextUsername);
    assert.ok(next !== previous, 'Sign-in must issue a fresh device credential');
    const switched = await inspect(next);
    assert.equal(switched.status(), 200);
    const identity = await switched.json();
    assert.equal(identity.deviceKeyRef, deviceKeyRef);
    assert.notEqual(identity.userRef, userRef);
    await page.getByRole('alert').getByText('当前账号无法打开此会话链接。', { exact: true }).waitFor();
    assert.equal(await page.getByRole('article').count(), 0);
    assert.equal(await page.getByRole('textbox', { name: '消息', exact: true }).count(), 0);
    await openPeer(page, peerUsername, 'bob');
    assert.equal(await page.getByRole('textbox', { name: '消息', exact: true }).inputValue(), '');
    assert.equal(await history.getByRole('article').count(), 0);
    assert.equal((await inspect(previous)).status(), 401);
  } finally { await context.close(); }
}

/** Sends from the public composer and waits for the committed row in the same page. */
async function sendText(page, body) {
  const composer = page.getByLabel('消息', { exact: true });
  await composer.fill(body);
  await page.getByRole('button', { name: '发送', exact: true }).click();
  assert.equal(await composer.evaluate((input) => input === document.activeElement), true);
  const row = page.getByRole('article', { name: '我发送的消息' }).filter({ hasText: body });
  await row.getByText(body, { exact: true }).waitFor();
  return row;
}
