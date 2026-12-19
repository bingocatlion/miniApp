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

it('settles a media task from its own watch and releases the subscription', async () => {
  const media = catalog.modules.find(module => module.module === 'MPMedia')!.events
  const extOnBridge = vi.fn<NonNullable<WxBridge['extOnBridge']>>()
  const hello = catalog.modules[0].events.find(event => event.event === '__hello')!.success
  const extBridge = vi.fn<NonNullable<WxBridge['extBridge']>>(({ event, success }) => {
    if (event === 'MPAuth.__hello') success(hello)
    else if (event === 'MPMedia.getTask') success({ task_id: 'task_fixture', status: 'running', progress: 10 })
    else success(media.find(entry => `MPMedia.${entry.event}` === event)?.success)
  })
  const sdk = createMiniProgramSdk(() => ({
    getLaunchOptionsSync: () => ({ query: { __mpa: catalog.envelope.appId, __mpt: 'media-fixture-ticket' } }),
    extBridge, extOnBridge,
  }))
  const progress = vi.fn()
  const task = sdk.media.compressVideo({ path: 'difile://tmp/input.mp4', onProgress: progress })
  await vi.waitFor(() => expect(extOnBridge).toHaveBeenCalledTimes(1))
  expect(task.taskId).toBe('task_fixture')
  expect(extBridge.mock.calls[2][0]).toMatchObject({ event: 'MPMedia.watch', data: { task_id: 'task_fixture' } })
  const { callBack } = extOnBridge.mock.calls[0][0]
  const frame = media.find(event => event.event === 'onEvent')!.success!
  callBack({ ...frame, seq: 1, payload: { kind: 'task', task_id: 'another_task', status: 'completed' } })
  callBack({ ...frame, seq: 2 })
  await expect(task).resolves.toEqual({ path: 'difile://tmp/clip.mp4' })
  expect(progress).toHaveBeenCalledWith(100)
  await vi.waitFor(() => expect(extBridge.mock.calls.map(([call]) => call.event)).toContain('MPMedia.unwatch'))
})

it('forwards composition frame rate and audio options with their nested wire names', async () => {
  const hello = catalog.modules[0].events.find(entry => entry.event === '__hello')!.success
  const extOnBridge = vi.fn<NonNullable<WxBridge['extOnBridge']>>()
  const extBridge = vi.fn<NonNullable<WxBridge['extBridge']>>(({ event, success }) => {
    if (event === 'MPAuth.__hello') success(hello)
    if (event === 'MPMedia.compose') success({ task_id: 'task_mix' })
    if (event === 'MPMedia.watch') success({ sub: 'watch_mix' })
    if (event === 'MPMedia.getTask') success({ task_id: 'task_mix', status: 'completed', output_path: 'difile://tmp/mix.mp4' })
    if (event === 'MPMedia.unwatch') success({})
  })
  const sdk = createMiniProgramSdk(() => ({
    getLaunchOptionsSync: () => ({ query: { __mpa: catalog.envelope.appId, __mpt: 'mix-media-ticket' } }),
    extBridge, extOnBridge,
  }))
  const timeline = { duration_ms: 500, tracks: [{ kind: 'audio', time: { start_ms: 120 } }] }
  const task = sdk.media.compose({
    timeline, output: { container: 'mp4', resolution: [320, 240], fps: 29, audioCodec: 'aac', audioMixPolicy: 'mix' },
  })
  await expect(task).resolves.toEqual({ path: 'difile://tmp/mix.mp4' })
  expect(extBridge.mock.calls.find(([call]) => call.event === 'MPMedia.compose')?.[0].data).toMatchObject({
    timeline,
    output: { container: 'mp4', resolution: { width: 320, height: 240 }, fps: 29, audio_codec: 'aac', audio_mix_policy: 'mix' },
  })
})

it('cancels a media ID assigned after local cancellation and never watches that task', async () => {
  const media = catalog.modules.find(module => module.module === 'MPMedia')!.events
  let acceptVideo: ((value: unknown) => void) | undefined
  const extOnBridge = vi.fn<NonNullable<WxBridge['extOnBridge']>>()
  const extBridge = vi.fn<NonNullable<WxBridge['extBridge']>>(({ event, success }) => {
    if (event === 'MPAuth.__hello') success(catalog.modules[0].events.find(entry => entry.event === '__hello')!.success)
    if (event === 'MPMedia.compressVideo') acceptVideo = success
    if (event === 'MPMedia.cancelTask') success(media.find(entry => entry.event === 'cancelTask')!.success)
  })
  const sdk = createMiniProgramSdk(() => ({
    getLaunchOptionsSync: () => ({ query: { __mpa: catalog.envelope.appId, __mpt: 'cancel-media-ticket' } }), extOnBridge, extBridge,
  }))
  const task = sdk.media.compressVideo({ path: 'difile://tmp/input.mp4' })
  const failure = expect(task).rejects.toMatchObject({ code: 9003 })
  await vi.waitFor(() => expect(acceptVideo).toBeTypeOf('function'))
  expect(task.taskId).toBeUndefined()
  task.cancel()
  await failure
  acceptVideo!({ task_id: 'task_fixture' })
  await vi.waitFor(() => expect(extBridge.mock.calls[2][0]).toMatchObject({ event: 'MPMedia.cancelTask', data: { task_id: 'task_fixture' } }))
  expect(extOnBridge).not.toHaveBeenCalled()
})
