import assert from 'node:assert/strict'
import { createHash, X509Certificate } from 'node:crypto'
import { once } from 'node:events'
import { readdir, readFile } from 'node:fs/promises'
import { createServer } from 'node:http'
import { join, extname } from 'node:path'
import { chromium } from 'playwright-core'
import { startWebDemo } from '../../../../examples/host-demo/web/server.mjs'

const MIME_TYPES = { '.js': 'text/javascript', '.json': 'application/json', '.css': 'text/css' }

/** Serves compiled Dimina assets and forwards test launch requests to the local platform fixture. */
async function startDistribution(fixture, upstream) {
  const directory = process.env.MP_TEST_WEB_IM_ASSETS
  const prefix = `/packages/${fixture.appId}/main/`
  const assets = new Map()
  for (const entry of await readdir(directory, { withFileTypes: true })) {
    const type = MIME_TYPES[extname(entry.name)]
    if (entry.isFile() && type) {
      assets.set(prefix + encodeURIComponent(entry.name), { bytes: await readFile(join(directory, entry.name)), type })
    }
  }
  let origin
  const server = createServer(async (request, response) => {
    try {
      const path = new URL(request.url, origin).pathname
      const asset = assets.get(path)
      if (request.method === 'GET' && asset) {
        response.writeHead(200, { 'content-type': asset.type, 'access-control-allow-origin': '*' }).end(asset.bytes)
      } else if (request.method === 'GET' && path === `/v1/dist/apps/${fixture.appId}/manifest`) {
        response.writeHead(200, { 'content-type': 'application/json' })
          .end(JSON.stringify({ code: 0, data: { appId: fixture.appId, webBaseUrl: origin + '/packages/' } }))
      } else if (request.method === 'POST' && ['/v1/dist/device:register', '/v1/dist/launch:check'].includes(path)) {
        const data = []
        for await (const chunk of request) data.push(chunk)
        const reply = await fetch(upstream + path, {
          method: 'POST', redirect: 'error',
          headers: { 'content-type': 'application/json', 'x-host-key': request.headers['x-host-key'] },
          body: Buffer.concat(data),
        })
        response.writeHead(reply.status, { 'content-type': 'application/json' }).end(await reply.text())
      } else {
        response.writeHead(404).end()
      }
    } catch {
      response.writeHead(502).end()
    }
  })
  server.listen(0, '127.0.0.1')
  await once(server, 'listening')
  origin = `http://127.0.0.1:${server.address().port}`
  return {
    origin,
    /** Releases this test's loopback listener. */
    close: () => new Promise(resolve => {
      server.close(resolve)
      server.closeAllConnections()
    }),
  }
}

/** Loads an actual demo using the Ed25519 device registered in the test database. */
async function connect(page, origin, account) {
  page.setDefaultTimeout(4000)
  await page.addInitScript(({ seed, publicKey }) => {
    const decode = hex => Uint8Array.from(hex.match(/../g), byte => parseInt(byte, 16))
    const subtle = crypto.subtle
    const generate = subtle.generateKey.bind(subtle)
    subtle.generateKey = async (algorithm, ...args) => {
      if (algorithm !== 'Ed25519') return generate(algorithm, ...args)
      return {
        publicKey: await subtle.importKey('raw', decode(publicKey), 'Ed25519', true, ['verify']),
        privateKey: await subtle.importKey('pkcs8', decode('302e020100300506032b657004220420' + seed),
          'Ed25519', false, ['sign']),
      }
    }
  }, { seed: account.signingPrivateKey, publicKey: account.signingPublicKey })
  await page.goto(origin)
  await page.getByRole('button', { name: '启动小程序' }).click()
  await page.frameLocator('iframe').getByText('示例小程序首页', { exact: true }).waitFor()
  await page.getByLabel('宿主用户令牌').fill(account.hostUserToken)
  await page.getByRole('button', { name: '连接 IM', exact: true }).click()
  await page.locator('#im-status').filter({ hasText: /^在线$/ }).waitFor()
  assert.equal(await page.getByLabel('宿主用户令牌').inputValue(), '')
  assert.equal(page.url(), origin + '/')
  return page.locator('#im-user').textContent()
}

/** Selects a conversation by the peer's precise Wire2 ID. */
async function openConversation(page, userId) {
  await page.getByLabel('对方 IM 用户 ID').fill(userId)
  await page.getByRole('button', { name: '打开会话' }).click()
  await page.waitForFunction(() => !document.getElementById('im-send').disabled)
}

/** Sends a text through the real UI and waits for its committed echo. */
async function send(page, text) {
  await page.getByLabel('消息', { exact: true }).fill(text)
  await page.getByRole('button', { name: '发送', exact: true }).click()
  return committedMessage(page, text, true)
}

/** Finds the visible SDK event for the specified direction and exact fixture text. */
async function committedMessage(page, text, outgoing) {
  const row = page.getByRole('listitem').and(page.locator(`#im-messages li[data-outgoing="${outgoing}"]`))
    .and(page.getByText(text, { exact: true }))
  await row.waitFor()
  return row
}

/** Closes the Dimina launch and checks that the Web IM session is gone. */
async function closeLaunch(page) {
  await page.getByRole('button', { name: '关闭小程序' }).click()
  await page.locator('#status').filter({ hasText: /^小程序已关闭$/ }).waitFor()
  assert.equal(await page.locator('#im-messages li').count(), 0)
  assert.equal(await page.getByRole('button', { name: '连接 IM', exact: true }).isDisabled(), true)
}

/** Drives one Chrome demo while the independent test fixture drives the native peer. */
export async function driveHostImDemo(fixture, commands, report) {
  const url = new URL(fixture.origin)
  assert.equal(url.origin, fixture.origin)
  assert.equal(url.protocol + '//' + url.hostname, 'http://127.0.0.1')
  const certificate = new X509Certificate(await readFile(process.env.SSL_CERT_FILE))
  const der = certificate.publicKey.export({ type: 'spki', format: 'der' })
  const certificatePin = createHash('sha256').update(der).digest('base64')
  const account = {
    appId: fixture.app_id,
    hostKey: fixture.host_key,
    hostSecret: fixture.host_secret,
    hostUserToken: fixture.host_user_token,
    signingPrivateKey: Buffer.from(fixture.signer_seed).toString('hex'),
    signingPublicKey: Buffer.from(fixture.signer_public_key).toString('hex'),
  }
  const dist = await startDistribution(account, url.origin)
  let demo
  let browser
  let page
  let step = 'start browser host'
  try {
    demo = await startWebDemo({
      wasmPkg: process.env.MP_TEST_WASM_HOST_PKG,
      diminaDist: process.env.MP_TEST_DIMINA_DIST,
      mittPath: process.env.MP_TEST_DIMINA_MITT,
      dist: { origin: dist.origin, appId: account.appId, hostKey: account.hostKey, hostSecret: account.hostSecret },
      im: { authOrigin: url.origin, wireAppRef: fixture.wire_app_ref },
    })
    browser = await chromium.launch({
      executablePath: process.env.CHROME || '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome',
      args: [`--ignore-certificate-errors-spki-list=${certificatePin}`],
    })
    page = await browser.newPage()
    step = 'launch and bind Web account'
    const user = await connect(page, demo.origin, account)
    assert.match(user, /^[1-9]\d*$/)
    report('READY')
    let conversation
    for await (const line of commands) {
      const action = JSON.parse(line)
      if (action.action === 'open') {
        step = 'open Web private conversation'
        const [kind, first, second] = action.conversation.split(':')
        assert.equal(kind, 'dm')
        const peer = user === first ? second : first
        assert.notEqual(peer, user)
        assert.ok([first, second].includes(user))
        await openConversation(page, peer)
        conversation = action.conversation
        report('OPENED')
      } else if (action.action === 'send' || action.action === 'expect-message') {
        assert.ok(conversation)
        const outgoing = action.action === 'send'
        if (outgoing) assert.equal(action.conversation, conversation)
        step = outgoing ? 'send from Web demo' : 'receive in Web demo'
        const row = outgoing ? await send(page, action.text) : await committedMessage(page, action.text, false)
        step = 'read committed Web conversation sequence'
        const seqText = await row.getAttribute('data-conv-seq')
        const seq = Number(seqText)
        assert.ok(Number.isSafeInteger(seq) && seq > 0 && String(seq) === seqText)
        if (outgoing) report('SENT', String(seq))
        else report('MESSAGE', JSON.stringify({ conversation, seq, text: await row.textContent() }))
      } else if (action.action === 'unbind') {
        step = 'close Web launch'
        await closeLaunch(page)
        return
      } else {
        throw new Error('unexpected Web host command')
      }
    }
    throw new Error('missing Web host unbind')
  } catch {
    // Playwright errors can include credentials passed to form fields.
    const statuses = await page?.locator('#status, #im-status, #im-result').allTextContents().catch(() => [])
    throw new Error(`Web host peer failed at ${step}: ${JSON.stringify(statuses ?? [])}`)
  } finally {
    await browser?.close()
    await demo?.close()
    await dist.close()
  }
}

/** Exercises real Dimina screens, generated WASM and the local Auth/PostgreSQL/Wire2 fixture. */
export async function verifyHostImDemo({ fixture, authOrigin, certificatePin, wasmPkg }) {
  const dist = await startDistribution(fixture, authOrigin)
  const demos = []
  const pages = []
  const responses = []
  let browser
  let step = 'start hosts'
  try {
    for (const account of [fixture, fixture.peer]) {
      demos.push(await startWebDemo({
        wasmPkg, diminaDist: process.env.MP_TEST_DIMINA_DIST, mittPath: process.env.MP_TEST_DIMINA_MITT,
        dist: { origin: dist.origin, appId: fixture.appId, hostKey: account.hostKey, hostSecret: account.hostSecret },
        im: { authOrigin, wireAppRef: fixture.wireAppRef },
      }))
    }
    step = 'start Chrome'
    browser = await chromium.launch({
      executablePath: process.env.CHROME || '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome',
      args: [`--ignore-certificate-errors-spki-list=${certificatePin}`],
    })
    const [left, right] = await Promise.all([browser.newPage(), browser.newPage()])
    for (const page of [left, right]) {
      pages.push(page)
      page.on('response', response => {
        const { pathname } = new URL(response.url())
        if (pathname.startsWith('/oauth2/') || pathname.startsWith('/v1/dist/') || response.status() >= 400) {
          responses.push(`${response.status()} ${pathname}`)
        }
      })
    }
    step = 'launch and connect'
    const [leftId, rightId] = await Promise.all([
      connect(left, demos[0].origin, fixture), connect(right, demos[1].origin, fixture.peer),
    ])
    assert.match(leftId, /^[1-9]\d*$/)
    assert.match(rightId, /^[1-9]\d*$/)
    assert.notEqual(leftId, rightId)
    step = 'online exchange'
    await Promise.all([openConversation(left, rightId), openConversation(right, leftId)])
    await send(left, '你好，来自左侧')
    await right.locator('#im-messages').getByText('你好，来自左侧', { exact: true }).waitFor()
    await send(right, '你好，来自右侧')
    await left.locator('#im-messages').getByText('你好，来自右侧', { exact: true }).waitFor()
    step = 'offline and recovery'
    await left.getByRole('button', { name: '断开 IM' }).click()
    await left.locator('#im-status').filter({ hasText: /^离线$/ }).waitFor()
    const offline = Array.from({ length: 5 }, (_, index) => `演示离线消息 ${index + 1}`)
    for (const text of offline) await send(right, text)
    await left.getByRole('button', { name: '重新连接 IM' }).click()
    await left.locator('#im-status').filter({ hasText: /^在线$/ }).waitFor()
    await left.locator('#im-messages').getByText(offline.at(-1), { exact: true }).waitFor()
    const received = () => left.locator('#im-messages li').allTextContents()
    assert.deepEqual((await received()).slice(-5), offline)
    step = 'close launch'
    await Promise.all([left, right].map(closeLaunch))
    return { onlineMessages: 2, recoveredMessages: 5, diminaViews: 2, closedLaunches: 2 }
  } catch {
    // Browser automation errors can contain filled form values.
    const statuses = await Promise.all(pages.map(page => page.locator('#status, #im-status, #im-result')
      .allTextContents().catch(() => [])))
    throw new Error(`Web IM demo failed at ${step}: ${JSON.stringify({ statuses, responses })}`)
  } finally {
    await browser?.close()
    await Promise.all(demos.map(demo => demo.close()))
    await dist.close()
  }
}
