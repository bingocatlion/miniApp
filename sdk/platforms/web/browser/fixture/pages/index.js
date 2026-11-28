Page({
  data: { status: 'Waiting for launch options', handshake: '', release: '' },
  onLoad(options) {
    const launch = wx.getLaunchOptionsSync()
    const receipt = launch.query.__mpt
    const matches = typeof receipt === 'string' && receipt.startsWith('mplt_') &&
      receipt === options.__mpt && launch.query.mode === 'contract'
    this.setData({ status: matches ? 'Launch ticket received' : 'Launch ticket missing' })
    const envelope = { v: 1, appId: 'mp_app_01K99YKXYVF3ER0CQ2VP4SH0ZZ', ticket: receipt }
    wx.extBridge({
      module: 'MPAuth', event: 'MPAuth.__hello',
      data: { __mp: { ...envelope, rid: '0193fc00-0000-7000-8000-000000000001' } },
      success: result => {
        const valid = result.bridge_version === 1 && result.min_bridge_version === 1 &&
          result.platform === 'web' && result.modules.includes('MPAuth') &&
          result.modules.includes('MPUpdate') && !result.modules.includes('MPP2P') &&
          /^(?:dev|[0-9a-f]{12})-[0-9a-f]{8}$/.test(result.contract_release_id)
        this.setData({ handshake: valid ? 'Web bridge handshake confirmed' : 'Invalid bridge handshake' })
      },
      fail: () => this.setData({ handshake: 'Bridge handshake rejected' }),
    })
    wx.extBridge({
      module: 'MPUpdate', event: 'MPUpdate.getLaunchInfo',
      data: { __mp: { ...envelope, rid: '0193fc00-0000-7000-8000-000000000002' } },
      success: result => {
        const valid = result.version_code === 7 && result.version_name === '7.0.0' &&
          result.scene === 1001 && result.from_cache === false
        this.setData({ release: valid ? 'Launch release confirmed' : 'Invalid launch release' })
      },
      fail: () => this.setData({ release: 'Launch release query rejected' }),
    })
  },
})
