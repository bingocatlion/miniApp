import assert from 'node:assert/strict'

/** Drives the production demo controller as the existing two-host WSS fixture's client. */
export async function driveDemo(HostImController, sdk, fixture, messages, {
  report, fixtureSeq, waitFor, privateImNotificationReference,
}) {
  let view
  let clientMessageId
  let timer
  const controller = new HostImController(sdk, fixture.app_id, fixture.host_user_token,
    () => clientMessageId, current => { view = current }, event => {
      if (event.kind === 'message' && !event.outgoing) {
        report('MESSAGE', JSON.stringify({
          conversation: event.conversation, seq: fixtureSeq(event.conv_seq), text: event.text,
        }))
      }
    })
  const waitForHealth = (connection, im) => waitFor(async () => {
    await controller.refresh()
    return view.connection === connection && view.im === im ? true : undefined
  }, `${connection}/${im}`)

  /** Translates the fixture's canonical direct conversation into the same peer input as the UI. */
  async function selectConversation(conversation) {
    const [kind, first, second] = conversation.split(':')
    assert.equal(kind, 'dm')
    assert.ok(first === view.userId || second === view.userId)
    await controller.selectPeer(first === view.userId ? second : first)
    assert.equal(view.conversation, conversation)
  }

  try {
    await controller.open()
    assert.match(view.userId, /^[1-9][0-9]*$/)
    await waitForHealth('online', 'caught_up')
    report('READY')
    timer = setInterval(() => {
      void controller.refresh().then(() => {
        if (view.connection === 'offline' && view.im === 'recovering') {
          clearInterval(timer)
          report('OFFLINE')
        }
      }).catch(() => { process.exitCode = 1 })
    }, 25)

    for await (const line of { [Symbol.asyncIterator]: () => messages }) {
      const action = JSON.parse(line)
      if (action.action === 'send') {
        await selectConversation(action.conversation)
        clientMessageId = action.id
        assert.equal(await controller.sendText(action.text), action.id)
        const seq = await waitFor(async () => {
          await controller.refresh()
          assert.notEqual(view.sendStatus?.state, 'rejected')
          return view.sendStatus?.state === 'sent' ? fixtureSeq(view.sendStatus.conv_seq) : undefined
        }, 'demo outbox confirmation')
        report('SENT', seq)
      } else if (action.action === 'reconnect') {
        await controller.reconnect()
        await waitForHealth('online', 'caught_up')
      } else if (action.action === 'history') {
        await selectConversation(action.conversation)
        const sequences = view.messages.slice(-5).reverse().map(row => fixtureSeq(row.sequence))
        await controller.disconnect()
        await waitForHealth('offline', 'recovering')
        await controller.reconnect()
        await waitForHealth('online', 'caught_up')
        report('HISTORY', JSON.stringify(sequences))
      } else if (action.action === 'background-for-push') {
        await controller.disconnect()
        await waitForHealth('offline', 'recovering')
        report('PUSH_BACKGROUNDED')
      } else if (action.action === 'open-push') {
        const reference = privateImNotificationReference('im', action.session_ref)
        assert.ok(reference)
        assert.ok(await controller.openPushConversation(reference))
        const latest = view.messages.slice(-5)
        assert.deepEqual(latest.map(row => row.text), [1, 2, 3, 4, 5].map(index => `harmony-offline-${index}`))
        report('PUSH_OPENED', JSON.stringify(latest.map(row => fixtureSeq(row.sequence))))
      } else if (action.action === 'logout') {
        clearInterval(timer)
        await controller.logout()
        assert.equal(view.userId, '')
        assert.deepEqual(view.messages, [])
        assert.equal(sdk.ticketOf(fixture.app_id), '')
        await assert.rejects(controller.sendText('no longer bound'))
        report('LOGOUT')
      } else if (action.action === 'unbind') {
        clearInterval(timer)
        await controller.close()
        assert.equal(view.userId, '')
        break
      } else {
        assert.fail('unexpected demo fixture action')
      }
    }
  } finally {
    clearInterval(timer)
    await controller.close()
  }
}
