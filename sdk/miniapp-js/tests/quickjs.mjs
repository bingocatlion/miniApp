import mp, { MpError, MpErrorCode, fromWire, toWire } from '../dist/index.mjs'
import '../dist/wx-compat.mjs'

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
globalThis.wx = {
  getLaunchOptionsSync: () => ({ query: { __mpt: ticket } }),
  getAccountInfoSync: () => ({ miniProgram: { appId } }),
  extBridge({ event, data, success }) {
    const frame = data.__mp
    if (frame.appId !== appId || frame.ticket !== ticket || frame.rid[14] !== '7') {
      throw new Error('Invalid QuickJS bridge envelope')
    }
    if (event === 'MPAuth.__hello') {
      success({ bridge_version: 1, min_bridge_version: 1, sdk_version: '0.1.0',
        platform: 'desktop', modules: ['MPAuth', 'MPStore'], capabilities: ['store'] })
    } else if (event === 'MPStore.get' && data.key === 'theme') {
      success({ value: { darkMode: true } })
    } else {
      throw new Error('Unexpected QuickJS bridge event')
    }
  },
}
const env = await mp.ready()
if (!env.available || !mp.canIUse('store.get') || (await mp.store.get('theme')).darkMode !== true) {
  throw new Error('QuickJS could not invoke the mini-program SDK')
}
console.log('QuickJS verified public launch discovery, Store forwarding, bridge fields and errors')
