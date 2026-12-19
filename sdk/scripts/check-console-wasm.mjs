import { appendFileSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { parseArgs } from 'node:util';
import { gzipSync } from 'node:zlib';

const targets = {
  dev: { route: '/api/v1/dev', limitBytes: 380_000 },
  tenant: { route: '/api/v1/tenant', limitBytes: 380_000 },
  ops: { route: '/api/v1/admin', limitBytes: 400_000 }
};
const publicRoute = '/api/v1/public';
const managementRoutes = [publicRoute, ...Object.values(targets).map(target => target.route)].sort();
const gzipLevel = 6;

/** Measures the final wasm binary and checks for all expected and forbidden route literals. */
function inspect(directory, surface, { route, limitBytes }, { grouped, sizeBudgetEnforced }) {
  const binary = 'mp_console_' + surface + '_bg.wasm';
  const artifact = grouped ? surface + '/' + binary : binary;
  const expectedRoutes = [route, publicRoute].sort();
  let bytes;
  try {
    bytes = readFileSync(join(directory, artifact));
  } catch (error) {
    const reason = error.code === 'ENOENT' ? 'missing binary' : 'unreadable binary (' + error.code + ')';
    return { surface, artifact, limitBytes, gzipBytes: null, routes: [], expectedRoutes, problems: [reason], passed: false };
  }

  const gzipBytes = gzipSync(bytes, { level: gzipLevel }).length;
  const routes = managementRoutes.filter(prefix => bytes.includes(prefix));
  const unexpected = routes.filter(prefix => !expectedRoutes.includes(prefix));
  const missing = expectedRoutes.filter(prefix => !routes.includes(prefix));
  const problems = [];
  if (missing.length) problems.push('missing routes ' + missing.join(', '));
  if (unexpected.length) problems.push('unexpected routes ' + unexpected.join(', '));
  if (sizeBudgetEnforced && gzipBytes > limitBytes) problems.push('gzip budget exceeded by ' + (gzipBytes - limitBytes) + ' bytes');
  return { surface, artifact, limitBytes, gzipBytes, routes, expectedRoutes, problems, passed: problems.length === 0 };
}

/** Presents the same result in Actions job summaries and local logs. */
function markdown(report) {
  const lines = [
    '## Console WASM checks', '',
    (report.sizeBudgetEnforced ? 'Release gzip budgets enforced. ' : 'Debug build with route checks. ')
      + 'gzip level ' + report.gzip.level + ', zlib ' + report.gzip.zlib + '.',
    '',
    '| Surface | Routes found | gzip bytes | Budget bytes | Result |',
    '| --- | --- | ---: | ---: | --- |',
    ...report.surfaces.map(item => '| ' + [
      item.surface, item.routes.join(', ') || '—', item.gzipBytes ?? '—',
      report.sizeBudgetEnforced ? item.limitBytes : '—', item.passed ? 'PASS' : 'FAIL'
    ].join(' | ') + ' |')
  ];
  for (const item of report.surfaces) {
    if (!item.passed) lines.push('', '- ' + item.artifact + ' — ' + item.problems.join(', '));
  }
  return lines.join('\n') + '\n';
}

/** Checks all three artifacts before writing the report and setting the gate's exit code. */
function main() {
  const { values, positionals } = parseArgs({
    options: { grouped: { type: 'boolean' }, 'routes-only': { type: 'boolean' }, report: { type: 'string' } },
    allowPositionals: true
  });
  if (positionals.length !== 1) {
    console.error('Usage: node check-console-wasm.mjs [--grouped] [--routes-only] [--report <file>] <directory>');
    process.exitCode = 2;
    return;
  }
  const sizeBudgetEnforced = !values['routes-only'];
  const surfaces = Object.entries(targets).map(([surface, target]) => inspect(
    positionals[0], surface, target, { grouped: values.grouped, sizeBudgetEnforced }
  ));
  const report = {
    sourceRevision: process.env.GITHUB_SHA,
    passed: surfaces.every(item => item.passed),
    sizeBudgetEnforced,
    gzip: { level: gzipLevel, zlib: process.versions.zlib },
    surfaces
  };
  if (values.report) {
    mkdirSync(dirname(values.report), { recursive: true });
    writeFileSync(values.report, JSON.stringify(report, null, 2) + '\n');
  }
  const summary = markdown(report);
  if (process.env.GITHUB_STEP_SUMMARY) appendFileSync(process.env.GITHUB_STEP_SUMMARY, summary + '\n');
  process.stdout.write(summary);
  if (!report.passed) process.exitCode = 1;
}

main();
