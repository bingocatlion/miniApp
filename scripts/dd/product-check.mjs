#!/usr/bin/env node
// product-check (f1 task 4.7 / 4.10): permissions.json must cover exactly the catalog method ids with roles.
import { loadCatalog } from '../contract/parse-catalog.mjs';
import { checkPermissions, loadPermissions, PERMISSIONS_JSON } from '../contract/permissions.mjs';
import { unknownFrontendCodes, unknownServerRoutes } from '../contract/outside-catalog.mjs';
import { readFileSync, existsSync } from 'node:fs';

/** routesFile: output of `mp-server routes --json`; absent until f2 provides the subcommand. */
export function runProductCheck({ root = process.cwd(), routesFile = null } = {}) {
  const doc = loadPermissions();
  if (!doc) return [`${PERMISSIONS_JSON} 不存在，先运行 node scripts/gen-sdk.mjs`];
  const records = loadCatalog();
  const ids = records.map((r) => r.id);
  const mounted = routesFile && existsSync(routesFile) ? JSON.parse(readFileSync(routesFile, 'utf8')) : [];
  return [...checkPermissions(doc, records), ...unknownFrontendCodes(root, ids), ...unknownServerRoutes(mounted, ids)];
}

if (import.meta.url === `file://${process.argv[1]}`) {
  const i = process.argv.indexOf('--routes');
  const problems = runProductCheck({ routesFile: i > 0 ? process.argv[i + 1] : null });
  for (const p of problems) console.error(p);
  if (problems.length) process.exit(1);
  console.log('product-check: permissions.json 与 catalog 一致');
}
