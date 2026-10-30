#!/usr/bin/env node
// Verifies the monorepo top-level layout required by f1 task 1.1.
import { existsSync, statSync } from 'node:fs';
import { resolve } from 'node:path';

export const REQUIRED_DIRS = [
  'crates', 'sdk', 'web/apps', 'web/packages', 'db', 'tools',
  'docs/adr', 'docs/contracts', 'scripts',
];

export function checkLayout(root) {
  const missing = REQUIRED_DIRS.filter((d) => {
    const p = resolve(root, d);
    return !existsSync(p) || !statSync(p).isDirectory();
  });
  return { ok: missing.length === 0, missing };
}

if (import.meta.url === `file://${process.argv[1]}`) {
  const root = process.argv[2] ?? process.cwd();
  const { ok, missing } = checkLayout(root);
  for (const d of REQUIRED_DIRS) console.log(`${missing.includes(d) ? 'MISSING' : 'ok     '} ${d}`);
  if (!ok) process.exit(1);
}
