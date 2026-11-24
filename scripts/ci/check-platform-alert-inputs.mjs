#!/usr/bin/env node
/**
 * Compare platform alert metrics with an actual /metrics scrape. Run after exercising
 * the enabled handlers, the readiness probe and the domain workers.
 *
 * Usage: node scripts/ci/check-platform-alert-inputs.mjs <scrape-file>
 * Pass "-" to consume stdin. External exporters and recorded series are checked separately.
 */
import { readFileSync } from 'node:fs';

const [scrape] = process.argv.slice(2);
if (!scrape) {
  console.error('Usage: node scripts/ci/check-platform-alert-inputs.mjs <scrape-file|->');
  process.exit(2);
}

const rules = readFileSync(
  new URL('../../crates/mp-server/config/prometheus/alerts.mp.rules.yml', import.meta.url),
  'utf8',
);
// Expression block indentation matches the checked rule file. Quoted labels cannot be metrics.
const expressions = [...rules.matchAll(/^        expr: *(.*)\n((?:^ {10,}.*\n)*)/gm)]
  .map(([, first, block]) => `${first}\n${block}`.replace(/"(?:\\.|[^"\\])*"/g, ''));
const expected = new Set(expressions.flatMap((expr) => expr.match(/\bmp_[a-z][a-z0-9_]*\b/g) ?? []));
if (expected.size === 0) throw new Error('No platform alert inputs parsed from the rule file');

const input = readFileSync(scrape === '-' ? 0 : scrape, 'utf8');
const observed = new Set([...input.matchAll(/^([a-zA-Z_:][a-zA-Z0-9_:]*)(?:[\s{])/gm)]
  .map(([, metric]) => metric));
const missing = [...expected].filter((metric) => !observed.has(metric)).sort();
if (missing.length) {
  for (const metric of missing) console.error(`Missing platform alert sample: ${metric}`);
  process.exitCode = 1;
} else {
  console.log(`All ${expected.size} platform alert inputs present`);
}
