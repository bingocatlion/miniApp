#!/usr/bin/env node
// Prints `--test <name>` arguments for mp-server test targets matching a suffix or substring whose required-features are all
// enabled (cargo errors on a `--test '*glob*'` that selects a target with unmet required-features).
//
//   node scripts/test/contract-targets.mjs _postgres_contract_test [enabled,features]
//   cargo test -p mp-server $(node scripts/test/contract-targets.mjs _postgres_contract_test)
import { execFileSync } from 'node:child_process';

export function selectTargets(metadata, pattern, enabled, { contains = false } = {}) {
  const pkg = metadata.packages.find((p) => p.name === 'mp-server');
  if (!pkg) throw new Error('mp-server not in cargo metadata');
  const on = new Set(enabled);
  const matches = (name) => contains ? name.includes(pattern) : name.endsWith(pattern);
  return pkg.targets
    .filter((t) => t.kind.includes('test') && matches(t.name))
    .filter((t) => (t['required-features'] ?? []).every((f) => on.has(f)))
    .map((t) => t.name)
    .sort();
}

if (import.meta.url === `file://${process.argv[1]}`) {
  const args = process.argv.slice(2);
  const contains = args[0] === '--contains';
  const [pattern, features = ''] = contains ? args.slice(1) : args;
  if (!pattern) {
    console.error('usage: contract-targets.mjs [--contains] <pattern> [enabled,features]');
    process.exit(2);
  }
  const metadata = JSON.parse(
    execFileSync('cargo', ['metadata', '--format-version', '1', '--no-deps'], { encoding: 'utf8' }),
  );
  const names = selectTargets(metadata, pattern, features.split(',').filter(Boolean), { contains });
  if (names.length === 0) {
    console.error(`no enabled test target matches ${pattern}`);
    process.exit(1);
  }
  console.log(names.map((n) => `--test ${n}`).join(' '));
}
