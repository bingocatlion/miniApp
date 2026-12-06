const CONNECTION_LABELS = { offline: '离线', connecting: '连接中', online: '在线', degraded: '连接不稳定' }
const MAX_USER_ID = 9223372036854775807n

/** Creates a UUIDv7 for the durable outbox idempotency key. */
function messageId() {
  const bytes = crypto.getRandomValues(new Uint8Array(16))
  let time = BigInt(Date.now())
  for (let index = 5; index >= 0; index--) {
    bytes[index] = Number(time & 255n)
    time >>= 8n
  }
  bytes[6] = (bytes[6] & 15) | 0x70
  bytes[8] = (bytes[8] & 63) | 0x80
  const hex = Array.from(bytes, byte => byte.toString(16).padStart(2, '0')).join('')
  return [hex.slice(0, 8), hex.slice(8, 12), hex.slice(12, 16), hex.slice(16, 20), hex.slice(20)].join('-')
}

/** Builds the wire conversation without rounding the decimal user IDs. */
function conversationFor(ownId, peerId) {
  if (!/^[1-9][0-9]{0,18}$/.test(peerId) || BigInt(peerId) > MAX_USER_ID) {
    throw new Error('invalid IM user ID')
  }
  return BigInt(ownId) < BigInt(peerId) ? `dm:${ownId}:${peerId}` : `dm:${peerId}:${ownId}`
}

/** Drives the demo controls with one bound SDK session for the active launch. */
export function createImPanel() {
  const field = name => document.getElementById(`im-${name}`)
  const panel = document.getElementById('im')
  const token = field('token')
  const peer = field('peer')
  const text = field('text')
  const status = field('status')
  const result = field('result')
  const list = field('messages')
  const messages = new Map()
  let launch
  let bound
  let client
  let subscription
  let activeConversation
  let paused = false
  let pending
  let clock

  /** Shows the SDK's current connection and enables actions for the active launch. */
  function render() {
    let connection
    let expired = false
    if (bound && !paused) {
      try {
        connection = bound.readiness().connection
      } catch {
        expired = true
      }
    }
    const busy = !launch || paused || expired || Boolean(pending)
    const connected = connection === 'online' || connection === 'connecting'
    status.textContent = !launch ? '等待启动小程序' : expired ? '应用会话已结束'
      : CONNECTION_LABELS[connection] ?? '等待连接'
    token.disabled = busy || Boolean(bound)
    field('open').disabled = busy || connected
    field('open').textContent = client ? '重新连接 IM' : '连接 IM'
    field('disconnect').disabled = busy || !client || connection === 'offline'
    peer.disabled = busy || !client
    field('history').disabled = peer.disabled
    text.disabled = busy || !activeConversation
    field('send').disabled = text.disabled
  }

  /** Renders committed messages oldest first regardless of history page order. */
  function renderMessages() {
    const ordered = [...messages.values()].sort((left, right) => BigInt(left.convSeq) < BigInt(right.convSeq) ? -1 : 1)
    for (const message of ordered.slice(0, Math.max(0, ordered.length - 100))) messages.delete(message.convSeq)
    list.replaceChildren(...ordered.slice(-100).map(message => {
      const item = document.createElement('li')
      item.dataset.outgoing = String(message.outgoing)
      item.dataset.convSeq = String(message.convSeq)
      item.textContent = message.text ?? '（非文本消息）'
      return item
    }))
    list.scrollTop = list.scrollHeight
  }

  /** Updates the visible conversation when the SDK delivers a committed message. */
  function receive(event) {
    if (event.kind === 'history_required') {
      result.textContent = '点击「打开会话」刷新历史'
    } else if (event.conversation === activeConversation) {
      messages.set(event.convSeq, event)
      renderMessages()
    }
  }

  /** Admits the launched app to the current device account and opens or resumes Wire2. */
  async function connect() {
    const { sdk, app } = launch
    if (!bound) {
      const ticket = app.appInfo.query.__mpt
      sdk.verifyLaunchTicket(ticket, app.appId)
      bound = await sdk.bindApp(app.appId, ticket, token.value.trim())
      token.value = ''
      subscription = bound.subscribeImMessages(receive)
    }
    const session = await bound.im()
    client?.free()
    client = session
    field('user').textContent = client.userId()
    field('account').hidden = false
    result.textContent = ''
  }

  /** Reads history for the selected private conversation and merges current deliveries. */
  async function openConversation() {
    const selected = conversationFor(client.userId(), peer.value.trim())
    if (selected !== activeConversation) {
      activeConversation = selected
      messages.clear()
      renderMessages()
    }
    const page = await client.history(selected, { limit: 50 })
    for (const message of page.messages) {
      messages.set(message.convSeq, {
        convSeq: message.convSeq, outgoing: message.out, text: message.content?.text?.text,
      })
    }
    renderMessages()
    result.textContent = ''
  }

  /** Queues one message under the bound account using a stable submission identifier. */
  async function send() {
    const content = text.value.trim()
    if (!content) return
    await client.send(activeConversation, messageId(), content)
    text.value = ''
    result.textContent = '已加入发件箱'
  }

  /** Serializes UI actions so a launch can end after outstanding WASM calls finish. */
  function run(action, errorText) {
    if (paused || !launch || pending) return
    pending = Promise.resolve().then(action).catch(error => {
      result.textContent = Number.isInteger(error?.code) ? `${errorText}（${error.code}）` : errorText
    }).finally(() => {
      pending = undefined
      render()
    })
    render()
  }

  /** Binds an HTML form to one action while keeping the host URL intact. */
  function submit(name, action, errorText) {
    field(name).addEventListener('submit', event => {
      event.preventDefault()
      run(action, errorText)
    })
  }
  submit('connect', connect, '连接 IM 失败')
  submit('peer-form', openConversation, '打开会话失败')
  submit('compose', send, '消息入队失败')
  field('disconnect').addEventListener('click', () => run(() => client.disconnect(), '断开 IM 失败'))

  return {
    /** Displays the screen when the demo has IM configuration. */
    show(enabled) { panel.hidden = !enabled },
    /** Assigns the application launched by the host. */
    start(sdk, app) {
      if (panel.hidden) return
      launch = { sdk, app }
      clock = setInterval(render, 250)
      render()
    },
    /** Prevents new actions until the host finishes closing the app. */
    async pause() {
      paused = true
      render()
      await pending
    },
    /** Restores the controls if the host could not close its container. */
    resume() {
      paused = false
      render()
    },
    /** Releases all UI-owned handles after Dimina closes the launch ticket. */
    stop() {
      clearInterval(clock)
      subscription?.free()
      client?.free()
      bound?.free()
      subscription = client = bound = launch = activeConversation = undefined
      paused = false
      token.value = peer.value = text.value = result.textContent = field('user').textContent = ''
      field('account').hidden = true
      messages.clear()
      renderMessages()
      render()
    },
  }
}
