import assert from 'node:assert/strict'
import { generateKeyPairSync, sign, verify } from 'node:crypto'
import { mkdtemp, rm } from 'node:fs/promises'
import { createServer } from 'node:http'
import { createRequire } from 'node:module'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import test from 'node:test'
import { setImmediate as nextTurn } from 'node:timers/promises'

const appId = 'mp_app_01K99YKXYVF3ER0CQ2VP4SH0ZZ'
const deviceRef = 'mp_dk_0000000000000000000000000V'
const moduleRequire = createRequire(import.meta.url)

/** Starts real N-API and the Rust platform SDK against a loopback distribution fixture. */
async function startFixture(t, signError) {
  assert.ok(process.env.MP_TEST_HARMONY_NAPI_MODULE, 'provide the native Node N-API addon')
  const native = moduleRequire(process.env.MP_TEST_HARMONY_NAPI_MODULE)
  const storage = await mkdtemp(join(tmpdir(), 'mp-harmony-async-port-'))
  t.after(() => rm(storage, { recursive: true, force: true }))
  const { publicKey, privateKey } = generateKeyPairSync('ed25519')
  const publicKeyB64 = publicKey.export({ format: 'jwk' }).x
  const paths = []
  const expiry = days => new Date(Date.now() + days * 86_400_000).toISOString()
  let serverError
  const service = createServer(async (request, response) => {
    try {
      assert.equal(request.method, 'POST')
      assert.ok(request.headers['x-host-sign'])
      let body = ''
      for await (const chunk of request) body += chunk
      const input = JSON.parse(body)
      let data
      paths.push(request.url)
      switch (request.url) {
        case '/v1/dist/device:register':
          assert.deepEqual([input.platform, input.public_key], ['harmony', publicKeyB64])
          data = { device_key_ref: deviceRef, manifest_token: `mpmt_${'A'.repeat(43)}`,
            manifest_token_expires_at: expiry(1) }
          break
        case '/v1/dist/launch:check':
          assert.equal(input.app_id, 'demo_harmony')
          data = { allowed: true, app_id: appId, path: 'pages/index', launch_ticket: `mplt_${'A'.repeat(43)}`,
            ticket_expires_at: expiry(1), capabilities: [], scopes: [],
            allowed_domains: { request: [], upload: [], download: [], socket: [] } }
          break
        case '/v1/dist/manifest-token:rotate': {
          const proof = Buffer.from(`mp-mt-rotate\n${deviceRef}\n${request.headers['x-device-ts']}`)
          const signature = Buffer.from(request.headers['x-device-sign'], 'base64url')
          assert.ok(verify(null, proof, publicKey, signature))
          data = { manifest_token: `mpmt_${'B'.repeat(42)}A`, expires_at: expiry(30) }
          break
        }
        default:
          assert.fail('unexpected distribution request')
      }
      response.writeHead(200, { 'content-type': 'application/json' }).end(JSON.stringify({ code: 0, data }))
    } catch (error) {
      serverError = error
      response.writeHead(500).end()
    }
  })
  await new Promise(resolve => service.listen(0, '127.0.0.1', resolve))
  t.after(() => new Promise(resolve => service.close(resolve)))
  const config = {
    base_url: `http://127.0.0.1:${service.address().port}`,
    host_key: `hk_${'A'.repeat(24)}`,
    host_secret: 'A'.repeat(43),
    storage_root: storage,
    device_id: 'harmony-napi-async-sign-fixture',
    device_public_key_b64: publicKeyB64,
  }
  let signCalls = 0
  const signer = {
    async signDevice(messageB64) {
      await nextTurn()
      signCalls++
      if (signError) throw signError
      return sign(null, Buffer.from(messageB64, 'base64url'), privateKey).toString('base64url')
    },
  }
  const sdk = process.env.MP_TEST_HARMONY_SDK_MODULE
    ? moduleRequire(process.env.MP_TEST_HARMONY_SDK_MODULE).MpSdk.createPlatform(config, signer)
    : native.create(JSON.stringify(config), async (port, json) => {
      assert.equal(port, 'device.sign')
      const signature = await signer.signDevice(JSON.parse(json).message_b64)
      return JSON.stringify({ signature_b64: signature })
    })
  t.after(() => sdk.free())
  return { sdk, paths, get signCalls() { return signCalls }, get serverError() { return serverError } }
}

test('Harmony N-API accepts an asynchronous Ed25519 device signature', { timeout: 12_000 }, async t => {
  const fixture = await startFixture(t)
  const result = await fixture.sdk.prepareLaunch('demo_harmony')
  const plan = typeof result === 'string' ? JSON.parse(result) : result
  assert.ifError(fixture.serverError)
  assert.equal(plan.app_id, appId)
  assert.equal(fixture.signCalls, 1)
  assert.deepEqual(fixture.paths, ['/v1/dist/device:register', '/v1/dist/launch:check', '/v1/dist/manifest-token:rotate'])
  await fixture.sdk.shutdown()
})

test('Harmony N-API preserves a rejected signer code and sends no rotation request', { timeout: 12_000 }, async t => {
  const fixture = await startFixture(t, Object.assign(new Error('fixture signer refused'), { code: 9020 }))
  await assert.rejects(fixture.sdk.prepareLaunch('demo_harmony'), { code: 9020 })
  assert.ifError(fixture.serverError)
  assert.equal(fixture.signCalls, 1)
  assert.deepEqual(fixture.paths, ['/v1/dist/device:register', '/v1/dist/launch:check'])
  await fixture.sdk.shutdown()
})
