import { test } from 'node:test';
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { mkdtempSync, mkdirSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { ignoreViolations } from './ignore-check.mjs';
import { blockOnHits } from './sdk-static.mjs';

const repo = (files) => {
  const root = mkdtempSync(join(tmpdir(), 'st-'));
  for (const [p, c] of Object.entries(files)) { mkdirSync(join(root, p, '..'), { recursive: true }); writeFileSync(join(root, p), c); }
  return root;
};

test('should_fail_when_ignore_has_no_slow_reason', () => {
  const root = repo({ 'crates/x/tests/a.rs': '#[test]\n#[ignore]\nfn t() {}\n#[ignore = "flaky"]\nfn u() {}\n' });
  assert.equal(ignoreViolations(root).length, 2);
});

test('should_accept_ignore_with_slow_reason', () => {
  const root = repo({ 'crates/x/tests/a.rs': '#[ignore = "slow: 10k connections"]\nfn t() {}\n' });
  assert.deepEqual(ignoreViolations(root), []);
});

const sdkStatic = fileURLToPath(new URL('./sdk-static.mjs', import.meta.url));

test('should_fail_when_sdk_source_contains_block_on', (t) => {
  const root = repo({
    'sdk/core/src/lib.rs': 'fn f() { rt.block_on(fut); }\n',
    'sdk/bindings-ffi/src/file.rs': 'fn g() { futures::executor::block_on(task); }\n',
    'sdk/core/tests/property.rs': 'fn h() { rt.block_on(test_case); }\n',
  });
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const expected = [
    'sdk/bindings-ffi/src/file.rs:1: block_on 禁止出现在 SDK 中',
    'sdk/core/src/lib.rs:1: block_on 禁止出现在 SDK 中',
    'sdk/core/tests/property.rs:1: block_on 禁止出现在 SDK 中',
  ];
  assert.deepEqual(blockOnHits(root).sort(), expected);
  const gate = spawnSync(process.execPath, [sdkStatic], { cwd: root, encoding: 'utf8' });
  assert.ifError(gate.error);
  assert.equal(gate.status, 1);
  assert.deepEqual(gate.stderr.trim().split('\n').sort(), expected);
});

test('should_pass_when_sdk_only_awaits_async_tasks', (t) => {
  const root = repo({
    'sdk/core/src/lib.rs': 'async fn f() { task.await; }\n',
    'sdk/third_party/src/lib.rs': 'fn g() { rt.block_on(task); }\n',
  });
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const gate = spawnSync(process.execPath, [sdkStatic], { cwd: root, encoding: 'utf8' });
  assert.ifError(gate.error);
  assert.equal(gate.status, 0, gate.stderr);
});
