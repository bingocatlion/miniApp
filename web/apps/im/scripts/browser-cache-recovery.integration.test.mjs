import assert from 'node:assert/strict';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';
import { openPeer, ownUsername, signIn } from './browser-dm-fixture.mjs';
import { launchTestBrowser, newLoopbackGatewayContext } from './browser-test-engine.mjs';
import { withLocalBrowserRuntime } from './local-browser-fixture.mjs';
import { startLocalGatewayRuntime } from './local-gateway-runtime.mjs';
import { withLocalMinioBucket } from './local-minio-fixture.mjs';
import { seedAttachmentMedia, verifyReceivedMediaHistory } from './received-media-fixture.mjs';

const browserEngine = process.env.MP_BROWSER_ENGINE ?? 'chromium';
const staticWebDirectory = fileURLToPath(new URL('../dist', import.meta.url));

/** Reads only the stored device identifier, leaving both private keys within the browser. */
async function registeredDeviceId(page) {
  return page.evaluate(() => new Promise((resolve, reject) => {
    const open = indexedDB.open('mp-im-browser-device-v1');
    open.onerror = () => reject(open.error);
    open.onupgradeneeded = () => open.transaction.abort();
    open.onsuccess = () => {
      const database = open.result;
      const transaction = database.transaction('keys');
      const stored = transaction.objectStore('keys').get('device');
      transaction.oncomplete = () => { database.close(); resolve(stored.result?.deviceId); };
      transaction.onabort = () => { database.close(); reject(transaction.error); };
    };
  }));
}

/** Removes the settled outbox from a script-free page in the disposable browser. */
async function dropSettledOutbox(page, webOrigin) {
  const response = await page.goto(`${webOrigin}/THIRD_PARTY_NOTICES.md`);
  assert.equal(response?.status(), 200);
  assert.match(response.headers()['content-type'], /^text\/plain\b/);
  return page.evaluate(async () => {
    const databases = await indexedDB.databases();
    const outboxes = databases.map(({ name }) => name).filter((name) => /^imq::v1::[0-9a-f]{64}$/.test(name ?? ''));
    if (outboxes.length !== 1) throw new Error('Expected exactly one local SDK outbox');
    const [outbox] = outboxes;
    const receipts = await new Promise((resolve, reject) => {
      const open = indexedDB.open(outbox);
      open.onerror = () => reject(open.error);
      open.onupgradeneeded = () => open.transaction.abort();
      open.onsuccess = () => {
        const database = open.result;
        const transaction = database.transaction('outbox');
        const request = transaction.objectStore('outbox').getAll();
        transaction.oncomplete = () => {
          database.close();
          const entries = request.result;
          if (entries.some(({ pending }) => pending)) reject(new Error('The outbox has pending writes'));
          else resolve(entries.filter(({ receipt }) => receipt?.length > 0).length);
        };
        transaction.onabort = () => { database.close(); reject(transaction.error); };
      };
    });
    if (receipts !== 1) throw new Error(`Expected one settled send receipt; found ${receipts}`);
    await new Promise((resolve, reject) => {
      const request = indexedDB.deleteDatabase(outbox);
      request.onsuccess = () => resolve();
      request.onerror = () => reject(request.error);
      request.onblocked = () => reject(new Error('The old app still has the outbox open'));
    });
    return !(await indexedDB.databases()).some(({ name }) => name === outbox);
  });
}

/** Collects server-assigned message sequence strings from the restored private timeline. */
function receivedSequences(page) {
  return page.getByRole('log', { name: '聊天记录' }).getByRole('article', { name: '收到的消息' })
    .evaluateAll((messages) => messages.map((message) => message.dataset.messageSequence));
}

test('should restore committed history after losing the settled browser outbox while keeping the original device', { timeout: 150_000 }, async (t) => {
  const binary = process.env.IM_NATIVE_GROUP_PROBE_BIN;
  assert.ok(binary, 'explicit compiled native probe required');
  await withLocalMinioBucket(async (attachmentStorage, { listKeys }) => {
    await withLocalBrowserRuntime(async ({ browser, webOrigin, runtime, additional }) => {
      const [alice, bob] = runtime.receipt.users;
      const receiver = await newLoopbackGatewayContext(browser, webOrigin, additional.origin);
      let mediaBrowser;
      let setup;
      try {
        // Keep the probe's input encoder the same for both receiving engines.
        if (browserEngine !== 'chromium') mediaBrowser = await launchTestBrowser({ engine: 'chromium', chromiumArgs: additional.browserArgs });
        setup = await newLoopbackGatewayContext(mediaBrowser ?? browser, webOrigin, additional.origin);
        const source = await setup.newPage();
        await source.goto(webOrigin);
        await signIn(source, alice);
        const username = await ownUsername(source);
        const { fixtures, receipt } = await seedAttachmentMedia({ runtime, additional }, source, binary, listKeys);
        const objects = (await listKeys()).sort();
        let page = await receiver.newPage();
        await page.goto(webOrigin);
        await signIn(page, bob);
        await openPeer(page, username, 'alice');
        await verifyReceivedMediaHistory(page, fixtures);
        await page.waitForURL(/\/im\/c\/conv_[0-9a-f]{64}$/);
        const conversation = page.url();
        const deviceId = await registeredDeviceId(page);
        assert.ok(deviceId);
        const sequences = await receivedSequences(page);
        assert.equal(new Set(sequences).size, 4);
        for (const sequence of sequences) assert.match(sequence, /^[1-9]\d*$/);
        const text = '本地发件箱重建前已确认的消息';
        const sent = () => page.getByRole('article', { name: '我发送的消息' }).filter({ hasText: text });
        await page.getByLabel('消息', { exact: true }).fill(text);
        await page.getByRole('button', { name: '发送', exact: true }).click();
        await sent().getByText(/^(已发送|已读)$/).waitFor();
        const sentSequence = await sent().getAttribute('data-message-sequence');
        assert.match(sentSequence, /^[1-9]\d*$/);

        await page.close();
        page = await receiver.newPage();
        assert.ok(await dropSettledOutbox(page, webOrigin), 'the old outbox must be absent before the app is loaded again');
        assert.equal(await registeredDeviceId(page), deviceId);
        assert.equal((await page.goto(conversation))?.status(), 200);
        await signIn(page, bob);
        await verifyReceivedMediaHistory(page, fixtures);
        assert.equal(page.url(), conversation);
        assert.equal(await registeredDeviceId(page), deviceId);
        assert.deepEqual(await receivedSequences(page), sequences);
        await sent().getByText(/^(已发送|已读)$/).waitFor();
        assert.equal(await sent().count(), 1);
        assert.equal(await sent().getAttribute('data-message-sequence'), sentSequence);
        const unsupportedSearch = page.getByRole('button', { name: '搜索消息（当前版本暂不可用）' });
        assert.ok(await unsupportedSearch.isDisabled(), 'the frozen build should disclose unavailable message search');
        assert.deepEqual((await listKeys()).sort(), objects);
        assert.equal(await additional.sql('SELECT count(*) FROM ab_im.im_messages WHERE attachment_id IS NOT NULL;'), '8');
        t.diagnostic(JSON.stringify({ browserEngine, removedSettledOutbox: true, reusedDevice: true, restoredPrivateAttachments: sequences.length,
          restoredSentMessageWithoutDuplicate: true, committedAttachmentObjects: objects.length, nativeFilesVerified: receipt.files.length,
          unavailableSearchDisclosed: true }));
      } finally {
        await Promise.all([setup?.close(), receiver.close()]);
        await mediaBrowser?.close();
      }
    }, { browserEngine, staticWebDirectory, setupRuntime: async (options) => ({
      ...await startLocalGatewayRuntime({ ...options, attachmentStorage }), sql: options.sql,
    }) });
  });
});
