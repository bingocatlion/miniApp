import assert from 'node:assert/strict'
import { once } from 'node:events'
import { readFile } from 'node:fs/promises'
import { createServer } from 'node:http'
import { join } from 'node:path'
import { test } from 'node:test'
import { fileURLToPath } from 'node:url'
import { chromium } from 'playwright-core'

const externalArtifacts = process.env.MP_TEST_CONSOLE_WASM_DIR
const packageArtifacts = fileURLToPath(new URL('../../../console-sdk/wasm/', import.meta.url))
const catalog = JSON.parse(await readFile(new URL('../../../../docs/contracts/catalog.json', import.meta.url), 'utf8'))

for (const [name, surface] of [['dev', 'dev'], ['tenant', 'tenant'], ['ops', 'admin']]) {
  test(`${name} console dispatches only its own API and keeps public requests anonymous`, async t => {
    const base = `mp_console_${name}`
    const directory = externalArtifacts ? join(externalArtifacts, name) : packageArtifacts
    // Include the declaration files in the artifact check before loading the browser assets.
    const files = new Map(await Promise.all(['.js', '.d.ts', '_bg.wasm', '_bg.wasm.d.ts'].map(async suffix => [
      `/${base}${suffix}`, await readFile(join(directory, `${base}${suffix}`)),
    ])))
    const userInfo = { user_ref: 'user_fixture', username: 'fixture', roles: [], buttons: [], home_path: '/', locale: 'zh-CN', orgs: [] }
    const requests = []
    const server = createServer((request, response) => {
      const path = request.url
      if (files.has(path)) {
        response.writeHead(200, { 'Content-Type': path.endsWith('.wasm') ? 'application/wasm' : 'text/javascript' })
          .end(files.get(path))
        return
      }
      if (path === '/') {
        response.writeHead(200, { 'Content-Type': 'text/html', 'Set-Cookie': 'other_session=fixture; SameSite=Strict' })
          .end('<meta charset="utf-8">')
        return
      }
      if (path.startsWith('/api/v1/')) requests.push({
        path, authorization: request.headers.authorization, cookie: request.headers.cookie,
        locale: request.headers['accept-language'], tenant: request.headers['x-tenant-id'],
      })
      const data = new Map([
        [`/api/v1/${surface}/user/info`, userInfo],
        ['/api/v1/public/locales', { supported: ['zh-CN'], default: 'zh-CN' }],
      ]).get(path)
      response.writeHead(data ? 200 : 404, { 'Content-Type': 'application/json' })
        .end(JSON.stringify(data ? { code: 0, data } : { code: 1404 }))
    }).listen(0, '127.0.0.1')
    await once(server, 'listening')
    t.after(() => server.close())
    const browser = await chromium.launch({ channel: 'chrome' })
    t.after(() => browser.close())
    const page = await browser.newPage()
    await page.goto(`http://127.0.0.1:${server.address().port}/`)
    const output = await page.evaluate(async ({ base, name }) => {
      const module = await import(`/${base}.js`)
      await module.default()
      const sdk = new module.ManagementClient(location.origin, 'zh-CN')
      const isolated = new module.ManagementClient(location.origin, 'zh-CN')
      sdk.setCredentials('first-fixture', 'refresh-fixture')
      isolated.setCredentials('second-fixture', 'refresh-second-fixture')
      if (name === 'ops') sdk.setTenant('tenant_fixture')
      const forbidden = await sdk.exchangeBrowser('unknown.fixture.route', [], {}, undefined).then(
        () => null,
        error => String(error),
      )
      const first = await sdk[`${name}_auth_user_info`]({})
      const publicLocales = await sdk.public_locales_get({})
      const second = await isolated[`${name}_auth_user_info`]({})
      sdk.clearCredentials()
      await sdk[`${name}_auth_user_info`]({})
      const methods = Object.getOwnPropertyNames(module.ManagementClient.prototype)
      sdk.free()
      isolated.free()
      return { methods, first, second, publicLocales, forbidden }
    }, { base, name })
    const expected = catalog.methods
      .filter(method => method.routes.some(route => route.surface === surface || route.surface === 'public'))
      .map(({ id }) => {
        const prefix = id.startsWith('public.') || id.startsWith(`${surface}.`) ? '' : `${name}_`
        return `${prefix}${id.replace(/^admin\./, 'ops.').replace(/[.-]/g, '_')}`
      }).sort()
    assert.deepEqual(output.methods.filter(method => /^(auth_|dev_|tenant_|ops_|public_)/.test(method)).sort(), expected)
    assert.equal(output.methods.includes('setTenant'), name === 'ops')
    assert.equal(output.forbidden, 'console method unavailable')
    assert.equal(output.first.username, 'fixture')
    assert.deepEqual(output.first, output.second)
    assert.deepEqual(output.publicLocales, { supported: ['zh-CN'], default: 'zh-CN' })
    const scopedPath = `/api/v1/${surface}/user/info`
    assert.deepEqual(requests, [
      { path: scopedPath, authorization: 'Bearer first-fixture', cookie: undefined, locale: 'zh-CN', tenant: name === 'ops' ? 'tenant_fixture' : undefined },
      { path: '/api/v1/public/locales', authorization: undefined, cookie: undefined, locale: 'zh-CN', tenant: undefined },
      { path: scopedPath, authorization: 'Bearer second-fixture', cookie: undefined, locale: 'zh-CN', tenant: undefined },
      { path: scopedPath, authorization: undefined, cookie: undefined, locale: 'zh-CN', tenant: name === 'ops' ? 'tenant_fixture' : undefined },
    ])
  })
}
