#!/usr/bin/env node
// expand-only check (f2 task 6.12, ops/cicd-and-migrations.md §6.2): a migration of the current release may only
// expand the schema — CREATE, ADD COLUMN (nullable or with a default), CREATE INDEX CONCURRENTLY (plain CREATE INDEX
// only on a table created in the same file), CHECK ... NOT VALID + VALIDATE. DROP, RENAME, ALTER ... TYPE,
// SET NOT NULL and ADD COLUMN ... NOT NULL without DEFAULT are refused, unless the file's first line is
// `-- contract` (a contract migration ships alone, in the train after the code stopped using the object).
//
//   node scripts/migrate/expand-only.mjs <path/to/up.sql>...       # check the given files
//   node scripts/migrate/expand-only.mjs --base <git ref>          # check migration directories changed since <ref>
//
// Statements are found with regexes after comments, string literals and dollar-quoted bodies are blanked. When an
// npm `libpg-query` (pg_query) module is resolvable it is used as well (syntax + AST statement kinds); it is optional
// and not a dependency of this repository.
import { execFileSync } from 'node:child_process';
import { existsSync, readFileSync } from 'node:fs';
import { dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { runsInTransaction } from './transaction-mode.mjs';

const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), '..', '..');

/** Blanks comments, strings and dollar-quoted bodies, optionally masking quoted identifiers too. */
export function stripSql(sql, maskIdentifiers = false) {
  let out = '';
  let i = 0;
  while (i < sql.length) {
    const rest = sql.slice(i);
    if (rest.startsWith('--')) {
      const e = sql.indexOf('\n', i);
      i = e < 0 ? sql.length : e;
      continue;
    }
    if (rest.startsWith('/*')) {
      const e = sql.indexOf('*/', i + 2);
      i = e < 0 ? sql.length : e + 2;
      out += ' ';
      continue;
    }
    const dollar = rest.match(/^\$([A-Za-z_][A-Za-z0-9_]*)?\$/);
    if (dollar) {
      const tag = dollar[0];
      const e = sql.indexOf(tag, i + tag.length);
      i = e < 0 ? sql.length : e + tag.length;
      out += " '' ";
      continue;
    }
    if (sql[i] === "'") {
      let j = i + 1;
      while (j < sql.length && !(sql[j] === "'" && sql[j + 1] !== "'")) j += sql[j] === "'" ? 2 : 1;
      i = j + 1;
      out += " '' ";
      continue;
    }
    if (sql[i] === '"') {
      let j = i + 1;
      while (j < sql.length && !(sql[j] === '"' && sql[j + 1] !== '"')) j += sql[j] === '"' ? 2 : 1;
      out += maskIdentifiers ? ' identifier ' : sql.slice(i, j + 1);
      i = j + 1;
      continue;
    }
    out += sql[i];
    i += 1;
  }
  return out;
}

/** Checks the transaction mode and batch shape for concurrent index SQL in one direction. */
function checkConcurrentIndex(sql, transactional) {
  const statements = stripSql(sql, true).split(';').map((st) => st.trim()).filter(Boolean);
  const statement = statements.find((st) => /^(?:CREATE\s+(?:UNIQUE\s+)?INDEX|DROP\s+INDEX)\s+CONCURRENTLY\b/i.test(st));
  if (!statement) return [];
  if (transactional) {
    return [{ statement, rule: 'concurrent index requires metadata.toml with run_in_transaction = false' }];
  }
  return statements.length === 1 ? []
    : [{ statement, rule: 'concurrent index operation must be the only SQL statement' }];
}

const RULES = [
  [/\bDROP\s+(TABLE|COLUMN|SCHEMA|INDEX|VIEW|MATERIALIZED\s+VIEW|SEQUENCE|TYPE|DOMAIN|FUNCTION|PROCEDURE|TRIGGER|POLICY|EXTENSION|CONSTRAINT|DEFAULT|NOT\s+NULL)\b/i, 'DROP'],
  [/\bALTER\s+TABLE\b[^;]*\bDROP\b/i, 'DROP'],
  [/\bRENAME\b/i, 'RENAME'],
  [/\bALTER\s+COLUMN\s+\S+\s+(SET\s+DATA\s+)?TYPE\b/i, 'ALTER ... TYPE'],
  [/\bALTER\s+TYPE\b/i, 'ALTER TYPE'],
  [/\bSET\s+NOT\s+NULL\b/i, 'SET NOT NULL'],
  [/\bTRUNCATE\b/i, 'TRUNCATE'],
];

/** Tables created in this file (`schema.table` or bare name, lower case). */
function createdTables(stmts) {
  const s = new Set();
  for (const st of stmts) {
    const m = st.match(/^\s*CREATE\s+(?:UNLOGGED\s+)?TABLE\s+(?:IF\s+NOT\s+EXISTS\s+)?([A-Za-z0-9_."]+)/i);
    if (m) s.add(m[1].replaceAll('"', '').toLowerCase());
  }
  return s;
}

/** Violations of one migration: [{statement, rule}]. */
export function checkSql(sql) {
  const firstLine = sql.split('\n', 1)[0].trim();
  if (/^--\s*contract\b/i.test(firstLine)) return [];
  const stmts = stripSql(sql).split(';').map((s) => s.replace(/\s+/g, ' ').trim()).filter(Boolean);
  const created = createdTables(stmts);
  const out = [];
  for (const st of stmts) {
    for (const [re, rule] of RULES) {
      if (re.test(st)) {
        out.push({ statement: st, rule });
        break;
      }
    }
    const idx = st.match(/^CREATE\s+(?:UNIQUE\s+)?INDEX\s+(CONCURRENTLY\s+)?(?:IF\s+NOT\s+EXISTS\s+)?\S*\s*ON\s+(?:ONLY\s+)?([A-Za-z0-9_."]+)/i);
    if (idx && !idx[1] && !created.has(idx[2].replaceAll('"', '').toLowerCase())) {
      out.push({ statement: st, rule: 'CREATE INDEX without CONCURRENTLY on an existing table' });
    }
    if (/\bADD\s+COLUMN\b/i.test(st) && /\bNOT\s+NULL\b/i.test(st) && !/\bDEFAULT\b/i.test(st)) {
      out.push({ statement: st, rule: 'ADD COLUMN NOT NULL without DEFAULT' });
    }
    const alter = st.match(/^ALTER\s+TABLE\s+(?:ONLY\s+)?(?:IF\s+EXISTS\s+)?([A-Za-z0-9_."]+)/i);
    if (alter && /\bADD\s+CONSTRAINT\b[^;]*\bCHECK\b/i.test(st) && !/\bNOT\s+VALID\b/i.test(st)
        && !created.has(alter[1].replaceAll('"', '').toLowerCase())) {
      out.push({ statement: st, rule: 'ADD CONSTRAINT CHECK without NOT VALID on an existing table' });
    }
  }
  return out;
}

/** Optional pg_query pass: returns [{statement, rule}] or null when no parser module is available. */
export async function checkWithPgQuery(sql) {
  let mod;
  try {
    mod = await import('libpg-query');
  } catch {
    return null;
  }
  const firstLine = sql.split('\n', 1)[0].trim();
  if (/^--\s*contract\b/i.test(firstLine)) return [];
  const parse = mod.parse ?? mod.default?.parse;
  const tree = await parse(sql);
  const out = [];
  for (const { stmt } of tree.stmts ?? []) {
    const kind = Object.keys(stmt)[0];
    if (kind === 'DropStmt' || kind === 'RenameStmt' || kind === 'TruncateStmt') out.push({ statement: kind, rule: kind });
    if (kind === 'AlterTableStmt') {
      for (const c of stmt.AlterTableStmt.cmds ?? []) {
        const sub = c.AlterTableCmd?.subtype;
        if (['AT_DropColumn', 'AT_AlterColumnType', 'AT_SetNotNull', 'AT_DropConstraint'].includes(sub)) {
          out.push({ statement: kind, rule: sub });
        }
      }
    }
  }
  return out;
}

/** Selects the up.sql for each changed migration, including changes to rollback SQL and Diesel metadata. */
export function changedSince(base, root = ROOT) {
  const out = execFileSync('git', ['diff', '-z', '--name-only', '--no-renames', '--diff-filter=AMDT', base, '--', 'db/migrations'], { cwd: root, encoding: 'utf8' });
  const untracked = execFileSync('git', ['ls-files', '-z', '--others', '--exclude-standard', '--', 'db/migrations'], { cwd: root, encoding: 'utf8' });
  const files = `${out}${untracked}`.split('\0')
    .filter((f) => /\/(?:up\.sql|down\.sql|metadata\.toml)$/.test(f))
    .map((f) => resolve(root, dirname(f), 'up.sql'));
  return [...new Set(files)].sort().filter(existsSync);
}

async function main(argv) {
  const i = argv.indexOf('--base');
  const files = i >= 0 ? changedSince(argv[i + 1]) : argv.map((f) => resolve(f));
  if (!files.length) {
    console.error('usage: node scripts/migrate/expand-only.mjs <up.sql>... | --base <git ref>');
    return i >= 0 ? 0 : 2;
  }
  let bad = 0;
  let parser = 'regex';
  for (const f of files) {
    const sql = readFileSync(f, 'utf8');
    const found = checkSql(sql);
    let transactional;
    try {
      transactional = runsInTransaction(f);
    } catch (error) {
      console.error(error.message);
      bad++;
      continue;
    }
    found.push(...checkConcurrentIndex(sql, transactional));
    const down = resolve(dirname(f), 'down.sql');
    if (existsSync(down)) {
      for (const v of checkConcurrentIndex(readFileSync(down, 'utf8'), transactional)) {
        console.error(`${down}: ${v.rule}: ${v.statement.slice(0, 160)}`);
        bad++;
      }
    }
    const ast = await checkWithPgQuery(sql).catch((e) => [{ statement: String(e.message ?? e), rule: 'pg_query parse error' }]);
    if (ast) {
      parser = 'regex+pg_query';
      found.push(...ast);
    }
    for (const v of found) console.error(`${f}: ${v.rule}: ${v.statement.slice(0, 160)}`);
    bad += found.length;
  }
  if (bad) {
    console.error(`expand-only: ${bad} violation(s); see docs/detailed-design/ops/cicd-and-migrations.md §6.2`);
    return 1;
  }
  console.log(`expand-only ok (${parser}): ${files.length} file(s)`);
  return 0;
}

if (import.meta.url === `file://${process.argv[1]}`) {
  process.exit(await main(process.argv.slice(2)));
}
