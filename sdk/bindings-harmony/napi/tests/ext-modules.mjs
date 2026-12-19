import assert from 'node:assert/strict'
import { execFileSync } from 'node:child_process'
import { generateKeyPairSync } from 'node:crypto'
import { mkdir, readFile, writeFile } from 'node:fs/promises'
import { createServer } from 'node:http'
import { createRequire } from 'node:module'
import { dirname, join, resolve } from 'node:path'
import { before, test } from 'node:test'
import { fileURLToPath } from 'node:url'
import { threadId } from 'node:worker_threads'

const require = createRequire(import.meta.url)
const stage = process.env.MP_TEST_HARMONY_STAGE
const appId = 'mp_app_01K99YKXYVF3ER0CQ2VP4SH0ZZ'
const otherAppId = 'mp_app_01K99YKXYVF3ER0CQ2VP4SH0ZY'
const rid = '018f2be1-9a70-7000-8000-000000000001'
let appPackage
let registerMpExtModules
let toDMPMap
let toJsonString
let MpSdk

/** Stages one fixture file without changing either checked-out SDK. */
async function writeStage(destination, source) {
  const file = join(stage, destination)
  await mkdir(dirname(file), { recursive: true })
  await writeFile(file, source)
}

before(async () => {
  assert.ok(stage, 'run test-napi-async-port.sh with DIMINA_HARMONY_ROOT and TSC')
  const upstream = resolve(process.env.DIMINA_HARMONY_ROOT)
  const metadata = await readFile(join(upstream, 'oh-package.json5'), 'utf8')
  assert.match(metadata, /"version":\s*"1\.8\.0"/)
  const sourceFiles = [
    ['Utils/DMPMap.ts', 'Utils/DMPMap.ts'],
    ['Bridges/DMPExtModuleHandler.ets', 'Bridges/DMPExtModuleHandler.ts'],
    ['Bridges/DMPAppModuleManagerLifecycle.ets', 'Bridges/DMPAppModuleManagerLifecycle.ts'],
    ['Bridges/DMPContainerBridgesModule+Ext.ets', 'Bridges/DMPContainerBridgesModule+Ext.ts'],
  ]
  await Promise.all(sourceFiles.map(async ([source, destination]) => {
    const contents = await readFile(join(upstream, 'src/main/ets', source), 'utf8')
    // DMPMap uses implicit-any indexing in upstream's unrelated static helpers.
    const header = source === 'Utils/DMPMap.ts' ? '// @ts-nocheck\n' : ''
    await writeStage(`dimina/src/main/ets/${destination}`, header + contents)
  }))

  // The Harmony engine and OS-backed classes are outside the Node process. The
  // actual upstream DMPMap, app lifecycle and extension dispatcher run above.
  await Promise.all([
    writeStage('MpExtModules.ts', await readFile(new URL('../../ets/MpExtModules.ets', import.meta.url))),
    writeStage('dimina/index.ts', `
      export { DMPMap } from './src/main/ets/Utils/DMPMap';
      export { DMPApp } from './src/main/ets/DApp/DMPApp';
      export { DMPBridgeCallbackType } from './src/main/ets/Bridges/DMPTSUtil';
    `),
    writeStage('dimina/src/main/ets/DApp/DMPApp.ts', `
      import { DMPAppModuleManagerLifecycle } from '../Bridges/DMPAppModuleManagerLifecycle';
      import { DMPContainerBridgesModuleExt } from '../Bridges/DMPContainerBridgesModule+Ext';
      import { DMPExtModuleHandler } from '../Bridges/DMPExtModuleHandler';
      import { DMPBridgeCallback } from '../Bridges/DMPTSUtil';
      import { DMPMap } from '../Utils/DMPMap';

      export class DMPApp {
        readonly bridge: DMPContainerBridgesModuleExt;
        private readonly lifecycle: DMPAppModuleManagerLifecycle;
        constructor(public appConfig: { appId: string }) {
          const handlers = new Map<string, DMPExtModuleHandler>();
          this.bridge = new DMPContainerBridgesModuleExt(this, handlers);
          const manager = {
            registerExtModule(module: string, handler: DMPExtModuleHandler): void {
              handlers.set(module, handler);
            },
            dispose: (): void => this.bridge.cancelAllSubscriptions(),
          };
          this.lifecycle = new DMPAppModuleManagerLifecycle(manager, () => manager);
        }
        registerExtModule(module: string, handler: DMPExtModuleHandler): void {
          this.lifecycle.registerExtModule(module, handler);
        }
        invoke(module: string, event: string, input: DMPMap, callback: DMPBridgeCallback): void {
          this.bridge.handleExtBridge(event, input, callback, module);
        }
        destroy(): void {
          this.lifecycle.disposeCurrent();
        }
      }
    `),
    writeStage('dimina/src/main/ets/Bridges/DMPContainerBridgesModule.ts', `
      import { DMPApp } from '../DApp/DMPApp';
      export class DMPContainerBridgesModule { constructor(_app: DMPApp) {} }
    `),
    writeStage('dimina/src/main/ets/Bridges/DMPTSUtil.ts', `
      import { DMPMap } from '../Utils/DMPMap';
      export enum DMPBridgeCallbackType { Success, Fail, Complete }
      export type DMPBridgeCallback = (args: DMPMap, type: DMPBridgeCallbackType, callbackId?: string) => void;
    `),
    writeStage('dimina/src/main/ets/EventTrack/DMPLogger.ts', 'export class DMPLogger { static e(_tag: string, _message: string): void {} }'),
    writeStage('dimina/src/main/ets/EventTrack/Tags.ts', 'export const Tags = { BRIDGE: "bridge" };'),
    writeStage('node_modules/@kit.ArkTS/index.js', 'module.exports = {}'),
    writeStage('node_modules/@didi-dimina/dimina/index.js', "module.exports = require('../../../build/dimina/index.js')"),
    writeStage('tsconfig.json', JSON.stringify({
      compilerOptions: {
        strict: true, target: 'ES2022', module: 'commonjs', esModuleInterop: true, outDir: 'build',
        paths: { '@didi-dimina/dimina': ['./dimina/index.ts'], '@didi-dimina/dimina/*': ['./dimina/*'] },
      },
      include: ['MpSdk.ts', 'MpExtModules.ts', 'dimina/**/*.ts'],
    })),
  ])

  execFileSync(process.env.TSC, ['--project', 'tsconfig.json'], { cwd: stage, stdio: 'inherit' })
  const ownExports = require(join(stage, 'build/MpExtModules.js'))
  registerMpExtModules = ownExports.registerMpExtModules
  toDMPMap = ownExports.toDMPMap
  toJsonString = ownExports.toJsonString
  appPackage = require(join(stage, 'build/dimina/index.js'))
  MpSdk = require(join(stage, 'build/MpSdk.js')).MpSdk
})

/** Enrolls an isolated SDK and obtains a ticket through real Rust launch handling. */
async function launchFixture(t) {
  const { publicKey } = generateKeyPairSync('ed25519')
  const devicePublicKey = publicKey.export({ format: 'jwk' }).x
  let serviceError
  const service = createServer(async (request, response) => {
    try {
      assert.equal(request.method, 'POST')
      assert.ok(request.headers['x-host-sign'])
      let body = ''
      for await (const chunk of request) body += chunk
      const input = JSON.parse(body)
      let data
      if (request.url === '/v1/dist/device:register') {
        assert.deepEqual([input.platform, input.public_key], ['harmony', devicePublicKey])
        data = { device_key_ref: 'mp_dk_0000000000000000000000000V', manifest_token: `mpmt_${'A'.repeat(43)}`,
          manifest_token_expires_at: '2040-01-01T00:00:00Z' }
      } else {
        assert.equal(request.url, '/v1/dist/launch:check')
        assert.equal(input.app_id, 'demo_harmony')
        data = { allowed: true, app_id: appId, path: 'pages/index', launch_ticket: `mplt_${'A'.repeat(43)}`,
          ticket_expires_at: '2040-01-01T00:00:00Z', capabilities: [], scopes: [],
          allowed_domains: { request: [], upload: [], download: [], socket: [] } }
      }
      response.writeHead(200, { 'content-type': 'application/json' }).end(JSON.stringify({ code: 0, data }))
    } catch (error) {
      serviceError = error
      response.writeHead(500).end()
    }
  })
  await new Promise(resolveListen => service.listen(0, '127.0.0.1', resolveListen))
  t.after(() => new Promise(resolveClose => service.close(resolveClose)))
  const sdk = MpSdk.createPlatform({
    base_url: `http://127.0.0.1:${service.address().port}`, host_key: `hk_${'A'.repeat(24)}`,
    host_secret: 'A'.repeat(43), storage_root: join(stage, `storage-${t.name.replaceAll(/\W/g, '-')}`),
    device_id: 'harmony-dimina-registration-fixture', device_public_key_b64: devicePublicKey,
  }, { signDevice: async () => assert.fail('manifest rotation is outside this fixture') })
  t.after(() => sdk.free())
  const plan = await sdk.prepareLaunch('demo_harmony')
  assert.ifError(serviceError)
  assert.equal(plan.app_id, appId)
  return { sdk, ticket: plan.ticket, input: toDMPMap(JSON.stringify({ __mp: { v: 1, appId, ticket: plan.ticket, rid } })) }
}

/** Captures both the outcome and completion callbacks from the pinned Dimina dispatcher. */
function invoke(app, event, input) {
  const { DMPBridgeCallbackType } = appPackage
  return new Promise(resolveResult => {
    const callbacks = []
    app.invoke('MPAuth', event, input, (body, kind) => {
      if (kind === DMPBridgeCallbackType.Complete) {
        resolveResult(callbacks)
      } else {
        callbacks.push({ kind, body })
      }
    })
  }).then(callbacks => callbacks.map(({ kind, body }) => ({ kind, value: JSON.parse(toJsonString(body)) })))
}

test('validates the current DMPApp configuration when a registered handler receives a request', { timeout: 8_000 }, async t => {
  // given an already-registered container whose host changes its app configuration
  const { sdk, input } = await launchFixture(t)
  const { DMPApp, DMPBridgeCallbackType } = appPackage
  const app = new DMPApp({ appId })
  registerMpExtModules(app, sdk)
  app.appConfig = { appId: otherAppId }

  // when the registered container invokes the old launch's authorized request
  const [result] = await invoke(app, 'MPAuth.__hello', input)

  // then the trusted current identity does not match the old launch
  assert.equal(result.kind, DMPBridgeCallbackType.Fail)
  assert.equal(result.value.errCode, 1302)
  assert.equal(result.value.request_id, rid)
  assert.equal(result.value.details.reason, 'ticket_mismatch')
  await sdk.shutdown()
})

/** Times the registered handler and return to the Dimina callback independently. */
function observeExtension(app, sdk, ticket) {
  const observations = { handler: [], callback: [], callbackThreads: new Set(), synchronousCallbacks: 0 }
  const register = app.registerExtModule.bind(app)
  app.registerExtModule = (module, handler) => register(module, (event, input, callback) => {
    let returned = false
    const observeCallback = (method, body) => {
      if (!returned) observations.synchronousCallbacks++
      observations.callbackThreads.add(threadId)
      const started = process.hrtime.bigint()
      callback[method](body)
      observations.callback.push(Number(process.hrtime.bigint() - started))
    }
    const observedCallback = {
      onSuccess: body => observeCallback('onSuccess', body),
      onFail: body => observeCallback('onFail', body),
    }
    const started = process.hrtime.bigint()
    const cancel = handler(event, input, observedCallback)
    observations.handler.push(Number(process.hrtime.bigint() - started))
    returned = true
    return cancel
  })
  registerMpExtModules(app, sdk, ticket)
  return observations
}

/** Reports nearest-rank timings from the measured period after warmup. */
function summarizeBridge(samplesNs, warmup, count) {
  assert.equal(samplesNs.length, warmup + count, 'each request must produce exactly one timed window')
  const ordered = samplesNs.slice(warmup).sort((left, right) => left - right)
  const at = percentile => ordered[Math.ceil(percentile * count) - 1] / 1_000_000
  return { samples: count, p50Ms: at(.50), p95Ms: at(.95), p99Ms: at(.99), maxMs: at(1) }
}

if (process.env.MP_TEST_HARMONY_BR06 === '1') {
  test('BR-06 keeps the Harmony extension handler below 1 ms p99', { timeout: 30_000 }, async t => {
    const { sdk, ticket } = await launchFixture(t)
    const { DMPApp, DMPBridgeCallbackType } = appPackage
    const count = 1_000
    const warmup = 32
    const cases = []

    for (const admitted of [true, false]) {
      const app = new DMPApp({ appId: admitted ? appId : otherAppId })
      const observations = observeExtension(app, sdk, ticket)
      for (let index = 1; index <= warmup + count; index++) {
        const serial = index + (admitted ? 0 : warmup + count)
        const requestId = `018f2be1-9a70-7000-8000-${serial.toString(16).padStart(12, '0')}`
        const input = toDMPMap(JSON.stringify({ __mp: { v: 1, appId, ticket, rid: requestId } }))
        const replies = await invoke(app, 'MPAuth.__hello', input)
        assert.equal(replies.length, 1)
        const [result] = replies
        if (admitted) {
          assert.equal(result.kind, DMPBridgeCallbackType.Success)
          assert.deepEqual([result.value.platform, result.value.bridge_version], ['harmony', 1])
        } else {
          assert.equal(result.kind, DMPBridgeCallbackType.Fail)
          assert.deepEqual([result.value.errCode, result.value.request_id], [1302, requestId])
        }
      }
      assert.equal(observations.synchronousCallbacks, 0)
      assert.deepEqual([...observations.callbackThreads], [0])
      app.destroy()
      cases.push({ outcome: admitted ? 'authorized' : 'ticket_mismatch',
        handler: summarizeBridge(observations.handler, warmup, count),
        callback: summarizeBridge(observations.callback, warmup, count) })
    }
    await sdk.shutdown()
    console.log('HARMONY_BR06_MEASUREMENTS ' + JSON.stringify({ warmupPerCase: warmup, cases }))
    for (const { outcome, handler } of cases) {
      assert.ok(handler.p99Ms < 1, `${outcome} handler p99 ${handler.p99Ms.toFixed(3)} ms must be below 1 ms`)
    }
  })
}

test('preserves nested JSON values through the pinned DMPMap public APIs', () => {
  // given a document with an object, arrays and null
  const document = { a: { b: [1, 'x', { c: true, sourceKey: 'unchanged' }], empty: [] }, n: null }

  // when the application round-trips the content, mimicking Dimina's top-level wrapper
  const map = toDMPMap(JSON.stringify(document))
  const nativeInput = new appPackage.DMPMap(document)

  // then both DMPMap paths retain the wire shape and the original nested keys
  assert.ok(map instanceof appPackage.DMPMap)
  assert.deepEqual(map.get('a'), document.a)
  assert.deepEqual(JSON.parse(toJsonString(map)), document)
  assert.deepEqual(JSON.parse(toJsonString(nativeInput)), document)
})

test('accepts an authorized DMPApp and rejects the same request in a second DMPApp', { timeout: 8_000 }, async t => {
  // given independent registrations on two DMPApp instances and one authorized request
  const { sdk, input } = await launchFixture(t)
  const { DMPApp, DMPBridgeCallbackType } = appPackage
  const authorized = new DMPApp({ appId })
  const other = new DMPApp({ appId: otherAppId })
  registerMpExtModules(authorized, sdk)
  assert.ok(authorized.bridge.hasModule('MPAuth'))
  assert.ok(!other.bridge.hasModule('MPAuth'))
  registerMpExtModules(other, sdk)

  // when each dispatcher sends the same envelope to the real native bridge
  const [accepted] = await invoke(authorized, 'MPAuth.__hello', input)
  const [denied] = await invoke(other, 'MPAuth.__hello', input)

  // then only the matched native container succeeds and its ticket remains usable
  assert.equal(accepted.kind, DMPBridgeCallbackType.Success)
  assert.equal(accepted.value.platform, 'harmony')
  assert.equal(accepted.value.bridge_version, 1)
  assert.equal(denied.kind, DMPBridgeCallbackType.Fail)
  assert.equal(denied.value.errCode, 1302)
  assert.equal(denied.value.request_id, rid)
  assert.equal(denied.value.details.reason, 'ticket_mismatch')
  assert.deepEqual(await invoke(authorized, 'MPAuth.__hello', input), [accepted])
  await sdk.shutdown()
})

test('binds a watched event to its exact DMPApp ticket and lets Dimina cancel the stream', { timeout: 8_000 }, async t => {
  // given a watch opened through the owning app's one-shot dispatcher
  const { sdk, ticket, input } = await launchFixture(t)
  const { DMPApp, DMPMap, DMPBridgeCallbackType } = appPackage
  const app = new DMPApp({ appId })
  const cancellations = []
  const unsubscribe = sdk.unsubscribe.bind(sdk)
  sdk.unsubscribe = id => {
    cancellations.push(id)
    unsubscribe(id)
  }
  sdk.ticketOf = () => assert.fail('an owned presentation must not fall back to the latest ticket')
  const subscribed = []
  const subscribe = sdk.bridgeSubscribe.bind(sdk)
  sdk.bridgeSubscribe = (module, observed, callback) => {
    subscribed.push(observed)
    return subscribe(module, observed, callback)
  }
  registerMpExtModules(app, sdk, ticket)
  app.appConfig = { appId: otherAppId }
  app.bridge.handleExtOnBridge('MPAuth_mismatch', new DMPMap(), () => {}, 'MPAuth', 'onEvent')
  assert.deepEqual(subscribed, [])
  app.appConfig = { appId }
  const [watch] = await invoke(app, 'MPAuth.watch', input)
  assert.equal(watch.kind, DMPBridgeCallbackType.Success)
  assert.equal(typeof watch.value.sub, 'string')

  // when the pinned dispatcher installs the persistent onEvent callback
  const { body, kind } = await new Promise(resolveEvent => {
    app.bridge.handleExtOnBridge('MPAuth_onEvent', new DMPMap(), (body, kind) => {
      resolveEvent({ body, kind })
    }, 'MPAuth', 'onEvent')
  })

  // then the native initial event belongs to the authorized logical watch
  assert.equal(kind, DMPBridgeCallbackType.Success)
  assert.deepEqual(subscribed, [ticket])
  const { errMsg, ...packet } = JSON.parse(toJsonString(body))
  assert.equal(errMsg, 'onEvent:ok')
  assert.deepEqual(packet, {
    type: 'event', sub: watch.value.sub, seq: 1,
    payload: { kind: 'auth_changed', account_state: 'unbound', scopes: [] },
  })
  app.destroy()
  app.bridge.handleExtOffBridge('MPAuth_onEvent')
  assert.equal(cancellations.length, 1)
  assert.ok(Number.isSafeInteger(cancellations[0]) && cancellations[0] > 0)
  await sdk.shutdown()
})
