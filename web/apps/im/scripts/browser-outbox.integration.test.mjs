import assert from 'node:assert/strict';
import { once } from 'node:events';
import { connect, createServer } from 'node:net';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';
import { newLoopbackGatewayContext } from './browser-test-engine.mjs';
import { withLocalBrowserRuntime } from './local-browser-fixture.mjs';
import { startLocalGatewayRuntime } from './local-gateway-runtime.mjs';

/** Signs in through the UI without exposing SDK handles or bypassing device proof. */
async function signIn(page, user) {
  await page.getByLabel('账号', { exact: true }).fill(user.login_id);
  await page.getByLabel('密码', { exact: true }).fill(user.password);
  await page.getByRole('button', { name: '登录', exact: true }).click();
  await page.getByText('已连接', { exact: true }).waitFor();
  await page.waitForFunction(() => /^[a-z0-9]{16}$/.test(document.querySelector('.public-username-label input')?.value ?? ''));
}

/** Opens the server-verified public search result in the current application. */
async function openUser(page, username, nickname) {
  await page.getByRole('button', { name: '新建会话', exact: true }).click();
  await page.getByRole('searchbox', { name: '搜索用户' }).fill(username);
  await page.getByRole('button', { name: '搜索', exact: true }).click();
  await page.getByRole('button', { name: `与 ${nickname} 聊天`, exact: true }).click();
  await page.getByRole('dialog').waitFor({ state: 'hidden' });
}

/** Inspects committed queue metadata read-only; message contents and credentials stay inside the browser. */
async function inspectOutbox(query) {
  const rows = [];
  for (const { name } of await indexedDB.databases()) {
    if (!name?.startsWith('imq::v1::')) continue;
    const database = await new Promise((resolve, reject) => {
      const request = indexedDB.open(name);
      request.onsuccess = () => resolve(request.result);
      request.onerror = () => reject(request.error);
    });
    try {
      const entries = await new Promise((resolve, reject) => {
        const request = database.transaction('outbox', 'readonly').objectStore('outbox').getAll();
        request.onsuccess = () => resolve(request.result);
        request.onerror = () => reject(request.error);
      });
      rows.push(...entries.map((entry) => ({ clientId: entry.clientId, randomId: entry.randomId,
        queued: typeof entry.pending === 'string', acknowledged: Array.isArray(entry.receipt) || entry.receipt instanceof Uint8Array })));
    } finally { database.close(); }
  }
  if (!query) return rows;
  return rows.some((row) => row.clientId === query.clientId && row.queued === query.queued && row.acknowledged === query.acknowledged);
}

test('should retain confirmed history and retry an uncommitted send after the gateway database recovers', { timeout: 120_000 }, async (t) => {
  const browserEngine = process.env.MP_BROWSER_ENGINE ?? 'chromium';
  await withLocalBrowserRuntime(async ({ browser, webOrigin, runtime, additional }) => {
    const sender = await newLoopbackGatewayContext(browser, webOrigin, additional.origin);
    const recipient = await newLoopbackGatewayContext(browser, webOrigin, additional.origin);
    try {
      const alice = await sender.newPage();
      const bob = await recipient.newPage();
      for (const [index, page] of [alice, bob].entries()) {
        await page.goto(webOrigin);
        await signIn(page, runtime.receipt.users[index]);
      }
      const aliceUsername = await alice.getByLabel('我的用户名', { exact: true }).inputValue();
      const bobUsername = await bob.getByLabel('我的用户名', { exact: true }).inputValue();
      await openUser(alice, bobUsername, 'bob');
      await openUser(bob, aliceUsername, 'alice');
      const confirmed = '数据库中断前的已确认消息';
      const pending = '数据库中断期间等待发送';
      const draft = '等候期间保留的新草稿';
      const aliceInput = alice.getByLabel('消息', { exact: true });
      const aliceHistory = alice.getByRole('log', { name: '聊天记录' });
      const bobHistory = bob.getByRole('log', { name: '聊天记录' });
      const visibleConfirmed = aliceHistory.getByRole('article').filter({ hasText: confirmed });
      const pendingOnBob = bobHistory.getByRole('article').filter({ hasText: pending });
      await bob.getByLabel('消息', { exact: true }).fill(confirmed);
      await bob.getByRole('button', { name: '发送', exact: true }).click();
      await alice.bringToFront();
      await visibleConfirmed.waitFor();
      const confirmedSequence = await visibleConfirmed.getAttribute('data-message-sequence');
      assert.match(confirmedSequence, /^[1-9]\d*$/);
      await bobHistory.getByRole('article').filter({ hasText: confirmed }).getByText('已读', { exact: true }).waitFor();

      const closedDatabaseConnections = await additional.databaseLink.interrupt();
      assert.ok(closedDatabaseConnections > 0, 'the gateway must have real PostgreSQL connections to interrupt');
      await aliceInput.fill(pending);
      await alice.getByRole('button', { name: '发送', exact: true }).click();
      await alice.locator('.composer-hint').getByText('正在发送消息…', { exact: true }).waitFor();
      const [queued] = await alice.evaluate(inspectOutbox);
      assert.match(queued.clientId, /^[0-9a-f]{64}:[0-9a-f-]{36}$/);
      assert.match(queued.randomId, /^[0-9a-f]{64}:[1-9]\d{0,18}$/);
      const [accountScope, randomId] = queued.randomId.split(':');
      assert.ok(queued.clientId.startsWith(`${accountScope}:`));
      assert.equal(queued.queued, true);
      assert.equal(queued.acknowledged, false);
      assert.equal(await visibleConfirmed.getAttribute('data-message-sequence'), confirmedSequence);
      assert.equal(await pendingOnBob.count(), 0);
      const countMessage = () => additional.sql(`SELECT count(*) FROM ab_im.im_messages WHERE random_id=${randomId};`);
      assert.equal(await countMessage(), '0');
      await aliceInput.fill(draft);

      additional.databaseLink.restore();
      await bob.bringToFront();
      await pendingOnBob.waitFor({ timeout: 25_000 });
      await aliceHistory.getByRole('article').filter({ hasText: pending }).getByText('已读', { exact: true }).waitFor();
      await alice.waitForFunction(inspectOutbox, { clientId: queued.clientId, queued: false, acknowledged: true });
      assert.deepEqual(await alice.evaluate(inspectOutbox), [{ ...queued, queued: false, acknowledged: true }]);
      assert.equal(await countMessage(), '1');
      assert.equal(await pendingOnBob.count(), 1);
      assert.equal(await visibleConfirmed.getAttribute('data-message-sequence'), confirmedSequence);
      assert.equal(await aliceInput.inputValue(), draft);
      t.diagnostic(JSON.stringify({ browserEngine, closedDatabaseConnections, realAuthAndWire2: true,
        historySequenceRetained: true, databaseRowsDuringOutage: 0, committedRowsAfterRecovery: 1,
        durableIdReused: true, readReceiptAfterRecovery: true, draftRetained: true }));
    } finally { await Promise.all([sender.close(), recipient.close()]); }
  }, { browserEngine, staticWebDirectory: fileURLToPath(new URL('../dist', import.meta.url)), async setupRuntime(options) {
    const databaseLink = await createInterruptibleDatabaseLink(options.databaseUrl);
    try {
      const gateway = await startLocalGatewayRuntime({ ...options, databaseUrl: databaseLink.url });
      return { ...gateway, databaseLink, sql: options.sql,
        async stop() {
          try { await gateway.stop(); } finally { await databaseLink.stop(); }
        } };
    } catch (error) {
      await databaseLink.stop();
      throw error;
    }
  } });
});

/** Forwards only the isolated gateway's local PostgreSQL sockets and can sever them on command. */
async function createInterruptibleDatabaseLink(upstreamUrl) {
  const target = new URL(upstreamUrl);
  assert.equal(target.hostname, '127.0.0.1');
  assert.match(target.pathname, /^\/web_im_browser_[a-f0-9]{32}$/);
  const port = Number(target.port);
  assert.ok(port > 0);
  const sockets = new Set();
  let interrupted = false;
  const server = createServer((client) => {
    if (interrupted) {
      client.destroy();
      server.emit('rejectedConnection');
      return;
    }
    const database = connect({ host: target.hostname, port });
    sockets.add(client);
    client.on('error', () => database.destroy());
    database.on('error', () => client.destroy());
    client.once('close', () => { sockets.delete(client); database.destroy(); });
    database.once('close', () => client.destroy());
    client.pipe(database).pipe(client);
  });
  server.listen(0, '127.0.0.1');
  await once(server, 'listening');
  const proxy = new URL(target);
  proxy.port = String(server.address().port);
  return {
    url: proxy.href,
    async interrupt() {
      interrupted = true;
      const rejected = once(server, 'rejectedConnection', { signal: AbortSignal.timeout(10_000) });
      const count = sockets.size;
      for (const socket of sockets) socket.destroy();
      await rejected;
      return count;
    },
    restore() { interrupted = false; },
    async stop() {
      for (const socket of sockets) socket.destroy();
      await new Promise((resolve, reject) => server.close((error) => error ? reject(error) : resolve()));
    },
  };
}

test('should reuse the original durable text intent when the WASM enqueue result is lost', { timeout: 120_000 }, async (t) => {
  const browserEngine = process.env.MP_BROWSER_ENGINE ?? 'chromium';
  await withLocalBrowserRuntime(async ({ browser, webOrigin, runtime, additional }) => {
    const sender = await newLoopbackGatewayContext(browser, webOrigin, additional.origin);
    const recipient = await newLoopbackGatewayContext(browser, webOrigin, additional.origin);
    const alice = await sender.newPage();
    const bob = await recipient.newPage();
    const text = '写入已完成但页面丢失提交结果';
    try {
      await alice.goto(webOrigin);
      await bob.goto(webOrigin);
      const glue = alice.waitForResponse((response) => new URL(response.url()).pathname.endsWith('/mp_sdk_wasm.js') && response.ok());
      await signIn(alice, runtime.receipt.users[0]);
      await signIn(bob, runtime.receipt.users[1]);
      const aliceUsername = await alice.getByLabel('我的用户名', { exact: true }).inputValue();
      const bobUsername = await bob.getByLabel('我的用户名', { exact: true }).inputValue();
      await openUser(alice, bobUsername, 'bob');
      await openUser(bob, aliceUsername, 'alice');

      await alice.evaluate(async ({ source, body }) => {
        const { MessagingClient } = await import(source);
        const prototype = MessagingClient.prototype;
        const queued = prototype.queueWire2Text;
        const status = prototype.getWire2OutboxStatus;
        const fault = { ids: [], hideStatus: true };
        window.textSubmissionFault = fault;
        prototype.queueWire2Text = async function (conversation, id, text) {
          if (text !== body) return queued.call(this, conversation, id, text);
          fault.ids.push(id);
          await queued.call(this, conversation, id, text);
          if (fault.ids.length === 1) throw new Error('Fixture lost the return value after the SDK durably queued the text');
          fault.hideStatus = false;
        };
        prototype.getWire2OutboxStatus = async function (id) {
          if (fault.hideStatus && fault.ids[0] === id) return null;
          return status.call(this, id);
        };
      }, { source: (await glue).url(), body: text });

      const draft = alice.getByLabel('消息', { exact: true });
      await draft.fill(text);
      await alice.getByRole('button', { name: '发送', exact: true }).click();
      const unresolved = alice.getByRole('article', { name: '提交结果待确认的消息' });
      await unresolved.getByText(text, { exact: true }).waitFor();
      assert.equal(await draft.inputValue(), '');
      const [original] = await alice.evaluate(inspectOutbox);
      assert.ok(original?.clientId && original.randomId);
      const persistedId = /^[0-9a-f]{64}:([0-9a-f-]{36})$/.exec(original.clientId)?.[1];
      assert.ok(persistedId, 'the durable entry key must contain the generated UUID after its account scope');
      await bob.getByRole('log', { name: '聊天记录' }).getByText(text, { exact: true }).waitFor();
      await draft.fill('重试时仍要保留的草稿');
      await unresolved.getByRole('button', { name: '重试发送' }).click();
      await unresolved.waitFor({ state: 'detached' });
      await alice.waitForFunction(inspectOutbox, { clientId: original.clientId, queued: false, acknowledged: true });
      const entries = await alice.evaluate(inspectOutbox);
      assert.equal(entries.length, 1);
      assert.equal(entries[0].clientId, original.clientId);
      assert.deepEqual(await alice.evaluate(() => window.textSubmissionFault.ids), [persistedId, persistedId]);
      assert.equal(entries[0].randomId, original.randomId);
      assert.equal(await draft.inputValue(), '重试时仍要保留的草稿');
      for (const page of [alice, bob]) {
        const history = page.getByRole('log', { name: '聊天记录' });
        await history.getByText(text, { exact: true }).waitFor();
        assert.equal(await history.getByRole('article').count(), 1);
      }
      t.diagnostic(JSON.stringify({ browserEngine, durableRows: entries.length, callsWithSameClientId: 2,
        originalRandomIdRetained: true, oneMessageOnEachSide: true, laterDraftRetained: true }));
    } finally { await Promise.all([sender.close(), recipient.close()]); }
  }, { browserEngine, setupRuntime: startLocalGatewayRuntime });
});

test('should_replay_the_same_durable_message_once_after_refresh_when_the_server_acknowledgement_was_lost', { timeout: 120_000 }, async () => {
  await withLocalBrowserRuntime(async ({ browser, webOrigin, runtime }) => {
    const sender = await browser.newContext();
    const recipient = await browser.newContext();
    const alice = await sender.newPage();
    const bob = await recipient.newPage();
    let dropIncoming = false;
    let droppedFrames = 0;
    await alice.routeWebSocket('**/ws/integrated', (socket) => {
      const server = socket.connectToServer();
      server.onMessage((message) => {
        if (dropIncoming) droppedFrames++;
        else socket.send(message);
      });
    });
    try {
      await alice.goto(webOrigin); await signIn(alice, runtime.receipt.users[0]);
      await bob.goto(webOrigin); await signIn(bob, runtime.receipt.users[1]);
      const aliceUsername = await alice.getByLabel('我的用户名', { exact: true }).inputValue();
      const bobUsername = await bob.getByLabel('我的用户名', { exact: true }).inputValue();
      await openUser(alice, bobUsername, 'bob');
      await openUser(bob, aliceUsername, 'alice');
      // given: the real server may accept the send, but no response can reach the sender.
      dropIncoming = true;
      await alice.getByLabel('消息', { exact: true }).fill('确认丢失后刷新，仍只发送一次');
      await alice.getByRole('button', { name: '发送', exact: true }).click();
      await bob.getByRole('log', { name: '聊天记录' }).getByText('确认丢失后刷新，仍只发送一次', { exact: true }).waitFor();
      const before = await alice.evaluate(inspectOutbox);
      assert.equal(before.length, 1);
      assert.equal(before[0].queued, true);
      assert.equal(before[0].acknowledged, false);
      assert.ok(droppedFrames > 0, 'The transport must actually discard server frames');
      // when: a page refresh recreates the SDK against the same browser device and queue.
      dropIncoming = false;
      await alice.reload();
      await alice.getByRole('heading', { name: '登录消息' }).waitFor();
      await signIn(alice, runtime.receipt.users[0]);
      await alice.waitForFunction(inspectOutbox, { clientId: before[0].clientId, queued: false, acknowledged: true });
      // then: replay settles the original durable entry and the server history still has one message.
      const after = await alice.evaluate(inspectOutbox);
      assert.equal(after.length, 1);
      assert.equal(after[0].clientId, before[0].clientId);
      assert.equal(after[0].randomId, before[0].randomId);
      await alice.getByRole('navigation', { name: '会话列表' }).getByRole('button', { name: /bob/ }).click();
      const history = alice.getByRole('log', { name: '聊天记录' });
      await history.getByText('确认丢失后刷新，仍只发送一次', { exact: true }).waitFor();
      assert.equal(await history.getByRole('article').count(), 1);
      await bob.getByRole('navigation', { name: '会话列表' }).getByRole('button', { name: /alice/ }).click();
      await bob.getByRole('log', { name: '聊天记录' }).getByText('确认丢失后刷新，仍只发送一次', { exact: true }).waitFor();
      assert.equal(await bob.getByRole('log', { name: '聊天记录' }).getByRole('article').count(), 1);
    } finally { await sender.close(); await recipient.close(); }
  }, { setupRuntime: startLocalGatewayRuntime });
});

test('should_leave_another_accounts_durable_queue_untouched_until_its_owner_signs_back_in', { timeout: 120_000 }, async () => {
  await withLocalBrowserRuntime(async ({ browser, webOrigin, runtime }) => {
    const sender = await browser.newContext();
    const recipient = await browser.newContext();
    const page = await sender.newPage();
    const bob = await recipient.newPage();
    let dropOutgoing = false;
    let droppedFrames = 0;
    await page.routeWebSocket('**/ws/integrated', (socket) => {
      const server = socket.connectToServer();
      socket.onMessage((message) => {
        if (dropOutgoing) droppedFrames++;
        else server.send(message);
      });
    });
    try {
      await page.goto(webOrigin); await signIn(page, runtime.receipt.users[0]);
      await bob.goto(webOrigin); await signIn(bob, runtime.receipt.users[1]);
      const aliceUsername = await page.getByLabel('我的用户名', { exact: true }).inputValue();
      const bobUsername = await bob.getByLabel('我的用户名', { exact: true }).inputValue();
      await openUser(page, bobUsername, 'bob');
      await openUser(bob, aliceUsername, 'alice');
      const privateHistory = '仅 Alice 可见的持久聊天记录';
      await bob.getByLabel('消息', { exact: true }).fill(privateHistory);
      await bob.getByRole('button', { name: '发送', exact: true }).click();
      await page.getByRole('log', { name: '聊天记录' }).getByText(privateHistory, { exact: true }).waitFor();
      // given: Alice's text is durable locally but the transport cannot submit it.
      dropOutgoing = true;
      await page.getByLabel('消息', { exact: true }).fill('只允许 Alice 恢复的待发消息');
      await page.getByRole('button', { name: '发送', exact: true }).click();
      await page.waitForFunction(() => document.querySelector('#message-draft')?.value === '');
      const [queued] = await page.evaluate(inspectOutbox);
      assert.equal(queued.queued, true);
      assert.equal(queued.acknowledged, false);
      await page.getByLabel('消息', { exact: true }).fill('仅 Alice 编辑的未发送草稿');
      // when: explicit logout releases the native account binding before Carol signs in on the same device.
      await page.getByRole('button', { name: '退出登录', exact: true }).click();
      await page.getByRole('heading', { name: '登录消息' }).waitFor();
      dropOutgoing = false;
      await page.reload(); await signIn(page, runtime.receipt.users[2]);
      const carolUsername = await page.getByLabel('我的用户名', { exact: true }).inputValue();
      await openUser(page, bobUsername, 'bob');
      assert.equal(await page.getByLabel('消息', { exact: true }).inputValue(), '');
      await page.getByLabel('消息', { exact: true }).fill('Carol 的独立消息');
      await page.getByRole('button', { name: '发送', exact: true }).click();
      await page.getByRole('log', { name: '聊天记录' }).getByText('Carol 的独立消息', { exact: true }).waitFor();
      await page.locator('.composer-hint').getByText('Enter 发送 · Shift + Enter 换行', { exact: true }).waitFor();
      assert.equal(await page.getByRole('log', { name: '聊天记录' }).getByText(privateHistory, { exact: true }).count(), 0);
      // then: Alice's entry remains queued, and Carol's separate scope alone has a receipt.
      const during = await page.evaluate(inspectOutbox);
      assert.equal(during.length, 2);
      assert.deepEqual(during.find((row) => row.clientId === queued.clientId), queued);
      assert.equal(during.filter((row) => row.acknowledged).length, 1);
      await openUser(bob, carolUsername, 'carol');
      await bob.getByRole('log', { name: '聊天记录' }).getByText('Carol 的独立消息', { exact: true }).waitFor();
      assert.equal(await bob.getByRole('log', { name: '聊天记录' }).getByRole('article').count(), 1);
      await openUser(bob, aliceUsername, 'alice');
      await bob.getByRole('log', { name: '聊天记录' }).getByText(privateHistory, { exact: true }).waitFor();
      assert.equal(await bob.getByRole('log', { name: '聊天记录' }).getByRole('article').count(), 1);
      // The original account and persisted browser device recover the untouched queue.
      await page.getByRole('button', { name: '退出登录', exact: true }).click();
      await page.getByRole('heading', { name: '登录消息' }).waitFor();
      await page.reload(); await signIn(page, runtime.receipt.users[0]);
      await page.waitForFunction(inspectOutbox, { clientId: queued.clientId, queued: false, acknowledged: true });
      await openUser(page, bobUsername, 'bob');
      await page.getByRole('log', { name: '聊天记录' }).getByText(privateHistory, { exact: true }).waitFor();
      assert.equal(await page.getByLabel('消息', { exact: true }).inputValue(), '');
      await bob.getByRole('log', { name: '聊天记录' }).getByText('只允许 Alice 恢复的待发消息', { exact: true }).waitFor();
      assert.equal(await bob.getByRole('log', { name: '聊天记录' }).getByRole('article').count(), 2);
      assert.ok(droppedFrames > 0, 'The sender transport must actually lose outbound frames');
    } finally { await sender.close(); await recipient.close(); }
  }, { setupRuntime: startLocalGatewayRuntime });
});
