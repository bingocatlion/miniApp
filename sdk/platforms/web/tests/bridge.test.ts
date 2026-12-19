import { describe, expect, it, vi } from 'vitest'
import { createBridgeRegistration, createHostWeb, type BridgeApp, type DiminaBridgeOptions, type ExtCall } from '../src/index.js'

/** Reproduces dimina's synchronous dispatch to a registered module. */
function fixture() {
  const callbacks = new Map<string, (json: string) => void>()
  const cancel = vi.fn()
  const free = vi.fn()
  const invoke = vi.fn(async () => '{"sub":"w_1"}')
  const subscribe = vi.fn((_module: string, ticket: string, callback: (json: string) => void) => {
    callbacks.set(ticket, callback)
    return { cancel, free }
  })
  const launches = new WeakMap<BridgeApp, string>()
  const registration = createBridgeRegistration({
    bridgeInvoke: invoke, bridgeSubscribe: subscribe, shutdown: vi.fn(async () => {}),
  }, app => launches.get(app))

  /** Creates an app with its own callbacks, trusted ticket, and unsubscribe slot. */
  function app(appId: string, ticket: string) {
    const success = vi.fn()
    const fail = vi.fn()
    let release: (() => void) | void
    const context: BridgeApp = {
      appId, appInfo: { query: { __mpt: ticket } },
      _handleExtCall(name, params) {
        if (name === 'MPUpdate_onEvent' && !params?.success) {
          release?.()
          return
        }
        const event = name === 'MPUpdate_onEvent' ? 'onEvent' : name
        const data = event === 'onEvent' ? { isSustain: true } : params?.data
        const unsub = registration.extModules.MPUpdate!({ event, data, success, fail } satisfies ExtCall)
        if (event === 'onEvent') release = unsub
      },
    }
    launches.set(context, ticket)
    return { context, success, fail }
  }

  return { registration, app, invoke, subscribe, callbacks, cancel, free }
}

describe('dimina Web host bridge', () => {
  it('registers catalog events from the WASM artifact and skips native-only P2P', () => {
    const sdk = {
      bridgeInvoke: vi.fn(), bridgeSubscribe: vi.fn(), shutdown: vi.fn(async () => {}),
      compiledBridgeModules: () => ['MPAuth', 'MPUpdate', 'MPIM', 'MPP2P', 'OtherModule'],
    }
    const { apis, extModules } = createBridgeRegistration(sdk, () => undefined)
    expect(Object.keys(extModules)).toEqual(['MPAuth', 'MPUpdate', 'MPIM'])
    expect(apis).toHaveProperty(['MPAuth.__hello'])
    expect(apis).toHaveProperty(['MPIM.open'])
    expect(apis).toHaveProperty('MPIM_onEvent')
    expect(apis).not.toHaveProperty(['MPFile.upload'])
    expect(apis).not.toHaveProperty(['MPP2P.discover'])
  })

  it('uses the calling MiniApp appId for a one-shot bridge request', async () => {
    const { registration, app, invoke } = fixture()
    const { context, success } = app('actual-app', 'first-ticket')
    const data = { __mp: { appId: 'spoofed-app', ticket: 'first-ticket' } }
    registration.apis['MPUpdate.watch']!.call(context, { module: 'MPUpdate', data })
    expect(invoke).toHaveBeenCalledWith('MPUpdate', 'MPUpdate.watch', JSON.stringify(data), 'actual-app')
    await vi.waitFor(() => expect(success).toHaveBeenCalledWith({ sub: 'w_1' }))
  })

  it('does not deliver or accept watches from a second container with the same appId', async () => {
    const { registration, app, invoke, subscribe, callbacks, cancel, free } = fixture()
    const first = app('same-app', 'first-ticket')
    const second = app('same-app', 'second-ticket')
    const requestId = '0193fc00-0000-7000-8000-000000000000'
    registration.apis['MPUpdate.watch']!.call(first.context, { data: { __mp: { ticket: 'second-ticket', rid: requestId } } })
    expect(invoke).not.toHaveBeenCalled()
    expect(first.fail).toHaveBeenCalledWith(expect.objectContaining({ code: 1302, request_id: requestId }))

    registration.apis.MPUpdate_onEvent!.call(first.context, { success: 1, evtId: 'first' })
    registration.apis.MPUpdate_onEvent!.call(second.context, { success: 2, evtId: 'second' })
    await Promise.resolve()
    expect(subscribe.mock.calls.map(([, ticket]) => ticket)).toEqual(['first-ticket', 'second-ticket'])
    callbacks.get('first-ticket')!('{"type":"event"}')
    expect(first.success).toHaveBeenCalledWith({ type: 'event' })
    expect(second.success).not.toHaveBeenCalled()

    registration.apis.MPUpdate_onEvent!.call(first.context, { evtId: 'first' })
    expect(cancel).toHaveBeenCalledOnce()
    expect(free).toHaveBeenCalledOnce()
    callbacks.get('first-ticket')!('{"type":"event"}')
    expect(first.success).toHaveBeenCalledOnce()
  })

  it('rejects direct module access with no trusted caller', () => {
    const { registration, invoke, subscribe } = fixture()
    const fail = vi.fn()
    registration.extModules.MPUpdate!({ event: 'MPUpdate.watch', fail })
    registration.extModules.MPUpdate!({ event: 'onEvent', fail })
    expect(invoke).not.toHaveBeenCalled()
    expect(subscribe).not.toHaveBeenCalled()
    expect(fail).toHaveBeenCalledTimes(2)
  })

  it('returns before WASM stream registration and cancels a pending registration on teardown', async () => {
    const { registration, app, subscribe, cancel, free } = fixture()
    const { context, success, fail } = app('actual-app', 'first-ticket')
    registration.apis.MPUpdate_onEvent!.call(context, { success: 1, evtId: 'stream' })
    expect(subscribe).not.toHaveBeenCalled()

    registration.apis.MPUpdate_onEvent!.call(context, { evtId: 'stream' })
    await Promise.resolve()
    expect(subscribe).not.toHaveBeenCalled()
    expect(cancel).not.toHaveBeenCalled()
    expect(free).not.toHaveBeenCalled()
    expect(success).not.toHaveBeenCalled()
    expect(fail).not.toHaveBeenCalled()
  })

  it('forwards a failed deferred stream registration without allocating a handle', async () => {
    const { registration, app, subscribe, cancel, free } = fixture()
    const { context, fail, success } = app('actual-app', 'first-ticket')
    const error = { errMsg: 'MPUpdate.onEvent:fail ticket mismatch', code: 1302, details: { reason: 'ticket_mismatch' } }
    subscribe.mockImplementationOnce(() => { throw error })
    registration.apis.MPUpdate_onEvent!.call(context, { success: 1, evtId: 'stream' })
    expect(fail).not.toHaveBeenCalled()

    await Promise.resolve()
    expect(fail).toHaveBeenCalledExactlyOnceWith(error)
    expect(success).not.toHaveBeenCalled()
    registration.apis.MPUpdate_onEvent!.call(context, { evtId: 'stream' })
    expect(cancel).not.toHaveBeenCalled()
    expect(free).not.toHaveBeenCalled()
  })

  it('releases the stream if its first callback closes the container during registration', async () => {
    const { registration, app, subscribe, cancel, free } = fixture()
    const { context, success } = app('actual-app', 'first-ticket')
    const close = () => registration.apis.MPUpdate_onEvent!.call(context, { evtId: 'stream' })
    subscribe.mockImplementationOnce((_module, _ticket, callback) => {
      callback('{"type":"event"}')
      return { cancel, free }
    })
    success.mockImplementation(close)
    registration.apis.MPUpdate_onEvent!.call(context, { success: 1, evtId: 'stream' })

    await Promise.resolve()
    close()
    expect(success).toHaveBeenCalledExactlyOnceWith({ type: 'event' })
    expect(cancel).toHaveBeenCalledOnce()
    expect(free).toHaveBeenCalledOnce()
  })

  it('returns the core bridge error to dimina intact', async () => {
    const { registration, app, invoke } = fixture()
    const { context, fail } = app('actual-app', 'first-ticket')
    const error = { errMsg: 'MPUpdate.watch:fail ticket mismatch', code: 1302, details: { reason: 'ticket_mismatch' } }
    invoke.mockRejectedValueOnce(error)
    registration.apis['MPUpdate.watch']!.call(context, { data: { __mp: { ticket: 'first-ticket' } } })
    await vi.waitFor(() => expect(fail).toHaveBeenCalledWith(error))
  })

  it('registers APIs before dimina opens any application', async () => {
    const customApi = vi.fn()
    const initialize = vi.fn(async () => {})
    const sdk = { bridgeInvoke: vi.fn(), bridgeSubscribe: vi.fn(), shutdown: vi.fn(async () => {}) }
    const create = vi.fn(async () => sdk)
    const createContainer = vi.fn((options: Required<DiminaBridgeOptions>) => options)
    const host = await createHostWeb({
      loadWasm: async () => ({ default: initialize, MpSdk: { create } }),
      config: {}, ports: {}, createContainer, launchFor: () => undefined,
      containerOptions: { apis: { custom: customApi } },
    })
    expect(initialize).toHaveBeenCalledBefore(create)
    expect(create).toHaveBeenCalledBefore(createContainer)
    expect(host.container.apis).toHaveProperty('MPUpdate_onEvent')
    expect(host.container.apis.custom).toBe(customApi)
    expect(host.container.extModules).not.toHaveProperty('MPP2P')
    expect(host.sdk).toBe(sdk)
  })

  it('releases the WASM host if dimina cannot initialize', async () => {
    const sdk = { bridgeInvoke: vi.fn(), bridgeSubscribe: vi.fn(), shutdown: vi.fn(async () => {}) }
    await expect(createHostWeb({
      loadWasm: async () => ({ default: async () => {}, MpSdk: { create: async () => sdk } }),
      config: {}, ports: {}, containerOptions: {}, launchFor: () => undefined,
      createContainer() { throw new Error('mount missing') },
    })).rejects.toThrow('mount missing')
    expect(sdk.shutdown).toHaveBeenCalledOnce()
  })
})
