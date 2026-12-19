import assert from 'node:assert/strict'
import { readFile } from 'node:fs/promises'
import { createServer } from 'node:http'
import { createInterface } from 'node:readline'
import { join } from 'node:path'
import { test } from 'node:test'
import { chromium, webkit } from 'playwright-core'
import { nativeAccountSample, startNativeAccountFixture } from '../../../tests/native-account-fixture.mjs'

/** Serves only the built Web host and WASM files required by the account tests. */
function nativeAssets() {
  const sdkPath = process.env.MP_TEST_WASM_HOST_PKG
  assert.ok(sdkPath, 'set MP_TEST_WASM_HOST_PKG to a Web host build')
  const assets = new Map([
    ...['index.js', 'launch.js', 'bridgeEvents.js', 'consent.js', 'nativeAccount.js']
      .map(name => [`/web/${name}`, new URL(`../dist/${name}`, import.meta.url)]),
    ['/wasm/mp_sdk_wasm.js', join(sdkPath, 'mp_sdk_wasm.js')],
    ['/wasm/mp_sdk_wasm_bg.wasm', join(sdkPath, 'mp_sdk_wasm_bg.wasm')],
  ])
  return async (request, response) => {
    if (request.url === '/') {
      response.writeHead(200, { 'content-type': 'text/html' }).end('<!doctype html><meta charset="utf-8"><body></body>')
      return
    }
    const file = assets.get(request.url)
    if (!file) {
      response.writeHead(404).end()
      return
    }
    const contentType = request.url.endsWith('.wasm') ? 'application/wasm' : 'application/javascript'
    const bytes = await readFile(file)
    response.writeHead(200, { 'content-type': contentType }).end(bytes)
  }
}

/** Boots the generated SDK and a genuine browser WebCrypto signing port. */
async function openNativeBrowser(t, origin, { host, secret }) {
  const browserName = process.env.MP_TEST_BROWSER ?? 'chrome'
  assert.ok(['chrome', 'chromium', 'webkit'].includes(browserName))
  const browser = browserName === 'webkit'
    ? await webkit.launch({ executablePath: process.env.MP_TEST_WEBKIT_EXECUTABLE })
    : await chromium.launch(browserName === 'chrome' ? { channel: 'chrome' } : {})
  t.after(() => browser.close())
  const page = await browser.newPage({ locale: 'en-US' })
  await page.goto(origin)
  await page.evaluate(async ({ host, secret }) => {
    const { createHostWeb, createNativeAppBinder } = await import('/web/index.js')
    const { publicKey, privateKey } = await crypto.subtle.generateKey('Ed25519', false, ['sign', 'verify'])
    const { sdk } = await createHostWeb({
      loadWasm: () => import('/wasm/mp_sdk_wasm.js'),
      config: { hostKey: host, hostSecret: secret, baseUrl: location.origin,
        storageRoot: 'native-account-browser', deviceId: 'browser-probe', nativeAccount: true },
      ports: {
        devicePublicKey: new Uint8Array(await crypto.subtle.exportKey('raw', publicKey)),
        async signDevice(message) { return new Uint8Array(await crypto.subtle.sign('Ed25519', privateKey, message)) },
      },
      containerOptions: {}, createContainer: () => ({}), launchFor: () => undefined,
    })
    window.nativeAccountSdk = sdk
    window.bindNativeFixture = createNativeAppBinder(sdk)
  }, { host, secret })
  return { browserName, browser, page }
}

if (!process.env.MP_TEST_NATIVE_DIST_ORIGIN) test('the Web host registers, signs in and signs out with a native account', { timeout: 30_000 }, async t => {
  const fixture = await startNativeAccountFixture({ servePage: nativeAssets(), capabilities: ['media'] })
  t.after(fixture.close)
  const { browserName, browser, page } = await openNativeBrowser(t, fixture.origin, nativeAccountSample)
  const sdkVersion = await page.evaluate(async () => (await import('/wasm/mp_sdk_wasm.js')).sdk_version())
  const requestVersions = []
  page.on('request', request => {
    if (request.method() === 'POST' && new URL(request.url()).origin === fixture.origin) {
      requestVersions.push(request.headers()['x-sdk-version'])
    }
  })
  const result = await page.evaluate(async ({ app, login, password }) => {
    const sdk = window.nativeAccountSdk
    try {
      for (const operation of ['requestNativeOtp', 'registerNativeAccount', 'loginNativeAccount']) {
        if (typeof sdk[operation] !== 'function') throw new Error(`WASM host is missing ${operation}`)
      }
      const errorCode = async operation => {
        try { await operation(); return 0 } catch (error) { return error?.code }
      }
      const invalid = []
      for (const proof of [{}, { password, otp: '012345' }, { password, extra: true }]) {
        invalid.push(await errorCode(() => sdk.loginNativeAccount(login, proof)))
      }
      invalid.push(await errorCode(() => sdk.requestNativeOtp(login, 'reset')))
      invalid.push(await errorCode(() => sdk.registerNativeAccount(login, 'handle', password, '012345')))
      const throttled = await errorCode(() => sdk.requestNativeOtp(login, 'register'))
      const registerTtl = await sdk.requestNativeOtp(login, 'register')
      const registered = await sdk.registerNativeAccount(login, 'email', password, '012345')
      const launch = await sdk.prepareLaunch(app)
      const session = await sdk.bindApp(app, launch.ticket)
      const bound = session.readiness().account
      let imageFailure
      try {
        await sdk.bridgeInvoke('MPMedia', 'MPMedia.compressImage', JSON.stringify({
          __mp: { v: 1, appId: app, ticket: launch.ticket, rid: '0193fc00-0000-7000-8000-000000000001' },
          path: 'difile://tmp/avatar.png', quality: 0.8,
        }), app)
      } catch (error) {
        imageFailure = { code: error?.code, reason: error?.details?.reason }
      }
      await sdk.onHostLogout()
      const stale = await errorCode(() => session.readiness())
      session.free()
      const mfa = await errorCode(() => sdk.loginNativeAccount(login, { password }))
      const loginTtl = await sdk.requestNativeOtp(login, 'login')
      const authenticated = await sdk.loginNativeAccount(login, { otp: '032145' })
      await sdk.onHostLogout()
      return { invalid, throttled, registerTtl, registered, bound, imageFailure, stale, mfa, loginTtl,
        authenticated, after: sdk.readiness().account }
    } finally {
      await sdk.shutdown()
      sdk.free()
    }
  }, nativeAccountSample)
  assert.deepEqual(result, {
    invalid: [1001, 1001, 1001, 1001, 1001], throttled: 1005, registerTtl: 600, registered: nativeAccountSample.user,
    bound: 'authenticated', imageFailure: { code: 9012, reason: 'not_compiled' },
    stale: 9010, mfa: 1104, loginTtl: 600, authenticated: nativeAccountSample.user, after: 'unbound',
  })
  const requests = fixture.assertComplete()
  const manifest = JSON.parse(await readFile(new URL('../package.json', import.meta.url), 'utf8'))
  assert.equal(sdkVersion, manifest.version)
  assert.deepEqual(requestVersions, Array(requests).fill(sdkVersion))
  t.diagnostic(`${browserName} ${browser.version()} completed ${requests} native account requests with X-SDK-Version ${sdkVersion}`)
})

if (!process.env.MP_TEST_NATIVE_DIST_ORIGIN) test('the trusted native login preserves ticket checks and retires a late accepted login after cancellation', { timeout: 30_000 }, async t => {
  const fixture = await startNativeAccountFixture({ servePage: nativeAssets() })
  t.after(fixture.close)
  const { page } = await openNativeBrowser(t, fixture.origin, nativeAccountSample)
  const initial = await page.evaluate(async () => {
    const { createNativeAppBinder } = await import('/web/index.js')
    const calls = []
    let completeLogin
    const sdk = {
      async bindApp(app, ticket) {
        calls.push([app, ticket])
        throw { code: ticket === 'invalid' ? 1302 : 9011 }
      },
      loginNativeAccount() { return new Promise(resolve => { completeLogin = resolve }) },
      async requestNativeOtp() { throw new Error('unexpected OTP request') },
      async registerNativeAccount() { throw new Error('unexpected registration') },
      async onHostLogout() { calls.push('logout') },
    }
    const bind = createNativeAppBinder(sdk)
    const invalid = await bind('app', 'invalid').catch(error => error.code)
    const hadDialog = !!document.querySelector('dialog[open]')
    window.nativeUi = {
      calls,
      complete: () => completeLogin('accepted-user'),
      pending: bind('app', 'valid').catch(error => error.code),
    }
    return { invalid, hadDialog }
  })
  assert.deepEqual(initial, { invalid: 1302, hadDialog: false })
  const dialog = page.getByRole('dialog', { name: 'Sign in' })
  await dialog.getByLabel('Email or phone').fill('fixture@example.org')
  await dialog.getByLabel('Password', { exact: true }).fill('fixture-password')
  await dialog.getByRole('button', { name: 'Sign in', exact: true }).click()
  await dialog.getByRole('button', { name: 'Cancel', exact: true }).click()
  await dialog.waitFor({ state: 'hidden' })
  const result = await page.evaluate(async () => {
    window.nativeUi.complete()
    const code = await window.nativeUi.pending
    return { code, calls: window.nativeUi.calls }
  })
  assert.deepEqual(result, { code: 9003, calls: [['app', 'invalid'], ['app', 'valid'], 'logout'] })
})

/** Keeps the local browser and all platform requests on a single loopback origin. */
async function startLiveBrowserOrigin() {
  const loopback = value => {
    const url = new URL(value)
    assert.equal(url.origin, value)
    assert.equal(url.protocol, 'http:')
    assert.equal(url.hostname, '127.0.0.1')
    assert.ok(url.port)
    return url
  }
  const dist = loopback(process.env.MP_TEST_NATIVE_DIST_ORIGIN)
  const auth = loopback(process.env.MP_TEST_NATIVE_AUTH_ORIGIN)
  const routes = new Map([
    ['/v1/dist/device:register', dist], ['/v1/dist/launch:check', dist],
    ...['device:challenge', 'device:session', 'native:otp', 'native:register', 'native:login', 'session:logout']
      .map(path => [`/oauth2/${path}`, auth]),
  ])
  const relayHeaders = ['authorization', 'content-type', 'x-host-key', 'x-host-ts', 'x-host-sign', 'x-request-id', 'x-sdk-version']
  const serve = nativeAssets()
  const server = createServer(async (request, response) => {
    try {
      if (request.method === 'GET') return await serve(request, response)
      const upstream = routes.get(request.url)
      if (request.method !== 'POST' || !upstream) return response.writeHead(404).end()
      const headers = new Headers()
      for (const name of relayHeaders) {
        const value = request.headers[name]
        if (typeof value === 'string') headers.set(name, value)
      }
      const buffers = []
      for await (const buffer of request) buffers.push(buffer)
      const result = await fetch(new URL(request.url, upstream), {
        method: 'POST', headers, body: Buffer.concat(buffers), redirect: 'error', signal: AbortSignal.timeout(8_000),
      })
      const responseHeaders = {}
      for (const name of ['content-type', 'cache-control', 'retry-after']) {
        const value = result.headers.get(name)
        if (value) responseHeaders[name] = value
      }
      const body = Buffer.from(await result.arrayBuffer())
      response.writeHead(result.status, responseHeaders).end(body)
    } catch {
      response.writeHead(502).end()
    }
  })
  await new Promise((resolve, reject) => {
    server.once('error', reject)
    server.listen(0, '127.0.0.1', resolve)
  })
  return {
    origin: `http://127.0.0.1:${server.address().port}`,
    close: () => new Promise(resolve => server.close(resolve)),
  }
}

if (process.env.MP_TEST_NATIVE_DIST_ORIGIN) test('the Web host uses real Auth, delivery and distribution', { timeout: 35_000 }, async t => {
  const live = await startLiveBrowserOrigin()
  t.after(live.close)
  const { page, browser, browserName } = await openNativeBrowser(t, live.origin, {
    host: process.env.MP_TEST_NATIVE_HOST_KEY,
    secret: process.env.MP_TEST_NATIVE_HOST_SECRET,
  })
  const input = createInterface({ input: process.stdin, terminal: false })
  t.after(() => input.close())
  const messages = input[Symbol.asyncIterator]()
  const fromFixture = async operation => {
    process.stdout.write(`native-account-control:${operation}\n`)
    const { value, done } = await messages.next()
    assert.ok(!done, 'isolated serving fixture returned a response')
    return value
  }
  const login = process.env.MP_TEST_NATIVE_CONTACT
  const password = process.env.MP_TEST_NATIVE_PASSWORD
  const app = process.env.MP_TEST_NATIVE_APP
  const dialog = page.getByRole('dialog', { name: 'Sign in' })
  const status = dialog.getByRole('status')
  const fillPassword = () => dialog.getByLabel('Password', { exact: true }).fill(password)
  const submit = name => dialog.getByRole('button', { name, exact: true }).click()
  const fillCode = code => dialog.getByLabel('Verification code', { exact: true }).fill(code)
  const waitForStatus = message => status.filter({ hasText: message }).waitFor()
  const authResponse = operation => page.waitForResponse(response =>
    new URL(response.url()).pathname === `/oauth2/native:${operation}` && response.ok())

  /** Opens the real binding flow and exposes only the outcome of the SDK promise to the driver. */
  async function beginBinding() {
    await page.evaluate(async app => {
      const launch = await window.nativeAccountSdk.prepareLaunch(app)
      if (!launch.allowed || !launch.ticket) throw new Error('real distribution denied the Web launch')
      window.nativeFixtureTicket = launch.ticket
      window.nativeFixtureBinding = window.bindNativeFixture(app, launch.ticket)
        .then(session => ({ session }), error => ({ error }))
    }, app)
    await dialog.getByLabel('Email or phone').fill(login)
  }

  /** Signs out and verifies the same app handle and launch ticket are retired. */
  async function finishBinding() {
    const result = await page.evaluate(async app => {
      const { session, error } = await window.nativeFixtureBinding
      if (!session) throw new Error(`real binding failed with code ${error?.code}`)
      const sdk = window.nativeAccountSdk
      try {
        const bound = session.readiness().account
        await sdk.onHostLogout()
        let stale
        try { session.readiness() } catch (error) { stale = error?.code }
        let invalidTicket
        try { sdk.verifyLaunchTicket(window.nativeFixtureTicket, app) } catch (error) { invalidTicket = error?.code }
        return { bound, stale, invalidTicket, account: sdk.readiness().account }
      } finally {
        session.free()
      }
    }, app)
    assert.deepEqual(result, { bound: 'authenticated', stale: 9010, invalidTicket: 1302, account: 'unbound' })
  }

  try {
    await beginBinding()
    await submit('Register')
    await fillPassword()
    await submit('Send code')
    await waitForStatus('Verification code sent.')
    const code = await fromFixture('code')
    assert.match(code, /^[0-9]{6}$/)
    await fillCode(code)
    const registration = authResponse('register')
    await submit('Create account')
    const user = (await (await registration).json()).data?.user_ref
    assert.match(user, /^mp_usr_[A-Z0-9]{26}$/)
    await finishBinding()

    await beginBinding()
    await fillPassword()
    const passwordLogin = authResponse('login')
    await submit('Sign in')
    assert.equal((await (await passwordLogin).json()).data?.user_ref, user)
    await finishBinding()

    const rejectedPasswords = await page.evaluate(async login => {
      const rejectedPasswords = []
      for (let attempt = 0; attempt < 5; attempt++) {
        try { await window.nativeAccountSdk.loginNativeAccount(login, { password: 'invalid-fixture-password' }) }
        catch (error) { rejectedPasswords.push(error?.code) }
      }
      return rejectedPasswords
    }, login)
    assert.deepEqual(rejectedPasswords, [1100, 1100, 1100, 1100, 1104])
    await beginBinding()
    await fillPassword()
    await submit('Sign in')
    await waitForStatus('A verification code is required.')
    await submit('Send code')
    await waitForStatus('Too many requests. Try again later.')
    assert.equal(await fromFixture('age-registration'), 'ready')
    await submit('Send code')
    await waitForStatus('Verification code sent.')
    const loginCode = await fromFixture('code')
    assert.match(loginCode, /^[0-9]{6}$/)
    await fillCode(loginCode)
    const otpLogin = authResponse('login')
    await submit('Sign in')
    assert.equal((await (await otpLogin).json()).data?.user_ref, user)
    await finishBinding()
    process.stdout.write(`native-account-control:user:${user}\n`)
    t.diagnostic(`${browserName} ${browser.version()} verified native account dialogs against real Auth, OTP delivery, and distribution`)
  } finally {
    await page.evaluate(async () => {
      await window.nativeAccountSdk.shutdown()
      window.nativeAccountSdk.free()
    })
  }
})
