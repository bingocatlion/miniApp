import assert from 'node:assert/strict';
import { execFileSync, spawnSync } from 'node:child_process';
import { copyFileSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';

const here = dirname(fileURLToPath(import.meta.url));

/** Prepares a release snapshot and a boundary where tests can observe database calls. */
function snapshotFixture(t) {
  const repo = mkdtempSync(join(tmpdir(), 'mp-reversibility-'));
  t.after(() => rmSync(repo, { recursive: true, force: true }));
  const scripts = join(repo, 'scripts', 'migrate');
  const migration = join(repo, 'db', 'migrations', 'core', '2026-01-01-000001_0001_fixture');
  const bin = join(repo, 'bin');
  for (const directory of [scripts, migration, bin]) mkdirSync(directory, { recursive: true });
  const script = join(scripts, 'reversibility.sh');
  copyFileSync(join(here, 'reversibility.sh'), script);
  copyFileSync(join(here, 'transaction-mode.mjs'), join(scripts, 'transaction-mode.mjs'));
  writeFileSync(join(migration, 'up.sql'), 'CREATE TABLE fixture (id integer);\n');
  writeFileSync(join(migration, 'down.sql'), 'DROP TABLE fixture;\n');
  writeFileSync(join(migration, 'metadata.toml'), 'run_in_transaction = true\n');
  writeFileSync(join(repo, 'db', 'roles.sql'), '-- snapshot roles\n');
  writeFileSync(join(repo, 'db', 'rls.sql'), '-- snapshot RLS\n');
  const git = (...args) => execFileSync('git', [
    '-c', 'user.name=Test', '-c', 'user.email=test@example.invalid', '-c', 'commit.gpgsign=false', ...args,
  ], { cwd: repo });
  git('init', '--quiet');
  git('add', 'db');
  git('commit', '--quiet', '-m', 'previous snapshot');
  const contacted = join(repo, 'postgres-contacted');
  const psql = join(bin, 'psql');
  const env = {
    ...process.env,
    PATH: `${bin}:${process.env.PATH}`,
    DATABASE_URL: 'postgresql://fixture@127.0.0.1:5432/postgres',
    MP_MIGRATION_SET: 'core',
    MP_PREV_RELEASE_REF: 'HEAD',
    MP_REVERSIBILITY_TEST_MARKER: contacted,
  };
  return { repo, migration, script, env, contacted, psql };
}

for (const [file, currentContents] of [
  ['up.sql', 'CREATE TABLE fixture (id bigint);\n'],
  ['down.sql', null],
  ['metadata.toml', 'run_in_transaction = false\n'],
]) {
  test(`rejects drift in snapshot ${file} before opening PostgreSQL`, (t) => {
    // Given: the same migration directory exists in both trees with one differing file.
    const { migration, script, env, contacted, psql } = snapshotFixture(t);
    const changed = join(migration, file);
    if (currentContents === null) rmSync(changed);
    else writeFileSync(changed, currentContents);
    writeFileSync(psql, '#!/bin/sh\ntouch "$MP_REVERSIBILITY_TEST_MARKER"\nexit 88\n', { mode: 0o755 });

    // When: the upgrade validator receives that snapshot and a local database URL.
    const result = spawnSync('bash', [script], { encoding: 'utf8', env });

    // Then: the drift is reported before any database operation.
    assert.equal(result.status, 2, result.stderr);
    assert.ok(result.stderr.includes(`snapshot migration differs: core/2026-01-01-000001_0001_fixture/${file}`), result.stderr);
    assert.equal(existsSync(contacted), false);
  });
}

test('reconstructs release roles and row policies before running new migrations', (t) => {
  // Given: current roles and policies differ from the snapshot, and a new migration is pending.
  const { repo, script, env, contacted, psql } = snapshotFixture(t);
  const next = join(repo, 'db', 'migrations', 'core', '2026-01-02-000002_0002_fixture');
  mkdirSync(next);
  writeFileSync(join(next, 'up.sql'), 'ALTER TABLE fixture ADD COLUMN added integer;\n');
  writeFileSync(join(next, 'down.sql'), 'ALTER TABLE fixture DROP COLUMN added;\n');
  writeFileSync(join(repo, 'db', 'roles.sql'), '-- current roles\n');
  writeFileSync(join(repo, 'db', 'rls.sql'), '-- current RLS\n');
  writeFileSync(join(repo, 'db', 'migrations.lock.json'), '{"irreversible": []}\n');
  writeFileSync(psql, `#!/bin/sh
for arg in "$@"; do
  if [ "$arg" = -f ]; then
    cat >> "$MP_REVERSIBILITY_TEST_MARKER"
    break
  fi
done
`, { mode: 0o755 });

  // When: the validator runs the snapshot upgrade and reversibility chain.
  const result = spawnSync('bash', [script], { encoding: 'utf8', env });

  // Then: the database receives release privileges and policies ahead of any new migration.
  assert.equal(result.status, 0, result.stderr);
  const calls = readFileSync(contacted, 'utf8').split('\n')
    .filter((line) => line && !line.startsWith('SET ROLE '));
  assert.deepEqual(calls.slice(0, 6), [
    'CREATE TABLE fixture (id integer);',
    '-- snapshot roles',
    '-- snapshot RLS',
    'ALTER TABLE fixture ADD COLUMN added integer;',
    '-- current roles',
    '-- current RLS',
  ]);
});
