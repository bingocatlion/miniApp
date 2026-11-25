#!/usr/bin/env node
// migration-p2p-check (f1 task 2.10, ADR-0001): upstream public-schema P2P migrations must not be carried over.
// The tenant-scoped replacements live in the ab_im_p2p migration group and are allowed.
import { readdirSync, existsSync, readFileSync } from 'node:fs';
import { join, posix } from 'node:path';

export const FORBIDDEN = /(^|_)create_p2p_(mailbox_items|peers)$/;
export const MIGRATION_DIRS = ['db/migrations', 'crates/mp-server/migrations', 'crates/mp-server/migrations-im'];
const P2P_SQL = /\bp2p_[a-z0-9_]+\b/i;

/** Checks both historical migration names and SQL outside the canonical IM set. */
function scan(root, directory, hits) {
  const dir = join(root, directory);
  if (!existsSync(dir)) return;
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    const path = posix.join(directory, entry.name);
    if (entry.isDirectory()) {
      if (FORBIDDEN.test(entry.name)) hits.add(path);
      scan(root, path, hits);
    } else if (entry.isFile() && entry.name.endsWith('.sql') && !path.startsWith('db/migrations/im/')) {
      if (P2P_SQL.test(readFileSync(join(root, path), 'utf8'))) hits.add(path);
    }
  }
}

/** Returns migration files or directories that violate ADR-0001. */
export function p2pCheck(root) {
  const hits = new Set();
  for (const directory of MIGRATION_DIRS) scan(root, directory, hits);
  return [...hits].sort();
}

if (import.meta.url === `file://${process.argv[1]}`) {
  const hits = p2pCheck(process.argv[2] ?? process.cwd());
  for (const h of hits) console.error(`forbidden upstream P2P migration (ADR-0001): ${h}`);
  if (hits.length) process.exit(1);
  console.log('migration-p2p-check: clean');
}
