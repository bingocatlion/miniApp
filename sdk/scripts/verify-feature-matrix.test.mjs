import assert from 'node:assert/strict'
import { spawnSync } from 'node:child_process'
import { mkdtempSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { test } from 'node:test'
import { fileURLToPath } from 'node:url'

/** Run the real matrix orchestration with an isolated Cargo and rustup fixture. */
function runMatrix(t, filter, cargoScript) {
  const bin = mkdtempSync(join(tmpdir(), 'mp-sdk-matrix-'))
  t.after(() => rmSync(bin, { recursive: true, force: true }))
  writeFileSync(join(bin, 'cargo'), `#!/bin/bash\n${cargoScript}\n`, { mode: 0o700 })
  writeFileSync(join(bin, 'rustup'), '#!/bin/bash\nprintf "%s\\n" wasm32-unknown-unknown\n', { mode: 0o700 })
  const script = fileURLToPath(new URL('./verify-feature-matrix.sh', import.meta.url))
  return spawnSync('bash', [script], {
    encoding: 'utf8',
    env: { ...process.env, PATH: `${bin}:${process.env.PATH}`, MATRIX_ONLY: filter },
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
    '  printf "%s\\n" "package ID specification for mp-im-protocol did not match any packages" >&2',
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
