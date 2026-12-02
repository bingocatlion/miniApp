import { test } from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempSync, writeFileSync, readFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { execFileSync } from 'node:child_process';
import { renderAll } from '../gen-sdk.mjs';
import { buildCatalog, serialize, checkCatalogJson } from './catalog-json.mjs';
import { loadCatalog } from './parse-catalog.mjs';

const fresh = () => JSON.parse(serialize(buildCatalog(loadCatalog()).doc));
const writeTmp = (doc) => { const p = join(mkdtempSync(join(tmpdir(), 'cat-')), 'catalog.json'); writeFileSync(p, serialize(doc)); return p; };

test('should_report_id_missing_in_md_when_catalog_json_has_extra_method', () => {
  const doc = fresh();
  doc.methods.push({ ...doc.methods[0], id: 'dev.apps.clone' });
  const problems = checkCatalogJson(writeTmp(doc));
  assert.deepEqual(problems, ['dev.apps.clone: catalog.md 中不存在']);
});

test('should_report_id_missing_in_json_when_catalog_md_has_extra_method', () => {
  const doc = fresh();
  doc.methods = doc.methods.filter((m) => m.id !== 'dev.orgs.get');
  const problems = checkCatalogJson(writeTmp(doc));
  assert.deepEqual(problems, ['dev.orgs.get: catalog.json 中缺少']);
});

test('should_report_content_drift_when_ids_match_but_fields_differ', () => {
  const doc = fresh();
  doc.methods[0].idempotent = !doc.methods[0].idempotent;
  assert.equal(checkCatalogJson(writeTmp(doc)).length, 1);
});

test('should_produce_identical_bytes_when_built_twice', () => {
  assert.equal(serialize(buildCatalog(loadCatalog()).doc), serialize(buildCatalog(loadCatalog()).doc));
});

test('OAuth consent describes a denial without a code and reports the approved scopes on success', () => {
  const method = fresh().methods.find(({ id }) => id === 'oauth.authorize.consent');
  assert.deepEqual(method.response_schema.required, ['status']);
  assert.deepEqual(method.response_schema.properties, {
    status: { type: 'string', enum: ['code', 'denied'] },
    code: { type: 'string' },
    expires_in: { type: 'integer' },
    granted_scopes: { type: 'array', items: { type: 'string' } },
  });
  assert.deepEqual(method.request_schema.properties.decision, {
    type: 'string', enum: ['approve', 'deny'],
  });
});

test('contract generation emits log fields from the same catalog revision', () => {
  const outputs = new Map(renderAll());
  const logFields = outputs.get('docs/contracts/log-fields.json');
  assert.ok(logFields, 'log-field schema must be included in contract generation');
  const report = JSON.parse(logFields);
  assert.equal(report.contract_hash, fresh().contract_hash);
  assert.equal(report.fields.code_verifier.class, 'D');
  assert.equal(report.fields.consent_ref.class, 'D');
  assert.equal(report.fields.username.class, 'B');
});

test('each console WASM artifact exports exactly its catalogued and public routes', () => {
  const outputs = new Map(renderAll());
  const doc = fresh();
  for (const [surface, name] of [['dev', 'dev'], ['tenant', 'tenant'], ['admin', 'ops']]) {
    const binding = outputs.get(`sdk/bindings-wasm/src/console_generated/${name}.rs`);
    assert.ok(binding, `missing generated console WASM bindings for ${name}`);
    const actual = [...binding.matchAll(/js_name = "([a-z0-9_]+)"/g)].map(match => match[1]).sort();
    const expected = doc.methods
      .filter(method => method.routes.some(route => route.surface === surface || route.surface === 'public'))
      .map(({ id }) => {
        const prefix = id.startsWith('public.') || id.startsWith(`${surface}.`) ? '' : `${name}_`;
        return `${prefix}${id.replace(/^admin\./, 'ops.').replace(/[.-]/g, '_')}`;
      }).sort();
    assert.equal(new Set(actual).size, actual.length, 'browser exports must be unique');
    assert.deepEqual(actual, expected);
  }
});

test('should_exit_nonzero_and_print_id_when_cli_check_finds_extra_method', () => {
  const real = readFileSync('docs/contracts/catalog.json', 'utf8');
  const doc = JSON.parse(real);
  doc.methods.push({ ...doc.methods[0], id: 'dev.apps.clone' });
  writeFileSync('docs/contracts/catalog.json', serialize(doc));
  try {
    assert.throws(() => execFileSync('node', ['scripts/gen-sdk.mjs', '--check'], { stdio: 'pipe' }),
      (e) => e.status === 1 && /dev\.apps\.clone: catalog\.md 中不存在/.test(e.stderr.toString()));
  } finally {
    writeFileSync('docs/contracts/catalog.json', real);
  }
});
