import { expect, it, vi } from 'vitest'
import catalog from '../../tests/bridge-fixtures/catalog.json'
import type { WxBridge } from '../src/bridge.js'
import { createMiniProgramSdk } from '../src/sdk.js'

it('watches file progress before upload, cancels by task ID once, and releases the watch', async () => {
  const extOnBridge = vi.fn<NonNullable<WxBridge['extOnBridge']>>()
  const hello = catalog.modules[0].events.find(event => event.event === '__hello')!.success
  const extBridge = vi.fn<NonNullable<WxBridge['extBridge']>>(({ event, success }) => {
    if (event === 'MPAuth.__hello') success(hello)
    if (event === 'MPFile.watch') success({ sub: 'w_file' })
    if (event === 'MPFile.abort' || event === 'MPFile.unwatch') success({})
  })
  const sdk = createMiniProgramSdk(() => ({
    getLaunchOptionsSync: () => ({ query: { __mpa: catalog.envelope.appId, __mpt: 'file-fixture-ticket' } }),
    extBridge, extOnBridge,
  }))
  const progress = vi.fn()
  const task = sdk.file.upload({ path: 'difile://tmp/example.png', onProgress: progress })
  const failed = expect(task).rejects.toMatchObject({ code: 9003, isCancel: true })
  await vi.waitFor(() => expect(extBridge.mock.calls.map(([call]) => call.event)).toEqual(['MPAuth.__hello', 'MPFile.watch', 'MPFile.upload']))
  const watch = extBridge.mock.calls[1][0]
  const upload = extBridge.mock.calls[2][0]
  const taskId = upload.data.task_id
  expect(taskId).toMatch(/^ft_[\da-f-]+$/)
  expect(watch.data.task_id).toBe(taskId)
  extOnBridge.mock.calls[0][0].callBack({ type: 'event', sub: 'w_file', seq: 1,
    payload: { kind: 'progress', task_id: taskId, transferred: 16, total: 32 } })
  expect(progress).toHaveBeenCalledExactlyOnceWith({ transferred: 16, total: 32, percent: 50 })
  expect(task).toBeInstanceOf(Promise)
  expect(task.taskId).toBe(taskId)
  task.abort()
  task.abort()
  await failed
  await vi.waitFor(() => expect(extBridge.mock.calls.slice(3).map(([call]) => call.event).sort()).toEqual(['MPFile.abort', 'MPFile.unwatch']))
  expect(extBridge.mock.calls.find(([call]) => call.event === 'MPFile.abort')![0].data.task_id).toBe(taskId)
})

it('forwards trusted requests with wx aliases and aborts an in-flight request by its own ID', async () => {
  const extBridge = vi.fn<NonNullable<WxBridge['extBridge']>>(({ event, data, success }) => {
    if (event === 'MPAuth.__hello') success(catalog.modules[0].events.find(entry => entry.event === '__hello')!.success)
    if (event === 'MPRequest.abort') success({})
    if (event === 'MPRequest.request' && data.url === 'https://api.example/ready') {
      success({ status_code: 200, headers: data.headers, data: data.data })
    }
  })
  const sdk = createMiniProgramSdk(() => ({
    getLaunchOptionsSync: () => ({ query: { __mpa: catalog.envelope.appId, __mpt: 'request-fixture-ticket' } }), extBridge,
  }))
  const header = { 'Content-Type': 'application/json' }
  const data = { appKey: { displayName: 'Example' } }
  await expect(sdk.request({ url: 'https://api.example/ready', header, timeout: 800, data })).resolves.toMatchObject({
    header, statusCode: 200, data,
  })
  expect(extBridge.mock.calls[1][0].data).toMatchObject({ method: 'GET', headers: header, timeout_ms: 800, data })
  expect(extBridge.mock.calls[1][0].data.data).toBe(data)

  const task = sdk.request({ url: 'https://api.example/slow' })
  const failed = expect(task).rejects.toMatchObject({ code: 9003 })
  await vi.waitFor(() => expect(extBridge).toHaveBeenCalledTimes(3))
  task.abort()
  await failed
  await vi.waitFor(() => expect(extBridge.mock.calls[3][0]).toMatchObject({
    event: 'MPRequest.abort', data: { task_id: extBridge.mock.calls[2][0].data.task_id },
  }))

  const queued = sdk.request({ url: 'https://api.example/nosend' })
  queued.abort()
  await expect(queued).rejects.toMatchObject({ code: 9003 })
  expect(extBridge).toHaveBeenCalledTimes(4)
})
