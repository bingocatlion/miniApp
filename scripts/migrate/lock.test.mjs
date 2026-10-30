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

test('the repository lock matches db/migrations', () => {
  const root = join(dirname(fileURLToPath(import.meta.url)), '..', '..');
  assert.deepEqual(run('check', root).code, 0, run('check', root).lines.join('\n'));
  // ADR-0007: every current migration has a down.sql; the list still exists and is checked by `check`.
  assert.ok(Array.isArray(JSON.parse(readFileSync(join(root, 'db', 'migrations.lock.json'), 'utf8')).irreversible));
});
