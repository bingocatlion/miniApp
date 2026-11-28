import { expect, it, vi } from 'vitest'
import type { WxBridge } from '../src/bridge.js'
import { createMiniProgramSdk } from '../src/sdk.js'
import { installWxCompat } from '../src/wx-compat.js'

it('delegates every ordinary wx method exactly once with its original arguments and no MPAuth call', async () => {
  const names = ['login', 'checkSession', 'getUserInfo', 'getUserProfile', 'authorize', 'getSetting', 'openSetting'] as const
  const methods = Object.fromEntries(names.map(name => [name, vi.fn(function (this: unknown, options: { success?: (value: object) => void }) {
    const result = { method: name, receiver: this }
    if (options.success) options.success(result)
    else return Promise.resolve(result)
  })]))
  const host = { ...methods, request: vi.fn(), getLaunchOptionsSync: () => ({ query: {} }), extBridge: vi.fn() }
  const sdk = createMiniProgramSdk(() => host)
  installWxCompat(host, sdk)
  installWxCompat(host, sdk)

  for (const name of names) {
    const options = { scope: 'scope.mp.profile' }
    if (name === 'login') {
      await new Promise<void>(resolve => {
        const callbacks = { ...options, success: vi.fn(value => {
          expect(value).toEqual({ method: name, receiver: host })
          resolve()
        }) }
        expect(host.login(callbacks)).toBeUndefined()
        expect(methods.login).not.toHaveBeenCalled()
      })
    } else {
      await expect(host[name](options)).resolves.toEqual({ method: name, receiver: host })
      expect(methods[name].mock.calls[0][0]).toBe(options)
    }
    expect(methods[name]).toHaveBeenCalledOnce()
  }
  expect(host.extBridge).not.toHaveBeenCalled()
})

it('keeps device permission calls native and maps approved wx methods and errors through the SDK', async () => {
  const extBridge = vi.fn<NonNullable<WxBridge['extBridge']>>(({ event, data, success, fail }) => {
    if (event === 'MPAuth.__hello') success({ bridge_version: 1, min_bridge_version: 1, sdk_version: '0.1.0', platform: 'web', modules: ['MPAuth'] })
    if (event === 'MPAuth.login') success({ code: 'example-code', code_verifier: 'paired-verifier' })
    if (event === 'MPAuth.getSession') success({ account_state: 'authenticated', scopes: ['openid', 'profile'] })
    if (event === 'MPAuth.getUserInfo') success({ openid: 'example-user', nickname: 'Example', locale: 'zh-CN' })
    if (event === 'MPAuth.openAuthorizations') success({ changed: true })
    if (event === 'MPAuth.authorize') {
      if ((data.scopes as string[])[0] === 'profile') success({})
      else fail({ code: 3412, errMsg: 'MPAuth.authorize:fail invalid scope', error_key: 'error.oauth.invalid_scope', request_id: 'request-fixture' })
    }
  })
  const originalAuthorize = vi.fn(async (_options: unknown) => ({ errMsg: 'authorize:ok', native: true }))
  const originalGetSetting = vi.fn((options: { success?: (value: object) => void }) => {
    options.success?.({ authSetting: { 'scope.camera': false }, subscriptionsSetting: {} })
  })
  const host = {
    getLaunchOptionsSync: () => ({ query: { __mpa: 'test-app', __mpt: 'test-ticket' } }), extBridge,
    authorize: originalAuthorize, getSetting: originalGetSetting, request: vi.fn(),
  }
  const originalRequest = host.request
  installWxCompat(host, createMiniProgramSdk(() => host))
  const wx = host as typeof host & Record<string, (options?: unknown) => unknown>
  const deviceScope = { scope: 'scope.camera' }
  await expect(wx.authorize(deviceScope)).resolves.toMatchObject({ native: true })
  expect(originalAuthorize.mock.calls[0][0]).toBe(deviceScope)
  expect(extBridge).not.toHaveBeenCalled()
  expect(wx.request).toBe(originalRequest)

  await expect(wx.login()).resolves.toEqual({ code: 'example-code', codeVerifier: 'paired-verifier', errMsg: 'login:ok' })
  await expect(wx.checkSession()).resolves.toEqual({ errMsg: 'checkSession:ok' })
  for (const name of ['getUserInfo', 'getUserProfile']) {
    await expect(wx[name]()).resolves.toMatchObject({ errMsg: `${name}:ok`, userInfo: { nickName: 'Example', language: 'zh-CN' }, signature: '' })
  }
  await expect(wx.authorize({ scope: 'scope.userInfo' })).resolves.toEqual({ errMsg: 'authorize:ok' })
  const authSetting = { 'scope.camera': false, 'scope.mp.openid': true, 'scope.mp.profile': true }
  await expect(wx.getSetting({})).resolves.toMatchObject({ errMsg: 'getSetting:ok', authSetting, subscriptionsSetting: {} })
  await expect(wx.openSetting()).resolves.toMatchObject({ errMsg: 'openSetting:ok', authSetting })
  expect(originalGetSetting).toHaveBeenCalledTimes(2)
  expect(originalAuthorize).toHaveBeenCalledOnce()
  expect(extBridge.mock.calls.filter(([call]) => call.event === 'MPAuth.__hello')).toHaveLength(1)
  await new Promise<void>(resolve => {
    const fail = vi.fn()
    expect(wx.authorize({ scope: 'scope.mp.not_granted', fail, complete(error: unknown) {
      expect(fail).toHaveBeenCalledExactlyOnceWith(error)
      expect(error).toMatchObject({ errCode: 3412, errMsg: 'authorize:fail invalid scope', requestId: 'request-fixture' })
      resolve()
    } })).toBeUndefined()
  })
})
