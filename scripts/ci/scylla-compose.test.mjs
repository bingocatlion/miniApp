import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test } from 'node:test';

const composeFile = new URL('../../deploy/local/docker-compose.yml', import.meta.url);
const compose = readFileSync(composeFile, 'utf8');
const init = compose.split('\n  scylla-init:\n')[1].split('\nvolumes:')[0];

// Exercise the initializer shell command with an isolated mount and observable CQL calls.
function runInitializer(migrations, cql) {
  const temporary = mkdtempSync(join(tmpdir(), 'mp-cql-init-'));
  try {
    const mount = join(temporary, 'cql');
    for (const version of migrations) {
      mkdirSync(join(mount, version), { recursive: true });
      writeFileSync(join(mount, version, 'up.scylla.cql'), '');
    }
    writeFileSync(join(temporary, 'cqlsh'), `#!/bin/sh\n${cql}\n`, { mode: 0o700 });
    const [, script] = init.match(/- >-\n([\s\S]+?)\n    environment:/);
    const command = script.replaceAll('$$', '$').replaceAll('/cql/', `${mount}/`);
    return spawnSync('sh', ['-c', command], {
      encoding: 'utf8',
      env: { ...process.env, PATH: `${temporary}:${process.env.PATH}`, SCYLLA_KEYSPACE: 'mp_test' },
    });
  } finally {
    rmSync(temporary, { recursive: true, force: true });
  }
}

test('the local Scylla profile mounts the versioned CQL migrations', () => {
  const [, source] = init.match(/- (\S+):\/cql:ro/);
  const directory = new URL(`${source}/`, composeFile);
  const migrations = readdirSync(directory, { withFileTypes: true })
    .filter(entry => entry.isDirectory())
    .map(entry => new URL(`${entry.name}/up.scylla.cql`, directory));
  assert.ok(migrations.length > 0);
  for (const migration of migrations) {
    assert.ok(readFileSync(migration, 'utf8').trim());
  }
});

test('the Scylla initializer fails before creating a keyspace when migrations are absent', () => {
  const result = runInitializer([], 'printf "unexpected cqlsh\\n"');
  assert.equal(result.status, 1, result.stderr);
  assert.match(result.stderr, /ScyllaDB migration files are missing/);
  assert.equal(result.stdout, '');
});

test('the Scylla initializer applies migrations in version order and propagates CQL errors', () => {
  const result = runInitializer(['0039-later', '0038-first', '0040-last'], `
    case "$3" in
      -e) printf 'create-keyspace\\n';;
      -k) dirname "$6" | xargs basename;;
    esac
    case "$6" in */0039-later/*) exit 7;; esac
  `);
  assert.equal(result.status, 7, result.stderr);
  assert.equal(result.stdout, 'create-keyspace\n0038-first\n0039-later\n');
});
