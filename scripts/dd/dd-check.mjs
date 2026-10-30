#!/usr/bin/env node
// DD consistency (f1 task 2.11): references inside docs/detailed-design and docs/adr must resolve.
//  1. every `ADR-NNNN` mentioned exists in docs/adr and is accepted;
//  2. every backticked method id (dev./tenant./admin./auth./public./dist./oauth./open.) exists in the catalog;
//  3. every error code written as `NNNN` next to a known code name or "错误码" exists in error-codes.md.
import { readFileSync, readdirSync, lstatSync, existsSync } from 'node:fs';
import { join, relative } from 'node:path';
import { loadCatalog } from '../contract/parse-catalog.mjs';
import { loadErrorCodes } from '../contract/error-codes.mjs';
import { parseFrontMatter } from '../ci/adr-lint.mjs';

function* mdFiles(dir) {
  for (const n of readdirSync(dir)) {
    const p = join(dir, n); const st = lstatSync(p);
    if (st.isDirectory()) yield* mdFiles(p);
    else if (n.endsWith('.md')) yield p;
  }
}

export function ddCheck(root = process.cwd()) {
  const problems = [];
  const adrDir = join(root, 'docs/adr');
  const adrs = new Map(readdirSync(adrDir).filter((f) => /^\d{4}-/.test(f)).map((f) => [f.slice(0, 4), parseFrontMatter(readFileSync(join(adrDir, f), 'utf8'))?.status]));
  const ids = loadCatalog().map((r) => r.id);
  const known = new Set(ids);
  const prefixes = (id) => ids.some((x) => x.startsWith(id + '.'));
  const errors = loadErrorCodes();
  const codes = new Set(errors.codes.map((c) => c.code));
  const inRange = (n) => errors.ranges.some((r) => n >= r.from && n <= r.to) || errors.reserved.some((r) => n >= r.from && n <= r.to);
  const names = new Map(errors.codes.map((c) => [c.name, c.code]));
  for (const base of ['docs/detailed-design', 'docs/adr']) {
    for (const f of mdFiles(join(root, base))) {
      const rel = relative(root, f);
      const text = readFileSync(f, 'utf8');
      for (const m of text.matchAll(/ADR-(\d{4})/g)) {
        if (/agent-base\s*$/.test(text.slice(Math.max(0, m.index - 12), m.index))) continue; // upstream ADR citation
        const st = adrs.get(m[1]);
        if (!st) problems.push(`${rel}: ADR-${m[1]} 不存在`);
        else if (st !== 'accepted' && !rel.startsWith('docs/adr/')) problems.push(`${rel}: 引用的 ADR-${m[1]} 状态为 ${st}`);
      }
      // catalog.md is the source; ADRs legitimately name rejected alternatives that never became methods.
      if (rel.endsWith('api/catalog.md') || rel.startsWith('docs/adr/')) continue;
      for (const m of text.matchAll(/`((?:public|auth|dev|tenant|admin|dist|oauth|open)\.[a-z_]+(?:\.[a-z_]+)+)`/g)) {
        const isFieldRef = ids.some((x) => m[1].startsWith(x + '.')); // `method.field`, e.g. auth.user_info.home_path
        if (!known.has(m[1]) && !prefixes(m[1]) && !isFieldRef) problems.push(`${rel}: 方法 ID ${m[1]} 不在 catalog 中`);
      }
      // `Name`（NNNN） or `Name` (NNNN): the number must be that name's code.
      for (const m of text.matchAll(/`?([A-Z][A-Za-z]+)`?\s*[（(](\d{4})[，,）)]/g)) {
        const want = names.get(m[1]);
        if (want !== undefined && want !== Number(m[2])) problems.push(`${rel}: ${m[1]} 的错误码应为 ${want}，文中写成 ${m[2]}`);
      }
      for (const m of text.matchAll(/错误码\s*`?(\d{4})`?/g)) {
        const n = Number(m[1]);
        if (!codes.has(n) && !inRange(n)) problems.push(`${rel}: 错误码 ${n} 不在 error-codes.md 中`);
      }
    }
  }
  return [...new Set(problems)];
}

if (import.meta.url === `file://${process.argv[1]}`) {
  const p = ddCheck();
  for (const x of p) console.error(x);
  if (p.length) process.exit(1);
  console.log('dd-check: DD 内部引用全部可解析');
}
