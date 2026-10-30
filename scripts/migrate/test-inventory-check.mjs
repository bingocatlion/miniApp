#!/usr/bin/env node
// test-inventory-check (f2 task 1.1): docs/migration/test-inventory.md must classify every upstream
// crates/backend/tests file exactly once, using only the five categories, with matching summary counts.
import { readFileSync, readdirSync, statSync, existsSync } from 'node:fs';
import { join, resolve } from 'node:path';

export const CATEGORIES = ['keep', 'gate-im', 'gate-scylla', 'delete', 'required-features'];

export function parseInventory(md) {
  const rows = [];
  const summary = {};
  for (const line of md.split('\n')) {
    let m = line.match(/^\| `([^`]+)` \| ([^|]+?) \| ([^|]*?) \|/);
    if (m) { rows.push({ file: m[1], category: m[2].trim(), features: m[3].trim() }); continue; }
    m = line.match(/^\| ([a-z-]+) \| .* \| (\d+) \|$/);
    if (m) summary[m[1]] = Number(m[2]);
  }
  return { rows, summary };
}

export function listUpstream(dir) {
  const out = [];
  for (const e of readdirSync(dir)) {
    const p = join(dir, e);
    if (statSync(p).isDirectory()) for (const f of readdirSync(p)) out.push(`${e}/${f}`);
    else out.push(e);
  }
  return out.sort();
}

export function inventoryViolations({ rows, summary }, upstream) {
  const v = [];
  const seen = new Set();
  const count = Object.fromEntries(CATEGORIES.map(c => [c, 0]));
  for (const r of rows) {
    if (seen.has(r.file)) v.push(`重复归类：${r.file}`);
    seen.add(r.file);
    if (!CATEGORIES.includes(r.category)) { v.push(`未知类别 ${r.category}：${r.file}`); continue; }
    count[r.category]++;
    if (['gate-im', 'gate-scylla', 'required-features'].includes(r.category) && !r.features) v.push(`缺 features：${r.file}`);
  }
  for (const c of CATEGORIES) if (summary[c] !== count[c]) v.push(`汇总数不符 ${c}：表头 ${summary[c]}，清单 ${count[c]}`);
  if (upstream) {
    for (const f of upstream) if (!seen.has(f)) v.push(`未归类：${f}`);
    const up = new Set(upstream);
    for (const f of seen) if (!up.has(f)) v.push(`上游不存在：${f}`);
  }
  return v;
}

if (import.meta.url === `file://${process.argv[1]}`) {
  const root = process.cwd();
  const inv = parseInventory(readFileSync(join(root, 'docs/migration/test-inventory.md'), 'utf8'));
  const dir = resolve(root, process.env.MP_UPSTREAM_BACKEND_TESTS ?? '../agent-code-platform/crates/backend/tests');
  let upstream = null;
  if (existsSync(dir)) upstream = listUpstream(dir);
  else if (process.env.MP_REQUIRE_UPSTREAM === '1') { console.error(`test-inventory-check: 上游目录不存在 ${dir}`); process.exit(1); }
  else console.warn(`test-inventory-check: 上游目录不存在 ${dir}，只校验内部一致性`);
  const v = inventoryViolations(inv, upstream);
  for (const x of v) console.error(x);
  if (v.length) process.exit(1);
  console.log(`test-inventory-check: ${inv.rows.length} 个文件已归类${upstream ? '，覆盖上游全部文件' : ''}`);
}
