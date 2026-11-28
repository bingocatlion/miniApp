import { expect, it, vi } from 'vitest'
import catalog from '../../tests/bridge-fixtures/catalog.json'
import type { WxBridge } from '../src/bridge.js'
import { createMiniProgramSdk } from '../src/sdk.js'

it('keeps an ordinary JS-03 launch unavailable without invoking the extension bridge', async () => {
  const extBridge = vi.fn()
  const sdk = createMiniProgramSdk(() => ({ getLaunchOptionsSync: () => ({ query: {} }), extBridge }))

  expect(sdk.env.available).toBe(false)
  await expect(sdk.ready()).resolves.toMatchObject({ available: false, modules: [], capabilities: [] })
  expect(sdk.canIUse('auth.login')).toBe(false)
  await expect(sdk.auth.login()).rejects.toMatchObject({ code: 9012, errMsg: 'MPAuth.login:fail surface disabled' })
  expect(extBridge).not.toHaveBeenCalled()
})

it('shares discovery, exposes the launch capability intersection, and forwards public calls with JS-07 metadata', async () => {
  const auth = catalog.modules[0].events
  const hello = auth.find(event => event.event === '__hello')!.success
  const login = auth.find(event => event.event === 'login')!.success
  const appId = catalog.envelope.appId
  const ticket = 'web-launch-fixture'
  const extBridge = vi.fn<NonNullable<WxBridge['extBridge']>>(({ event, success }) => {
    success(event === 'MPAuth.__hello' ? { ...hello, platform: 'web', capabilities: ['file', 'store', 'p2p'] } : login)
  })
  const sdk = createMiniProgramSdk(() => ({ getLaunchOptionsSync: () => ({ query: { __mpa: appId, __mpt: ticket } }), extBridge }),
    () => ({ ext: { mpCapabilities: ['store', 'p2p'] } }))

  expect(sdk.ready()).toBe(sdk.ready())
  const discovery = await sdk.ready()
  expect(discovery).toBe(sdk.env)
  expect(discovery).toMatchObject({ available: true, platform: 'web', capabilities: ['store'] })
  expect(Object.isFrozen(discovery.capabilities)).toBe(true)
  expect(sdk.canIUse('auth.login')).toBe(true)
  expect(sdk.canIUse('auth.unknown')).toBe(false)
  expect(sdk.canIUse('p2p')).toBe(false)
  await expect(sdk.auth.login()).resolves.toMatchObject({ codeVerifier: 'fixture_verifier', expiresIn: 60 })
  expect(extBridge.mock.calls.map(([call]) => call.event)).toEqual(['MPAuth.__hello', 'MPAuth.login'])
  for (const [call] of extBridge.mock.calls) expect(call.data.__mp).toMatchObject({ appId, ticket, v: 1 })
})
