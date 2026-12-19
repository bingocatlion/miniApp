#!/usr/bin/env node
// Breaking-change check of catalog.json against the previous release baseline (f1 task 4.11).
//   node scripts/contract/breaking-diff.mjs [--base docs/contracts/baseline/catalog.json] [--head docs/contracts/catalog.json]
// Breaking: method removed (unless deprecated in the base), route changed, field removed, type changed,
// enum value removed, request field becoming required or new required request field.
import { readFileSync, existsSync } from 'node:fs';

export const BASELINE = 'docs/contracts/baseline/catalog.json';

/** Compares nullable and union types by their members across parsed documents. */
function sameSchemaType(base, head) {
  if (base === head) return true;
  return Array.isArray(base) && Array.isArray(head)
    && base.length === head.length && base.every((type) => head.includes(type));
}

function diffSchema(path, base, head, side, out) {
  if (!base) return;
  if (!head) { out.push(`${path}: ${side} 被删除`); return; }
  if (base['x-loose'] || head['x-loose']) return; // loose schemas carry no field contract yet
  if (!sameSchemaType(base.type, head.type)) { out.push(`${path}: 类型 ${base.type} → ${head.type}`); return; }
  if (base.enum) {
    for (const v of base.enum) if (!(head.enum ?? []).includes(v)) out.push(`${path}: 删除枚举值 ${v}`);
  }
  if (base.type === 'array') diffSchema(`${path}[]`, base.items, head.items, side, out);
  if (base.type === 'object') {
    for (const [k, v] of Object.entries(base.properties)) {
      if (!(k in head.properties)) { out.push(`${path}.${k}: 删除字段`); continue; }
      diffSchema(`${path}.${k}`, v, head.properties[k], side, out);
    }
    if (side === 'request') {
      for (const k of head.required ?? []) if (!(base.required ?? []).includes(k)) out.push(`${path}.${k}: 请求字段变为必填`);
    }
  }
}

export function breakingChanges(base, head) {
  const out = [];
  const headById = new Map(head.methods.map((m) => [m.id, m]));
  for (const b of base.methods) {
    const h = headById.get(b.id);
    if (!h) { if (!b.deprecated) out.push(`${b.id}: 删除方法（需先在一个发布中标记 deprecated）`); continue; }
    const route = (m) => (m.http ? `${m.http.method} ${m.http.path}` : '—');
    if (route(b) !== route(h)) out.push(`${b.id}: 路由 ${route(b)} → ${route(h)}`);
    diffSchema(`${b.id}.request`, b.request_schema, h.request_schema, 'request', out);
    diffSchema(`${b.id}.response`, b.response_schema, h.response_schema, 'response', out);
  }
  return out;
}

if (import.meta.url === `file://${process.argv[1]}`) {
  const arg = (k, d) => { const i = process.argv.indexOf(k); return i > 0 ? process.argv[i + 1] : d; };
  const basePath = arg('--base', BASELINE);
  if (!existsSync(basePath)) { console.log(`breaking-diff: 无基线 ${basePath}（G1 时建立），跳过`); process.exit(0); }
  const changes = breakingChanges(JSON.parse(readFileSync(basePath, 'utf8')), JSON.parse(readFileSync(arg('--head', 'docs/contracts/catalog.json'), 'utf8')));
  for (const c of changes) console.error(c);
  if (changes.length) process.exit(1);
  console.log('breaking-diff: 无破坏性变更');
}
