#!/usr/bin/env node
// brand-check (f1 task 2.10): upstream brand names must not appear in mp-platform code roots.
// docs/ is not scanned: design documents cite the upstream repository on purpose.
import { readFileSync, readdirSync, lstatSync, existsSync } from 'node:fs';
import { join, relative } from 'node:path';

export const ROOTS = ['crates', 'sdk', 'web', 'db', 'tools'];
const SKIP = new Set(['target', 'node_modules', '.git', 'dist', '.turbo']);
export const TERMS = /uakweb|agent[-_ ]base|agentbase/gi;
const SDK_TERMS = new RegExp(`${TERMS.source}|vben`, TERMS.flags);

const globRe = (g) => new RegExp('^' + g.split('**').map((p) => p.split('*').map((x) => x.replace(/[.+^$()|[\]\\?{}]/g, '\\$&')).join('[^/]*')).join('.*') + '$');

function* walk(dir) {
  for (const name of readdirSync(dir)) {
    if (SKIP.has(name)) continue;
    const p = join(dir, name);
    const st = lstatSync(p);
    if (st.isSymbolicLink()) continue;
    if (st.isDirectory()) yield* walk(p);
    else if (st.isFile() && st.size < 2_000_000) yield p;
  }
}

export function brandCheck(root, allowlist) {
  const entries = allowlist.map((e) => ({ ...e, re: globRe(e.path), used: false }));
  const findings = [];
  for (const top of ROOTS) {
    const dir = join(root, top);
    if (!existsSync(dir)) continue;
    // The SDK fork excludes Vben, which is still a dependency of the web console.
    const terms = top === 'sdk' ? SDK_TERMS : TERMS;
    for (const file of walk(dir)) {
      const buf = readFileSync(file);
      if (buf.includes(0)) continue; // binary
      const rel = relative(root, file);
      buf.toString('utf8').split('\n').forEach((line, i) => {
        for (const m of line.matchAll(terms)) {
          const term = m[0].toLowerCase();
          const allow = entries.find((e) => e.re.test(rel) && e.term === term);
          if (allow) { allow.used = true; continue; }
          findings.push(`${rel}:${i + 1}: "${m[0]}"`);
        }
      });
    }
  }
  const unused = entries.filter((e) => !e.used).map((e) => `unused allowlist entry: ${e.path} ${e.term}`);
  return [...findings, ...unused];
}

if (import.meta.url === `file://${process.argv[1]}`) {
  const root = process.argv[2] ?? process.cwd();
  const allow = JSON.parse(readFileSync(join(root, 'scripts/ci/brand-allowlist.json'), 'utf8')).entries;
  const problems = brandCheck(root, allow);
  for (const p of problems) console.error(p);
  if (problems.length) process.exit(1);
  console.log('brand-check: clean');
}
