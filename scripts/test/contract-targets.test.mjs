import { test } from 'node:test';
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { selectTargets } from './contract-targets.mjs';

const metadata = {
  packages: [
    {
      name: 'mp-server',
      targets: [
        { name: 'user_repository_postgres_contract_test', kind: ['test'] },
        { name: 'dialog_repository_postgres_contract_test', kind: ['test'], 'required-features': ['im'] },
        { name: 'storage_parity_contract_test', kind: ['test'] },
        { name: 'mp_server', kind: ['lib'] },
      ],
    },
  ],
};

test('default features skip targets that require im', () => {
  assert.deepEqual(selectTargets(metadata, '_postgres_contract_test', []), [
    'user_repository_postgres_contract_test',
  ]);
});

test('enabled features include gated targets', () => {
  assert.deepEqual(selectTargets(metadata, '_postgres_contract_test', ['im']), [
    'dialog_repository_postgres_contract_test',
    'user_repository_postgres_contract_test',
  ]);
});

test('a backend job can select infix targets without selecting gated tests', () => {
  const fixture = {
    packages: [{
      name: 'mp-server',
      targets: [
        { name: 'auth_scylla_contract_test', kind: ['test'], 'required-features': ['scylla-backend'] },
        { name: 'mapping_scylla_test', kind: ['test'], 'required-features': ['scylla-backend', 'im'] },
      ],
    }],
  };
  assert.deepEqual(selectTargets(fixture, '_scylla_', ['scylla-backend'], { contains: true }), [
    'auth_scylla_contract_test',
  ]);
  assert.deepEqual(selectTargets(fixture, '_scylla_', ['scylla-backend', 'im'], { contains: true }), [
    'auth_scylla_contract_test',
    'mapping_scylla_test',
  ]);
});

test('IM adapter test targets require the features used by their test crates', () => {
  const workspace = JSON.parse(execFileSync(
    'cargo',
    ['metadata', '--format-version', '1', '--no-deps'],
    { encoding: 'utf8', cwd: new URL('../../', import.meta.url) },
  ));
  const targets = [
    ['updates_redis_seq_queue_lifecycle_test', 'redis-cache'],
    ['updates_shared_mq_two_node_test', 'mq-nats'],
    ['device_token_endpoint_outbox_postgres_nats_contract_test', 'mq-nats'],
    ['authorization_policy_event_nats_two_node_contract_test', 'mq-nats'],
    ['moderation_report_outbox_postgres_nats_two_node_contract_test', 'mq-nats'],
  ];
  for (const [name, adapter] of targets) {
    assert.deepEqual(selectTargets(workspace, name, ['im']), [], name);
    assert.deepEqual(selectTargets(workspace, name, ['im', adapter]), [name], name);
  }
});
