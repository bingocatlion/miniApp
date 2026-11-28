import { describe, expect, it, vi } from 'vitest'
import { createMiniProgramWebHost, type DiminaBridgeOptions, type LaunchApp, type LaunchContainer, type WebLaunchPlan } from '../src/index.js'

const appId = 'mp_app_canonical'
const ticket = 'test-launch-receipt'
const manifestUrl = `https://platform.example/v1/dist/apps/${appId}/manifest?mt=test-token&lang=zh-CN`
const assets = 'https://assets.example/package/'
const allowed: WebLaunchPlan = {
  allowed: true, app_id: appId, ticket, manifest_url: manifestUrl, entry_path: 'pages/home', reason: null, action: null,
}

/** Exposes the operations used by the Web host with dimina's query and destroy behavior. */
async function fixture() {
  const sdk = {
    bridgeInvoke: vi.fn(async () => '{"sub":"w_fixture"}'), bridgeSubscribe: vi.fn(), shutdown: vi.fn(async () => {}),
    prepareLaunch: vi.fn(async (_appId: string) => allowed), verifyLaunchTicket: vi.fn(), closeLaunchTicket: vi.fn(),
  }
  const fetchManifest = vi.fn<typeof fetch>(async () => Response.json({ code: 0, data: { appId, webBaseUrl: assets } }))
  const stored = new Map<string, string>()
  const removeItem = vi.fn((key: string) => { stored.delete(key) })
  let cache: LaunchApp | undefined
  let bridge: DiminaBridgeOptions
  const extensionSuccess = vi.fn()
  const openApp = vi.fn<LaunchContainer<LaunchApp>['openApp']>(async (options) => {
    if (cache) return cache
    const query = Object.fromEntries(new URLSearchParams(options.path.split('?')[1]))
    cache = {
      appId: options.appId, appInfo: { query }, _destroyed: false, _extSubscriptions: new Map(),
      _handleExtCall(event, args) {
        bridge.extModules!.MPUpdate!({ event, data: args?.data, success: extensionSuccess })
      },
    }
    bridge.apis!['MPUpdate.watch']!.call(cache, { data: { __mp: { ticket: query.__mpt } } })
    return cache
  })
  const destroyRootView = vi.fn(async (app: LaunchApp) => {
    for (const dispose of app._extSubscriptions.values()) dispose?.()
    app._extSubscriptions.clear()
    if (cache === app) cache = undefined
  })
  const createContainer = vi.fn((options: DiminaBridgeOptions & { urlSync?: boolean }) => {
    bridge = options
    return { openApp, application: { destroyRootView } }
  })
  const host = await createMiniProgramWebHost({
    loadWasm: async () => ({ default: async () => {}, MpSdk: { create: async () => sdk } }),
    createContainer, containerOptions: {}, config: {}, ports: {}, fetchManifest,
    manifestStorage: { removeItem, getItem: (key: string) => stored.get(key) ?? null, setItem: (key: string, value: string) => { stored.set(key, value) } },
  })
  return { ...host, sdk, openApp, destroyRootView, fetchManifest, removeItem, createContainer, extensionSuccess }
}

describe('Web mini-program launch', () => {
  it('loads the manifest then starts the canonical app with a ticket visible to the first bridge call', async () => {
    const host = await fixture()
    const app = await host.startMiniProgram('alias', 'pages/profile?mode=compact&__mpt=old&__mpa=old')
    expect(host.sdk.prepareLaunch).toHaveBeenCalledWith('alias')
    expect(host.fetchManifest).toHaveBeenCalledWith(manifestUrl, {
      cache: 'no-store', credentials: 'omit', redirect: 'error', referrerPolicy: 'no-referrer',
    })
    expect(host.fetchManifest).toHaveBeenCalledBefore(host.openApp)
    expect(host.openApp).toHaveBeenCalledWith({
      appId, path: `pages/profile?mode=compact&__mpt=${ticket}&__mpa=${appId}`, resourceBaseUrl: assets, destroy: true,
    })
    expect(host.createContainer).toHaveBeenCalledWith(expect.objectContaining({ urlSync: false }))
    expect(app.appInfo.query?.__mpt).toBe(ticket)
    expect(app.appInfo.query?.__mpa).toBe(appId)
    await vi.waitFor(() => expect(host.extensionSuccess).toHaveBeenCalledWith({ sub: 'w_fixture' }))
  })

  it.each(['keep', 'uninstall'])('rejects a delisted app with action %s and skips dimina', async action => {
    const host = await fixture()
    host.sdk.prepareLaunch.mockResolvedValueOnce({ ...allowed, allowed: false, reason: 'delisted', action, ticket: null })
    await expect(host.startMiniProgram(appId)).rejects.toMatchObject({
      name: 'LaunchRefused', code: 9018, error_key: 'sdk.launch_refused', details: { reason: 'delisted', action },
    })
    expect(host.fetchManifest).not.toHaveBeenCalled()
    expect(host.openApp).not.toHaveBeenCalled()
    expect(host.sdk.bridgeInvoke).not.toHaveBeenCalled()
    expect(host.sdk.bridgeSubscribe).not.toHaveBeenCalled()
    expect(host.removeItem.mock.calls).toEqual(action === 'uninstall' ? [[`dimina:manifest:${appId}`]] : [])
  })

  it('revokes the ticket and never opens dimina if the manifest belongs to a different app', async () => {
    const host = await fixture()
    host.fetchManifest.mockResolvedValueOnce(Response.json({ code: 0, data: { appId: 'other', webBaseUrl: assets } }))
    await expect(host.startMiniProgram(appId)).rejects.toMatchObject({ code: 9001 })
    expect(host.sdk.closeLaunchTicket).toHaveBeenCalledWith(ticket, appId)
    expect(host.openApp).not.toHaveBeenCalled()
  })

  it('uses only a previously verified Web resource base for an offline plan', async () => {
    const host = await fixture()
    await host.startMiniProgram('alias')
    host.sdk.prepareLaunch.mockResolvedValueOnce(Object.assign({ ...allowed, ticket: 'local-ticket' }, { from_cache: true }))
    host.fetchManifest.mockRejectedValueOnce(new Error('network unavailable'))
    const app = await host.startMiniProgram('alias')
    expect(app.appInfo.query?.__mpt).toBe('local-ticket')
    expect(host.fetchManifest).toHaveBeenCalledOnce()
    expect(host.openApp).toHaveBeenLastCalledWith(expect.objectContaining({ resourceBaseUrl: assets }))

    host.sdk.prepareLaunch.mockResolvedValueOnce(Object.assign({ ...allowed, ticket: 'foreign-local-ticket', manifest_url: manifestUrl.replace('platform.example', 'other.example') }, { from_cache: true }))
    await expect(host.startMiniProgram('alias')).rejects.toMatchObject({ code: 9001 })
    expect(host.sdk.closeLaunchTicket).toHaveBeenLastCalledWith('foreign-local-ticket', appId)
    expect(host.openApp).toHaveBeenCalledTimes(2)
  })

  it('destroys the prior dimina view before adding a new ticket for the same app', async () => {
    const host = await fixture()
    const old = await host.startMiniProgram(appId)
    const replacement = 'replacement-ticket'
    host.sdk.prepareLaunch.mockResolvedValueOnce({ ...allowed, ticket: replacement })
    const newApp = await host.startMiniProgram(appId)
    expect(host.destroyRootView).toHaveBeenCalledWith(old)
    expect(host.sdk.closeLaunchTicket).toHaveBeenCalledExactlyOnceWith(ticket, appId)
    expect(newApp.appInfo.query?.__mpt).toBe(replacement)
    await host.destroyRootView(newApp)
    expect(host.sdk.closeLaunchTicket).toHaveBeenLastCalledWith(replacement, appId)
  })
})
