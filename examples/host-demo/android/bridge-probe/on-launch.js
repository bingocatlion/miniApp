// Runs only inside the two generated test packages' service workers.
function runBridgeProbe(launch) {
  const { claim_app_id, __mpt, request_id } = launch.query
  function publish(callback, reply) {
    const fields = callback === 'success'
      ? { bridge_version: reply.bridge_version, platform: reply.platform }
      : { errCode: reply.errCode, code: reply.code, error_key: reply.error_key,
          request_id: reply.request_id, reason: reply.details?.reason, retryable: reply.retryable }
    wx.showModal({ title: 'BD-03', content: 'MP_BD03:' + JSON.stringify({ callback, ...fields }),
      showCancel: false, confirmText: '继续' })
  }
  wx.extBridge({ module: 'MPAuth', event: 'MPAuth.__hello',
    data: { __mp: { v: 1, appId: claim_app_id, ticket: __mpt, rid: request_id } },
    success: value => publish('success', value),
    fail: value => publish('fail', value) })
}
