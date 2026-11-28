import { MpError, MpErrorCode, fromWire, toWire } from '../dist/index.mjs'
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
console.log('QuickJS imported both ES2017 modules and verified bridge fields and errors')
