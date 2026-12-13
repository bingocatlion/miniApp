import assert from 'node:assert/strict';
import { randomUUID } from 'node:crypto';
import path from 'node:path';
import { test } from 'node:test';
import { login, signIn, startFullWidthGateway } from './browser-dm-fixture.mjs';
import { withLocalBrowserRuntime } from './local-browser-fixture.mjs';
import { credentialProxy, enroll, runProbe } from './native-group-fixture.mjs';

test('commits an author-owned text revision while the frozen browser keeps receiving later messages', { timeout: 120_000 }, async (t) => {
  const binary = process.env.IM_NATIVE_GROUP_PROBE_BIN;
  assert.ok(binary, 'explicit compiled native probe required');
  await withLocalBrowserRuntime(async ({ browser, webOrigin, runtime, additional }) => {
    const proxy = await credentialProxy(runtime);
    let bob;
    let aliceBrowser;
    try {
      const identities = [];
      for (const user of runtime.receipt.users) identities.push(await enroll(runtime, user));
      bob = await login(browser, webOrigin, runtime.receipt.users[1], (page) => page.setDefaultTimeout(15_000));
      const probe = (name, expected, options = {}) => runProbe(binary, {
        auth_proxy: proxy.origin,
        gateway: additional.origin.replace('https:', 'wss:') + '/ws/integrated',
        app_ref: runtime.receipt.host_ref,
        operation: randomUUID(),
        storage_root: path.join(runtime.directory, name),
        identities,
        verify_text_edit: true,
        ...options,
      }, path.join(runtime.directory, 'gateway-cert.pem'), expected);
      const report = await probe('private-text-edit', 'native-text-edit');
      for (const key of ['non_author_denied', 'incorrect_key_denied', 'retry_idempotent',
        'changed_retry_rejected', 'history_retains_the_original_key', 'live_reader_converged', 'durable_edit_replayed']) {
        assert.equal(report[key], true);
      }
      const counts = await additional.sql(`SELECT
        (SELECT count(*) FROM ab_im.im_messages WHERE random_id=991 AND edit_revision=1),
        (SELECT count(*) FROM ab_im.im_messages WHERE random_id=992),
        (SELECT count(*) FROM ab_im.im_envelope_dedup WHERE random_id=992);`);
      assert.equal(counts, '1|0|1', 'edit changes one original row and stores one operation receipt');
      const alice = bob.page.getByRole('navigation', { name: '会话列表' }).getByRole('button', { name: /Alice/i });
      const history = bob.page.getByRole('log', { name: '聊天记录' });
      await alice.click();
      await history.getByText('编辑后新消息', { exact: true }).waitFor();
      aliceBrowser = await login(browser, webOrigin, runtime.receipt.users[0], (page) => page.setDefaultTimeout(15_000));
      await aliceBrowser.page.getByRole('navigation', { name: '会话列表' }).getByRole('button', { name: /Bob/i }).click();
      const ownerMessage = aliceBrowser.page.getByRole('log', { name: '聊天记录' })
        .getByRole('article', { name: '我发送的消息' }).filter({ hasText: '编辑验收新版' });
      assert.equal(await ownerMessage.getByRole('button', { name: '编辑这条消息（当前版本暂不可用）', exact: true }).isDisabled(), true);
      await aliceBrowser.page.getByLabel('消息', { exact: true }).fill('编辑后在线到达');
      await aliceBrowser.page.getByRole('button', { name: '发送', exact: true }).click();
      await history.getByText('编辑后在线到达', { exact: true }).waitFor();
      await bob.page.reload();
      await signIn(bob.page, runtime.receipt.users[1]);
      await alice.click();
      const edited = history.getByRole('article', { name: '收到的消息' })
        .filter({ has: bob.page.getByText('编辑验收新版', { exact: true }) });
      try { await edited.getByText('已编辑', { exact: true }).waitFor(); }
      catch (cause) {
        throw new Error(`Edited message unavailable in browser history: ${await history.textContent()}`, { cause });
      }
      assert.equal(await history.getByText('编辑验收原文', { exact: true }).count(), 0);
      const group = await probe('group-text-edit', 'native-group-operations', { verify_history: true });
      assert.equal(group.history.text_edit_membership_verified, true);
      t.diagnostic(JSON.stringify({ ...report, group_membership_verified: true,
        frozen_received_following_message: true, frozen_relogin_edit: true, frozen_edit_disabled: true }));
    } finally {
      try { await Promise.all([bob?.context.close(), aliceBrowser?.context.close()]); }
      finally { await proxy.stop(); }
    }
  }, { setupRuntime: async (options) => ({
    ...await startFullWidthGateway(options, 9007199254740993n), sql: options.sql,
  }) });
});
