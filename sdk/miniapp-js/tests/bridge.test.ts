import { expect, it, vi } from 'vitest'
import catalog from '../../tests/bridge-fixtures/catalog.json'
import { MiniProgramBridge, type WxBridge } from '../src/bridge.js'

type Call = Parameters<NonNullable<WxBridge['extBridge']>>[0]

it('negotiates JS-07 once and attaches the launch ticket and a new UUIDv7 to every qualified event', async () => {
  const hello = catalog.modules.find(module => module.module === 'MPAuth')!.events.find(event => event.event === '__hello')!.success
  const update = catalog.modules.find(module => module.module === 'MPUpdate')!.events.find(event => event.event === 'getLaunchInfo')!
  const ticket = 'signed-launch-fixture'
  const appId = catalog.envelope.appId
  const extBridge = vi.fn((call: Call) => {
    if (call.event === 'MPAuth.__hello') call.success(hello)
    else if (call.event === 'MPUpdate.getLaunchInfo') call.success(update.success)
    else call.fail(catalog.failures.find(failure => failure.name === 'unknown_event')!.result)
  })
  const bridge = new MiniProgramBridge({
    getLaunchOptionsSync: () => ({ query: { __mpt: ticket } }),
    getAccountInfoSync: () => ({ miniProgram: { appId } }),
    extBridge,
  }, 2)

  await Promise.all([
    expect(bridge.hello()).resolves.toMatchObject({ bridgeVersion: 1, minBridgeVersion: 1 }),
    expect(bridge.invoke('MPUpdate', 'getLaunchInfo', { __mp: { appId: 'forged' } })).resolves.toMatchObject({
      versionCode: update.success!.version_code,
    }),
    expect(bridge.invoke('MPUpdate', 'newerEvent')).rejects.toMatchObject({ code: 9013 }),
  ])
  const requests = extBridge.mock.calls.map(([call]) => call)
  expect(requests.map(call => [call.module, call.event])).toEqual([
    ['MPAuth', 'MPAuth.__hello'],
    ['MPUpdate', 'MPUpdate.getLaunchInfo'],
    ['MPUpdate', 'MPUpdate.newerEvent'],
  ])
  const seen = new Set<string>()
  for (const [index, call] of requests.entries()) {
    const envelope = call.data.__mp as Record<string, string | number>
    expect(envelope).toEqual({ ticket, appId, v: index ? 1 : 2, rid: expect.stringMatching(/^[\da-f]{8}-[\da-f]{4}-7[\da-f]{3}-[89ab][\da-f]{3}-[\da-f]{12}$/) })
    seen.add(envelope.rid as string)
  }
  expect(seen.size).toBe(3)
})

it('skips extension calls without a launch ticket and keeps a 9014 host rejection', async () => {
  const disabled = vi.fn<(call: Call) => void>()
  const ordinary = new MiniProgramBridge({
    getLaunchOptionsSync: () => ({ query: {} }),
    extBridge: disabled,
  })
  await expect(ordinary.hello()).rejects.toMatchObject({ code: 9012 })
  await expect(ordinary.invoke('MPUpdate', 'getLaunchInfo')).rejects.toMatchObject({ code: 9012 })
  expect(disabled).not.toHaveBeenCalled()

  const failure = catalog.failures.find(entry => entry.name === 'bridge_too_old')!.result
  const legacyShell = vi.fn((call: Call) => call.fail(failure))
  const wx: WxBridge = {
    getLaunchOptionsSync: () => ({ query: { __mpt: 'launch-fixture' } }),
    getAccountInfoSync: () => ({ miniProgram: { appId: catalog.envelope.appId } }),
    extBridge: legacyShell,
  }
  const old = new MiniProgramBridge(wx, 0)
  await expect(old.hello()).rejects.toMatchObject({ code: 9014, errorKey: failure.error_key })
  await expect(old.invoke('MPUpdate', 'getLaunchInfo')).rejects.toMatchObject({ code: 9014 })
  expect(legacyShell).toHaveBeenCalledTimes(1)

  const requireNewer = vi.fn((call: Call) => call.success({ bridge_version: 2, min_bridge_version: 2 }))
  const incompatible = new MiniProgramBridge({ ...wx, extBridge: requireNewer })
  await expect(incompatible.hello()).rejects.toMatchObject({ code: 9014, errorKey: failure.error_key })
  expect(requireNewer).toHaveBeenCalledTimes(1)
})

it('marks one-shot Dimina calls disposable while keeping transport metadata off the wire', async () => {
  const calls = vi.fn((call: Call) => {
    expect(call.data.isSustain).toBe(false)
    expect(JSON.parse(JSON.stringify(call.data))).not.toHaveProperty('isSustain')
    expect(structuredClone(call.data)).not.toHaveProperty('isSustain')
    call.success({ bridge_version: 1, min_bridge_version: 1 })
  })
  const bridge = new MiniProgramBridge({
    getLaunchOptionsSync: () => ({ query: { __mpt: 'test-launch', __mpa: catalog.envelope.appId } }),
    extBridge: calls,
  })
  await expect(bridge.hello()).resolves.toMatchObject({ bridgeVersion: 1 })
  expect(calls).toHaveBeenCalledOnce()
})

it('wraps a one-shot call only when the iOS Dimina launcher selects that transport', async () => {
  const extBridge = vi.fn((call: Call) => {
    expect(call.data.isSustain).toBe(false)
    const wire = JSON.parse(JSON.stringify(call.data))
    expect(wire).toEqual({ request: { __mp: {
      v: 1, ticket: 'native-launch', appId: catalog.envelope.appId, rid: expect.any(String),
    } } })
    call.success({ bridge_version: 1, min_bridge_version: 1 })
  })
  const extOnBridge = vi.fn()
  const bridge = new MiniProgramBridge({
    getLaunchOptionsSync: () => ({
      query: { __mpt: 'native-launch', __mpa: catalog.envelope.appId, __mpTransport: 'dimina-ios' },
    }),
    extBridge,
    extOnBridge,
  })
  await expect(bridge.hello()).resolves.toMatchObject({ bridgeVersion: 1 })
  await expect(bridge.watch('MPAuth', {}, vi.fn())).rejects.toMatchObject({ code: 9012 })
  expect(extBridge).toHaveBeenCalledOnce()
  expect(extOnBridge).not.toHaveBeenCalled()
})
