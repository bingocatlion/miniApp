import assert from 'node:assert/strict'
import { readFile } from 'node:fs/promises'
import { resolve } from 'node:path'
import { pathToFileURL } from 'node:url'

const [directory, variant = 'host'] = process.argv.slice(2)
assert.ok(directory && ['host', 'im'].includes(variant), 'use host-surface.mjs <generated directory> [host|im]')

const basename = resolve(directory, 'mp_sdk_wasm')
const binding = await import(pathToFileURL(`${basename}.js`).href)
const types = await readFile(`${basename}.d.ts`, 'utf8')

const legacyExports = [
  'SdkClient', 'SdkConfig', 'AuthManager', 'WasmAuthManager', 'FileClient', 'FileManager',
  'create_client', 'createClient', 'verifyPluginPackageJson', 'verify_plugin_package_json',
]
for (const legacy of legacyExports) {
  assert.ok(!(legacy in binding), `standard Web host exports ${legacy}`)
  assert.doesNotMatch(types, new RegExp(`\\b${legacy}\\b`), `standard Web declarations expose ${legacy}`)
}
assert.equal(typeof binding.default, 'function')
assert.equal(typeof binding.MpSdk.create, 'function')
for (const method of ['prepareLaunch', 'verifyLaunchTicket', 'bindApp', 'unbindApp', 'bridgeInvoke', 'bridgeSubscribe', 'readiness', 'shutdown']) {
  assert.equal(typeof binding.MpSdk.prototype[method], 'function', `MpSdk.${method}`)
}
assert.equal(typeof binding.WasmAppSession, 'function')
if (variant === 'im') {
  assert.equal(typeof binding.WasmAppSession.prototype.im, 'function')
  assert.equal(typeof binding.WasmAppImClient.prototype.history, 'function')
  assert.equal(typeof binding.WasmAppImClient.prototype.send, 'function')
  assert.equal(typeof binding.MessagingClient.forWire2, 'function')
  assert.match(types, /static forWire2\(/)
} else {
  assert.equal(typeof binding.WasmAppSession.prototype.im, 'undefined')
  assert.ok(!('MessagingClient' in binding))
}

console.log(`Standard Web ${variant} binding exports and TypeScript declarations verified`)
