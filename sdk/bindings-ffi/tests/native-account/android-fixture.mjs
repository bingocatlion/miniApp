// Bridges the Rust fixture's private pipe to one local Android instrumentation process.
import assert from 'node:assert/strict'
import { execFile } from 'node:child_process'
import { createServer } from 'node:net'
import { createInterface } from 'node:readline'
import { promisify } from 'node:util'

const serial = process.env.MP_TEST_NATIVE_ANDROID_SERIAL
assert.ok(serial && /^[a-z0-9_.:-]+$/i.test(serial), 'set MP_TEST_NATIVE_ANDROID_SERIAL to a local test device')
const adb = (...args) => promisify(execFile)('adb', ['-s', serial, ...args], { timeout: 39_000 })
const responses = createInterface({ input: process.stdin, terminal: false })
const replies = responses[Symbol.asyncIterator]()
const profile = {
  base_url: process.env.MP_TEST_NATIVE_DIST_ORIGIN,
  auth_issuer: process.env.MP_TEST_NATIVE_AUTH_ORIGIN,
  host_key: process.env.MP_TEST_NATIVE_HOST_KEY,
  host_secret: process.env.MP_TEST_NATIVE_HOST_SECRET,
  app_id: process.env.MP_TEST_NATIVE_APP,
  contact: process.env.MP_TEST_NATIVE_CONTACT,
  password: process.env.MP_TEST_NATIVE_PASSWORD,
}
assert.ok(Object.values(profile).every(Boolean), 'use the local native account serving fixture')

/** Verifies the endpoints are eligible for a local reverse mapping. */
function localPort(origin) {
  const url = new URL(origin)
  assert.equal(url.origin, origin)
  assert.equal(url.protocol, 'http:')
  assert.equal(url.hostname, '127.0.0.1')
  assert.ok(url.port)
  return url.port
}
const distPort = localPort(profile.base_url)
const authPort = localPort(profile.auth_issuer)
let client
let completed = false
const server = createServer(socket => {
  if (client) return socket.destroy()
  client = socket
  socket.write(`${JSON.stringify(profile)}\n`)
  const commands = createInterface({ input: socket, terminal: false })
  void (async () => {
    for await (const message of commands) {
      if (/^user:mp_usr_[A-Z0-9]{26}$/.test(message)) {
        completed = true
        process.stdout.write(`native-account-control:${message}\n`)
        break
      }
      assert.ok(message === 'code' || message === 'age-registration', 'unsupported Android control message')
      process.stdout.write(`native-account-control:${message}\n`)
      const { done, value } = await replies.next()
      assert.ok(!done, 'the native account fixture returned a response')
      socket.write(`${value}\n`)
    }
  })().catch(error => socket.destroy(error))
  socket.on('error', () => socket.destroy())
})

const forwards = []
await new Promise((resolve, reject) => {
  server.once('error', reject)
  server.listen(0, '127.0.0.1', resolve)
})
try {
  const port = String(server.address().port)
  for (const value of new Set([port, distPort, authPort])) {
    const endpoint = `tcp:${value}`
    await adb('reverse', '--no-rebind', endpoint, endpoint)
    forwards.push(endpoint)
  }
  const result = await adb('shell', 'am', 'instrument', '-w',
    '-e', 'class', 'co.mp.demo.android.NativeAccountDialogTest',
    '-e', 'nativeAccountPort', port, 'co.mp.demo.android.test/androidx.test.runner.AndroidJUnitRunner')
  if (!/OK \(1 test\)/.test(result.stdout)) {
    const failure = result.stdout.split('\n').find(line => /(?:Exception|Error)[:\$]/.test(line) && !line.startsWith('\t'))
    throw new Error(`Android instrumentation failed: ${failure ?? 'no passing result'}`)
  }
  assert.ok(completed, 'the device verified the account returned by all three binds')
  process.stdout.write('Android dialog instrumentation passed (1 test)\n')
} finally {
  responses.close()
  client?.destroy()
  server.close()
  for (const endpoint of forwards) await adb('reverse', '--remove', endpoint)
}
