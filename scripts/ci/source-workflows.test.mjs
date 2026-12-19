import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { mkdtempSync, mkdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { delimiter, join } from 'node:path';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';

/** Run the checked-in frontend discovery step in a minimal tracked checkout. */
function listFrontendApps(t, apps) {
  const cwd = mkdtempSync(join(tmpdir(), 'miniapp-ci-apps-'));
  t.after(() => rmSync(cwd, { recursive: true, force: true }));
  for (const app of apps) {
    const directory = join(cwd, 'web', 'apps', app);
    mkdirSync(directory, { recursive: true });
    writeFileSync(join(directory, 'package.json'), '{}\n');
  }
  for (const args of [['init', '-q'], ['add', '.']]) {
    const git = spawnSync('git', args, { cwd, encoding: 'utf8' });
    assert.ifError(git.error);
    assert.equal(git.status, 0, git.stderr);
  }

  const workflow = readFileSync(new URL('../../.github/workflows/frontend.yml', import.meta.url), 'utf8');
  const body = workflow.match(/- id: list\n\s+run: \|\n((?: {10}[^\n]*\n)+)/)?.[1];
  assert.ok(body, 'frontend.yml must define the app discovery step');
  const outputFile = join(cwd, 'actions-output');
  writeFileSync(outputFile, '');
  const result = spawnSync('bash', ['-e', '-o', 'pipefail', '-c', body], {
    cwd,
    env: { ...process.env, GITHUB_OUTPUT: outputFile },
    encoding: 'utf8',
  });
  assert.ifError(result.error);
  return { ...result, actionsOutput: readFileSync(outputFile, 'utf8') };
}

test('frontend discovery fails before publishing a matrix when a required console is missing', t => {
  const result = listFrontendApps(t, ['developer', 'operations', 'website']);
  assert.equal(result.status, 1, result.stderr);
  assert.match(result.stderr, /web\/apps\/tenant\/package\.json/);
  assert.equal(result.actionsOutput, '');
});

test('frontend discovery keeps automatic builds for tracked platform apps', t => {
  const result = listFrontendApps(t, ['developer', 'operations', 'tenant', 'website', 'future-app', 'im']);
  assert.equal(result.status, 0, result.stderr);
  assert.deepEqual(JSON.parse(result.actionsOutput.trim().slice('apps='.length)), [
    'developer', 'future-app', 'operations', 'tenant', 'website',
  ]);
});

/** Extract and run a checked-in SDK crate step with an isolated Cargo fixture. */
function runSdkCrateStep(t, job, cargoScript) {
  const cwd = mkdtempSync(join(tmpdir(), 'miniapp-ci-sdk-'));
  t.after(() => rmSync(cwd, { recursive: true, force: true }));
  writeFileSync(join(cwd, 'cargo'), `#!/bin/sh\n${cargoScript}\n`, { mode: 0o700 });
  const workflow = readFileSync(new URL('../../.github/workflows/sdk.yml', import.meta.url), 'utf8');
  const section = workflow.split(`\n  ${job}:\n`)[1]?.split(/\n {2}[a-z][a-z0-9-]+:\n/)[0];
  const run = section?.match(/\n      - run: (?:\|\n((?: {10}[^\n]*\n)+)|([^\n]+))/);
  const body = run?.[1] ?? run?.[2];
  assert.ok(body, `${job} needs a direct crate check`);
  const result = spawnSync('bash', ['-e', '-o', 'pipefail', '-c', body], {
    cwd,
    env: { ...process.env, PATH: `${cwd}${delimiter}${process.env.PATH}` },
    encoding: 'utf8',
  });
  assert.ifError(result.error);
  return result;
}

test('SDK core and WASM jobs fail when the SDK core crate is missing', t => {
  for (const job of ['sdk-core', 'sdk-wasm']) {
    const result = runSdkCrateStep(t, job, `
if [ "$2" = "-p" ] && [ "$3" = "mp-sdk-core" ]; then
  echo "missing sdk/core/Cargo.toml" >&2
  exit 1
fi
exit 0`);
    assert.equal(result.status, 1, `${job}: ${result.stdout}`);
    assert.match(result.stderr, /sdk\/core\/Cargo\.toml/);
  }
});

test('SDK core runs the default and animation suites on the native target', t => {
  const result = runSdkCrateStep(t, 'sdk-core', `
case " $* " in
  *' --features management '* | *' --features management-'*)
    echo 'management-* features are wasm32-only console builds' >&2
    exit 101
    ;;
esac
printf '%s\\n' "$*"`);
  assert.equal(result.status, 0, result.stderr);
  assert.deepEqual(result.stdout.trim().split('\n'), [
    'test -p mp-sdk-core --locked',
    'test --locked -p mp-sdk-core --features animation',
  ]);
});

test('the SDK core job runs strict Clippy for the default host library', () => {
  const workflow = readFileSync(new URL('../../.github/workflows/sdk.yml', import.meta.url), 'utf8');
  const section = workflow.split('\n  sdk-core:\n')[1]?.split(/\n {2}[a-z][a-z0-9-]+:\n/)[0];
  assert.ok(section, 'sdk.yml must define the core job');
  assert.match(section, /components: clippy$/m);
  assert.match(section, /run: cargo clippy --locked -p mp-sdk-core --lib -- -D warnings$/m);
  assert.doesNotMatch(section, /continue-on-error\s*:/);
});

test('the SDK core job runs strict Clippy for IM, group, P2P and animation together', () => {
  const workflow = readFileSync(new URL('../../.github/workflows/sdk.yml', import.meta.url), 'utf8');
  const section = workflow.split('\n  sdk-core:\n')[1]?.split(/\n {2}[a-z][a-z0-9-]+:\n/)[0];
  assert.match(section, /run: cargo clippy --locked -p mp-sdk-core --lib --features im,im-group,p2p,animation -- -D warnings$/m);
});

test('the SDK workflow selects all four required G2 compile targets', () => {
  const workflow = readFileSync(new URL('../../.github/workflows/sdk.yml', import.meta.url), 'utf8');
  const section = workflow.split('\n  sdk-feature-matrix:\n')[1]?.split(/\n {2}[a-z][a-z0-9-]+:\n/)[0];
  assert.ok(section, 'sdk.yml must define the four-target compile job');
  assert.deepEqual([...section.matchAll(/^          - target: (.+)$/gm)].map(([, target]) => target), [
    'host', 'aarch64-linux-android', 'aarch64-apple-ios', 'wasm32-unknown-unknown',
  ]);
  assert.match(section, /MATRIX_TARGET: \$\{\{ matrix\.target \}\}/);
  assert.match(section, /MATRIX_REQUIRED: '1'/);
  assert.match(section, /bash sdk\/scripts\/verify-feature-matrix\.sh/);
  assert.doesNotMatch(section, /continue-on-error\s*:/);
});

test('the Android release job builds and verifies the installable SDK APK', () => {
  const workflow = readFileSync(new URL('../../.github/workflows/sdk.yml', import.meta.url), 'utf8');
  const section = workflow.split('\n  sdk-android:\n')[1]?.split(/\n {2}[a-z][a-z0-9-]+:\n/)[0];
  assert.ok(section);
  assert.match(section, /test generatePomFileForReleasePublication assembleDebugAndroidTest/);
  assert.match(section, /stage_android_jitpack_release\.py \\[\s\S]*?--apk sdk\/platforms\/android\/build\/outputs\/apk\/androidTest\/debug\/[^\s]+\.apk/);
});

test('the Android release build configures the ARM64 profile without leaking it to other ABIs', t => {
  const cwd = mkdtempSync(join(tmpdir(), 'miniapp-android-build-profile-'));
  t.after(() => rmSync(cwd, { recursive: true, force: true }));
  writeFileSync(join(cwd, 'api.udl'), 'namespace profile_fixture {};\n');
  const builder = readFileSync(new URL('../../sdk/scripts/build-android.sh', import.meta.url), 'utf8');
  const script = builder.replace(/^main "\$@"$/m, [
    'FFI_DIR="$PWD"',
    'SCRIPT_DIR="$MP_TEST_ANDROID_SDK_SCRIPTS"',
    'FFI_PACKAGE_ID=profile-fixture',
    'export_android_target_toolchain() { return 0; }',
    'cargo() {',
    '    echo "PROFILE $target [$CARGO_PROFILE_RELEASE_OPT_LEVEL] [$CARGO_PROFILE_RELEASE_LTO] [$CARGO_PROFILE_RELEASE_CODEGEN_UNITS]" >&2',
    '    echo "SQLITE $target [${LIBSQLITE3_FLAGS-}]" >&2',
    '    echo "ARGS $*" >&2',
    '    jq -cn --arg dir "$PWD" \'{reason:"build-script-executed",package_id:"profile-fixture",out_dir:$dir}\'',
    '}',
    'unset CARGO_PROFILE_RELEASE_OPT_LEVEL CARGO_PROFILE_RELEASE_LTO CARGO_PROFILE_RELEASE_CODEGEN_UNITS',
    'unset LIBSQLITE3_FLAGS',
    'build_target aarch64-linux-android',
    'build_target armv7-linux-androideabi',
    'build_target x86_64-linux-android',
    'export CARGO_PROFILE_RELEASE_OPT_LEVEL=2 CARGO_PROFILE_RELEASE_LTO=thin CARGO_PROFILE_RELEASE_CODEGEN_UNITS=8',
    'export LIBSQLITE3_FLAGS=-DSQLITE_ENABLE_FTS5',
    'build_target aarch64-linux-android',
    'unset CARGO_PROFILE_RELEASE_LTO CARGO_PROFILE_RELEASE_CODEGEN_UNITS',
    'export LIBSQLITE3_FLAGS=',
    'build_target aarch64-linux-android',
  ].join('\n'));
  assert.notEqual(script, builder, 'the fixture must replace the real entry point');
  const fixture = join(cwd, 'build-android.sh');
  writeFileSync(fixture, script);
  const sdkScripts = fileURLToPath(new URL('../../sdk/scripts/', import.meta.url));
  const result = spawnSync('bash', [fixture], {
    cwd,
    encoding: 'utf8',
    env: { ...process.env, MP_TEST_ANDROID_SDK_SCRIPTS: sdkScripts },
  });
  assert.ifError(result.error);
  assert.equal(result.status, 0, result.stderr || result.stdout);
  const lines = result.stderr.trim().split('\n');
  assert.deepEqual(lines.filter(line => line.startsWith('PROFILE ')), [
    'PROFILE aarch64-linux-android [z] [fat] [1]',
    'PROFILE armv7-linux-androideabi [] [] []',
    'PROFILE x86_64-linux-android [] [] []',
    'PROFILE aarch64-linux-android [2] [thin] [8]',
    'PROFILE aarch64-linux-android [2] [] []',
  ]);
  assert.deepEqual(lines.filter(line => line.startsWith('ARGS ')).map(line =>
    line.includes('-Cllvm-args=-outliner-benefit-threshold=32')), [true, false, false, false, false]);
  assert.deepEqual(lines.filter(line => line.startsWith('SQLITE ')), [
    'SQLITE aarch64-linux-android [-USQLITE_ENABLE_DBSTAT_VTAB -USQLITE_ENABLE_FTS3 -USQLITE_ENABLE_FTS3_PARENTHESIS -USQLITE_ENABLE_FTS5 -USQLITE_ENABLE_RTREE]',
    'SQLITE armv7-linux-androideabi []',
    'SQLITE x86_64-linux-android []',
    'SQLITE aarch64-linux-android [-DSQLITE_ENABLE_FTS5]',
    'SQLITE aarch64-linux-android []',
  ]);
});

test('the Android SDK jobs initialize command-line tools before invoking sdkmanager', () => {
  const workflow = readFileSync(new URL('../../.github/workflows/sdk.yml', import.meta.url), 'utf8');
  for (const job of ['sdk-native-size', 'sdk-android']) {
    const section = workflow.split(`\n  ${job}:\n`)[1]?.split(/\n {2}[a-z][a-z0-9-]+:\n/)[0];
    assert.ok(section, `sdk.yml must define ${job}`);
    const install = section.indexOf('sdkmanager --install');
    const setup = section.search(/uses: android-actions\/setup-android@[0-9a-f]{40}\b/);
    assert.ok(setup >= 0 && install > setup, `${job} must initialize Android command-line tools before installing packages`);
    if (job === 'sdk-native-size') {
      assert.match(section.slice(setup, install), /uses: android-actions\/setup-android@[^\n]+\n\s+if: \$\{\{ matrix\.target == 'aarch64-linux-android' \}\}/);
    }
  }
});

test('both iOS SDK jobs use the same active macOS ARM64 runner label', () => {
  const workflow = readFileSync(new URL('../../.github/workflows/sdk.yml', import.meta.url), 'utf8');
  const native = workflow.split('\n  sdk-native-size:\n')[1]?.split(/\n {2}[a-z][a-z0-9-]+:\n/)[0];
  const ios = workflow.split('\n  sdk-ios:\n')[1]?.split(/\n {2}[a-z][a-z0-9-]+:\n/)[0];
  const sizeRunner = native?.match(/platform: ios\n\s+runner: (macos-[0-9]+)$/m)?.[1];
  const releaseRunner = ios?.match(/runs-on: (macos-[0-9]+)$/m)?.[1];
  assert.ok(sizeRunner, 'the iOS size matrix must select a macOS runner');
  assert.equal(releaseRunner, sizeRunner);
  assert.notEqual(sizeRunner, 'macos-14', 'GitHub retired the macOS 14 ARM64 runner');
});

test('the Dart native job verifies the actual shared platform artifact', () => {
  const workflow = readFileSync(new URL('../../.github/workflows/sdk.yml', import.meta.url), 'utf8');
  const section = workflow.split('\n  sdk-dart-native-surface:\n')[1]?.split(/\n {2}[a-z][a-z0-9-]+:\n/)[0];
  assert.ok(section);
  assert.match(section, /bash sdk\/scripts\/build-dart\.sh --platform-host --target x86_64-unknown-linux-gnu/);
  assert.match(section, /verify_native_sdk_surface\.py --dart-platform\s+\\\s+sdk\/bindings-dart\/lib\/native\/linux-x64\/libmp_sdk_dart_platform\.so/);
});

test('the SDK workflow runs the shared SDK branding gate independently of Rust CI', () => {
  const workflow = readFileSync(new URL('../../.github/workflows/sdk.yml', import.meta.url), 'utf8');
  const section = workflow.split('\n  sdk-brand-check:\n')[1]?.split(/\n {2}[a-z][a-z0-9-]+:\n/)[0];
  assert.ok(section, 'sdk.yml must define the branding job');
  assert.doesNotMatch(section, /continue-on-error\s*:/);
  assert.match(section, /^      - run: node --test scripts\/ci\/repo-hygiene\.test\.mjs$/m);
  assert.match(section, /^      - run: node scripts\/ci\/brand-check\.mjs$/m);
});

test('the Android ARM64 size build applies and records the measured outliner threshold', () => {
  const builder = readFileSync(new URL('../../sdk/scripts/measure-android-host-size.sh', import.meta.url), 'utf8');
  assert.match(builder, /^outliner_benefit_bytes=32$/m);
  assert.match(builder, /cargo rustc[\s\S]*?"-Cllvm-args=-outliner-benefit-threshold=\$outliner_benefit_bytes"/);
  assert.match(builder, /"outliner_benefit_bytes": outliner_benefit_bytes/);
});

test('the SDK workflow measures both native hosts and publishes the combined size report even on failure', () => {
  const workflow = readFileSync(new URL('../../.github/workflows/sdk.yml', import.meta.url), 'utf8');
  const native = workflow.split('\n  sdk-native-size:\n')[1]?.split(/\n {2}[a-z][a-z0-9-]+:\n/)[0];
  const summary = workflow.split('\n  sdk-size:\n')[1]?.split(/\n {2}[a-z][a-z0-9-]+:\n/)[0];
  assert.ok(native && summary, 'the native measurements and SDK size summary must be wired');
  assert.match(native, /measure-android-host-size\.sh/);
  assert.match(native, /measure-ios-host-ipa\.sh/);
  assert.match(native, /sdk-native-size-\$\{\{ matrix\.platform \}\}-\$\{\{ github\.sha \}\}/);
  assert.match(native, /measure-android-host-size\.sh[^\n]+ 21 animation/);
  assert.match(native, /name: sdk-native-size-android-animation-\$\{\{ github\.sha \}\}/);
  assert.match(summary, /needs: \[sdk-native-size, sdk-wasm\]/);
  assert.match(summary, /--android-animation "\$inputs\/sdk-native-size-android-animation-\$GITHUB_SHA\/size-report\.json"/);
  assert.match(native, /measure-android-host-size\.sh[^\n]+ 21 "\$ANDROID_SIZE_FEATURE"/);
  for (const feature of ['im', 'im-group', 'p2p', 'p2p-iroh']) {
    assert.ok(native.includes(`platform: android-${feature}\n            runner: ubuntu-24.04\n            target: aarch64-linux-android\n            feature: ${feature}\n`));
    assert.ok(summary.includes(`--android-${feature} "$inputs/sdk-native-size-android-${feature}-$GITHUB_SHA/size-report.json"`));
  }
  assert.match(summary, /host-wasm-size-\$\{\{ github\.sha \}\}/);
  assert.match(summary, /console-wasm-report-\$\{\{ github\.sha \}\}/);
  assert.match(summary, /report_directory="\$RUNNER_TEMP\/sdk-size-output\/sdk"[\s\S]*?check-size-report\.mjs[\s\S]*?--output "\$report_directory\/size-report\.json"/);
  const upload = summary.match(/\n      - uses: actions\/upload-artifact@v4\n((?: {8}[^\n]*\n)+)/)?.[1];
  assert.ok(upload, 'the summary job needs a report upload');
  assert.match(upload, /if: \$\{\{ !cancelled\(\) && steps\.size_report\.outcome != 'skipped' \}\}/);
  assert.match(upload, /path: \$\{\{ runner\.temp \}\}\/sdk-size-output\/sdk\/size-report\.json/);
});
