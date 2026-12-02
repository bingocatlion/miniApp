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

/** Writes the fixture protocol without disclosing its authentication material. */
function report(event, payload) {
  process.stdout.write(`BOUND_P2P_${event} ${payload}\n`)
}

/** Reads a peer coordinate as a decimal string, retaining i64 precision. */
function decode(line) {
  return JSON.parse(line, (key, value, context) => (
    (key === 'app_id' || key === 'account_id' || key === 'device_id') && typeof value === 'number'
      ? context.source : value
  ))
}

/** Emits the exact wire integers needed by the preexisting Rust process fixture. */
function encodePeer(peer) {
  return JSON.stringify(peer, (key, value) => (
    key === 'app_id' || key === 'account_id' || key === 'device_id' ? JSON.rawJSON(value) : value
  ))
}

/** Observes authenticated events and deliveries before the process fixture deadline. */
async function waitFor(read, label) {
  const deadline = Date.now() + 15_000
  do {
    const value = await read()
    if (value !== undefined) return value
    await delay(20)
  } while (Date.now() < deadline)
  throw new Error(`Harmony P2P fixture timed out waiting for ${label}`)
}

const onlinePayload = Buffer.alloc(1024, 0x6e).toString('base64')
const offlinePayload = Buffer.alloc(1024, 0x71).toString('base64')

/** Pulls without acknowledging for either of the exercised host entry points. */
async function pullMailbox(client, demoModule) {
  return demoModule ? client.syncMailbox() : (await client.mailboxSync(10)).items()
}

/** Exercises direct Iroh and real mailbox replay using one bound app and independent device. */
async function drive() {
  const input = createInterface({ input: process.stdin, crlfDelay: Infinity })
  const messages = input[Symbol.asyncIterator]()
  const first = await messages.next()
  assert.ok(!first.done, 'missing private fixture input')
  const fixture = decode(first.value)
  const { MpSdk } = require(process.env.MP_TEST_HARMONY_SDK_MODULE)
  const storage = await mkdtemp(join(tmpdir(), 'mp-harmony-p2p-'))
  const publicKey = Buffer.from(fixture.signer_public_key).toString('base64url')
  const key = createPrivateKey({
    key: { kty: 'OKP', crv: 'Ed25519', x: publicKey, d: Buffer.from(fixture.signer_seed).toString('base64url') },
    format: 'jwk',
  })
  const sdk = MpSdk.createPlatform({
    base_url: fixture.origin,
    host_key: fixture.host_key,
    host_secret: fixture.host_secret,
    storage_root: storage,
    device_id: `harmony-p2p-${randomUUID()}`,
    device_public_key_b64: publicKey,
    im: {
      app_ref: fixture.wire_app_ref,
      noise_private_key_b64: Buffer.from(fixture.noise_key).toString('base64url'),
      expected_gateway: fixture.wire_endpoint ?? undefined,
    },
  }, {
    async signDevice(message) {
      return sign(null, Buffer.from(message, 'base64url'), key).toString('base64url')
    },
  })
  try {
    const demoModule = process.env.MP_TEST_HARMONY_P2P_DEMO_MODULE
    let launch
    let client
    if (demoModule) {
      const { HostP2pSession } = require(demoModule)
      client = await HostP2pSession.bind(sdk, fixture.app_id, fixture.host_user_token)
    } else {
      launch = await sdk.prepareLaunch(fixture.app_id)
      assert.ok(launch.allowed && launch.ticket)
      const app = await sdk.bindApp(launch.app_id, {
        launchTicket: launch.ticket,
        hostUserToken: fixture.host_user_token,
      })
      client = await app.p2p()
    }
    const peer = await client.listen()
    assert.deepEqual(await client.listen(), peer)
    report('LISTENER', encodePeer(peer))
    let connection
    let watch
    try {
      const events = []
      for await (const line of messages) {
        const command = decode(line)
        if (command.action === 'peer_event') {
          watch ??= client.onPeer(event => events.push(event))
          const kind = command.found ? 'found' : 'lost'
          await waitFor(() => {
            const terminal = events.find(event => event.kind === 'closed')
            assert.equal(terminal, undefined, 'peer stream closed prematurely')
            return events.find(event => event.kind === kind &&
              event.peer.id.endpoint_id === command.peer.endpoint_id)
          }, kind)
          report('PEER_EVENT', String(command.found))
        } else if (command.action === 'send') {
          const discovered = await client.discover()
          assert.ok(discovered.some(item => item.id.endpoint_id === command.peer.endpoint_id &&
            item.id.account_id === command.peer.account_id && !item.same_user))
          if (demoModule) {
            await client.connect(command.peer)
            connection = client
            await assert.rejects(connection.send('QR=='), /Invalid Base64 ciphertext/)
          } else {
            await assert.rejects(client.connect({ ...command.peer, device_id: '+1' }), { code: 1001 })
            connection = await client.connect(command.peer)
            for (const invalid of ['', 'QQ', 'QR==', ' QQ== ', Buffer.alloc(65537).toString('base64')]) {
              await assert.rejects(connection.send(invalid), { code: 1001 })
            }
          }
          const receipt = await connection.send(onlinePayload)
          assert.equal(receipt.delivery, 'sent')
          report('SENT', receipt.trace_id)
        } else if (command.action === 'receive') {
          const ciphertext = await waitFor(async () => {
            const received = await client.receive()
            if (!received.length) return undefined
            assert.equal(received.length, 1)
            return received[0]
          }, 'certified delivery')
          assert.equal(ciphertext.endpoint_id, command.peer.endpoint_id)
          assert.equal(ciphertext.encrypted_payload_b64, onlinePayload)
          report('RECEIVED', ciphertext.trace_id)
        } else if (command.action === 'send_offline') {
          const receipt = await connection.send(offlinePayload)
          assert.equal(receipt.delivery, 'queued')
          report('QUEUED', receipt.trace_id)
        } else if (command.action === 'check_mailbox_empty') {
          assert.deepEqual(await pullMailbox(client, demoModule), [])
          report('MAILBOX_EMPTY', '')
        } else if (command.action === 'sync_mailbox') {
          const first = demoModule ? await client.syncMailbox() : await client.mailboxSync(10)
          const replay = demoModule ? await client.syncMailbox() : await client.mailboxSync(10)
          const items = demoModule ? replay : replay.items()
          assert.equal(items.length, 1)
          assert.deepEqual(demoModule ? first : first.items(), items)
          assert.equal(items[0].trace_id, command.trace_id)
          assert.equal(items[0].encrypted_payload_b64, offlinePayload)
          if (!demoModule) await assert.rejects(first.acknowledge(), { code: 9010 })
          const ack = demoModule ? await client.acknowledgeMailbox() : await replay.acknowledge()
          assert.deepEqual(ack, { deleted_item_ids: [items[0].item_id], missing_item_ids: [] })
          assert.deepEqual(await pullMailbox(client, demoModule), [])
          report('MAILBOX_SYNC', command.trace_id)
        } else if (command.action === 'unbind') {
          watch?.cancel()
          watch?.cancel()
          if (demoModule) {
            client.close()
            await assert.rejects(client.discover(), /P2P session is closed/)
          } else {
            if (connection !== undefined) {
              await connection.close()
              await assert.rejects(connection.send(onlinePayload), { code: 9010 })
            }
            sdk.closeLaunchTicket(launch.ticket, launch.app_id)
            await assert.rejects(client.discover(), { code: 9010 })
            assert.throws(() => client.onPeer(() => {}), { code: 9010 })
          }
          break
        } else {
          assert.fail('unexpected Harmony P2P command')
        }
      }
    } finally {
      watch?.cancel()
    }
  } finally {
    try {
      await sdk.shutdown()
    } finally {
      sdk.free()
      input.close()
      await rm(storage, { recursive: true, force: true })
    }
  }
}

try {
  await drive()
} catch (error) {
  report('ERROR', typeof error.code === 'number' ? `SDK ${error.code}` : String(error.message))
  process.exitCode = 1
}
