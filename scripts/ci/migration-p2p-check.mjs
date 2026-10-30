#!/usr/bin/env node
// migration-p2p-check (f1 task 2.10, ADR-0001): upstream public-schema P2P migrations must not be carried over.
// The tenant-scoped replacements live in the ab_im_p2p migration group and are allowed.
import { readdirSync, existsSync } from 'node:fs';
import { join } from 'node:path';

export const FORBIDDEN = /(^|_)create_p2p_(mailbox_items|peers)$/;
export const MIGRATION_DIRS = ['db/migrations', 'db/migrations/core', 'db/migrations/im', 'crates/mp-server/migrations', 'crates/mp-server/migrations-im'];

export function p2pCheck(root) {
  const hits = [];
  for (const d of MIGRATION_DIRS) {
    const dir = join(root, d);
    if (!existsSync(dir)) continue;
    for (const name of readdirSync(dir)) if (FORBIDDEN.test(name)) hits.push(`${d}/${name}`);
  }
  return hits;
}

if (import.meta.url === `file://${process.argv[1]}`) {
  const hits = p2pCheck(process.argv[2] ?? process.cwd());
  for (const h of hits) console.error(`forbidden upstream P2P migration (ADR-0001): ${h}`);
  if (hits.length) process.exit(1);
  console.log('migration-p2p-check: clean');
}
