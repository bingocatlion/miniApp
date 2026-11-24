import { test } from 'node:test';
import assert from 'node:assert/strict';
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
