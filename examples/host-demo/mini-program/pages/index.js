/** Exercises either native bridge through its one-shot request shape. */
function callHost(platform, module, event, request, success, fail) {
  const data = platform === 'ios' ? { request } : request
  if (platform === 'ios') Object.defineProperty(data, 'isSustain', { value: false })
  wx.extBridge({ module, event: `${module}.${event}`, data, success, fail })
}

Page({
  data: { connected: false, bridgeReady: false, bridgePlatform: '', ticketRejected: false, caseRejected: false, publishedVersion: null, startupReported: false, perfCallbacksPassed: false },
  onLoad(options) {
    const query = wx.getLaunchOptionsSync().query
    const ticket = query.__mpt
    const connected = typeof ticket === 'string' && ticket === options.__mpt && ticket.startsWith('mplt_')
    this.setData({ connected })
    const transports = { 'dimina-ios': 'ios', 'dimina-android': 'android' }
    const platform = transports[query.__mpTransport]
    if (connected && platform === 'ios' && query.__mpBridgePerf === 'hello') {
      void this.measureHostBridge(query)
    } else if (connected && (platform === 'ios' || platform === 'android')) {
      this.verifyHostBridge(query, platform)
    }
  },

  /** Sends the BR-06 warmup and samples serially to the real native handler. */
  async measureHostBridge(query) {
    const metadata = { v: 1, appId: query.__mpa, ticket: query.__mpt }
    try {
      for (let index = 0; index < 1032; index++) {
        const rid = `019b0a00-0000-7000-8000-${String(1000 + index).padStart(12, '0')}`
        const result = await new Promise((resolve, reject) => {
          callHost('ios', 'MPAuth', '__hello', { __mp: { ...metadata, rid } }, resolve, reject)
        })
        if (result.bridge_version !== 1 || result.platform !== 'ios') return
      }
      this.setData({ perfCallbacksPassed: true })
    } catch (_error) {
      this.setData({ perfCallbacksPassed: false })
    }
  },

  /** Shows results produced by the native SDK and carried back by Dimina. */
  verifyHostBridge(query, platform) {
    const metadata = { v: 1, appId: query.__mpa, ticket: query.__mpt }
    const goodId = '019b0a00-0000-7000-8000-000000000041'
    const wrongId = '019b0a00-0000-7000-8000-000000000042'
    const caseId = '019b0a00-0000-7000-8000-000000000043'
    callHost(platform, 'MPAuth', '__hello', { __mp: { ...metadata, rid: goodId } },
      result => {
        const bridgeReady = result.bridge_version === 1 && result.platform === platform
        this.setData({ bridgeReady, bridgePlatform: platform === 'ios' ? 'iOS' : 'Android' })
        if (bridgeReady && (platform === 'android' || query.__mpStartup === 'telemetry')) {
          void this.reportStartup(metadata, platform)
        }
      },
      () => {})
    callHost(platform, 'MPAuth', '__hello', { __mp: { ...metadata, appId: 'different-container', rid: wrongId } },
      () => {}, error => this.setData({ ticketRejected: error.code === 1302
        && error.request_id === wrongId && error.details.reason === 'ticket_mismatch' }))
    callHost(platform, 'MPAuth', '__hello', { __mp: { ...metadata, rid: caseId }, wrongCase: true },
      () => {}, error => this.setData({ caseRejected: error.code === 1001
        && error.request_id === caseId && error.details.reason === 'parameter_case' }))
  },

  /** Reports one launch from the released page and displays the real native acknowledgement. */
  async reportStartup(metadata, platform) {
    let request = 51
    const invoke = (event, fields = {}) => new Promise((resolve, reject) => {
      const rid = `019b0a00-0000-7000-8000-${String(request++).padStart(12, '0')}`
      callHost(platform, 'MPUpdate', event, { ...fields, __mp: { ...metadata, rid } }, resolve, reject)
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
