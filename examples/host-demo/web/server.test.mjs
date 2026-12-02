import assert from 'node:assert/strict'
import { createServer } from 'node:http'
import { once } from 'node:events'
import { test } from 'node:test'
import { startWebDemo } from './server.mjs'

test('relays signed distribution requests from the demo origin to the configured service', async t => {
  const received = []
  const upstream = createServer(async (request, response) => {
    const chunks = []
    for await (const chunk of request) chunks.push(chunk)
    received.push({ method: request.method, target: request.url, headers: request.headers, body: Buffer.concat(chunks) })
    if (request.url.endsWith('?mt=limited')) {
      response.writeHead(429, { 'retry-after': '5', 'content-type': 'application/json' })
      response.end('{"code":1005}')
      return
    }
    response.writeHead(200, { 'content-type': 'application/json', 'cache-control': 'no-store' })
    response.end('{"code":0,"data":{"launch_ticket":"mplt_local_test"}}')
  })
  upstream.listen(0, '127.0.0.1')
  await once(upstream, 'listening')
  t.after(() => new Promise(resolve => upstream.close(resolve)))
  const dist = {
    origin: `http://127.0.0.1:${upstream.address().port}`,
    hostKey: `hk_${'A'.repeat(24)}`,
    hostSecret: Buffer.alloc(32, 7).toString('base64url'),
    appId: 'configured_app',
  }
  const demo = await startWebDemo({ dist, diminaDist: '.', mittPath: 'unused', wasmPkg: '.' })
  t.after(demo.close)
  const configResponse = await fetch(`${demo.origin}/demo-config.json`)
  assert.equal(configResponse.headers.get('cache-control'), 'no-store')
  const config = await configResponse.json()
  assert.equal(config.appId, dist.appId)
  assert.equal(config.hostKey, dist.hostKey)
  assert.equal(config.hostSecret, dist.hostSecret)

  const body = Buffer.from('{"request_id":"123","request":{"app_id":"configured_app"}}\n')
  const signedHeaders = {
    'content-type': 'application/json',
    'x-host-key': config.hostKey,
    'x-host-ts': '123',
    'x-host-sign': 'unit-signature',
    'x-device-sign': 'unit-device-proof',
    'x-dimina-version': '1.8.0',
  }
  for (const path of ['device:register', 'launch:check', 'manifest-token:rotate']) {
    const reply = await fetch(`${demo.origin}/v1/dist/${path}`, { method: 'POST', headers: signedHeaders, body })
    assert.equal(reply.status, 200)
    assert.equal((await reply.json()).data.launch_ticket, 'mplt_local_test')
    const event = received.at(-1)
    assert.deepEqual(event.body, body)
    assert.equal(event.target, `/v1/dist/${path}`)
    for (const [key, value] of Object.entries(signedHeaders)) assert.equal(event.headers[key], value)
  }
  const manifest = '/v1/dist/apps/mp_app_ABC/manifest?mt=mpmt_example%2B%2F'
  const manifestReply = await fetch(`${demo.origin}${manifest}`)
  assert.equal(manifestReply.status, 200)
  assert.equal((await manifestReply.json()).code, 0)
  assert.equal(received.at(-1).target, manifest)
  const limited = await fetch(`${demo.origin}/v1/dist/apps/mp_app_ABC/manifest?mt=limited`)
  assert.equal(limited.status, 429)
  assert.equal(limited.headers.get('retry-after'), '5')
  assert.equal((await limited.json()).code, 1005)

  const other = await fetch(`${demo.origin}/v1/dist/unsupported`)
  assert.equal(other.status, 404)
  await other.arrayBuffer()
  assert.equal(received.length, 5)
})

test('relays only the demo IM authentication routes to the configured Auth service', async t => {
  const requests = []
  const backend = createServer(async (request, response) => {
    const chunks = []
    for await (const chunk of request) chunks.push(chunk)
    requests.push({ target: request.url, headers: request.headers, body: Buffer.concat(chunks) })
    response.writeHead(200, { 'content-type': 'application/json' }).end('{"code":0}')
  })
  backend.listen(0, '127.0.0.1')
  await once(backend, 'listening')
  t.after(() => new Promise(resolve => backend.close(resolve)))

  const origin = `http://127.0.0.1:${backend.address().port}`
  const dist = { origin, appId: 'demo_app', hostKey: `hk_${'A'.repeat(24)}`, hostSecret: 'fixture-secret' }
  const demo = await startWebDemo({
    dist, im: { authOrigin: origin, wireAppRef: 'fixture-wire-app' }, diminaDist: '.', mittPath: 'unused', wasmPkg: '.',
  })
  t.after(demo.close)
  const config = await (await fetch(`${demo.origin}/demo-config.json`)).json()
  assert.equal(config.wireAppRef, 'fixture-wire-app')
  assert.equal(config.authOrigin, undefined)
  assert.equal((await fetch(demo.origin)).status, 200)

  const headers = {
    authorization: 'Bearer fixture-access', 'x-device-session': 'fixture-session',
    'x-wire2-device-key': 'fixture-key', 'x-wire2-device-proof': 'fixture-proof',
    'content-type': 'application/json', 'x-host-sign': 'fixture-signature',
  }
  const body = Buffer.from('{"request_id":"fixture"}\n')
  const allowed = ['/oauth2/device:challenge', '/oauth2/device:session', '/oauth2/authorize',
    '/oauth2/token', '/oauth2/im:credentials']
  for (const path of allowed) {
    const reply = await fetch(demo.origin + path, { method: 'POST', headers, body })
    assert.equal(reply.status, 200)
    assert.equal(reply.headers.get('cache-control'), 'no-store')
    await reply.arrayBuffer()
    assert.equal(requests.at(-1).target, path)
    assert.deepEqual(requests.at(-1).body, body)
    for (const [key, value] of Object.entries(headers)) assert.equal(requests.at(-1).headers[key], value)
  }
  for (const path of ['/oauth2/revoke', '/oauth2/device:challenge/extra']) {
    const reply = await fetch(demo.origin + path, { method: 'POST', headers, body })
    assert.equal(reply.status, 404)
    await reply.arrayBuffer()
  }
  assert.equal(requests.length, allowed.length)
  const sameOriginDistribution = await fetch(demo.origin + '/v1/dist/launch:check', { method: 'POST', headers, body })
  assert.equal(sameOriginDistribution.status, 200)
  await sameOriginDistribution.arrayBuffer()
  assert.equal(requests.at(-1).headers.authorization, undefined)
  assert.equal(requests.at(-1).headers['x-device-session'], undefined)
})
