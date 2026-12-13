import assert from 'node:assert/strict';
import { randomUUID } from 'node:crypto';
import path from 'node:path';
import { test } from 'node:test';
import { login, startFullWidthGateway } from './browser-dm-fixture.mjs';
import { withLocalBrowserRuntime } from './local-browser-fixture.mjs';
import { withLocalMinioBucket } from './local-minio-fixture.mjs';
import { credentialProxy, enroll, runProbe } from './native-group-fixture.mjs';

test('withdraws exact messages without disclosing their retained content or granting stale file access', { timeout: 120_000 }, async (t) => {
  const binary = process.env.IM_NATIVE_GROUP_PROBE_BIN;
  assert.ok(binary, 'explicit compiled native probe required');
  await withLocalMinioBucket(async (attachmentStorage) => {
    await withLocalBrowserRuntime(async ({ browser, webOrigin, runtime, additional }) => {
      const proxy = await credentialProxy(runtime);
      let bob;
      try {
        const identities = [];
        for (const user of runtime.receipt.users) identities.push(await enroll(runtime, user));
        const probe = (name, expected, options = {}) => runProbe(binary, {
          auth_proxy: proxy.origin,
          gateway: additional.origin.replace('https:', 'wss:') + '/ws/integrated',
          app_ref: runtime.receipt.host_ref,
          operation: randomUUID(),
          storage_root: path.join(runtime.directory, name),
          identities,
          verify_retraction: true,
          ...options,
        }, path.join(runtime.directory, 'gateway-cert.pem'), expected);
        const report = await probe('private-retraction', 'native-retraction');
        for (const key of ['non_author_denied', 'incorrect_key_denied', 'retry_idempotent', 'duplicate_operation_denied',
          'native_online_retraction', 'history_identity_preserved', 'retained_pts_scrubbed',
          'search_forward_and_edit_denied', 'attachment_access_follows_visible_references',
          'durable_retraction_replayed']) assert.equal(report[key], true);
        const counts = await additional.sql(`SELECT
          (SELECT count(*) FROM ab_im.im_messages WHERE random_id IN (881,884,885)
             AND retracted_at_conv_seq>conv_seq AND edited_content IS NULL
             AND attachment_id IS NULL AND forwarded_attachment_id IS NULL),
          (SELECT count(*) FROM ab_im.im_messages WHERE random_id=882),
          (SELECT count(*) FROM ab_im.im_envelope_dedup WHERE random_id=882),
          (SELECT count(*) FROM ab_im.im_messages WHERE random_id=889 AND retracted_at_conv_seq>conv_seq);`);
        assert.equal(counts, '3|0|1|1', 'withdrawal scrubs stored rows and produces exactly one receipt');
        bob = await login(browser, webOrigin, runtime.receipt.users[1], (page) => page.setDefaultTimeout(15_000));
        await bob.page.getByRole('navigation', { name: '会话列表' }).getByRole('button', { name: /Alice/i }).click();
        const history = bob.page.getByRole('log', { name: '聊天记录' });
        await history.getByText('撤回之后的新消息', { exact: true }).waitFor();
        assert.equal(await history.getByText('仅用于验收的待撤回正文', { exact: true }).count(), 0);
        assert.equal(await history.getByText('撤回的附件说明', { exact: true }).count(), 0);
        assert.equal(await history.getByText('消息已撤回', { exact: true }).count(), 2);
        const group = await probe('group-retraction', 'native-group-operations', { verify_history: true });
        assert.equal(group.history.retraction_membership_verified, true);
        t.diagnostic(JSON.stringify({ ...report, group_membership_verified: true, frozen_cold_history_redacted: true }));
      } finally {
        try { await bob?.context.close(); }
        finally { await proxy.stop(); }
      }
    }, { setupRuntime: async (options) => ({
      ...await startFullWidthGateway({ ...options, attachmentStorage }, 9007199254740993n), sql: options.sql,
    }) });
  });
});
