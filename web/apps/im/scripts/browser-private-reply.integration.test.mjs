import assert from 'node:assert/strict';
import { mkdir, writeFile } from 'node:fs/promises';
import path from 'node:path';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';
import { v7 as uuidv7 } from 'uuid';
import { login, openPeer, ownUsername, signIn, startFullWidthGateway } from './browser-dm-fixture.mjs';
import { newLoopbackGatewayContext } from './browser-test-engine.mjs';
import { withLocalBrowserRuntime } from './local-browser-fixture.mjs';
import { credentialProxy, enroll, runProbe } from './native-group-fixture.mjs';
import { requireBrowserSdkExports } from './browser-sdk-requirements.mjs';
import { checkBrowserPrivateReply, firstBrowserReplySequence } from './browser-private-reply-fixture.mjs';

test('should display and jump to an exact private reply queued through the shared native outbox', { timeout: 180_000 }, async () => {
  const binary = process.env.IM_NATIVE_REPLY_PROBE_BIN;
  assert.ok(binary, 'explicit compiled native reply probe required');
  const firstSequence = 9007199254741001n;
  await withLocalBrowserRuntime(async ({ browser, webOrigin, runtime, additional }) => {
    const proxy = await credentialProxy(runtime);
    const [aliceUser, bobUser] = runtime.receipt.users;
    let alice;
    let bob;
    try {
      alice = await login(browser, webOrigin, aliceUser);
      bob = await login(browser, webOrigin, bobUser);
      const aliceName = await ownUsername(alice.page);
      const bobName = await ownUsername(bob.page);
      await openPeer(alice.page, bobName, 'bob');
      await openPeer(bob.page, aliceName, 'alice');
      const original = '这是原消息';
      const reply = '收到这条消息';
      await alice.page.getByLabel('消息', { exact: true }).fill(original);
      await alice.page.getByRole('button', { name: '发送', exact: true }).click();
      const bobLog = bob.page.getByRole('log', { name: '聊天记录' });
      await bobLog.getByText(original, { exact: true }).waitFor();
      const target = await bobLog.getByRole('article').getAttribute('data-message-sequence');
      assert.equal(target, String(firstSequence));

      const device = await enroll(runtime, bobUser);
      const receipt = await runProbe(binary, {
        ...device, auth_proxy: proxy.origin, gateway: additional.origin.replace('https:', 'wss:') + '/ws/integrated',
        app_ref: runtime.receipt.host_ref, storage_root: path.join(runtime.directory, 'native-private-reply'),
        conversation: 'dm:9007199254740993:9007199254740994', operation: uuidv7(),
        target_sequence: target, text: reply,
      }, path.join(runtime.directory, 'gateway-cert.pem'), 'native-private-reply');
      assert.equal(receipt.target_sequence, target);
      assert.equal(receipt.reply_sequence, String(firstSequence + 1n));
      assert.equal(receipt.retry_retained_receipt, true);
      assert.equal(receipt.outbox_reopened, true);
      assert.equal(receipt.changed_target_rejected, true);

      const aliceLog = alice.page.getByRole('log', { name: '聊天记录' });
      await alice.page.bringToFront();
      const received = aliceLog.getByRole('article', { name: '收到的消息' }).filter({ hasText: reply });
      await received.getByText(reply, { exact: true }).waitFor();
      assert.equal(await received.getAttribute('data-message-sequence'), receipt.reply_sequence);
      await received.getByRole('button', { name: `跳转到原消息：${original}`, exact: true }).click();
      assert.equal(await aliceLog.getByRole('article', { name: '我发送的消息' })
        .evaluate((element) => element === document.activeElement), true);
      await bobLog.getByRole('article', { name: '我发送的消息' }).filter({ hasText: reply }).getByText('已读', { exact: true }).waitFor();
      assert.equal(await aliceLog.getByRole('article').count(), 2);
      assert.equal(await bobLog.getByRole('article').count(), 2);

      const output = new URL('../../../../output/standalone-web-im/', import.meta.url);
      await mkdir(output, { recursive: true });
      await writeFile(new URL('native-private-reply-receipt.json', output), `${JSON.stringify({
        ...receipt, browser_received: true, jumped_to_original: true, peer_read_receipt: true, duplicate_count: 0,
        checked_at: new Date().toISOString(),
      }, null, 2)}\n`);
    } finally {
      try { await Promise.all([alice?.context.close(), bob?.context.close()]); }
      finally { await proxy.stop(); }
    }
  }, { setupRuntime: (options) => startFullWidthGateway(options, firstSequence) });
});

test('should follow a native reply to an original beyond the latest browser history page', { timeout: 180_000 }, async (t) => {
  const binary = process.env.IM_NATIVE_REPLY_PROBE_BIN;
  assert.ok(binary, 'explicit compiled native reply probe required');
  const browserEngine = process.env.MP_BROWSER_ENGINE ?? 'chromium';
  const first = 9007199254741001n;
  await withLocalBrowserRuntime(async ({ browser, webOrigin, runtime, additional }) => {
    assert.equal(browser.browserType().name(), browserEngine);
    const proxy = await credentialProxy(runtime);
    const contexts = [];
    try {
      const [aliceUser, bobUser] = runtime.receipt.users;
      const pages = [];
      for (const user of [aliceUser, bobUser]) {
        const context = await newLoopbackGatewayContext(browser, webOrigin, additional.origin);
        contexts.push(context);
        const page = await context.newPage();
        await page.goto(webOrigin);
        await signIn(page, user);
        pages.push(page);
      }
      const [alice, bob] = pages;
      await openPeer(alice, await ownUsername(bob), 'bob');
      const original = '已经翻出首屏的原消息';
      const reply = '跨页引用的回复';
      const draft = alice.getByLabel('消息', { exact: true });
      const send = async (text) => {
        await draft.fill(text);
        await draft.press('Enter');
        await alice.waitForFunction(() => document.querySelector('#message-draft')?.value === '');
      };
      const history = alice.getByRole('log', { name: '聊天记录' });
      await send(original);
      await history.locator(`[data-message-sequence="${first}"]`).getByText(original, { exact: true }).waitFor();
      for (let index = 1; index <= 51; index += 1) await send(`回复前的消息 ${index}`);
      await history.locator(`[data-message-sequence="${first + 51n}"]`).getByText('回复前的消息 51', { exact: true }).waitFor();

      const device = await enroll(runtime, bobUser);
      const receipt = await runProbe(binary, {
        ...device, auth_proxy: proxy.origin, gateway: additional.origin.replace('https:', 'wss:') + '/ws/integrated',
        app_ref: runtime.receipt.host_ref, storage_root: path.join(runtime.directory, 'native-private-reply-older'),
        conversation: 'dm:9007199254740993:9007199254740994', operation: uuidv7(), target_sequence: String(first), text: reply,
      }, path.join(runtime.directory, 'gateway-cert.pem'), 'native-private-reply');
      assert.equal(receipt.reply_sequence, String(first + 52n));
      assert.equal(receipt.retry_retained_receipt, true);
      await history.getByText(reply, { exact: true }).waitFor();
      await alice.waitForURL(/\/im\/c\/conv_[0-9a-f]{64}$/);
      const address = alice.url();
      await alice.setViewportSize({ width: 390, height: 844 });
      await alice.reload();
      await signIn(alice, aliceUser);
      const latestReply = history.getByRole('article', { name: '收到的消息' }).filter({ hasText: reply });
      await latestReply.waitFor();
      assert.equal(await history.getByText(original, { exact: true }).count(), 0);
      await draft.fill('跨页阅读仍保留的草稿');
      await latestReply.getByRole('button', { name: /跳转到原消息/ }).press('Enter');
      await history.getByText(original, { exact: true }).waitFor();
      await alice.waitForFunction((sequence) => document.activeElement?.dataset.messageSequence === sequence, String(first));
      assert.equal(await draft.inputValue(), '跨页阅读仍保留的草稿');
      assert.equal(alice.url(), address);
      await alice.getByRole('button', { name: '返回最新', exact: true }).click();
      await latestReply.waitFor();
      assert.equal(await history.getByText(original, { exact: true }).count(), 0);
      t.diagnostic(JSON.stringify({ browserEngine, originalSequence: String(first), replySequence: receipt.reply_sequence,
        laterMessagesBeforeReply: 51, originalAbsentFromLatest: true, exactKeyboardFocus: true,
        draftPreserved: true, sameConversation: true, returnLatest: true, durableNativeReceipt: receipt.retry_retained_receipt }));
    } finally {
      try { await Promise.all(contexts.map((context) => context.close())); }
      finally { await proxy.stop(); }
    }
  }, { browserEngine, staticWebDirectory: fileURLToPath(new URL('../dist', import.meta.url)),
    setupRuntime: (options) => startFullWidthGateway(options, first) });
});

test('should send a private reply from the browser through its durable SDK queue', {
  timeout: 180_000, skip: process.env.IM_VERIFY_BROWSER_REPLY !== '1',
}, async () => {
  requireBrowserSdkExports('浏览器私聊回复', ['queueWire2TextReply']);
  const browserEngine = process.env.MP_BROWSER_ENGINE ?? 'chromium';
  await withLocalBrowserRuntime(({ browser, webOrigin, runtime, additional }) => checkBrowserPrivateReply({
    browser, webOrigin, gatewayOrigin: additional.origin, users: runtime.receipt.users,
  }), { browserEngine, setupRuntime: (options) => startFullWidthGateway(options, firstBrowserReplySequence) });
});
