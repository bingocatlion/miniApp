import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { readFile } from 'node:fs/promises';
import { test } from 'node:test';
import { openPeer, ownUsername, signIn } from './browser-dm-fixture.mjs';
import { launchTestBrowser, newLoopbackGatewayContext } from './browser-test-engine.mjs';
import { requireBrowserAttachmentSdkExports } from './browser-sdk-requirements.mjs';
import { withLocalBrowserRuntime } from './local-browser-fixture.mjs';
import { withDockerBrowserRuntime } from './docker-browser-fixture.mjs';
import { startLocalGatewayRuntime } from './local-gateway-runtime.mjs';
import { withLocalMinioBucket } from './local-minio-fixture.mjs';
import { mediaFixtures, verifyReceivedImagePreview } from './received-media-fixture.mjs';
import { createGroup, openGroup } from './browser-group-fixture.mjs';

const multipartPrefixBytes = 5 * 1024 * 1024;

test('should upload and download four real attachments from the browser in both private and group conversations', { timeout: 180_000 }, async (t) => {
  requireBrowserAttachmentSdkExports();
  const browserEngine = process.env.MP_BROWSER_ENGINE ?? 'chromium';
  /** Sends the same files through the selected stack's authenticated browser session. */
  async function exercise({ browser, webOrigin, users, gatewayOrigin, storageOrigin, sql, countCommittedObjects, build }) {
    const contexts = [];
    try {
      const pages = [];
      for (const user of users.slice(0, 2)) {
        const context = await newLoopbackGatewayContext(browser, webOrigin, gatewayOrigin, storageOrigin);
        contexts.push(context);
        const page = await context.newPage();
        await page.goto(webOrigin);
        await signIn(page, user);
        pages.push(page);
      }
      const [sender, receiver] = pages;
      const senderName = await ownUsername(sender);
      const receiverName = await ownUsername(receiver);
      const files = await makeMediaInputs(sender, browserEngine, webOrigin);

      await openPeer(sender, receiverName, 'bob');
      await openPeer(receiver, senderName, 'alice');
      await cancelRealAttachmentUpload(sender, storageOrigin);
      const dm = await exchangeAttachments(sender, receiver, files, '私聊', storageOrigin);
      await sender.waitForURL(/\/im\/c\/conv_[0-9a-f]{64}$/);
      const privateAddress = sender.url();

      const groupTitle = '浏览器附件验收群';
      await createGroup(sender, groupTitle, receiverName);
      await openGroup(receiver, groupTitle);
      const group = await exchangeAttachments(sender, receiver, files, '群聊', storageOrigin);
      await sender.waitForURL((url) => url.href !== privateAddress && /\/im\/c\/conv_[0-9a-f]{64}$/.test(url.pathname));
      const groupAddress = sender.url();

      const outsider = await newLoopbackGatewayContext(browser, webOrigin, gatewayOrigin, storageOrigin);
      contexts.push(outsider);
      const outsiderPage = await outsider.newPage();
      for (const address of [privateAddress, groupAddress]) {
        await outsiderPage.goto(address);
        await signIn(outsiderPage, users[2]);
        await outsiderPage.getByRole('alert').getByText('当前账号无法打开此会话链接。', { exact: true }).waitFor();
        assert.equal(await outsiderPage.getByRole('article').count(), 0);
        assert.equal(await outsiderPage.getByRole('button', { name: '下载', exact: true }).count(), 0);
      }
      assert.equal(await sql('SELECT count(*) FROM ab_im.im_messages WHERE attachment_id IS NOT NULL;'), '8');
      assert.equal(await countCommittedObjects(), 8);
      t.diagnostic(JSON.stringify({ ...build, browserEngine, private: dm, group, unauthorizedLinks: 2, committedObjects: 8 }));
    } finally {
      await Promise.all(contexts.map((context) => context.close()));
    }
  }
  if (process.env.IM_VERIFY_DOCKER_CONTENT === '1') {
    await withDockerBrowserRuntime(browserEngine, exercise);
  } else {
    await withLocalMinioBucket(async (attachmentStorage, { listKeys }) => {
      const storageOrigin = attachmentStorage.MP_TEST_ATTACHMENT_S3_ENDPOINT;
      await withLocalBrowserRuntime(({ browser, webOrigin, runtime, additional }) =>
        exercise({ browser, webOrigin, users: runtime.receipt.users, gatewayOrigin: additional.origin,
          storageOrigin, sql: additional.sql,
          countCommittedObjects: async () => (await listKeys()).filter((key) => key.startsWith('im-attachments/')).length }), {
        browserEngine,
        attachmentUploadOrigin: storageOrigin,
        setupRuntime: async (options) => ({
          ...await startLocalGatewayRuntime({ ...options, attachmentStorage, attachmentDirectUpload: true }),
          sql: options.sql,
        }),
      });
    });
  }
});

/** Encodes the shared media fixtures, using Chromium for consistent MP4 input on both engines. */
async function makeMediaInputs(sender, engine, webOrigin) {
  let encoder;
  try {
    if (engine !== 'chromium') encoder = await launchTestBrowser({ engine: 'chromium' });
    const page = encoder ? await encoder.newPage() : sender;
    if (encoder) await page.goto(webOrigin);
    const fixtures = await mediaFixtures(page, { audioSamples: 1024 * 1024 });
    return fixtures.map((fixture) => {
      const bytes = Buffer.from(fixture.bytes, 'base64');
      if (fixture.kind !== 'file') return { ...fixture, buffer: bytes };
      // Keep the unsafe-to-preview type while forcing exactly two presigned parts.
      assert.ok(bytes.length > 0 && bytes.length < multipartPrefixBytes);
      return { ...fixture, filename: '附件验收.html', buffer: Buffer.concat([bytes, Buffer.alloc(multipartPrefixBytes, 0x20)]) };
    });
  } finally {
    await encoder?.close();
  }
}

/** Sends from the browser file picker and compares the recipient's actual downloaded bytes. */
async function exchangeAttachments(sender, receiver, files, conversation, storageOrigin) {
  const sizes = {};
  const received = receiver.getByRole('log', { name: '聊天记录' });
  const sent = sender.getByRole('log', { name: '聊天记录' });
  for (const file of files) {
    const caption = `${conversation}附件验收 ${file.filename}`;
    await sender.bringToFront();
    await sender.getByLabel('消息', { exact: true }).fill(caption);
    await stageAttachment(sender, file, file.kind === 'photo' ? 'paste' : file.kind === 'video' ? 'drop' : 'picker');
    const staged = sender.getByRole('list', { name: '待发送附件' }).getByRole('listitem').filter({ hasText: file.filename });
    let multipart;
    if (file.kind === 'file') multipart = await resumePresignedMultipart(sender, staged, storageOrigin);
    else {
      const send = staged.getByRole('button', { name: '发送附件', exact: true });
      if (file.kind === 'photo') await send.evaluate((button) => { button.click(); button.click(); });
      else await send.click();
    }
    await sent.getByRole('article', { name: '我发送的消息' }).getByText(caption, { exact: true }).waitFor();
    await receiver.bringToFront();
    const message = received.getByRole('article', { name: '收到的消息' }).filter({
      has: receiver.getByText(caption, { exact: true }),
    });
    const card = message.getByRole('group').filter({ has: receiver.getByText(file.filename, { exact: true }) });
    await card.getByText(file.filename, { exact: true }).waitFor();
    if (file.kind === 'photo') await verifyReceivedImagePreview(receiver, card, file.filename, [32, 32]);
    if (file.kind === 'file') assert.equal(await card.getByRole('button', { name: '预览', exact: true }).count(), 0);
    let playbackStarted;
    if (file.kind === 'audio' || file.kind === 'video') playbackStarted = await verifyMediaPlayback(receiver, card, file);
    const [download] = await Promise.all([
      receiver.waitForEvent('download'),
      card.getByRole('button', { name: '下载', exact: true }).click(),
    ]);
    assert.equal(download.suggestedFilename(), file.filename);
    const bytes = await readFile(await download.path());
    assert.equal(bytes.byteLength, file.buffer.byteLength);
    const digest = createHash('sha256').update(bytes).digest('hex');
    assert.equal(digest, createHash('sha256').update(file.buffer).digest('hex'));
    sizes[file.kind] = { bytes: bytes.byteLength, sha256: digest,
      ...(file.kind === 'photo' && { previewDecoded: true }), ...(playbackStarted !== undefined && { playbackStarted }),
      ...(multipart && { multipart }) };
  }
  assert.equal(await received.getByRole('article', { name: '收到的消息' }).count(), files.length);
  return sizes;
}

/** Aborts a real direct PUT from the composer and proves cancellation removes the pending job. */
async function cancelRealAttachmentUpload(sender, storageOrigin) {
  const caption = '取消附件验收';
  const file = { filename: '取消附件.bin', mime_type: 'application/octet-stream', buffer: Buffer.alloc(512 * 1024, 0x6a) };
  await sender.getByLabel('消息', { exact: true }).fill(caption);
  await stageAttachment(sender, file, 'picker');
  const staged = sender.getByRole('list', { name: '待发送附件' }).getByRole('listitem').filter({ hasText: file.filename });
  let release;
  const held = new Promise((resolve) => { release = resolve; });
  const routeHandler = async (route) => {
    const request = route.request();
    const url = new URL(request.url());
    if (url.origin === storageOrigin && request.method() === 'PUT') {
      await held;
      try { return await route.abort('failed'); }
      catch { return; }
    }
    return route.fallback();
  };
  await sender.route('**/*', routeHandler);
  try {
    await staged.getByRole('button', { name: '发送附件', exact: true }).click();
    await staged.getByRole('button', { name: '取消附件', exact: true }).waitFor();
    await staged.getByRole('button', { name: '取消附件', exact: true }).click();
    await staged.waitFor({ state: 'detached' });
    assert.equal(await sender.getByRole('log', { name: '聊天记录' }).getByText(caption, { exact: true }).count(), 0);
  } finally {
    release();
    await sender.unroute('**/*', routeHandler);
  }
}

/** Stages the first media files through the real clipboard and drag targets before upload. */
async function stageAttachment(sender, file, mode) {
  if (mode === 'picker') {
    await sender.getByLabel('上传文件').setInputFiles({
      name: file.filename, mimeType: file.mime_type, buffer: file.buffer,
    });
    return;
  }
  const base64 = file.buffer.toString('base64');
  const textbox = sender.getByLabel('消息', { exact: true });
  await textbox.evaluate((element, input) => {
    const bytes = Uint8Array.from(atob(input.base64), (character) => character.charCodeAt(0));
    const transfer = new DataTransfer();
    transfer.items.add(new File([bytes], input.name, { type: input.mime }));
    const event = input.mode === 'paste'
      ? new ClipboardEvent('paste', { bubbles: true, cancelable: true, clipboardData: transfer })
      : new DragEvent('drop', { bubbles: true, cancelable: true, dataTransfer: transfer });
    element.dispatchEvent(event);
  }, { base64, name: file.filename, mime: file.mime_type, mode });
}

/** Interrupts the second signed PUT, then verifies the browser reuses the accepted first part. */
async function resumePresignedMultipart(sender, staged, storageOrigin) {
  const acceptedParts = [];
  const uploadIds = new Set();
  let interrupted = 0;
  const secondPart = (url) => url.origin === storageOrigin && url.searchParams.get('partNumber') === '2';
  const interrupt = (route) => {
    if (route.request().method() !== 'PUT') return route.fallback();
    interrupted += 1;
    return route.abort('failed');
  };
  const track = (response) => {
    const url = new URL(response.url());
    const part = url.searchParams.get('partNumber');
    if (!response.ok() || response.request().method() !== 'PUT' || url.origin !== storageOrigin || !part) return;
    acceptedParts.push(Number(part));
    uploadIds.add(url.searchParams.get('uploadId'));
  };
  sender.on('response', track);
  try {
    await sender.route(secondPart, interrupt);
    await staged.getByRole('button', { name: '发送附件', exact: true }).click();
    const retry = staged.getByRole('button', { name: '重试附件', exact: true });
    await retry.waitFor();
    assert.ok(interrupted > 0, 'the second signed PUT must have been interrupted');
    assert.deepEqual(acceptedParts, [1]);
    await sender.unroute(secondPart, interrupt);
    const [response] = await Promise.all([
      sender.waitForResponse((receipt) => receipt.request().method() === 'PUT' && secondPart(new URL(receipt.url()))),
      retry.click(),
    ]);
    assert.equal(response.status(), 200);
    assert.deepEqual(acceptedParts, [1, 2]);
    assert.ok(uploadIds.size === 1 && !uploadIds.has(null) && !uploadIds.has(''), 'both parts must reuse the same upload');
    return { acceptedParts, interrupted };
  } finally {
    sender.off('response', track);
    await sender.unroute(secondPart, interrupt);
  }
}

/** Verifies that production Auth and Wire2 can supply both a specific interval and the native player. */
async function verifyMediaPlayback(receiver, card, file) {
  await card.getByRole('button', { name: '预览', exact: true }).click();
  const viewer = receiver.getByRole('dialog', { name: file.filename });
  const player = viewer.locator(file.kind);
  const source = await player.evaluate((element) => element.src);
  assert.equal(new URL(source).origin, new URL(receiver.url()).origin);
  assert.match(new URL(source).pathname, /^\/im\/media\/[a-f0-9-]{36}$/);
  const [start, end] = file.kind === 'audio' ? [500123, 2000122] : [1, 3];
  const range = await receiver.evaluate(async ({ url, start, end }) => {
    const response = await fetch(url, { headers: { Range: `bytes=${start}-${end}` } });
    const bytes = await response.arrayBuffer();
    const hash = new Uint8Array(await crypto.subtle.digest('SHA-256', bytes));
    return { status: response.status, bounds: response.headers.get('content-range'),
      size: bytes.byteLength, digest: Array.from(hash, (byte) => byte.toString(16).padStart(2, '0')).join('') };
  }, { url: source, start, end });
  assert.deepEqual(range, {
    status: 206,
    bounds: `bytes ${start}-${end}/${file.buffer.length}`,
    size: end - start + 1,
    digest: createHash('sha256').update(file.buffer.subarray(start, end + 1)).digest('hex'),
  });
  try {
    await player.evaluate(async (element) => { element.muted = true; await element.play(); });
    await receiver.waitForFunction((kind) => document.querySelector(`dialog[open] ${kind}`)?.currentTime > 0, file.kind);
  } catch (error) {
    const webkit = await receiver.evaluate(() => /Safari\//.test(navigator.userAgent) && !/Chrome\//.test(navigator.userAgent));
    if (!webkit) throw error;
    await viewer.getByRole('button', { name: '关闭预览' }).click();
    await viewer.waitFor({ state: 'detached' });
    return false;
  }
  await viewer.getByRole('button', { name: '关闭预览' }).click();
  await viewer.waitFor({ state: 'detached' });
  return true;
}
