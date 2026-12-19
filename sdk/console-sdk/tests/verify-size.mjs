import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { randomBytes } from 'node:crypto';
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';

const checker = fileURLToPath(new URL('../check-size.mjs', import.meta.url));

/** Creates a release layout and invokes the same package entry check as CI. */
function releaseFixture(t) {
  const directory = mkdtempSync(join(tmpdir(), 'mp-console-ts-budget-'));
  t.after(() => rmSync(directory, { recursive: true, force: true }));
  mkdirSync(join(directory, 'dist'));
  writeFileSync(join(directory, 'package.json'), JSON.stringify({
    type: 'module', exports: { '.': { import: './dist/main.js' }, './tenant': { import: './dist/tenant.js' } }
  }));
  writeFileSync(join(directory, 'dist/main.js'), 'export const version = 1;');
  writeFileSync(join(directory, 'dist/tenant.js'), 'export { policy } from "./data.js";');
  const json = join(directory, 'report.json');
  const summary = join(directory, 'summary.md');
  return {
    writePolicy: value => writeFileSync(join(directory, 'dist/data.js'), `export const policy = ${JSON.stringify(value)};`),
    run: () => spawnSync(process.execPath, [checker, '--package', directory, '--report', json], {
      encoding: 'utf8', env: { ...process.env, GITHUB_STEP_SUMMARY: summary }
    }),
    report: () => JSON.parse(readFileSync(json, 'utf8')),
    summary: () => readFileSync(summary, 'utf8')
  };
}

test('the entry bundle budget counts its imported code and fails with a report', t => {
  const fixture = releaseFixture(t);
  fixture.writePolicy(randomBytes(90_000).toString('base64'));
  const result = fixture.run();
  assert.equal(result.status, 1, result.stderr);
  assert.doesNotMatch(result.stderr, /not implemented/);
  const report = fixture.report();
  assert.equal(report.passed, false);
  assert.deepEqual(report.entries.map(({ entry, passed }) => [entry, passed]), [['.', true], ['./tenant', false]]);
  assert.equal(report.entries[1].limitBytes, 60_000);
  assert.ok(report.entries[1].gzipBytes > 60_000);
  assert.match(fixture.summary(), /\| \.\/tenant \|.*\| FAIL \|/);
});

test('all entries below the budget pass and are included in the report', t => {
  const fixture = releaseFixture(t);
  fixture.writePolicy('fixture');
  const result = fixture.run();
  assert.equal(result.status, 0, result.stderr || result.stdout);
  const report = fixture.report();
  assert.equal(report.passed, true);
  assert.deepEqual(report.entries.map(({ entry, passed }) => [entry, passed]), [['.', true], ['./tenant', true]]);
  assert.match(fixture.summary(), /\| \.\/tenant \|.*\| PASS \|/);
});

test('missing transitive build artifacts fail and retain the size report', t => {
  const fixture = releaseFixture(t);
  const result = fixture.run();
  assert.equal(result.status, 1, result.stderr || result.stdout);
  const report = fixture.report();
  assert.equal(report.passed, false);
  assert.match(report.entries[1].error, /Could not resolve.*data\.js/);
  assert.equal(report.entries[1].gzipBytes, null);
});
