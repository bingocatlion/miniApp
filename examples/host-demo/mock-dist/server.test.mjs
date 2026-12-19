import assert from 'node:assert/strict'
import { execFileSync } from 'node:child_process'
import { createHash } from 'node:crypto'
import { mkdir, mkdtemp, readFile, rm, writeFile } from 'node:fs/promises'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { test } from 'node:test'
import { startMockDist } from './server.mjs'

const load = async name => JSON.parse(await readFile(new URL(`../../../docs/contracts/fixtures/dist/${name}.json`, import.meta.url), 'utf8'))

test('serves the shared launch and manifest contracts, rotates the token and switches demo outcomes', async t => {
  const [launch, manifest] = await Promise.all([load('launch'), load('manifest')])
  const appId = manifest.request.app_id
  const scratch = await mkdtemp(join(tmpdir(), 'mp-mock-dist-'))
  t.after(() => rm(scratch, { force: true, recursive: true }))
  const webAssets = join(scratch, 'compiled')
  const app = join(webAssets, appId)
  await mkdir(join(app, 'main'), { recursive: true })
  await writeFile(join(app, 'main', 'app-config.json'), '{}')
  await writeFile(join(app, 'main', 'logic.js'), 'App({})')
  const nativePackage = join(scratch, 'demo.zip')
  execFileSync('zip', ['-q', '-r', nativePackage, 'main'], { cwd: app })

  const mock = await startMockDist({ nativePackage, webAssets })
  t.after(mock.close)
  const post = (path, body) => fetch(mock.origin + path, {
    method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify(body),
  })
  const dist = '/v1/dist'
  const register = await post(`${dist}/device:register`, {
    device: 'example-device', public_key: 'A'.repeat(43), platform: 'web', sdk: '0.1.0',
  })
  assert.equal(register.status, 200)
  const { data: enrolled } = await register.json()
  assert.equal(enrolled.device_key_ref, launch.launch_request.device_key_ref)
  assert.match(enrolled.manifest_token, /^mpmt_[\w-]{43}$/)
  assert.ok(Date.parse(enrolled.manifest_token_expires_at) > Date.now())

  const checked = await post(`${dist}/launch:check`, launch.launch_request)
  assert.equal(checked.status, 200)
  const online = await checked.json()
  assert.match(online.data.launch_ticket, /^mplt_[\w-]{43}$/)
  assert.ok(Date.parse(online.data.ticket_expires_at) > Date.now())
  assert.deepEqual({ ...online, data: { ...online.data, launch_ticket: '${launch_ticket}', ticket_expires_at: '${ticket_expires_at}' } }, launch.allowed_response)
  const foreign = await post(`${dist}/launch:check`, { ...launch.launch_request, device_key_ref: 'different-device' })
  assert.equal(foreign.status, 401)
  assert.deepEqual(await foreign.json(), launch.foreign_device_response)

  const rotated = await post(`${dist}/manifest-token:rotate`, { device_key_ref: enrolled.device_key_ref })
  assert.equal(rotated.status, 200)
  const { data: renewal } = await rotated.json()
  assert.match(renewal.manifest_token, /^mpmt_[\w-]{43}$/)
  assert.notEqual(renewal.manifest_token, enrolled.manifest_token)
  assert.ok(Date.parse(renewal.expires_at) > Date.now())

  const getManifest = token => fetch(`${mock.origin}${dist}/apps/${appId}/manifest?mt=${token}&lang=zh-CN`)
  const reply = await getManifest(renewal.manifest_token)
  assert.equal(reply.status, 200)
  assert.equal(reply.headers.get('cache-control'), 'no-store')
  const published = await reply.json()
  assert.deepEqual({ ...published, data: { ...published.data,
    packageUrl: manifest.response.data.packageUrl, webBaseUrl: manifest.response.data.webBaseUrl,
    sha256: manifest.response.data.sha256, size: manifest.response.data.size,
  } }, manifest.response)
  const download = await fetch(published.data.packageUrl)
  const bytes = Buffer.from(await download.arrayBuffer())
  assert.deepEqual(bytes, await readFile(nativePackage))
  assert.equal(published.data.size, bytes.length)
  assert.equal(published.data.sha256, createHash('sha256').update(bytes).digest('hex'))
  assert.equal(await (await fetch(`${published.data.webBaseUrl}${appId}/main/logic.js`)).text(), 'App({})')
  assert.equal((await getManifest(enrolled.manifest_token)).status, 200)
  const expired = await getManifest('expired')
  assert.equal(expired.status, 401)
  assert.deepEqual(await expired.json(), manifest.expired_response)

  const set = mode => post('/__demo/state', { mode })
  assert.equal((await set('uninstall')).status, 200)
  assert.deepEqual(await (await post(`${dist}/launch:check`, launch.launch_request)).json(), launch.refused_response)
  assert.equal((await set('refused')).status, 200)
  assert.deepEqual((await (await post(`${dist}/launch:check`, launch.launch_request)).json()).data, { ...launch.refused_response.data, action: 'keep' })
  assert.equal((await set('offline')).status, 200)
  await assert.rejects(post(`${dist}/launch:check`, launch.launch_request), TypeError)
  assert.equal((await set('online')).status, 200)
  assert.equal((await getManifest(renewal.manifest_token)).status, 200)

  const iosRegistration = await post(`${dist}/device:register`, {
    device: 'example-ios-device', public_key: 'A'.repeat(43), platform: 'ios', sdk: '0.1.0',
  })
  assert.equal(iosRegistration.status, 200)
  const { data: ios } = await iosRegistration.json()
  const iosReply = await getManifest(ios.manifest_token)
  assert.equal(iosReply.status, 200)
  assert.equal((await iosReply.json()).data.path, launch.allowed_response.data.path)
})
