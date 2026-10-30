#!/usr/bin/env node
// Checks that relative Markdown links in the given files resolve to existing paths.
import { readFileSync, existsSync } from 'node:fs';
import { dirname, resolve } from 'node:path';

export function brokenLinks(file) {
  const text = readFileSync(file, 'utf8').replace(/```[\s\S]*?```/g, '');
  const broken = [];
  for (const m of text.matchAll(/\]\(([^)\s]+)\)/g)) {
    const target = m[1];
    if (/^(https?:|mailto:|#)/.test(target)) continue;
    const path = resolve(dirname(file), target.split('#')[0]);
    if (!existsSync(path)) broken.push(target);
  }
  return broken;
}

if (import.meta.url === `file://${process.argv[1]}`) {
  const files = process.argv.slice(2);
  if (files.length === 0) { console.error('usage: doc-links.mjs <file.md>...'); process.exit(2); }
  let bad = 0;
  for (const f of files) {
    const b = brokenLinks(f);
    console.log(`${b.length ? 'BROKEN' : 'ok    '} ${f}${b.length ? ': ' + b.join(', ') : ''}`);
    bad += b.length;
  }
  if (bad) process.exit(1);
}
