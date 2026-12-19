// Runs in the actual Dimina worker, using the admitted launch ticket and shared bridge envelope.
function runSubscriptionProbe(launch) {
  const module = 'MPAuth'
  const ticket = launch.query.__mpt
  const appId = '__LAUNCH_FIXTURE_APP__'
  let nextRequest = 0

  function report(content) {
    wx.showModal({ title: 'BR-03', content, showCancel: false, confirmText: '继续' })
  }

  function invoke(event, fields = {}) {
    const rid = '0193fc00-0000-7000-8000-' + (++nextRequest).toString(16).padStart(12, '0')
    return new Promise((success, fail) => wx.extBridge({
      module, event: module + '.' + event,
      data: { ...fields, __mp: { v: 1, appId, ticket, rid } }, success, fail
    }))
  }

  async function subscribe() {
    const first = (await invoke('watch')).sub
    const second = (await invoke('watch')).sub
    if (!first || !second || first === second) throw new Error('Expected two logical watches')
    const initial = new Set()
    wx.extOnBridge({ module, event: 'onEvent', callBack: async packet => {
      try {
        if (packet.type === 'end') {
          report(packet.sub === second ? 'MP_BR03_END' : 'MP_BR03_WRONG_END')
          return
        }
        if (packet.type !== 'event' || packet.seq !== 1 || packet.payload.kind !== 'auth_changed' ||
            packet.payload.account_state !== 'unbound' || (packet.sub !== first && packet.sub !== second)) {
          report('MP_BR03_BAD_PACKET')
          return
        }
        initial.add(packet.sub)
        if (initial.size === 2) {
          await invoke('unwatch', { sub: first })
          await invoke('unwatch', { sub: first })
          report('MP_BR03_READY')
        }
      } catch {
        report('MP_BR03_UNWATCH_FAILED')
      }
    } })
  }
  subscribe().catch(() => report('MP_BR03_WATCH_FAILED'))
}
