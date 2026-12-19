// Keeps simulator credentials in memory and passes only the loopback endpoint to the test runner.
import assert from 'node:assert/strict'
import { execFile, spawn } from 'node:child_process'
import { mkdtemp, rm } from 'node:fs/promises'
import { createServer } from 'node:http'
import { dirname, join, resolve } from 'node:path'
import { createInterface } from 'node:readline'
import { promisify } from 'node:util'

assert.ok(process.env.MP_TEST_NATIVE_IOS_XCTESTRUN, 'provide the built iOS test runner plist')
const original = resolve(process.env.MP_TEST_NATIVE_IOS_XCTESTRUN)
const simulator = process.env.MP_TEST_NATIVE_IOS_SIMULATOR
assert.match(simulator ?? '', /^[0-9a-f-]{36}$/i)
const profile = {
  origin: process.env.MP_TEST_NATIVE_DIST_ORIGIN,
  auth: process.env.MP_TEST_NATIVE_AUTH_ORIGIN,
  app: process.env.MP_TEST_NATIVE_APP,
  host: process.env.MP_TEST_NATIVE_HOST_KEY,
  secret: process.env.MP_TEST_NATIVE_HOST_SECRET,
  contact: process.env.MP_TEST_NATIVE_CONTACT,
}
const credentials = { contact: profile.contact, password: process.env.MP_TEST_NATIVE_PASSWORD }
assert.ok(Object.values({ ...profile, ...credentials }).every(Boolean))
for (const endpoint of [profile.origin, profile.auth]) {
  const url = new URL(endpoint)
  assert.ok(url.protocol === 'http:' && url.hostname === '127.0.0.1' && endpoint === url.origin)
}
if (process.env.MP_TEST_NATIVE_MOBILE_WIRE) {
  profile.wireEndpoint = process.env.MP_TEST_NATIVE_MOBILE_WIRE
  profile.wireCertificate = process.env.MP_TEST_NATIVE_MOBILE_CERT
  profile.peerAccount = process.env.MP_TEST_NATIVE_MOBILE_PEER
  const endpoint = new URL(profile.wireEndpoint)
  assert.ok(endpoint.protocol === 'wss:' && endpoint.hostname === '127.0.0.1'
    && endpoint.pathname === '/ws/integrated')
  assert.match(profile.wireCertificate ?? '', /^-----BEGIN CERTIFICATE-----/)
  assert.match(profile.peerAccount ?? '', /^[1-9][0-9]*$/)
}
const input = createInterface({ input: process.stdin, terminal: false })
const replies = input[Symbol.asyncIterator]()
let complete = false
const server = createServer(async (request, response) => {
  response.setHeader('cache-control', 'no-store')
  try {
    if (request.method === 'GET' && (request.url === '/profile' || request.url === '/credentials')) {
      response.setHeader('content-type', 'application/json')
      return response.end(JSON.stringify(request.url === '/profile' ? profile : credentials))
    }
    if (request.method === 'GET' && (request.url === '/code' || request.url === '/age-registration')) {
      process.stdout.write(`native-account-control:${request.url.slice(1)}\n`)
      const { value, done } = await replies.next()
      assert.ok(!done)
      return response.end(value)
    }
    if (request.method === 'POST' && request.url === '/complete') {
      const chunks = []
      for await (const chunk of request) chunks.push(chunk)
      const user = Buffer.concat(chunks).toString('utf8')
      assert.match(user, /^mp_usr_[A-Z0-9]{26}$/)
      assert.equal(complete, false)
      complete = true
      process.stdout.write(`native-account-control:user:${user}\n`)
      return response.end()
    }
    return response.writeHead(404).end()
  } catch {
    return response.writeHead(502).end()
  }
})

await new Promise((ready, reject) => {
  server.once('error', reject)
  server.listen(0, '127.0.0.1', ready)
})
const work = await mkdtemp(join(dirname(original), 'ios-auth-'))
const staged = `${work}.xctestrun`
try {
  const origin = `http://127.0.0.1:${server.address().port}`
  await promisify(execFile)('python3', ['-c', `
import plistlib, sys
original, staged, endpoint = sys.argv[1:]
with open(original,'rb') as source:
    profile = plistlib.load(source)
if 'TestConfigurations' in profile:
    targets = [target for configuration in profile['TestConfigurations'] for target in configuration['TestTargets']]
else:
    targets = [target for key, target in profile.items() if not key.startswith('__')]
assert targets
for target in targets:
    target.setdefault('EnvironmentVariables', {})['MP_TEST_NATIVE_IOS_ENDPOINT'] = endpoint
with open(staged,'wb') as output:
    plistlib.dump(profile,output)
`, original, staged, origin])
  const test = profile.wireEndpoint
    ? 'testNativePasswordLoginConsentAndMessages'
    : 'testRegistrationPasswordOTPAndCancellation'
  const child = spawn('xcodebuild', ['test-without-building', '-xctestrun', staged,
    '-destination', `platform=iOS Simulator,id=${simulator}`, '-parallel-testing-enabled', 'NO',
    `-only-testing:NativeAccountUITests/NativeAccountUITests/${test}`,
    '-resultBundlePath', join(work, 'native-account.xcresult')], {
    stdio: ['ignore', 'pipe', 'pipe'],
    env: Object.fromEntries(Object.entries(process.env).filter(([key]) => !key.startsWith('MP_TEST_NATIVE_'))),
  })
  // XCTest action logs can contain typed input. Emit only the pass/fail outcome and keep artifacts local.
  child.stdout.resume()
  child.stderr.resume()
  const exit = await new Promise((accept, reject) => {
    child.once('error', reject)
    child.once('exit', accept)
  })
  assert.equal(exit, 0, `iOS UI run failed. XCTest report is local in ${work}`)
  assert.ok(complete, 'the UI test verified the final bound account')
  process.stdout.write('iOS native account XCUITest passed\n')
} finally {
  input.close()
  server.closeAllConnections()
  server.close()
  await rm(staged, { force: true })
}
