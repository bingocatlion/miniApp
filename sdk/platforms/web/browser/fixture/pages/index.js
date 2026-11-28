Page({
  data: { status: 'Waiting for launch options' },
  onLoad(options) {
    const launch = wx.getLaunchOptionsSync()
    const receipt = launch.query.__mpt
    const matches = typeof receipt === 'string' && receipt.startsWith('mplt_') &&
      receipt === options.__mpt && launch.query.mode === 'contract'
    this.setData({ status: matches ? 'Launch ticket received' : 'Launch ticket missing' })
  },
})
