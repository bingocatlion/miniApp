import assert from 'node:assert/strict';
import { createHash, randomUUID } from 'node:crypto';
import path from 'node:path';
import { test } from 'node:test';
import { login, signIn, startFullWidthGateway } from './browser-dm-fixture.mjs';
import { withLocalBrowserRuntime } from './local-browser-fixture.mjs';
import { withLocalMinioBucket } from './local-minio-fixture.mjs';
import { credentialProxy, enroll, runProbe } from './native-group-fixture.mjs';

test('should forward authorized messages once and deliver the body and attachment to the destination account', { timeout: 120_000 }, async (t) => {
  const binary = process.env.IM_NATIVE_GROUP_PROBE_BIN;
  assert.ok(binary, 'explicit compiled native probe required');
  await withLocalMinioBucket(async (attachmentStorage, { listKeys }) => {
    await withLocalBrowserRuntime(async ({ browser, webOrigin, runtime, additional }) => {
      const proxy = await credentialProxy(runtime);
      let carol;
      try {
        const identities = [];
        for (const user of runtime.receipt.users) identities.push(await enroll(runtime, user));
        carol = await login(browser, webOrigin, runtime.receipt.users[2], (page) => page.setDefaultTimeout(15_000));
        const probe = (kind, name, options) => runProbe(binary, {
          auth_proxy: proxy.origin, gateway: additional.origin.replace('https:', 'wss:') + '/ws/integrated',
          app_ref: runtime.receipt.host_ref, operation: randomUUID(),
          storage_root: path.join(runtime.directory, kind), identities, verify_forward: true, ...options,
        }, path.join(runtime.directory, 'gateway-cert.pem'), name);
        const direct = await probe('private-forward', 'native-forward');
        for (const key of ['text_replay_idempotent', 'protected_denied', 'unrelated_source_denied', 'changed_retry_rejected',
          'attachment_acl_follows_destination', 'anonymous_and_caption_removed', 'online_sdk_attachment_sync']) assert.equal(direct[key], true);
        assert.equal(direct.attachment_sha256, createHash('sha256').update(Buffer.from([0, 159, 7, 174, 240, 5, 88])).digest('hex'));
        const evidence = await additional.sql(`SELECT count(*) FROM ab_im.im_messages m
            JOIN ab_im.im_attachment_objects f ON (f.tenant_id,f.app_id,f.id)=(m.tenant_id,m.app_id,m.forwarded_attachment_id)
            WHERE m.random_id=834 AND m.sender_user_id<>f.uploader_user_id AND m.conversation_id<>f.conversation_id;`);
        assert.equal(evidence, '1', 'destination references the original verified attachment once');
        assert.equal(await additional.sql('SELECT count(*) FROM ab_im.im_envelope_dedup WHERE random_id=831;'), '1');
        assert.equal((await listKeys()).length, 1, 'forwarding reused the committed storage object');
        t.diagnostic(JSON.stringify({ ...direct, stored_objects: 1, destination_references: Number(evidence) }));

        const bob = carol.page.getByRole('navigation', { name: '会话列表' }).getByRole('button', { name: /Bob/i });
        await bob.click();
        const history = carol.page.getByRole('log', { name: '聊天记录' });
        await history.getByText('中文转发原文', { exact: true }).waitFor();
        // The frozen SDK's known live attachment gap is covered by the online native assertion above.
        // Its fresh authenticated history still must decode the same persisted forwarded object.
        await carol.page.reload();
        await signIn(carol.page, runtime.receipt.users[2]);
        await bob.click();
        try { await history.getByText('forward-fixture.bin', { exact: true }).waitFor(); }
        catch (cause) { throw new Error(`Forwarded attachment unavailable in browser history: ${await history.textContent()}; ${carol.page.imDiagnostics.slice(-14).join(', ')}`, { cause }); }
        assert.equal(await history.getByText('中文转发原文', { exact: true }).count(), 1);
        assert.equal(await history.getByText('受保护原文', { exact: true }).count(), 0);

        const group = await probe('group-forward', 'native-group-operations', { verify_history: true });
        assert.equal(group.history.forward_membership_verified, true);
        t.diagnostic(JSON.stringify({ group_membership_verified: true, frozen_live_text: true, frozen_relogin_attachment: true }));
      } finally {
        try { await carol?.context.close(); }
        finally { await proxy.stop(); }
      }
    }, { setupRuntime: async (options) => ({
      ...await startFullWidthGateway({ ...options, attachmentStorage }, 9007199254740993n), sql: options.sql,
    }) });
  });
});
