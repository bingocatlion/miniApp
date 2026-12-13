import assert from 'node:assert/strict';
import { randomUUID } from 'node:crypto';
import path from 'node:path';
import { test } from 'node:test';
import { login, signIn, startFullWidthGateway } from './browser-dm-fixture.mjs';
import { withLocalBrowserRuntime } from './local-browser-fixture.mjs';
import { credentialProxy, enroll, runProbe } from './native-group-fixture.mjs';

test('should synchronize a manual unread mark between the owner devices and preserve the browser read count', { timeout: 120_000 }, async () => {
  const binary = process.env.IM_NATIVE_GROUP_PROBE_BIN;
  assert.ok(binary, 'explicit compiled native probe required');
  await withLocalBrowserRuntime(async ({ browser, webOrigin, runtime, additional }) => {
    const proxy = await credentialProxy(runtime);
    let alice;
    try {
      const [aliceUser] = runtime.receipt.users;
      const identities = [];
      for (const user of runtime.receipt.users) identities.push(await enroll(runtime, user));
      const certificate = path.join(runtime.directory, 'gateway-cert.pem');
      const runUnread = (kind, probe, options) => runProbe(binary, {
        auth_proxy: proxy.origin, gateway: additional.origin.replace('https:', 'wss:') + '/ws/integrated',
        app_ref: runtime.receipt.host_ref, operation: randomUUID(),
        storage_root: path.join(runtime.directory, kind), identities, verify_dialog_unread: true, ...options,
      }, certificate, probe);
      const direct = await runUnread('private-unread', 'native-dialog-unread', { cold_device: await enroll(runtime, aliceUser) });
      for (const key of ['live_second_device', 'offline_clear_recovered', 'duplicate_seq_unchanged',
        'count_and_read_positions_unchanged', 'outsider_denied', 'other_account_unchanged', 'foreign_app_denied']) assert.equal(direct[key], true);

      alice = await login(browser, webOrigin, aliceUser, (page) => page.setDefaultTimeout(12_000));
      const list = alice.page.getByRole('navigation', { name: '会话列表' });
      const row = list.getByRole('button', { name: /Bob/i });
      await list.getByRole('button', { name: /Carol/i }).getByRole('img', { name: '已标为未读' }).waitFor();
      await row.getByRole('img', { name: '已标为未读' }).waitFor();
      await row.getByLabel('1 条未读', { exact: true }).waitFor();
      await row.click();
      await row.getByLabel('1 条未读', { exact: true }).waitFor({ state: 'hidden' });
      await row.getByRole('img', { name: '已标为未读' }).waitFor();
      assert.equal(await alice.page.getByRole('button', { name: '标为未读（当前版本暂不可用）' }).isDisabled(), true);
      await alice.page.reload();
      await signIn(alice.page, aliceUser);
      await row.getByRole('img', { name: '已标为未读' }).waitFor();
      assert.equal(await row.getByLabel('1 条未读', { exact: true }).count(), 0);

      const group = await runUnread('group-unread', 'native-group-operations', { verify_history: true });
      assert.equal(group.history.manual_unread_membership_verified, true);
    } finally {
      try { await alice?.context.close(); }
      finally { await proxy.stop(); }
    }
  }, { setupRuntime: async (options) => {
    const app = String(options.runtime.receipt.app_id);
    assert.match(app, /^[1-9]\d*$/);
    await options.sql(`INSERT INTO ab_im.user_privacy_rules (tenant_id, app_id, owner_user_id, privacy_key, rule_order, rule_variant)
      SELECT tenant_id, app_id, 9007199254740993, '__dialog_unread_marks', 0, 'peer:user:9007199254740995'
      FROM ab_im.tenant_app_id_mappings WHERE app_id=${app};`);
    return startFullWidthGateway(options, 9007199254740993n);
  } });
});
