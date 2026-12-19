// Runs only in the test package downloaded from the loopback manifest.
function runLaunchProbe() {
  const query = wx.getLaunchOptionsSync().query
  const ticket = query.__mpt
  function publish(callback, result) {
    wx.showModal({ title: 'BR-08',
      content: 'MP_LAUNCH:' + JSON.stringify({ callback, version: result.bridge_version,
        code: result.code, keys: Object.keys(query).sort() }),
      showCancel: false, confirmText: '继续' })
  }
  wx.extBridge({ module: 'MPAuth', event: 'MPAuth.__hello',
    data: { __mp: { v: 1, appId: '__LAUNCH_FIXTURE_APP__', ticket, rid: '019b0a00-0000-7000-8000-000000000041' } },
    success: value => publish('success', value),
    fail: value => publish('fail', value) })
}
