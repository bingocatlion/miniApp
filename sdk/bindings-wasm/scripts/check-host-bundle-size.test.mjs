import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { randomBytes } from 'node:crypto';
import { mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';

const checker = fileURLToPath(new URL('./check-bundle-size.js', import.meta.url));

test('the host size gate reports and rejects a bundle exceeding 2 MiB gzip', t => {
  const root = mkdtempSync(join(tmpdir(), 'mp-host-wasm-size-'));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  writeFileSync(join(root, 'mp_sdk_wasm_bg.wasm'), randomBytes(2 * 1024 * 1024));
  writeFileSync(join(root, 'mp_sdk_wasm.js'), 'export const fixture = true;');

  const result = spawnSync(process.execPath, [checker, '--host', root], { encoding: 'utf8' });
  assert.ifError(result.error);
  assert.equal(result.status, 1, result.stdout);
  const report = JSON.parse(result.stdout);
  assert.equal(report.limitGzipBytes, 2 * 1024 * 1024);
  assert.ok(report.gzipBytes > report.limitGzipBytes);
  assert.equal(report.passed, false);
});

test('the host size gate requires both delivery files and accepts a bundle within budget', t => {
  const root = mkdtempSync(join(tmpdir(), 'mp-host-wasm-size-'));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  writeFileSync(join(root, 'mp_sdk_wasm_bg.wasm'), Buffer.from('0061736d01000000', 'hex'));
  const check = () => spawnSync(process.execPath, [checker, '--host', root], { encoding: 'utf8' });
  const missing = check();
  assert.ifError(missing.error);
  assert.equal(missing.status, 1);
  assert.equal(JSON.parse(missing.stdout).passed, false);

  writeFileSync(join(root, 'mp_sdk_wasm.js'), 'export const fixture = true;');
  const complete = check();
  assert.ifError(complete.error);
  assert.equal(complete.status, 0, complete.stderr);
  const report = JSON.parse(complete.stdout);
  assert.equal(report.gzipBytes, report.files.reduce((total, file) => total + file.gzipBytes, 0));
  assert.equal(report.passed, true);
});
