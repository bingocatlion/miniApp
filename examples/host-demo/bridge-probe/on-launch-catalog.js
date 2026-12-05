// Validates the shared catalog through the published native worker and host bridge.
function runCatalogProbe(launch) {
  const catalog = __BRIDGE_FIXTURE_CATALOG__
  const ticket = launch.query.__mpt
  const ios = launch.query.__mpTransport === 'dimina-ios'
  const platform = ios ? 'ios' : 'android'
  const base = { ...catalog.envelope, appId: '__LAUNCH_FIXTURE_APP__', ticket }
  const modules = catalog.modules.map(({ module }) => module)
  const capabilities = ['file', 'media', 'store', 'request', 'im', 'p2p', 'animation']
  const active = new Map()
  const initial = new Set()
  const ended = new Set()
  const earlyAuth = []
  let checked = 0
  let current = 'MPAuth.watch'
  let failed = false
  let imDenied = false

  function report(content) {
    wx.showModal({ title: `${platform} bridge catalog`, content, showCancel: false, confirmText: '继续',
      success: () => {
        if (!ios) return
        const next = content.startsWith('MP_CATALOG_READY:') ? 'ready'
          : content === 'MP_CATALOG_IM_DENIED' ? 'denied'
          : content.startsWith('MP_CATALOG_END:') ? 'end' : null
        if (next) void invoke('MPBridgeCatalog', next).then(reply => {
          if (!reply.success) fail(`native:${next}`)
          else if (next === 'end') report('MP_CATALOG_NATIVE_OK')
        })
      },
    })
  }

  function fail(event) {
    if (failed) return
    failed = true
    report('MP_CATALOG_FAIL:' + event)
  }

  function canonical(value) {
    if (Array.isArray(value)) return value.map(canonical)
    if (!value || typeof value !== 'object') return value
    return Object.fromEntries(Object.keys(value).sort().map(key => [key, canonical(value[key])]))
  }

  function equals(actual, expected) {
    return JSON.stringify(canonical(actual)) === JSON.stringify(canonical(expected))
  }

  function failure(name, qualified) {
    const result = catalog.failures.find(entry => entry.name === name).result
    return { ...result, errMsg: qualified + result.errMsg.slice(result.errMsg.indexOf(':fail')) }
  }

  function invoke(module, event, request = {}, envelope = base) {
    return new Promise(resolve => {
      const input = { ...request, __mp: envelope }
      const data = ios ? { request: input } : input
      if (ios) Object.defineProperty(data, 'isSustain', { value: false })
      const qualified = `${module}.${event}`
      wx.extBridge({ module, event: qualified, data,
        success: value => {
          if (ios && value?.errMsg !== `${qualified}:ok`) return resolve({})
          if (ios && event !== '__hello') {
            const { errMsg, ...fields } = value
            value = fields
          }
          resolve({ success: value })
        },
        fail: value => resolve({ failure: value }),
      })
    })
  }

  // The auth stream is also the barrier between the worker and the real device binding.
  let bound
  const authenticated = new Promise(resolve => { bound = resolve })
  function listen(module, bootstrap) {
    const event = ios ? `onEvent_${launch.query.__mpStream}` : 'onEvent'
    wx.extOnBridge({ module, event, callBack: packet => receive(module, bootstrap, packet) })
  }

  function receive(module, bootstrap, packet) {
    if (failed) return
    if (packet.sub === bootstrap) {
      if (packet.type === 'event' && packet.payload.account_state === 'authenticated') bound()
      return
    }
    const watch = active.get(module)
    // Auth already has a physical callback when the catalog establishes the next watch.
    if (module === 'MPAuth' && !watch && earlyAuth.length < 2) {
      earlyAuth.push(packet)
      return
    }
    if (!watch || packet.sub !== watch.sub) {
      fail(module + '.onEvent:owner')
      return
    }
    if (packet.type === 'end') {
      if (ended.has(module)) fail(module + '.onEvent:duplicate_end')
      else {
        ended.add(module)
        if (ended.size === active.size) report('MP_CATALOG_END:' + ended.size)
      }
      return
    }
    if (module === 'MPIM' && packet.type === 'error') {
      const denied = { ...failure('im_session_not_allowed', 'MPIM.onEvent'), sub: watch.sub }
      if (imDenied || !equals(packet, denied)) fail('MPIM.onEvent:denial')
      else {
        imDenied = true
        report('MP_CATALOG_IM_DENIED')
      }
      return
    }
    if (initial.has(module)) {
      if (packet.type !== 'event' || packet.seq !== watch.seq + 1 ||
          packet.payload.kind !== watch.expected.payload.kind) fail(module + '.onEvent:sequence')
      watch.seq = packet.seq
      return
    }
    if (!watch.expected ||
        !equals(packet, { ...watch.expected, sub: watch.sub })) {
      fail(module + '.onEvent:initial')
      return
    }
    watch.seq = packet.seq
    initial.add(module)
  }

  async function run() {
    const bootstrap = (await invoke('MPAuth', 'watch')).success?.sub
    if (!bootstrap) return fail(current)
    listen('MPAuth', bootstrap)
    await authenticated
    current = 'catalog.preflight'
    for (const [module, event, request, envelope, reason] of [
      ['MPFile', 'upload', { path: '/tmp/avatar.png' }, base, 'invalid_virtual_path'],
      ['MPAuth', '__hello', {}, { ...base, v: 0 }, 'bridge_too_old'],
      ['MPStore', 'set', { extra: 'x'.repeat(512 * 1024 + 1) }, base, 'payload_too_large'],
      ['MPAuth', 'authorize', { scopes: ['openid'], prompt: 'consent' }, base, 'user_cancelled'],
    ]) {
      const qualified = module + '.' + event
      const response = await invoke(module, event, request, envelope)
      if (!equals(response.failure, failure(reason, qualified))) return fail(qualified + ':' + reason)
    }
    current = 'MPAuth.authorize:silent'
    const grant = (await invoke('MPAuth', 'authorize', { scopes: ['openid'], prompt: 'none' })).success
    if (!/^mpac_[A-Za-z0-9_-]{43}$/.test(grant?.code ?? '') ||
        !/^[A-Za-z0-9_-]{43}$/.test(grant?.code_verifier ?? '') ||
        !equals(grant?.granted_scopes, ['openid']) || grant.expires_in !== 60) return fail(current)
    for (const { module, events } of catalog.modules) {
      for (const event of events) {
        if (event.request === null) continue
        current = module + '.' + event.event
        const invalid = await invoke(module, event.event, event.request, { ...base, ticket: 'invalid' })
        if (!equals(invalid.failure, failure('ticket_mismatch', current))) return fail(current + ':ticket')
        const request = current === 'MPUpdate.track'
          ? { events: event.request.events.map(entry => ({ ...entry, ts: Date.now() })) }
          : event.request
        const response = await invoke(module, event.event, request)
        const rejected = !event.implemented ? 'not_implemented'
          : current === 'MPAuth.authorize' ? 'invalid_scope'
          : current === 'MPRequest.request' ? 'manifest_domain_denied'
          : current === 'MPMedia.compressImage' ? 'path_resolver_unavailable'
          : ['MPMedia.compressVideo', 'MPMedia.transcode', 'MPMedia.compose'].includes(current) ? 'media_unsupported'
          : current === 'MPMedia.getTask' || current === 'MPMedia.cancelTask' ? 'media_task_missing' : null
        if (rejected) {
          if (!equals(response.failure, failure(rejected, current))) return fail(current + ':failure')
        } else if (event.event === '__hello') {
          const { contract_release_id: release, ...body } = response.success ?? {}
          const { contract_release_id: unused, ...expected } = event.success
          if (typeof release !== 'string' || !release ||
              !equals({ ...body, modules: [...body.modules].sort() },
                { ...expected, platform, capabilities, modules: [...modules].sort() })) return fail(current + ':hello')
        } else if (event.event === 'watch') {
          const sub = response.success?.sub
          if (typeof sub !== 'string' || !sub.startsWith('w_')) return fail(current + ':watch')
          const stream = events.find(entry => entry.event === 'onEvent')
          const expected = ['MPAuth', 'MPIM', 'MPUpdate'].includes(module) ? stream.success : null
          if (module === 'MPUpdate') {
            expected.payload.vector.capabilities = capabilities
            expected.payload.vector.store = 'ready'
          }
          active.set(module, { sub, expected })
          if (module !== 'MPAuth') listen(module)
          else for (const packet of earlyAuth.splice(0)) receive(module, bootstrap, packet)
        } else {
          const expected = current === 'MPUpdate.getLaunchInfo'
            ? { ...event.success, version_code: 12, version_name: '1.2.0' } : event.success
          if (!equals(response.success, expected)) return fail(current + ':success')
        }
        checked++
      }
    }
    current = 'MPAuth.unwatch'
    if (!equals((await invoke('MPAuth', 'unwatch', { sub: bootstrap })).success, {})) return fail(current)
    current = 'catalog.initial'
    const deadline = Date.now() + 5000
    while (!failed && initial.size < 3 && Date.now() < deadline) {
      await new Promise(resolve => setTimeout(resolve, 25))
    }
    if (initial.size !== 3) return fail(current)
    if (!failed) report('MP_CATALOG_READY:' + checked + ':' + active.size)
  }
  run().catch(() => fail(current))
}
