import mp, { MpError, MpErrorCode, fromWire, toWire } from '../dist/index.mjs'

const payload = { userValue: 1 }
const encoded = toWire('MPStore.set', { ttlSecs: 5, value: payload })
const decoded = fromWire('MPRequest.request', { headers: { accept: 'text/plain' }, status_code: 200 })
if (encoded.ttl_secs !== 5 || encoded.value !== payload || decoded.statusCode !== 200 || decoded.header.accept !== 'text/plain') {
  throw new Error('Mini-program SDK modules failed the QuickJS smoke test')
}
const cancelled = MpError.from({ errCode: MpErrorCode.Cancelled, errMsg: 'MPAuth.authorize:fail cancel' })
if (!(cancelled instanceof Error) || !cancelled.isCancel || cancelled.code !== cancelled.errCode) {
  throw new Error('Mini-program SDK error failed the QuickJS smoke test')
}

const appId = 'mp_app_01K99YKXYVF3ER0CQ2VP4SH0ZZ'
const ticket = 'quickjs-fixture'
let hellos = 0
globalThis.wx = {
  getLaunchOptionsSync: () => ({ query: { __mpt: ticket } }),
  getAccountInfoSync: () => ({ miniProgram: { appId } }),
  extBridge({ event, data, success, fail }) {
    const frame = data.__mp
    if (frame.appId !== appId || frame.ticket !== ticket || frame.rid[14] !== '7') {
      throw new Error('Invalid QuickJS bridge envelope')
    }
    if (event === 'MPAuth.__hello') {
      hellos++
      success({ bridge_version: 1, min_bridge_version: 1, sdk_version: '0.1.0',
        platform: 'desktop', modules: ['MPAuth', 'MPStore'], capabilities: ['store'] })
    } else if (event === 'MPStore.get' && data.key === 'theme') {
      success({ value: { darkMode: true } })
    } else if (event === 'MPAuth.login') {
      fail({ code: 9012, errMsg: 'MPAuth.login:fail surface disabled', error_key: 'sdk.surface_disabled', request_id: frame.rid })
    } else {
      throw new Error('Unexpected QuickJS bridge event')
    }
  },
}
const env = await mp.ready()
const { file } = await import('../dist/file.mjs')
if (file !== mp.file) throw new Error('Module subpath did not share the public file facade')
if (!env.available || !mp.canIUse('store.get') || (await mp.store.get('theme')).darkMode !== true) {
  throw new Error('QuickJS could not invoke the mini-program SDK')
}
await import('../dist/wx-compat.mjs')
await new Promise((resolve, reject) => {
  wx.login({ fail(error) {
    if (!(error instanceof MpError) || error.errMsg !== 'login:fail surface disabled' || error.errorKey !== 'sdk.surface_disabled'
      || !error.requestId || hellos !== 1) reject(new Error('wx-compat did not share the SDK or the platform error contract'))
    else resolve()
  } })
})
console.log('QuickJS verified public discovery, Store forwarding and the shared wx-compat SDK')
