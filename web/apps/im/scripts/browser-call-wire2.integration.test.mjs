import assert from 'node:assert/strict';
import { setTimeout as delay } from 'node:timers/promises';
import { fileURLToPath } from 'node:url';
import { test } from 'node:test';
import { controlWire2Disconnect, observeRealBrowserCallMedia } from './browser-call-media-fixture.mjs';
import { openPeer, ownUsername, signIn } from './browser-dm-fixture.mjs';
import { requireBrowserCallSdkExports } from './browser-sdk-requirements.mjs';
import { newLoopbackGatewayContext } from './browser-test-engine.mjs';
import { verifyStaticSdk } from './docker-acceptance-matrix.mjs';
import { withDockerBrowserRuntime } from './docker-browser-fixture.mjs';
import { withLoopbackTurn } from './local-turn-runtime.mjs';

/** Waits for a concrete storage observation within the current call's deadline. */
async function waitForCallStorage(sql, query, ready, description) {
  const deadline = Date.now() + 10_000;
  while (Date.now() < deadline) {
    const count = Number(await sql(query));
    if (ready(count)) return count;
    await delay(100);
  }
  assert.fail(description);
}

/** Opens a signed-in page on the built application using the current context's original device keys. */
async function openCallPage(context, fixture, user, narrow = false) {
  const page = await context.newPage();
  page.setDefaultTimeout(14_000);
  if (narrow) await page.setViewportSize({ width: 390, height: 844 });
  await page.goto(fixture.webOrigin);
  await signIn(page, user);
  return page;
}

/** Opens the application's real certified device picker and selects a specific device when known. */
async function chooseDevice(page, count, deviceId) {
  await page.bringToFront();
  await page.getByRole('button', { name: '发起通话', exact: true }).click();
  const picker = page.getByRole('dialog', { name: '发起通话', exact: true });
  const devices = picker.getByRole('radio');
  await devices.nth(count - 1).waitFor();
  assert.equal(await devices.count(), count);
  if (deviceId) await picker.locator(`input[type="radio"][value="${deviceId}"]`).check();
  return picker;
}

/** Accepts a real offer through the UI and proves both browsers receive media through TURN. */
async function answerVideoCall(sender, receiver, sibling) {
  const incoming = receiver.getByRole('dialog', { name: '来电', exact: true });
  await receiver.bringToFront();
  await incoming.getByRole('button', { name: '视频接听', exact: true }).click();
  const pages = [sender, receiver];
  await Promise.all(pages.map((page) => page.getByText('通话中', { exact: true }).waitFor()));
  const media = await Promise.all(pages.map(async (page) => {
    await page.waitForFunction(async () => {
      const { audio, video, selected, attached } = await window.callMediaFixture.statistics();
      return audio > 0 && video > 0 && selected.join('/') === 'relay/relay' && attached.join('/') === 'audio/video';
    }, null, { timeout: 16_000, polling: 100 });
    return page.evaluate(() => window.callMediaFixture.statistics());
  }));
  assert.equal(await sibling.getByRole('dialog', { name: '来电', exact: true }).count(), 0);
  assert.equal(await sibling.evaluate(() => window.callMediaFixture.peers.length), 0);
  await sender.bringToFront();
  await sender.getByRole('dialog', { name: '通话', exact: true }).getByRole('button', { name: '挂断', exact: true }).click();
  await Promise.all(pages.map(async (page) => {
    await page.getByRole('dialog', { name: '通话', exact: true }).waitFor({ state: 'hidden' });
    await page.waitForFunction(() => window.callMediaFixture.released(), null, { polling: 100 });
    await page.evaluate(() => window.callMediaFixture.releaseGenerators());
  }));
  return media;
}

test('should call the chosen device over real Wire2 and recover its video offer from the offline mailbox', { timeout: 210_000 }, async (t) => {
  requireBrowserCallSdkExports();
  const dist = process.env.IM_DOCKER_WEB_DIST ?? fileURLToPath(new URL('../dist', import.meta.url));
  await verifyStaticSdk(dist);
  const browserEngine = process.env.MP_BROWSER_ENGINE ?? 'chromium';
  const report = await withLoopbackTurn((turn) => withDockerBrowserRuntime(browserEngine, async (fixture) => {
    const { browser, webOrigin, gatewayOrigin, users, sql } = fixture;
    const contexts = [];
    try {
      for (let index = 0; index < 3; index++) {
        const context = await newLoopbackGatewayContext(browser, webOrigin, gatewayOrigin);
        contexts.push(context);
        if (browserEngine === 'webkit') await context.grantPermissions(['camera', 'microphone'], { origin: webOrigin });
        await observeRealBrowserCallMedia(context);
      }
      const [aliceContext, bobContext, siblingContext] = contexts;
      await controlWire2Disconnect(bobContext, new URL('/ws/integrated', gatewayOrigin).href.replace(/^https:/, 'wss:'));
      const alice = await openCallPage(aliceContext, fixture, users[0]);
      const bob = await openCallPage(bobContext, fixture, users[1], true);
      const aliceUsername = await ownUsername(alice);
      const bobUsername = await ownUsername(bob);
      await openPeer(alice, bobUsername, 'bob');
      await openPeer(bob, aliceUsername, 'alice');
      const endpoints = 'SELECT count(*) FROM ab_im.p2p_peers;';
      await waitForCallStorage(sql, endpoints, (count) => count === 2, 'The first two devices did not advertise after publishing keys');
      const onlyDevice = await chooseDevice(alice, 1);
      const bobDevice = await onlyDevice.getByRole('radio').inputValue();
      assert.match(bobDevice, /^[1-9][0-9]{0,18}$/);
      await onlyDevice.getByRole('button', { name: '取消', exact: true }).click();

      const sibling = await openCallPage(siblingContext, fixture, users[1]);
      assert.equal(await ownUsername(sibling), bobUsername);
      await openPeer(sibling, aliceUsername, 'alice');
      await waitForCallStorage(sql, endpoints, (count) => count === 3, 'The sibling device did not advertise');
      assert.equal(await sql('SELECT count(DISTINCT device_id) FROM ab_im.p2p_call_device_keys;'), '3');
      const picker = await chooseDevice(alice, 2, bobDevice);
      const siblingDevice = (await picker.getByRole('radio').evaluateAll((inputs) => inputs.map((input) => input.value)))
        .find((device) => device !== bobDevice);
      assert.match(siblingDevice, /^[1-9][0-9]{0,18}$/);
      // Wire2 payload type 6 carries the opaque authenticated call frame in the device mailbox.
      const queuedFor = (device) => `SELECT count(*) FROM ab_im.p2p_mailbox_items WHERE target_device_id=${device} AND payload_type=6;`;
      await picker.getByRole('button', { name: '视频通话', exact: true }).click();
      await bob.getByRole('dialog', { name: '来电', exact: true }).waitFor();
      assert.equal(await sql(queuedFor(bobDevice)), '0', 'The first offer must reach the live stream without falling back to the mailbox');
      const online = await answerVideoCall(alice, bob, sibling);

      const offlinePicker = await chooseDevice(alice, 2, bobDevice);
      await bob.evaluate(() => window.wire2CallFixture.disconnect());
      await bob.waitForFunction(() => window.wire2CallFixture.closed(), null, { timeout: 5000, polling: 100 });
      await bob.close();
      await offlinePicker.getByRole('button', { name: '视频通话', exact: true }).click();
      await waitForCallStorage(sql, queuedFor(bobDevice), (count) => count > 0, 'The offline target did not receive a durable offer');
      assert.equal(await sql(queuedFor(siblingDevice)), '0');
      const restored = await openCallPage(bobContext, fixture, users[1], true);
      await restored.getByRole('dialog', { name: '来电', exact: true }).waitFor();
      const offline = await answerVideoCall(alice, restored, sibling);
      await waitForCallStorage(sql, queuedFor(bobDevice), (count) => count === 0, 'The processed device mailbox signals were not acknowledged');
      return { ...fixture.build, browserEngine, threePublishedDeviceKeys: true, siblingDeviceIsolated: true,
        onlineStockBrowser: online, offlineTargetReconnectedAndAcknowledged: true, offlineStockBrowser: offline };
    } finally { await Promise.all(contexts.map((context) => context.close())); }
  }, { turn }));
  t.diagnostic(JSON.stringify(report));
});
