// Stage 1 of the generator: catalog.md -> docs/contracts/catalog.json (deterministic) and md<->json consistency.
import { createHash } from 'node:crypto';
import { readFileSync, writeFileSync, existsSync, mkdirSync } from 'node:fs';
import { dirname } from 'node:path';
import { loadCatalog, CATALOG_MD } from './parse-catalog.mjs';

export const CATALOG_JSON = 'docs/contracts/catalog.json';

/** Recursively sort object keys so serialization is byte-stable. */
export function canonical(value) {
  if (Array.isArray(value)) return value.map(canonical);
  if (value && typeof value === 'object') {
    return Object.fromEntries(Object.keys(value).sort().map((k) => [k, canonical(value[k])]));
  }
  return value;
}

/** Build the catalog document. Source line numbers are omitted so doc edits elsewhere do not churn the hash. */
export function buildCatalog(records) {
  const methods = records
    .map(({ line, ...rest }) => rest)
    .sort((a, b) => (a.id < b.id ? -1 : a.id > b.id ? 1 : 0));
  const body = canonical({ schema_version: 1, source: CATALOG_MD, methods });
  const text = JSON.stringify(body, null, 2) + '\n';
  const contract_hash = createHash('sha256').update(text).digest('hex').slice(0, 8);
  return { doc: { contract_hash, ...body }, contract_hash };
}

export function serialize(doc) {
  return JSON.stringify(canonical(doc), null, 2) + '\n';
}

/** Compare method id sets of catalog.md records and a catalog.json document. */
export function diffIds(records, doc) {
  const md = new Set(records.map((r) => r.id));
  const js = new Set((doc.methods ?? []).map((m) => m.id));
  return {
    onlyInJson: [...js].filter((id) => !md.has(id)).sort(),
    onlyInMd: [...md].filter((id) => !js.has(id)).sort(),
  };
}

export function writeCatalogJson(path = CATALOG_JSON) {
  const { doc } = buildCatalog(loadCatalog());
  mkdirSync(dirname(path), { recursive: true });
  writeFileSync(path, serialize(doc));
  return doc;
}

/** Returns a list of human-readable problems; empty means consistent. */
export function checkCatalogJson(path = CATALOG_JSON) {
  if (!existsSync(path)) return [`${path} 不存在，先运行 node scripts/gen-sdk.mjs`];
  const doc = JSON.parse(readFileSync(path, 'utf8'));
  const records = loadCatalog();
  const { onlyInJson, onlyInMd } = diffIds(records, doc);
  const problems = [
    ...onlyInJson.map((id) => `${id}: catalog.md 中不存在`),
    ...onlyInMd.map((id) => `${id}: catalog.json 中缺少`),
  ];
  if (problems.length === 0 && serialize(doc) !== serialize(buildCatalog(records).doc)) {
    problems.push(`${path}: 内容与 catalog.md 生成结果不一致，重新运行 node scripts/gen-sdk.mjs`);
  }
  return problems;
}
