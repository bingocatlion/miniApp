import assert from 'node:assert/strict';
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { test } from 'node:test';
import { p2pCheck } from './migration-p2p-check.mjs';

test('P2P migration SQL is allowed only in the IM migration set', (t) => {
  const root = mkdtempSync(join(tmpdir(), 'miniapp-p2p-migration-'));
  t.after(() => rmSync(root, { recursive: true }));
  const migrationPaths = [
    'db/migrations/im/0100_ab_im_p2p/up.sql',
    'db/migrations/core/0001_peer_data/up.sql',
    'crates/mp-server/migrations-im/0002_mailbox/up.sql',
  ];
  for (const path of migrationPaths) {
    const file = join(root, path);
    mkdirSync(dirname(file), { recursive: true });
    writeFileSync(file, 'CREATE TABLE p2p_peers (app_id bigint);');
  }
  assert.deepEqual(p2pCheck(root).sort(), migrationPaths.slice(1).sort());
});
