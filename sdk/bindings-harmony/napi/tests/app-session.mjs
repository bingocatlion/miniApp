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
const userRef = 'mp_usr_0000000000000000000000001A'
const deviceRef = 'mp_dk_0000000000000000000000000V'
const hostUserToken = `mphu_${'A'.repeat(43)}`
const require = createRequire(import.meta.url)

/** Runs real platform SDK admission against isolated, proof-verifying loopback fixtures. */
async function hostFixture(t, beforeSign) {
  const { publicKey, privateKey } = generateKeyPairSync('ed25519')
  const publicKeyB64 = publicKey.export({ format: 'jwk' }).x
  const challenge = Buffer.alloc(32, 9)
  const expectedProof = Buffer.concat([challenge, Buffer.from('https://127.0.0.1')])
  const requests = []
  let serviceError
  let launches = 0
  const service = createServer(async (request, response) => {
    try {
      assert.equal(request.method, 'POST')
      assert.ok(request.headers['x-host-sign'])
      let bytes = ''
      for await (const chunk of request) bytes += chunk
      const input = JSON.parse(bytes)
      requests.push(request.url)
      let data
      switch (request.url) {
        case '/v1/dist/device:register':
          assert.deepEqual([input.platform, input.public_key], ['harmony', publicKeyB64])
          data = { device_key_ref: deviceRef, manifest_token: `mpmt_${'A'.repeat(43)}`,
            manifest_token_expires_at: '2040-01-01T00:00:00Z' }
          break
        case '/v1/dist/launch:check':
          assert.equal(input.app_id, 'demo_harmony')
          launches++
          data = { allowed: true, app_id: appId, path: 'pages/index',
            launch_ticket: `mplt_${Buffer.alloc(32, launches).toString('base64url')}`,
            ticket_expires_at: '2040-01-01T00:00:00Z', capabilities: [], scopes: [],
            allowed_domains: { request: [], upload: [], download: [], socket: [] } }
          break
        case '/oauth2/device:challenge':
          assert.equal(input.device_key_ref, deviceRef)
          data = { challenge: challenge.toString('base64url'), expires_in: 60 }
          break
        case '/oauth2/device:session':
          assert.equal(input.challenge, challenge.toString('base64url'))
          assert.equal(input.device_key_ref, deviceRef)
          assert.ok(input.host_user_token === hostUserToken)
          assert.ok(verify(null, expectedProof, publicKey, Buffer.from(input.signature, 'base64url')))
          data = { device_session: `mpdv_${'A'.repeat(43)}`, expires_in: 86400, user_ref: userRef }
          break
        default:
          assert.fail('unexpected platform request')
      }
      response.writeHead(200, { 'content-type': 'application/json' }).end(JSON.stringify({ code: 0, data }))
    } catch (error) {
      serviceError = error
      response.writeHead(500).end()
    }
  })
  await new Promise(resolve => service.listen(0, '127.0.0.1', resolve))
  t.after(() => new Promise(resolve => service.close(resolve)))
  const storage = await mkdtemp(join(tmpdir(), 'mp-harmony-app-session-'))
  t.after(() => rm(storage, { recursive: true, force: true }))
  const { MpSdk } = require(process.env.MP_TEST_HARMONY_SDK_MODULE)
  const sdk = MpSdk.createPlatform({
    base_url: `http://127.0.0.1:${service.address().port}`, host_key: `hk_${'A'.repeat(24)}`,
    host_secret: 'A'.repeat(43), storage_root: storage, device_id: 'harmony-app-session-fixture',
    device_public_key_b64: publicKeyB64,
  }, {
    async signDevice(message) {
      await nextTurn()
      const proof = Buffer.from(message, 'base64url')
      assert.deepEqual(proof, expectedProof)
      await beforeSign?.()
      return sign(null, proof, privateKey).toString('base64url')
    },
  })
  t.after(() => sdk.free())
  const launch = await sdk.prepareLaunch('demo_harmony')
  assert.ifError(serviceError)
  assert.equal(launch.app_id, appId)
  return { sdk, launch, requests, get serviceError() { return serviceError } }
}

test('binds the admitted Harmony application through the enrolled device signer', { timeout: 12_000 }, async t => {
  // given a real Harmony launch and a mapped host user credential
  const fixture = await hostFixture(t)
  const { sdk, launch, requests } = fixture
  assert.equal(sdk.verifyLaunchTicket(launch.ticket, appId), 0)

  // when the native SDK binds the exact launch to the proved device account
  assert.equal(typeof sdk.bindApp, 'function', 'the Harmony host must expose async AppSession binding')
  const session = await sdk.bindApp(appId, { launchTicket: launch.ticket, hostUserToken })

  // then a scoped session reports the account that Auth issued
  assert.ifError(fixture.serviceError)
  assert.equal(session.appId, appId)
  assert.equal(session.userRef(), userRef)
  assert.equal(session.readiness().account, 'authenticated')
  assert.deepEqual(requests, [
    '/v1/dist/device:register', '/v1/dist/launch:check', '/oauth2/device:challenge', '/oauth2/device:session',
  ])
  await sdk.shutdown()
})

test('refuses opening IM for an app without authorized Wire2 configuration', { timeout: 12_000 }, async t => {
  const { sdk, launch } = await hostFixture(t)
  const app = await sdk.bindApp(appId, { launchTicket: launch.ticket, hostUserToken })

  assert.equal(typeof app.im, 'function', 'the Harmony host must expose typed AppSession IM')
  await assert.rejects(app.im(), { code: 9012 })

  assert.equal(app.readiness().im, 'disabled')
  if (process.env.MP_TEST_HARMONY_EXPECT_IM !== undefined) {
    assert.equal(sdk.readiness().modules.includes('MPIM'), process.env.MP_TEST_HARMONY_EXPECT_IM === '1')
  }
  await sdk.shutdown()
})

test('refuses typed P2P when the exact ticket has no P2P grant', { timeout: 12_000 }, async t => {
  const { sdk, launch } = await hostFixture(t)
  const app = await sdk.bindApp(appId, { launchTicket: launch.ticket, hostUserToken })

  assert.equal(typeof app.p2p, 'function', 'a feature-independent wrapper must preserve the native error')
  const compiled = sdk.readiness().modules.includes('MPP2P')
  await assert.rejects(app.p2p(), { code: compiled ? 3004 : 9012 })
  if (process.env.MP_TEST_HARMONY_EXPECT_P2P !== undefined) {
    assert.equal(compiled, process.env.MP_TEST_HARMONY_EXPECT_P2P === '1')
  }
  await sdk.shutdown()
})

test('rejects unsupported or malformed Wire2 configuration on the selected native slice', async t => {
  const storage = await mkdtemp(join(tmpdir(), 'mp-harmony-im-config-'))
  t.after(() => rm(storage, { recursive: true, force: true }))
  const { publicKey } = generateKeyPairSync('ed25519')
  const { MpSdk } = require(process.env.MP_TEST_HARMONY_SDK_MODULE)
  const config = {
    base_url: 'http://127.0.0.1:1', host_key: `hk_${'A'.repeat(24)}`, host_secret: 'A'.repeat(43),
    storage_root: storage, device_id: 'harmony-im-config-fixture', device_public_key_b64: publicKey.export({ format: 'jwk' }).x,
  }
  const signer = { signDevice: async () => assert.fail('configuration cannot invoke the device signer') }
  const unconfigured = MpSdk.createPlatform(config, signer)
  const selected = unconfigured.readiness().modules.includes('MPIM')
  unconfigured.free()

  assert.throws(() => MpSdk.createPlatform({
    ...config, im: { app_ref: 'fixture', noise_private_key_b64: 'invalid-length' },
  }, signer), { code: selected ? 1001 : 9012 })
})

test('rejects a foreign app ID before invoking the account proof port', { timeout: 12_000 }, async t => {
  const { sdk, launch, requests } = await hostFixture(t)
  const foreignAppId = 'mp_app_01K99YKXYVF3ER0CQ2VP4SH0ZY'

  await assert.rejects(sdk.bindApp(foreignAppId, { launchTicket: launch.ticket, hostUserToken }), error => {
    assert.equal(error.code, 1302)
    assert.equal(JSON.parse(error.failJson).details.reason, 'ticket_mismatch')
    return true
  })

  assert.equal(requests.length, 2)
  assert.equal(sdk.verifyLaunchTicket(launch.ticket, appId), 0)
  await sdk.shutdown()
})

test('closes only the exact launch when two containers use the same canonical app', { timeout: 12_000 }, async t => {
  const { sdk, launch } = await hostFixture(t)
  const first = await sdk.bindApp(appId, { launchTicket: launch.ticket, hostUserToken })
  const secondLaunch = await sdk.prepareLaunch('demo_harmony')
  const second = await sdk.bindApp(appId, { launchTicket: secondLaunch.ticket, hostUserToken })
  const foreignAppId = 'mp_app_01K99YKXYVF3ER0CQ2VP4SH0ZY'
  assert.throws(() => sdk.closeLaunchTicket(launch.ticket, foreignAppId), { code: 1302 })
  assert.equal(first.userRef(), userRef)

  sdk.closeLaunchTicket(launch.ticket, appId)

  assert.equal(sdk.verifyLaunchTicket(launch.ticket, appId), 1302)
  assert.throws(() => first.userRef(), { code: 9010 })
  assert.equal(second.userRef(), userRef)
  assert.ok(sdk.ticketOf(appId) === secondLaunch.ticket)
  await sdk.shutdown()
})

test('unbinds the application and clears its session authority', { timeout: 12_000 }, async t => {
  const { sdk, launch } = await hostFixture(t)
  const app = await sdk.bindApp(appId, { launchTicket: launch.ticket, hostUserToken })

  await sdk.unbindApp(appId, true)

  assert.equal(sdk.readiness().account, 'unbound')
  assert.equal(sdk.verifyLaunchTicket(launch.ticket, appId), 1302)
  assert.throws(() => app.readiness(), { code: 9010 })
  await sdk.shutdown()
})

test('revokes every launch and bound handle when the host account logs out', { timeout: 12_000 }, async t => {
  const { sdk, launch } = await hostFixture(t)
  const first = await sdk.bindApp(appId, { launchTicket: launch.ticket, hostUserToken })
  const secondLaunch = await sdk.prepareLaunch('demo_harmony')
  const second = await sdk.bindApp(appId, { launchTicket: secondLaunch.ticket, hostUserToken })

  await sdk.onHostLogout()

  assert.equal(sdk.readiness().account, 'unbound')
  assert.equal(sdk.ticketOf(appId), '')
  assert.equal(sdk.verifyLaunchTicket(launch.ticket, appId), 1302)
  assert.equal(sdk.verifyLaunchTicket(secondLaunch.ticket, appId), 1302)
  assert.throws(() => first.userRef(), { code: 9010 })
  assert.throws(() => second.userRef(), { code: 9010 })
  await sdk.shutdown()
})

test('propagates signer refusal without publishing a Harmony app session', { timeout: 12_000 }, async t => {
  const { sdk, launch, requests } = await hostFixture(t, () => {
    throw Object.assign(new Error('test signer refused'), { code: 9020 })
  })

  await assert.rejects(sdk.bindApp(appId, { launchTicket: launch.ticket, hostUserToken }), { code: 9020 })

  assert.ok(!requests.includes('/oauth2/device:session'))
  assert.equal(sdk.readiness().account, 'unbound')
  await sdk.shutdown()
})

test('does not publish a handle after its launch closes during device proof', { timeout: 12_000 }, async t => {
  const started = Promise.withResolvers()
  const release = Promise.withResolvers()
  t.after(() => release.resolve())
  const fixture = await hostFixture(t, () => {
    started.resolve()
    return release.promise
  })
  const { sdk, launch } = fixture
  const refused = assert.rejects(sdk.bindApp(appId, { launchTicket: launch.ticket, hostUserToken }), { code: 1302 })
  await started.promise

  sdk.closeLaunchTicket(launch.ticket, appId)
  release.resolve()

  await refused
  assert.ifError(fixture.serviceError)
  assert.equal(sdk.readiness().account, 'unbound')
  assert.equal(sdk.verifyLaunchTicket(launch.ticket, appId), 1302)
  await sdk.shutdown()
})

test('shuts down a binding awaiting an asynchronous device signature', { timeout: 12_000 }, async t => {
  const started = Promise.withResolvers()
  const release = Promise.withResolvers()
  t.after(() => release.resolve())
  const { sdk, launch, requests } = await hostFixture(t, () => {
    started.resolve()
    return release.promise
  })
  const rejected = assert.rejects(sdk.bindApp(appId, {
    launchTicket: launch.ticket, hostUserToken,
  }), { code: 9010 })
  await started.promise

  await sdk.shutdown()

  await rejected
  release.resolve()
  await nextTurn()
  assert.ok(!requests.includes('/oauth2/device:session'))
  await assert.rejects(sdk.bindApp(appId, { launchTicket: launch.ticket, hostUserToken }), { code: 9010 })
})
