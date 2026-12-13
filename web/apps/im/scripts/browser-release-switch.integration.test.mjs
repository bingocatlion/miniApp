import assert from 'node:assert/strict';
import { createHash, randomUUID } from 'node:crypto';
import { once } from 'node:events';
import { constants } from 'node:fs';
import { cp, mkdtemp, readFile, readdir, rename, rm, symlink } from 'node:fs/promises';
import { createServer } from 'node:http';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';
import { openPeer, ownUsername, signIn } from './browser-dm-fixture.mjs';
import { launchTestBrowser, newLoopbackGatewayContext } from './browser-test-engine.mjs';
import { browserAssetPath, createDockerAcceptanceWeb } from './docker-acceptance-web.mjs';
import { withLocalBrowserRuntime } from './local-browser-fixture.mjs';
import { startLocalGatewayRuntime } from './local-gateway-runtime.mjs';

const browserEngine = process.env.MP_BROWSER_ENGINE ?? 'chromium';
const currentDirectory = fileURLToPath(new URL('../dist', import.meta.url));

/** Fingerprints the entry, WASM and checksum inventory when present in the archived release. */
async function buildHashes(directory) {
  const assets = path.join(directory, 'assets');
  const wasm = (await readdir(assets)).filter((file) => file.endsWith('.wasm'));
  assert.equal(wasm.length, 1);
  const inventory = await readFile(path.join(directory, 'SHA256SUMS')).catch((error) => {
    if (error.code !== 'ENOENT') throw error;
    return null;
  });
  return { html: hash(await readFile(path.join(directory, 'index.html'))), wasm: hash(await readFile(path.join(assets, wasm[0]))),
    checksums: inventory ? hash(inventory) : null };
}

/** Hashes the exact bytes returned by the deployed static server. */
function hash(bytes) {
  return createHash('sha256').update(bytes).digest('hex');
}

/** Rechecks the inventory and each delivered file on the same origin before or after a switch. */
async function verifyDeliveredFiles(origin, expected) {
  const inventory = await fetch(new URL('/SHA256SUMS', origin), { redirect: 'error' });
  if (expected === null) {
    assert.equal(inventory.status, 404, 'The earlier archive has no checksum inventory');
    return 0;
  }
  assert.equal(inventory.status, 200);
  const text = await inventory.text();
  assert.equal(hash(text), expected);
  const entries = text.trimEnd().split('\n');
  for (const entry of entries) {
    const match = /^([a-f0-9]{64}) {2}(\S+)$/.exec(entry);
    assert.ok(match, `Invalid static checksum entry: ${entry}`);
    const [, digest, file] = match;
    assert.ok(browserAssetPath.test(`/${file}`) || /^[a-zA-Z0-9][a-zA-Z0-9._-]*$/.test(file),
      `Invalid published file name: ${file}`);
    const response = await fetch(new URL(`/${file}`, origin), { redirect: 'error' });
    assert.equal(response.status, 200, file);
    assert.equal(hash(Buffer.from(await response.arrayBuffer())), digest, file);
  }
  return entries.length;
}

/** Enters the served build at the same origin and authenticates the existing browser context. */
async function enterBuild(page, url, user, expectedHash) {
  const response = await page.goto(url);
  assert.equal(response?.status(), 200);
  assert.equal(hash(await response.body()), expectedHash);
  await signIn(page, user);
}

/** Publishes a checked release without moving its files out from under active requests. */
async function activateRelease(active, release) {
  const next = `${active}.next`;
  await symlink(release, next);
  await rename(next, active);
}

/** Reads the device identifier without reading credentials or exporting private keys. */
function deviceId(page) {
  return page.evaluate(() => new Promise((resolve, reject) => {
    const open = indexedDB.open('mp-im-browser-device-v1');
    open.onupgradeneeded = () => open.transaction.abort();
    open.onerror = () => reject(open.error);
    open.onsuccess = () => {
      const db = open.result;
      const transaction = db.transaction('keys');
      const record = transaction.objectStore('keys').get('device');
      transaction.oncomplete = () => { db.close(); resolve(record.result?.deviceId); };
      transaction.onabort = () => { db.close(); reject(transaction.error); };
    };
  }));
}

/** Submits a message through the actual Web composer. */
async function send(page, body) {
  await page.getByLabel('消息', { exact: true }).fill(body);
  await page.getByRole('button', { name: '发送', exact: true }).click();
}

/** Confirms that the server's sequence identifies exactly one message in the current timeline. */
async function sequence(page, body) {
  const row = page.getByRole('log', { name: '聊天记录' }).getByRole('article').filter({ hasText: body });
  await row.waitFor();
  const value = await row.getAttribute('data-message-sequence');
  assert.match(value, /^[1-9]\d*$/);
  assert.equal(await row.count(), 1);
  return value;
}

test('should load distinct static releases and rollback in the same browser without an IM backend', { timeout: 30000 }, async (t) => {
  const oldDirectory = process.env.IM_PREVIOUS_WEB_DIST;
  assert.ok(oldDirectory, 'IM_PREVIOUS_WEB_DIST must identify the previous built Web IM directory');
  const previous = await buildHashes(oldDirectory);
  const current = await buildHashes(currentDirectory);
  assert.notEqual(previous.html, current.html);
  assert.equal(previous.wasm, current.wasm);
  const deployment = await mkdtemp(path.join(tmpdir(), 'standalone-web-im-static-switch-'));
  const active = path.join(deployment, 'active');
  let web;
  let browser;
  try {
    await activateRelease(active, path.resolve(oldDirectory));
    web = await createDockerAcceptanceWeb(active, createServer((_request, response) => response.writeHead(404).end()));
    web.listen(0, '127.0.0.1');
    await once(web, 'listening');
    const webOrigin = `http://127.0.0.1:${web.address().port}`;
    const conversation = `${webOrigin}/im/c/conv_${'a'.repeat(64)}`;
    browser = await launchTestBrowser({ engine: browserEngine });
    const page = await browser.newPage();

    /** Checks the login shell and exact entry bytes at the retained conversation URL. */
    async function loadShell(release) {
      const response = await page.goto(conversation);
      assert.equal(response?.status(), 200);
      assert.equal(hash(await response.body()), release.html);
      await page.getByRole('heading', { name: '登录消息' }).waitFor();
      assert.equal(page.url(), conversation);
    }

    await loadShell(previous);
    await verifyDeliveredFiles(webOrigin, previous.checksums);
    await activateRelease(active, currentDirectory);
    await loadShell(current);
    const verifiedCurrentFiles = await verifyDeliveredFiles(webOrigin, current.checksums);
    assert.ok(verifiedCurrentFiles > 0);
    await page.evaluate(() => navigator.serviceWorker.register('/im-push-worker.js', { scope: '/im/' }).then(() => undefined));
    await page.waitForFunction(() => navigator.serviceWorker.controller?.scriptURL.endsWith('/im-push-worker.js'));
    await activateRelease(active, path.resolve(oldDirectory));
    await loadShell(previous);
    await verifyDeliveredFiles(webOrigin, previous.checksums);
    t.diagnostic(JSON.stringify({ browserEngine, previous, current, verifiedCurrentFiles,
      currentWorkerControlled: true, sameConversationAddress: true, rollbackShellRestored: true }));
  } finally {
    try { await browser?.close(); }
    finally {
      if (web) await new Promise((resolve) => web.close(resolve));
      await rm(deployment, { recursive: true, force: true });
    }
  }
});

test('should find users from the sidebar and retain both versions of committed history after a static rollback', { timeout: 150_000 }, async (t) => {
  const oldDirectory = process.env.IM_PREVIOUS_WEB_DIST;
  assert.ok(oldDirectory, 'IM_PREVIOUS_WEB_DIST must identify the previous built Web IM directory');
  const previous = await buildHashes(oldDirectory);
  const current = await buildHashes(currentDirectory);
  assert.ok(current.checksums, 'The current static build must include the checksum inventory');
  assert.notEqual(previous.html, current.html, 'the releases must serve distinct built assets');
  assert.equal(previous.wasm, current.wasm, 'this rollback reuses the frozen WASM package');
  const deployment = await mkdtemp(path.join(tmpdir(), 'standalone-web-im-release-switch-'));
  const active = path.join(deployment, 'active');
  const previousRelease = path.join(deployment, 'previous');
  const currentRelease = path.join(deployment, 'current');
  try {
    await cp(oldDirectory, previousRelease, { recursive: true, mode: constants.COPYFILE_FICLONE });
    await cp(currentDirectory, currentRelease, { recursive: true, mode: constants.COPYFILE_FICLONE });
    await activateRelease(active, previousRelease);
    await withLocalBrowserRuntime(async ({ browser, webOrigin, runtime, additional }) => {
      const [aliceUser, bobUser] = runtime.receipt.users;
      const aliceContext = await newLoopbackGatewayContext(browser, webOrigin, additional.origin);
      const bobContext = await newLoopbackGatewayContext(browser, webOrigin, additional.origin);
      const alice = await aliceContext.newPage();
      const bob = await bobContext.newPage();
      const oldMessage = `旧版已提交 ${randomUUID()}`;
      const newMessage = `新版已提交 ${randomUUID()}`;
      try {
        await verifyDeliveredFiles(webOrigin, previous.checksums);
        await enterBuild(alice, webOrigin, aliceUser, previous.html);
        await enterBuild(bob, webOrigin, bobUser, previous.html);
        const devices = await Promise.all([deviceId(alice), deviceId(bob)]);
        assert.ok(devices.every(Boolean));
        const bobUsername = await ownUsername(bob);
        await openPeer(alice, bobUsername, 'bob');
        await openPeer(bob, await ownUsername(alice), 'alice');
        await send(alice, oldMessage);
        await bob.bringToFront();
        const oldSequence = await sequence(bob, oldMessage);
        await alice.getByRole('article').filter({ hasText: oldMessage }).getByText('已读', { exact: true }).waitFor();
        await alice.waitForURL(/\/im\/c\/conv_[0-9a-f]{64}$/);
        const conversation = alice.url();

        await activateRelease(active, currentRelease);
        const verifiedCurrentFiles = await verifyDeliveredFiles(webOrigin, current.checksums);
        assert.ok(verifiedCurrentFiles > 0);
        await enterBuild(alice, webOrigin, aliceUser, current.html);
        await alice.getByRole('searchbox', { name: '搜索会话' }).fill(bobUsername.toUpperCase());
        await alice.getByRole('button', { name: '搜索用户', exact: true }).click();
        await alice.getByRole('dialog').getByRole('button', { name: '与 bob 聊天', exact: true }).click();
        assert.equal(await sequence(alice, oldMessage), oldSequence);
        assert.equal(await alice.getByRole('searchbox', { name: '搜索会话' }).inputValue(), '');

        await bob.setViewportSize({ width: 390, height: 844 });
        await enterBuild(bob, webOrigin, bobUser, current.html);
        const filter = bob.getByRole('searchbox', { name: '搜索会话' });
        await filter.fill('alice');
        await filter.press('Enter');
        const dialog = bob.getByRole('dialog', { name: '新建会话' });
        await dialog.getByRole('button', { name: '与 alice 聊天', exact: true }).click();
        assert.equal(await sequence(bob, oldMessage), oldSequence);
        await send(bob, newMessage);
        await alice.bringToFront();
        const newSequence = await sequence(alice, newMessage);
        await bob.getByRole('article').filter({ hasText: newMessage }).getByText('已读', { exact: true }).waitFor();
        assert.notEqual(newSequence, oldSequence);

        await activateRelease(active, previousRelease);
        await verifyDeliveredFiles(webOrigin, previous.checksums);
        await enterBuild(alice, conversation, aliceUser, previous.html);
        await enterBuild(bob, conversation, bobUser, previous.html);
        for (const page of [alice, bob]) {
          assert.equal(await sequence(page, oldMessage), oldSequence);
          assert.equal(await sequence(page, newMessage), newSequence);
          assert.equal(page.url(), conversation);
        }
        assert.deepEqual(await Promise.all([deviceId(alice), deviceId(bob)]), devices);
        t.diagnostic(JSON.stringify({ browserEngine, previous, current, desktopUsernameSearch: true,
          narrowNicknameSearch: true, sameOriginAndDevices: true, bothMessagesRetained: true, realReadReceipts: 2,
          verifiedCurrentFiles, rollbackInventoryMatches: true }));
      } finally {
        await Promise.all([aliceContext.close(), bobContext.close()]);
      }
    }, { browserEngine, staticWebDirectory: active, setupRuntime: startLocalGatewayRuntime });
  } finally {
    await rm(deployment, { recursive: true, force: true });
  }
});
