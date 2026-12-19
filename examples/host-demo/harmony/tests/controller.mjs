import assert from 'node:assert/strict'
import { execFileSync } from 'node:child_process'
import { copyFile, mkdir, mkdtemp, rm, writeFile } from 'node:fs/promises'
import { createRequire } from 'node:module'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { after, before, test } from 'node:test'
import { fileURLToPath } from 'node:url'

const require = createRequire(import.meta.url)
const root = new URL('../../../../', import.meta.url)
const source = new URL('../entry/src/main/ets/host/', import.meta.url)
const appId = 'mp_app_01K99YKXYVF3ER0CQ2VP4SH0ZZ'
const ownId = '9223372036854775806'
const peer = '9007199254740993'
const messageId = '018f2be1-9a70-7000-8000-000000000001'
let stage
let HostImController
let privateImNotificationReference

before(async () => {
  stage = await mkdtemp(join(tmpdir(), 'mp-harmony-demo-controller-'))
  await mkdir(join(stage, 'node_modules/@mp/sdk'), { recursive: true })
  await mkdir(join(stage, 'node_modules/libmp_sdk_napi.so'), { recursive: true })
  await Promise.all([
    copyFile(new URL('HostImController.ets', source), join(stage, 'HostImController.ts')),
    copyFile(new URL('sdk/bindings-harmony/ets/MpSdk.ets', root), join(stage, 'MpSdk.ts')),
    copyFile(new URL('sdk/bindings-harmony/ets/types/libmp_sdk_napi/index.d.ts', root),
      join(stage, 'node_modules/libmp_sdk_napi.so/index.d.ts')),
    writeFile(join(stage, 'node_modules/@mp/sdk/index.d.ts'), "export * from '../../../MpSdk'\n"),
    writeFile(join(stage, 'HarmonySecureStorage.d.ts'),
      'export declare class HarmonySecureStorage { handlePort(port: string, req: string): string | null | undefined }\n'),
  ])
  const compiler = process.env.TSC ?? fileURLToPath(new URL('sdk/platforms/web/node_modules/.bin/tsc', root))
  execFileSync(compiler, [
    '--strict', '--target', 'ES2022', '--module', 'commonjs', '--esModuleInterop',
    '--outDir', 'build', 'HostImController.ts',
  ], { cwd: stage, stdio: 'inherit' })
  const host = require(join(stage, 'build/HostImController.js'))
  HostImController = host.HostImController
  privateImNotificationReference = host.privateImNotificationReference
})

after(async () => {
  if (stage !== undefined) await rm(stage, { recursive: true, force: true })
})

/** Isolates controller lifecycle edge cases from the separate real Auth/WSS gate. */
function fixture() {
  const calls = []
  const snapshots = []
  let listener
  const client = {
    userId: () => ownId,
    async send(conversation, id, text) { calls.push(['send', conversation, id, text]) },
    async sendStatus() { return { state: 'sent', conv_seq: '6' } },
    async history() { return { messages: [], top_conv_seq: '0' } },
    async disconnect() { calls.push(['disconnect']) },
  }
  const sdk = {
    async prepareLaunch(selector) {
      calls.push(['prepare', selector])
      return { allowed: true, app_id: appId, ticket: 'fixture-launch-ticket' }
    },
    async bindApp(id, options) {
      calls.push(['bind', id, options.launchTicket])
      return {
        readiness: () => ({ connection: 'online', im: 'caught_up' }),
        subscribeImMessages(callback) {
          listener = callback
          return { cancel: () => calls.push(['cancel']) }
        },
        im: async () => client,
      }
    },
    verifyLaunchTicket: () => 0,
    closeLaunchTicket(ticket, id) { calls.push(['close', ticket, id]) },
    async onHostLogout() { calls.push(['logout']) },
  }
  return {
    calls, snapshots, client, sdk,
    emit(event) { listener?.(event) },
    controller: new HostImController(sdk, 'demo_harmony', 'fixture-host-user', () => messageId,
      state => snapshots.push(state)),
  }
}

test('opens a signed application session, sends to the exact peer and closes only its ticket', async () => {
  const { controller, calls, snapshots } = fixture()

  await controller.open()
  await controller.selectPeer(peer)
  await controller.sendText('Hello Harmony')
  await controller.close()

  assert.ok(snapshots.some(state => state.connection === 'online' && state.userId === ownId))
  assert.deepEqual(calls, [
    ['prepare', 'demo_harmony'],
    ['bind', appId, 'fixture-launch-ticket'],
    ['send', `dm:${peer}:${ownId}`, messageId, 'Hello Harmony'],
    ['cancel'],
    ['close', 'fixture-launch-ticket', appId],
  ])
  assert.equal(snapshots.at(-1).messages.length, 0)
  assert.equal(snapshots.at(-1).userId, '')
})

test('discards an account bind that finishes after the host closes the panel', async () => {
  const { controller, calls, snapshots, sdk } = fixture()
  const original = sdk.bindApp
  const entered = Promise.withResolvers()
  const release = Promise.withResolvers()
  sdk.bindApp = async (...args) => {
    entered.resolve()
    await release.promise
    return original(...args)
  }
  const opening = controller.open()
  await entered.promise

  const closed = controller.close()
  release.resolve()
  await Promise.all([opening, closed])

  assert.equal(snapshots.at(-1).userId, '')
  assert.equal(calls.filter(([action]) => action === 'close').length, 1)
  assert.ok(!calls.some(([action]) => action === 'cancel'))
})

test('merges live messages with pending history and discards callbacks from a closed app', async () => {
  const { controller, client, emit, snapshots } = fixture()
  await controller.open()
  const pending = Promise.withResolvers()
  client.history = () => pending.promise
  const selecting = controller.selectPeer(peer)
  const conversation = `dm:${peer}:${ownId}`
  emit({ kind: 'message', conversation, conv_seq: '11', text: 'Live', outgoing: false })
  emit({ kind: 'message', conversation: `dm:3:${ownId}`, conv_seq: '21', text: 'Other', outgoing: false })

  pending.resolve({ messages: [{ conv_seq: '9', outgoing: true, text: 'History' }], top_conv_seq: '9' })
  await selecting

  assert.deepEqual(snapshots.at(-1).messages.map(row => row.sequence), ['9', '11'])
  await controller.close()
  emit({ kind: 'message', conversation, conv_seq: '12', text: 'Stale', outgoing: false })
  assert.deepEqual(snapshots.at(-1).messages, [])
})

test('reopens the existing binding and rejects malformed peer IDs without reading history', async () => {
  const { controller, calls, client } = fixture()
  let reads = 0
  client.history = async () => {
    reads++
    return { messages: [], top_conv_seq: '0' }
  }
  await controller.open()
  for (const invalid of [ownId, '0', '9223372036854775808', 'not-a-Wire2-id']) {
    await assert.rejects(controller.selectPeer(invalid), /Invalid peer/)
  }
  assert.equal(reads, 0)

  await controller.disconnect()
  await controller.reconnect()

  assert.equal(calls.filter(([action]) => action === 'prepare').length, 1)
  assert.equal(calls.filter(([action]) => action === 'bind').length, 1)
  await controller.logout()
  assert.equal(calls.at(-1)[0], 'logout')
})

test('reopens the bound private conversation from a notification and loads committed history', async () => {
  const { controller, client, sdk, snapshots } = fixture()
  const originalBind = sdk.bindApp
  let connection = 'offline'
  let openCount = 0
  sdk.bindApp = async (...args) => {
    const app = await originalBind(...args)
    app.readiness = () => ({ connection, im: connection === 'online' ? 'caught_up' : 'recovering' })
    app.im = async () => {
      openCount++
      connection = 'online'
      return client
    }
    return app
  }
  client.disconnect = async () => { connection = 'offline' }
  const reference = 'conv_01K99YKXYVF3ER0CQ2VP4SH0ZZ'
  assert.equal(privateImNotificationReference('im', reference), reference)
  assert.equal(privateImNotificationReference('other', reference), '')
  assert.equal(privateImNotificationReference('im', 'mp_ses_wrong_kind'), '')
  assert.equal(privateImNotificationReference('im', 42), '')
  client.resolvePrivatePushPeer = async received => {
    assert.equal(connection, 'online')
    assert.equal(received, reference)
    return peer
  }
  const conversation = `dm:${peer}:${ownId}`
  client.history = async requested => {
    assert.equal(requested, conversation)
    return { messages: [{ conv_seq: '8', outgoing: false, text: 'Offline' }], top_conv_seq: '8' }
  }

  await controller.open()
  await controller.disconnect()
  assert.equal(typeof controller.openPushConversation, 'function')
  assert.equal(await controller.openPushConversation(reference), peer)
  assert.equal(openCount, 2)
  assert.equal(snapshots.at(-1).conversation, conversation)
  assert.deepEqual(snapshots.at(-1).messages.map(row => row.text), ['Offline'])
  await controller.close()
})
