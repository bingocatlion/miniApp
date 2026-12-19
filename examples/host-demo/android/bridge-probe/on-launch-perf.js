// Runs only in the BR-06 test package's real Dimina service worker.
function runBridgePerf(launch) {
  const ticket = launch.query.__mpt
  const appId = '__LAUNCH_FIXTURE_APP__'
  const attempts = 1032
  const timestamp = Date.now().toString(16).padStart(12, '0')
  let succeeded = 0

  function finish(failed) {
    wx.showModal({
      title: 'BR-06',
      content: 'MP_BR06:' + JSON.stringify({ succeeded, failed }),
      showCancel: false
    })
  }

  function handshake() {
    const suffix = succeeded.toString(16).padStart(12, '0')
    const rid = timestamp.slice(0, 8) + '-' + timestamp.slice(8) + '-7000-8000-' + suffix
    wx.extBridge({
      module: 'MPAuth',
      event: 'MPAuth.__hello',
      data: { __mp: { v: 1, appId, ticket, rid } },
      success(value) {
        if (value.bridge_version !== 1 || value.platform !== 'android') {
          finish(true)
          return
        }
        succeeded += 1
        if (succeeded === attempts) finish(false)
        else handshake()
      },
      fail() { finish(true) }
    })
  }

  if (typeof ticket !== 'string' || !ticket) finish(true)
  else handshake()
}
