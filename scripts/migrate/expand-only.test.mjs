import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync, readdirSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { checkSql, stripSql } from './expand-only.mjs';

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

test('every core baseline migration is expand-only', () => {
  const base = join(HERE, '..', '..', 'db', 'migrations', 'core');
  for (const d of readdirSync(base)) {
    assert.deepEqual(checkSql(readFileSync(join(base, d, 'up.sql'), 'utf8')), [], d);
  }
});
