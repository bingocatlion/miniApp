import { test } from 'node:test';
import assert from 'node:assert/strict';
import { execFileSync, spawnSync } from 'node:child_process';
import { mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { changedSince, checkSql, stripSql } from './expand-only.mjs';

const HERE = dirname(fileURLToPath(import.meta.url));
const fixture = (n) => readFileSync(join(HERE, 'fixtures', 'expand-only', n, 'up.sql'), 'utf8');

test('a plain migration with DROP COLUMN fails and names the statement', () => {
  const v = checkSql(fixture('drop-column'));
  assert.equal(v.length, 1);
  assert.equal(v[0].rule, 'DROP');
  assert.match(v[0].statement, /DROP COLUMN notify_channels/);
});

test('a migration whose first line is -- contract passes', () => {
  assert.deepEqual(checkSql(fixture('contract')), []);
});

test('expand statements pass; DROP inside a function body is not a statement', () => {
  assert.deepEqual(checkSql(fixture('expand')), []);
});

test('rename, type change, SET NOT NULL, NOT NULL column without default and blocking index are refused', () => {
  const rules = (sql) => checkSql(sql).map((v) => v.rule);
  assert.deepEqual(rules('ALTER TABLE a RENAME COLUMN b TO c;'), ['RENAME']);
  assert.deepEqual(rules('ALTER TABLE a ALTER COLUMN b TYPE bigint;'), ['ALTER ... TYPE']);
  assert.deepEqual(rules('ALTER TABLE a ALTER COLUMN b SET NOT NULL;'), ['SET NOT NULL']);
  assert.deepEqual(rules('ALTER TABLE a ADD COLUMN b int NOT NULL;'), ['ADD COLUMN NOT NULL without DEFAULT']);
  assert.deepEqual(rules('CREATE INDEX ix ON a (b);'), ['CREATE INDEX without CONCURRENTLY on an existing table']);
  assert.deepEqual(rules('DROP TABLE a;'), ['DROP']);
  assert.deepEqual(rules('ALTER TABLE a ADD CONSTRAINT c CHECK (b > 0);'), ['ADD CONSTRAINT CHECK without NOT VALID on an existing table']);
});

test('comments and strings are blanked before matching', () => {
  assert.doesNotMatch(stripSql("-- DROP TABLE x\nSELECT 'DROP TABLE y';"), /DROP/);
  assert.deepEqual(checkSql("COMMENT ON TABLE a IS 'do not DROP';"), []);
});

/** Exercises the same file-based checks that run in the migration workflow. */
function migration(t, sql) {
  const root = mkdtempSync(join(tmpdir(), 'mp-expand-'));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const write = (file, body) => writeFileSync(join(root, file), body);
  write('up.sql', sql);
  const check = () => spawnSync(process.execPath, [join(HERE, 'expand-only.mjs'), join(root, 'up.sql')], { encoding: 'utf8' });
  return { write, check };
}

test('the gate requires transaction opt-out for a concurrent index', (t) => {
  const { write, check } = migration(t, 'CREATE INDEX CONCURRENTLY idx ON existing_table (id);');
  const missing = check();
  assert.equal(missing.status, 1, missing.stderr || missing.stdout);
  assert.match(missing.stderr, /metadata\.toml.*run_in_transaction = false/);

  write('metadata.toml', 'run_in_transaction = true\n');
  assert.equal(check().status, 1);
  write('metadata.toml', '# Executed outside a transaction\nrun_in_transaction = false # PostgreSQL requires this\n');
  const accepted = check();
  assert.equal(accepted.status, 0, accepted.stderr);
});

test('the gate requires each concurrent index operation to be the only statement in its file', (t) => {
  const { write, check } = migration(t, 'CREATE UNIQUE INDEX CONCURRENTLY "idx;probe" ON existing_table (id);');
  write('metadata.toml', 'run_in_transaction = false\n');
  assert.equal(check().status, 0);
  write('up.sql', 'CREATE UNIQUE INDEX CONCURRENTLY idx ON existing_table (id); SELECT 1;');
  const up = check();
  assert.equal(up.status, 1, up.stderr || up.stdout);
  assert.match(up.stderr, /up\.sql: concurrent index operation must be the only SQL statement/);

  write('up.sql', 'CREATE INDEX CONCURRENTLY idx ON existing_table (id);');
  write('down.sql', 'DROP INDEX CONCURRENTLY idx; SELECT 1;');
  const down = check();
  assert.equal(down.status, 1, down.stderr || down.stdout);
  assert.match(down.stderr, /down\.sql: concurrent index operation must be the only SQL statement/);

  write('down.sql', 'DROP INDEX CONCURRENTLY idx;');
  const accepted = check();
  assert.equal(accepted.status, 0, accepted.stderr);
});

test('the gate rejects ambiguous transaction metadata before running migrations', (t) => {
  const { write, check } = migration(t, 'CREATE TABLE new_table (id bigint);');
  for (const metadata of ['# Transaction mode omitted\n', 'run_in_transaction = false\nrun_in_transaction = true\n', 'run_in_transaction =\u00a0false\n']) {
    write('metadata.toml', metadata);
    const failed = check();
    assert.equal(failed.status, 1, failed.stderr || failed.stdout);
    assert.match(failed.stderr, /metadata\.toml: expected a single run_in_transaction/);
  }
  write('metadata.toml', '  run_in_transaction = true # Retain the default\r\n');
  assert.equal(check().status, 0);
});

test('the base diff checks a migration when its transaction metadata is removed', (t) => {
  const root = mkdtempSync(join(tmpdir(), 'mp-expand-diff-'));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const dir = join(root, 'db', 'migrations', 'im', '2026-01-01-000001_0001_index');
  mkdirSync(dir, { recursive: true });
  writeFileSync(join(dir, 'up.sql'), 'CREATE INDEX CONCURRENTLY idx ON existing_table (id);');
  writeFileSync(join(dir, 'metadata.toml'), 'run_in_transaction = false\n');
  const git = (...args) => execFileSync('git', ['-c', 'user.name=Test', '-c', 'user.email=test@example.invalid', '-c', 'commit.gpgsign=false', ...args], { cwd: root });
  git('init', '--quiet');
  git('add', 'db');
  git('commit', '--quiet', '-m', 'fixture');
  rmSync(join(dir, 'metadata.toml'));
  assert.deepEqual(changedSince('HEAD', root), [join(dir, 'up.sql')]);
});

test('every core baseline migration is expand-only', () => {
  const base = join(HERE, '..', '..', 'db', 'migrations', 'core');
  for (const d of readdirSync(base)) {
    assert.deepEqual(checkSql(readFileSync(join(base, d, 'up.sql'), 'utf8')), [], d);
  }
});
