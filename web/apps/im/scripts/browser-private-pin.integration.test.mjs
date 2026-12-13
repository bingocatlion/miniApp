import assert from 'node:assert/strict';
import { randomUUID } from 'node:crypto';
import { readFile } from 'node:fs/promises';
import path from 'node:path';
import { test } from 'node:test';
import { login, signIn, startFullWidthGateway } from './browser-dm-fixture.mjs';
import { withLocalBrowserRuntime } from './local-browser-fixture.mjs';
import { credentialProxy, enroll, runProbe } from './native-group-fixture.mjs';

test('should persist a private dialog pin and project the confirmed order in a real browser', { timeout: 120_000 }, async () => {
  const binary = process.env.IM_NATIVE_GROUP_PROBE_BIN;
  assert.ok(binary, 'explicit compiled native probe required');
  await withLocalBrowserRuntime(async ({ browser, webOrigin, runtime, additional }) => {
    const proxy = await credentialProxy(runtime);
    let alice;
    try {
      const [aliceUser] = runtime.receipt.users;
      const identities = [];
      for (const user of runtime.receipt.users) identities.push(await enroll(runtime, user));
      const receipt = await runProbe(binary, {
        auth_proxy: proxy.origin, gateway: additional.origin.replace('https:', 'wss:') + '/ws/integrated',
        app_ref: runtime.receipt.host_ref, operation: randomUUID(),
        storage_root: path.join(runtime.directory, 'native-private-dialog-pin'),
        identities, cold_device: await enroll(runtime, aliceUser), verify_dialog_pin: true,
      }, path.join(runtime.directory, 'gateway-cert.pem'), 'native-private-dialog-pin');
      assert.equal(receipt.owner_id, '9007199254740993');
      assert.equal(receipt.peer_id, '9007199254740994');
      assert.equal(receipt.ordered_on_second_device, true);
      assert.equal(receipt.offline_removal_recovered, true);
      assert.equal(receipt.peer_positions_unchanged, true);
      assert.equal(receipt.nonexistent_dialog_denied, true);
      assert.equal(receipt.owner_seq_delta, 3);
      alice = await login(browser, webOrigin, aliceUser, (page) => page.setDefaultTimeout(12_000));
      const rows = alice.page.getByRole('navigation', { name: '会话列表' }).getByRole('button');
      await rows.first().getByRole('img', { name: '已置顶' }).waitFor();
      assert.match(await rows.first().textContent(), /bob/i);
      assert.match(await rows.nth(1).textContent(), /carol/i);
      await alice.page.reload();
      await signIn(alice.page, aliceUser);
      await rows.first().getByRole('img', { name: '已置顶' }).waitFor();
      assert.match(await rows.first().textContent(), /bob/i);
    } finally {
      try { await alice?.context.close(); }
      finally { await proxy.stop(); }
    }
  }, { setupRuntime: (options) => startFullWidthGateway(options) });
});

test('should keep the ordinary group pin within the current account membership', { timeout: 120_000 }, async (t) => {
  const binary = process.env.IM_NATIVE_GROUP_PROBE_BIN;
  assert.ok(binary, 'explicit compiled native probe required');
  await withLocalBrowserRuntime(async ({ runtime, additional }) => {
    const proxy = await credentialProxy(runtime);
    try {
      const identities = [];
      for (const user of runtime.receipt.users) identities.push(await enroll(runtime, user));
      const receipt = await runProbe(binary, {
        auth_proxy: proxy.origin, gateway: additional.origin.replace('https:', 'wss:') + '/ws/integrated',
        app_ref: runtime.receipt.host_ref, operation: randomUUID(),
        storage_root: path.join(runtime.directory, 'native-group-dialog-pin'), identities,
        cold_device: await enroll(runtime, runtime.receipt.users[1]),
        group_pin_cold_device: await enroll(runtime, runtime.receipt.users[1]), verify_group_dialog_pin: true,
      }, path.join(runtime.directory, 'gateway-cert.pem'), 'native-group-dialog-pin');
      assert.ok(BigInt(receipt.group_id) > BigInt(Number.MAX_SAFE_INTEGER));
      for (const check of ['mixed_order_on_second_device', 'cold_snapshot', 'owner_only', 'idempotent', 'outsider_denied',
        'cross_app_denied', 'removed_member_denied', 'offline_remove_and_rejoin_unpinned']) {
        assert.equal(receipt[check], true, check);
      }
      const migration = new URL('../../../../db/migrations/im/2026-12-04-000159_0159_im_basic_group_pins/', import.meta.url);
      const [up, down] = await Promise.all(['up.sql', 'down.sql'].map((file) => readFile(new URL(file, migration), 'utf8')));
      const fixedRank = 'UPDATE ab_im.chat_participants SET pinned_order = 2 WHERE chat_id = '
        + BigInt(receipt.group_id) + ' AND user_id = 9007199254740994;';
      await assert.rejects(additional.sql(`BEGIN; ${fixedRank}\n${down}\nROLLBACK;`),
        /cannot roll back basic group pins while a membership is pinned/);
      const retained = await additional.sql(`BEGIN; ${down}\n${up}\nSELECT count(*) FROM ab_im.im_dialogs WHERE pinned_order = 1;\nROLLBACK;`);
      assert.match(retained, /(?:^|\n)1(?:\n|$)/);
      t.diagnostic(JSON.stringify({ ...receipt, migration_rollback_guard: true, private_rank_preserved_on_reapply: true }));
    } finally {
      await proxy.stop();
    }
  }, { setupRuntime: async (options) => {
    await options.sql("SELECT setval('ab_im.chats_id_seq',9007199254740993,false);");
    return { ...await startFullWidthGateway(options), sql: options.sql };
  } });
});
