import { test } from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempSync, mkdirSync, writeFileSync, readFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { run, scan, compare, readLock } from './lock.mjs';

function repo() {
  const root = mkdtempSync(join(tmpdir(), 'mp-lock-'));
  const mk = (set, dir, files) => {
    mkdirSync(join(root, 'db', 'migrations', set, dir), { recursive: true });
    for (const [f, body] of Object.entries(files)) writeFileSync(join(root, 'db', 'migrations', set, dir, f), body);
  };
  mk('core', '2026-10-30-000000_0000_a', { 'up.sql': 'create', 'down.sql': 'drop' });
  mk('im', '2026-10-30-000100_0100_b', { 'up.sql': 'create b' });
  return { root, mk };
}

test('add locks every file and lists migrations without down.sql as irreversible', () => {
  const { root } = repo();
  assert.equal(run('add', root).code, 0);
  const lock = readLock(root);
  assert.deepEqual(Object.keys(lock.files), [
    'core/2026-10-30-000000_0000_a/down.sql', 'core/2026-10-30-000000_0000_a/up.sql', 'im/2026-10-30-000100_0100_b/up.sql']);
  assert.deepEqual(lock.irreversible, ['im/2026-10-30-000100_0100_b']);
  assert.equal(run('check', root).code, 0);
  rmSync(root, { recursive: true });
});

test('check reports Unlocked, Changed and Missing; add refuses Changed', () => {
  const { root, mk } = repo();
  run('add', root);
  mk('core', '2026-10-30-000001_0001_c', { 'up.sql': 'new', 'down.sql': 'x' });
  assert.deepEqual(run('check', root).lines.filter((l) => l.startsWith('Unlocked')), [
    'Unlocked: core/2026-10-30-000001_0001_c/up.sql', 'Unlocked: core/2026-10-30-000001_0001_c/down.sql']);
  writeFileSync(join(root, 'db/migrations/core/2026-10-30-000000_0000_a/up.sql'), 'create!');
  const r = run('add', root);
  assert.equal(r.code, 1);
  assert.ok(r.lines.includes('Changed: core/2026-10-30-000000_0000_a/up.sql'));
  rmSync(join(root, 'db/migrations/im'), { recursive: true });
  assert.ok(compare(scan(root), readLock(root)).some((d) => d.kind === 'Missing' && d.name === 'im/2026-10-30-000100_0100_b/up.sql'));
  rmSync(root, { recursive: true });
});

test('the lock protects optional transaction metadata for new migrations and rejects grafting it onto a locked migration', (t) => {
  const { root, mk } = repo();
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const current = '2026-10-30-000001_0001_index';
  mk('core', current, {
    'up.sql': 'CREATE INDEX CONCURRENTLY test_idx ON test_table (id);',
    'down.sql': 'DROP INDEX CONCURRENTLY test_idx;',
    'metadata.toml': 'run_in_transaction = false\n',
  });
  const key = `core/${current}/metadata.toml`;
  assert.ok(run('check', root).lines.includes(`Unlocked: ${key}`));
  assert.equal(run('add', root).code, 0);
  assert.match(readLock(root).files[key], /^[0-9a-f]{64}$/);
  assert.equal(run('check', root).code, 0);

  const metadata = join(root, 'db/migrations', key);
  writeFileSync(metadata, 'run_in_transaction = true\n');
  assert.ok(run('add', root).lines.includes(`Changed: ${key}`));
  rmSync(metadata);
  assert.ok(run('check', root).lines.includes(`Missing: ${key}`));
  writeFileSync(metadata, 'run_in_transaction = false\n');

  const historicalKey = 'core/2026-10-30-000000_0000_a/metadata.toml';
  writeFileSync(join(root, 'db/migrations', historicalKey), 'run_in_transaction = false\n');
  assert.equal(run('add', root).code, 1);
  assert.equal(readLock(root).files[historicalKey], undefined);
});

test('the repository lock matches db/migrations', () => {
  const root = join(dirname(fileURLToPath(import.meta.url)), '..', '..');
  assert.deepEqual(run('check', root).code, 0, run('check', root).lines.join('\n'));
  // ADR-0007: every current migration has a down.sql; the list still exists and is checked by `check`.
  assert.ok(Array.isArray(JSON.parse(readFileSync(join(root, 'db', 'migrations.lock.json'), 'utf8')).irreversible));
});
