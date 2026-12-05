import assert from 'node:assert/strict'
import { loadCatalog, materializeFixture } from '../../../tests/bridge-fixtures/validate.mjs'

/** Resolves the complete wire failure for the selected catalog case. */
function fixtureFailure(catalog, name, event, stream = false) {
  const body = catalog.failures.find(failure => failure.name === name).result
  return { ...body, errMsg: `${event}${body.errMsg.slice(body.errMsg.indexOf(':fail'))}`,
    request_id: stream ? null : body.request_id }
}

/** Returns the service worker that owns the public wx API. */
function serviceWorker(page) {
  const worker = page.workers().find(worker => new URL(worker.url()).pathname === '/dimina/service.js')
  assert.ok(worker, 'dimina must start its service worker')
  return worker
}

/** Loads the actual mini-program package in the same worker that owns wx. */
export async function verifyPublicSdk(page) {
  const result = await serviceWorker(page).evaluate(async origin => {
    const { default: mp, MpError } = await import(`${origin}/sdk/miniapp/index.mjs`)
    const { file } = await import(`${origin}/sdk/miniapp/file.mjs`)
    const request = globalThis.wx.request
    const extBridge = globalThis.wx.extBridge
    let hellos = 0
    globalThis.wx.extBridge = function (options) {
      if (options.event === 'MPAuth.__hello') hellos++
      return extBridge.call(this, options)
    }
    try {
      const env = await mp.ready()
      await import(`${origin}/sdk/miniapp/wx-compat.mjs`)
      const login = await globalThis.wx.login().catch(error => [error.code, error.details?.reason, error.errMsg, error instanceof MpError])
      return { available: env.available, platform: env.platform, auth: mp.canIUse('auth.login'), login, hellos,
        keepsRequest: request === globalThis.wx.request, sharesFileFacade: file === mp.file }
    } finally {
      globalThis.wx.extBridge = extBridge
    }
  }, new URL(page.url()).origin)
  assert.deepEqual(result, { available: true, platform: 'web', auth: true, hellos: 1, keepsRequest: true, sharesFileFacade: true,
    login: [9012, 'not_implemented', 'login:fail surface disabled', true] })
}
/** Invokes the public wx API in the actual mini-program service worker. */
async function invokeWorker(worker, entries) {
  return worker.evaluate(entries => Promise.all(entries.map(entry => new Promise(resolve => {
    const timer = setTimeout(() => resolve({ timeout: true }), 5_000)
    const finish = value => { clearTimeout(timer); resolve(value) }
    globalThis.wx.extBridge({
      module: entry.module, event: entry.name, data: entry.request,
      success: value => finish({ success: value }),
      fail: value => finish({ failure: value }),
    })
  }))), entries)
}

/** Exercises both authorization decisions and both bridge failure envelopes in a live Dimina worker. */
export async function verifyDeveloperAuthorization(page, { appId, ticket }) {
  const catalog = await loadCatalog()
  const worker = serviceWorker(page)
  const name = 'MPAuth.authorize'
  const invoke = async scope => (await invokeWorker(worker, [{ module: 'MPAuth', name, request: {
    scopes: [scope], prompt: 'consent', __mp: { ...catalog.envelope, appId, ticket },
  } }]))[0]
  const prompt = page.locator('dialog[data-mp-consent]')
  const reject = invoke('profile')
  await prompt.waitFor({ state: 'visible' })
  assert.match(await prompt.textContent(), /Read fixture profile/)
  await prompt.locator('button[type=button]').click()
  assert.deepEqual(await reject, { failure: fixtureFailure(catalog, 'user_cancelled', name) })

  assert.deepEqual(await invoke('fixture.invalid'), { failure: fixtureFailure(catalog, 'invalid_scope', name) })
  assert.equal(await prompt.count(), 0)
  const approve = invoke('profile')
  await prompt.waitFor({ state: 'visible' })
  await prompt.locator('input[type=checkbox]').check()
  await prompt.locator('button[type=submit]').click()
  const accepted = await approve
  assert.ok(accepted?.success, 'worker must receive a developer authorization code')
  assert.match(accepted.success.code, /^mpac_[A-Za-z0-9_-]{43}$/)
  assert.match(accepted.success.code_verifier, /^[A-Za-z0-9_-]{43}$/)
  assert.deepEqual(accepted.success.granted_scopes, ['profile'])
  assert.equal(accepted.success.expires_in, 60)
  return { code: accepted.success.code, verifier: accepted.success.code_verifier }
}

/** Opens and retires real worker streams without leaving a live callback between samples. */
async function roundTripAuthStreams(worker, envelope, count) {
  await worker.evaluate(async ({ envelope, count }) => {
    const wx = globalThis.wx
    const module = 'MPAuth'
    const subscription = { module, event: 'onEvent' }
    const wait = (event, start) => new Promise((resolve, reject) => {
      const timer = setTimeout(() => reject(new Error(`${event} timed out`)), 5_000)
      start(value => {
        clearTimeout(timer)
        resolve(value)
      }, () => {
        clearTimeout(timer)
        reject(new Error(`${event} failed`))
      })
    })
    const invoke = (event, data) => wait(event, (success, fail) =>
      wx.extBridge({ module, event: `${module}.${event}`, data: { ...data, __mp: envelope }, success, fail }))

    for (let i = 0; i < count; i++) {
      const { sub } = await invoke('watch')
      try {
        const packet = await wait('onEvent', callBack => wx.extOnBridge({ ...subscription, callBack }))
        if (packet.sub !== sub || packet.seq !== 1 || packet.type !== 'event' || packet.payload?.kind !== 'auth_changed') {
          throw new Error('onEvent did not deliver the initial authorized snapshot')
        }
        await invoke('unwatch', { sub })
      } finally {
        wx.extOffBridge(subscription)
      }
    }
  }, { envelope, count })
}

/** Warms one handler and summarizes 1,000 real invocations timed on the main thread. */
async function collectHandlerLatency(page, module, event, batch) {
  const batchSize = 32
  const sampleCount = 1_000
  await batch(batchSize)
  await page.evaluate(({ module, event }) => { window.bridgeHandlerSamples = { module, event, times: [] } }, { module, event })
  for (let completed = 0; completed < sampleCount; completed += batchSize) {
    await batch(Math.min(batchSize, sampleCount - completed))
  }
  const samples = await page.evaluate(() => {
    const samples = window.bridgeHandlerSamples.times
    delete window.bridgeHandlerSamples
    return samples
  })
  assert.equal(samples.length, sampleCount, `${module} ${event} should produce one duration per invocation`)
  samples.sort((a, b) => a - b)
  const percentile = fraction => Number(samples[Math.ceil(samples.length * fraction) - 1].toFixed(4))
  return { samples: samples.length, p50Ms: percentile(0.5), p95Ms: percentile(0.95), p99Ms: percentile(0.99) }
}

/** Checks BR-06 at the installed Dimina extension handler boundary on the browser main thread. */
export async function verifyBridgeHandlerLatency(page, { appId, ticket }) {
  assert.ok(await page.evaluate(() => crossOriginIsolated), 'BR-06 requires a cross-origin isolated timing page')
  const catalog = loadCatalog()
  const worker = serviceWorker(page)
  const selection = [
    ['hello', 'MPAuth', 'MPAuth.__hello', ticket],
    ['launchInfo', 'MPUpdate', 'MPUpdate.getLaunchInfo', ticket],
    ['ticketMismatch', 'MPUpdate', 'MPUpdate.getLaunchInfo', 'incorrect-ticket'],
  ]
  const measurements = {}
  for (const [label, module, name, suppliedTicket] of selection) {
    const entry = { module, name, request: { __mp: { ...catalog.envelope, appId, ticket: suppliedTicket } } }
    const expected = label === 'ticketMismatch'
      ? result => result.failure?.code === 1302
      : result => result.success !== undefined
    measurements[label] = await collectHandlerLatency(page, module, name, async size => {
      const results = await invokeWorker(worker, Array.from({ length: size }, () => entry))
      assert.ok(results.every(expected), `${label} must exercise the expected path`)
    })
  }
  const envelope = { ...catalog.envelope, appId, ticket }
  measurements.authStream = await collectHandlerLatency(page, 'MPAuth', 'onEvent',
    size => roundTripAuthStreams(worker, envelope, size))
  for (const [label, result] of Object.entries(measurements)) {
    assert.ok(result.p99Ms < 1, `BR-06 ${label} exceeded the 1 ms budget (${result.p99Ms} ms)`)
  }
  return measurements
}

/** Waits for the requested number of stream packets without touching the native callback. */
async function workerPackets(worker, count, code) {
  return worker.evaluate(async ({ count, code }) => {
    const start = Date.now()
    const pending = () => globalThis.bridgeFixturePackets.length < count
      || (code !== undefined && !globalThis.bridgeFixturePackets.some(packet => packet.code === code))
    while (pending() && Date.now() - start < 5_000) {
      await new Promise(resolve => setTimeout(resolve, 20))
    }
    return globalThis.bridgeFixturePackets
  }, { count, code })
}

/** Verifies the authorization packets and duplicate unwatch through the worker. */
async function verifyAuthStream(worker, envelope, sub, expected) {
  await worker.evaluate(() => {
    globalThis.bridgeFixturePackets = []
    globalThis.wx.extOnBridge({ module: 'MPAuth', event: 'onEvent',
      callBack: packet => globalThis.bridgeFixturePackets.push(packet) })
  })
  assert.deepEqual(await workerPackets(worker, expected.length), expected.map(packet => ({ ...packet, sub })))
  const unwatch = { module: 'MPAuth', name: 'MPAuth.unwatch', request: { __mp: envelope, sub } }
  assert.deepEqual(await invokeWorker(worker, [unwatch, unwatch]), [{ success: {} }, { success: {} }])
}

/** Verifies BR-10 through the worker and a real WASM connection attempt. */
export async function verifyImConnectionStream(page, { appId, ticket, hostUser }) {
  const catalog = loadCatalog()
  const worker = serviceWorker(page)
  const envelope = { ...catalog.envelope, appId, ticket }
  const watch = { module: 'MPIM', name: 'MPIM.watch', request: { __mp: envelope } }
  assert.deepEqual(await invokeWorker(worker, [watch]), [
    { failure: fixtureFailure(catalog, 'account_not_bound', watch.name) },
  ])
  await page.evaluate(async ({ appId, ticket, hostUser }) => {
    const { sdk } = await window.hostReady
    window.boundFixture = await sdk.bindApp(appId, ticket, hostUser)
  }, { appId, ticket, hostUser })
  const [started] = await invokeWorker(worker, [watch])
  const sub = started.success?.sub
  assert.match(sub ?? '', /^w_/)
  await worker.evaluate(() => {
    globalThis.bridgeFixturePackets = []
    globalThis.wx.extOnBridge({ module: 'MPIM', event: 'onEvent',
      callBack: packet => globalThis.bridgeFixturePackets.push(packet) })
  })
  const stream = catalog.modules.find(module => module.module === 'MPIM').events.find(event => event.event === 'onEvent')
  assert.deepEqual(await workerPackets(worker, 1), [{ ...stream.success, sub }])
  const directError = await page.evaluate(async () => {
    try {
      await window.boundFixture.connectIm()
      return null
    } catch (error) {
      return error.code
    }
  })
  assert.equal(directError, 3801)
  const packets = await workerPackets(worker, 2, 3801)
  assert.ok(packets.some(packet => packet.type === 'event' && packet.payload.state === 'connecting'))
  const fixture = catalog.failures.find(failure => failure.name === 'im_session_not_allowed').result
  assert.deepEqual(packets.filter(packet => packet.type === 'error'), [{ ...fixture, sub }])
  const unwatch = { module: 'MPIM', name: 'MPIM.unwatch', request: { __mp: envelope, sub } }
  assert.deepEqual(await invokeWorker(worker, [unwatch, unwatch]), [{ success: {} }, { success: {} }])
}

/** Checks the IM group routes and their ticket failures through the real worker. */
export async function verifyImGroupWorker(page, { appId, ticket }) {
  const catalog = loadCatalog()
  const group = catalog.modules.find(module => module.module === 'MPIM').events
    .filter(event => event.feature === 'im-group')
  const entries = group.map(event => {
    const { request } = materializeFixture(catalog, event, ticket)
    request.__mp.appId = appId
    return { module: event.module, name: `${event.module}.${event.event}`, request }
  })
  const worker = serviceWorker(page)
  assert.deepEqual(await invokeWorker(worker, entries),
    entries.map(({ name }) => ({ failure: fixtureFailure(catalog, 'not_implemented', name) })))
  const mismatched = entries.map(entry => ({
    ...entry, request: { ...entry.request, __mp: { ...entry.request.__mp, ticket: 'wrong-ticket' } },
  }))
  assert.deepEqual(await invokeWorker(worker, mismatched),
    entries.map(({ name }) => ({ failure: fixtureFailure(catalog, 'ticket_mismatch', name) })))
  return entries.map(entry => entry.name)
}

/** Fills a logical watch with real IM credential denials before its callback is attached. */
async function rejectImConnections(page, count) {
  const codes = await page.evaluate(async count => {
    const codes = []
    for (let attempt = 0; attempt < count; attempt++) {
      codes.push(await window.boundFixture.connectIm().then(() => null, error => error.code))
    }
    return codes
  }, count)
  assert.deepEqual(codes, Array(count).fill(3801))
}

/** Checks that one stalled watch overflows and can recover through the real worker. */
export async function verifyImWatchOverflow(page, { appId, ticket, hostUser }) {
  const catalog = loadCatalog()
  const worker = serviceWorker(page)
  const envelope = { ...catalog.envelope, appId, ticket }
  const watch = { module: 'MPIM', name: 'MPIM.watch', request: { __mp: envelope } }
  await page.evaluate(async ({ appId, ticket, hostUser }) => {
    const { sdk } = await window.hostReady
    window.boundFixture = await sdk.bindApp(appId, ticket, hostUser)
  }, { appId, ticket, hostUser })
  const [stalled] = await invokeWorker(worker, [watch])
  const stalledSub = stalled.success?.sub
  assert.match(stalledSub ?? '', /^w_/)
  // The initial snapshot and 255 denials fill one 256-packet queue.
  await rejectImConnections(page, 255)
  const [neighbor] = await invokeWorker(worker, [watch])
  const neighborSub = neighbor.success?.sub
  assert.match(neighborSub ?? '', /^w_/)
  assert.notEqual(neighborSub, stalledSub)
  await rejectImConnections(page, 1)
  await worker.evaluate(() => {
    globalThis.bridgeFixturePackets = []
    globalThis.wx.extOnBridge({ module: 'MPIM', event: 'onEvent',
      callBack: packet => globalThis.bridgeFixturePackets.push(packet) })
  })
  const initial = await workerPackets(worker, 3, 9015)
  const overflow = catalog.failures.find(failure => failure.name === 'event_overflow').result
  const denial = catalog.failures.find(failure => failure.name === 'im_session_not_allowed').result
  const stream = catalog.modules.find(module => module.module === 'MPIM').events.find(event => event.event === 'onEvent')
  assert.deepEqual(initial, [
    { ...overflow, sub: stalledSub }, { ...stream.success, sub: neighborSub }, { ...denial, sub: neighborSub },
  ])
  const unwatch = { module: 'MPIM', name: 'MPIM.unwatch', request: { __mp: envelope, sub: stalledSub } }
  assert.deepEqual(await invokeWorker(worker, [unwatch]), [{ success: {} }])
  const [recovered] = await invokeWorker(worker, [watch])
  const recoveredSub = recovered.success?.sub
  assert.match(recoveredSub ?? '', /^w_/)
  assert.notEqual(recoveredSub, stalledSub)
  assert.deepEqual(await workerPackets(worker, 4), [...initial, { ...stream.success, sub: recoveredSub }])
}

/** Verifies watch, onEvent, idempotent unwatch, and scoping of the terminal event. */
async function verifyReadinessStream(page, worker, envelope, firstSub, stream, { capabilities, modules }, taskStreams) {
  const watch = { module: 'MPUpdate', name: 'MPUpdate.watch', request: { __mp: envelope } }
  const [created] = await invokeWorker(worker, [watch])
  const secondSub = created.success?.sub
  assert.match(secondSub ?? '', /^w_/)
  assert.notEqual(firstSub, secondSub)
  await worker.evaluate(taskModules => {
    globalThis.bridgeFixturePackets = []
    for (const module of ['MPUpdate', ...taskModules]) {
      globalThis.wx.extOnBridge({ module, event: 'onEvent',
        callBack: packet => globalThis.bridgeFixturePackets.push(packet) })
    }
  }, taskStreams.map(({ module }) => module))
  const initial = await workerPackets(worker, 2)
  const payload = { ...stream.success.payload,
    vector: { ...stream.success.payload.vector, capabilities,
      store: modules.includes('MPStore') && capabilities.includes('store') ? 'ready' : 'disabled' } }
  assert.deepEqual(initial, [firstSub, secondSub].map(sub => ({ ...stream.success, sub, payload })))
  const unwatch = { module: 'MPUpdate', name: 'MPUpdate.unwatch', request: { __mp: envelope, sub: firstSub } }
  assert.deepEqual(await invokeWorker(worker, [unwatch, unwatch]), [{ success: {} }, { success: {} }])
  await page.evaluate(async ({ ticket, appId }) => {
    (await window.hostReady).sdk.closeLaunchTicket(ticket, appId)
  }, envelope)
  const expected = [secondSub, ...taskStreams.map(({ sub }) => sub)].sort()
  const terminal = await workerPackets(worker, 2 + expected.length)
  assert.deepEqual(terminal.slice(2).sort((a, b) => a.sub.localeCompare(b.sub)),
    expected.map(sub => ({ type: 'end', sub })))
}

/** Exercises worker-side denials on a valid ticket before the app is bound. */
export async function verifyUnboundBridge(page, { appId, ticket }) {
  const catalog = loadCatalog()
  const envelope = { ...catalog.envelope, appId, ticket }
  const modules = await page.evaluate(async () => (await window.hostReady).sdk.compiledBridgeModules())
  const checks = [{ module: 'MPUpdate', name: 'MPUpdate.watch', request: { __mp: envelope }, error: 'account_not_bound' }]
  if (modules.includes('MPFile')) {
    checks.push({ module: 'MPFile', name: 'MPFile.upload', request: { __mp: envelope, path: 'difile://tmp/sample.png' },
      error: 'capability_missing' })
  }
  const worker = serviceWorker(page)
  const responses = await invokeWorker(worker, checks)
  assert.deepEqual(responses, checks.map(check => ({ failure: fixtureFailure(catalog, check.error, check.name) })))
  const [auth] = await invokeWorker(worker, [{ module: 'MPAuth', name: 'MPAuth.watch', request: { __mp: envelope } }])
  assert.match(auth.success?.sub ?? '', /^w_/)
  await verifyAuthStream(worker, envelope, auth.success.sub,
    [{ type: 'event', seq: 1, payload: { kind: 'auth_changed', account_state: 'unbound', scopes: [] } }])
  return { file: modules.includes('MPFile') }
}

/** Confirms older distribution replies still authorize startup and fail the metadata query explicitly. */
export async function verifyLegacyLaunchBridge(page, selector) {
  const catalog = loadCatalog()
  const event = 'MPUpdate.getLaunchInfo'
  const result = await page.evaluate(async ({ selector, event, envelope }) => {
    const { sdk } = await window.hostReady
    const plan = await sdk.prepareLaunch(selector)
    try {
      const data = JSON.stringify({ __mp: { ...envelope, appId: plan.app_id, ticket: plan.ticket } })
      return { allowed: plan.allowed, success: await sdk.bridgeInvoke('MPUpdate', event, data, plan.app_id) }
    } catch (failure) {
      return { allowed: plan.allowed, failure }
    } finally {
      if (plan.allowed) sdk.closeLaunchTicket(plan.ticket, plan.app_id)
    }
  }, { selector, event, envelope: catalog.envelope })
  assert.deepEqual(result, { allowed: true, failure: fixtureFailure(catalog, 'launch_info_unavailable', event) })
}

/** Runs the wire fixtures against the public WASM SDK and the dimina service worker. */
export async function verifyBridgeCatalog(page, { appId, ticket, virtualFilePrefix, developerUrl }) {
  const catalog = loadCatalog()
  const capabilities = catalog.modules.find(module => module.module === 'MPAuth')
    .events.find(event => event.event === '__hello').success.capabilities
  const metadata = await page.evaluate(async () => {
    const host = await window.hostReady
    return { modules: host.sdk.compiledBridgeModules(), appId: window.launchFixture.appId }
  })
  assert.equal(metadata.appId, appId)
  assert.equal(metadata.modules.includes('MPP2P'), false)
  const entries = catalog.modules.flatMap(module => module.events.map(event => {
    const { request, success } = materializeFixture(catalog, event, ticket)
    if (request) request.__mp.appId = appId
    if (request?.path?.startsWith('difile://')) {
      request.path = virtualFilePrefix + request.path.slice('difile://'.length)
    }
    if (event.module === 'MPRequest' && event.event === 'request') request.url = developerUrl
    if (event.module === 'MPUpdate' && event.event === 'track') request.events[0].ts = Date.now()
    return {
      name: `${event.module}.${event.event}`, module: event.module, stream: event.event === 'onEvent',
      request, success, implemented: event.implemented, feature: event.feature,
      nativeOnly: module.native_only || event.native_only === true,
      available: metadata.modules.includes(event.module),
      missingCapability: event.event === '__hello' ? undefined
        : [module.capability, event.capability].find(required => required && !capabilities.includes(required)),
    }
  }))
  const workerEntries = entries.filter(entry => entry.available && !entry.stream && !entry.feature)
  const worker = serviceWorker(page)
  const deferred = new Set(['MPRequest.request', 'MPUpdate.flush'])
  // Watches must precede the first grant, and tracking must precede its flush.
  const workerResponses = await invokeWorker(worker, workerEntries.filter(entry => !deferred.has(entry.name)))
  for (const [index, entry] of workerEntries.entries()) {
    if (!deferred.has(entry.name)) continue
    const [response] = await invokeWorker(worker, [entry])
    workerResponses.splice(index, 0, response)
  }
  const stream = entries.find(entry => entry.name === 'MPUpdate.onEvent')
  const authStream = entries.find(entry => entry.name === 'MPAuth.onEvent')
  const taskStreams = entries.filter(entry => entry.stream && ['MPFile', 'MPMedia'].includes(entry.module)
    && entry.available && !entry.missingCapability)
  const hostEntries = entries.filter(entry => entry !== stream && entry !== authStream
    && !taskStreams.includes(entry) && !workerEntries.includes(entry))
  const hostResponses = await page.evaluate(async ({ entries, appId, ticket }) => {
    const { sdk } = await window.hostReady
    return Promise.all(entries.map(async entry => {
      try {
        if (!entry.stream) {
          const response = await sdk.bridgeInvoke(entry.module, entry.name, JSON.stringify(entry.request), appId)
          return { success: JSON.parse(response) }
        }
        const subscription = sdk.bridgeSubscribe(entry.module, ticket, () => {}, appId)
        subscription.cancel()
        subscription.free()
        return { subscribed: true }
      } catch (failure) {
        return { failure }
      }
    }))
  }, { entries: hostEntries, appId, ticket })

  const failure = (name, entry) => fixtureFailure(catalog, name, entry.name, entry.stream)
  const capabilityFailure = entry => ({
    ...failure('capability_missing', entry),
    errMsg: `${entry.name}:fail capability not declared: ${entry.missingCapability}`,
    details: { capability: entry.missingCapability },
  })

  for (const [index, entry] of workerEntries.entries()) {
    const response = workerResponses[index]
    if (entry.nativeOnly) {
      assert.deepEqual(response, { failure: failure('surface_disabled', entry) }, entry.name)
    } else if (entry.missingCapability) {
      assert.deepEqual(response, { failure: capabilityFailure(entry) }, entry.name)
    } else if (!entry.implemented) {
      assert.deepEqual(response, { failure: failure('not_implemented', entry) }, entry.name)
    } else if (entry.name === 'MPAuth.authorize') {
      // The catalog requests profile while this launch receipt approves only openid.
      assert.deepEqual(response, { failure: failure('invalid_scope', entry) }, entry.name)
    } else if (entry.name.endsWith('.__hello')) {
      const { contract_release_id, ...reported } = response.success ?? {}
      assert.match(contract_release_id ?? '', /^(?:dev|[0-9a-f]{12})-[0-9a-f]{8}$/)
      const { contract_release_id: _, ...expected } = entry.success
      assert.deepEqual(reported, { ...expected, modules: metadata.modules, platform: 'web' }, entry.name)
    } else if (entry.name.endsWith('.watch')) {
      assert.match(response.success?.sub ?? '', /^w_/, entry.name)
    } else {
      const expected = entry.name === 'MPUpdate.getLaunchInfo'
        ? { ...entry.success, version_code: 7, version_name: '7.0.0' } : entry.success
      assert.deepEqual(response, { success: expected }, entry.name)
    }
  }
  for (const [index, entry] of hostEntries.entries()) {
    const response = hostResponses[index]
    // The WASM IM feature includes its group operations.
    const compiled = entry.available && !entry.nativeOnly && (!entry.feature || entry.feature === 'im-group')
    const name = compiled ? 'not_implemented' : 'surface_disabled'
    const expected = compiled && entry.missingCapability
      ? capabilityFailure(entry) : failure(name, entry)
    assert.deepEqual(response, { failure: expected }, entry.name)
  }

  const envelope = { ...catalog.envelope, appId, ticket }
  const wrongTicket = { module: 'MPUpdate', name: 'MPUpdate.watch', request: { __mp: { ...envelope, ticket: 'invalid' } } }
  const wrongApp = { module: 'MPUpdate', name: 'MPUpdate.watch',
    request: { __mp: { ...envelope, appId: 'mp_app_00000000000000000000000001' } } }
  const oldShell = { module: 'MPAuth', name: 'MPAuth.__hello', request: { __mp: { ...envelope, v: 0 } } }
  const oversized = { module: 'MPUpdate', name: 'MPUpdate.track', request: { __mp: envelope, extra: 'a'.repeat(512 * 1024 + 1) } }
  const preflight = await invokeWorker(worker, [wrongTicket, wrongApp, oldShell, oversized])
  assert.deepEqual(preflight, [
    { failure: failure('ticket_mismatch', wrongTicket) },
    { failure: failure('ticket_mismatch', wrongApp) },
    { failure: failure('bridge_too_old', oldShell) },
    { failure: failure('payload_too_large', oversized) },
  ])
  if (metadata.modules.includes('MPRequest')) {
    const deniedRequest = { module: 'MPRequest', name: 'MPRequest.request',
      request: { __mp: envelope, url: 'https://localhost/status', method: 'GET', with_token: true } }
    assert.deepEqual(await invokeWorker(worker, [deniedRequest]), [
      { failure: failure('manifest_domain_denied', deniedRequest) },
    ])
  }
  if (metadata.modules.includes('MPFile')) {
    const otherApp = 'mp_app_00000000000000000000000001'
    const unsafePaths = [
      '/tmp/avatar.png',
      'difile://tmp/avatar.png',
      `${virtualFilePrefix}usr/../avatar.png`,
      `${virtualFilePrefix}usr/%2e%2e/avatar.png`,
      `${virtualFilePrefix}usr/${otherApp}/avatar.png`,
    ]
    const invalidFiles = unsafePaths.map(path => ({
      module: 'MPFile', name: 'MPFile.upload', request: { __mp: envelope, path },
    }))
    assert.deepEqual(await invokeWorker(worker, invalidFiles), invalidFiles.map(entry => ({
      failure: failure('invalid_virtual_path', entry),
    })))
  }
  const watch = workerResponses[workerEntries.findIndex(entry => entry.name === 'MPUpdate.watch')]
  const auth = workerResponses[workerEntries.findIndex(entry => entry.name === 'MPAuth.watch')]
  const authPackets = [authStream.success]
  if (metadata.modules.includes('MPRequest')) {
    authPackets.push({ ...authStream.success, seq: 2, payload: { ...authStream.success.payload, scopes: ['openid'] } })
  }
  await verifyAuthStream(worker, envelope, auth.success.sub, authPackets)
  const hello = workerResponses[workerEntries.findIndex(entry => entry.name === 'MPAuth.__hello')]
  const taskWatches = taskStreams.map(({ module }) => {
    const index = workerEntries.findIndex(entry => entry.name === `${module}.watch`)
    return { module, sub: workerResponses[index].success.sub }
  })
  await verifyReadinessStream(page, worker, envelope, watch.success.sub, stream, hello.success, taskWatches)
  return {
    total: workerEntries.length + hostEntries.length + 2 + taskStreams.length,
    worker: workerEntries.length + 2 + taskStreams.length,
    host: hostEntries.length,
  }
}
