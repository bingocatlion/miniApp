import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';

const checker = fileURLToPath(new URL('./check-console-wasm.mjs', import.meta.url));
const routes = { dev: '/api/v1/dev', tenant: '/api/v1/tenant', ops: '/api/v1/admin' };

/** Encodes the length of a synthetic WASM custom section. */
function leb128(number) {
  const bytes = [];
  do {
    const byte = number & 0x7f;
    number >>>= 7;
    bytes.push(number ? byte | 0x80 : byte);
  } while (number);
  return Buffer.from(bytes);
}

/** Creates a valid module with the selected printable route strings and optional incompressible data. */
function moduleWith(surface, extras = '', noiseBytes = 0) {
  const noise = Buffer.alloc(noiseBytes);
  let state = 0x17133443;
  for (let i = 0; i < noise.length; i++) {
    state ^= state << 13;
    state ^= state >>> 17;
    state ^= state << 5;
    noise[i] = state & 0xff;
  }
  const custom = Buffer.concat([Buffer.from('\x07fixture\0' + routes[surface] + '\0/api/v1/public\0' + extras + '\0'), noise]);
  const module = Buffer.concat([Buffer.from([0, 97, 115, 109, 1, 0, 0, 0, 0]), leb128(custom.length), custom]);
  assert.ok(WebAssembly.validate(module));
  return module;
}

/** Builds a temp release layout and invokes the same CLI used in CI. */
function fixture(t, { grouped = true } = {}) {
  const dir = mkdtempSync(join(tmpdir(), 'mp-console-budget-'));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const binaries = {};
  for (const surface of Object.keys(routes)) {
    const parent = grouped ? join(dir, surface) : dir;
    mkdirSync(parent, { recursive: true });
    binaries[surface] = join(parent, 'mp_console_' + surface + '_bg.wasm');
    writeFileSync(binaries[surface], moduleWith(surface));
  }
  const jsonPath = join(dir, 'report.json');
  const summaryPath = join(dir, 'summary.md');
  const run = (...options) => spawnSync(process.execPath, [
    checker, ...(grouped ? ['--grouped'] : []), '--report', jsonPath, ...options, dir
  ], { encoding: 'utf8', env: { ...process.env, GITHUB_STEP_SUMMARY: summaryPath } });
  return {
    binaries, run,
    report: () => JSON.parse(readFileSync(jsonPath, 'utf8')),
    summary: () => readFileSync(summaryPath, 'utf8')
  };
}

test('tenant gzip above 380 KB exits one and keeps the report from the failed check', t => {
  const f = fixture(t);
  writeFileSync(f.binaries.tenant, moduleWith('tenant', '', 395_000));
  const run = f.run();
  assert.equal(run.status, 1, run.stderr || run.stdout);
  const report = f.report();
  assert.equal(report.passed, false);
  assert.equal(report.sizeBudgetEnforced, true);
  assert.deepEqual(report.surfaces.map(item => item.passed), [true, false, true]);
  const tenant = report.surfaces[1];
  assert.equal(tenant.limitBytes, 380_000);
  assert.ok(tenant.gzipBytes > tenant.limitBytes && tenant.gzipBytes < 400_000);
  assert.match(f.summary(), /\| tenant \|.*\| FAIL \|/);
});

test('released flat packages use a 400 KB ops budget and require both expected routes', t => {
  const f = fixture(t, { grouped: false });
  writeFileSync(f.binaries.ops, moduleWith('ops', '', 395_000));
  const run = f.run();
  assert.equal(run.status, 0, run.stderr || run.stdout);
  const report = f.report();
  assert.equal(report.passed, true);
  assert.deepEqual(report.surfaces.map(item => item.limitBytes), [380_000, 380_000, 400_000]);
  const ops = report.surfaces[2];
  assert.ok(ops.gzipBytes > 380_000 && ops.gzipBytes < 400_000);
  assert.equal(ops.artifact, 'mp_console_ops_bg.wasm');
  assert.deepEqual(ops.routes, ['/api/v1/admin', '/api/v1/public']);
});

test('route scans reject the other two surfaces in every package', t => {
  const f = fixture(t);
  for (const surface of Object.keys(routes)) {
    const foreign = Object.values(routes).filter(route => route !== routes[surface]);
    writeFileSync(f.binaries[surface], moduleWith(surface, foreign.join('\0')));
  }
  const run = f.run();
  assert.equal(run.status, 1, run.stderr || run.stdout);
  const { surfaces } = f.report();
  assert.deepEqual(surfaces.map(item => item.passed), [false, false, false]);
  assert.deepEqual(surfaces.map(item => item.problems[0]), [
    'unexpected routes /api/v1/admin, /api/v1/tenant',
    'unexpected routes /api/v1/admin, /api/v1/dev',
    'unexpected routes /api/v1/dev, /api/v1/tenant'
  ]);
});

test('missing artifacts and missing expected routes both fail with a report for all surfaces', t => {
  const f = fixture(t);
  rmSync(f.binaries.ops);
  writeFileSync(f.binaries.tenant, moduleWith('dev'));
  const run = f.run();
  assert.equal(run.status, 1, run.stderr || run.stdout);
  const { surfaces } = f.report();
  assert.deepEqual(surfaces.map(item => item.passed), [true, false, false]);
  assert.deepEqual(surfaces[1].problems, ['missing routes /api/v1/tenant', 'unexpected routes /api/v1/dev']);
  assert.deepEqual(surfaces[2].problems, ['missing binary']);
  assert.equal(surfaces[2].gzipBytes, null);
});

test('debug artifacts may exceed the release budget and still require route isolation', t => {
  const f = fixture(t);
  writeFileSync(f.binaries.tenant, moduleWith('tenant', '', 410_000));
  assert.equal(f.run('--routes-only').status, 0);
  assert.equal(f.report().sizeBudgetEnforced, false);
  assert.ok(f.report().surfaces[1].gzipBytes > 380_000);

  writeFileSync(f.binaries.tenant, moduleWith('tenant', routes.ops, 410_000));
  assert.equal(f.run('--routes-only').status, 1);
  assert.deepEqual(f.report().surfaces[1].problems, ['unexpected routes /api/v1/admin']);
});
