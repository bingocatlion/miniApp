import assert from 'node:assert/strict'
import { spawnSync } from 'node:child_process'
import { copyFileSync, cpSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { dirname, join } from 'node:path'
import test from 'node:test'

const gates = ['check-wasm-history-api-docs.sh', 'check-wasm-release-gates.sh', 'check-wasm-gzip-size.sh']
const packageTargets = ['pkg-web', 'pkg-nodejs', 'pkg-bundler', 'pkg-no-modules', 'pkg']

/** Runs the real packaging script with generated declaration fixtures and no WASM toolchain. */
function runPackaging(t, {
  missingGate, mutateSource, unscopedGeneratedTarget = '', emptyWasmTarget = '', maxRawSize,
  previousPackages = [], failedBuildTarget = '', failedPromotionTarget = '', interruptedPromotionTarget = '', existingLock = false,
} = {}) {
  const root = mkdtempSync(join(tmpdir(), 'mp-wasm-packaging-'))
  t.after(() => rmSync(root, { recursive: true, force: true }))
  const workspace = join(root, 'sdk')
  const scripts = join(workspace, 'scripts')
  const bindings = join(workspace, 'bindings-wasm')
  const bin = join(root, 'bin')
  for (const directory of [scripts, bin]) mkdirSync(directory, { recursive: true })
  copyFileSync(new URL('./build-wasm.sh', import.meta.url), join(scripts, 'build-wasm.sh'))
  for (const file of [
    'bindings-wasm/README.md', 'bindings-wasm/package.json', 'bindings-wasm/types/', 'bindings-wasm/typescript/index.d.ts',
    'bindings-wasm/src/messaging_impl/client.rs', 'bindings-wasm/src/messaging_impl/messaging_queries_a.rs',
    'bindings-wasm/src/messaging_impl/runtime_state.rs', ...gates.map(gate => `scripts/${gate}`),
  ]) {
    if (file === `scripts/${missingGate}`) continue
    cpSync(new URL(`../${file}`, import.meta.url), join(workspace, file), { recursive: true })
  }
  cpSync(new URL('../../web/apps/im/src/sdk/privateMessaging.ts', import.meta.url),
    join(root, 'web/apps/im/src/sdk/privateMessaging.ts'))
  if (mutateSource) {
    const file = join(root, mutateSource.path)
    writeFileSync(file, readFileSync(file, 'utf8').replace(mutateSource.from, mutateSource.to))
  }
  for (const target of previousPackages) {
    const directory = join(bindings, target)
    mkdirSync(directory)
    writeFileSync(join(directory, 'mp_sdk_wasm_bg.wasm'), `previous ${target}\n`)
    writeFileSync(join(directory, 'release.txt'), `published ${target}\n`)
  }
  if (existingLock) {
    mkdirSync(join(bindings, '.wasm-package.lock'))
  }
  writeFileSync(join(bin, 'rustup'), '#!/bin/bash\necho "fixture rustup invoked"\n', { mode: 0o755 })
  writeFileSync(join(bin, 'wasm-pack'), `#!/bin/bash
set -eu
echo 'fixture wasm-pack invoked'
while [ "$1" != --out-dir ]; do shift; done
target="$(basename "$2")"
if [ "$target" = "$FIXTURE_FAILED_BUILD_TARGET" ]; then
  printf 'fixture build failed for %s\n' "$target" >&2
  exit 17
fi
mkdir -p "$2"
: > "$2/.gitignore"
printf '%s\n' 'export function fixture() {}' > "$2/mp_sdk_wasm.js"
printf '%s\n' 'size fixture' > "$2/mp_sdk_wasm_bg.wasm"
if [ "$target" = "$FIXTURE_EMPTY_WASM_TARGET" ]; then : > "$2/mp_sdk_wasm_bg.wasm"; fi
peer=', peer_user_id?: string | null'
if [ "$target" = "$FIXTURE_UNSCOPED_TARGET" ]; then peer=''; fi
cat > "$2/mp_sdk_wasm.d.ts" <<EOF
export class MessagingClient {
  get_message_history(limit: number$peer): Promise<any>;
  set_raw_history_diagnostic_enabled(enabled: boolean): void;
}
EOF
`, { mode: 0o755 })
  writeFileSync(join(bin, 'mv'), `#!/bin/bash
set -eu
target="$(basename "$1")"
source_parent="$(basename "$(dirname "$1")")"
case "$source_parent" in
  .wasm-build.*)
    if [ "$target" = "$FIXTURE_FAILED_PROMOTION_TARGET" ]; then
      printf 'fixture package move failed for %s\n' "$target" >&2
      exit 18
    fi
    if [ "$target" = "$FIXTURE_INTERRUPTED_PROMOTION_TARGET" ]; then
      /bin/mv "$@"
      kill -TERM "$PPID"
      exit 0
    fi
    ;;
esac
exec /bin/mv "$@"
`, { mode: 0o755 })
  const env = {
    PATH: `${bin}:${dirname(process.execPath)}:/usr/bin:/bin`,
    npm_config_cache: join(root, 'npm-cache'),
    FIXTURE_UNSCOPED_TARGET: unscopedGeneratedTarget,
    FIXTURE_EMPTY_WASM_TARGET: emptyWasmTarget,
    FIXTURE_FAILED_BUILD_TARGET: failedBuildTarget,
    FIXTURE_FAILED_PROMOTION_TARGET: failedPromotionTarget,
    FIXTURE_INTERRUPTED_PROMOTION_TARGET: interruptedPromotionTarget,
  }
  if (maxRawSize) env.WASM_RAW_MAX_BYTES = String(maxRawSize)
  const result = spawnSync('npm', ['run', 'build:all', '--silent'], {
    cwd: bindings,
    encoding: 'utf8',
    env,
  })
  return { bindings, result }
}

test('ships the complete public declaration set for every SDK package target', t => {
  const { bindings, result } = runPackaging(t, { previousPackages: packageTargets })
  assert.equal(result.status, 0, result.stderr)
  for (const gate of gates) assert.ok(result.stdout.includes(`${gate.slice(0, -3)}: passed`), result.stdout)
  const types = join(bindings, 'types')
  const declarations = readdirSync(types).filter(file => file.endsWith('.d.ts'))
  for (const target of ['pkg-web', 'pkg-nodejs', 'pkg-bundler', 'pkg-no-modules', 'pkg']) {
    const packaged = join(bindings, target)
    assert.deepEqual(readdirSync(packaged).sort(),
      [...declarations, 'README.md', 'mp_sdk_wasm.d.ts', 'mp_sdk_wasm.js', 'mp_sdk_wasm_bg.wasm'].sort(), target)
    for (const file of declarations) {
      assert.deepEqual(readFileSync(join(packaged, file)), readFileSync(join(types, file)), `${target}/${file}`)
    }
  }
  assert.doesNotMatch(readdirSync(bindings).join('\n'), /^\.wasm-(build\.|package\.lock)/m)
})

test('reports an absent release gate before invoking the WASM toolchain', t => {
  for (const gate of gates) {
    const { result } = runPackaging(t, { missingGate: gate })
    assert.equal(result.status, 1, result.stderr)
    assert.ok(result.stderr.includes(gate), result.stderr)
    assert.doesNotMatch(result.stdout, /fixture (rustup|wasm-pack) invoked/)
  }
})

test('rejects an unscoped public history signature before invoking the WASM toolchain', t => {
  const { result } = runPackaging(t, { mutateSource: {
    path: 'sdk/bindings-wasm/typescript/index.d.ts',
    from: 'get_message_history(limit: number, peer_user_id: string)',
    to: 'get_message_history(limit: number)',
  } })
  assert.equal(result.status, 1, result.stderr)
  assert.match(result.stderr, /Invalid scoped history or diagnostic documentation: .*typescript\/index\.d\.ts/)
  assert.doesNotMatch(result.stdout, /fixture (rustup|wasm-pack) invoked/)
})

test('rejects enabling the raw history diagnostic by default before invoking the toolchain', t => {
  const { result } = runPackaging(t, { mutateSource: {
    path: 'sdk/bindings-wasm/src/messaging_impl/runtime_state.rs',
    from: 'RAW_HISTORY_DIAGNOSTIC_ENABLED: AtomicBool = AtomicBool::new(false)',
    to: 'RAW_HISTORY_DIAGNOSTIC_ENABLED: AtomicBool = AtomicBool::new(true)',
  } })
  assert.equal(result.status, 1, result.stderr)
  assert.match(result.stderr, /Raw history must remain disabled until diagnostic opt-in/)
  assert.doesNotMatch(result.stdout, /fixture (rustup|wasm-pack) invoked/)
})

test('rejects unscoped generated history in any release target', t => {
  const { result } = runPackaging(t, { unscopedGeneratedTarget: 'pkg-no-modules' })
  assert.equal(result.status, 1, result.stderr)
  assert.match(result.stderr, /Invalid generated scoped history or diagnostic declarations in pkg-no-modules/)
  assert.doesNotMatch(result.stdout, /WASM build complete/)
})

test('enforces the existing WASM size gate before reporting release success', t => {
  const { result } = runPackaging(t, { maxRawSize: 1 })
  assert.equal(result.status, 1, result.stderr)
  assert.match(result.stderr, /raw size exceeds limit/)
  assert.doesNotMatch(result.stdout, /WASM build complete/)
})

test('rejects an empty binary in a release target', t => {
  const { result } = runPackaging(t, { emptyWasmTarget: 'pkg-nodejs' })
  assert.equal(result.status, 1, result.stderr)
  assert.match(result.stderr, /Missing or stale WASM package files in pkg-nodejs/)
  assert.doesNotMatch(result.stdout, /WASM build complete/)
})

/** Checks the original contents and complete set of installed package directories. */
function assertPreviousPackages(bindings, previousPackages = packageTargets) {
  const installed = readdirSync(bindings).filter(file => packageTargets.includes(file)).sort()
  assert.deepEqual(installed, [...previousPackages].sort())
  assert.doesNotMatch(readdirSync(bindings).join('\n'), /^\.wasm-(build\.|package\.lock)/m)
  for (const target of previousPackages) {
    const directory = join(bindings, target)
    assert.equal(readFileSync(join(directory, 'mp_sdk_wasm_bg.wasm'), 'utf8'), `previous ${target}\n`, target)
    assert.deepEqual(readdirSync(directory).sort(), ['mp_sdk_wasm_bg.wasm', 'release.txt'], target)
  }
}

test('preserves the previously built packages when the replacement fails a release check', t => {
  const { bindings, result } = runPackaging(t, { previousPackages: packageTargets, emptyWasmTarget: 'pkg-no-modules' })
  assert.equal(result.status, 1, result.stderr)
  assert.match(result.stderr, /Missing or stale WASM package files in pkg-no-modules/)
  assertPreviousPackages(bindings)
})

test('keeps all previous packages when wasm-pack fails after staging several targets', t => {
  const { bindings, result } = runPackaging(t, { previousPackages: packageTargets, failedBuildTarget: 'pkg-no-modules' })
  assert.equal(result.status, 17, result.stderr)
  assert.match(result.stderr, /fixture build failed for pkg-no-modules/)
  assertPreviousPackages(bindings)
})

test('rolls back earlier swaps if moving a validated package fails', t => {
  const previousPackages = ['pkg-web', 'pkg-bundler', 'pkg']
  const { bindings, result } = runPackaging(t, { previousPackages, failedPromotionTarget: 'pkg-bundler' })
  assert.equal(result.status, 18, result.stderr)
  assert.match(result.stderr, /fixture package move failed for pkg-bundler/)
  assertPreviousPackages(bindings, previousPackages)
})

test('restores the original packages when interrupted between two validated moves', t => {
  const { bindings, result } = runPackaging(t, { previousPackages: packageTargets, interruptedPromotionTarget: 'pkg-nodejs' })
  assert.equal(result.status, 143, result.stderr)
  assertPreviousPackages(bindings)
})

test('rejects another full package build before invoking the toolchain', t => {
  const { bindings, result } = runPackaging(t, { previousPackages: packageTargets, existingLock: true })
  assert.equal(result.status, 1, result.stderr)
  assert.match(result.stderr, /Another WASM package build holds/)
  assert.doesNotMatch(result.stdout, /fixture (rustup|wasm-pack) invoked/)
  for (const target of packageTargets) {
    assert.equal(readFileSync(join(bindings, target, 'mp_sdk_wasm_bg.wasm'), 'utf8'), `previous ${target}\n`)
  }
})
