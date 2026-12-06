#!/usr/bin/env node
// Migration hash lock (f2 task 6.8, ops/cicd-and-migrations.md §6.2): db/migrations.lock.json records the sha256 of
// each up.sql, down.sql and optional metadata.toml and lists as `irreversible` every migration without down.sql.
// mp-migrations embeds the same files and refuses to run on Changed / Unlocked / Missing (lock.rs, CT-28).
//
//   node scripts/migrate/lock.mjs add     # lock new files; refuses when an already locked file changed
//   node scripts/migrate/lock.mjs check   # exit 1 on Changed / Unlocked / Missing or a stale irreversible list
//   [--root <dir>]                        # repository root (default: this checkout)
import { createHash } from 'node:crypto';
import { existsSync, readdirSync, readFileSync, statSync, writeFileSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

export const SETS = ['core', 'im'];
const COMMENT = 'sha256 of up.sql, down.sql and optional metadata.toml under db/migrations/{core,im}/<dir> (diesel_migrations; diesel records versions in '
  + '__diesel_schema_migrations, this lock adds the content-hash gate). Written only by `node scripts/migrate/lock.mjs add`. '
  + 'A locked file is never edited: changes ship as a new migration directory. irreversible = migrations without down.sql.';

const sha256 = (buf) => createHash('sha256').update(buf).digest('hex');

/** Scans `<root>/db/migrations/{core,im}` → { files: {"<set>/<dir>/<file>": sha}, irreversible: ["<set>/<dir>"] }. */
export function scan(root) {
  const files = {};
  const irreversible = [];
  for (const set of SETS) {
    const base = join(root, 'db', 'migrations', set);
    if (!existsSync(base)) continue;
    for (const dir of readdirSync(base).sort()) {
      if (!statSync(join(base, dir)).isDirectory()) continue;
      for (const f of ['up.sql', 'down.sql', 'metadata.toml']) {
        const p = join(base, dir, f);
        if (existsSync(p)) files[`${set}/${dir}/${f}`] = sha256(readFileSync(p));
      }
      if (!existsSync(join(base, dir, 'down.sql'))) irreversible.push(`${set}/${dir}`);
    }
  }
  return { files, irreversible };
}

/** Compares the scanned tree with a lock: [{kind: Changed|Unlocked|Missing|Irreversible, name}]. */
export function compare(current, lock) {
  const out = [];
  const locked = lock.files ?? {};
  for (const [name, sha] of Object.entries(current.files)) {
    if (!(name in locked)) out.push({ kind: 'Unlocked', name });
    else if (locked[name] !== sha) out.push({ kind: 'Changed', name });
  }
  for (const name of Object.keys(locked)) if (!(name in current.files)) out.push({ kind: 'Missing', name });
  const want = JSON.stringify([...current.irreversible].sort());
  if (JSON.stringify([...(lock.irreversible ?? [])].sort()) !== want) out.push({ kind: 'Irreversible', name: want });
  return out;
}

/** Lock content for `current`, keeping previous hashes (callers refuse Changed / Missing before writing). */
export function render(current) {
  const files = Object.fromEntries(Object.entries(current.files).sort(([a], [b]) => (a < b ? -1 : 1)));
  return `${JSON.stringify({ $comment: COMMENT, irreversible: [...current.irreversible].sort(), files }, null, 2)}\n`;
}

export function readLock(root) {
  const p = join(root, 'db', 'migrations.lock.json');
  return existsSync(p) ? JSON.parse(readFileSync(p, 'utf8')) : { files: {}, irreversible: [] };
}

/** Runs a command; returns { code, lines }. */
export function run(cmd, root) {
  const current = scan(root);
  const lock = readLock(root);
  const diff = compare(current, lock);
  if (cmd === 'check') {
    return diff.length
      ? { code: 1, lines: diff.map((d) => `${d.kind}: ${d.name}`) }
      : { code: 0, lines: [`lock ok: ${Object.keys(current.files).length} files`] };
  }
  if (cmd === 'add') {
    const refused = diff.filter(({ kind, name }) => kind === 'Changed' || kind === 'Missing'
      || (kind === 'Unlocked' && name.endsWith('/metadata.toml')
        && Object.hasOwn(lock.files ?? {}, `${dirname(name)}/up.sql`)));
    if (refused.length) {
      return { code: 1, lines: [...refused.map((d) => `${d.kind}: ${d.name}`), 'refused: a locked migration is never edited or removed; add a new migration directory'] };
    }
    const added = diff.filter((d) => d.kind === 'Unlocked').map((d) => `locked: ${d.name}`);
    writeFileSync(join(root, 'db', 'migrations.lock.json'), render(current));
    return { code: 0, lines: added.length ? added : ['lock unchanged'] };
  }
  return { code: 2, lines: ['usage: node scripts/migrate/lock.mjs <add|check> [--root <dir>]'] };
}

if (import.meta.url === `file://${process.argv[1]}`) {
  const args = process.argv.slice(2);
  const i = args.indexOf('--root');
  const root = i >= 0 ? resolve(args[i + 1]) : resolve(dirname(fileURLToPath(import.meta.url)), '..', '..');
  const { code, lines } = run(args[0], root);
  for (const l of lines) (code ? console.error : console.log)(l);
  process.exit(code);
}
