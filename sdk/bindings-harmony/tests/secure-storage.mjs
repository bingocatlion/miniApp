import assert from 'node:assert/strict'
import { execFileSync } from 'node:child_process'
import { copyFile, mkdir, mkdtemp, rm, writeFile } from 'node:fs/promises'
import { createRequire } from 'node:module'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { after, before, beforeEach, test } from 'node:test'
import { fileURLToPath } from 'node:url'

const require = createRequire(import.meta.url)
let stage
let HarmonySecureStorage
let host

/** In-memory model of the API 12 Asset Store operations used by the production wrapper. */
function makeAssetStore() {
  const Tag = {
    SECRET: 0x30000001, ALIAS: 0x30000002, ACCESSIBILITY: 0x20000003,
    DATA_LABEL_NORMAL_1: 0x30000030, RETURN_TYPE: 0x20000040,
  }
  const Accessibility = { DEVICE_FIRST_UNLOCKED: 1 }
  const ReturnType = { ALL: 0 }
  const ErrorCode = { NOT_FOUND: 24000002, DUPLICATED: 24000003, DATABASE_ERROR: 24000008 }
  const records = new Map()
  const calls = []
  let writeInterrupted = false

  /** Validates and copies an API byte-array attribute. */
  function readBytes(attrs, tag, maxSize) {
    const value = attrs.get(tag)
    if (!(value instanceof Uint8Array) || value.byteLength === 0 || value.byteLength > maxSize) {
      throw Object.assign(new Error('invalid asset attribute'), { code: 401 })
    }
    return Uint8Array.from(value)
  }

  /** Converts an API alias to a stable map key. */
  function keyOf(attrs) {
    return Buffer.from(readBytes(attrs, Tag.ALIAS, 256)).toString('hex')
  }

  /** Injects an Asset Store database error just before the fixture would mutate state. */
  function checkWrite() {
    if (writeInterrupted) {
      writeInterrupted = false
      throw Object.assign(new Error('fixture write interrupted'), { code: ErrorCode.DATABASE_ERROR })
    }
  }

  const asset = {
    Tag, Accessibility, ReturnType, ErrorCode,
    /** Creates a new asset and reports an existing alias as DUPLICATED. */
    addSync(attrs) {
      calls.push('add')
      const key = keyOf(attrs)
      const secret = readBytes(attrs, Tag.SECRET, 1024)
      if (records.has(key)) {
        throw Object.assign(new Error('asset already exists'), { code: ErrorCode.DUPLICATED })
      }
      checkWrite()
      records.set(key, new Map(attrs).set(Tag.SECRET, secret))
    },
    /** Applies a secret update in one step, preserving the row's other attributes. */
    updateSync(query, changes) {
      calls.push('update')
      const existing = records.get(keyOf(query))
      if (existing === undefined) {
        throw Object.assign(new Error('asset not found'), { code: ErrorCode.NOT_FOUND })
      }
      if (changes.size !== 1) {
        throw Object.assign(new Error('expected a secret-only update'), { code: 401 })
      }
      const secret = readBytes(changes, Tag.SECRET, 1024)
      checkWrite()
      existing.set(Tag.SECRET, secret)
    },
    /** Finds an asset by alias and includes the secret for ReturnType.ALL. */
    querySync(query) {
      calls.push('query')
      const existing = records.get(keyOf(query))
      if (existing === undefined) {
        throw Object.assign(new Error('asset not found'), { code: ErrorCode.NOT_FOUND })
      }
      const result = new Map(existing)
      if (query.get(Tag.RETURN_TYPE) === ReturnType.ALL) {
        result.set(Tag.SECRET, Uint8Array.from(existing.get(Tag.SECRET)))
      } else {
        result.delete(Tag.SECRET)
      }
      return [result]
    },
    /** Removes an asset by alias and throws NOT_FOUND when it is absent. */
    removeSync(query) {
      calls.push('remove')
      if (!records.delete(keyOf(query))) {
        throw Object.assign(new Error('asset not found'), { code: ErrorCode.NOT_FOUND })
      }
    },
  }
  return {
    asset, calls,
    /** Fails the next write that reaches the storage operation. */
    interruptWrite() { writeInterrupted = true },
    /** Clears fixture state between scenarios. */
    reset() {
      records.clear()
      calls.length = 0
      writeInterrupted = false
    },
  }
}

/** Writes the API-shaped kit modules consumed by the exact source compiled below. */
async function writeKit(name, source) {
  const kit = join(stage, 'node_modules', name)
  await mkdir(kit, { recursive: true })
  await writeFile(join(kit, 'index.js'), source)
}

before(async () => {
  stage = await mkdtemp(join(tmpdir(), 'mp-harmony-asset-contract-'))
  await copyFile(new URL('../ets/HarmonySecureStorage.ets', import.meta.url), join(stage, 'HarmonySecureStorage.ts'))
  await Promise.all([
    writeKit('@kit.AssetStoreKit', `module.exports = (${makeAssetStore.toString()})()`),
    writeKit('@kit.ArkTS', 'module.exports = { util: { ' +
      'TextEncoder: class { encodeInto(value) { return new TextEncoder().encode(value) } }, ' +
      'Base64Helper: class { encodeToStringSync(value) { return Buffer.from(value).toString("base64") } ' +
      'decodeSync(value) { return Uint8Array.from(Buffer.from(value, "base64")) } } } }'),
    writeFile(join(stage, 'kits.d.ts'), `
      declare module "@kit.AssetStoreKit" {
        export namespace asset {
          enum Tag {
            SECRET, ALIAS, ACCESSIBILITY, DATA_LABEL_NORMAL_1, RETURN_TYPE,
          }
          enum ReturnType { ALL }
          enum Accessibility { DEVICE_FIRST_UNLOCKED }
          enum ErrorCode { NOT_FOUND = 24000002, DUPLICATED = 24000003 }
          type AssetMap = Map<Tag, boolean | number | Uint8Array>;
          function addSync(attributes: AssetMap): void;
          function updateSync(query: AssetMap, attributesToUpdate: AssetMap): void;
          function querySync(query: AssetMap): Array<AssetMap>;
          function removeSync(query: AssetMap): void;
        }
      }
      declare module "@kit.ArkTS" {
        export namespace util {
          class TextEncoder { encodeInto(value: string): Uint8Array; }
          class Base64Helper {
            encodeToStringSync(value: Uint8Array): string;
            decodeSync(value: string): Uint8Array;
          }
        }
      }
      declare module "@kit.BasicServicesKit" {
        export interface BusinessError extends Error { code: number }
      }
    `),
  ])
  const bundledTsc = fileURLToPath(new URL('../../platforms/web/node_modules/.bin/tsc', import.meta.url))
  execFileSync(process.env.TSC ?? bundledTsc, [
    '--strict', '--target', 'ES2022', '--module', 'commonjs', '--outDir', 'compiled',
    'HarmonySecureStorage.ts', 'kits.d.ts',
  ], { cwd: stage, stdio: 'inherit' })
  host = require(join(stage, 'node_modules/@kit.AssetStoreKit/index.js'))
  HarmonySecureStorage = require(join(stage, 'compiled/HarmonySecureStorage.js')).HarmonySecureStorage
})

beforeEach(() => host.reset())
after(async () => {
  if (stage !== undefined) await rm(stage, { recursive: true, force: true })
})

test('retains the old secret when a replacement write is interrupted', () => {
  const storage = new HarmonySecureStorage()
  const original = Uint8Array.of(1, 2, 3)
  const replacement = Uint8Array.of(4, 5)
  storage.put('device', 'refresh', original)
  host.interruptWrite()
  assert.throws(() => storage.put('device', 'refresh', replacement), { code: 9020 })
  assert.deepEqual(new HarmonySecureStorage().get('device', 'refresh'), original)
  assert.deepEqual(host.calls, ['add', 'add', 'update', 'query'])
  storage.put('device', 'refresh', replacement)
  assert.deepEqual(storage.get('device', 'refresh'), replacement)
})

test('represents a missing key as null and deletes it idempotently', () => {
  const storage = new HarmonySecureStorage()
  assert.equal(storage.get('device', 'missing'), null)
  storage.delete('device', 'missing')
  storage.delete('device', 'missing')
  assert.deepEqual(host.calls, ['query', 'remove', 'remove'])
})

test('round-trips binary data through the SDK Port and deletes the asset', () => {
  const storage = new HarmonySecureStorage()
  const request = { ns: 'device', key: 'refresh' }
  const query = JSON.stringify(request)
  assert.equal(storage.handlePort('secure_storage.put', JSON.stringify({ ...request, value_b64: 'AID/' })), null)
  assert.deepEqual(JSON.parse(storage.handlePort('secure_storage.get', query)), { value_b64: 'AID/' })
  assert.equal(storage.handlePort('secure_storage.delete', query), null)
  assert.equal(storage.handlePort('secure_storage.get', query), null)
  assert.equal(storage.handlePort('crypto.sign', ''), undefined)
  assert.throws(() => storage.handlePort('secure_storage.other', query), { code: 1001 })
})

test('isolates namespace/key pairs even with separators and Unicode', () => {
  const storage = new HarmonySecureStorage()
  const pairs = [
    ['设备', 'b/c', Uint8Array.of(11)],
    ['设备/b', 'c', Uint8Array.of(22)],
    ['other', 'b/c', Uint8Array.of(33)],
    ['设备', 'c', Uint8Array.of(44)],
  ]
  for (const [ns, key, value] of pairs) {
    storage.put(ns, key, value)
  }
  storage.delete('设备', 'b/c')
  assert.equal(storage.get('设备', 'b/c'), null)
  for (const [ns, key, value] of pairs.slice(1)) {
    assert.deepEqual(storage.get(ns, key), value)
  }
})

test('updates only the secret while retaining the existing alias and storage attributes', () => {
  const storage = new HarmonySecureStorage()
  const { Tag, Accessibility, ReturnType } = host.asset
  const alias = new TextEncoder().encode('mp/6:device/refresh')
  const query = new Map([[Tag.ALIAS, alias], [Tag.RETURN_TYPE, ReturnType.ALL]])
  storage.put('device', 'refresh', Uint8Array.of(11))
  const [created] = host.asset.querySync(query)
  assert.deepEqual(created.get(Tag.DATA_LABEL_NORMAL_1), new TextEncoder().encode('device'))
  assert.equal(created.get(Tag.ACCESSIBILITY), Accessibility.DEVICE_FIRST_UNLOCKED)
  const changed = Uint8Array.of(22)
  storage.put('device', 'refresh', changed)
  const [updated] = host.asset.querySync(query)
  assert.deepEqual(updated, created.set(Tag.SECRET, changed))
  assert.deepEqual(host.calls, ['add', 'query', 'add', 'update', 'query'])
})

test('surfaces initial write failures without attempting an update', () => {
  const storage = new HarmonySecureStorage()
  host.interruptWrite()
  assert.throws(() => storage.put('device', 'refresh', Uint8Array.of(1)), { code: 9020 })
  assert.equal(storage.get('device', 'refresh'), null)
  assert.deepEqual(host.calls, ['add', 'query'])
})
