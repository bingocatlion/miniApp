import assert from 'node:assert/strict';
import { randomUUID } from 'node:crypto';
import path from 'node:path';
import { test } from 'node:test';
import { login, startFullWidthGateway } from './browser-dm-fixture.mjs';
import { withLocalBrowserRuntime } from './local-browser-fixture.mjs';
import { credentialProxy, enroll, runProbe } from './native-group-fixture.mjs';

test('should replay a private reaction through real Auth and WSS and preserve frozen browser history', { timeout: 120_000 }, async (t) => {
  const binary = process.env.IM_NATIVE_GROUP_PROBE_BIN;
  assert.ok(binary, 'explicit compiled native probe required');
  await withLocalBrowserRuntime(async ({ browser, webOrigin, runtime, additional }) => {
    const proxy = await credentialProxy(runtime);
    let observer;
    try {
      const identities = [];
      for (const user of runtime.receipt.users) identities.push(await enroll(runtime, user));
      const report = await runProbe(binary, {
        auth_proxy: proxy.origin,
        gateway: additional.origin.replace('https:', 'wss:') + '/ws/integrated',
        app_ref: runtime.receipt.host_ref,
        operation: randomUUID(),
        storage_root: path.join(runtime.directory, 'native-message-reaction'),
        identities,
        verify_reactions: true,
      }, path.join(runtime.directory, 'gateway-cert.pem'), 'native-message-reaction');
      assert(BigInt(report.original_sequence) > 2n ** 53n);
      for (const check of ['offline_queue_replayed', 'identical_intent_reused_receipt',
        'both_native_caches_converged', 'last_removal_preserved_position']) assert.equal(report[check], true);
      assert.equal(await additional.sql(`SELECT count(*), min(reaction_as_of_conv_seq - conv_seq)
        FROM ab_im.im_messages WHERE random_id=6951;`), '1|2');
      assert.equal(await additional.sql('SELECT count(*) FROM ab_im.im_message_reactions;'), '0');
      observer = await login(browser, webOrigin, runtime.receipt.users[0], (page) => page.setDefaultTimeout(15_000));
      await observer.page.getByRole('navigation', { name: '会话列表' }).getByRole('button', { name: /Bob/i }).click();
      const history = observer.page.getByRole('log', { name: '聊天记录' });
      await history.getByText('回应后的新消息', { exact: true }).waitFor();
      const original = history.getByRole('article').filter({ has: observer.page.getByText('回应验收原消息', { exact: true }) });
      assert.equal(await original.count(), 1);
      assert.equal(await original.getByRole('button', { name: '回应这条消息（当前版本暂不可用）' }).isDisabled(), true);
      t.diagnostic(JSON.stringify({ ...report, postgres_selection_removed: true, frozen_cold_history_compatible: true }));
    } finally {
      try { await observer?.context.close(); }
      finally { await proxy.stop(); }
    }
  }, { setupRuntime: async (options) => ({ ...await startFullWidthGateway(options, 9007199254740993n),sql: options.sql }) });
});
