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
    const client = new FileClient(location.origin, auth)
    client.set_app_id(42n)
    const manager = new FileManager(client)
    await manager.attach_transfer_storage(storage)
    await manager.pause_all_uploads()
    FileManager.register_media_engine(() => new Promise(() => {}))
    return manager
  })()
</script>`

/** Serves the freshly generated SDK from one origin shared by independent pages. */
async function launchFixture(t) {
  assert.ok(sdkPath, 'MP_TEST_WASM_IM_PKG must identify the generated Web package')
  const assets = new Map([
    ['/mp_sdk_wasm.js', ['text/javascript', 'mp_sdk_wasm.js']],
    ['/mp_sdk_wasm_bg.wasm', ['application/wasm', 'mp_sdk_wasm_bg.wasm']],
  ])
  const server = createServer(async (request, response) => {
    if (request.url === '/') {
      response.writeHead(200, { 'content-type': 'text/html' }).end(pageSource)
      return
    }
    const asset = assets.get(request.url)
    if (!asset) {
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
