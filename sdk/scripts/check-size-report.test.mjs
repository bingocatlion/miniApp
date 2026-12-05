import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';

const checker = fileURLToPath(new URL('./check-size-report.mjs', import.meta.url));
const revision = 'c'.repeat(40);
const androidBudget = 6 * 1024 * 1024;

/** Exposes the four per-job input reports and runs the summary CLI. */
function fixture(t) {
  const directory = mkdtempSync(join(tmpdir(), 'sdk-size-report-'));
  t.after(() => rmSync(directory, { recursive: true, force: true }));
  const measurements = {
    android: {
      source_revision: revision, target: 'aarch64-linux-android', android_api_level: 21,
      features: ['android', 'host'], default_features: false, bytes: androidBudget,
      budget_bytes: androidBudget,
    },
    ios: {
      source_revision: revision, target: 'aarch64-apple-ios', minimum_ios: '16.0',
      features: ['host', 'native-tls', 'bundled-sqlite'], default_features: false,
      ipa_delta_bytes: 5_000_000, budget_bytes: 8 * 1024 * 1024,
    },
    'host-wasm': {
      sourceRevision: revision, artifact: 'wasm-host', gzipBytes: 600_300, limitGzipBytes: 2 * 1024 * 1024,
    },
    'console-wasm': {
      sourceRevision: revision, sizeBudgetEnforced: true, surfaces: [
        { surface: 'dev', gzipBytes: 338_000, limitBytes: 380_000 },
        { surface: 'tenant', gzipBytes: 290_000, limitBytes: 380_000 },
        { surface: 'ops', gzipBytes: 274_000, limitBytes: 400_000 },
      ],
    },
  };
  const output = join(directory, 'size-report.json');
  return {
    measurements,
    run() {
      const args = [checker, '--revision', revision, '--output', output];
      for (const [name, measurement] of Object.entries(measurements)) {
        const path = join(directory, `${name}.json`);
        if (measurement) writeFileSync(path, JSON.stringify(measurement));
        args.push(`--${name}`, path);
      }
      const result = spawnSync(process.execPath, args, { encoding: 'utf8' });
      assert.ifError(result.error);
      return { ...result, report: () => JSON.parse(readFileSync(output, 'utf8')) };
    },
  };
}

test('over 110% of the Android budget fails after all six sizes are recorded', t => {
  const f = fixture(t);
  const ceiling = Math.floor(androidBudget * 11 / 10);
  f.measurements.android.bytes = ceiling + 1;
  const rejected = f.run();
  assert.equal(rejected.status, 1, rejected.stderr || rejected.stdout);
  const report = rejected.report();
  assert.equal(report.artifacts.length, 6);
  assert.equal(report.passed, false);
  assert.deepEqual(report.artifacts[0], {
    artifact: 'android-host', unit: 'bytes', measuredBytes: ceiling + 1,
    budgetBytes: androidBudget, blockingLimitBytes: ceiling,
    withinBudget: false, passed: false,
  });
});

test('the integer blocking ceiling passes while still reporting an over-budget size', t => {
  const f = fixture(t);
  f.measurements.android.bytes = Math.floor(androidBudget * 11 / 10);
  const result = f.run();
  assert.equal(result.status, 0, result.stderr || result.stdout);
  assert.equal(result.report().artifacts[0].withinBudget, false);
  assert.equal(result.report().passed, true);
});

test('missing, stale and debug inputs fail without hiding valid measurements', t => {
  const f = fixture(t);
  f.measurements.ios = null;
  f.measurements['host-wasm'].sourceRevision = '8'.repeat(40);
  f.measurements['console-wasm'].sizeBudgetEnforced = false;
  const result = f.run();
  assert.equal(result.status, 1, result.stderr || result.stdout);
  const report = result.report();
  assert.deepEqual(report.artifacts.map(artifact => artifact.measuredBytes), [androidBudget, null, null, null, null, null]);
  assert.ok(report.problems.includes('iOS report could not be read (ENOENT)'));
  assert.ok(report.problems.includes(`host WASM report does not match revision ${revision}`));
});

test('a host measurement rejects a higher Android API and a substituted budget', t => {
  const f = fixture(t);
  f.measurements.android.android_api_level = 24;
  f.measurements.ios.budget_bytes = 12 * 1024 * 1024;
  const result = f.run();
  assert.equal(result.status, 1, result.stderr || result.stdout);
  const [android, ios] = result.report().artifacts;
  assert.equal(android.measuredBytes, null);
  assert.equal(ios.passed, false);
  assert.equal(ios.budgetBytes, 8 * 1024 * 1024);
});
