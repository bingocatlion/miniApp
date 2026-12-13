import assert from 'node:assert/strict';
import { createHash, randomUUID } from 'node:crypto';
import { once } from 'node:events';
import { createServer, request as httpRequest } from 'node:http';
import path from 'node:path';
import { test } from 'node:test';
import { setTimeout as delay } from 'node:timers/promises';
import { fileURLToPath } from 'node:url';
import { login, openPeer, ownUsername, signIn } from './browser-dm-fixture.mjs';
import { withLocalBrowserRuntime } from './local-browser-fixture.mjs';
import { launchTestBrowser, newLoopbackGatewayContext } from './browser-test-engine.mjs';
import { startLocalGatewayRuntime } from './local-gateway-runtime.mjs';
import { withLocalMinioBucket } from './local-minio-fixture.mjs';
import { credentialProxy, enroll, runProbe } from './native-group-fixture.mjs';

test('should keep private text and read receipts live through an attachment store outage', { timeout: 120_000 }, async (t) => {
  const binary = process.env.IM_NATIVE_GROUP_PROBE_BIN;
  assert.ok(binary, 'explicit compiled native probe required');
  const browserEngine = process.env.MP_BROWSER_ENGINE ?? 'chromium';
  await withLocalMinioBucket(async (attachmentStorage, { listKeys, readCommittedObject }) => {
    const store = await createInterruptibleAttachmentStore(attachmentStorage);
    try {
      await withLocalBrowserRuntime(async ({ browser, webOrigin, runtime, additional }) => {
        const contexts = [];
        const proxy = await credentialProxy(runtime);
        try {
          const users = runtime.receipt.users.slice(0, 2);
          const identities = [];
          const pages = [];
          for (const user of runtime.receipt.users) identities.push(await enroll(runtime, user));
          for (const user of users) {
            const context = await newLoopbackGatewayContext(browser, webOrigin, additional.origin);
            contexts.push(context);
            const page = await context.newPage();
            pages.push(page);
            await page.goto(webOrigin);
            await signIn(page, user);
          }
          const [alice, bob] = pages;
          const [aliceName, bobName] = await Promise.all(pages.map(ownUsername));
          await openPeer(alice, bobName, 'bob');
          await openPeer(bob, aliceName, 'alice');
          const operation = randomUUID();
          const upload = () => runProbe(binary, {
            auth_proxy: proxy.origin, gateway: additional.origin.replace('https:', 'wss:') + '/ws/integrated',
            app_ref: runtime.receipt.host_ref, operation, identities,
            storage_root: path.join(runtime.directory, 'attachment-store-outage'), verify_attachment: true,
          }, path.join(runtime.directory, 'gateway-cert.pem'), 'native-attachment-transfer');

          store.interrupt();
          await assert.rejects(upload, (error) => error.code === 'ERR_ASSERTION'
            && error.message.includes('attachment upload failed (SDK 503)'));
          const failedRequests = store.failedRequests();
          assert.ok(failedRequests > 0, 'the native upload must reach the isolated unavailable store');
          assert.deepEqual(await listKeys(), []);
          assert.equal(await additional.sql('SELECT count(*) FROM ab_im.im_messages WHERE attachment_id IS NOT NULL;'), '0');
          const reservedId = await additional.sql(`SELECT id FROM ab_im.im_attachment_objects
            WHERE original_name='native-fixture.bin' AND upload_request_id IS NOT NULL AND verified_at IS NULL;`);
          assert.match(reservedId, /^[0-9a-f-]{36}$/);

          for (const [sender, recipient, body] of [[alice, bob, '存储故障期间的私聊'], [bob, alice, '存储故障期间的回复']]) {
            await sender.bringToFront();
            await sender.getByLabel('消息', { exact: true }).fill(body);
            await sender.getByRole('button', { name: '发送', exact: true }).click();
            await recipient.bringToFront();
            await recipient.getByRole('log', { name: '聊天记录' }).getByText(body, { exact: true }).waitFor();
            await sender.getByRole('article', { name: '我发送的消息' }).filter({ hasText: body }).getByText('已读', { exact: true }).waitFor();
          }
          assert.equal(store.failedRequests(), failedRequests, 'text and read receipts must not contact attachment storage');

          store.restore();
          const recovered = await upload();
          assert.equal(recovered.committed_file_id, reservedId, 'retry must verify the original reservation');
          const key = (await listKeys()).find((item) => item.startsWith('im-attachments/') && item.endsWith(`/${recovered.committed_file_id}`));
          assert.ok(key);
          const bytes = await readCommittedObject(key);
          assert.equal(recovered.bytes, 256 * 1024);
          assert.deepEqual(bytes, fixtureBytes(8192));
          assert.equal(createHash('sha256').update(bytes).digest('hex'), recovered.sha256);
          assert.equal(await additional.sql(`SELECT encode(sha256,'hex') FROM ab_im.im_attachment_objects
            WHERE id='${reservedId}' AND verified_at IS NOT NULL;`), recovered.sha256);
          assert.equal(await additional.sql(`SELECT count(*) FROM ab_im.im_messages WHERE attachment_id='${recovered.committed_file_id}';`), '1');
          const link = bob.url();
          await bob.reload();
          await signIn(bob, users[1]);
          const history = bob.getByRole('log', { name: '聊天记录' });
          await history.getByText('native-fixture.bin', { exact: true }).waitFor();
          assert.equal(await history.getByText('native-fixture.bin', { exact: true }).count(), 1);
          assert.equal(await history.getByText('存储故障期间的私聊', { exact: true }).count(), 1);
          assert.equal(await history.getByText('存储故障期间的回复', { exact: true }).count(), 1);
          assert.equal(bob.url(), link);
          t.diagnostic(JSON.stringify({ browserEngine, failedS3Requests: failedRequests, browserTextReadReceiptsDuringOutage: 2,
            nativeRetryReusedReservation: true, committedProxyMessages: 1, recoveredBytes: bytes.length, recoveredSha256: recovered.sha256 }));
        } finally {
          try { await Promise.all(contexts.map((context) => context.close())); }
          finally { await proxy.stop(); }
        }
      }, { browserEngine, staticWebDirectory: fileURLToPath(new URL('../dist', import.meta.url)),
        setupRuntime: async (options) => ({ ...await startLocalGatewayRuntime({ ...options, attachmentStorage: store.config }), sql: options.sql }) });
    } finally { await store.stop(); }
  });
});

/** Interrupts only the gateway's requests to its private fixture bucket. */
async function createInterruptibleAttachmentStore(storage) {
  const upstream = new URL(storage.MP_TEST_ATTACHMENT_S3_ENDPOINT);
  const bucketPath = `/${storage.MP_TEST_ATTACHMENT_S3_BUCKET}`;
  let unavailable = false;
  let failed = 0;
  const server = createServer((request, response) => {
    const url = new URL(request.url, upstream);
    if (url.origin !== upstream.origin || (url.pathname !== bucketPath && !url.pathname.startsWith(`${bucketPath}/`))) {
      request.resume(); response.writeHead(404).end(); return;
    }
    if (unavailable) {
      ++failed;
      request.resume(); response.writeHead(503, { 'content-type': 'application/xml' }).end('<Error><Code>ServiceUnavailable</Code></Error>');
      return;
    }
    // SigV4 signs the Host seen by the gateway, so forward that header unchanged.
    const target = httpRequest(url, { method: request.method, headers: request.headers }, (result) => {
      response.writeHead(result.statusCode, result.headers);
      result.on('error', (error) => response.destroy(error));
      result.pipe(response);
    });
    target.setTimeout(8_000, () => target.destroy(new Error('fixture object store timed out')));
    target.on('error', () => {
      if (response.headersSent) response.destroy();
      else response.writeHead(502).end();
    });
    response.once('close', () => { if (!response.writableFinished) target.destroy(); });
    request.pipe(target);
  });
  server.listen(0, '127.0.0.1');
  await once(server, 'listening');
  return {
    config: { ...storage, MP_TEST_ATTACHMENT_S3_ENDPOINT: `http://127.0.0.1:${server.address().port}` },
    interrupt() { unavailable = true; }, restore() { unavailable = false; }, failedRequests() { return failed; },
    async stop() { await new Promise((resolve, reject) => server.close((error) => error ? reject(error) : resolve())); },
  };
}

test('should resume direct multipart browser PUTs through an authenticated replacement file link', { timeout: 85_000 }, async (t) => {
  const binary = process.env.IM_NATIVE_GROUP_PROBE_BIN;
  assert.ok(binary, 'explicit compiled native probe required');
  await withLocalMinioBucket(async (attachmentStorage, { listUploads }) => {
    const storage = attachmentStorage.MP_TEST_ATTACHMENT_S3_ENDPOINT;
    await withLocalBrowserRuntime(async ({ runtime, additional, browser, webOrigin }) => {
      const proxy = await credentialProxy(runtime);
      let transfer;
      try {
        transfer = await browserUploadFixture(browser, webOrigin, storage, true);
        const identities = [];
        for (const user of runtime.receipt.users) identities.push(await enroll(runtime, user));
        const receipt = await runProbe(binary, {
          auth_proxy: proxy.origin, gateway: additional.origin.replace('https:', 'wss:') + '/ws/integrated',
          app_ref: runtime.receipt.host_ref, operation: randomUUID(), identities,
          storage_root: path.join(runtime.directory, 'native-direct-multipart'),
          verify_direct_multipart: true, direct_storage_origin: storage, direct_browser_upload: transfer.url,
        }, path.join(runtime.directory, 'gateway-cert.pem'), 'native-direct-multipart');
        const bytes = Buffer.alloc(5 * 1024 * 1024 + 23, 0x37);
        bytes.fill(0x51, 5 * 1024 * 1024);
        assert.equal(receipt.bytes, bytes.length);
        assert.equal(receipt.sha256, createHash('sha256').update(bytes).digest('hex'));
        assert.equal(receipt.first_receipt_reused, true);
        assert.deepEqual(transfer.successfulParts, [1, 2]);
        assert.equal(transfer.interruptedParts(), 2);
        assert.deepEqual(transfer.statuses, [200, 200]);
        assert.deepEqual(await listUploads(), []);
        t.diagnostic(JSON.stringify({ browser: browser.version(), bytes: receipt.bytes, sha256: receipt.sha256,
          successfulParts: transfer.successfulParts, interruptedParts: transfer.interruptedParts(), replacementFileLink: true }));
      } finally {
        try { await transfer?.stop(); }
        finally { await proxy.stop(); }
      }
    }, { browserEngine: process.env.MP_BROWSER_ENGINE, attachmentUploadOrigin: storage,
      setupRuntime: (input) => startLocalGatewayRuntime({ ...input, attachmentStorage, attachmentDirectUpload: true }) });
  });
});

test('should transfer and reclaim attachment objects on the production WSS gateway', { timeout: 180_000 }, async (t) => {
  const binary = process.env.IM_NATIVE_GROUP_PROBE_BIN;
  assert.ok(binary, 'explicit compiled native probe required');
  await withLocalMinioBucket(async (attachmentStorage, { listKeys }) => {
    await withLocalBrowserRuntime(async ({ runtime, additional, browser, webOrigin }) => {
      const proxy = await credentialProxy(runtime);
      let directUpload;
      let attachmentBrowser;
      try {
        if (process.env.MP_BROWSER_ENGINE === 'webkit') attachmentBrowser = await launchTestBrowser();
        directUpload = await browserUploadFixture(attachmentBrowser ?? browser, webOrigin, attachmentStorage.MP_TEST_ATTACHMENT_S3_ENDPOINT);
        const identities = [];
        for (const user of runtime.receipt.users) identities.push(await enroll(runtime, user));
        const receipt = await runProbe(binary, {
          auth_proxy: proxy.origin,
          gateway: additional.origin.replace('https:', 'wss:') + '/ws/integrated',
          app_ref: runtime.receipt.host_ref,
          operation: randomUUID(),
          storage_root: path.join(runtime.directory, 'native-attachment-transfer'),
          identities,
          verify_attachment: true,
          direct_storage_origin: attachmentStorage.MP_TEST_ATTACHMENT_S3_ENDPOINT,
          direct_browser_upload: directUpload.url,
        }, path.join(runtime.directory, 'gateway-cert.pem'), 'native-attachment-transfer');
        const fixture = fixtureBytes(8192);
        const { committed_file_id: committedId, abandoned_file_id: abandonedId, multipart, direct, ...transfer } = receipt;
        assert.deepEqual(transfer, {
          probe: 'native-attachment-transfer',
          bytes: fixture.length,
          sha256: createHash('sha256').update(fixture).digest('hex'),
          received_range: [5, 11],
        });
        const multipartFixture = fixtureBytes(16_385);
        const { file_id: multipartId, ...multipartTransfer } = multipart;
        assert.deepEqual(multipartTransfer, {
          bytes: multipartFixture.length,
          sha256: createHash('sha256').update(multipartFixture).digest('hex'),
          parts: 3,
        });
        const directFixture = fixtureBytes(10_001);
        const { file_id: directId, ...directTransfer } = direct;
        assert.deepEqual(directTransfer, {
          bytes: directFixture.length,
          sha256: createHash('sha256').update(directFixture).digest('hex'),
          client: 'browser-cross-origin',
        });
        assert.deepEqual(directUpload.statuses, [200, 412]);
        t.diagnostic(JSON.stringify({ engine: attachmentBrowser ? 'webkit' : 'chromium',
          browserPutStatuses: directUpload.statuses, directBytes: directTransfer.bytes,
          directSha256: directTransfer.sha256 }));
        const reclamation = await verifyGatewayExpiry(additional.sql, listKeys, committedId, abandonedId, multipartId, directId);
        const publicRead = await fetch(`${attachmentStorage.MP_TEST_ATTACHMENT_S3_ENDPOINT}/${attachmentStorage.MP_TEST_ATTACHMENT_S3_BUCKET}/${reclamation.committedKey}`, {
          redirect: 'error', signal: AbortSignal.timeout(5000),
        });
        await publicRead.body?.cancel();
        assert.equal(publicRead.status, 403, 'A committed object key must not provide anonymous access');
        t.diagnostic(JSON.stringify({ objectsBeforeSweep: reclamation.before, objectsAfterSweep: reclamation.after,
          anonymousObjectReadStatus: publicRead.status }));
      } finally {
        try {
          await directUpload?.stop();
        } finally {
          try { await attachmentBrowser?.close(); }
          finally { await proxy.stop(); }
        }
      }
    }, {
      attachmentUploadOrigin: attachmentStorage.MP_TEST_ATTACHMENT_S3_ENDPOINT,
      setupRuntime: async (options) => ({
        ...await startLocalGatewayRuntime({ ...options, attachmentStorage, attachmentDirectUpload: true }),
        sql: options.sql,
      }),
    });
  });
});

test('should preserve committed attachments when the standalone gateway disables presigned uploads', { timeout: 180_000 }, async (t) => {
  const binary = process.env.IM_NATIVE_GROUP_PROBE_BIN;
  assert.ok(binary, 'explicit compiled native probe required');
  await withLocalMinioBucket(async (attachmentStorage, { listKeys, readCommittedObject }) => {
    const storageOrigin = attachmentStorage.MP_TEST_ATTACHMENT_S3_ENDPOINT;
    await withLocalBrowserRuntime(async ({ runtime, additional, browser, webOrigin, disableBrowserDirectUpload }) => {
      const proxy = await credentialProxy(runtime);
      let directUpload;
      try {
        directUpload = await browserUploadFixture(browser, webOrigin, storageOrigin);
        const identities = [];
        for (const user of runtime.receipt.users) identities.push(await enroll(runtime, user));
        const operation = randomUUID();
        const directOptions = { direct_storage_origin: storageOrigin, direct_browser_upload: directUpload.url };
        /** Runs the real SDK using the original Auth issuer, endpoint and test-account bindings. */
        const transfer = (options = {}) => runProbe(binary, {
          auth_proxy: proxy.origin,
          gateway: additional.origin.replace('https:', 'wss:') + '/ws/integrated',
          app_ref: runtime.receipt.host_ref,
          operation,
          storage_root: path.join(runtime.directory, 'native-attachment-rollback'),
          identities,
          verify_attachment: true,
          ...options,
        }, path.join(runtime.directory, 'gateway-cert.pem'), 'native-attachment-transfer');
        const before = await transfer(directOptions);
        assert.deepEqual(directUpload.statuses, [200, 412]);
        assert.match(before.direct.file_id, /^[0-9a-f-]{36}$/);
        const originalKeys = (await listKeys()).sort();
        const committedKey = originalKeys.find((key) => key.startsWith('im-attachments/') && key.endsWith(`/${before.direct.file_id}`));
        assert.ok(committedKey, 'the original direct object must have a committed storage key');
        const digest = createHash('sha256').update(fixtureBytes(10_001)).digest('hex');
        assert.equal(before.direct.sha256, digest);

        const [aliceUser, bobUser, carolUser] = runtime.receipt.users;
        const alice = await login(browser, webOrigin, aliceUser);
        const bob = await login(browser, webOrigin, bobUser);
        const attachment = bob.page.getByRole('log', { name: '聊天记录' }).getByText('native-direct.bin', { exact: true });
        await openPeer(bob.page, await ownUsername(alice.page), 'alice');
        await attachment.waitFor();
        await bob.page.waitForURL(/\/im\/c\/conv_[0-9a-f]{64}$/);
        const address = bob.page.url();

        disableBrowserDirectUpload();
        const config = await bob.page.request.post(`${webOrigin}/api/im-auth/config`, {
          headers: { origin: webOrigin }, data: {},
        });
        assert.equal(config.status(), 200);
        assert.deepEqual(await config.json(), { wireAppRef: runtime.receipt.host_ref });
        await additional.disableDirectUpload();
        const replay = await transfer();
        assert.equal(replay.direct, null);
        assert.equal(replay.committed_file_id, before.committed_file_id);
        assert.equal(replay.sha256, before.sha256);
        assert.equal(replay.multipart.file_id, before.multipart.file_id);
        assert.deepEqual(replay.received_range, [5, 11]);
        await assert.rejects(transfer(directOptions), /first PUT did not reach the lost-receipt checkpoint/);
        assert.deepEqual(directUpload.statuses, [200, 412], 'the disabled gateway must not hand out another PUT grant');
        assert.deepEqual((await listKeys()).sort(), originalKeys, 'the existing objects should survive the changed gateway');
        const retained = await readCommittedObject(committedKey);
        assert.equal(retained.length, before.direct.bytes);
        assert.equal(createHash('sha256').update(retained).digest('hex'), digest);
        assert.equal(await additional.sql(`SELECT count(*) FROM ab_im.im_messages WHERE attachment_id='${before.direct.file_id}';`), '1');

        const fresh = await transfer({ operation: randomUUID(), identities: [identities[1], identities[0], identities[2]] });
        assert.notEqual(fresh.committed_file_id, before.committed_file_id);
        assert.notEqual(fresh.multipart.file_id, before.multipart.file_id);
        assert.equal(fresh.sha256, before.sha256);
        assert.deepEqual(fresh.received_range, [5, 11]);
        await bob.page.reload();
        await signIn(bob.page, bobUser);
        await attachment.waitFor();
        assert.equal(await attachment.count(), 1);
        assert.equal(bob.page.url(), address);
        const carol = await login(browser, address, carolUser);
        await carol.page.getByRole('alert').getByText('当前账号无法打开此会话链接。', { exact: true }).waitFor();
        assert.equal(await carol.page.getByText('native-direct.bin', { exact: true }).count(), 0);
        t.diagnostic(JSON.stringify({ directPutStatusesBeforeDisable: directUpload.statuses, directGrantAfterDisable: false,
          browserDirectOriginRemoved: true, retainedDirectBytes: retained.length, retainedDirectSha256: digest,
          retainedDirectMessage: true, replayedProxyAndMultipart: true, freshProxyAndMultipart: true,
          authorizedPrivateHistoryRestored: true, outsiderPrivateHistoryDenied: true }));
      } finally {
        try { await directUpload?.stop(); }
        finally { await proxy.stop(); }
      }
    }, { attachmentUploadOrigin: storageOrigin, setupRuntime: async (options) => {
      let gateway = await startLocalGatewayRuntime({ ...options, attachmentStorage, attachmentDirectUpload: true });
      return { ...gateway, sql: options.sql,
        async disableDirectUpload() {
          await gateway.stop();
          gateway = undefined;
          gateway = await startLocalGatewayRuntime({ ...options, attachmentStorage, reuseCertificate: true });
        },
        async stop() { await gateway?.stop(); },
      };
    } });
  });
});

/** Accepts a grant on a disposable loopback route and lets Chromium upload real fixture bytes. */
async function browserUploadFixture(browser, webOrigin, storageOrigin, multipart = false) {
  const page = await browser.newPage();
  const statuses = [];
  const successfulParts = [];
  let interruptions = 0;
  page.on('response', (response) => {
    const location = new URL(response.url());
    if (response.request().method() === 'PUT' && location.origin === storageOrigin) {
      statuses.push(response.status());
      if (multipart && response.ok()) successfulParts.push(Number(location.searchParams.get('partNumber')));
    }
  });
  if (multipart) await page.route((url) => url.origin === storageOrigin && url.searchParams.get('partNumber') === '2', (route) => {
    if (route.request().method() !== 'PUT' || interruptions >= 2) return route.continue();
    ++interruptions;
    return route.abort('failed');
  });
  await page.goto(webOrigin, { waitUntil: 'domcontentloaded' });
  const route = `/${randomUUID()}`;
  const data = multipart ? null : fixtureBytes(10_001).toString('base64');
  const server = createServer(async (request, response) => {
    if (request.method !== 'POST' || request.url !== route) {
      response.writeHead(404).end();
      return;
    }
    try {
      let body = '';
      for await (const chunk of request) {
        body += chunk;
        assert.ok(body.length < 16 * 1024);
      }
      const grant = JSON.parse(body);
      const etag = await page.evaluate(async ({ grant, data, multipart }) => {
        const configuration = await fetch('/api/im-auth/config', {
          method: 'POST', headers: { 'content-type': 'application/json' }, body: '{}',
        });
        if (!configuration.ok) throw new Error('No attachment origin in fixture host');
        const { attachmentUploadOrigin } = await configuration.json();
        const { putPresignedAttachment, putPresignedAttachmentPart } = await import('/src/sdk/presignedAttachmentPut.ts');
        const { signal } = new AbortController();
        if (multipart) {
          const bytes = new Uint8Array(5 * 1024 * 1024 + 23).fill(0x37);
          bytes.fill(0x51, 5 * 1024 * 1024);
          return putPresignedAttachmentPart(attachmentUploadOrigin, new Blob([bytes]), signal, grant);
        }
        const bytes = Uint8Array.from(atob(data), (value) => value.charCodeAt(0));
        return putPresignedAttachment(attachmentUploadOrigin, new Blob([bytes]), signal, grant);
      }, { grant, data, multipart });
      response.writeHead(200, { 'content-type': 'application/json' });
      response.end(JSON.stringify({ etag }));
    } catch {
      response.writeHead(502).end();
    }
  });
  server.listen(0, '127.0.0.1');
  await once(server, 'listening');
  return {
    url: `http://127.0.0.1:${server.address().port}${route}`,
    statuses,
    successfulParts,
    interruptedParts: () => interruptions,
    async stop() {
      await new Promise((resolve) => server.close(resolve));
      await page.close();
    },
  };
}

/** Generates independently verifiable bytes for transport and range assertions. */
function fixtureBytes(blocks) {
  const fixture = Buffer.alloc(blocks * 32);
  const counter = Buffer.alloc(4);
  for (let block = 0; block < blocks; block += 1) {
    counter.writeUInt32LE(block);
    createHash('sha256').update(counter).digest().copy(fixture, block * 32);
  }
  return fixture;
}

/** Ages genuine WSS uploads and observes the gateway worker from PostgreSQL and MinIO. */
async function verifyGatewayExpiry(sql, listKeys, committedId, abandonedId, multipartId, directId) {
  const ids = [committedId, abandonedId, multipartId, directId];
  for (const id of ids) assert.match(id, /^[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}$/);
  assert.equal(new Set(ids).size, 4);
  const before = await listKeys();
  assert.equal(before.length, 5);
  const committedKey = before.find((key) => key.endsWith(`/${committedId}`));
  assert.ok(committedKey);
  const multipartKey = committedKey.replace(committedId, multipartId);
  const directKey = committedKey.replace(committedId, directId);
  const directStagingKey = directKey.replace(/^im-attachments/, 'im-attachment-staging');
  assert.ok(before.includes(committedKey.replace(committedId, abandonedId)));
  assert.ok(before.includes(multipartKey));
  assert.ok(before.includes(directKey));
  assert.ok(before.includes(directStagingKey));
  assert.equal(await sql(`SELECT count(*) FROM ab_im.im_attachment_parts WHERE attachment_id='${multipartId}' AND part_data IS NOT NULL;`), '0');
  await sql(`UPDATE ab_im.im_attachment_objects
    SET created_at=now()-interval '3 minutes',
        verified_at=now()-interval '2 minutes',
        stage_expires_at=now()-interval '1 minute'
    WHERE id IN ('${committedId}', '${abandonedId}', '${multipartId}', '${directId}');`);
  const deadline = Date.now() + 40_000;
  let state;
  do {
    state = await sql(`SELECT
      (SELECT count(*) FROM ab_im.im_attachment_objects WHERE id='${abandonedId}'),
      (SELECT direct_stage_reclaimed FROM ab_im.im_attachment_objects WHERE id='${directId}');`);
    if (state === '0|t') break;
    await delay(250);
  } while (Date.now() < deadline);
  assert.equal(state, '0|t', 'the gateway must reclaim the abandoned reservation and direct staging object');
  assert.equal(await sql(`SELECT count(*) FROM ab_im.im_messages WHERE attachment_id='${committedId}';`), '1');
  assert.equal(await sql(`SELECT count(*) FROM ab_im.im_messages WHERE attachment_id='${multipartId}';`), '1');
  assert.equal(await sql(`SELECT count(*) FROM ab_im.im_messages WHERE attachment_id='${directId}';`), '1');
  const after = await listKeys();
  assert.deepEqual(after.sort(), [committedKey, multipartKey, directKey].sort());
  return { committedKey, before: before.length, after: after.length };
}
