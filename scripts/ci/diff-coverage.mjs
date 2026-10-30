#!/usr/bin/env node
// Changed-line coverage gate (f1 task 2.7): lines added in the diff must be >= --min % covered (lcov).
//   node scripts/ci/diff-coverage.mjs --lcov lcov.info --base origin/master --min 90
import { readFileSync } from 'node:fs';
import { execFileSync } from 'node:child_process';
import { relative, isAbsolute } from 'node:path';

/** lcov -> Map(file -> Map(line -> hits)) */
export function parseLcov(text, root = process.cwd()) {
  const files = new Map(); let cur = null;
  for (const line of text.split('\n')) {
    if (line.startsWith('SF:')) { const f = line.slice(3); cur = new Map(); files.set(isAbsolute(f) ? relative(root, f) : f, cur); }
    else if (line.startsWith('DA:') && cur) { const [n, hits] = line.slice(3).split(',').map(Number); cur.set(n, hits); }
  }
  return files;
}

/** unified diff (-U0) -> Map(file -> Set(added line numbers)) */
export function addedLines(diff) {
  const out = new Map(); let file = null;
  for (const line of diff.split('\n')) {
    if (line.startsWith('+++ ')) { file = line.slice(4).replace(/^b\//, ''); if (file === '/dev/null') file = null; else out.set(file, out.get(file) ?? new Set()); }
    const m = line.match(/^@@ -\d+(?:,\d+)? \+(\d+)(?:,(\d+))? @@/);
    if (m && file) { const start = Number(m[1]); const n = m[2] === undefined ? 1 : Number(m[2]); for (let i = 0; i < n; i++) out.get(file).add(start + i); }
  }
  return out;
}

/** Only instrumented lines count (lcov lists executable lines). */
export function diffCoverage(lcov, added) {
  let total = 0; let covered = 0; const missed = [];
  for (const [file, lines] of added) {
    const cov = lcov.get(file);
    if (!cov) continue;
    for (const n of [...lines].sort((a, b) => a - b)) {
      if (!cov.has(n)) continue;
      total++;
      if (cov.get(n) > 0) covered++; else missed.push(`${file}:${n}`);
    }
  }
  return { total, covered, pct: total === 0 ? 100 : (covered * 100) / total, missed };
}

if (import.meta.url === `file://${process.argv[1]}`) {
  const arg = (k, d) => { const i = process.argv.indexOf(k); return i > 0 ? process.argv[i + 1] : d; };
  const lcov = parseLcov(readFileSync(arg('--lcov', 'lcov.info'), 'utf8'));
  const diff = execFileSync('git', ['diff', '-U0', `${arg('--base', 'origin/master')}...HEAD`, '--', '*.rs'], { encoding: 'utf8', maxBuffer: 256 << 20 });
  const r = diffCoverage(lcov, addedLines(diff));
  const min = Number(arg('--min', '90'));
  console.log(`changed-line coverage ${r.pct.toFixed(1)}% (${r.covered}/${r.total}), minimum ${min}%`);
  if (r.pct < min) { for (const m of r.missed) console.error(`uncovered: ${m}`); process.exit(1); }
}
