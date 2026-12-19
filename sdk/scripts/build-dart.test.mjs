import assert from 'node:assert/strict'
import { spawnSync } from 'node:child_process'
import { copyFileSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs'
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
    assert.match(result.stdout, /All build outputs verified successfully/)
  }

  rmSync(join(dart, 'lib', 'src', 'mp_sdk_ffi.h'))
  rmSync(join(dart, 'lib', 'src', 'bindings.dart'))
  const missing = verify('missing target')
  assert.equal(missing.status, 1)
  assert.match(missing.stdout, /No FFI libraries found/)
  assert.match(missing.stdout, /C header file not found/)
  assert.match(missing.stdout, /Dart FFI bindings not found/)
  assert.match(missing.stdout, /Build verification failed with 3 errors/)
})

test('the platform host build stages the shared Android library in Flutter jniLibs', t => {
  const root = mkdtempSync(join(tmpdir(), 'mp-dart-platform-'))
  t.after(() => rmSync(root, { recursive: true, force: true }))
  const bin = join(root, 'bin')
  const scripts = join(root, 'sdk', 'scripts')
  const target = join(root, 'cargo target')
  mkdirSync(bin)
  mkdirSync(scripts, { recursive: true })
  const script = join(scripts, 'build-dart.sh')
  copyFileSync(fileURLToPath(new URL('./build-dart.sh', import.meta.url)), script)
  const stub = (name, body) => writeFileSync(join(bin, name), `#!/bin/bash\n${body}\n`, { mode: 0o700 })
  stub('rustup', 'echo aarch64-linux-android')
  stub('cargo-ndk', 'exit 0')
  stub('cargo', `printf '%s\n' "$*" > "$CARGO_TARGET_DIR.args"
case " $* " in *' -p mp-sdk-dart-platform '*) ;; *) exit 90 ;; esac
release="$CARGO_TARGET_DIR/aarch64-linux-android/release"
mkdir -p "$release"
printf 'shared platform ABI' > "$release/libmp_sdk_dart_platform.so"`)
  copyFileSync(fileURLToPath(new URL('./dart-platform-build.sh', import.meta.url)), join(scripts, 'dart-platform-build.sh'))
  stub('python3', `case " $* " in *' --dart-platform '*) exit 0 ;; esac; exit 91`)
  const build = spawnSync('bash', [script, '--platform-host', '--target', 'aarch64-linux-android'], {
    cwd: root,
    encoding: 'utf8',
    env: { ...process.env, PATH: `${bin}:${process.env.PATH}`, CARGO_TARGET_DIR: target },
  })
  assert.equal(build.status, 0, build.stdout + build.stderr)
  assert.match(readFileSync(`${target}.args`, 'utf8'), /ndk .*--target aarch64-linux-android .*build .*mp-sdk-dart-platform/)
  const embeds = join(root, 'sdk', 'bindings-dart', 'android', 'src', 'main', 'jniLibs', 'arm64-v8a')
  assert.equal(readFileSync(join(embeds, 'libmp_sdk_dart_platform.so'), 'utf8'), 'shared platform ABI')
  assert.equal(existsSync(join(embeds, 'libmp_sdk_ffi.so')), false)
})
