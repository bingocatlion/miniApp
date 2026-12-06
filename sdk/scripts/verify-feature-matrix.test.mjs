import assert from 'node:assert/strict'
import { spawnSync } from 'node:child_process'
import { mkdtempSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { test } from 'node:test'
import { fileURLToPath } from 'node:url'

/** Run the real matrix orchestration with an isolated Cargo and rustup fixture. */
function runMatrix(t, filter, cargoScript, matrixEnv = {}) {
  const bin = mkdtempSync(join(tmpdir(), 'mp-sdk-matrix-'))
  t.after(() => rmSync(bin, { recursive: true, force: true }))
  writeFileSync(join(bin, 'cargo'), `#!/bin/bash\n${cargoScript}\n`, { mode: 0o700 })
  writeFileSync(join(bin, 'rustup'), '#!/bin/bash\nprintf "%s\\n" wasm32-unknown-unknown\n', { mode: 0o700 })
  const script = fileURLToPath(new URL('./verify-feature-matrix.sh', import.meta.url))
  return spawnSync('bash', [script], {
    encoding: 'utf8',
    env: { ...process.env, PATH: `${bin}:${process.env.PATH}`, MATRIX_ONLY: filter, ...matrixEnv },
  })
}

test('the native management isolation row fails if Cargo cannot resolve the graph', t => {
  const result = runMatrix(t, 'no-management', 'echo "graph resolution failed" >&2; exit 42')
  assert.equal(result.status, 1, result.stdout + result.stderr)
  assert.match(result.stdout, /graph resolution failed/)
})

test('the native isolation row identifies enabled management features', t => {
  const result = runMatrix(t, 'no-management', `printf '%s\\n' 'mp-sdk-core feature "management-ops"'`)
  assert.equal(result.status, 1, result.stdout + result.stderr)
  assert.match(result.stdout, /a management feature is enabled/)
})

test('the Web host release rows compile and check the explicit IM boundary', t => {
  const result = runMatrix(t, 'bindings-wasm/host-', [
    'if [[ "$1" == tree ]]; then',
    '  printf \'%s\\n\' \'error: package ID specification `mp-im-protocol` did not match any packages\' >&2',
    '  exit 101',
    'fi',
    'printf "%s\\n" "$*"',
  ].join('\n'))
  assert.equal(result.status, 0, result.stdout + result.stderr)
  assert.match(result.stdout, /PASS +bindings-wasm\/host-non-im/)
  assert.match(result.stdout, /PASS +tree\/bindings-wasm\/host-non-im/)
  assert.match(result.stdout, /PASS +bindings-wasm\/host-im/)
  assert.match(result.stdout, /--no-default-features --features host,js,single-threaded,client-storage-indexeddb/)
})

test('the required Android matrix fails when its Rust target is missing', t => {
  const result = runMatrix(t, '', 'echo "unexpected Cargo invocation"; exit 42', {
    MATRIX_TARGET: 'aarch64-linux-android', MATRIX_REQUIRED: '1',
  })
  assert.equal(result.status, 1, result.stdout + result.stderr)
  assert.match(result.stdout, /FAIL +core\/android \(rustup target aarch64-linux-android not installed\)/)
  assert.match(result.stdout, /summary: 0 passed, 3 failed, 0 skipped/)
  assert.doesNotMatch(result.stdout, /unexpected Cargo invocation/)
})

test('a missing inverse-query package cannot hide a missing SDK crate', t => {
  const result = runMatrix(t, 'tree/wasm/console-dev', [
    'printf \'%s\\n\' \'error: package ID specification `mp-sdk-core` did not match any packages\' >&2',
    'exit 101',
  ].join('\n'), { MATRIX_TARGET: 'wasm32-unknown-unknown', MATRIX_REQUIRED: '1' })
  assert.equal(result.status, 1, result.stdout + result.stderr)
  assert.match(result.stdout, /FAIL +tree\/wasm\/console-dev/)
})

test('required mode fails when the target and filter select no rows', t => {
  const result = runMatrix(t, 'core/ios', 'echo "unexpected Cargo invocation"; exit 42', {
    MATRIX_TARGET: 'aarch64-linux-android', MATRIX_REQUIRED: '1',
  })
  assert.equal(result.status, 1, result.stdout + result.stderr)
  assert.match(result.stdout, /no matrix rows matched/)
  assert.doesNotMatch(result.stdout, /unexpected Cargo invocation/)
})

test('the required WASM matrix covers both hosts and all three consoles', t => {
  const result = runMatrix(t, '', [
    'if [[ "$1" == tree ]]; then',
    '  printf \'%s\\n\' \'error: package ID specification `mp-im-protocol` did not match any packages\' >&2',
    '  exit 101',
    'fi',
    '[[ "$1" == check && "$2" == --locked && "$3" == --target && "$4" == wasm32-unknown-unknown ]]',
  ].join('\n'), { MATRIX_TARGET: 'wasm32-unknown-unknown', MATRIX_REQUIRED: '1' })
  assert.equal(result.status, 0, result.stdout + result.stderr)
  for (const surface of ['host-non-im', 'host-im', 'console-dev', 'console-tenant', 'console-ops']) {
    assert.ok(result.stdout.includes(`PASS    core/wasm/${surface}`))
    assert.ok(result.stdout.includes(`PASS    bindings-wasm/${surface}`))
  }
  assert.match(result.stdout, /summary: 19 passed, 0 failed, 0 skipped/)
})
