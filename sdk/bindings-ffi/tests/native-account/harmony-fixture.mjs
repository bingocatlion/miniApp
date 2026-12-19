// Exercises the Harmony host wrapper via a local N-API addon and actual Auth and Wire2.
import assert from 'node:assert/strict'
import { generateKeyPairSync, randomBytes, randomUUID, sign } from 'node:crypto'
import { createRequire } from 'node:module'
import { createInterface } from 'node:readline'
import { setTimeout as delay } from 'node:timers/promises'

const env = process.env
const require = createRequire(import.meta.url)
const { MpSdk } = require(env.MP_TEST_HARMONY_SDK_MODULE)
const contact = env.MP_TEST_NATIVE_CONTACT
const password = env.MP_TEST_NATIVE_PASSWORD
const appId = env.MP_TEST_NATIVE_APP
const peer = env.MP_TEST_NATIVE_MOBILE_PEER
const { privateKey, publicKey } = generateKeyPairSync('ed25519')
const input = createInterface({ input: process.stdin, terminal: false })
const responses = input[Symbol.asyncIterator]()
let sdk
let messages
let decisions = 0
let completedUser

/** Waits for a real callback or durable outbox update without exposing credentials. */
async function waitFor(read, reason) {
  const until = Date.now() + 10_000
  do {
    const result = await read()
    if (result !== undefined) return result
    await delay(25)
  } while (Date.now() < until)
  assert.fail(`unconfirmed ${reason}`)
}

/** Creates a UUIDv7 mutation correlation ID using the current time and random bits. */
function requestId() {
  const suffix = randomUUID().slice(14)
  const time = Date.now().toString(16).padStart(12, '0')
  return `${time.slice(0, 8)}-${time.slice(8)}-7${suffix.slice(1)}`
}

try {
  sdk = MpSdk.createPlatform({
    base_url: env.MP_TEST_NATIVE_DIST_ORIGIN,
    auth_issuer: env.MP_TEST_NATIVE_AUTH_ORIGIN,
    host_key: env.MP_TEST_NATIVE_HOST_KEY,
    host_secret: env.MP_TEST_NATIVE_HOST_SECRET,
    storage_root: env.MP_TEST_NATIVE_STORAGE,
    device_id: 'harmony-native-account-fixture',
    device_public_key_b64: publicKey.export({ format: 'jwk' }).x,
    native_account: true,
    im: {
      app_ref: appId,
      noise_private_key_b64: randomBytes(32).toString('base64url'),
      expected_gateway: env.MP_TEST_NATIVE_MOBILE_WIRE,
    },
  }, {
    async signDevice(message) {
      return sign(null, Buffer.from(message, 'base64url'), privateKey).toString('base64url')
    },
  }, undefined, undefined, {
    async decide(prompt) {
      assert.equal(typeof prompt.app.name, 'string')
      assert.deepEqual(prompt.scopes.map(scope => scope.scope), ['im.session'])
      decisions += 1
      return decisions === 1 ? { decision: 'deny' } : { decision: 'approve', granted_scopes: ['im.session'] }
    },
  })
  assert.equal(typeof sdk.requestNativeOtp, 'function', 'Harmony must expose native account OTP')
  const first = await sdk.prepareLaunch(appId)
  assert.ok(first.allowed && first.ticket)
  await assert.rejects(sdk.bindApp(appId, { launchTicket: first.ticket }), { code: 9011 })
  assert.equal(await sdk.requestNativeOtp(contact, 'register'), 600)
  process.stdout.write('native-account-control:code\n')
  const { value: otp, done } = await responses.next()
  assert.ok(!done && /^[0-9]{6}$/.test(otp))
  const user = await sdk.registerNativeAccount(contact, 'email', password, otp)
  assert.match(user, /^mp_usr_[A-Z0-9]{26}$/)
  assert.equal((await sdk.bindApp(appId, { launchTicket: first.ticket })).userRef(), user)
  await sdk.onHostLogout()
  assert.equal(sdk.verifyLaunchTicket(first.ticket, appId), 1302)

  const second = await sdk.prepareLaunch(appId)
  assert.ok(second.allowed && second.ticket)
  await assert.rejects(sdk.loginNativeAccount(contact, { password, otp }), { code: 1001 })
  assert.equal(await sdk.loginNativeAccount(contact, { password }), user)
  const app = await sdk.bindApp(appId, { launchTicket: second.ticket })
  assert.equal(app.userRef(), user)
  await assert.rejects(app.im(), { code: 3413 })
  await assert.rejects(app.imWithConsent(), { code: 9003 })
  const client = await app.imWithConsent()
  assert.equal(decisions, 2)
  const local = client.userId()
  assert.match(local, /^[1-9][0-9]*$/)
  assert.notEqual(local, peer)
  const conversation = BigInt(local) < BigInt(peer) ? `dm:${local}:${peer}` : `dm:${peer}:${local}`
  const events = []
  messages = app.subscribeImMessages(event => events.push(event))
  const id = requestId()
  await client.send(conversation, id, 'harmony to peer')
  const receipt = await waitFor(async () => {
    const status = await client.sendStatus(id)
    assert.notEqual(status?.state, 'rejected')
    return status?.state === 'sent' ? status : undefined
  }, 'send receipt')
  assert.equal(receipt.conv_seq, '1')
  const incoming = await waitFor(
    () => events.find(event => event.kind === 'message' && !event.outgoing), 'committed reply')
  assert.equal(incoming.conversation, conversation)
  assert.equal(incoming.conv_seq, '2')
  assert.equal(incoming.author_user_id, peer)
  assert.equal(incoming.text, 'peer to harmony')
  await sdk.onHostLogout()
  assert.throws(() => client.userId(), { code: 9010 })
  completedUser = user
} finally {
  messages?.cancel()
  await sdk?.shutdown()
  input.close()
}
process.stdout.write(`native-account-control:user:${completedUser}\n`)
