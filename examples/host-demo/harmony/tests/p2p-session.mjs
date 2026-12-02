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

before(async () => {
  stage = await mkdtemp(join(tmpdir(), 'mp-harmony-p2p-session-'))
  await mkdir(join(stage, 'node_modules/@mp/sdk'), { recursive: true })
  await mkdir(join(stage, 'node_modules/libmp_sdk_napi.so'), { recursive: true })
  await Promise.all([
    copyFile(new URL('HostP2pSession.ets', source), join(stage, 'HostP2pSession.ts')),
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
    '--outDir', 'build', 'HostP2pSession.ts'], { cwd: stage, stdio: 'inherit' })
  HostP2pSession = require(join(stage, 'build/HostP2pSession.js')).HostP2pSession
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
