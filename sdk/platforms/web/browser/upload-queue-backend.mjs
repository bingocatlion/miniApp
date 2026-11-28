import assert from 'node:assert/strict'
import { createHash } from 'node:crypto'
import { createServer } from 'node:http'
import { readFile } from 'node:fs/promises'
import { join } from 'node:path'
import { setTimeout as delay } from 'node:timers/promises'
import { chromium } from 'playwright-core'

const wasm = process.env.MP_TEST_WASM_IM_PKG
const backend = process.env.MP_TEST_FILE_BACKEND_BASE_URL?.replace(/\/$/, '')
const username = process.env.E2E_TEST_USERNAME
const password = process.env.E2E_TEST_PASSWORD
const objectStore = process.env.MP_TEST_FILE_BACKEND_S3_ORIGIN
const s3Origin = objectStore && new URL(objectStore).origin
const partSize = s3Origin ? 5 * 1024 * 1024 : 2
const byteCount = partSize * 2 + 2
assert.ok(wasm && backend && username && password,
  'the WASM package, prepared file backend URL and seeded test credentials are required')
const partTwo = Promise.withResolvers()
const parts = []
const sessions = []
const completed = []
const refreshes = []
let initialPartTwo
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
    let body = Buffer.concat(chunks)
    const headers = {}
    for (const name of ['authorization', 'content-type']) {
      if (request.headers[name]) headers[name] = request.headers[name]
    }
    if (request.url === '/api/v1/files/presigned/multipart/init' && s3Origin) {
      const input = JSON.parse(body)
      body = Buffer.from(JSON.stringify({ ...input, expires_in: 4 }))
    }
    const upstream = await fetch(backend + request.url, {
      method: request.method, headers, body: body.length ? body : undefined,
    })
    const payload = Buffer.from(await upstream.arrayBuffer())
    if (request.url === '/api/v1/files/multipart/init' || request.url === '/api/v1/files/presigned/multipart/init') {
      const data = JSON.parse(payload).data ?? {}
      sessions.push({ status: upstream.status, fileId: data.file_id, uploadId: data.upload_id,
        parts: data.total_parts, size: data.part_size, bucket: JSON.parse(body).bucket })
      if (data.part_urls) initialPartTwo = data.part_urls.find(part => part.part_number === 2)
    }
    if (request.url === '/api/v1/files/presigned/multipart/refresh') {
      refreshes.push({ status: upstream.status, ...JSON.parse(body) })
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
    if (request.url === '/api/v1/files/multipart/complete' || request.url === '/api/v1/files/presigned/multipart/complete') {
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

/** Tracks responses from the object store itself, including the one intentionally withheld. */
function observeObjectPart(response) {
  if (response.request().method() !== 'PUT') return
  const url = new URL(response.url())
  if (url.origin !== s3Origin || !url.searchParams.has('partNumber')) return
  parts.push({
    part: Number(url.searchParams.get('partNumber')),
    status: response.status(),
    uploadId: url.searchParams.get('uploadId'),
  })
}

try {
  browser = await chromium.launch({ channel: 'chrome' })
  const context = await browser.newContext()
  context.setDefaultTimeout(15_000)
  if (s3Origin) context.on('response', observeObjectPart)
  const first = await context.newPage()
  if (s3Origin) {
    await first.route(url => url.origin === s3Origin && url.searchParams.get('partNumber') === '2', async route => {
      if (route.request().method() !== 'PUT') {
        await route.continue()
        return
      }
      try {
        const response = await route.fetch({ maxRedirects: 0 })
        parts.push({
          part: 2, status: response.status(),
          uploadId: new URL(response.url()).searchParams.get('uploadId'),
        })
        partTwo.resolve(response.status())
      } catch {
        partTwo.resolve(0)
      }
    })
  }
  await first.goto(origin)
  const taskId = await first.evaluate(async byteCount => {
    const manager = await window.queueReady
    const bytes = Uint8Array.from({ length: byteCount }, (_, index) => (index % 251) + 1)
    return manager.enqueue_upload_file(bytes, 'authenticated-resume.bin')
  }, byteCount)
  const interrupted = await Promise.race([
    partTwo.promise,
    first.waitForFunction(id => {
      const task = window.queueManager.get_transfer_task(id)
      return ['completed', 'failed'].includes(task?.status) && task.status
    }, taskId).then(async state => {
      throw Error(`upload reached ${await state.jsonValue()} before part 2`)
    }),
    new Promise((_, reject) => {
      cutoff = setTimeout(() => reject(Error('timed out waiting for part 2')), 12_000)
    }),
  ]).catch(error => {
    const init = sessions.map(({ status, size, parts }) => ({ status, size, parts }))
    const put = parts.map(({ part, status }) => ({ part, status }))
    throw Error(`${error.message} (init=${JSON.stringify(init)}, parts=${JSON.stringify(put)})`)
  })
  assert.equal(interrupted, 200)
  clearTimeout(cutoff)
  await first.close()
  if (s3Origin) {
    assert.ok(initialPartTwo)
    assert.equal(new URL(initialPartTwo.upload_url).origin, s3Origin)
    await delay(Math.max(0, (initialPartTwo.expires_at + 1) * 1000 - Date.now()))
    const expired = await fetch(initialPartTwo.upload_url, {
      method: 'PUT',
      body: Uint8Array.from({ length: partSize }, (_, index) => ((index + partSize) % 251) + 1),
    })
    assert.equal(expired.status, 403)
    await expired.arrayBuffer()
  }
  const reopened = await context.newPage()
  await reopened.goto(origin)
  await reopened.evaluate(async taskId => {
    const manager = await window.queueReady
    await manager.resume_transfer(taskId)
  }, taskId)
  const state = await reopened.waitForFunction(id => {
    const task = window.queueManager.get_transfer_task(id)
    return ['completed', 'failed'].includes(task?.status) && task
  }, taskId, { timeout: 12_000 })
  const task = await state.jsonValue()
  assert.equal(task.status, 'completed')
  assert.equal(sessions.length, 1)
  assert.equal(sessions[0].status, 200)
  assert.equal(sessions[0].parts, 3)
  assert.equal(sessions[0].size, partSize)
  assert.equal(task.file_id, sessions[0].fileId)
  assert.deepEqual(parts.map(({ part, status }) => [part, status]), [[1, 200], [2, 200], [2, 200], [3, 200]])
  assert.ok(parts.every(({ uploadId }) => uploadId === sessions[0].uploadId))
  if (s3Origin) {
    assert.deepEqual(refreshes.map(({ status, part_numbers, file_id, upload_id }) =>
      [status, part_numbers, file_id, upload_id]), [
      [200, [2, 3], task.file_id, sessions[0].uploadId],
    ])
  }
  assert.deepEqual(completed, [{ status: 200, fileId: task.file_id }])
  const downloaded = await reopened.evaluate(async ({ fileId, bucket }) => {
    const token = await window.auth.get_token()
    const response = await fetch(`/api/v1/file-download/${encodeURIComponent(fileId)}?bucket=${encodeURIComponent(bucket)}`, {
      headers: { authorization: 'Bearer ' + token },
    })
    if (!response.ok) throw Error('download failed with status ' + response.status)
    const bytes = await response.arrayBuffer()
    return {
      size: bytes.byteLength,
      digest: [...new Uint8Array(await crypto.subtle.digest('SHA-256', bytes))],
    }
  }, { fileId: task.file_id, bucket: sessions[0].bucket })
  assert.equal(downloaded.size, byteCount)
  assert.deepEqual(downloaded.digest, [...createHash('sha256')
    .update(Uint8Array.from({ length: byteCount }, (_, index) => (index % 251) + 1)).digest()])
  console.log(`Authenticated browser upload with ${s3Origin ? 'direct S3' : 'local storage'}: one init, parts 1/2/2/3, exact final bytes`)
} finally {
  clearTimeout(cutoff)
  await browser?.close()
  proxy.closeAllConnections()
  await new Promise(resolve => proxy.close(resolve))
}
