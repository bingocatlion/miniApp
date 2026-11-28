Page({
  data: { connected: false },
  onLoad(options) {
    const ticket = wx.getLaunchOptionsSync().query.__mpt
    this.setData({ connected: typeof ticket === 'string' && ticket === options.__mpt && ticket.startsWith('mplt_') })
  },
})
