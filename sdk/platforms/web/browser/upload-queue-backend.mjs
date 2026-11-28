import assert from 'node:assert/strict'
import { createServer } from 'node:http'
import { readFile } from 'node:fs/promises'
import { join } from 'node:path'
import { chromium } from 'playwright-core'

const wasm = process.env.MP_TEST_WASM_IM_PKG
const backend = process.env.MP_TEST_FILE_BACKEND_BASE_URL?.replace(/\/$/, '')
const username = process.env.E2E_TEST_USERNAME
const password = process.env.E2E_TEST_PASSWORD
assert.ok(wasm && backend && username && password,
  'the WASM package, prepared file backend URL and seeded test credentials are required')
const partTwo = Promise.withResolvers()
const parts = []
const sessions = []
const completed = []
const pageSource = `<!doctype html><meta charset="utf-8">
<script type="module">
  import init, { AuthManager, FileClient, FileManager, StorageManager } from '/mp_sdk_wasm.js'
  const { user, secret } = ${JSON.stringify({ user: username, secret: password })}
  window.queueReady = (async () => {
    await init()
    const storage = new StorageManager('authenticated-backend-upload-contract')
    await storage.initialize()
    const auth = new AuthManager(location.origin)
    await auth.login(user, secret)
    const client = new FileClient(location.origin, auth)
    client.set_app_id(42n)
    const manager = new FileManager(client)
    await manager.attach_transfer_storage(storage)
    window.queueManager = manager
    window.auth = auth
    return manager
  })()
</script>`

// Holds a real successful part response without changing the backend write.
const proxy = createServer(async (request, response) => {
  try {
    if (request.url === '/') {
      response.writeHead(200, { 'content-type': 'text/html' }).end(pageSource)
      return
    }
    if (request.url === '/mp_sdk_wasm.js' || request.url === '/mp_sdk_wasm_bg.wasm') {
      response.writeHead(200, { 'content-type': request.url.endsWith('.js') ? 'text/javascript' : 'application/wasm' })
        .end(await readFile(join(wasm, request.url)))
      return
    }
    if (!request.url.startsWith('/api/v1/')) {
      response.writeHead(404).end()
      return
    }
    const chunks = []
    for await (const chunk of request) chunks.push(chunk)
    const body = Buffer.concat(chunks)
    const headers = {}
    for (const name of ['authorization', 'content-type']) {
      if (request.headers[name]) headers[name] = request.headers[name]
    }
    const upstream = await fetch(backend + request.url, {
      method: request.method, headers, body: body.length ? body : undefined,
    })
    const payload = Buffer.from(await upstream.arrayBuffer())
    if (request.url === '/api/v1/files/multipart/init') {
      const data = JSON.parse(payload).data ?? {}
      sessions.push({ status: upstream.status, fileId: data.file_id, uploadId: data.upload_id,
        parts: data.total_parts, size: data.part_size, bucket: JSON.parse(body).bucket })
    }
    if (request.url === '/api/v1/files/multipart/upload') {
      const form = await new Request('http://127.0.0.1', {
        method: 'POST', headers: { 'content-type': headers['content-type'] }, body,
      }).formData()
      const part = Number(form.get('part_number'))
      parts.push({ part, status: upstream.status, uploadId: form.get('upload_id') })
      if (part === 2 && parts.length === 2) {
        partTwo.resolve(upstream.status)
        return
      }
    }
    if (request.url === '/api/v1/files/multipart/complete') {
      completed.push({ status: upstream.status, fileId: JSON.parse(payload).data?.file_id })
    }
    response.writeHead(upstream.status, { 'content-type': upstream.headers.get('content-type') ?? 'application/octet-stream' })
      .end(payload)
  } catch {
    if (!response.headersSent) response.writeHead(502)
    response.end('loopback forwarding failed')
  }
})

await new Promise((resolve, reject) => {
  proxy.once('error', reject)
  proxy.listen(0, '127.0.0.1', resolve)
})
const origin = `http://127.0.0.1:${proxy.address().port}`
let browser
let cutoff
try {
  browser = await chromium.launch({ channel: 'chrome' })
  cutoff = setTimeout(() => partTwo.reject(Error('timed out waiting for part 2')), 8_000)
  const context = await browser.newContext()
  const first = await context.newPage()
  await first.goto(origin)
  const taskId = await first.evaluate(async () => {
    const manager = await window.queueReady
    return manager.enqueue_upload_file(new Uint8Array([1, 2, 3, 4, 5, 6]), 'authenticated-resume.bin')
  })
  assert.equal(await partTwo.promise, 200)
  await first.close()
  const reopened = await context.newPage()
  await reopened.goto(origin)
  await reopened.evaluate(async taskId => {
    const manager = await window.queueReady
    await manager.resume_transfer(taskId)
  }, taskId)
  const state = await reopened.waitForFunction(id => {
    const task = window.queueManager.get_transfer_task(id)
    return ['completed', 'failed'].includes(task?.status) && task
  }, taskId, { timeout: 5000 })
  const task = await state.jsonValue()
  assert.equal(task.status, 'completed')
  assert.equal(sessions.length, 1)
  assert.equal(sessions[0].status, 200)
  assert.equal(sessions[0].parts, 3)
  assert.equal(sessions[0].size, 2)
  assert.equal(task.file_id, sessions[0].fileId)
  assert.deepEqual(parts.map(({ part, status }) => [part, status]), [[1, 200], [2, 200], [2, 200], [3, 200]])
  assert.ok(parts.every(({ uploadId }) => uploadId === sessions[0].uploadId))
  assert.deepEqual(completed, [{ status: 200, fileId: task.file_id }])
  const bytes = await reopened.evaluate(async ({ fileId, bucket }) => {
    const token = await window.auth.get_token()
    const response = await fetch(`/api/v1/file-download/${encodeURIComponent(fileId)}?bucket=${encodeURIComponent(bucket)}`, {
      headers: { authorization: 'Bearer ' + token },
    })
    if (!response.ok) throw Error('download failed with status ' + response.status)
    return [...new Uint8Array(await response.arrayBuffer())]
  }, { fileId: task.file_id, bucket: sessions[0].bucket })
  assert.deepEqual(bytes, [1, 2, 3, 4, 5, 6])
  console.log('Real browser + authenticated mp-server + PG17 + local storage: one init, parts 1/2/2/3, exact final bytes')
} finally {
  clearTimeout(cutoff)
  await browser?.close()
  proxy.closeAllConnections()
  await new Promise(resolve => proxy.close(resolve))
}
