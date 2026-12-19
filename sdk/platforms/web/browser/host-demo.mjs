import assert from 'node:assert/strict'
import { test } from 'node:test'
import { chromium } from 'playwright-core'
import { startWebDemo } from '../../../../examples/host-demo/web/server.mjs'

test('opens the distribution package in the real Dimina Web host and reflects launch refusal', { timeout: 40_000 }, async t => {
  const demo = await startWebDemo({
    nativePackage: process.env.MP_DEMO_NATIVE_PACKAGE, webAssets: process.env.MP_DEMO_WEB_ASSETS,
    diminaDist: process.env.MP_TEST_DIMINA_DIST, mittPath: process.env.MP_TEST_DIMINA_MITT,
    wasmPkg: process.env.MP_TEST_WASM_HOST_PKG,
  })
  t.after(demo.close)
  const browser = await chromium.launch({ channel: 'chrome' })
  t.after(() => browser.close())
  const page = await browser.newPage()
  const loaded = []
  page.on('response', response => {
    if (response.status() === 200) loaded.push(new URL(response.url()).pathname)
  })
  await page.goto(demo.origin)
  assert.equal(await page.getByRole('button', { name: /P2P/ }).count(), 0)
  const { hostKey } = await (await page.request.get(`${demo.origin}/demo-config.json`)).json()
  assert.match(hostKey, /^hk_[A-Z2-7]{24}$/)
  await page.getByRole('button', { name: '启动小程序' }).click()
  await page.frameLocator('iframe').getByText('示例小程序首页', { exact: true }).waitFor()
  await page.frameLocator('iframe').getByText('已收到宿主启动参数', { exact: true }).waitFor()
  assert.equal(await page.getByRole('status').textContent(), '小程序已启动')
  assert.equal(page.url(), `${demo.origin}/`)
  const endpoints = ['/v1/dist/device:register', '/v1/dist/launch:check',
    '/v1/dist/apps/mp_app_01K99YKXYVF3ER0CQ2VP4SH0ZZ/manifest']
  for (const path of endpoints) assert.ok(loaded.includes(path), path)
  assert.ok(loaded.some(path => path.startsWith('/packages/web/') && path.endsWith('/main/logic.js')))

  await page.getByRole('button', { name: '关闭小程序' }).click()
  await page.getByText('小程序已关闭', { exact: true }).waitFor()
  const manifestCount = loaded.filter(path => path.endsWith('/manifest')).length
  const distribution = '**/v1/dist/**'
  await page.route(distribution, route => route.abort('internetdisconnected'))
  await page.getByRole('button', { name: '启动小程序' }).click()
  await page.frameLocator('iframe').getByText('已收到宿主启动参数', { exact: true }).waitFor()
  assert.equal(loaded.filter(path => path.endsWith('/manifest')).length, manifestCount)
  await page.getByRole('button', { name: '关闭小程序' }).click()
  await page.getByText('小程序已关闭', { exact: true }).waitFor()
  await page.unroute(distribution)
  await page.request.post(`${demo.origin}/__demo/state`, { data: { mode: 'uninstall' } })
  await page.getByRole('button', { name: '启动小程序' }).click()
  await page.getByText('小程序当前无法启动（9018）', { exact: true }).waitFor()
  assert.equal(await page.locator('#mount iframe').count(), 0)

  await page.route(distribution, route => route.abort('internetdisconnected'))
  const offlineCheck = page.waitForEvent('requestfailed', request => new URL(request.url()).pathname === '/v1/dist/launch:check')
  await page.getByRole('button', { name: '启动小程序' }).click()
  await offlineCheck
  await page.waitForFunction(() => !document.querySelector('#start').disabled
    && document.querySelector('#status').textContent === '小程序当前无法启动（9018）')
  assert.equal(await page.locator('#mount iframe').count(), 0)
})
