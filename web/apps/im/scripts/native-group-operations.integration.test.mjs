import assert from 'node:assert/strict';
import { randomUUID } from 'node:crypto';
import path from 'node:path';
import { mkdir, writeFile } from 'node:fs/promises';
import { fileURLToPath } from 'node:url';
import { test } from 'node:test';
import { withLocalBrowserRuntime } from './local-browser-fixture.mjs';
import { startFullWidthGateway } from './browser-dm-fixture.mjs';
import { credentialProxy, enroll, runProbe } from './native-group-fixture.mjs';

test('should_recover_a_native_group_after_a_committed_ack_is_lost_and_the_real_wire2_bearer_is_replaced', { timeout: 180_000 }, async () => {
  assert.ok(process.env.IM_NATIVE_GROUP_PROBE_BIN, 'explicit compiled native probe required');
  await withLocalBrowserRuntime(async ({ runtime, additional }) => {
    const proxy = await credentialProxy(runtime);
    try {
      const before = Number(await additional.sql('SELECT count(*) FROM ab_im.chats;'));
      const identities = [];
      for (const user of runtime.receipt.users) identities.push(await enroll(runtime, user));
      const operation = randomUUID();
      const receipt = await runProbe(process.env.IM_NATIVE_GROUP_PROBE_BIN, {
        auth_proxy: proxy.origin, gateway: additional.origin.replace('https:', 'wss:') + '/ws/integrated',
        app_ref: runtime.receipt.host_ref, operation, storage_root: path.join(runtime.directory, 'native-group-store'), identities,
      }, path.join(runtime.directory, 'gateway-cert.pem'));
      assert.equal(receipt.operation, operation);
      assert.match(receipt.group_id, /^[1-9][0-9]*$/);
      assert.match(receipt.creator_id, /^[1-9][0-9]*$/);
      assert.ok(BigInt(receipt.group_id) > 2n ** 53n);
      assert.ok(BigInt(receipt.creator_id) > 2n ** 53n);
      assert.deepEqual(receipt.replay_markers, [false, true]);
      assert.equal(receipt.browser_sdk_shared_rpc_replayed, true);
      assert.equal(receipt.changed_intent_rejected, true);
      assert.equal(receipt.views.length, 3);
      assert.equal(new Set(receipt.views.map((view) => view.user_id)).size, 3);
      const database = JSON.parse(await additional.sql(`SELECT json_build_object(
        'groups',(SELECT count(*) FROM ab_im.chats),
        'requests',(SELECT count(*) FROM ab_im.group_create_requests WHERE operation_id='${operation}'::uuid AND group_id=${receipt.group_id}),
        'members',(SELECT count(*) FROM ab_im.chat_participants WHERE chat_id=${receipt.group_id}),
        'creator',(SELECT creator_id::text FROM ab_im.chats WHERE id=${receipt.group_id}),
        'revision',(SELECT revision::text FROM ab_im.chats WHERE id=${receipt.group_id}),
        'member_revision',(SELECT member_revision::text FROM ab_im.chats WHERE id=${receipt.group_id})
      )::text;`));
      assert.equal(database.groups, before + 1);
      assert.equal(database.requests, 1);
      assert.equal(database.members, 3);
      assert.equal(database.creator, receipt.creator_id);
      for (const view of receipt.views) {
        assert.equal(view.members, 3);
        assert.equal(view.revision, database.revision);
        assert.equal(view.member_revision, database.member_revision);
      }
      const directory = fileURLToPath(new URL('../../../..', import.meta.url));
      const artifact = path.join(directory, 'output/standalone-web-im/native-group-gateway-receipt.json');
      await mkdir(path.dirname(artifact), { recursive: true });
      await writeFile(artifact, JSON.stringify({ ...receipt, database, transport: 'actual Auth, Ed25519, Noise and pinned WSS; one injected post-RPC/pre-store ACK loss', checked_at: new Date().toISOString() }, null, 2));
    } finally { await proxy.stop(); }
  }, { setupRuntime: async (options) => {
    await options.sql("SELECT setval('ab_im.chats_id_seq',9007199254740993,false);");
    return { ...await startFullWidthGateway(options), sql: options.sql };
  } });
});
