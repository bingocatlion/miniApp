import { readFileSync, writeFileSync } from 'node:fs';
import { isDeepStrictEqual, parseArgs } from 'node:util';

const mib = 1024 * 1024;
const consoleBudgets = { dev: 380_000, tenant: 380_000, ops: 400_000 };
const androidHostFeatures = ['android', 'host'];
const androidImFeatures = [...androidHostFeatures, 'im'];
const androidGroupFeatures = [...androidHostFeatures, 'im-group'];
const androidP2pFeatures = [...androidGroupFeatures, 'p2p'];
const androidVariants = [
  { feature: 'animation', baseline: 'android', features: [...androidHostFeatures, 'animation'], estimateBytes: 1_000_000 },
  { feature: 'im', baseline: 'android', features: androidImFeatures, estimateBytes: 2_000_000 },
  { feature: 'im-group', baseline: 'android-im', baselineFeatures: androidImFeatures, features: androidGroupFeatures, estimateBytes: 600_000 },
  { feature: 'p2p', baseline: 'android-im-group', features: androidP2pFeatures, estimateBytes: 800_000 },
  { feature: 'p2p-iroh', baseline: 'android-p2p', features: [...androidP2pFeatures, 'p2p-iroh'], estimateBytes: 3_000_000 },
];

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

/** Normalizes invalid or absent byte counts in input artifacts. */
function validBytes(bytes) {
  return Number.isSafeInteger(bytes) && bytes > 0 ? bytes : null;
}

/** Record measured bytes and mark budgets exceeded by more than 10 percent as blocking. */
function measure(artifact, unit, bytes, reportedBudget, budgetBytes, problems) {
  const blockingLimitBytes = Math.floor(budgetBytes * 11 / 10);
  const measuredBytes = validBytes(bytes);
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

/** Compares each stripped Android variant to the build with just its prerequisites. */
function androidDelta(baseline, variant, { feature, features, baselineFeatures = features.slice(0, -1), estimateBytes }, problems) {
  const target = 'aarch64-linux-android';
  const minimumDeltaBytes = estimateBytes * 8 / 10;
  const maximumDeltaBytes = estimateBytes * 12 / 10;
  const baselineBytes = validBytes(nativeBytes(baseline, target, 'android_api_level', 21, baselineFeatures, 'bytes'));
  const featureBytes = validBytes(nativeBytes(variant, target, 'android_api_level', 21, features, 'bytes'));
  const sameBuild = ['rustc', 'android_ndk', 'profile_overrides', 'linker_flags', 'minimum_load_alignment', 'packed_relocations']
    .every(key => Object.hasOwn(baseline, key) && isDeepStrictEqual(baseline[key], variant[key]))
    && typeof baseline.sqlite_cflags === 'string' && baseline.sqlite_cflags === variant.sqlite_cflags
    && /^[0-9a-f]{64}$/.test(baseline.native_compiler_flags_sha256)
    && baseline.native_compiler_flags_sha256 === variant.native_compiler_flags_sha256;
  const measuredDeltaBytes = sameBuild && baselineBytes !== null && featureBytes !== null
    ? featureBytes - baselineBytes : null;
  const passed = measuredDeltaBytes !== null
    && measuredDeltaBytes >= minimumDeltaBytes && measuredDeltaBytes <= maximumDeltaBytes;
  if (measuredDeltaBytes === null) {
    problems.push(`${feature} needs comparable Android host builds with and without the feature`);
  } else if (!passed) {
    problems.push(`${feature} adds ${measuredDeltaBytes} bytes, outside the interval ${minimumDeltaBytes}–${maximumDeltaBytes} around the ${estimateBytes}-byte estimate`);
  }
  return {
    feature, target, unit: 'bytes', baselineBytes, featureBytes, measuredDeltaBytes,
    estimateBytes, minimumDeltaBytes, maximumDeltaBytes, passed,
  };
}

/** Collect native and browser measurements even when an upstream job reported a failure. */
function main() {
  const required = ['revision', 'output', 'android', 'ios', 'host-wasm', 'console-wasm'];
  const options = [...required, ...androidVariants.map(({ feature }) => `android-${feature}`)];
  const { values } = parseArgs({ options: Object.fromEntries(options.map(name => [name, { type: 'string' }])) });
  if (required.some(name => !values[name]) || !/^[0-9a-f]{40}$/.test(values.revision)) {
    console.error('Usage: node check-size-report.mjs --revision <commit> --android <json> [--android-animation <json>] [--android-im <json>] [--android-im-group <json>] [--android-p2p <json>] [--android-p2p-iroh <json>] --ios <json> --host-wasm <json> --console-wasm <json> --output <json>');
    process.exitCode = 2;
    return;
  }

  const problems = [];
  const android = readReport(values.android, 'Android', values.revision, problems);
  const ios = readReport(values.ios, 'iOS', values.revision, problems);
  const host = readReport(values['host-wasm'], 'host WASM', values.revision, problems);
  const consoleReport = readReport(values['console-wasm'], 'console WASM', values.revision, problems);
  const androidBytes = nativeBytes(android, 'aarch64-linux-android', 'android_api_level', 21, androidHostFeatures, 'bytes');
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
  const androidReports = { android };
  for (const spec of androidVariants) {
    const option = `android-${spec.feature}`;
    if (values[option] === undefined) continue;
    const variant = readReport(values[option], `Android ${spec.feature}`, values.revision, problems);
    androidReports[option] = variant;
    featureDeltas.push(androidDelta(androidReports[spec.baseline] ?? {}, variant, spec, problems));
  }
  const passed = problems.length === 0 && artifacts.every(artifact => artifact.passed);
  const report = JSON.stringify({ schemaVersion: 1, sourceRevision: values.revision, artifacts, featureDeltas, problems, passed }, null, 2) + '\n';
  writeFileSync(values.output, report);
  process.stdout.write(report);
  if (!passed) process.exitCode = 1;
}

main();
