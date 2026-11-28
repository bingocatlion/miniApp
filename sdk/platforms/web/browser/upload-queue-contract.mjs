import assert from 'node:assert/strict'
import { readFile } from 'node:fs/promises'
import { createServer } from 'node:http'
import { join } from 'node:path'
import { test } from 'node:test'
import { chromium } from 'playwright-core'

const sdkPath = process.env.MP_TEST_WASM_IM_PKG
const pageSource = `<!doctype html><meta charset="utf-8">
<script type="module">
  import init, { AuthManager, FileClient, FileManager, StorageManager } from '/mp_sdk_wasm.js'
  window.queueReady = (async () => {
    await init()
    const storage = new StorageManager('upload-queue-fixture')
    await storage.initialize()
    const auth = new AuthManager(location.origin)
    if (location.search === '?multipart') auth.set_token('browser-upload-fixture')
    const client = new FileClient(location.origin, auth)
    client.set_app_id(42n)
    const manager = new FileManager(client)
    await manager.attach_transfer_storage(storage)
    await manager.pause_all_uploads()
    FileManager.register_media_engine(() => new Promise(() => {}))
    window.queueManager = manager
    window.queueStorage = storage
    return manager
  })()
</script>`

/** Serves the freshly generated SDK from one origin shared by independent pages. */
async function launchFixture(t, handleFileRoute) {
  assert.ok(sdkPath, 'MP_TEST_WASM_IM_PKG must identify the generated Web package')
  const assets = new Map([
    ['/mp_sdk_wasm.js', ['text/javascript', 'mp_sdk_wasm.js']],
    ['/mp_sdk_wasm_bg.wasm', ['application/wasm', 'mp_sdk_wasm_bg.wasm']],
  ])
  const server = createServer(async (request, response) => {
    if (request.url === '/' || request.url === '/?multipart') {
      response.writeHead(200, { 'content-type': 'text/html' }).end(pageSource)
      return
    }
    const asset = assets.get(request.url)
    if (!asset) {
      if (handleFileRoute && await handleFileRoute(request, response)) return
      response.writeHead(404).end()
      return
    }
    try {
      const body = await readFile(join(sdkPath, asset[1]))
      response.writeHead(200, { 'content-type': asset[0] }).end(body)
    } catch (error) {
      response.writeHead(500).end(String(error))
    }
  })
  await new Promise((resolve, reject) => {
    server.once('error', reject)
    server.listen(0, '127.0.0.1', resolve)
  })
  t.after(() => new Promise(resolve => server.close(resolve)))
  const browser = await chromium.launch({ channel: 'chrome' })
  t.after(() => browser.close())
  return { origin: `http://127.0.0.1:${server.address().port}`, context: await browser.newContext() }
}

test('two browser pages share the final upload slot across direct and resource uploads', async t => {
  const { context, origin } = await launchFixture(t)
  const directPage = await context.newPage()
  await directPage.goto(origin)
  const tasks = await directPage.evaluate(async () => {
    const manager = await window.queueReady
    const bytes = new Uint8Array([1, 2])
    const ids = []
    for (let index = 0; index < 49; index++) {
      ids.push(await manager.enqueue_upload_file(bytes, `queued-${index}.bin`))
    }
    return ids
  })
  const resourcePage = await context.newPage()
  await resourcePage.goto(origin)
  await resourcePage.evaluate(async () => {
    const manager = await window.queueReady
    const prepared = await manager.prepare_local_file_from_bytes_json(
      new Uint8Array([3, 4]), 'video.mp4', 'video/mp4',
    )
    window.queuedVideo = prepared.file_id
  })

  const results = await Promise.all([
    directPage.evaluate(async () => {
      try {
        const manager = await window.queueReady
        const taskId = await manager.enqueue_upload_file(new Uint8Array([5]), 'final.bin')
        return { taskId }
      } catch (error) {
        return { code: error.code, message: error.message }
      }
    }),
    resourcePage.evaluate(async () => {
      try {
        const manager = await window.queueReady
        const task = await manager.enqueue_prepare_and_upload_video_extracting_cover_json(window.queuedVideo)
        return { taskId: task.task_id }
      } catch (error) {
        return { code: error.code, message: error.message }
      }
    }),
  ])
  assert.equal(results.filter(result => result.taskId).length, 1, JSON.stringify(results))
  assert.equal(results.find(result => !result.taskId)?.code, 9017, JSON.stringify(results))

  await directPage.evaluate(async taskId => {
    const manager = await window.queueReady
    await manager.cancel_transfer(taskId)
  }, tasks[0])
  const afterRelease = await Promise.all([
    directPage.evaluate(async taskId => {
      const manager = await window.queueReady
      try {
        await manager.retry_transfer(taskId)
        return { taskId }
      } catch (error) {
        return { code: error.code, message: error.message }
      }
    }, tasks[0]),
    resourcePage.evaluate(async () => {
      const manager = await window.queueReady
      try {
        const taskId = await manager.enqueue_upload_file(new Uint8Array([6]), 'after-release.bin')
        return { taskId }
      } catch (error) {
        return { code: error.code, message: error.message }
      }
    }),
  ])
  assert.equal(afterRelease.filter(result => result.taskId).length, 1, JSON.stringify(afterRelease))
  assert.equal(afterRelease.find(result => !result.taskId)?.code, 9017, JSON.stringify(afterRelease))
})

/** Runs the complete browser upload with a lost part response or a lost completion response. */
async function assertResumableUpload(t, interruption, source = 'direct') {
  const interrupted = Promise.withResolvers()
  const initialized = []
  const receivedParts = []
  const completed = []
  const completionChecks = []
  const uploadedCovers = []
  const coversVideo = source === 'video-supplied' || source === 'video-generated'
  const { context, origin } = await launchFixture(t, async (request, response) => {
    const url = request.url
    if (!url.startsWith('/api/v1/files/')) return false
    const chunks = []
    for await (const chunk of request) chunks.push(chunk)
    const body = Buffer.concat(chunks)
    const reply = data => response.writeHead(200, { 'content-type': 'application/json' })
      .end(JSON.stringify({ code: 0, data }))
    if (url === '/api/v1/files/fs-config') {
      reply({
        storage_mode: 'local', multipart_threshold: 1, max_file_size: 1024,
        file_id_namespace: 87, allowed_mime_types: [], buckets: [{ name: 'default', policy: 'private' }],
      })
    } else if (url === '/api/v1/files/upload') {
      const form = await new Request('http://127.0.0.1', {
        method: 'POST', body, headers: { 'content-type': request.headers['content-type'] },
      }).formData()
      const bytes = [...new Uint8Array(await form.get('file').arrayBuffer())]
      if (coversVideo && bytes.length === 1) {
        const fileId = form.get('client_file_id')
        if (!fileId || Buffer.from(fileId, 'base64url').readBigInt64BE(8) !== 87n || form.get('bucket') !== 'default') {
          interrupted.resolve('whole-file form omitted the configured file ID or bucket')
          response.writeHead(400).end()
        } else {
          uploadedCovers.push({ bytes, fileId })
          reply({ file_id: fileId })
        }
      } else {
        interrupted.resolve('SDK sent the entire file without starting a multipart session')
        reply({ file_id: 'whole-file' })
      }
    } else if (url === '/api/v1/files/multipart/init') {
      const init = JSON.parse(body)
      initialized.push(init)
      reply({ file_id: init.client_file_id, upload_id: 'session-1', part_size: 2, total_parts: 3 })
    } else if (url === '/api/v1/files/multipart/upload') {
      const form = await new Request('http://127.0.0.1', {
        method: 'POST', body, headers: { 'content-type': request.headers['content-type'] },
      }).formData()
      const part = Number(form.get('part_number'))
      const file = form.get('file') ?? form.get('data')
      receivedParts.push({
        part, uploadId: form.get('upload_id'), fileId: form.get('file_id'),
        bytes: [...new Uint8Array(await file.arrayBuffer())],
      })
      if (interruption === 'part' && part === 2 && receivedParts.length === 2) {
        interrupted.resolve('second part in flight')
      } else {
        reply({ part_number: part, etag: `etag-${part}` })
      }
    } else if (url === '/api/v1/files/multipart/complete') {
      const commit = JSON.parse(body)
      completed.push(commit)
      if (interruption === 'completion' && completed.length === 1) {
        interrupted.resolve('completion response lost')
      } else if (completed.length > 1) {
        response.writeHead(409).end()
      } else {
        reply({ file_id: commit.file_id, storage_path: 'fixture' })
      }
    } else if (url === `/api/v1/files/${initialized[0]?.client_file_id}/info`) {
      completionChecks.push(url)
      reply({ upload_status: 'completed', file_id: initialized[0].client_file_id, file_size: 6 })
    } else {
      response.writeHead(404).end()
    }
    return true
  })

  const first = await context.newPage()
  await first.goto(`${origin}/?multipart`)
  const taskId = await first.evaluate(async source => {
    const manager = await window.queueReady
    const bytes = new Uint8Array([1, 2, 3, 4, 5, 6])
    if (source === 'cached') {
      const cached = await manager.prepare_local_file_from_bytes_json(bytes, 'resume.bin')
      return (await manager.enqueue_upload_cached_file_json(cached.file_id)).task_id
    }
    if (source === 'prepared') {
      return (await manager.enqueue_prepare_and_upload_file_from_bytes_json(bytes, 'resume.bin')).task_id
    }
    if (source === 'video-supplied' || source === 'video-generated') {
      const video = await manager.prepare_local_file_from_bytes_json(bytes, 'resume.mp4')
      if (source === 'video-supplied') {
        const cover = await manager.prepare_local_file_from_bytes_json(new Uint8Array([7]), 'cover.jpg')
        return (await manager.enqueue_prepare_and_upload_video_with_cover_json(video.file_id, cover.file_id)).task_id
      }
      const { FileManager } = await import('/mp_sdk_wasm.js')
      FileManager.register_media_engine(() => ({
        output_file_id: 'captured-cover',
        mime_type: 'image/jpeg',
        output_bytes_base64: 'Bw==',
      }))
      return (await manager.enqueue_prepare_and_upload_video_extracting_cover_json(video.file_id)).task_id
    }
    const taskId = await manager.enqueue_upload_file(bytes, 'resume.bin')
    await manager.resume_all_uploads()
    return taskId
  }, source)
  assert.equal(await interrupted.promise,
    interruption === 'part' ? 'second part in flight' : 'completion response lost')
  const originalSource = source === 'prepared'
    ? await first.evaluate(id => window.queueManager.get_file_resource_task(id).local_file_id, taskId)
    : undefined
  await first.close()

  const reopened = await context.newPage()
  await reopened.goto(`${origin}/?multipart`)
  await reopened.evaluate(async ({ taskId, source }) => {
    const manager = await window.queueReady
    if (source !== 'direct') {
      if (source === 'video-generated') {
        const { FileManager } = await import('/mp_sdk_wasm.js')
        FileManager.register_media_engine(() => { throw Error('already extracted cover was discarded') })
      }
      await manager.resume_file_resource_task(taskId)
      return
    }
    if (!manager.is_transfer_resumable(taskId)) throw Error('the upload body was not restored from IndexedDB')
    await manager.resume_transfer(taskId)
    await manager.resume_all_uploads()
  }, { taskId, source })
  const status = await reopened.waitForFunction(({ taskId, source }) => {
    const manager = window.queueManager
    const state = source === 'direct'
      ? manager.get_transfer_task_status(taskId)
      : manager.get_file_resource_task(taskId)?.status
    return ['completed', 'failed'].includes(state) && state
  }, { taskId, source }, { timeout: 5_000 })
  assert.equal(await status.jsonValue(), 'completed')
  assert.deepEqual(uploadedCovers.map(({ bytes }) => bytes), coversVideo ? [[7]] : [])
  if (originalSource) {
    assert.equal(await reopened.evaluate(id =>
      window.queueManager.get_file_resource_task(id).local_file_id, taskId), originalSource)
  }
  if (coversVideo) {
    const output = await reopened.evaluate(id =>
      JSON.parse(window.queueManager.get_file_resource_task(id).output_json), taskId)
    assert.equal(output.cover.server_file_id, uploadedCovers[0].fileId)
    assert.equal(output.video.server_file_id, initialized[0].client_file_id)
  }
  assert.equal(initialized.length, 1)
  assert.equal(Buffer.from(initialized[0].client_file_id, 'base64url').readBigInt64BE(8), 87n)
  const expectedParts = interruption === 'part'
    ? [[1, [1, 2]], [2, [3, 4]], [2, [3, 4]], [3, [5, 6]]]
    : [[1, [1, 2]], [2, [3, 4]], [3, [5, 6]]]
  assert.deepEqual(receivedParts.map(({ part, bytes }) => [part, bytes]), expectedParts)
  assert.ok(receivedParts.every(({ uploadId, fileId }) =>
    uploadId === 'session-1' && fileId === initialized[0].client_file_id))
  assert.equal(completed.length, interruption === 'part' ? 1 : 2)
  assert.equal(completionChecks.length, interruption === 'part' ? 0 : 1)
  for (const commit of completed) {
    assert.deepEqual(commit.parts.map(({ part_number, etag }) => [part_number, etag]),
      [[1, 'etag-1'], [2, 'etag-2'], [3, 'etag-3']])
  }
}

test('a reopened browser reuses its upload session and skips acknowledged parts', { timeout: 15_000 },
  t => assertResumableUpload(t, 'part'))
test('a reopened browser reconciles a missing multipart completion response', { timeout: 15_000 },
  t => assertResumableUpload(t, 'completion'))
test('a reopened browser restores the cached resource body and its acknowledged parts', { timeout: 15_000 },
  t => assertResumableUpload(t, 'part', 'cached'))
test('a reopened browser preserves the prepared source identity and its acknowledged parts', { timeout: 15_000 },
  t => assertResumableUpload(t, 'part', 'prepared'))
test('a reopened browser resumes the video and keeps its uploaded supplied cover', { timeout: 15_000 },
  t => assertResumableUpload(t, 'part', 'video-supplied'))
test('a reopened browser resumes the video without regenerating or reuploading its cover', { timeout: 15_000 },
  t => assertResumableUpload(t, 'part', 'video-generated'))

test('S3 queue resume refreshes missing and expired parts without creating a new upload', { timeout: 15_000 }, async t => {
  const interrupted = Promise.withResolvers()
  const initialized = []
  const refreshes = []
  const puts = []
  const commits = []
  const { context, origin } = await launchFixture(t, async (request, response) => {
    const url = new URL(request.url, `http://${request.headers.host}`)
    const chunks = []
    for await (const chunk of request) chunks.push(chunk)
    const body = Buffer.concat(chunks)
    const reply = data => response.writeHead(200, { 'content-type': 'application/json' })
      .end(JSON.stringify({ code: 0, data }))
    const signedParts = (parts, version) => parts.map(partNumber => ({
      part_number: partNumber,
      upload_url: `${url.origin}/object/${partNumber}?version=${version}`,
      expires_at: Math.floor(Date.now() / 1000) + (version === 1 && partNumber === 3 ? -60 : 3600),
    }))
    if (url.pathname === '/api/v1/files/fs-config') {
      reply({
        storage_mode: 'direct_s3', multipart_threshold: 1, max_file_size: 1024,
        file_id_namespace: 87, allowed_mime_types: [], buckets: [{ name: 'default', policy: 'private' }],
      })
    } else if (url.pathname === '/api/v1/files/multipart/init') {
      interrupted.resolve('SDK initialized a service-proxied upload')
      response.writeHead(400).end()
    } else if (url.pathname === '/api/v1/files/presigned/multipart/init') {
      const init = JSON.parse(body)
      initialized.push(init)
      reply({
        file_id: init.client_file_id, upload_id: 's3-session', part_size: 2, total_parts: 3,
        part_urls: signedParts([1, 2, 3], 0),
      })
    } else if (url.pathname === '/api/v1/files/presigned/multipart/refresh') {
      const refresh = JSON.parse(body)
      refreshes.push(refresh)
      reply({
        file_id: refresh.file_id, upload_id: refresh.upload_id,
        part_urls: signedParts(refresh.part_numbers, refreshes.length),
      })
    } else if (url.pathname.startsWith('/object/')) {
      const part = Number(url.pathname.split('/').at(-1))
      const version = Number(url.searchParams.get('version'))
      puts.push({ part, version, method: request.method, bytes: [...body],
        authorization: request.headers.authorization, cookie: request.headers.cookie,
        referrer: request.headers.referer })
      if (part === 2 && version === 0) {
        interrupted.resolve('second S3 part in flight')
      } else if (part === 2 && version === 1) {
        response.writeHead(403).end()
      } else {
        response.writeHead(200, { etag: `"etag-${part}"` }).end()
      }
    } else if (url.pathname === '/api/v1/files/presigned/multipart/complete') {
      const commit = JSON.parse(body)
      commits.push(commit)
      reply({ file_id: commit.file_id })
    } else {
      return false
    }
    return true
  })
  await context.addCookies([{ name: 'page-session', value: 'fixture', url: origin }])
  const first = await context.newPage()
  await first.goto(`${origin}/?multipart`)
  const taskId = await first.evaluate(async () => {
    const manager = await window.queueReady
    const id = await manager.enqueue_upload_file(new Uint8Array([1, 2, 3, 4, 5, 6]), 'resume.bin')
    await manager.resume_all_uploads()
    return id
  })
  assert.equal(await interrupted.promise, 'second S3 part in flight')
  const checkpoint = await first.evaluate(id => window.queueStorage.retrieve(
    'files', `__uak_wasm_upload_checkpoint_v1:${id}`), taskId)
  assert.equal(checkpoint.transport, 'presigned')
  assert.equal(checkpoint.session.parts[0].etag, 'etag-1')
  assert.ok(!JSON.stringify(checkpoint).includes('/object/'))
  await first.close()
  const reopened = await context.newPage()
  await reopened.goto(`${origin}/?multipart`)
  await reopened.evaluate(async taskId => {
    const manager = await window.queueReady
    await manager.resume_transfer(taskId)
    await manager.resume_all_uploads()
  }, taskId)
  await reopened.waitForFunction(id => window.queueManager.get_transfer_task_status(id) === 'completed', taskId,
    { timeout: 5_000 })

  assert.equal(initialized.length, 1)
  const fileId = initialized[0].client_file_id
  assert.deepEqual(refreshes.map(refresh => refresh.part_numbers), [[2, 3], [2], [3]])
  assert.ok(refreshes.every(refresh => refresh.file_id === fileId && refresh.upload_id === 's3-session'))
  assert.deepEqual(puts.map(({ part, version, bytes }) => [part, version, bytes]), [
    [1, 0, [1, 2]], [2, 0, [3, 4]], [2, 1, [3, 4]], [2, 2, [3, 4]], [3, 3, [5, 6]],
  ])
  assert.ok(puts.every(put => put.method === 'PUT' && !put.authorization && !put.cookie && !put.referrer))
  assert.equal(commits.length, 1)
  assert.equal(commits[0].file_id, fileId)
  assert.equal(commits[0].upload_id, 's3-session')
  assert.deepEqual(commits[0].parts.map(({ part_number, etag }) => [part_number, etag]),
    [[1, 'etag-1'], [2, 'etag-2'], [3, 'etag-3']])
})
