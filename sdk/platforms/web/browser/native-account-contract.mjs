import assert from 'node:assert/strict'
import { readFile } from 'node:fs/promises'
import { join } from 'node:path'
import { test } from 'node:test'
import { chromium, webkit } from 'playwright-core'
import { nativeAccountSample, startNativeAccountFixture } from '../../../tests/native-account-fixture.mjs'

test('the Web host registers, signs in and signs out with a native account', { timeout: 30_000 }, async t => {
  const sdkPath = process.env.MP_TEST_WASM_HOST_PKG
  assert.ok(sdkPath, 'set MP_TEST_WASM_HOST_PKG to a Web host build')
  const assets = new Map([
    ...['index.js', 'launch.js', 'bridgeEvents.js', 'consent.js']
      .map(name => [`/web/${name}`, new URL(`../dist/${name}`, import.meta.url)]),
    ['/wasm/mp_sdk_wasm.js', join(sdkPath, 'mp_sdk_wasm.js')],
    ['/wasm/mp_sdk_wasm_bg.wasm', join(sdkPath, 'mp_sdk_wasm_bg.wasm')],
  ])
  const fixture = await startNativeAccountFixture({
    async servePage(request, response) {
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
    },
  })
  t.after(fixture.close)
  const browserName = process.env.MP_TEST_BROWSER ?? 'chrome'
  assert.ok(['chrome', 'chromium', 'webkit'].includes(browserName))
  const browser = browserName === 'webkit'
    ? await webkit.launch({ executablePath: process.env.MP_TEST_WEBKIT_EXECUTABLE })
    : await chromium.launch(browserName === 'chrome' ? { channel: 'chrome' } : {})
  t.after(() => browser.close())
  const page = await browser.newPage()
  await page.goto(fixture.origin)
  const result = await page.evaluate(async ({ app, login, password, host, secret }) => {
    const { createHostWeb } = await import('/web/index.js')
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
      await sdk.onHostLogout()
      const stale = await errorCode(() => session.readiness())
      session.free()
      const mfa = await errorCode(() => sdk.loginNativeAccount(login, { password }))
      const loginTtl = await sdk.requestNativeOtp(login, 'login')
      const authenticated = await sdk.loginNativeAccount(login, { otp: '032145' })
      await sdk.onHostLogout()
      return { invalid, throttled, registerTtl, registered, bound, stale, mfa, loginTtl, authenticated, after: sdk.readiness().account }
    } finally {
      await sdk.shutdown()
      sdk.free()
    }
  }, nativeAccountSample)
  assert.deepEqual(result, {
    invalid: [1001, 1001, 1001, 1001, 1001], throttled: 1005, registerTtl: 600, registered: nativeAccountSample.user,
    bound: 'authenticated', stale: 9010, mfa: 1104, loginTtl: 600, authenticated: nativeAccountSample.user, after: 'unbound',
  })
  t.diagnostic(`${browserName} ${browser.version()} completed ${fixture.assertComplete()} native account requests`)
})
