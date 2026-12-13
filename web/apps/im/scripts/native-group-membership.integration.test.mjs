import assert from 'node:assert/strict';
import { randomUUID } from 'node:crypto';
import path from 'node:path';
import { test } from 'node:test';
import { startFullWidthGateway } from './browser-dm-fixture.mjs';
import { withLocalBrowserRuntime } from './local-browser-fixture.mjs';
import { credentialProxy, enroll, runProbe } from './native-group-fixture.mjs';

test('should preserve real roster permissions and membership history for shared browser SDK operations', { timeout: 120_000 }, async (t) => {
  const binary = process.env.IM_NATIVE_GROUP_PROBE_BIN;
  assert.ok(binary, 'explicit compiled native probe required');
  await withLocalBrowserRuntime(async ({ runtime, additional }) => {
    const proxy = await credentialProxy(runtime);
    try {
      const identities = [];
      for (const user of runtime.receipt.users) identities.push(await enroll(runtime, user));
      const report = await runProbe(binary, {
        auth_proxy: proxy.origin, gateway: additional.origin.replace('https:', 'wss:') + '/ws/integrated',
        app_ref: runtime.receipt.host_ref, operation: randomUUID(),
        storage_root: path.join(runtime.directory, 'native-group-membership'), identities, verify_membership_actions: true,
      }, path.join(runtime.directory, 'gateway-cert.pem'), 'native-group-membership-actions');
      assert(BigInt(report.group_id) > 2n ** 53n);
      for (const check of ['member_forbidden', 'role_and_removal_replay_stable', 'changed_intent_denied', 'removed_access_denied', 'membership_gap_hidden', 'account_state_propagated']) {
        assert.equal(report[check], true);
      }
      assert.equal(report.current_views.length, 3);
      assert.deepEqual(report.current_views.map(({ self_role }) => self_role), ['creator', 'member', 'member']);
      const database = await additional.sql(`SELECT
        (SELECT count(*) FROM ab_im.group_member_requests WHERE group_id=${BigInt(report.group_id)}),
        (SELECT count(*) FROM ab_im.chat_participants WHERE chat_id=${BigInt(report.group_id)});`);
      assert.equal(database, '4|3');
      t.diagnostic(JSON.stringify({ ...report, unique_membership_operations: 4, final_members: 3 }));
    } finally { await proxy.stop(); }
  }, { setupRuntime: async (options) => {
    await options.sql("SELECT setval('ab_im.chats_id_seq',9007199254740993,false);");
    return { ...await startFullWidthGateway(options), sql: options.sql };
  } });
});

test('should commit group metadata and recover it on a member device after reconnecting', { timeout: 120_000 }, async (t) => {
  const binary = process.env.IM_NATIVE_GROUP_PROBE_BIN;
  assert.ok(binary, 'explicit compiled native probe required');
  await withLocalBrowserRuntime(async ({ runtime, additional }) => {
    const proxy = await credentialProxy(runtime);
    try {
      const identities = [];
      for (const user of runtime.receipt.users) identities.push(await enroll(runtime, user));
      const report = await runProbe(binary, {
        auth_proxy: proxy.origin, gateway: additional.origin.replace('https:', 'wss:') + '/ws/integrated',
        app_ref: runtime.receipt.host_ref, operation: randomUUID(),
        storage_root: path.join(runtime.directory, 'native-group-info'), identities, verify_group_info: true,
      }, path.join(runtime.directory, 'gateway-cert.pem'), 'native-group-info');
      assert(BigInt(report.group_id) > 2n ** 53n);
      for (const check of ['online_confirmed', 'offline_recovered', 'unchanged_member_revision',
        'idempotent_no_extra_position', 'member_denied', 'admin_without_permission_denied',
        'about_cleared', 'about_length_validated', 'removed_denied', 'cross_app_denied']) assert.equal(report[check], true, check);
      t.diagnostic(JSON.stringify(report));
    } finally { await proxy.stop(); }
  }, { setupRuntime: async (options) => {
    await options.sql("SELECT setval('ab_im.chats_id_seq',9007199254740993,false);");
    return startFullWidthGateway(options);
  } });
});
