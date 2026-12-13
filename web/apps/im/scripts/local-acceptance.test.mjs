import assert from 'node:assert/strict';
import { test } from 'node:test';
import { execFile } from 'node:child_process';
import { promisify } from 'node:util';
import { fileURLToPath } from 'node:url';
import { acceptanceAccounts, runLocalAcceptance } from './local-acceptance.mjs';

test('should_return_the_failed_space_report_without_starting_any_services_or_browser', async () => {
  // given
  const report = { ok: false, reason: 'insufficient_disk_space', minimumBytes: String(20n * 1024n ** 3n) };
  // when
  const result = await runLocalAcceptance({
    inspectReady: async () => report,
    withRuntime: async () => assert.fail('low storage must not start services'),
    interact: async () => assert.fail('low storage must not open a browser'),
  });
  // then
  assert.deepEqual(result, report);
});

test('should_export_only_test_login_credentials_without_host_keys_or_seed_metadata', () => {
  const receipt = { host_signing_key_hex: 'private-host-key', host_key: 'private-host-ref',
    users: [{ login_id: 'alice@web-im.example.test', password: 'fixture-password', user_ref: 'internal-user-ref', secret: 'excluded' }] };
  assert.deepEqual(acceptanceAccounts(receipt), [{ loginId: 'alice@web-im.example.test', password: 'fixture-password' }]);
});

test('should_keep_the_runtime_alive_until_interaction_finishes_and_then_allow_its_cleanup', async () => {
  // given
  const events = [];
  const context = { webOrigin: 'http://127.0.0.1:4173' };
  let finish;
  const stopped = new Promise((resolve) => { finish = resolve; });
  let entered;
  const ready = new Promise((resolve) => { entered = resolve; });
  const running = runLocalAcceptance({
    inspectReady: async () => ({ ok: true }),
    withRuntime: async (action) => {
      events.push('started');
      try { return await action(context); } finally { events.push('cleaned'); }
    },
    interact: async (value) => { assert.equal(value, context); events.push('ready'); entered(); await stopped; },
  });
  await ready;
  assert.deepEqual(events, ['started', 'ready']);
  // when
  finish();
  // then
  assert.deepEqual(await running, { ok: true });
  assert.deepEqual(events, ['started', 'ready', 'cleaned']);
});

test('should_allow_runtime_cleanup_to_finish_when_interaction_throws', async () => {
  let cleaned = false;
  await assert.rejects(runLocalAcceptance({
    inspectReady: async () => ({ ok: true }),
    withRuntime: async (action) => { try { await action({}); } finally { cleaned = true; } },
    interact: async () => { throw new Error('fixture interaction failed'); },
  }), /fixture interaction failed/);
  assert.equal(cleaned, true);
});

test('should_exit_with_the_shared_json_preflight_report_before_loading_services_when_storage_is_unavailable', async () => {
  await assert.rejects(promisify(execFile)(process.execPath, [fileURLToPath(new URL('./local-acceptance.mjs', import.meta.url))], {
    env: { ...process.env, IM_PREFLIGHT_WORKSPACE: '/missing-web-im-acceptance-workspace' }, timeout: 5000,
  }), (error) => {
    assert.equal(error.code, 1);
    assert.equal(JSON.parse(error.stdout).reason, 'storage_unavailable');
    assert.equal(error.stderr, '');
    return true;
  });
});
