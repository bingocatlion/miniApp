import { readFileSync, writeFileSync } from 'node:fs';
import { isDeepStrictEqual, parseArgs } from 'node:util';

const mib = 1024 * 1024;
const consoleBudgets = { dev: 380_000, tenant: 380_000, ops: 400_000 };

/** Use only measurements produced from the recorded source revision. */
function readReport(path, name, revision, problems) {
  try {
    const report = JSON.parse(readFileSync(path, 'utf8'));
    if ((report?.source_revision ?? report?.sourceRevision) === revision) return report;
    problems.push(`${name} report does not match revision ${revision}`);
  } catch (error) {
    problems.push(`${name} report could not be read (${error.code ?? 'invalid JSON'})`);
  }
  return {};
}

/** Match the non-IM native build and the release deployment target before using its size. */
function nativeBytes(report, target, deploymentField, deploymentValue, features, sizeField) {
  if (report.target !== target || report[deploymentField] !== deploymentValue || report.default_features !== false) {
    return null;
  }
  const enabled = report.features;
  if (!Array.isArray(enabled) || enabled.length !== features.length || !features.every(feature => enabled.includes(feature))) {
    return null;
  }
  return report[sizeField];
}

/** Record measured bytes and mark budgets exceeded by more than 10 percent as blocking. */
function measure(artifact, unit, bytes, reportedBudget, budgetBytes, problems) {
  const blockingLimitBytes = Math.floor(budgetBytes * 11 / 10);
  const measuredBytes = Number.isSafeInteger(bytes) && bytes > 0 ? bytes : null;
  if (measuredBytes === null) problems.push(`${artifact} has no valid measured size`);
  if (reportedBudget !== budgetBytes) problems.push(`${artifact} does not report the expected budget of ${budgetBytes}`);
  if (measuredBytes !== null && measuredBytes > blockingLimitBytes) {
    problems.push(`${artifact} measures ${measuredBytes} ${unit} and exceeds the blocking limit of ${blockingLimitBytes}`);
  }
  return {
    artifact, unit, measuredBytes, budgetBytes, blockingLimitBytes,
    withinBudget: measuredBytes !== null && measuredBytes <= budgetBytes,
    passed: measuredBytes !== null && reportedBudget === budgetBytes && measuredBytes <= blockingLimitBytes,
  };
}

/** Compare stripped Android builds from the same toolchain and release profile. */
function animationDelta(baseline, variant, baselineBytes, problems) {
  const target = 'aarch64-linux-android';
  const estimateBytes = 1_000_000;
  const minimumDeltaBytes = estimateBytes * 8 / 10;
  const maximumDeltaBytes = estimateBytes * 12 / 10;
  const variantBytes = nativeBytes(variant, target, 'android_api_level', 21, ['android', 'host', 'animation'], 'bytes');
  const sameBuild = ['rustc', 'android_ndk', 'profile_overrides', 'linker_flags', 'minimum_load_alignment', 'packed_relocations']
    .every(key => Object.hasOwn(baseline, key) && isDeepStrictEqual(baseline[key], variant[key]))
    && typeof baseline.sqlite_cflags === 'string' && baseline.sqlite_cflags === variant.sqlite_cflags;
  const featureBytes = Number.isSafeInteger(variantBytes) && variantBytes > 0 ? variantBytes : null;
  const measuredDeltaBytes = sameBuild && baselineBytes !== null && featureBytes !== null
    ? featureBytes - baselineBytes : null;
  const passed = measuredDeltaBytes !== null
    && measuredDeltaBytes >= minimumDeltaBytes && measuredDeltaBytes <= maximumDeltaBytes;
  if (measuredDeltaBytes === null) {
    problems.push('animation needs comparable Android host builds with and without the feature');
  } else if (!passed) {
    problems.push(`animation adds ${measuredDeltaBytes} bytes, outside the interval ${minimumDeltaBytes}–${maximumDeltaBytes} around the ${estimateBytes}-byte estimate`);
  }
  return {
    feature: 'animation', target, unit: 'bytes', baselineBytes, featureBytes, measuredDeltaBytes,
    estimateBytes, minimumDeltaBytes, maximumDeltaBytes, passed,
  };
}

/** Collect native and browser measurements even when an upstream job reported a failure. */
function main() {
  const required = ['revision', 'output', 'android', 'ios', 'host-wasm', 'console-wasm'];
  const options = [...required, 'android-animation'];
  const { values } = parseArgs({ options: Object.fromEntries(options.map(name => [name, { type: 'string' }])) });
  if (required.some(name => !values[name]) || !/^[0-9a-f]{40}$/.test(values.revision)) {
    console.error('Usage: node check-size-report.mjs --revision <commit> --android <json> [--android-animation <json>] --ios <json> --host-wasm <json> --console-wasm <json> --output <json>');
    process.exitCode = 2;
    return;
  }

  const problems = [];
  const android = readReport(values.android, 'Android', values.revision, problems);
  const ios = readReport(values.ios, 'iOS', values.revision, problems);
  const host = readReport(values['host-wasm'], 'host WASM', values.revision, problems);
  const consoleReport = readReport(values['console-wasm'], 'console WASM', values.revision, problems);
  const androidBytes = nativeBytes(android, 'aarch64-linux-android', 'android_api_level', 21, ['android', 'host'], 'bytes');
  const iosBytes = nativeBytes(ios, 'aarch64-apple-ios', 'minimum_ios', '16.0', ['host', 'native-tls', 'bundled-sqlite'], 'ipa_delta_bytes');
  const hostBytes = host.artifact === 'wasm-host' ? host.gzipBytes : null;
  const surfaces = consoleReport.sizeBudgetEnforced === true && Array.isArray(consoleReport.surfaces)
    ? consoleReport.surfaces : [];
  const artifacts = [
    measure('android-host', 'bytes', androidBytes, android.budget_bytes, 6 * mib, problems),
    measure('ios-host', 'bytes', iosBytes, ios.budget_bytes, 8 * mib, problems),
    measure('wasm-host', 'gzip-bytes', hostBytes, host.limitGzipBytes, 2 * mib, problems),
  ];
  for (const [surface, budget] of Object.entries(consoleBudgets)) {
    const matches = surfaces.filter(entry => entry?.surface === surface);
    const entry = matches.length === 1 ? matches[0] : {};
    artifacts.push(measure(`wasm-console-${surface}`, 'gzip-bytes', entry.gzipBytes, entry.limitBytes, budget, problems));
  }
  const featureDeltas = [];
  if (values['android-animation'] !== undefined) {
    const variant = readReport(values['android-animation'], 'Android animation', values.revision, problems);
    featureDeltas.push(animationDelta(android, variant, artifacts[0].measuredBytes, problems));
  }
  const passed = problems.length === 0 && artifacts.every(artifact => artifact.passed);
  const report = JSON.stringify({ schemaVersion: 1, sourceRevision: values.revision, artifacts, featureDeltas, problems, passed }, null, 2) + '\n';
  writeFileSync(values.output, report);
  process.stdout.write(report);
  if (!passed) process.exitCode = 1;
}

main();
