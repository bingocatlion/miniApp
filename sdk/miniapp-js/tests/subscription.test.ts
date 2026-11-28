import { expect, it, vi } from 'vitest'
import catalog from '../../tests/bridge-fixtures/catalog.json'
import { MiniProgramBridge, type WxBridge } from '../src/bridge.js'
import { ModuleSubscriptions } from '../src/subscriptions.js'

it('routes JS-04 watchers through one module stream, drops duplicate seq and resubscribes on 9015', async () => {
  const im = catalog.modules.find(module => module.module === 'MPIM')!
  const hello = catalog.modules[0].events.find(event => event.event === '__hello')!.success
  const message = im.events.find(event => event.event === 'onEvent')!.success!
  const overflow = catalog.failures.find(failure => failure.name === 'event_overflow')!.result
  const extOffBridge = vi.fn()
  let sequence = 0
  const operations: unknown[] = []
  const wx = {
    getLaunchOptionsSync: () => ({ query: { __mpt: 'issued-ticket' } }),
    getAccountInfoSync: () => ({ miniProgram: { appId: catalog.envelope.appId } }),
    extBridge: vi.fn<NonNullable<WxBridge['extBridge']>>(({ event, data, success }) => {
      switch (event) {
        case 'MPAuth.__hello': success(hello); break
        case 'MPIM.watch':
          operations.push(['watch', data.session_id])
          success({ sub: `w_${++sequence}` })
          break
        case 'MPIM.unwatch':
          operations.push(['unwatch', data.sub])
          success({})
      }
    }),
    extOnBridge: vi.fn<NonNullable<WxBridge['extOnBridge']>>(),
    extOffBridge,
  }
  const bridge = new MiniProgramBridge(wx)
  const first = vi.fn()
  const second = vi.fn()
  const [stopFirst, stopSecond] = await Promise.all([
    bridge.watch('MPIM', { sessionId: 'first' }, first),
    bridge.watch('MPIM', { sessionId: 'second' }, second),
  ])
  expect(wx.extOnBridge).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({ module: 'MPIM', event: 'onEvent' }))
  const { callBack } = wx.extOnBridge.mock.calls[0][0]
  callBack({ ...message, sub: 'w_1', seq: 1 })
  callBack({ ...message, sub: 'w_1', seq: 1 })
  callBack({ ...message, sub: 'w_2', seq: 1 })
  expect(first).toHaveBeenCalledOnce()
  expect(second).toHaveBeenCalledOnce()

  callBack({ ...overflow, sub: 'w_1' })
  callBack({ ...overflow, sub: 'w_1' })
  await vi.waitFor(() => expect(operations).toEqual([
    ['watch', 'first'], ['watch', 'second'], ['unwatch', 'w_1'], ['watch', 'first'],
  ]))
  callBack({ ...message, sub: 'w_1', seq: 2 })
  callBack({ ...message, sub: 'w_3', seq: 1 })
  expect(first).toHaveBeenCalledTimes(2)
  expect(second).toHaveBeenCalledOnce()

  stopFirst()
  stopFirst()
  stopSecond()
  stopSecond()
  callBack({ ...message, sub: 'w_3', seq: 2 })
  callBack({ ...message, sub: 'w_2', seq: 2 })
  await vi.waitFor(() => expect(operations.slice(4)).toEqual([['unwatch', 'w_3'], ['unwatch', 'w_2']]))
  expect(first).toHaveBeenCalledTimes(2)
  expect(second).toHaveBeenCalledOnce()
  expect(wx.extOnBridge).toHaveBeenCalledOnce()
  expect(extOffBridge).not.toHaveBeenCalled()
})

it('retains the first packet of a new watch when it arrives in the same callback batch', async () => {
  let dispatch: (packet: unknown) => void = () => {}
  const stream = new ModuleSubscriptions('MPUpdate', async (_, args) => {
    if (args.initial === true) return { sub: 'w_initial' }
    dispatch({ type: 'event', sub: 'w_later', seq: 1, payload: { kind: 'readiness' } })
    return { sub: 'w_later' }
  }, callback => { dispatch = callback })
  const later = vi.fn()
  await stream.watch({ initial: true }, vi.fn())
  await stream.watch({}, later)
  expect(later).toHaveBeenCalledExactlyOnceWith({
    type: 'event', sub: 'w_later', seq: 1, payload: { kind: 'readiness' },
  })
})

it('releases a replacement watch that arrives after the caller has cancelled', async () => {
  let dispatch: (packet: unknown) => void = () => {}
  let acceptReplacement: ((value: { sub: string }) => void) | undefined
  const unwatch = vi.fn()
  let watching = 0
  const stream = new ModuleSubscriptions('MPUpdate', async (event, args) => {
    if (event === 'unwatch') {
      unwatch(args.sub)
      return {}
    }
    if (++watching === 1) return { sub: 'w_initial' }
    return new Promise(resolve => { acceptReplacement = resolve })
  }, callback => { dispatch = callback })
  const listener = vi.fn()
  const stop = await stream.watch({}, listener)
  const overflow = catalog.failures.find(failure => failure.name === 'event_overflow')!.result
  dispatch({ ...overflow, sub: 'w_initial' })
  await vi.waitFor(() => expect(acceptReplacement).toBeTypeOf('function'))
  stop()
  acceptReplacement!({ sub: 'w_replacement' })
  await vi.waitFor(() => expect(unwatch.mock.calls).toEqual([['w_initial'], ['w_replacement']]))
  dispatch({ type: 'event', sub: 'w_replacement', seq: 1, payload: { kind: 'readiness' } })
  expect(listener).not.toHaveBeenCalled()
})
