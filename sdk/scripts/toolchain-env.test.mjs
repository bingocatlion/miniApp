import assert from 'node:assert/strict'
import { spawnSync } from 'node:child_process'
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs'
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

/** Captures the environment delivered to each Cargo build by the xcframework entry point. */
test('selects the Xcode sysroot for each xcframework target even with an inherited SDKROOT', t => {
  const root = mkdtempSync(join(tmpdir(), 'mp-xcframework-'))
  t.after(() => rmSync(root, { recursive: true, force: true }))
  const bin = join(root, 'bin')
  mkdirSync(bin)
  for (const [name, lines] of Object.entries({
    xcodebuild: ['exit 0'],
    xcrun: ['test "$1" = --sdk && test "$3" = --show-sdk-path', 'printf "%s/%s\n" "$MP_TEST_SDK_DIR" "$2"'],
    cargo: [
      'while [ "$#" -gt 0 ] && [ "$1" != --target ]; do shift; done',
      'test "$#" -ge 2',
      'printf "%s=%s\n" "$2" "${SDKROOT:-unset}"',
      'if [ "$2" = x86_64-apple-ios ]; then exit 42; fi',
    ],
  })) {
    writeFileSync(join(bin, name), ['#!/bin/bash -e', ...lines, ''].join('\n'), { mode: 0o700 })
  }
  const script = fileURLToPath(new URL('./build-xcframework.sh', import.meta.url))
  const sdkDir = join(root, 'Xcode SDKs')
  const result = spawnSync('bash', [script], {
    encoding: 'utf8',
    env: { ...process.env, PATH: `${bin}:${process.env.PATH}`, SDKROOT: '/stale/macosx', MP_TEST_SDK_DIR: sdkDir },
  })
  assert.equal(result.status, 42, result.stderr)
  assert.deepEqual(result.stdout.trim().split('\n'), [
    `aarch64-apple-darwin=${sdkDir}/macosx`,
    `aarch64-apple-ios=${sdkDir}/iphoneos`,
    `aarch64-apple-ios-sim=${sdkDir}/iphonesimulator`,
    `x86_64-apple-ios=${sdkDir}/iphonesimulator`,
  ])
})
