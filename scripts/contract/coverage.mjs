#!/usr/bin/env node
// Implementation coverage report (f1 task 4.8). CI artifact, not committed: depends on what mp-server mounts.
//   node scripts/contract/coverage.mjs [--routes routes.json] [--out contracts]
// routes.json is the output of `mp-server routes --json`: [{"surface":"dev","id":"auth.login"}, ...].
// A method is `implemented` only when every surface it belongs to is mounted; per-surface detail is listed.
import { readFileSync, writeFileSync, mkdirSync, existsSync } from 'node:fs';
import { join } from 'node:path';
import { CATALOG_JSON } from './catalog-json.mjs';

export function coverage(doc, mounted) {
  const set = new Set(mounted.map((m) => `${m.surface}|${m.id}`));
  const methods = doc.methods.map((m) => {
    if (m.routes.length === 0) return { id: m.id, status: 'no_route', surfaces: {} };
    const surfaces = Object.fromEntries(m.routes.map((r) => [r.surface, set.has(`${r.surface}|${m.id}`)]));
    const all = Object.values(surfaces).every(Boolean);
    return { id: m.id, status: all ? 'implemented' : 'unimplemented', surfaces };
  });
  const counts = { implemented: 0, unimplemented: 0, no_route: 0 };
  for (const m of methods) counts[m.status]++;
  const unknown = mounted.filter((m) => !doc.methods.some((x) => x.id === m.id)).map((m) => m.id);
  return { contract_hash: doc.contract_hash, counts, total: methods.length, unknown_mounted: unknown, methods };
}

export function summary(report) {
  const { implemented, unimplemented, no_route } = report.counts;
  const partial = report.methods.filter((m) => m.status === 'unimplemented' && Object.values(m.surfaces).some(Boolean));
  return [
    `# 接口实现覆盖率（contract_hash ${report.contract_hash}）`, '',
    '| 状态 | 数量 |', '|---|---|',
    `| implemented | ${implemented} |`, `| unimplemented | ${unimplemented} |`, `| no_route | ${no_route} |`, `| 合计 | ${report.total} |`, '',
    partial.length ? `部分面已挂载：${partial.map((m) => m.id).join('、')}` : '无部分挂载的方法。',
    report.unknown_mounted.length ? `\n**catalog 之外的挂载**：${report.unknown_mounted.join('、')}` : '',
  ].join('\n') + '\n';
}

if (import.meta.url === `file://${process.argv[1]}`) {
  const arg = (k) => { const i = process.argv.indexOf(k); return i > 0 ? process.argv[i + 1] : null; };
  const routes = arg('--routes');
  const mounted = routes && existsSync(routes) ? JSON.parse(readFileSync(routes, 'utf8')) : [];
  const report = coverage(JSON.parse(readFileSync(CATALOG_JSON, 'utf8')), mounted);
  const out = arg('--out') ?? 'contracts';
  mkdirSync(out, { recursive: true });
  writeFileSync(join(out, 'coverage.json'), JSON.stringify(report, null, 2) + '\n');
  writeFileSync(join(out, 'coverage.md'), summary(report));
  console.log(`implemented=${report.counts.implemented}, unimplemented=${report.counts.unimplemented}, no_route=${report.counts.no_route}, total=${report.total}`);
  if (report.unknown_mounted.length) { console.error(`mounted outside catalog: ${report.unknown_mounted.join(', ')}`); process.exit(1); }
}
