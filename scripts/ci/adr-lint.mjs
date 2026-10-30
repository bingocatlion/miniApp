#!/usr/bin/env node
// Lints ADR files: NNNN-slug.md naming, front-matter with status and date.
import { readFileSync, readdirSync } from 'node:fs';
import { basename, join } from 'node:path';

export const STATUSES = ['proposed', 'accepted', 'superseded'];

export function parseFrontMatter(text) {
  const m = text.match(/^---\n([\s\S]*?)\n---\n/);
  if (!m) return null;
  const fm = {};
  for (const line of m[1].split('\n')) {
    const kv = line.match(/^([A-Za-z_]+):\s*(.*)$/);
    if (kv) fm[kv[1]] = kv[2].trim();
  }
  return fm;
}

export function lintAdr(file, text) {
  const errors = [];
  const name = basename(file);
  if (!/^\d{4}-[a-z0-9-]+\.md$/.test(name)) errors.push('file name must be NNNN-slug.md');
  const fm = parseFrontMatter(text);
  if (!fm) return [...errors, 'missing front-matter'];
  if (!STATUSES.includes(fm.status)) errors.push(`status must be one of ${STATUSES.join('|')}`);
  if (name !== '0000-template.md' && !/^\d{4}-\d{2}-\d{2}$/.test(fm.date ?? '')) errors.push('date must be YYYY-MM-DD');
  return errors;
}

if (import.meta.url === `file://${process.argv[1]}`) {
  const args = process.argv.slice(2);
  const files = args.length ? args : readdirSync('docs/adr').filter((f) => /^\d{4}-/.test(f)).map((f) => join('docs/adr', f));
  let bad = 0;
  for (const f of files) {
    const errs = lintAdr(f, readFileSync(f, 'utf8'));
    console.log(`${errs.length ? 'FAIL' : 'ok  '} ${f}${errs.length ? ': ' + errs.join('; ') : ''}`);
    bad += errs.length;
  }
  if (bad) process.exit(1);
}
