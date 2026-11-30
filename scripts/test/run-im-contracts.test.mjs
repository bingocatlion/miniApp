import assert from 'node:assert/strict';
import { test } from 'node:test';
import { imContractTargets, summarizeImContracts } from './run-im-contracts.mjs';

test('the complete matrix includes all 25 IM contracts exactly once', () => {
  const native = imContractTargets('native');
  const full = imContractTargets('all');
  assert.equal(native.length, 21);
  assert.equal(full.length, 25);
  assert.equal(new Set(full).size, full.length);
  assert.ok(native.every((name) => full.includes(name)));
  assert.ok(full.includes('updates_scylla_runtime_test'));
  assert.ok(full.includes('device_token_wire2_scylla_contract_test'));
  assert.ok(full.includes('updates_store_parity_contract_test'));
});

test('compatibility runs every remaining F5 authorization and protocol target exactly once', () => {
  const targets = imContractTargets('compatibility');
  assert.deepEqual([...targets].sort(), [
    'authorization_policy_cluster_invalidation_contract_test',
    'authorization_policy_event_nats_two_node_contract_test',
    'authorization_policy_event_outbox_dispatcher_contract_test',
    'authorization_policy_event_outbox_factory_postgres_contract_test',
    'authorization_policy_expiry_dispatcher_contract_test',
    'authorization_policy_repository_postgres_contract_test',
    'authorization_policy_repository_scylla_contract_test',
    'file_v5_protocol_rpc_test',
    'moderation_report_outbox_postgres_nats_two_node_contract_test',
    'protocol_id_allocator_scylla_contract_test',
    'protocol_message_migration_contract_test',
    'protocol_server_scylla_repair_dispatcher_test',
    'rpc_stub_inventory_contract_test',
  ]);
  const base = new Set(imContractTargets('all'));
  assert.ok(targets.every((name) => !base.has(name)));
});

test('only completed, nonempty contract targets count toward the matrix', () => {
  const run = [
    '     Running tests/restart.rs (target/debug/deps/restart)',
    'test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s',
    'test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.02s',
    '     Running tests/empty.rs (target/debug/deps/empty)',
    'test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s',
    '     Running tests/ignored.rs (target/debug/deps/ignored)',
    'test result: ok. 1 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 0.01s',
    '     Running tests/filtered.rs (target/debug/deps/filtered)',
    'test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 1 filtered out; finished in 0.01s',
    '     Running tests/failed.rs (target/debug/deps/failed)',
    'test result: FAILED. 1 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s',
  ].join('\n');
  assert.deepEqual(
    summarizeImContracts(run, ['restart', 'empty', 'ignored', 'filtered', 'failed', 'absent']),
    { passed: 1, unverified: ['empty', 'ignored', 'filtered', 'failed', 'absent'] },
  );
});
