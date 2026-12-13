import assert from 'node:assert/strict';
import { randomUUID } from 'node:crypto';
import path from 'node:path';
import { test } from 'node:test';
import { chromium } from 'playwright-core';
import { login, openPeer, ownUsername, startFullWidthGateway } from './browser-dm-fixture.mjs';
import { withLocalBrowserRuntime } from './local-browser-fixture.mjs';
import { credentialProxy, enroll, runProbe } from './native-group-fixture.mjs';
import { freeLoopbackPort } from './local-auth-runtime.mjs';
import { startLocalGatewayRuntime } from './local-gateway-runtime.mjs';

test('should relay start and cancel to only the native recipient without changing durable positions', {
  timeout: 120_000, skip: !process.env.IM_NATIVE_GROUP_PROBE_BIN,
}, async () => {
  await withLocalBrowserRuntime(async ({ runtime, additional }) => {
    const proxy = await credentialProxy(runtime);
    try {
      const identities = [];
      for (const user of runtime.receipt.users) identities.push(await enroll(runtime, user));
      const receipt = await runProbe(process.env.IM_NATIVE_GROUP_PROBE_BIN, {
        auth_proxy: proxy.origin, gateway: additional.origin.replace('https:', 'wss:') + '/ws/integrated',
        app_ref: runtime.receipt.host_ref, operation: randomUUID(),
        storage_root: path.join(runtime.directory, 'native-private-typing'), identities, verify_typing: true,
      }, path.join(runtime.directory, 'gateway-cert.pem'), 'native-private-typing');
      assert.deepEqual(receipt.received, [true, false]);
      assert.equal(receipt.sender_id, '9007199254740993');
      assert.equal(receipt.receiver_id, '9007199254740994');
      assert.equal(receipt.positions_unchanged, true);
      assert.equal(receipt.outsider_received, false);
    } finally { await proxy.stop(); }
  }, { setupRuntime: (options) => startFullWidthGateway(options) });
});

test('should relay ordinary group typing only to current members with no durable position', { timeout: 120_000 }, async (t) => {
  const binary = process.env.IM_NATIVE_GROUP_PROBE_BIN;
  assert.ok(binary, 'explicit compiled native probe required');
  await withLocalBrowserRuntime(async ({ runtime, additional }) => {
    const proxy = await credentialProxy(runtime);
    let relayProxy;
    try {
      const relayGateway = additional.relay.origin.replace('https:', 'wss:') + '/ws/integrated';
      relayProxy = await credentialProxy(runtime, relayGateway);
      const identities = [];
      for (const user of runtime.receipt.users) identities.push(await enroll(runtime, user));
      const receipt = await runProbe(binary, {
        auth_proxy: proxy.origin, gateway: additional.origin.replace('https:', 'wss:') + '/ws/integrated',
        app_ref: runtime.receipt.host_ref, operation: randomUUID(),
        storage_root: path.join(runtime.directory, 'native-group-typing'), identities, verify_group_typing: true,
        group_typing_relay: { auth_proxy: relayProxy.origin, gateway: relayGateway },
      }, path.join(runtime.directory, 'gateway-cert.pem'), 'native-group-typing');
      assert.ok(BigInt(receipt.group_id) > BigInt(Number.MAX_SAFE_INTEGER));
      assert.deepEqual(receipt.received, [true, false]);
      for (const key of ['positions_unchanged', 'nonmember_denied', 'removed_member_denied', 'second_recipient_after_invite',
        'cross_app_denied', 'thread_selector_denied', 'relayed_across_nodes']) assert.equal(receipt[key], true, key);
      t.diagnostic(JSON.stringify(receipt));
    } finally {
      try { await relayProxy?.stop(); } finally { await proxy.stop(); }
    }
  }, { setupRuntime: async (options) => {
    await options.sql("SELECT setval('ab_im.chats_id_seq',9007199254740993,false);");
    const primary = await startFullWidthGateway(options);
    try {
      const relay = await startLocalGatewayRuntime({ ...options, gatewayPort: await freeLoopbackPort(), reuseCertificate: true });
      return { ...primary, relay, async stop() {
        try { await relay.stop(); } finally { await primary.stop(); }
      } };
    } catch (error) {
      await primary.stop();
      throw error;
    }
  } });
});

test('should start and cancel private typing across two authenticated Wire2 browser clients', { timeout: 120_000 }, async () => {
  await withLocalBrowserRuntime(async ({ browser, webOrigin, runtime, additional }) => {
    const receiverBrowser = await chromium.launch({
      executablePath: process.env.MP_CHROMIUM_PATH ?? '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome',
      args: additional.browserArgs,
    });
    let alice;
    let bob;
    try {
      const [aliceUser, bobUser] = runtime.receipt.users;
      alice = await login(browser, webOrigin, aliceUser);
      bob = await login(receiverBrowser, webOrigin, bobUser);
      await openPeer(alice.page, await ownUsername(bob.page), 'bob');
      await openPeer(bob.page, await ownUsername(alice.page), 'alice');
      await alice.page.waitForFunction(() => !document.hidden);
      await bob.page.waitForFunction(() => !document.hidden);
      const composer = alice.page.getByRole('textbox', { name: '消息', exact: true });
      const typing = bob.page.locator('.chat-heading').getByText('正在输入…', { exact: true });
      await composer.fill('输入状态联验草稿');
      await typing.waitFor({ state: 'visible', timeout: 6_000 });
      const history = bob.page.getByRole('log', { name: '聊天记录' }).getByRole('article');
      assert.equal(await history.count(), 0);
      await composer.fill('');
      await typing.waitFor({ state: 'hidden', timeout: 2_000 });
      assert.equal(await history.count(), 0);
    } finally {
      try { await Promise.all([alice?.context.close(), bob?.context.close()]); }
      finally { await receiverBrowser.close(); }
    }
  }, { setupRuntime: (options) => startFullWidthGateway(options, 9_007_199_254_741_001n) });
});
