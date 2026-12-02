import assert from 'node:assert/strict'
import { execFileSync } from 'node:child_process'
import { createHash, createHmac, createPublicKey, hkdfSync, randomBytes, verify } from 'node:crypto'
import { mkdtemp, readFile, rm } from 'node:fs/promises'
import { createServer, request as httpRequest } from 'node:http'
import { createServer as createTlsServer } from 'node:https'
import { tmpdir } from 'node:os'
import { basename, join } from 'node:path'
import { test } from 'node:test'
import { chromium, webkit } from 'playwright-core'
import { verifyBridgeCatalog, verifyBridgeHandlerLatency, verifyDeveloperAuthorization, verifyImGroupWorker, verifyImConnectionStream, verifyImWatchOverflow, verifyLegacyLaunchBridge, verifyPublicSdk, verifyUnboundBridge } from './bridge-catalog.mjs'

const appId = 'mp_app_01K99YKXYVF3ER0CQ2VP4SH0ZZ'
const selector = 'demo_app'
const sdkPath = process.env.MP_TEST_WASM_HOST_PKG
const imSdkPath = process.env.MP_TEST_WASM_IM_PKG
const diminaPath = process.env.MP_TEST_DIMINA_DIST
const appPath = process.env.MP_TEST_DIMINA_APP
const mittPath = process.env.MP_TEST_DIMINA_MITT
const fixtureHostKey = 'hk_' + 'A'.repeat(24)
const fixtureHostSecret = 'A'.repeat(43)
const fixtureSigningKey = Buffer.from(hkdfSync('sha256', fixtureHostSecret, fixtureHostKey, 'mp-host-sign-v1', 32))
const measureBridge = process.env.MP_TEST_BRIDGE_PERF === '1'
const browserName = process.env.MP_TEST_BROWSER ?? 'chrome'
assert.ok(['chrome', 'chromium', 'webkit'].includes(browserName), 'MP_TEST_BROWSER must be chrome, chromium or webkit')
const browserTitle = { chrome: 'Chrome', chromium: 'Chromium', webkit: 'WebKit' }[browserName]

/** Starts the selected installed engine without downloading any binaries. */
async function openBrowser(t) {
  const browser = browserName === 'webkit'
    ? await webkit.launch({ executablePath: process.env.MP_TEST_WEBKIT_EXECUTABLE })
    : await chromium.launch(browserName === 'chrome' ? { channel: 'chrome' } : {})
  t.after(() => browser.close())
  t.diagnostic(`${browserTitle} ${browser.version()}`)
  return browser
}

const hostPage = (virtualFilePrefix, imCredentialsFixture) => `<!doctype html><meta charset="utf-8"><link rel="stylesheet" href="/dimina/index.css">
<div id="mount"></div><script type="importmap">{"imports":{"mitt":"/dimina/mitt.mjs"}}</script>
<script type="module">
  import { createContainer } from '/dimina/index.js'
  import { createMiniProgramWebHost } from '/sdk/index.js'
  const virtualFilePrefix = ${JSON.stringify(virtualFilePrefix)}
  const { publicKey, privateKey } = await crypto.subtle.generateKey('Ed25519', false, ['sign', 'verify'])
  window.hostReady = createMiniProgramWebHost({
    loadWasm: () => import('/wasm/mp_sdk_wasm.js'),
    config: {
      hostKey: ${JSON.stringify(fixtureHostKey)}, hostSecret: ${JSON.stringify(fixtureHostSecret)}, baseUrl: location.origin,
      storageRoot: 'launch-test', deviceId: 'chromium-fixture', virtualFilePrefix,
      ${imCredentialsFixture ? "im: {wireAppRef: 'mp_fixture', noisePrivateKey: new Uint8Array(32).fill(24)}," : ''}
    },
    ports: {
      devicePublicKey: new Uint8Array(await crypto.subtle.exportKey('raw', publicKey)),
      async signDevice(message) { return new Uint8Array(await crypto.subtle.sign('Ed25519', privateKey, message)) },
      hostUserTokenProvider: window.hostUserTokenProvider,
    },
    createContainer(options) {
      if (${measureBridge}) {
        for (const [module, handler] of Object.entries(options.extModules)) {
          options.extModules[module] = function (call) {
            const samples = window.bridgeHandlerSamples
            if (!samples || samples.module !== module || samples.event !== call.event) return handler.call(this, call)
            const start = performance.now()
            try {
              return handler.call(this, call)
            } finally {
              samples.times.push(performance.now() - start)
            }
          }
        }
      }
      return createContainer(options)
    },
    containerOptions: { mount: document.getElementById('mount'), pageFrameUrl: location.origin + '/pageFrame.html', virtualFilePrefix },
  })
</script>`
// The dimina library build leaves the Vue mode for its consumer to supply.
const framePage = `<!doctype html><meta charset="utf-8"><link rel="stylesheet" href="/dimina/pageFrame.css">
<body class="dd-page"><script>globalThis.process = { env: { NODE_ENV: 'production' } }</script>
<script type="module" src="/dimina/pageFrame.js"></script>`

/** Runs the developer API on a temporary TLS listener bound to loopback. */
async function developerFixture(t) {
  const directory = await mkdtemp(join(tmpdir(), 'mp-bridge-tls-'))
  t.after(() => rm(directory, { recursive: true, force: true }))
  const keyPath = join(directory, 'localhost.key')
  const certPath = join(directory, 'localhost.pem')
  execFileSync('openssl', ['req', '-x509', '-newkey', 'rsa:2048',
    '-nodes', '-keyout', keyPath, '-out', certPath, '-subj', '/CN=localhost',
    '-addext', 'subjectAltName=DNS:localhost', '-days', '1'],
  { stdio: 'ignore' })
  const accessToken = `mpat_${randomBytes(32).toString('base64url')}`
  let hostOrigin
  let received = 0
  const server = createTlsServer({ key: await readFile(keyPath), cert: await readFile(certPath), maxVersion: 'TLSv1.2' }, (request, response) => {
    if (request.url !== '/status' || request.headers.origin !== hostOrigin) {
      response.writeHead(404).end()
      return
    }
    if (request.method === 'OPTIONS') {
      response.writeHead(204, { 'access-control-allow-origin': hostOrigin,
        'access-control-allow-methods': 'GET', 'access-control-allow-headers': 'authorization' }).end()
      return
    }
    if (request.method !== 'GET' || request.headers.authorization !== `Bearer ${accessToken}`) {
      response.writeHead(403).end()
      return
    }
    received++
    response.writeHead(200, { 'access-control-allow-origin': hostOrigin, 'content-type': 'application/json' })
    response.flushHeaders()
    response.end(JSON.stringify({ isReady: true }))
  })
  await new Promise(resolve => server.listen(0, '127.0.0.1', resolve))
  t.after(() => new Promise(resolve => server.close(resolve)))
  const authority = `localhost:${server.address().port}`
  return { authority, url: `https://${authority}/status`, accessToken,
    setHostOrigin(value) { hostOrigin = value },
    get received() { return received },
  }
}

/** Serves a signed-request fixture, the generated SDK, and actual dimina worker and rendering assets. */
async function fixtureServer(capabilities = [], virtualFilePrefix = 'difile://', { imPackage, developer, authBackend, mappedHost } = {}) {
  const ticket = `mplt_${randomBytes(32).toString('base64url')}`
  const manifest = `mpmt_${randomBytes(32).toString('base64url')}`
  const hostUser = `mphu_${randomBytes(32).toString('base64url')}`
  const deviceSession = authBackend?.device ?? `mpdv_${randomBytes(32).toString('base64url')}`
  const rotatedHostUser = mappedHost && `mphu_${randomBytes(32).toString('base64url')}`
  const rotatedDevice = mappedHost && `mpdv_${randomBytes(32).toString('base64url')}`
  const authorizationCode = `mpac_${randomBytes(32).toString('base64url')}`
  const accessToken = developer?.accessToken ?? `mpat_${randomBytes(32).toString('base64url')}`
  const scope = developer || mappedHost ? 'openid' : 'im.session'
  const challenge = randomBytes(32)
  let devicePublicKey
  const now = Date.now()
  const deviceKey = 'mp_dk_0000000000000000000000000V'
  const manifestPath = `/v1/dist/apps/${appId}/manifest`
  const dimina = new Map(['index.js', 'index.css', 'service.js', 'pageFrame.js', 'pageFrame.css']
    .map(name => [`/dimina/${name}`, join(diminaPath, name)]))
  dimina.set('/dimina/mitt.mjs', mittPath)
  const miniappRoot = new URL('../../../miniapp-js/', import.meta.url)
  const miniappPkg = JSON.parse(await readFile(new URL('package.json', miniappRoot), 'utf8'))
  const miniappEntries = new Set(['./dist/runtime.mjs', ...Object.values(miniappPkg.exports).map(entry => entry.import)])
  const staticFiles = new Map([
    ...dimina,
    ['/sdk/index.js', new URL('../dist/index.js', import.meta.url)],
    ['/sdk/launch.js', new URL('../dist/launch.js', import.meta.url)],
    ['/sdk/bridgeEvents.js', new URL('../dist/bridgeEvents.js', import.meta.url)],
    ['/sdk/consent.js', new URL('../dist/consent.js', import.meta.url)],
    ['/sdk/nativeAccount.js', new URL('../dist/nativeAccount.js', import.meta.url)],
    ...Array.from(miniappEntries, entry => [`/sdk/miniapp/${basename(entry)}`, new URL(entry, miniappRoot)]),
    ['/wasm/mp_sdk_wasm.js', join(imPackage ?? sdkPath, 'mp_sdk_wasm.js')],
    ['/wasm/mp_sdk_wasm_bg.wasm', join(imPackage ?? sdkPath, 'mp_sdk_wasm_bg.wasm')],
  ])
  for (const name of ['app-config.json', 'app.css', 'logic.js', 'pages_index.js', 'pages_index.css']) {
    const item = `${appId}/main/${name}`
    staticFiles.set(`/apps/${item}`, join(appPath, item))
  }
  const observed = []
  let refusal
  let legacyTicket
  let pkceChallenge
  let origin
  const server = createServer(async (request, response) => {
    const url = new URL(request.url, origin)
    if (measureBridge) {
      // WebKit rounds the standard clock to 1 ms. Isolate the timing fixture for sub-ms samples.
      response.setHeader('cross-origin-opener-policy', 'same-origin')
      response.setHeader('cross-origin-embedder-policy', 'require-corp')
    }
    const json = data => response.writeHead(200, { 'content-type': 'application/json' })
      .end(JSON.stringify({ code: 0, data }))
    try {
      if (url.pathname === '/' || url.pathname === '/pageFrame.html') {
        response.writeHead(200, { 'content-type': 'text/html' }).end(url.pathname === '/' ? hostPage(virtualFilePrefix, imPackage) : framePage)
      } else if (authBackend && ['/oauth2/authorize', '/oauth2/authorize:consent'].includes(url.pathname)) {
        assert.equal(request.method, 'POST')
        assert.ok(request.headers.authorization === `Device ${deviceSession}`)
        const buffers = []
        for await (const buffer of request) buffers.push(buffer)
        const body = Buffer.concat(buffers)
        const payload = JSON.parse(body)
        if (url.pathname === '/oauth2/authorize') {
          assert.equal(payload.client_id, appId)
          assert.equal(payload.code_challenge_method, 'S256')
          pkceChallenge = payload.code_challenge
        }
        const upstream = await fetch(new URL(url.pathname, authBackend.origin), {
          method: 'POST', headers: { authorization: request.headers.authorization, 'content-type': 'application/json' }, body,
        })
        const bytes = Buffer.from(await upstream.arrayBuffer())
        const result = JSON.parse(bytes)
        if (url.pathname === '/oauth2/authorize:consent' && payload.decision === 'deny') {
          assert.deepEqual(result.data, { status: 'denied' })
        }
        observed.push(`auth:${result.data?.status ?? result.code}`)
        response.writeHead(upstream.status, { 'content-type': 'application/json' }).end(bytes)
      } else if ((imPackage || developer || mappedHost) && ['/oauth2/authorize', '/oauth2/token', '/oauth2/im:credentials'].includes(url.pathname)) {
        assert.equal(request.method, 'POST')
        const buffers = []
        for await (const buffer of request) buffers.push(buffer)
        const body = Buffer.concat(buffers).toString('utf8')
        if (url.pathname === '/oauth2/authorize') {
          assert.ok(request.headers.authorization === `Device ${rotatedDevice || deviceSession}`)
          const grant = JSON.parse(body)
          assert.equal(grant.scope, scope)
          assert.equal(grant.client_id, mappedHost ? appId : `${appId}.sdk`)
          pkceChallenge = grant.code_challenge
          if (mappedHost) observed.push('authorize:rotated')
          json({ status: 'code', code: authorizationCode, expires_in: 60 })
        } else if (url.pathname === '/oauth2/token') {
          assert.ok(request.headers.authorization === `Device ${deviceSession}`)
          const grant = new URLSearchParams(body)
          assert.ok(grant.get('code') === authorizationCode)
          assert.equal(createHash('sha256').update(grant.get('code_verifier')).digest('base64url'), pkceChallenge)
          response.writeHead(200, { 'content-type': 'application/json' }).end(JSON.stringify({
            access_token: accessToken, token_type: 'Bearer', scope, expires_in: 900,
          }))
        } else {
          assert.ok(request.headers.authorization === `Bearer ${accessToken}`)
          assert.ok(request.headers['x-device-session'] === deviceSession)
          const signed = Buffer.concat([
            Buffer.from('mp-im:wire2-device-key:v1\0'), createHash('sha256').update(deviceSession).digest(),
            Buffer.from(request.headers['x-wire2-device-key'], 'hex'),
          ])
          assert.ok(verify(null, signed, devicePublicKey, Buffer.from(request.headers['x-wire2-device-proof'], 'hex')))
          observed.push('deny-im-credentials')
          response.writeHead(403, { 'content-type': 'application/json' }).end(JSON.stringify({
            code: 3801, error_key: 'error.im.session', message: 'private fixture denial',
          }))
        }
      } else if (url.pathname === '/v1/dist/events') {
        assert.equal(request.method, 'POST')
        const buffers = []
        for await (const buffer of request) buffers.push(buffer)
        const raw = Buffer.concat(buffers)
        const hash = createHash('sha256').update(raw).digest('hex')
        const proof = `POST\n/v1/dist/events\n\n${request.headers['x-host-ts']}\n${hash}`
        const expected = createHmac('sha256', fixtureSigningKey).update(proof).digest('hex')
        assert.equal(request.headers['x-host-key'], fixtureHostKey)
        assert.ok(request.headers['x-host-sign'] === expected, 'tracked batch is signed by the fixture host')
        const body = JSON.parse(raw)
        assert.equal(body.events.length, 1)
        assert.equal(body.events[0].app_id, appId)
        assert.equal(body.events[0].version_code, 7)
        assert.equal(body.events[0].type, 'launch')
        assert.equal(body.os, 'web')
        observed.push('events')
        json({ accepted: 1, dropped: 0 })
      } else if (['/v1/dist/device:register', '/v1/dist/launch:check',
        '/oauth2/device:challenge', '/oauth2/device:session'].includes(url.pathname)) {
        assert.equal(request.method, 'POST')
        assert.equal(Boolean(request.headers['x-host-sign']), true)
        const buffers = []
        for await (const buffer of request) buffers.push(buffer)
        const body = JSON.parse(Buffer.concat(buffers))
        if (url.pathname.endsWith('register')) {
          assert.equal(body.platform, 'web')
          devicePublicKey = createPublicKey({ key: { kty: 'OKP', crv: 'Ed25519', x: body.public_key }, format: 'jwk' })
          observed.push('register')
          json({ device_key_ref: deviceKey, manifest_token: manifest,
            manifest_token_expires_at: new Date(now + 30 * 86400_000).toISOString() })
        } else if (url.pathname.endsWith('launch:check')) {
          assert.equal(body.app_id, selector)
          assert.equal(body.device_key_ref, deviceKey)
          observed.push('launch')
          json(refusal ? { allowed: false, reason: 'delisted', action: refusal } : {
            allowed: true, app_id: appId, path: 'pages/index', launch_ticket: legacyTicket ?? ticket,
            ...(legacyTicket ? {} : { version_code: 7, version_name: '7.0.0' }),
            ticket_expires_at: new Date(now + 3600_000).toISOString(), capabilities,
            scopes: authBackend ? ['profile', 'fixture.invalid'] : imPackage || developer || mappedHost ? [scope] : [],
            allowed_domains: { request: developer ? [developer.authority] : [], upload: [], download: [], socket: [] },
          })
        } else if (url.pathname.endsWith('device:challenge')) {
          assert.equal(body.device_key_ref, deviceKey)
          json({ challenge: challenge.toString('base64url'), expires_in: 60 })
        } else {
          assert.equal(body.device_key_ref, deviceKey)
          const message = Buffer.concat([challenge, Buffer.from('https://127.0.0.1')])
          assert.equal(verify(null, message, devicePublicKey, Buffer.from(body.signature, 'base64url')), true)
          const userRef = 'mp_usr_01K99YKXYVF3ER0CQ2VP4SH0ZZ'
          if (mappedHost && observed.includes('device:initial') && body.host_user_token == null) {
            observed.push('device:rejected')
            response.writeHead(401, { 'content-type': 'application/json' }).end(JSON.stringify({ code: 3414 }))
          } else if (mappedHost && body.host_user_token === rotatedHostUser) {
            observed.push('device:rotated')
            json({ device_session: rotatedDevice, user_ref: userRef, expires_in: 86400 })
          } else {
            assert.ok(body.host_user_token === hostUser, 'device binding must use the cached host token')
            if (mappedHost) observed.push('device:initial')
            json({ device_session: deviceSession, user_ref: userRef, expires_in: mappedHost ? 3600 : 86400 })
          }
        }
      } else if (url.pathname === manifestPath) {
        assert.equal(request.method, 'GET')
        assert.deepEqual([...url.searchParams.keys()].sort(), ['lang', 'mt'])
        assert.equal(url.searchParams.get('mt') === manifest, true)
        assert.equal(request.headers.authorization, undefined)
        observed.push('manifest')
        json({ appId, webBaseUrl: `${origin}/apps/` })
      } else if (staticFiles.has(url.pathname)) {
        const extension = url.pathname.split('.').at(-1)
        const type = { css: 'text/css', js: 'text/javascript', mjs: 'text/javascript',
          json: 'application/json', wasm: 'application/wasm' }[extension]
        response.writeHead(200, { 'content-type': type }).end(await readFile(staticFiles.get(url.pathname)))
      } else {
        response.writeHead(404).end()
      }
    } catch {
      observed.push('fixture-error')
      if (!response.headersSent) response.writeHead(500)
      response.end()
    }
  })
  await new Promise(resolve => server.listen(0, '127.0.0.1', resolve))
  origin = `http://127.0.0.1:${server.address().port}`
  return {
    origin, ticket, hostUser, rotatedHostUser, observed,
    verifyPkce(verifier) { return createHash('sha256').update(verifier).digest('base64url') === pkceChallenge },
    setRefusal(value) { refusal = value },
    useLegacyReceipt() {
      refusal = undefined
      legacyTicket = `mplt_${randomBytes(32).toString('base64url')}`
    },
    close: () => new Promise(resolve => server.close(resolve)),
  }
}

test(`BR-08 and BD-02 Web launch with WASM, dimina, and ${browserTitle}`, { timeout: 45_000 }, async t => {
  assert.ok(sdkPath && diminaPath && appPath && mittPath, 'set the four MP_TEST artifact paths')
  const fixture = await fixtureServer()
  t.after(fixture.close)
  const browser = await openBrowser(t)
  const page = await browser.newPage()
  const errors = []
  const redact = value => value.replace(/(?:mplt|mpmt)_[a-zA-Z0-9_-]+/g, '[redacted]')
  page.on('pageerror', error => errors.push(redact(error.message)))
  page.on('console', message => {
    if (message.type() === 'error') errors.push(redact(message.text()))
  })
  page.on('response', response => {
    if (response.status() >= 400) errors.push(`${response.status()} ${new URL(response.url()).pathname}`)
  })
  await page.goto(fixture.origin)
  await page.waitForFunction(() => window.hostReady !== undefined)
  assert.equal(await page.evaluate(async ({ selector, ticket }) => {
    const host = await window.hostReady
    const app = await host.startMiniProgram(selector, 'pages/index?mode=contract')
    window.launchFixture = app
    return app.appInfo.query.__mpt === ticket
  }, { selector, ticket: fixture.ticket }), true)
  try {
    const frame = page.frameLocator('iframe')
    await frame.getByText('Launch ticket received', { exact: true }).waitFor({ timeout: 10_000 })
    await frame.getByText('Web bridge handshake confirmed', { exact: true }).waitFor({ timeout: 10_000 })
    await frame.getByText('Launch release confirmed', { exact: true }).waitFor({ timeout: 10_000 })
  } catch (error) {
    t.diagnostic(errors.join('\n'))
    throw error
  }
  assert.equal(new URL(page.url()).search.length, 0, 'launch credentials must stay out of the browser URL')
  assert.deepEqual(fixture.observed, ['register', 'launch', 'manifest'])
  const auth = await verifyUnboundBridge(page, { ticket: fixture.ticket, appId })
  if (process.env.MP_TEST_BRIDGE_FILE === '1') assert.equal(auth.file, true)
  const bridgeResults = await page.evaluate(async ({ ticket, appId }) => {
    const { sdk } = await window.hostReady
    const data = JSON.stringify({ __mp: { v: 1, appId, ticket, rid: '0193fc00-0000-7000-8000-000000000001' } })
    return Promise.all([['MPP2P', 'MPP2P.discover'], ['MPAuth', 'MPAuth.login'], ['MPUpdate', 'track']]
      .map(async ([module, event]) => {
        try {
          await sdk.bridgeInvoke(module, event, data, appId)
          return null
        } catch (error) {
          return { code: error.code, reason: error.details?.reason, message: error.errMsg }
        }
      }))
  }, { ticket: fixture.ticket, appId })
  assert.deepEqual(bridgeResults, [
    { code: 9012, reason: 'not_compiled', message: 'MPP2P.discover:fail surface disabled' },
    { code: 9012, reason: 'not_implemented', message: 'MPAuth.login:fail surface disabled' },
    { code: 9013, reason: undefined, message: 'MPBridge.unknown:fail unknown bridge event' },
  ])
  assert.equal(await page.evaluate(async ({ ticket, appId }) => {
    const host = await window.hostReady
    await host.container.application.destroyRootView(window.launchFixture)
    try {
      host.sdk.verifyLaunchTicket(ticket, appId)
      return 0
    } catch (error) {
      return error.code
    }
  }, { ticket: fixture.ticket, appId }), 1302)

  await page.evaluate(appId => sessionStorage.setItem(`dimina:manifest:${appId}`, 'fixture'), appId)
  for (const action of ['keep', 'uninstall']) {
    fixture.setRefusal(action)
    const result = await page.evaluate(async ({ selector, appId }) => {
      const host = await window.hostReady
      try {
        await host.startMiniProgram(selector)
        return null
      } catch (error) {
        return { name: error.name, code: error.code, errorKey: error.error_key, details: error.details,
          cached: sessionStorage.getItem(`dimina:manifest:${appId}`), views: host.container.application.views.length }
      }
    }, { selector, appId })
    assert.deepEqual(result, { name: 'LaunchRefused', code: 9018, errorKey: 'sdk.launch_refused', details: { reason: 'delisted', action },
      cached: action === 'keep' ? 'fixture' : null, views: 0 })
  }
  assert.deepEqual(fixture.observed, ['register', 'launch', 'manifest', 'launch', 'launch'])
  fixture.useLegacyReceipt()
  await verifyLegacyLaunchBridge(page, selector)
  assert.equal(fixture.observed.at(-1), 'launch')
})

test(`routes the generated bridge catalog through ${browserTitle} and the dimina worker`, { timeout: 40_000 }, async t => {
  assert.ok(sdkPath && diminaPath && appPath && mittPath, 'set the four MP_TEST artifact paths')
  const virtualFilePrefix = 'fixture+file://'
  const developer = await developerFixture(t)
  const fixture = await fixtureServer(['file', 'media', 'store', 'request'], virtualFilePrefix, { developer })
  developer.setHostOrigin(fixture.origin)
  t.after(fixture.close)
  const browser = await openBrowser(t)
  const page = await browser.newPage({ ignoreHTTPSErrors: true })
  const networkFailures = []
  page.on('requestfailed', request => networkFailures.push(`${new URL(request.url()).pathname} ${request.failure()?.errorText}`))
  await page.goto(fixture.origin)
  await page.waitForFunction(() => window.hostReady !== undefined)
  await page.evaluate(async ({ selector, ticket, appId, hostUser }) => {
    const host = await window.hostReady
    window.launchFixture = await host.startMiniProgram(selector, 'pages/index?mode=contract')
    window.boundFixture = await host.sdk.bindApp(appId, ticket, hostUser)
  }, { selector, ticket: fixture.ticket, appId, hostUser: fixture.hostUser })
  await page.frameLocator('iframe').getByText('Web bridge handshake confirmed', { exact: true }).waitFor({ timeout: 10_000 })
  await verifyPublicSdk(page)
  if (measureBridge) {
    const measurements = await verifyBridgeHandlerLatency(page, { appId, ticket: fixture.ticket })
    t.diagnostic(`BR-06 ${JSON.stringify(measurements)}`)
  }
  let matrix
  try {
    matrix = await verifyBridgeCatalog(page, { appId, ticket: fixture.ticket, virtualFilePrefix, developerUrl: developer.url })
  } catch (error) {
    t.diagnostic(JSON.stringify({ service: fixture.observed, developer: developer.received, networkFailures }))
    throw error
  }
  assert.equal(matrix.total, 81)
  assert.equal(developer.received, 1)
  assert.equal(fixture.observed.filter(entry => entry === 'events').length, 1)
  t.diagnostic(`${matrix.worker} events through dimina worker, ${matrix.host} through the browser WASM host`)
})

test('mapped host refresh preserves the browser application session', { timeout: 45_000 }, async t => {
  const fixture = await fixtureServer([], 'difile://', { mappedHost: true })
  t.after(fixture.close)
  const browser = await openBrowser(t)
  const page = await browser.newPage()
  await page.addInitScript(() => {
    window.hostUserTokenProvider = {
      token: null,
      reads: 0,
      refreshes: [],
      currentToken() {
        this.reads++
        return this.token
      },
      async requestRefresh(reason) {
        this.refreshes.push(reason)
        throw new Error('fixture host refresh failed')
      },
    }
    window.unhandledHostRefresh = false
    window.addEventListener('unhandledrejection', () => { window.unhandledHostRefresh = true })
  })
  await page.goto(fixture.origin)
  await page.waitForFunction(() => window.hostReady !== undefined)
  const result = await page.evaluate(async ({ selector, appId, ticket, hostUser, rotatedHostUser }) => {
    const host = await window.hostReady
    const { sdk } = host
    const provider = window.hostUserTokenProvider
    await host.startMiniProgram(selector)
    const bindFailure = async launchTicket => {
      try {
        await sdk.bindApp(appId, launchTicket)
        return 0
      } catch (error) {
        return error.code
      }
    }
    const invalidTicket = await bindFailure('invalid')
    const readsBeforeBind = provider.reads
    const missingToken = await bindFailure(ticket)
    if (missingToken !== 9011) throw new Error(`missing cached token returned ${missingToken}`)
    provider.token = hostUser
    const session = await sdk.bindApp(appId, ticket)
    const authorize = () => sdk.bridgeInvoke('MPAuth', 'MPAuth.authorize', JSON.stringify({
      scopes: ['openid'], prompt: 'none',
      __mp: { v: 1, appId, ticket, rid: '0193fc00-0000-7000-8000-000000000001' },
    }), appId)
    let rejection
    try {
      await authorize()
    } catch (error) {
      rejection = error.code
    }
    provider.token = rotatedHostUser
    await sdk.updateHostUserToken(rotatedHostUser)
    const { code, granted_scopes: scopes } = JSON.parse(await authorize())
    return {
      invalidTicket, readsBeforeBind, reads: provider.reads, refreshes: provider.refreshes, rejection,
      unhandledRefresh: window.unhandledHostRefresh,
      account: session.readiness().account, scopes, granted: /^mpac_[A-Za-z0-9_-]{43}$/.test(code),
    }
  }, { selector, appId, ticket: fixture.ticket, hostUser: fixture.hostUser, rotatedHostUser: fixture.rotatedHostUser })
  assert.deepEqual(result, {
    invalidTicket: 1302, readsBeforeBind: 0, reads: 2, refreshes: ['rejected'], rejection: 1000,
    unhandledRefresh: false, account: 'authenticated', scopes: ['openid'], granted: true,
  })
  assert.deepEqual(fixture.observed, [
    'register', 'launch', 'manifest', 'device:initial', 'device:rejected', 'device:rotated', 'authorize:rotated',
  ])
})

if (process.env.MP_TEST_AUTHORIZE_ORIGIN) {
  test(`${browserTitle} developer authorization uses live Auth and the real Dimina Worker`, async t => {
    assert.ok(sdkPath && diminaPath && appPath && mittPath, 'set the four MP_TEST artifact paths')
    const origin = new URL(process.env.MP_TEST_AUTHORIZE_ORIGIN)
    assert.equal(origin.origin, process.env.MP_TEST_AUTHORIZE_ORIGIN)
    assert.equal(origin.protocol, 'http:')
    assert.equal(origin.hostname, '127.0.0.1')
    assert.ok(origin.port)
    const device = process.env.MP_TEST_AUTHORIZE_DEVICE
    assert.ok(/^mpdv_[A-Za-z0-9_-]{43}$/.test(device ?? ''))
    const fixture = await fixtureServer([], 'difile://', { authBackend: { origin, device } })
    t.after(fixture.close)
    const browser = await openBrowser(t)
    const page = await browser.newPage()
    await page.goto(fixture.origin)
    await page.waitForFunction(() => window.hostReady !== undefined)
    await page.evaluate(async ({ selector, appId, ticket, hostUser }) => {
      const host = await window.hostReady
      await host.startMiniProgram(selector, 'pages/index?mode=contract')
      await host.sdk.bindApp(appId, ticket, hostUser)
    }, { selector, appId, ticket: fixture.ticket, hostUser: fixture.hostUser })
    await page.frameLocator('iframe').getByText('Web bridge handshake confirmed', { exact: true }).waitFor({ timeout: 10_000 })
    const { code, verifier } = await verifyDeveloperAuthorization(page, { appId, ticket: fixture.ticket })
    assert.ok(fixture.verifyPkce(verifier), 'worker verifier must match the server-bound S256 challenge')
    assert.deepEqual(fixture.observed.filter(entry => entry.startsWith('auth:')),
      ['auth:consent_required', 'auth:denied', 'auth:3412', 'auth:consent_required', 'auth:code'])
    const form = new URLSearchParams({ grant_type: 'authorization_code', client_id: appId,
      client_secret: process.env.MP_TEST_AUTHORIZE_CLIENT_SECRET, code, code_verifier: verifier }).toString()
    const exchanged = await new Promise((resolve, reject) => {
      const client = httpRequest(new URL('/oauth2/token', origin), { method: 'POST', headers: {
        host: process.env.MP_TEST_AUTHORIZE_ISSUER,
        'content-type': 'application/x-www-form-urlencoded', 'content-length': Buffer.byteLength(form),
      } }, response => {
        const buffers = []
        response.on('data', chunk => buffers.push(chunk))
        response.on('error', reject)
        response.on('end', () => {
          try { resolve({ status: response.statusCode, body: JSON.parse(Buffer.concat(buffers)) }) }
          catch (error) { reject(error) }
        })
      })
      client.on('error', reject)
      client.end(form)
    })
    assert.equal(exchanged.status, 200, `developer exchange returned ${exchanged.body.code ?? 'an unexpected status'}`)
    assert.ok(/^mpat_[A-Za-z0-9_-]{43}$/.test(exchanged.body.access_token ?? ''))
    assert.equal(exchanged.body.scope, 'profile')
  })
}

if (imSdkPath) {
  /** Opens one real Dimina worker with a repeatable, local credential denial. */
  async function openImFixture(t) {
    assert.ok(diminaPath && appPath && mittPath, 'set the three MP_TEST dimina artifact paths')
    const fixture = await fixtureServer(['im'], 'difile://', { imPackage: imSdkPath })
    t.after(fixture.close)
    const browser = await openBrowser(t)
    const page = await browser.newPage()
    await page.goto(fixture.origin)
    await page.waitForFunction(() => window.hostReady !== undefined)
    await page.evaluate(async selector => {
      const host = await window.hostReady
      window.launchFixture = await host.startMiniProgram(selector)
    }, selector)
    await page.frameLocator('iframe').getByText('Web bridge handshake confirmed', { exact: true }).waitFor({ timeout: 10_000 })
    return { page, fixture }
  }

  test('routes the four feature-gated MPIM group commands through the Dimina worker', { timeout: 40_000 }, async t => {
    const { page, fixture } = await openImFixture(t)
    const result = await verifyImGroupWorker(page, { appId, ticket: fixture.ticket })
    assert.deepEqual(result, ['MPIM.groupCreate', 'MPIM.groupInvite', 'MPIM.groupLeave', 'MPIM.groupOpen'])
    assert.deepEqual(fixture.observed, ['register', 'launch', 'manifest'])
  })

  test('BR-10 sends an IM credential denial to the Dimina worker stream', { timeout: 40_000 }, async t => {
    const { page, fixture } = await openImFixture(t)
    await verifyImConnectionStream(page, { appId, ticket: fixture.ticket, hostUser: fixture.hostUser })
    assert.deepEqual(fixture.observed, ['register', 'launch', 'manifest', 'deny-im-credentials'])
  })

  test('BR-10 recovers a Dimina worker watch after a single queue overflow', { timeout: 40_000 }, async t => {
    const { page, fixture } = await openImFixture(t)
    await verifyImWatchOverflow(page, { appId, ticket: fixture.ticket, hostUser: fixture.hostUser })
    assert.deepEqual(fixture.observed, ['register', 'launch', 'manifest', ...Array(256).fill('deny-im-credentials')])
  })
}
