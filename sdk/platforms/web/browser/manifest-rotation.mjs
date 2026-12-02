import assert from 'node:assert/strict'
import { execFileSync } from 'node:child_process'
import { createHash } from 'node:crypto'
import { readFile } from 'node:fs/promises'
import { test } from 'node:test'
import { chromium, request as apiRequest } from 'playwright-core'
import { startWebDemo } from '../../../../examples/host-demo/web/server.mjs'

const registerPath = '/v1/dist/device:register'
const rotatePath = '/v1/dist/manifest-token:rotate'
const dayMs = 86_400_000

/** Read a required setting from the disposable local test environment. */
function setting(name) {
  const value = process.env[name]
  assert.ok(value, `Set ${name} for the local BR-11 fixture`)
  return value
}

/** Accept only a local HTTP origin for both distribution and compiled assets. */
function localOrigin(name) {
  const value = setting(name)
  const url = new URL(value)
  assert.equal(url.origin, value)
  assert.equal(url.protocol, 'http:')
  assert.equal(url.hostname, '127.0.0.1')
  return url.origin
}

/** Persist the near-expiry timestamp for the exact newly registered test token. */
function expireInSixDays(token) {
  assert.ok(token.startsWith('mpmt_'), 'expected a manifest token')
  const digest = createHash('sha256').update(token).digest('hex')
  const sql = `UPDATE mp_dist.manifest_token
    SET expires_at = now() + interval '6 days'
    WHERE token_hash = decode('${digest}', 'hex') AND revoked_at IS NULL
    RETURNING expires_at;`
  const expiry = execFileSync(setting('MP_TEST_BR11_PSQL'), [
    '-XqAt', '-v', 'ON_ERROR_STOP=1', '-h', setting('MP_TEST_BR11_PG_SOCKET'),
    '-p', setting('MP_TEST_BR11_PG_PORT'), '-U', 'postgres', '-d', 'mp_platform',
  ], { input: sql, encoding: 'utf8', stdio: ['pipe', 'pipe', 'pipe'] }).trim()
  assert.ok(Date.parse(expiry) > Date.now() + 5 * dayMs, 'one active test token expires within six days')
  return new Date(expiry).toISOString()
}

/** Confirm a non-cacheable response points to the seeded release. */
async function checkManifest(response, release, cdnOrigin) {
  assert.equal(response.status(), 200)
  assert.equal(response.headers()['cache-control'], 'no-store')
  const url = new URL(response.url())
  assert.deepEqual([...url.searchParams.keys()].sort(), ['lang', 'mt'])
  const { code, data } = await response.json()
  assert.equal(code, 0)
  assert.equal(data.appId, release.app_id)
  assert.equal(data.versionCode, release.version_code)
  assert.equal(data.sha256, release.sha256)
  assert.equal(new URL(data.webBaseUrl).origin, cdnOrigin)
  return url
}

test('BR-11 Chrome retains the old manifest URL across signed rotation', { timeout: 50_000 }, async t => {
  const distOrigin = localOrigin('MP_TEST_BR11_DIST_ORIGIN')
  const cdnOrigin = localOrigin('MP_TEST_BR11_CDN_ORIGIN')
  const fixture = JSON.parse(await readFile(setting('MP_TEST_BR11_SEED'), 'utf8'))
  const { release } = fixture
  const manifestPath = `/v1/dist/apps/${release.app_id}/manifest`
  const demo = await startWebDemo({
    dist: { origin: distOrigin, hostKey: fixture.host_key, hostSecret: fixture.host_key_secret, appId: release.app_alias },
    diminaDist: setting('MP_TEST_DIMINA_DIST'),
    mittPath: setting('MP_TEST_DIMINA_MITT'),
    wasmPkg: setting('MP_TEST_WASM_HOST_PKG'),
    port: Number(setting('MP_TEST_BR11_DEMO_PORT')),
  })
  t.after(demo.close)
  const browser = await chromium.launch({ channel: 'chrome', args: ['--disable-background-networking'] })
  t.after(() => browser.close())
  const page = await browser.newPage()
  const registration = Promise.withResolvers()
  const allowed = new Set([demo.origin, cdnOrigin])
  let registrationCount = 0
  let rotationCount = 0
  let oldToken
  await page.route('**/*', async route => {
    const url = new URL(route.request().url())
    if (!allowed.has(url.origin)) return route.abort()
    if (url.origin !== demo.origin) return route.continue()
    if (url.pathname === registerPath) {
      registrationCount += 1
      try {
        const response = await route.fetch({ maxRedirects: 0 })
        assert.equal(response.status(), 200)
        const json = await response.json()
        assert.equal(json.code, 0)
        oldToken = json.data.manifest_token
        json.data.manifest_token_expires_at = expireInSixDays(oldToken)
        assert.ok(Date.parse(json.data.manifest_token_expires_at) <= Date.now() + 6 * dayMs)
        await route.fulfill({ response, json })
        registration.resolve()
      } catch (error) {
        registration.reject(error)
        await route.abort()
      }
      return
    }
    if (url.pathname === rotatePath) {
      rotationCount += 1
      // The initial transient error lets the SDK hand out its genuine pre-rotation URL.
      if (rotationCount === 1) return route.fulfill({ status: 503, json: { code: 1003, message: 'fixture unavailable' } })
    }
    return route.continue()
  })

  await page.goto(demo.origin)
  const responseAt = (path) => page.waitForResponse(response => new URL(response.url()).pathname === path)
  const open = () => page.getByRole('button', { name: '启动小程序' }).click()
  const checkRendered = () => page.frameLocator('iframe')
    .getByText('已收到宿主启动参数', { exact: true }).waitFor()
  const firstManifest = responseAt(manifestPath)
  const [first] = await Promise.all([firstManifest, registration.promise, open()])
  const oldUrl = await checkManifest(first, release, cdnOrigin)
  assert.equal(rotationCount, 1)
  assert.ok(oldUrl.searchParams.get('mt') === oldToken, 'first URL uses the original credential')
  await checkRendered()
  await page.getByRole('button', { name: '关闭小程序' }).click()
  await page.getByText('小程序已关闭', { exact: true }).waitFor()

  const rotation = responseAt(rotatePath)
  const secondManifest = responseAt(manifestPath)
  await open()
  const rotated = await rotation
  assert.equal(rotated.status(), 200)
  assert.equal(rotated.headers()['cache-control'], 'no-store')
  assert.ok(rotated.request().headers()['x-device-sign'], 'rotation includes the device proof')
  const { code, data } = await rotated.json()
  assert.equal(code, 0)
  assert.ok(data.manifest_token !== oldToken, 'rotation returns a replacement credential')
  assert.ok(Date.parse(data.expires_at) > Date.now() + 29 * dayMs, 'replacement has a fresh expiry')
  const newUrl = await checkManifest(await secondManifest, release, cdnOrigin)
  assert.ok(newUrl.searchParams.get('mt') === data.manifest_token, 'second URL uses the replacement credential')
  assert.equal(newUrl.searchParams.get('lang'), oldUrl.searchParams.get('lang'))
  await checkRendered()
  assert.equal(registrationCount, 1)
  assert.equal(rotationCount, 2)

  const request = await apiRequest.newContext()
  t.after(() => request.dispose())
  for (const url of [oldUrl, newUrl]) {
    await checkManifest(await request.get(url.href, { maxRedirects: 0 }), release, cdnOrigin)
  }
  t.diagnostic(JSON.stringify({
    chrome: browser.version(), registrationCount, rotationCount, initialRotation: 503,
    signedRotation: 200, expiryDays: 6, oldManifestAfterRotation: 200, newManifestAfterRotation: 200,
    renderedBeforeAndAfter: true, queryKeys: ['lang', 'mt'], versionCode: release.version_code,
  }))
})
