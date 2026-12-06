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
const androidBuild = {
  rustc: 'rustc 1.96.0', android_ndk: '27.2.12479018',
  profile_overrides: { opt_level: 'z', lto: 'fat', codegen_units: 1, outliner_benefit_bytes: 32 },
  linker_flags: ['-z,max-page-size=16384', '--icf=safe', '-O2', '--pack-dyn-relocs=none'],
  minimum_load_alignment: 16384, packed_relocations: false, sqlite_cflags: '',
  native_compiler_flags_sha256: '0'.repeat(64),
};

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

test('animation fails outside the inclusive 20 percent estimate interval', t => {
  for (const [delta, passes] of [[799_999, false], [800_000, true], [1_200_000, true], [1_200_001, false]]) {
    const f = fixture(t);
    Object.assign(f.measurements.android, androidBuild);
    f.measurements['android-animation'] = {
      ...f.measurements.android, features: ['android', 'host', 'animation'], bytes: androidBudget + delta,
    };
    const result = f.run();
    assert.equal(result.status, passes ? 0 : 1, result.stderr || result.stdout);
    const { artifacts, featureDeltas } = result.report();
    assert.equal(artifacts.length, 6);
    assert.deepEqual(featureDeltas, [{
      feature: 'animation', target: 'aarch64-linux-android', unit: 'bytes',
      baselineBytes: androidBudget, featureBytes: androidBudget + delta, measuredDeltaBytes: delta,
      estimateBytes: 1_000_000, minimumDeltaBytes: 800_000, maximumDeltaBytes: 1_200_000, passed: passes,
    }]);
  }
});

test('animation measurements from mismatched builds fail without losing total sizes', t => {
  for (const changedBuild of [
    { sqlite_cflags: '-USQLITE_ENABLE_FTS5' },
    { profile_overrides: { ...androidBuild.profile_overrides, outliner_benefit_bytes: 64 } },
  ]) {
    const f = fixture(t);
    Object.assign(f.measurements.android, androidBuild);
    f.measurements['android-animation'] = {
      ...f.measurements.android, features: ['android', 'host', 'animation'], bytes: androidBudget + 1_000_000,
      ...changedBuild,
    };
    const result = f.run();
    assert.equal(result.status, 1, result.stderr || result.stdout);
    const { artifacts, featureDeltas, problems } = result.report();
    assert.equal(artifacts.length, 6);
    assert.ok(artifacts.every(artifact => artifact.passed));
    assert.equal(featureDeltas[0].measuredDeltaBytes, null);
    assert.ok(problems.includes('animation needs comparable Android host builds with and without the feature'));
  }
});

test('the requested animation report fails closed when the artifact is missing', t => {
  const f = fixture(t);
  f.measurements['android-animation'] = null;
  const result = f.run();
  assert.equal(result.status, 1, result.stderr || result.stdout);
  assert.equal(result.report().featureDeltas[0].passed, false);
  assert.ok(result.report().problems.includes('Android animation report could not be read (ENOENT)'));
});

test('animation does not compare builds missing their SQLite compiler flags', t => {
  const f = fixture(t);
  Object.assign(f.measurements.android, androidBuild);
  delete f.measurements.android.sqlite_cflags;
  f.measurements['android-animation'] = {
    ...f.measurements.android, features: ['android', 'host', 'animation'], bytes: androidBudget + 1_000_000,
  };
  const result = f.run();
  assert.equal(result.status, 1, result.stderr || result.stdout);
  assert.equal(result.report().featureDeltas[0].measuredDeltaBytes, null);
});

test('feature deltas reject different or unrecorded Android C and C++ compiler flags', t => {
  const f = fixture(t);
  Object.assign(f.measurements.android, androidBuild);
  const animation = f.measurements['android-animation'] = {
    ...f.measurements.android, features: ['android', 'host', 'animation'], bytes: androidBudget + 1_000_000,
  };
  assert.equal(f.run().status, 0);

  animation.native_compiler_flags_sha256 = '1'.repeat(64);
  let result = f.run();
  assert.equal(result.status, 1, result.stderr || result.stdout);
  assert.equal(result.report().featureDeltas[0].measuredDeltaBytes, null);

  delete animation.native_compiler_flags_sha256;
  delete f.measurements.android.native_compiler_flags_sha256;
  result = f.run();
  assert.equal(result.status, 1, result.stderr || result.stdout);
  assert.equal(result.report().featureDeltas[0].measuredDeltaBytes, null);
});

test('Android IM, P2P and Iroh deltas use the corresponding prerequisite build', t => {
  const f = fixture(t);
  const host = Object.assign(f.measurements.android, androidBuild);
  const im = {
    ...host, features: [...host.features, 'im'], bytes: host.bytes + 2_000_000,
  };
  const group = {
    ...host, features: [...host.features, 'im-group'], bytes: im.bytes + 600_000,
  };
  const p2p = { ...group, features: [...group.features, 'p2p'], bytes: group.bytes + 800_000 };
  const iroh = { ...p2p, features: [...p2p.features, 'p2p-iroh'], bytes: p2p.bytes + 3_000_000 };
  f.measurements['android-im'] = im;
  f.measurements['android-im-group'] = group;
  f.measurements['android-p2p'] = p2p;
  f.measurements['android-p2p-iroh'] = iroh;
  const result = f.run();
  assert.equal(result.status, 0, result.stderr || result.stdout);
  assert.deepEqual(result.report().featureDeltas.map(delta => [delta.feature, delta.baselineBytes, delta.measuredDeltaBytes]), [
    ['im', host.bytes, 2_000_000],
    ['im-group', im.bytes, 600_000],
    ['p2p', group.bytes, 800_000],
    ['p2p-iroh', p2p.bytes, 3_000_000],
  ]);
});

test('a combined size within the old estimate can still exceed the separate IM limits', t => {
  const f = fixture(t);
  const host = Object.assign(f.measurements.android, androidBuild);
  f.measurements['android-im'] = {
    ...host, features: [...host.features, 'im'], bytes: host.bytes + 2_500_000,
  };
  f.measurements['android-im-group'] = {
    ...host, features: [...host.features, 'im-group'], bytes: host.bytes + 2_600_000,
  };
  const result = f.run();
  assert.equal(result.status, 1, result.stderr || result.stdout);
  const { artifacts, featureDeltas } = result.report();
  assert.ok(artifacts.every(artifact => artifact.passed));
  assert.deepEqual(featureDeltas.map(delta => [delta.feature, delta.estimateBytes, delta.maximumDeltaBytes, delta.passed]), [
    ['im', 2_000_000, 2_400_000, false],
    ['im-group', 600_000, 720_000, false],
  ]);
});

test('a group build cannot substitute for the missing IM-only prerequisite report', t => {
  const f = fixture(t);
  const host = Object.assign(f.measurements.android, androidBuild);
  f.measurements['android-im-group'] = {
    ...host, features: [...host.features, 'im-group'], bytes: host.bytes + 2_600_000,
  };
  const result = f.run();
  assert.equal(result.status, 1, result.stderr || result.stdout);
  const group = result.report().featureDeltas.find(delta => delta.feature === 'im-group');
  assert.equal(group.measuredDeltaBytes, null);
  assert.equal(group.passed, false);
});

test('an Iroh variant cannot substitute for a missing P2P prerequisite report', t => {
  const f = fixture(t);
  const host = Object.assign(f.measurements.android, androidBuild);
  f.measurements['android-p2p'] = null;
  f.measurements['android-p2p-iroh'] = {
    ...host, features: [...host.features, 'im-group', 'p2p', 'p2p-iroh'], bytes: host.bytes + 3_000_000,
  };
  const result = f.run();
  assert.equal(result.status, 1, result.stderr || result.stdout);
  const { featureDeltas, problems } = result.report();
  assert.equal(featureDeltas[1].feature, 'p2p-iroh');
  assert.equal(featureDeltas[1].measuredDeltaBytes, null);
  assert.equal(featureDeltas[1].passed, false);
  assert.ok(problems.includes('Android p2p report could not be read (ENOENT)'));
});
