import assert from 'node:assert/strict';
import { randomUUID } from 'node:crypto';
import { mkdir, writeFile } from 'node:fs/promises';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { test } from 'node:test';
import { withLocalBrowserRuntime } from './local-browser-fixture.mjs';
import { startLocalGatewayRuntime } from './local-gateway-runtime.mjs';
import { credentialProxy, enroll, runProbe } from './native-group-fixture.mjs';

test('should recover real group messages after reconnect and enforce history intervals across removal and rejoin', { timeout: 180_000 }, async () => {
  const binary = process.env.IM_NATIVE_GROUP_PROBE_BIN;
  assert.ok(binary, 'explicit compiled native probe required');
  await withLocalBrowserRuntime(async ({ runtime, additional }) => {
    const proxy = await credentialProxy(runtime);
    try {
      const identities = [];
      for (const user of runtime.receipt.users) identities.push(await enroll(runtime, user));
      const coldDevice = await enroll(runtime, runtime.receipt.users[1]);
      const legacyDevice = await enroll(runtime, runtime.receipt.users[1]);
      const receipt = await runProbe(binary, {
        auth_proxy: proxy.origin,
        gateway: additional.origin.replace('https:', 'wss:') + '/ws/integrated',
        app_ref: runtime.receipt.host_ref,
        operation: randomUUID(),
        storage_root: path.join(runtime.directory, 'native-group-history'),
        identities,
        cold_device: coldDevice,
        legacy_device: legacyDevice,
        verify_history: true,
      }, path.join(runtime.directory, 'gateway-cert.pem'));
      assert.equal(receipt.views.length, 3);
      assert.equal(receipt.history.empty_group_visible, true);
      assert.equal(receipt.history.fresh_device_discovered_group, true);
      assert.equal(receipt.history.legacy_device_discovered_group, true);
      const { online_push: first, hidden, rejoined, initial, around, disconnected_replay } = receipt.history;
      assert.equal(receipt.history.removed_status, 404);
      assert.deepEqual(initial, [first]);
      const [latest] = rejoined;
      assert.ok(BigInt(first) < BigInt(hidden) && BigInt(hidden) < BigInt(latest));
      assert.deepEqual(rejoined, [latest, first]);
      assert.deepEqual(around, rejoined);
      assert.deepEqual(disconnected_replay, [latest, hidden, first]);

      const root = fileURLToPath(new URL('../../../..', import.meta.url));
      const report = path.join(root, 'output/standalone-web-im/native-upgraded-group-discovery-receipt.json');
      await mkdir(path.dirname(report), { recursive: true });
      await writeFile(report, JSON.stringify({
        group_id: receipt.group_id,
        history: receipt.history,
        transport: 'Actual Auth, Noise, WSS and PostgreSQL with three fixture accounts',
        checked_at: new Date().toISOString(),
      }, null, 2));
    } finally {
      await proxy.stop();
    }
  }, { setupRuntime: startLocalGatewayRuntime });
});
