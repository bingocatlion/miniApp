import assert from 'node:assert/strict'
import { spawnSync } from 'node:child_process'
import { copyFileSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import test from 'node:test'
import { fileURLToPath } from 'node:url'

/** Verifies discovery through the same CLI used to inspect release artifacts. */
test('Dart packaging finds Cargo libraries in default and caller-selected target directories', t => {
  const root = mkdtempSync(join(tmpdir(), 'mp-dart-'))
  t.after(() => rmSync(root, { recursive: true, force: true }))
  const repo = join(root, 'repo')
  const scripts = join(repo, 'sdk', 'scripts')
  const dart = join(repo, 'sdk', 'bindings-dart')
  mkdirSync(scripts, { recursive: true })
  mkdirSync(join(dart, 'lib', 'src'), { recursive: true })
  writeFileSync(join(dart, 'pubspec.yaml'), 'name: mp_sdk\n')
  writeFileSync(join(dart, 'lib', 'src', 'mp_sdk_ffi.h'), '')
  writeFileSync(join(dart, 'lib', 'src', 'bindings.dart'), '')
  const script = join(scripts, 'build-dart.sh')
  copyFileSync(fileURLToPath(new URL('./build-dart.sh', import.meta.url)), script)

  const env = { ...process.env }
  delete env.CARGO_TARGET_DIR
  const verify = override => spawnSync('bash', [script, '--verify-only'], {
    cwd: root,
    encoding: 'utf8',
    env: override ? { ...env, CARGO_TARGET_DIR: override } : env,
  })

  for (const directory of [join(repo, 'target'), join(root, 'custom target')]) {
    const release = join(directory, 'x86_64-unknown-linux-gnu', 'release')
    mkdirSync(release, { recursive: true })
    writeFileSync(join(release, 'libmp_sdk_ffi.so'), 'fixture')
  }

  for (const override of [undefined, join(root, 'custom target'), 'custom target']) {
    const result = verify(override)
    assert.equal(result.status, 0, result.stderr || result.stdout)
    assert.match(result.stdout, /x86_64-unknown-linux-gnu library: libmp_sdk_ffi\.so/)
  }

  const missing = verify('missing target')
  assert.equal(missing.status, 1)
  assert.match(missing.stdout, /No FFI libraries found/)
})
