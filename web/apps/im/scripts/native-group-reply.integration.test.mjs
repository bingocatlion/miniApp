import assert from 'node:assert/strict';
import { randomUUID } from 'node:crypto';
import path from 'node:path';
import { test } from 'node:test';
import { startFullWidthGateway } from './browser-dm-fixture.mjs';
import { withLocalBrowserRuntime } from './local-browser-fixture.mjs';
import { credentialProxy, enroll, runProbe } from './native-group-fixture.mjs';

test('should store a real group reply once and reject replies to hidden membership intervals', { timeout: 120_000 }, async (t) => {
  const binary = process.env.IM_NATIVE_GROUP_PROBE_BIN;
  assert.ok(binary, 'explicit compiled native group probe required');
  await withLocalBrowserRuntime(async ({ runtime, additional }) => {
    const proxy = await credentialProxy(runtime);
    try {
      const identities = [];
      for (const user of runtime.receipt.users) identities.push(await enroll(runtime, user));
      const result = await runProbe(binary, {
        auth_proxy: proxy.origin,
        gateway: additional.origin.replace('https:', 'wss:') + '/ws/integrated',
        app_ref: runtime.receipt.host_ref,
        operation: randomUUID(),
        storage_root: path.join(runtime.directory, 'native-group-replies'),
        identities,
        verify_history: true,
        verify_group_replies: true,
      }, path.join(runtime.directory, 'gateway-cert.pem'));
      assert.equal(result.group_id, '9007199254740993');
      assert.deepEqual(result.history.group_replies, {
        reply_position: '4', source_position: '1', removed_rejected: true, gap_rejected: true,
        idempotent: true, changed_target_rejected: true, live_projection_seen: true, canonical_history_key_verified: true,
      });
      const count = await additional.sql(`SELECT count(*), sum(reply_count)
        FROM ab_im.im_messages WHERE conversation_id='chat:${BigInt(result.group_id)}';`);
      assert.equal(count, '4|1');
      t.diagnostic(JSON.stringify({ group_id: result.group_id, ...result.history.group_replies, stored_rows: 4, reply_count: 1 }));
    } finally { await proxy.stop(); }
  }, { setupRuntime: async (options) => {
    await options.sql("SELECT setval('ab_im.chats_id_seq',9007199254740993,false);");
    return { ...await startFullWidthGateway(options), sql: options.sql };
  } });
});
