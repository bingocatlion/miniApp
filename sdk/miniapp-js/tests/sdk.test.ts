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
  for (const result of await Promise.allSettled([
    sdk.user.profile(), sdk.store.get('key'), sdk.file.download({ fileId: 'file' }), sdk.request({ url: 'https://example.invalid/' }),
    sdk.im.open({ type: 'support' }), sdk.im.group.open('group'), sdk.p2p.discover(),
    sdk.media.compressImage({ path: 'difile://tmp/input.png' }), sdk.track.flush(),
  ])) expect(result).toMatchObject({ status: 'rejected', reason: { code: 9012 } })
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

it('forwards public authorization using the approved scope parameter and usable result keys', async () => {
  const auth = catalog.modules[0].events
  const extBridge = vi.fn<NonNullable<WxBridge['extBridge']>>(({ event, success }) => {
    success(auth.find(entry => `${entry.module}.${entry.event}` === event)?.success)
  })
  const sdk = createMiniProgramSdk(() => ({
    getLaunchOptionsSync: () => ({ query: { __mpt: 'test-launch', __mpa: catalog.envelope.appId } }), extBridge,
  }))
  await expect(sdk.auth.authorize({ scope: ['openid', 'profile'] })).resolves.toMatchObject({
    codeVerifier: 'fixture_verifier', grantedScopes: ['openid', 'profile'], expiresIn: 60,
  })
  expect(extBridge.mock.calls[1][0]).toMatchObject({ event: 'MPAuth.authorize', data: { scopes: ['openid', 'profile'] } })
})

it('forwards Store settings without recasing the payload object', async () => {
  const hello = catalog.modules[0].events.find(event => event.event === '__hello')!.success
  const extBridge = vi.fn<NonNullable<WxBridge['extBridge']>>(({ event, success }) => {
    success(event === 'MPAuth.__hello' ? hello : {})
  })
  const sdk = createMiniProgramSdk(() => ({ getLaunchOptionsSync: () => ({ query: { __mpa: catalog.envelope.appId, __mpt: 'test-store' } }), extBridge }))
  const stored = { enabledFlag: true, nestedArray: [{ traceId: 'test' }] }
  await sdk.store.set('preferences', stored, { ttlSecs: 60 })
  expect(extBridge.mock.calls[1][0]).toMatchObject({ event: 'MPStore.set', data: { key: 'preferences', ttl_secs: 60 } })
  expect(extBridge.mock.calls[1][0].data.value).toBe(stored)
})

it('scopes public IM send and history to the opened session and forwards typed attachment fields', async () => {
  const im = catalog.modules.find(module => module.module === 'MPIM')!.events
  const hello = im.find(event => event.event === '__hello')!.success
  const extBridge = vi.fn<NonNullable<WxBridge['extBridge']>>(({ event, success }) => {
    success(event === 'MPAuth.__hello' ? { ...hello, capabilities: ['im'] }
      : im.find(entry => `MPIM.${entry.event}` === event)?.success)
  })
  const sdk = createMiniProgramSdk(() => ({ getLaunchOptionsSync: () => ({ query: { __mpa: catalog.envelope.appId, __mpt: 'test-im' } }), extBridge }))
  const session = await sdk.im.open({ type: 'support' })
  expect(sdk.canIUse('im.open')).toBe(true)
  const sent = await session.send({ text: 'Hello', fileId: 'mp_file_fixture' })
  expect(sent).toMatchObject({ messageId: 'message_fixture' })
  const sendCall = extBridge.mock.calls[2][0]
  expect(sendCall.event).toBe('MPIM.send')
  expect(sendCall.data).toMatchObject({
    session_id: session.sessionId, client_message_id: expect.stringMatching(/^[\da-f]{8}-[\da-f]{4}-7/),
    content: { text: 'Hello', file_id: 'mp_file_fixture' },
  })
  await expect(session.history()).resolves.toMatchObject({
    hasMore: false, items: [{ messageId: 'message_fixture', sessionId: session.sessionId }],
  })
})

it('uses a host-issued session ID for group conversations', async () => {
  const im = catalog.modules.find(module => module.module === 'MPIM')!.events
  const hello = im.find(event => event.event === '__hello')!.success
  const extBridge = vi.fn<NonNullable<WxBridge['extBridge']>>(({ event, success }) => {
    if (event === 'MPAuth.__hello') success({ ...hello, capabilities: ['im'] })
    else success(im.find(entry => `MPIM.${entry.event}` === event)?.success)
  })
  const sdk = createMiniProgramSdk(() => ({ getLaunchOptionsSync: () => ({ query: { __mpa: catalog.envelope.appId, __mpt: 'group-launch' } }), extBridge }))
  const session = await sdk.im.group.open('group_fixture')
  expect(session.sessionId).toBe('mp_ses_group_fixture')
  await session.send({ text: 'hello group' }, { clientMessageId: 'supplied-id' })
  expect(extBridge.mock.calls[1][0]).toMatchObject({ event: 'MPIM.groupOpen', data: { group_id: 'group_fixture' } })
  expect(extBridge.mock.calls[2][0]).toMatchObject({ event: 'MPIM.send', data: {
    session_id: 'mp_ses_group_fixture', client_message_id: 'supplied-id',
  } })
})

it('binds native P2P requests to the connection while keeping Web P2P unavailable', async () => {
  const p2p = catalog.modules.find(module => module.module === 'MPP2P')!.events
  const base = p2p.find(event => event.event === '__hello')!.success
  function fixture(platform: string) {
    const extBridge = vi.fn<NonNullable<WxBridge['extBridge']>>(({ event, success }) => {
      success(event === 'MPAuth.__hello' ? { ...base, platform, capabilities: ['p2p'] }
        : p2p.find(entry => `MPP2P.${entry.event}` === event)?.success)
    })
    const sdk = createMiniProgramSdk(() => ({
      getLaunchOptionsSync: () => ({ query: { __mpa: catalog.envelope.appId, __mpt: 'test-p2p' } }), extBridge,
    }))
    return { sdk, extBridge }
  }
  const web = fixture('web')
  await expect(web.sdk.p2p.connect('peer_fixture')).rejects.toMatchObject({ code: 9012 })
  expect(web.extBridge).toHaveBeenCalledTimes(1)
  expect(web.sdk.canIUse('p2p')).toBe(false)

  const native = fixture('android')
  const conn = await native.sdk.p2p.connect('peer_fixture')
  expect(conn).toMatchObject({ connId: 'connection_fixture', encryption: 'e2ee' })
  const data = { appData: { filePath: 'user-value' } }
  await expect(conn.send(data)).resolves.toEqual({ delivery: 'sent' })
  await conn.send({ filePath: 'difile://tmp/transfer.dat' })
  await conn.close()
  expect(native.extBridge.mock.calls.slice(2).map(([call]) => [call.event, { ...call.data, __mp: undefined }])).toEqual([
    ['MPP2P.send', { conn_id: conn.connId, payload: data, __mp: undefined }],
    ['MPP2P.send', { conn_id: conn.connId, file_path: 'difile://tmp/transfer.dat', __mp: undefined }],
    ['MPP2P.disconnect', { peer_id: 'peer_fixture', __mp: undefined }],
  ])
})

it('queues an analytics event without waiting for the bridge and exposes explicit flush', async () => {
  const extBridge = vi.fn<NonNullable<WxBridge['extBridge']>>(({ event, success }) => {
    const entry = catalog.modules.flatMap(module => module.events).find(entry => `${entry.module}.${entry.event}` === event)
    success(entry?.success)
  })
  const sdk = createMiniProgramSdk(() => ({
    getLaunchOptionsSync: () => ({ query: { __mpa: catalog.envelope.appId, __mpt: 'test-track' } }), extBridge,
  }))
  const props = { playerMode: 'expanded' }
  expect(sdk.track('media.play', props, { scene: 1001 })).toBeUndefined()
  await expect(sdk.track.flush()).resolves.toEqual({ sent: 1 })
  expect(extBridge.mock.calls[1][0]).toMatchObject({ event: 'MPUpdate.track', data: { events: [
    { type: 'media.play', props, scene: 1001, ts: expect.any(Number) },
  ] } })
  expect(extBridge.mock.calls[2][0].event).toBe('MPUpdate.flush')
})
