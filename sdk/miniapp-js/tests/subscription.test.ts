import { expect, it, vi } from 'vitest'
import catalog from '../../tests/bridge-fixtures/catalog.json'
import { MiniProgramBridge, type WxBridge } from '../src/bridge.js'
import { ModuleSubscriptions } from '../src/subscriptions.js'

it('registers a launch-scoped iOS callback after the authenticated watch', async () => {
  const scope = '356c2eb2-fc3f-4f2b-adff-f419c3cebc1a'
  const commands: string[] = []
  const extOnBridge = vi.fn<NonNullable<WxBridge['extOnBridge']>>(({ event }) => { commands.push(event) })
  const bridge = new MiniProgramBridge({
    getLaunchOptionsSync: () => ({ query: {
      __mpt: 'issued-ticket', __mpa: catalog.envelope.appId, __mpTransport: 'dimina-ios', __mpStream: scope,
    } }),
    extBridge: vi.fn<NonNullable<WxBridge['extBridge']>>(({ event, data, success }) => {
      commands.push(event)
      expect(data.request).toMatchObject({ __mp: { ticket: 'issued-ticket' } })
      success(event === 'MPAuth.__hello' ? { bridge_version: 1, min_bridge_version: 1 } : { sub: 'w_ios' })
    }),
    extOnBridge,
  })
  const listener = vi.fn()
  const stop = await bridge.watch('MPUpdate', {}, listener)
  expect(commands).toEqual(['MPAuth.__hello', 'MPUpdate.watch', `onEvent_${scope}`])
  const { callBack } = extOnBridge.mock.calls[0][0]
  callBack({ type: 'event', sub: 'w_ios', seq: 1, payload: { kind: 'readiness' } })
  expect(listener).toHaveBeenCalledExactlyOnceWith({
    type: 'event', sub: 'w_ios', seq: 1, payload: { kind: 'readiness' },
  })
  stop()
  await vi.waitFor(() => expect(commands.at(-1)).toBe('MPUpdate.unwatch'))
})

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

it('preserves both initial batches when one concurrent watch fills its 256-event queue', async () => {
  let dispatch: (packet: unknown) => void = () => {}
  const responses: Array<() => void> = []
  const stream = new ModuleSubscriptions('MPIM', async (_, args) => {
    const sub = `w_${args.sessionId}`
    if (args.sessionId === 'initial') return { sub }
    return new Promise(resolve => responses.push(() => resolve({ sub })))
  }, callback => { dispatch = callback })
  await stream.watch({ sessionId: 'initial' }, vi.fn())
  const first = vi.fn()
  const second = vi.fn()
  const pending = [
    stream.watch({ sessionId: 'first' }, first),
    stream.watch({ sessionId: 'second' }, second),
  ]
  const payload = { kind: 'connection', state: 'online' }
  for (let seq = 1; seq <= 256; seq++) dispatch({ type: 'event', sub: 'w_first', seq, payload })
  dispatch({ type: 'event', sub: 'w_second', seq: 1, payload })
  responses.forEach(respond => respond())
  await Promise.all(pending)
  expect(first.mock.calls.map(([packet]) => packet.seq)).toEqual(Array.from({ length: 256 }, (_, index) => index + 1))
  expect(second).toHaveBeenCalledExactlyOnceWith({ type: 'event', sub: 'w_second', seq: 1, payload })
})

it('delivers an early end after 256 packets and retires the closed watch', async () => {
  let dispatch: (packet: unknown) => void = () => {}
  const invoke = vi.fn(async (_, args) => {
    if (args.initial) return { sub: 'w_initial' }
    const sub = 'w_closed'
    const payload = { kind: 'connection', state: 'online' }
    for (let seq = 1; seq <= 256; seq++) dispatch({ type: 'event', sub, seq, payload })
    dispatch({ type: 'end', sub })
    return { sub }
  })
  const stream = new ModuleSubscriptions('MPIM', invoke, callback => { dispatch = callback })
  await stream.watch({ initial: true }, vi.fn())
  const closed = vi.fn()
  const stop = await stream.watch({}, closed)
  dispatch({ type: 'event', sub: 'w_closed', seq: 257, payload: { kind: 'connection', state: 'offline' } })
  stop()
  expect(closed).toHaveBeenCalledExactlyOnceWith({ type: 'end', sub: 'w_closed' })
  expect(invoke.mock.calls.map(([event]) => event)).toEqual(['watch', 'watch'])
})

it('replaces a watch whose native packets overflow before its ID is acknowledged', async () => {
  let dispatch: (packet: unknown) => void = () => {}
  const payload = { kind: 'connection', state: 'online' }
  const unwatch = vi.fn()
  let watching = 0
  const stream = new ModuleSubscriptions('MPIM', async (event, args) => {
    if (event === 'unwatch') {
      unwatch(args.sub)
      return {}
    }
    const sub = `w_${++watching}`
    if (watching === 2) {
      for (let seq = 1; seq <= 257; seq++) dispatch({ type: 'event', sub, seq, payload })
    } else if (watching === 3) {
      dispatch({ type: 'event', sub, seq: 1, payload })
    }
    return { sub }
  }, callback => { dispatch = callback })
  const neighbor = vi.fn()
  await stream.watch({}, neighbor)
  const listener = vi.fn()
  const stop = await stream.watch({}, listener)
  await vi.waitFor(() => expect(listener).toHaveBeenCalledExactlyOnceWith({ type: 'event', sub: 'w_3', seq: 1, payload }))
  dispatch({ type: 'event', sub: 'w_1', seq: 1, payload })
  expect(neighbor).toHaveBeenCalledExactlyOnceWith({ type: 'event', sub: 'w_1', seq: 1, payload })
  stop()
  expect(unwatch.mock.calls).toEqual([['w_2'], ['w_3']])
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
