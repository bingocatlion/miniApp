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
    } else if (connected && platform === 'ios' && query.__mpBridgeStreamFixture === '1') {
      void this.verifyIOSStreams(query)
    } else if (connected && (platform === 'ios' || platform === 'android')) {
      this.verifyHostBridge(query, platform)
    }
  },

  /** Checks callback scope and logical watch IDs in the actual iOS worker. */
  async verifyIOSStreams(query) {
    const key = 'f7-ios-previous-stream'
    let request = 200
    const invoke = (event, fields = {}) => new Promise((resolve, reject) => {
      const rid = `019b0a00-0000-7000-8000-${String(request++).padStart(12, '0')}`
      callHost('ios', 'MPAuth', event, { ...fields, __mp: { v: 1, appId: query.__mpa, ticket: query.__mpt, rid } }, resolve, reject)
    })
    const result = streamResult => this.setData({ streamResult })
    const scope = query.__mpStream
    if (typeof scope !== 'string') return result('iOS 订阅缺少启动路由')

    try {
      const previous = wx.getStorageSync(key)
      if (previous === scope) return result('iOS 订阅重复使用启动路由')
      wx.setStorageSync(key, scope)

      const first = (await invoke('watch')).sub
      const second = (await invoke('watch')).sub
      if (!first || !second || first === second) return result('iOS 订阅 ID 无效')
      let stray = false
      const listen = (event, callBack) => wx.extOnBridge({ module: 'MPAuth', event, callBack })
      listen('onEvent', () => { stray = true })
      listen(`onEvent_${previous || '00000000-0000-4000-8000-000000000000'}`, () => { stray = true })
      const packets = new Map()
      listen(`onEvent_${scope}`, packet => { packets.set(packet.sub, packet) })
      const deadline = Date.now() + 5000
      while (packets.size < 2 && Date.now() < deadline) {
        await new Promise(resolve => setTimeout(resolve, 25))
      }
      for (const sub of [first, second]) {
        const packet = packets.get(sub)
        if (packet?.type !== 'event' || packet.seq !== 1 || typeof packet.payload?.account_state !== 'string') {
          return result('iOS 订阅初始事件无效')
        }
        await invoke('unwatch', { sub })
      }
      if (stray || packets.size !== 2) return result('iOS 订阅路由隔离失败')
      result(previous ? 'iOS 重启订阅和旧路由隔离通过' : 'iOS 启动订阅通过')
    } catch (error) {
      result('iOS 订阅调用失败 ' + (error?.errCode ?? 'unknown'))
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
