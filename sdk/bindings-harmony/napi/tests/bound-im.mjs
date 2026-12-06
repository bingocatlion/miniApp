#!/usr/bin/env node
import assert from 'node:assert/strict'
import { createPrivateKey, randomUUID, sign } from 'node:crypto'
import { mkdtemp, rm } from 'node:fs/promises'
import { createRequire } from 'node:module'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { createInterface } from 'node:readline'
import { setTimeout as delay } from 'node:timers/promises'

const require = createRequire(import.meta.url)
const marker = 'HARMONY_NAPI_IM'

/** Writes the fixture protocol without exposing its input authority. */
function report(event, payload = '') {
  process.stdout.write(`${marker}_${event} ${payload}\n`)
}

/** Converts a fixture sequence only after verifying exact numeric representation. */
function fixtureSeq(sequence) {
  const number = Number(sequence)
  assert.ok(Number.isSafeInteger(number) && BigInt(number) === BigInt(sequence))
  return number
}

/** Observes a real network or outbox transition bounded by the local fixture deadline. */
async function waitFor(read, label) {
  const deadline = Date.now() + 12_000
  do {
    const value = await read()
    if (value !== undefined) return value
    await delay(20)
  } while (Date.now() < deadline)
  throw new Error(`Harmony SDK fixture timed out waiting for ${label}`)
}

/** Uses the test fixture's independently seeded device key to sign the SDK challenge. */
function deviceSigner(fixture) {
  const x = Buffer.from(fixture.signer_public_key).toString('base64url')
  const key = createPrivateKey({
    key: { kty: 'OKP', crv: 'Ed25519', x, d: Buffer.from(fixture.signer_seed).toString('base64url') },
    format: 'jwk',
  })
  return {
    publicKey: x,
    signer: {
      async signDevice(message) {
        return sign(null, Buffer.from(message, 'base64url'), key).toString('base64url')
      },
    },
  }
}

/** Runs one true host instance against the Auth and Wire2 fixture for its supplied account. */
async function drive() {
  const input = createInterface({ input: process.stdin, crlfDelay: Infinity })
  const messages = input[Symbol.asyncIterator]()
  const first = await messages.next()
  assert.ok(!first.done, 'missing private fixture input')
  const fixture = JSON.parse(first.value)
  const storage = await mkdtemp(join(tmpdir(), 'mp-harmony-wire2-'))
  const { MpSdk } = require(process.env.MP_TEST_HARMONY_SDK_MODULE)
  const { publicKey, signer } = deviceSigner(fixture)
  const sdk = MpSdk.createPlatform({
    base_url: fixture.origin,
    host_key: fixture.host_key,
    host_secret: fixture.host_secret,
    storage_root: storage,
    device_id: `harmony-wss-${randomUUID()}`,
    device_public_key_b64: publicKey,
    im: {
      app_ref: fixture.wire_app_ref,
      noise_private_key_b64: Buffer.from(fixture.noise_key).toString('base64url'),
      expected_gateway: fixture.wire_endpoint ?? undefined,
    },
  }, signer)
  let readinessTimer
  let subscription
  try {
    if (process.env.MP_TEST_HARMONY_DEMO_MODULE) {
      const { driveDemo } = await import('../../../../examples/host-demo/harmony/tests/drive-wss.mjs')
      const { HostImController, privateImNotificationReference } = require(process.env.MP_TEST_HARMONY_DEMO_MODULE)
      await driveDemo(HostImController, sdk, fixture, messages, {
        report, fixtureSeq, waitFor, privateImNotificationReference,
      })
      return
    }
    const launch = await sdk.prepareLaunch(fixture.app_id)
    assert.ok(launch.allowed && launch.ticket)
    const app = await sdk.bindApp(launch.app_id, {
      launchTicket: launch.ticket,
      hostUserToken: fixture.host_user_token,
    })
    assert.ok(sdk.readiness().modules.includes('MPIM'))
    subscription = app.subscribeImMessages(event => {
      if (event.kind === 'history_required') {
        process.exitCode = 1
        input.close()
      }
      if (event.kind === 'message' && !event.outgoing) {
        report('MESSAGE', JSON.stringify({
          conversation: event.conversation, seq: fixtureSeq(event.conv_seq), text: event.text,
        }))
      }
    })
    let client = await app.im()
    assert.match(client.userId(), /^[1-9][0-9]*$/)
    await waitFor(() => app.readiness().im === 'caught_up' ? true : undefined, 'initial catch-up')
    report('READY')
    let pushReference
    readinessTimer = setInterval(() => {
      const health = app.readiness()
      if (health.connection === 'offline' && health.im === 'recovering') {
        clearInterval(readinessTimer)
        report('OFFLINE')
      }
    }, 20)

    for await (const line of { [Symbol.asyncIterator]: () => messages }) {
      const action = JSON.parse(line)
      if (action.action === 'send') {
        await client.send(action.conversation, action.id, action.text)
        const seq = await waitFor(async () => {
          const status = await client.sendStatus(action.id)
          assert.notEqual(status?.state, 'rejected')
          return status?.state === 'sent' ? fixtureSeq(status.conv_seq) : undefined
        }, 'send receipt')
        report('SENT', seq)
      } else if (action.action === 'reconnect') {
        client = await app.im()
        await waitFor(() => app.readiness().im === 'caught_up' ? true : undefined, 'reconnect catch-up')
      } else if (action.action === 'history') {
        const page = await client.history(action.conversation, 5)
        await client.disconnect()
        await waitFor(() => app.readiness().connection === 'offline' ? true : undefined, 'explicit disconnect')
        client = await app.im()
        await waitFor(() => app.readiness().im === 'caught_up' ? true : undefined, 'explicit reconnect')
        report('HISTORY', JSON.stringify(page.messages.map(message => fixtureSeq(message.conv_seq))))
      } else if (action.action === 'verify-push') {
        const available = typeof client.registerPushToken === 'function'
          && typeof client.resolvePrivatePushPeer === 'function'
        report('PUSH_API', String(available))
        if (!available) continue
        pushReference = action.session_ref
        const user = client.userId()
        assert.ok(action.participants.includes(user))
        const peer = action.participants.find(id => id !== user)
        assert.equal(await client.resolvePrivatePushPeer(pushReference), peer)
        assert.equal(await client.resolvePrivatePushPeer(action.unknown_ref), null)
        await assert.rejects(client.resolvePrivatePushPeer('mp_ses_wrong_kind'))
        await client.registerPushToken('harmony', action.token)
        report('PUSH_REGISTERED', user)
      } else if (action.action === 'rotate-push') {
        await client.registerPushToken('harmony', action.token)
        report('PUSH_ROTATED')
      } else if (action.action === 'logout') {
        clearInterval(readinessTimer)
        await sdk.onHostLogout()
        await assert.rejects(client.history(action.conversation, 5), { code: 9010 })
        assert.throws(() => client.userId(), { code: 9010 })
        assert.throws(() => app.subscribeImMessages(() => {}), { code: 9010 })
        if (pushReference !== undefined) {
          await assert.rejects(client.resolvePrivatePushPeer(pushReference), { code: 9010 })
          await assert.rejects(client.registerPushToken('harmony', 'after-logout'), { code: 9010 })
        }
        report('LOGOUT')
      } else if (action.action === 'unbind') {
        clearInterval(readinessTimer)
        await sdk.unbindApp(launch.app_id, true)
        assert.throws(() => app.readiness(), { code: 9010 })
        break
      } else {
        assert.fail('unexpected native fixture action')
      }
    }
  } finally {
    clearInterval(readinessTimer)
    subscription?.cancel()
    subscription?.cancel()
    await sdk.shutdown().finally(() => sdk.free())
    input.close()
    await rm(storage, { recursive: true, force: true })
  }
}

try {
  await drive()
} catch (error) {
  process.stderr.write(`Harmony host IM probe failed (code ${error.code ?? 'fixture'}).\n`)
  process.exitCode = 1
}
