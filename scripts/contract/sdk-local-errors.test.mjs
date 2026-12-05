import assert from 'node:assert/strict';
import { test } from 'node:test';
import { loadSdkLocalErrors, parseSdkLocalErrors, validateSdkLocalMessages } from './sdk-local-errors.mjs';

test('should_keep_store_conflict_separate_from_the_epoch_fence', () => {
  const { entries } = loadSdkLocalErrors();
  assert.equal(entries.find(entry => entry.code === 9021).retryClass, 'R2');
  assert.equal(entries.find(entry => entry.code === 9022).retryClass, 'R0');
  assert.equal(entries.find(entry => entry.code === 9022).retryable, false);
});

test('should_fail_generation_when_one_of_the_three_messages_is_blank', () => {
  const { entries, messages } = loadSdkLocalErrors();
  messages['sdk.timeout']['ja-JP'] = ' ';
  assert.throws(() => validateSdkLocalMessages(entries, messages), /missing ja-JP translation for sdk\.timeout/);
});

test('should_fail_generation_for_duplicate_codes_or_undeclared_translation_keys', () => {
  const row = '| 9001 | NetworkUnreachable | `sdk.network_unreachable` | 是 / R2 | transport |';
  assert.throws(() => parseSdkLocalErrors(`**SDK 本地错误码\n${row}\n${row}`), /duplicate SDK local error entry/);
  const { entries, messages } = loadSdkLocalErrors();
  messages['sdk.unused'] = {};
  assert.throws(() => validateSdkLocalMessages(entries, messages), /unexpected key sdk\.unused/);
});
