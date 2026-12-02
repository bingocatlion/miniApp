/** Exercises the iOS bridge with an explicit one-shot envelope. */
function callHost(module, event, request, success, fail) {
  const data = { request }
  Object.defineProperty(data, 'isSustain', { value: false })
  wx.extBridge({ module, event: `${module}.${event}`, data, success, fail })
}

Page({
  data: { connected: false, bridgeReady: false, ticketRejected: false, caseRejected: false, publishedVersion: null, startupReported: false },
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
    callHost('MPAuth', '__hello', { __mp: { ...metadata, rid: goodId } },
      result => {
        const bridgeReady = result.bridge_version === 1 && result.platform === 'ios'
        this.setData({ bridgeReady })
        if (bridgeReady && query.__mpStartup === 'telemetry') void this.reportStartup(metadata)
      },
      () => {})
    callHost('MPAuth', '__hello', { __mp: { ...metadata, appId: 'different-container', rid: wrongId } },
      () => {}, error => this.setData({ ticketRejected: error.code === 1302
        && error.request_id === wrongId && error.details.reason === 'ticket_mismatch' }))
    callHost('MPAuth', '__hello', { __mp: { ...metadata, rid: caseId }, wrongCase: true },
      () => {}, error => this.setData({ caseRejected: error.code === 1001
        && error.request_id === caseId && error.details.reason === 'parameter_case' }))
  },

  /** Reports one launch from the released page and displays the real native acknowledgement. */
  async reportStartup(metadata) {
    let request = 51
    const invoke = (event, fields = {}) => new Promise((resolve, reject) => {
      const rid = `019b0a00-0000-7000-8000-${String(request++).padStart(12, '0')}`
      callHost('MPUpdate', event, { ...fields, __mp: { ...metadata, rid } }, resolve, reject)
    })
    try {
      const release = await invoke('getLaunchInfo')
      if (!Number.isSafeInteger(release.version_code) || release.from_cache !== false || release.scene !== 1001) return
      this.setData({ publishedVersion: release.version_code })
      const queued = await invoke('track', { events: [{ type: 'launch', ts: Date.now() }] })
      if (queued.queued !== 1) return
      const result = await invoke('flush')
      this.setData({ startupReported: result.sent === 1 })
    } catch (_error) {
      this.setData({ startupReported: false })
    }
  },
})
