import { test } from 'node:test';
import assert from 'node:assert/strict';
import { loadErrorCodes, parseErrorCodes, ErrorCodeError } from './error-codes.mjs';

const doc = loadErrorCodes();
const byCode = Object.fromEntries(doc.codes.map((c) => [c.code, c]));

test('should_include_recent_adr_codes_when_parsing_dictionary', () => {
  assert.equal(byCode[3404].name, 'ManifestTokenInvalid');
  assert.equal(byCode[3419].http, 403);
  assert.equal(byCode[1206].name, 'DeviceLimitExceeded');
});

test('should_mark_sdk_and_host_ranges_reserved', () => {
  assert.deepEqual(doc.reserved.map((r) => [r.from, r.to]), [[9000, 9099], [9100, 9199]]);
});

test('should_have_unique_codes_and_retryable_flags', () => {
  assert.equal(new Set(doc.codes.map((c) => c.code)).size, doc.codes.length);
  assert.equal(byCode[1005].retryable, true);
  assert.equal(byCode[1102].retryable, false);
});

test('should_keep_validation_range_as_range_entry', () => {
  assert.deepEqual(doc.ranges.map((r) => [r.from, r.to, r.i18n_key]), [[2000, 2006, 'validation.*']]);
});

test('should_fail_when_a_code_is_duplicated', () => {
  const md = '| 码 | 名 | HTTP | 可重试 | i18n key | 含义 |\n|---|---|---|---|---|---|\n| 1 | A | 400 | 否 | `a` | x |\n| 1 | B | 400 | 否 | `b` | y |\n';
  assert.throws(() => parseErrorCodes(md), (e) => e instanceof ErrorCodeError && /duplicate error code 1/.test(e.message));
});

test('should_map_oauth_standard_errors', () => {
  assert.ok(doc.oauth_errors.some((o) => o.code === 3411 && o.error === 'invalid_grant'));
});

test('should_read_each_nondefault_retry_class_from_the_dictionary', () => {
  assert.deepEqual(doc.retry_classes, {
    1101: 'R1', 1003: 'R2', 1005: 'R2', 3501: 'R2', 3601: 'R2', 3901: 'R3', 3902: 'R4',
  });
});
