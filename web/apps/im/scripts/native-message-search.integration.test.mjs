import assert from 'node:assert/strict';
import { randomUUID } from 'node:crypto';
import path from 'node:path';
import { test } from 'node:test';
import { startFullWidthGateway } from './browser-dm-fixture.mjs';
import { withLocalBrowserRuntime } from './local-browser-fixture.mjs';
import { credentialProxy, enroll, runProbe } from './native-group-fixture.mjs';

test('should search only visible private and basic-group history through real Auth and Wire2', { timeout: 120_000 }, async () => {
  const binary = process.env.IM_NATIVE_GROUP_PROBE_BIN;
  assert.ok(binary, 'explicit compiled native probe required');
  await withLocalBrowserRuntime(async ({ runtime, additional }) => {
    const proxy = await credentialProxy(runtime);
    try {
      const identities = [];
      for (const user of runtime.receipt.users) identities.push(await enroll(runtime, user));
      const certificate = path.join(runtime.directory, 'gateway-cert.pem');
      const runSearch = (kind, probe, options) => runProbe(binary, {
        auth_proxy: proxy.origin, gateway: additional.origin.replace('https:', 'wss:') + '/ws/integrated',
        app_ref: runtime.receipt.host_ref, operation: randomUUID(),
        storage_root: path.join(runtime.directory, kind), identities, verify_message_search: true, ...options,
      }, certificate, probe);
      const direct = await runSearch('private-search', 'native-private-message-search');
      assert(BigInt(direct.earlier) > 2n ** 53n);
      assert(BigInt(direct.later) > BigInt(direct.earlier));
      assert.equal(direct.outsider_denied, true);
      assert.equal(direct.positions_unchanged, true);
      const group = await runSearch('group-search', 'native-group-operations', { verify_history: true });
      assert.equal(group.history.search_membership_verified, true);
      assert(!group.history.rejoined.includes(group.history.hidden));
    } finally { await proxy.stop(); }
  }, { setupRuntime: (options) => startFullWidthGateway(options, 9007199254740993n) });
});
