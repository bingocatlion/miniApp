#!/usr/bin/env node
// sdk-static (f1 task 2.9): the SDK must not block on async (per-instance runtime, async-only; f6 design).
import { readFileSync, readdirSync, lstatSync, existsSync } from 'node:fs';
import { join, relative } from 'node:path';

const SKIP = new Set(['target', 'node_modules', '.git', 'third_party']);

function* sources(dir) {
  for (const n of readdirSync(dir)) {
    if (SKIP.has(n)) continue;
    const p = join(dir, n); const st = lstatSync(p);
    if (st.isDirectory()) yield* sources(p);
    else if (/\.(rs|kt|swift|ts|ets)$/.test(n)) yield p;
  }
}

export function blockOnHits(root) {
  const dir = join(root, 'sdk');
  if (!existsSync(dir)) return [];
  const out = [];
  for (const f of sources(dir)) {
    readFileSync(f, 'utf8').split('\n').forEach((line, i) => {
      if (/\bblock_on\b/.test(line)) out.push(`${relative(root, f)}:${i + 1}: block_on 禁止出现在 SDK 中`);
    });
  }
  return out;
}

if (import.meta.url === `file://${process.argv[1]}`) {
  const hits = blockOnHits(process.argv[2] ?? process.cwd());
  for (const h of hits) console.error(h);
  if (hits.length) process.exit(1);
  console.log('sdk-static: no block_on');
}
