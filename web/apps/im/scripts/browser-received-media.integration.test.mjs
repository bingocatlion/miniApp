import assert from 'node:assert/strict';
import { createHash, randomUUID } from 'node:crypto';
import { readFile } from 'node:fs/promises';
import path from 'node:path';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';
import { MessagingClient } from '../../../../sdk/bindings-wasm/pkg-web/mp_sdk_wasm.js';
import { openPeer, ownUsername, signIn } from './browser-dm-fixture.mjs';
import { launchTestBrowser, newLoopbackGatewayContext } from './browser-test-engine.mjs';
import { withLocalBrowserRuntime } from './local-browser-fixture.mjs';
import { startLocalGatewayRuntime } from './local-gateway-runtime.mjs';
import { withLocalMinioBucket } from './local-minio-fixture.mjs';
import { credentialProxy, enroll, runProbe } from './native-group-fixture.mjs';
import { mediaFixtures, seedAttachmentMedia, verifyReceivedMediaHistory } from './received-media-fixture.mjs';

const staticWebDirectory = fileURLToPath(new URL('../dist', import.meta.url));

test('should revalidate four group attachments and settle a staged send after membership changes', { timeout: 120_000 }, async (t) => {
  const binary = process.env.IM_NATIVE_GROUP_PROBE_BIN;
  assert.ok(binary, 'explicit compiled native probe required');
  await withLocalMinioBucket(async (attachmentStorage, { listKeys }) => {
    await withLocalBrowserRuntime(async ({ browser, webOrigin, runtime, additional }) => {
      const proxy = await credentialProxy(runtime);
      let page;
      try {
        page = await browser.newPage();
        await page.goto(webOrigin);
        const fixtures = await mediaFixtures(page);
        const identities = [];
        for (const user of runtime.receipt.users) identities.push(await enroll(runtime, user));
        const receipt = await runProbe(binary, {
          auth_proxy: proxy.origin, gateway: additional.origin.replace('https:', 'wss:') + '/ws/integrated',
          app_ref: runtime.receipt.host_ref, operation: randomUUID(), identities, receiving_media: fixtures, verify_media_access_changes: true,
          storage_root: path.join(runtime.directory, 'native-group-attachment-visibility'),
        }, path.join(runtime.directory, 'gateway-cert.pem'), 'native-received-media');
        assert.ok(BigInt(receipt.group_id) > BigInt(Number.MAX_SAFE_INTEGER));
        assert.equal(receipt.files.length, 8);
        assert.equal(receipt.outsider_read_denied, 8);
        assert.equal(receipt.synchronized_messages, 8);
        const afterRejoin = Buffer.from(Array.from({ length: 256 * 1024 + 37 }, (_, position) => position % 251));
        const { staged_file_id: stagedFile, ...access } = receipt.access_changes;
        assert.match(stagedFile, /^[a-f0-9-]{36}$/);
        assert.deepEqual(access, { same_file_link: true, denied_after_removal: 4, sender_retained_access: 4,
          private_retained_access: 4, allowed_after_rejoin: 4, membership_gap_denied: true,
          after_rejoin_bytes: afterRejoin.length, after_rejoin_sha256: createHash('sha256').update(afterRejoin).digest('hex'),
          staged_attachment_rejected: true, unavailable_private_attachment_rejected: true,
          private_send_after_denial: true, original_denial_retained_after_rejoin: true });
        assert.equal(await additional.sql('SELECT count(*) FROM ab_im.im_messages WHERE attachment_id IS NOT NULL;'), '10');
        assert.equal(await additional.sql("SELECT count(*) FROM ab_im.im_messages WHERE conversation_id LIKE 'dm:%' AND attachment_id IS NULL;"), '1');
        assert.equal(await additional.sql(`SELECT count(*) FROM ab_im.im_attachment_objects AS item
          WHERE item.id='${stagedFile}' AND item.verified_at IS NOT NULL
            AND NOT EXISTS (SELECT 1 FROM ab_im.im_messages AS message
              WHERE message.tenant_id=item.tenant_id AND message.app_id=item.app_id AND message.attachment_id=item.id);`), '1');
        assert.equal((await listKeys()).length, 11);
        t.diagnostic(JSON.stringify({ groupId: receipt.group_id, nativeMedia: receipt.files, outsiderReadDenied: receipt.outsider_read_denied,
          ...receipt.access_changes, committedObjects: 10, stagedObjects: 1 }));
      } finally {
        try { await page?.close(); } finally { await proxy.stop(); }
      }
    }, { staticWebDirectory, setupRuntime: async (options) => {
      await options.sql("SELECT setval('ab_im.chats_id_seq',9007199254740993,false);");
      return { ...await startLocalGatewayRuntime({ ...options, attachmentStorage }), sql: options.sql };
    } });
  });
});

/** Checks the installed download capability and the original bytes when the bridge is available. */
async function verifyAttachmentAvailability(page, files) {
  const canDownload = typeof MessagingClient.prototype.downloadWire2Attachment === 'function';
  const history = page.getByRole('log', { name: '聊天记录' });
  const downloadActions = await history.getByRole('button', { name: '下载', exact: true }).count();
  const unavailableMessages = await history.getByText('当前版本暂不支持读取附件。', { exact: true }).count();
  assert.equal(downloadActions, canDownload ? files.length : 0);
  assert.equal(unavailableMessages, canDownload ? 0 : files.length);
  const downloadedSha256 = {};
  if (canDownload) {
    for (const { kind, filename, bytes } of files) {
      const card = history.getByRole('group').filter({ has: page.getByText(filename, { exact: true }) });
      const event = page.waitForEvent('download');
      await card.getByRole('button', { name: '下载', exact: true }).click();
      const download = await event;
      const digest = (value) => createHash('sha256').update(value).digest('hex');
      downloadedSha256[kind] = digest(await readFile(await download.path()));
      assert.equal(downloadedSha256[kind], digest(Buffer.from(bytes, 'base64')));
    }
  }
  return { readExport: canDownload, downloadActions, unavailableMessages, downloadedSha256 };
}

/** Verifies native upload, historical projection, and same-device browser relogin for the actual media. */
async function verifyMediaHistory(t, options) {
  const binary = process.env.IM_NATIVE_GROUP_PROBE_BIN;
  const browserEngine = process.env.MP_BROWSER_ENGINE ?? 'chromium';
  assert.ok(binary, 'explicit compiled native probe required');
  await withLocalMinioBucket(async (attachmentStorage, { listKeys }) => {
    await withLocalBrowserRuntime(async ({ browser, webOrigin, runtime, additional }) => {
      assert.equal(browser.browserType().name(), browserEngine);
      const receiver = await newLoopbackGatewayContext(browser, webOrigin, additional.origin);
      let mediaBrowser;
      let sender;
      try {
        if (browserEngine !== 'chromium') mediaBrowser = await launchTestBrowser({ engine: 'chromium', chromiumArgs: additional.browserArgs });
        sender = await newLoopbackGatewayContext(mediaBrowser ?? browser, webOrigin, additional.origin);
        const source = await sender.newPage();
        await source.goto(webOrigin);
        await signIn(source, runtime.receipt.users[0]);
        const username = await ownUsername(source);
        const { fixtures, receipt } = await seedAttachmentMedia({ runtime, additional }, source, binary, listKeys, options);
        t.diagnostic(JSON.stringify({ nativeMedia: receipt.files, outsiderReadDenied: receipt.outsider_read_denied, synchronizedMessages: receipt.synchronized_messages }));
        const page = await receiver.newPage();
        await page.goto(webOrigin);
        await signIn(page, runtime.receipt.users[1]);
        await openPeer(page, username, 'alice');
        await verifyReceivedMediaHistory(page, fixtures);
        t.diagnostic(JSON.stringify({ browserEngine, phase: 'first-open', ...await verifyAttachmentAvailability(page, fixtures) }));
        await page.waitForURL(/\/im\/c\/conv_[0-9a-f]{64}$/);
        const address = page.url();
        await page.setViewportSize({ width: 390, height: 844 });
        await page.reload();
        await signIn(page, runtime.receipt.users[1]);
        await verifyReceivedMediaHistory(page, fixtures);
        t.diagnostic(JSON.stringify({ browserEngine, phase: 'reopen', ...await verifyAttachmentAvailability(page, fixtures) }));
        assert.equal(page.url(), address, 'sign-in must reopen the media conversation from its address');
        const fit = await page.getByRole('log', { name: '聊天记录' }).evaluate((timeline) =>
          timeline.scrollWidth <= timeline.clientWidth);
        assert.ok(fit, 'received attachment cards must fit the mobile timeline');
      } finally {
        await Promise.all([receiver.close(), sender?.close()]).finally(() => mediaBrowser?.close());
      }
    }, { browserEngine, staticWebDirectory, setupRuntime: async (options) => ({
      ...await startLocalGatewayRuntime({ ...options, attachmentStorage }),
      sql: options.sql,
    }) });
  });
}

test('should receive four attachment types in a fresh browser and after reopening', { timeout: 180_000 },
  (t) => verifyMediaHistory(t));

test('should receive Chromium-recorded WebM audio and video in browser history after reopening', { timeout: 180_000 },
  (t) => verifyMediaHistory(t, { webm: true }));
