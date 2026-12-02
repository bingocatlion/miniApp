/** Exercises the iOS bridge with an explicit one-shot envelope. */
function callHost(request, success, fail) {
  const data = { request }
  Object.defineProperty(data, 'isSustain', { value: false })
  wx.extBridge({ module: 'MPAuth', event: 'MPAuth.__hello', data, success, fail })
}

Page({
  data: { connected: false, bridgeReady: false, ticketRejected: false, caseRejected: false },
  onLoad(options) {
    const query = wx.getLaunchOptionsSync().query
    const ticket = query.__mpt
    const connected = typeof ticket === 'string' && ticket === options.__mpt && ticket.startsWith('mplt_')
    this.setData({ connected })
    if (connected && query.__mpTransport === 'dimina-ios') this.verifyHostBridge(query)
  },

  /** Shows results produced by the native SDK and carried back by Dimina. */
  verifyHostBridge(query) {
    const metadata = { v: 1, appId: query.__mpa, ticket: query.__mpt }
    const goodId = '019b0a00-0000-7000-8000-000000000041'
    const wrongId = '019b0a00-0000-7000-8000-000000000042'
    const caseId = '019b0a00-0000-7000-8000-000000000043'
    callHost({ __mp: { ...metadata, rid: goodId } },
      result => this.setData({ bridgeReady: result.bridge_version === 1 && result.platform === 'ios' }),
      () => {})
    callHost({ __mp: { ...metadata, appId: 'different-container', rid: wrongId } },
      () => {}, error => this.setData({ ticketRejected: error.code === 1302
        && error.request_id === wrongId && error.details.reason === 'ticket_mismatch' }))
    callHost({ __mp: { ...metadata, rid: caseId }, wrongCase: true },
      () => {}, error => this.setData({ caseRejected: error.code === 1001
        && error.request_id === caseId && error.details.reason === 'parameter_case' }))
  },
})
