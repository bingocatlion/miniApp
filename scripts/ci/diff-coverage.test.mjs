import { test } from 'node:test';
import assert from 'node:assert/strict';
import { parseLcov, addedLines, diffCoverage } from './diff-coverage.mjs';

const diff = ['diff --git a/src/a.rs b/src/a.rs', '--- a/src/a.rs', '+++ b/src/a.rs', '@@ -0,0 +1,10 @@'].join('\n');
const lcov = (coveredUpTo) => ['SF:src/a.rs', ...Array.from({ length: 10 }, (_, i) => `DA:${i + 1},${i + 1 <= coveredUpTo ? 1 : 0}`), 'end_of_record'].join('\n');

test('should_fail_and_list_lines_when_10_new_lines_are_half_covered', () => {
  const r = diffCoverage(parseLcov(lcov(5)), addedLines(diff));
  assert.equal(r.pct, 50);
  assert.deepEqual(r.missed, ['src/a.rs:6', 'src/a.rs:7', 'src/a.rs:8', 'src/a.rs:9', 'src/a.rs:10']);
});

test('should_pass_when_all_new_lines_are_covered', () => {
  assert.equal(diffCoverage(parseLcov(lcov(10)), addedLines(diff)).pct, 100);
});

test('should_ignore_non_executable_added_lines', () => {
  const sparse = ['SF:src/a.rs', 'DA:2,1', 'end_of_record'].join('\n');
  const r = diffCoverage(parseLcov(sparse), addedLines(diff));
  assert.deepEqual([r.total, r.covered], [1, 1]);
});
