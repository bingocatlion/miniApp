import assert from 'node:assert/strict'
import { execFileSync } from 'node:child_process'
import { copyFile, mkdir, mkdtemp, rm, writeFile } from 'node:fs/promises'
import { createRequire } from 'node:module'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { after, before, test } from 'node:test'
import { fileURLToPath } from 'node:url'

const root = new URL('../../../../', import.meta.url)
const source = new URL('../entry/src/main/ets/host/', import.meta.url)
const require = createRequire(import.meta.url)
let stage
let HostP2pSession
let HostP2pController

before(async () => {
  stage = await mkdtemp(join(tmpdir(), 'mp-harmony-p2p-session-'))
  await mkdir(join(stage, 'node_modules/@mp/sdk'), { recursive: true })
  await mkdir(join(stage, 'node_modules/libmp_sdk_napi.so'), { recursive: true })
  await Promise.all([
    copyFile(new URL('HostP2pSession.ets', source), join(stage, 'HostP2pSession.ts')),
    copyFile(new URL('HostP2pController.ets', source), join(stage, 'HostP2pController.ts')),
    copyFile(new URL('HostP2pPayload.ets', source), join(stage, 'HostP2pPayload.ts')),
    copyFile(new URL('sdk/bindings-harmony/ets/MpSdk.ets', root), join(stage, 'MpSdk.ts')),
    copyFile(new URL('sdk/bindings-harmony/ets/types/libmp_sdk_napi/index.d.ts', root),
      join(stage, 'node_modules/libmp_sdk_napi.so/index.d.ts')),
    writeFile(join(stage, 'node_modules/@mp/sdk/index.d.ts'), "export * from '../../../MpSdk'\n"),
    writeFile(join(stage, 'HarmonySecureStorage.d.ts'),
      'export declare class HarmonySecureStorage { handlePort(port: string, req: string): string | null | undefined }\n'),
  ])
  const tsc = process.env.TSC ?? fileURLToPath(new URL('sdk/platforms/web/node_modules/.bin/tsc', root))
  execFileSync(tsc, ['--strict', '--target', 'ES2022', '--module', 'commonjs', '--esModuleInterop',
    '--outDir', 'build', 'HostP2pController.ts'], { cwd: stage, stdio: 'inherit' })
  HostP2pSession = require(join(stage, 'build/HostP2pSession.js')).HostP2pSession
  HostP2pController = require(join(stage, 'build/HostP2pController.js')).HostP2pController
})

after(async () => {
  if (stage !== undefined) await rm(stage, { recursive: true, force: true })
})

/** Supplies controllable host resources while the loopback test verifies the actual native stack. */
function fixture() {
  const calls = []
  const id = 'mp_app_01K99YKXYVF3ER0CQ2VP4SH0ZZ'
  const ticket = 'fixture-p2p-ticket'
  const peer = { app_id: '42', account_id: '9223372036854775800', device_id: '9007199254740993', endpoint_id: 'node' }
  const client = {
    listen: async () => peer,
    mailboxSync: async () => ({
      items: () => [{ item_id: 'queued-item' }],
      async acknowledge() {
        calls.push(['ack', 'queued-item'])
        return { deleted_item_ids: ['queued-item'], missing_item_ids: [] }
      },
    }),
  }
  const app = { userRef: () => 'mpu_fixture', p2p: async () => client }
  const sdk = {
    async prepareLaunch(selector) {
      calls.push(['prepare', selector])
      return { allowed: true, app_id: id, ticket }
    },
    verifyLaunchTicket() { return 0 },
    async bindApp(id, options) {
      calls.push(['bind', id, options.launchTicket, options.hostUserToken])
      return app
    },
    closeLaunchTicket(ticket, id) { calls.push(['close', ticket, id]) },
  }
  return { sdk, calls, client, app, id, ticket, peer }
}

test('binds the admitted P2P application and closes only its retained ticket', async () => {
  const { sdk, calls, id, ticket, peer } = fixture()
  const session = await HostP2pSession.bind(sdk, 'demo_harmony', 'fixture-user')
  assert.deepEqual(await session.listen(), peer)
  session.close()
  session.close()
  await assert.rejects(session.listen(), /P2P session is closed/)
  assert.deepEqual(calls, [
    ['prepare', 'demo_harmony'], ['bind', id, ticket, 'fixture-user'], ['close', ticket, id],
  ])
})

test('a refused capability releases the admitted ticket without returning a P2P handle', async () => {
  const { sdk, calls, id, ticket, app } = fixture()
  app.p2p = async () => { throw Object.assign(new Error('missing P2P grant'), { code: 3004 }) }
  await assert.rejects(HostP2pSession.bind(sdk, 'demo_harmony', 'fixture-user'), { code: 3004 })
  assert.deepEqual(calls.at(-1), ['close', ticket, id])
})

test('pulling does not acknowledge and a failed acknowledgement keeps the exact current batch', async () => {
  const { sdk, client, calls } = fixture()
  const pull = client.mailboxSync
  let failFirst = true
  client.mailboxSync = async () => {
    const batch = await pull()
    const acknowledge = batch.acknowledge
    batch.acknowledge = async () => {
      if (failFirst) {
        failFirst = false
        throw new Error('connection interrupted')
      }
      return acknowledge()
    }
    return batch
  }
  const session = await HostP2pSession.bind(sdk, 'demo_harmony', 'fixture-user')
  await assert.rejects(session.acknowledgeMailbox(), /No pending mailbox batch/)
  assert.deepEqual(await session.syncMailbox(), [{ item_id: 'queued-item' }])
  assert.equal(calls.length, 2)
  await assert.rejects(session.acknowledgeMailbox(), /connection interrupted/)
  assert.deepEqual(await session.acknowledgeMailbox(), { deleted_item_ids: ['queued-item'], missing_item_ids: [] })
  await assert.rejects(session.acknowledgeMailbox(), /No pending mailbox batch/)
  assert.deepEqual(calls.at(-1), ['ack', 'queued-item'])
})

test('panel registration publishes the certified listener and exact endpoint', async () => {
  const { sdk, peer } = fixture()
  const session = await HostP2pSession.bind(sdk, 'demo_harmony', 'fixture-user')
  const views = []
  const panel = new HostP2pController(session, view => views.push(view))
  await panel.listen()
  assert.equal(views[0].busy, true)
  assert.equal(views.at(-1).busy, false)
  assert.deepEqual(views.at(-1).listener, peer)
  assert.equal(views.at(-1).status, `本机设备 ${peer.device_id} 已登记`)
})

test('panel discovery replaces a rotated endpoint and sending preserves the draft until acceptance', async () => {
  const { sdk, client, calls, peer } = fixture()
  let advertised = peer
  const rotated = { ...peer, endpoint_id: 'rotated-listener' }
  const receipt = { trace_id: 'mailbox-trace', delivery: 'queued' }
  let rejectSend = true
  client.discover = async () => [{ id: advertised, display_name: 'Fixture peer', same_user: false }]
  client.connect = async selected => {
    calls.push(['connect', selected])
    return {
      async send(payload) {
        calls.push(['send', payload])
        if (rejectSend) throw Object.assign(new Error('temporary rejection'), { code: 9010 })
        return receipt
      },
    }
  }
  const session = await HostP2pSession.bind(sdk, 'demo_harmony', 'fixture-user')
  let view
  const panel = new HostP2pController(session, value => { view = value })
  await panel.discover()
  const previous = view
  advertised = rotated
  await panel.discover()
  assert.deepEqual(previous.peers.map(item => item.id), [peer])
  assert.deepEqual(view.peers.map(item => item.id), [rotated])
  await panel.connect(view.peers[0].id)
  assert.equal(view.connected.endpoint_id, rotated.endpoint_id)
  assert.deepEqual(calls.at(-1), ['connect', rotated])
  panel.setDraft('QQ==')
  await panel.send()
  assert.equal(view.status, '操作失败（9010）')
  assert.equal(view.draft, 'QQ==')
  assert.equal(view.receipt, null)
  rejectSend = false
  await panel.send()
  assert.equal(view.draft, '')
  assert.deepEqual(view.receipt, receipt)
  assert.deepEqual(calls.slice(-2), [['send', 'QQ=='], ['send', 'QQ==']])
})

test('disposing a busy panel prevents its response from updating a later presentation', async () => {
  const { sdk, client, peer } = fixture()
  let complete
  const pending = new Promise(resolve => { complete = resolve })
  let lifetime = 0
  client.listen = () => { lifetime++; return pending }
  const session = await HostP2pSession.bind(sdk, 'demo_harmony', 'fixture-user')
  const views = []
  const panel = new HostP2pController(session, value => views.push(value))
  const operation = panel.listen()
  await panel.listen()
  assert.equal(lifetime, 1)
  assert.equal(views.at(-1).busy, true)
  panel.dispose()
  complete(peer)
  await operation
  assert.equal(views.length, 1)
  await panel.listen()
  assert.equal(lifetime, 1)
  assert.equal(views[0].listener, null)
})

test('a failed peer switch keeps the displayed target and the actual send target aligned', async () => {
  const { sdk, client, peer, calls } = fixture()
  const other = { ...peer, device_id: '9007199254740995', endpoint_id: 'other-node' }
  client.connect = async target => ({
    async close() {
      calls.push(['release', target.endpoint_id])
      if (target === peer) throw Object.assign(new Error('release was interrupted'), { code: 4010 })
    },
    async send(payload) {
      calls.push(['send-to', target.endpoint_id, payload])
      return { trace_id: 'sent-trace', delivery: 'sent' }
    },
  })
  const session = await HostP2pSession.bind(sdk, 'demo_harmony', 'fixture-user')
  let view
  const panel = new HostP2pController(session, value => { view = value })
  await panel.connect(peer)
  await panel.connect(other)
  assert.equal(view.status, '操作失败（4010）')
  assert.equal(view.connected.endpoint_id, peer.endpoint_id)
  panel.setDraft('QQ==')
  await panel.send()
  assert.deepEqual(calls.at(-1), ['send-to', peer.endpoint_id, 'QQ=='])
  assert.deepEqual(calls.filter(call => call[0] === 'release'), [['release', peer.endpoint_id], ['release', other.endpoint_id]])
})
