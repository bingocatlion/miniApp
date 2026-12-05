import assert from 'node:assert/strict'
import { execFileSync } from 'node:child_process'
import { createRequire } from 'node:module'
import { mkdir, mkdtemp, readFile, rm, writeFile } from 'node:fs/promises'
import { tmpdir } from 'node:os'
import { dirname, join, resolve } from 'node:path'
import { after, before, test } from 'node:test'
import { checkPublishedDelisting } from './fixtures/published-delisting.mjs'

const appId = 'mp_app_01K99YKXYVF3ER0CQ2VP4SH0ZZ'
const secondApp = 'mp_app_01K99YKXYVF3ER0CQ2VP4SH0ZY'
const manifest = `https://dist.example.test/v1/dist/apps/${appId}/manifest?mt=mpmt_fixture&lang=zh-CN`
const require = createRequire(import.meta.url)
let stage
let MpMiniProgramHost
let DMPAppManager

/** Stages only test dependencies and copies the actual release's map and configuration types. */
async function stageFixtures(root) {
  async function write(path, contents) {
    const file = join(stage, path)
    await mkdir(dirname(file), { recursive: true })
    await writeFile(file, contents)
  }
  const kit = 'dimina'
  const source = join(root, 'src/main/ets')
  const mappings = [
    ['Utils/DMPMap.ts', 'Utils/DMPMap.ts'],
    ['DApp/config/DMPAppConfig.ets', 'DApp/config/DMPAppConfig.ts'],
    ['DApp/config/DMPLaunchConfig.ets', 'DApp/config/DMPLaunchConfig.ts'],
  ]
  await Promise.all(mappings.map(async ([from, to]) => {
    const original = await readFile(join(source, from), 'utf8')
    const prefix = from === 'Utils/DMPMap.ts' ? '// @ts-nocheck\n' : ''
    await write(`${kit}/src/main/ets/${to}`, prefix + original)
  }))
  await Promise.all([
    write('MpMiniProgramHost.ts', await readFile(new URL('../../ets/MpMiniProgramHost.ets', import.meta.url))),
    write('node_modules/@kit.AbilityKit/index.d.ts', 'export namespace common { interface UIAbilityContext {} }'),
    write('node_modules/@kit.ArkTS/index.js', 'exports.ArrayList = Array;'),
    write('node_modules/@kit.BasicServicesKit/index.d.ts', 'export interface BusinessError extends Error {}'),
    write(`${kit}/src/main/ets/Bridges/Map/DMPMapConfig.d.ts`, 'export interface DMPMapConfig {}'),
    write(`${kit}/src/main/ets/Bridges/SafetyShield/DMPSafetyConfig.d.ts`, 'export interface DMPSafetyConfig {}'),
    write(`${kit}/src/main/ets/Navigator/DMPPageRecord.d.ts`, 'export interface DMPPageRecord {}'),
    write(`${kit}/src/main/ets/Navigator/DMPNavigatorManager.d.ts`, 'export type PopListener = () => void; export type DomReadyListener = () => void;'),
    write(`${kit}/index.ts`, await readFile(new URL('./fixtures/launch-dimina.ts', import.meta.url))),
    write('tsconfig.json', JSON.stringify({ compilerOptions: {
      strict: true, target: 'ES2022', module: 'commonjs', outDir: 'build', rootDir: '.',
      skipLibCheck: true, noEmitOnError: true, paths: { '@didi-dimina/dimina': ['./dimina/index.ts'] },
    }, include: ['MpMiniProgramHost.ts', `${kit}/index.ts`] })),
  ])
  execFileSync(process.env.TSC, ['--project', 'tsconfig.json'], { cwd: stage, stdio: 'inherit' })
  await write('node_modules/@didi-dimina/dimina/index.js', `module.exports = require('../../../build/dimina/index.js');`)
}

before(async () => {
  assert.ok(process.env.TSC && process.env.DIMINA_HARMONY_ROOT, 'Set TSC and DIMINA_HARMONY_ROOT')
  const root = resolve(process.env.DIMINA_HARMONY_ROOT)
  assert.match(await readFile(join(root, 'oh-package.json5'), 'utf8'), /"version":\s*"1\.8\.0"/)
  stage = await mkdtemp(join(tmpdir(), 'mp-harmony-launch-'))
  await stageFixtures(root)
  DMPAppManager = require(join(stage, 'node_modules/@didi-dimina/dimina')).DMPAppManager
  MpMiniProgramHost = require(join(stage, 'build/MpMiniProgramHost.js')).MpMiniProgramHost
})
after(async () => { if (stage) await rm(stage, { recursive: true, force: true }) })

/** Simulates the signed SDK plan and its exact app-scoped ticket API. */
function runner(plans) {
  const live = new Map()
  const closed = []
  const sdk = {
    async prepareLaunch(selector) {
      const plan = plans.get(selector)?.shift()
      assert.ok(plan, 'the test must supply a plan for every launch')
      if (plan.ticket) live.set(plan.ticket, plan.app_id)
      return plan
    },
    verifyLaunchTicket(ticket, id) { return live.get(ticket) === id ? 0 : 1302 },
    closeLaunchTicket(ticket, id) {
      assert.equal(live.get(ticket), id, 'ticket must belong to the closing app')
      live.delete(ticket)
      closed.push(ticket)
    },
  }
  const host = new MpMiniProgramHost(sdk, (app, ticket) => {
    app.registeredTicket = ticket
  })
  return { host, closed, live }
}

const allowed = (ticket) => ({ allowed: true, app_id: appId, ticket, manifest_url: manifest, entry_path: 'pages/index' })
const denied = (action, id = appId) => ({ allowed: false, app_id: id, reason: 'delisted', action })
const refusal = (error) => error.code === 9018 && error.errorKey === 'sdk.launch_refused' && error.details.reason === 'delisted'

if (process.env.MP_TEST_HARMONY_DELISTED === '1') {
  test('Harmony host rejects a signed delisting online and after reopening offline', { timeout: 60_000 },
    async t => checkPublishedDelisting(t, { MpMiniProgramHost, DMPAppManager },
      require(process.env.MP_TEST_HARMONY_SDK_MODULE).MpSdk))
}

/** Confirm complete cold startup, stable authority and stale-handle safety. */
test('registers before cold start and closes only the ticket owned by that presentation', async () => {
  const manager = DMPAppManager.sharedInstance()
  const { host, closed, live } = runner(new Map([['alias', [allowed('mplt_first'), allowed('mplt_second')]]]))
  const launch = await host.startMiniProgram({}, 'alias', 'Demo')
  const app = manager.existApp(appId)
  assert.equal(app.appConfig.updateManifestUrl, manifest)
  assert.equal(app.lastConfig.appEntryPath, 'pages/index')
  assert.equal(app.lastConfig.scene, 1001)
  assert.ok(app.presentationCompleted)
  assert.equal(app.lastConfig.query.get('__mpt'), 'mplt_first')
  assert.equal(app.lastConfig.query.get('__mpa'), appId)
  assert.equal(app.registeredTicket, 'mplt_first')
  assert.doesNotMatch(manager.configLogs.at(-1), /mpmt_|mplt_/)
  assert.equal(launch.appId, appId)
  await launch.containerDidClose()
  assert.deepEqual(closed, ['mplt_first'])
  assert.equal(manager.existApp(appId), null)
  const second = await host.startMiniProgram({}, 'alias', 'Demo')
  await launch.close()
  assert.equal(live.get('mplt_second'), appId)
  await second.close()
  assert.deepEqual(closed, ['mplt_first', 'mplt_second'])
})

/** Verify host-level refusal and process-wide sequencing of Dimina package mutation. */
test('keeps or uninstalls the canonical package and shares one failure-recovering queue', async () => {
  const manager = DMPAppManager.sharedInstance()
  const { host } = runner(new Map([
    ['keep', [denied('keep')]], ['remove', [denied('uninstall'), denied('uninstall')]], ['unknown', [denied('uninstall', null)]],
  ]))
  const other = runner(new Map([['remove', [denied('uninstall', secondApp)]]])).host
  const before = manager.operations.length
  await assert.rejects(host.startMiniProgram({}, 'keep', 'Demo'), refusal)
  await assert.rejects(host.startMiniProgram({}, 'unknown', 'Demo'), refusal)
  assert.equal(manager.operations.length, before)
  // Both requests are initiated in the same tick and the fake manager rejects overlapping mutations.
  await Promise.all([
    assert.rejects(host.startMiniProgram({}, 'remove', 'Demo'), (error) => refusal(error) && !error.uninstallFailed),
    assert.rejects(other.startMiniProgram({}, 'remove', 'Demo'), (error) => refusal(error) && !error.uninstallFailed),
  ])
  assert.deepEqual(manager.operations.slice(before), [`uninstall ${appId} false`, `uninstall ${secondApp} false`])
  manager.failNextMutation = true
  await assert.rejects(host.startMiniProgram({}, 'remove', 'Demo'), (error) => refusal(error) && error.uninstallFailed)
  manager.failNextMutation = true
  await Promise.all([
    assert.rejects(host.installMiniProgram(appId, '/offline.zip'), { message: 'Dimina package installation failed' }),
    other.uninstallMiniProgram(secondApp),
  ])
  assert.deepEqual(manager.operations.slice(-2), [`install ${appId}`, `uninstall ${secondApp} false`])
})

/** A false native completion must reject and retire the exact admitted ticket. */
test('rejects native completion failure and recovers for the next launch', async () => {
  const manager = DMPAppManager.sharedInstance()
  const { host, closed } = runner(new Map([['alias', [allowed('mplt_failed'), allowed('mplt_working')]]]))
  manager.failNextLaunch = true
  await assert.rejects(host.startMiniProgram({}, 'alias', 'Demo'), { message: 'Dimina mini-program startup failed' })
  assert.deepEqual(closed, ['mplt_failed'])
  assert.equal(manager.existApp(appId), null)
  const launch = await host.startMiniProgram({}, 'alias', 'Demo')
  await launch.close()
  assert.deepEqual(closed, ['mplt_failed', 'mplt_working'])
})

/** A current presentation is replaced cold and local installation retires the replacement. */
test('reopens a canonical app cold and recognizes its owner before local installation', async () => {
  const manager = DMPAppManager.sharedInstance()
  const { host, closed } = runner(new Map([['alias', [allowed('mplt_old'), allowed('mplt_new')]]]))
  const first = await host.startMiniProgram({}, 'alias', 'Demo')
  const previous = manager.existApp(appId)
  const second = await host.startMiniProgram({}, 'alias', 'Demo')
  const current = manager.existApp(appId)
  assert.notEqual(current, previous)
  assert.equal(previous.appConfig.updateManifestUrl, undefined)
  assert.equal(previous.lastConfig.query.get('__mpt'), '')
  assert.equal(current.lastConfig.query.get('__mpt'), 'mplt_new')
  await first.containerDidClose()
  assert.deepEqual(closed, ['mplt_old'])
  assert.equal(manager.existApp(appId), current)
  const installed = await host.installMiniProgram(` ${appId} `, '/offline.zip')
  assert.equal(installed.appId, appId)
  assert.deepEqual(closed, ['mplt_old', 'mplt_new'])
  assert.equal(manager.existApp(appId), null)
  await second.close()
})

/** A malformed admitted plan must not leave its SDK ticket or create a Dimina app. */
test('releases the admitted ticket when the manifest is missing', async () => {
  const manager = DMPAppManager.sharedInstance()
  const { host, closed, live } = runner(new Map([['alias', [{ ...allowed('mplt_incomplete'), manifest_url: null }]]]))
  await assert.rejects(host.startMiniProgram({}, 'alias', 'Demo'), { message: 'Dimina mini-program startup failed' })
  assert.equal(manager.existApp(appId), null)
  assert.equal(live.size, 0)
  assert.deepEqual(closed, ['mplt_incomplete'])
})

/** Package operations must not extend access after the host's route has already detached. */
test('retires a detached ticket before the shared package queue drains', async () => {
  const { host, live } = runner(new Map([['alias', [allowed('mplt_detached')]]]))
  const launch = await host.startMiniProgram({}, 'alias', 'Demo')
  const installing = host.installMiniProgram(secondApp, '/another.zip')
  const retiring = launch.containerDidClose()
  const stillValid = live.has('mplt_detached')
  await Promise.all([installing, retiring])
  assert.equal(stillValid, false)
})
