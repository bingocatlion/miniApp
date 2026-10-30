#!/usr/bin/env node
// ignore-check (f1 task 2.5): every #[ignore] must carry a reason starting with "slow:" (AI-TDD: no silent skips).
import { readFileSync, readdirSync, lstatSync, existsSync } from 'node:fs';
import { join, relative } from 'node:path';

const ROOTS = ['crates', 'sdk', 'tools'];
const SKIP = new Set(['target', 'node_modules', '.git']);

function* rustFiles(dir) {
  for (const n of readdirSync(dir)) {
    if (SKIP.has(n)) continue;
    const p = join(dir, n); const st = lstatSync(p);
    if (st.isDirectory()) yield* rustFiles(p);
    else if (n.endsWith('.rs')) yield p;
  }
}

export function ignoreViolations(root) {
  const out = [];
  for (const r of ROOTS) {
    const d = join(root, r);
    if (!existsSync(d)) continue;
    for (const f of rustFiles(d)) {
      readFileSync(f, 'utf8').split('\n').forEach((line, i) => {
        const m = line.match(/#\[ignore(?:\s*=\s*"([^"]*)")?\s*\]/);
        if (m && !(m[1] ?? '').startsWith('slow:')) out.push(`${relative(root, f)}:${i + 1}: #[ignore] 必须写成 #[ignore = "slow: <理由>"]`);
      });
    }
  }
  return out;
}

if (import.meta.url === `file://${process.argv[1]}`) {
  const v = ignoreViolations(process.argv[2] ?? process.cwd());
  for (const x of v) console.error(x);
  if (v.length) process.exit(1);
  console.log('ignore-check: clean');
}
