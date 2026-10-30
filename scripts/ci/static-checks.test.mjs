import { test } from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempSync, mkdirSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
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

test('should_fail_when_sdk_source_contains_block_on', () => {
  const root = repo({ 'sdk/core/src/lib.rs': 'fn f() { rt.block_on(fut); }\n' });
  assert.deepEqual(blockOnHits(root), ['sdk/core/src/lib.rs:1: block_on 禁止出现在 SDK 中']);
});
