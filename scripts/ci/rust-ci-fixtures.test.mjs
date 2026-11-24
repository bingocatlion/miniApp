import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';

const source = readFileSync(new URL('../../.github/workflows/rust.yml', import.meta.url), 'utf8');

function job(name) {
  const section = source.split(`\n  ${name}:\n`)[1]?.split(/\n {2}[a-z][a-z0-9-]+:\n/)[0];
  assert.ok(section, `rust.yml must define ${name}`);
  return section;
}

test('workspace tests and coverage provision the required test services', () => {
  assert.match(job('test-default'), /scripts\/migrate\/test-env\.sh run -- scripts\/test\/run-cargo-test-strict\.sh/);
  assert.match(job('coverage'), /scripts\/migrate\/test-env\.sh run -- cargo llvm-cov --workspace/);
});
