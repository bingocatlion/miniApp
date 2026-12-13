import assert from 'node:assert/strict';
import { randomUUID } from 'node:crypto';
import path from 'node:path';
import { mkdir, writeFile } from 'node:fs/promises';
import { fileURLToPath } from 'node:url';
import { test } from 'node:test';
import { withLocalBrowserRuntime } from './local-browser-fixture.mjs';
import { startLocalGatewayRuntime } from './local-gateway-runtime.mjs';
import { credentialProxy, enroll, runProbe } from './native-group-fixture.mjs';

test('should_read_current_group_roles_and_exact_versions_and_deny_a_removed_member_over_real_wire2', { timeout: 180_000 }, async () => {
  assert.ok(process.env.IM_NATIVE_GROUP_PROBE_BIN, 'explicit compiled native probe required');
  await withLocalBrowserRuntime(async ({ runtime, additional }) => {
    const proxy = await credentialProxy(runtime);
    try {
      const identities = [];
      for (const user of runtime.receipt.users) identities.push(await enroll(runtime, user));
      const input = {
        auth_proxy: proxy.origin, gateway: additional.origin.replace('https:', 'wss:') + '/ws/integrated',
        app_ref: runtime.receipt.host_ref, operation: randomUUID(),
        storage_root: path.join(runtime.directory, 'native-current-group-store'), identities,
      };
      const probe = (extra = {}) => runProbe(process.env.IM_NATIVE_GROUP_PROBE_BIN,
        { ...input, ...extra }, path.join(runtime.directory, 'gateway-cert.pem'));
      const original = await probe();
      const group = original.group_id;
      const app = original.app_id;
      const [creator, admin, removed] = original.views.map((view) => view.user_id);
      for (const id of [group, app, creator, admin, removed]) assert.match(id, /^[1-9][0-9]*$/);
      const revision = '9007199254740993';
      const memberRevision = '9007199254740995';
      // Test-only state setup; this does not exercise a member-management write RPC.
      await additional.sql(`BEGIN;
        UPDATE ab_im.chats SET title='当前群资料',about='独立版本读取',revision=${revision},member_revision=${memberRevision}
          WHERE app_id=${app} AND id=${group};
        UPDATE ab_im.chat_participants SET role='admin',admin_rights=33,inviter_id=${creator},joined_at=to_timestamp(1710000010)
          WHERE app_id=${app} AND chat_id=${group} AND user_id=${admin};
        COMMIT;`);
      const current = await probe({ read_group: group });
      assert.equal(current.views.length, 3);
      for (const view of current.views) {
        assert.equal(view.app_id, app);
        assert.equal(view.group_id, group);
        assert.equal(view.title, '当前群资料');
        assert.equal(view.about, '独立版本读取');
        assert.equal(view.revision, revision);
        assert.equal(view.member_revision, memberRevision);
        assert.equal(view.members, 3);
        assert.deepEqual(view.roster.map((member) => [member.user_id, member.role]),
          [[creator, 'creator'], [admin, 'admin'], [removed, 'member']]);
        const promoted = view.roster.find((member) => member.user_id === admin);
        assert.equal(promoted.inviter_id, creator);
        assert.equal(promoted.joined_at_seconds, '1710000010');
      }
      assert.deepEqual(current.views.map((view) => view.self_role), ['creator', 'admin', 'member']);
      assert.deepEqual(current.views[1].admin_rights, { change_info: true, invite_users: true });
      assert.equal(current.views[2].admin_rights, null);
      const nextMemberRevision = (BigInt(memberRevision) + 1n).toString();
      await additional.sql(`BEGIN;
        DELETE FROM ab_im.chat_participants WHERE app_id=${app} AND chat_id=${group} AND user_id=${removed};
        UPDATE ab_im.group_member_period SET state='left',left_pts=0
          WHERE app_id=${app} AND peer_type='chat' AND peer_id=${group} AND user_id=${removed} AND state='joined';
        UPDATE ab_im.chats SET participant_count=2,member_revision=${nextMemberRevision} WHERE app_id=${app} AND id=${group};
        COMMIT;`);
      const afterRemoval = await probe({ read_group: group });
      assert.equal(afterRemoval.views.length, 3);
      assert.deepEqual(afterRemoval.views[2], { user_id: removed, error: 404 });
      for (const view of afterRemoval.views.slice(0, 2)) {
        assert.equal(view.members, 2);
        assert.equal(view.revision, revision);
        assert.equal(view.member_revision, nextMemberRevision);
        assert.deepEqual(view.roster.map((member) => member.user_id), [creator, admin]);
      }
      const database = JSON.parse(await additional.sql(`SELECT json_build_object(
        'requests',(SELECT count(*) FROM ab_im.group_create_requests WHERE app_id=${app} AND operation_id='${input.operation}'::uuid),
        'members',(SELECT count(*) FROM ab_im.chat_participants WHERE app_id=${app} AND chat_id=${group}),
        'revision',(SELECT revision::text FROM ab_im.chats WHERE app_id=${app} AND id=${group}),
        'member_revision',(SELECT member_revision::text FROM ab_im.chats WHERE app_id=${app} AND id=${group})
      )::text;`));
      assert.deepEqual(database, { requests: 1, members: 2, revision, member_revision: nextMemberRevision });
      const directory = fileURLToPath(new URL('../../../..', import.meta.url));
      const artifact = path.join(directory, 'output/standalone-web-im/native-current-group-receipt.json');
      await mkdir(path.dirname(artifact), { recursive: true });
      await writeFile(artifact, JSON.stringify({ original, current, afterRemoval, database,
        state_setup: 'test SQL; no member-management RPC or notification propagation claim',
        transport: 'actual Auth, Ed25519, Noise and pinned WSS; public typed SDK fetch_current_group',
        checked_at: new Date().toISOString() }, null, 2));
    } finally { await proxy.stop(); }
  }, { setupRuntime: async (options) => ({ ...await startLocalGatewayRuntime(options), sql: options.sql }) });
});
