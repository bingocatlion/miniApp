import assert from 'node:assert/strict'
import { spawnSync } from 'node:child_process'
import { mkdirSync, mkdtempSync, rmSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import test from 'node:test'
import { fileURLToPath } from 'node:url'

/** Sources the same optional toolchain discovery used by build-ohos.sh. */
test('discovers OHOS even when the optional Android NDK has no prebuilt compiler', t => {
  const root = mkdtempSync(join(tmpdir(), 'mp-toolchains-'))
  t.after(() => rmSync(root, { recursive: true, force: true }))
  const ohos = join(root, 'ohos native')
  mkdirSync(ohos)
  const script = fileURLToPath(new URL('./toolchain-env.sh', import.meta.url))
  const commands = [
    'source "$1"',
    'printf "%s\n" "${CARGO_TARGET_AARCH64_UNKNOWN_LINUX_OHOS_LINKER:-}" "${CC_aarch64_linux_android:-}"',
  ].join('\n')
  const configure = () => spawnSync('bash', ['-euc', commands, 'toolchain-check', script], {
    encoding: 'utf8',
    env: {
      ...process.env,
      ANDROID_NDK_HOME: root,
      OHOS_NDK_HOME: ohos,
      MP_ANDROID_API: '24',
      CARGO_TARGET_AARCH64_UNKNOWN_LINUX_OHOS_LINKER: '',
      CC_aarch64_linux_android: '',
    },
  })
  const ohosLinker = join(ohos, 'llvm', 'bin', 'aarch64-unknown-linux-ohos-clang')
  const withoutAndroid = configure()
  assert.equal(withoutAndroid.status, 0, withoutAndroid.stderr)
  assert.equal(withoutAndroid.stdout, `${ohosLinker}\n\n`)

  const androidBin = join(root, 'toolchains', 'llvm', 'prebuilt', 'host fixture', 'bin')
  mkdirSync(androidBin, { recursive: true })
  const withAndroid = configure()
  assert.equal(withAndroid.status, 0, withAndroid.stderr)
  assert.equal(withAndroid.stdout, `${ohosLinker}\n${join(androidBin, 'aarch64-linux-android24-clang')}\n`)
})
