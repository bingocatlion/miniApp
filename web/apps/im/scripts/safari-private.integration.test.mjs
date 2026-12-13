import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { once } from 'node:events';
import { fileURLToPath } from 'node:url';
import { setTimeout as delay } from 'node:timers/promises';
import { openPeer, ownUsername, signIn, startFullWidthGateway } from './browser-dm-fixture.mjs';
import { newLoopbackGatewayContext } from './browser-test-engine.mjs';
import { freeLoopbackPort, stopProcess } from './local-auth-runtime.mjs';
import { withLocalBrowserRuntime } from './local-browser-fixture.mjs';
import { test } from 'node:test';

const elementKey = 'element-6066-11e4-a52e-4f735466cecf';
const composer = '#message-draft';
const usernameInput = '.public-username-label input';

/** Waits for an observable condition on the automation session. */
async function until(check, description, timeout = 15_000) {
  const deadline = Date.now() + timeout;
  while (Date.now() < deadline) {
    const result = await check();
    if (result) return result;
    await delay(100);
  }
  assert.fail(`Safari acceptance did not observe ${description}`);
}

/** Connects only to the owned loopback driver and handles its WebDriver errors. */
async function withSafari(run) {
  const port = await freeLoopbackPort();
  const origin = `http://127.0.0.1:${port}`;
  const process = spawn('/usr/bin/safaridriver', ['--port', String(port)], { stdio: 'ignore' });
  let session;

  /** Sends a W3C WebDriver command to the temporary driver. */
  const request = async (path, method, body) => {
    const returned = await fetch(`${origin}${path}`, {
      method, redirect: 'error', signal: AbortSignal.timeout(25_000),
      ...(body && { headers: { 'content-type': 'application/json' }, body: JSON.stringify(body) }),
    });
    const { value } = await returned.json();
    if (!returned.ok) {
      throw new Error(`Safari WebDriver ${method} ${path.replace(/\/session\/[^/]+/, '/session/<id>')}: ${value.error} (${value.message})`);
    }
    return value;
  };

  try {
    await once(process, 'spawn');
    await until(async () => {
      assert.equal(process.exitCode, null, 'The Safari driver exited before it started');
      try { return await request('/status', 'GET'); }
      catch (error) { if (!(error instanceof TypeError)) throw error; }
    }, 'the local WebDriver status', 5000);
    const started = await request('/session', 'POST', { capabilities: { alwaysMatch: {
      browserName: 'safari', acceptInsecureCerts: true, timeouts: { implicit: 5000, pageLoad: 15_000 },
    } } });
    assert.match(started.sessionId, /^[a-z0-9-]+$/i);
    session = `/session/${started.sessionId}`;
    assert.equal(started.capabilities.browserName, 'safari');

    /** Sends a command to the isolated Safari automation window. */
    const post = (path, body) => request(`${session}${path}`, 'POST', body);
    /** Finds an element using WebDriver's implicit wait and returns its command path. */
    const find = async (selector) => {
      const element = await post('/element', { using: 'css selector', value: selector });
      return `/element/${encodeURIComponent(element[elementKey])}`;
    };
    return await run({
      capabilities: started.capabilities,
      /** Restricts test navigation to disposable local services. */
      goto(url) {
        const target = new URL(url);
        assert.equal(target.hostname, '127.0.0.1');
        assert.ok(['http:', 'https:'].includes(target.protocol));
        return post('/url', { url: target.href });
      },
      /** Uses the actual Safari control rather than dispatching a synthetic click. */
      async click(selector) { return post(`${await find(selector)}/click`, {}); },
      /** Enters text via Safari WebDriver, preserving the real input event path. */
      async type(selector, text) { return post(`${await find(selector)}/value`, { text }); },
      /** Reads browser state for assertions. */
      read(script, ...args) { return post('/execute/sync', { script, args }); },
    });
  } finally {
    try { if (session) await request(session, 'DELETE'); }
    finally { if (process.pid) await stopProcess(process); }
  }
}

test('should deliver a real private conversation through the Safari application', { timeout: 155_000, skip: process.platform !== 'darwin' }, async (t) => {
  await withSafari(async (safari) => {
    await withLocalBrowserRuntime(async ({ browser, webOrigin, runtime, additional }) => {
      const [alice, bob] = runtime.receipt.users;
      const peerContext = await newLoopbackGatewayContext(browser, webOrigin, additional.origin);
      const peer = await peerContext.newPage();

      /** Signs in via the Safari form and reads the confirmed public username. */
      const signInSafari = async (address) => {
        await safari.goto(address);
        await safari.type('.login-form [name="username"]', alice.login_id);
        await safari.type('.login-form [name="password"]', alice.password);
        await safari.click('.login-form button[type="submit"]');
        return until(() => safari.read('return document.querySelector(arguments[0])?.value || null;', usernameInput),
          'the signed-in account username');
      };

      /** Reads the exact committed sequence for a message and its optional read receipt. */
      const safariSequence = (body, requireRead = false) => until(() => safari.read(`
        const [body, requireRead] = arguments;
        const rows = [...document.querySelectorAll('article[data-message-sequence]')];
        const row = rows.find((item) => item.querySelector('p')?.textContent === body);
        const read = row && [...row.querySelectorAll('span')].some((span) => span.textContent === '已读');
        return row && (!requireRead || read) ? row.dataset.messageSequence : null;
      `, body, requireRead), 'the committed message sequence');

      try {
        // Let WebDriver apply its TLS capability to the disposable gateway before the WSS connection.
        await safari.goto(`${additional.origin}/api/v1/health/ready`);
        const aliceUsername = await signInSafari(webOrigin);
        assert.match(aliceUsername, /^[a-z0-9]{16}$/);
        await peer.goto(webOrigin);
        await signIn(peer, bob);
        await openPeer(peer, aliceUsername, 'alice');

        await safari.click('button[aria-label="新建会话"]');
        await safari.type('dialog[open] input[aria-label="搜索用户"]', await ownUsername(peer));
        await safari.click('dialog[open] .contact-search-form button[type="submit"]');
        await safari.click('dialog[open] button[aria-label="与 bob 聊天"]');
        const outgoing = '原生 Safari 独立私聊验证';
        await safari.type(composer, outgoing);
        await safari.click('button[aria-label="发送"]');
        const inbound = peer.getByRole('article', { name: '收到的消息' }).filter({ hasText: outgoing });
        await inbound.waitFor();
        const sent = await safariSequence(outgoing, true);
        assert.equal(await inbound.getAttribute('data-message-sequence'), sent);
        assert.ok(BigInt(sent) > 2n ** 53n);

        const response = 'Chromium 已收到 Safari 消息';
        await peer.getByLabel('消息', { exact: true }).fill(response);
        await peer.getByRole('button', { name: '发送', exact: true }).click();
        assert.equal(await safariSequence(response), String(BigInt(sent) + 1n));
        const answer = peer.getByRole('article', { name: '我发送的消息' }).filter({ hasText: response });
        await answer.getByText('已读', { exact: true }).waitFor();
        const address = await safari.read('return location.href;');
        assert.match(address, /\/im\/c\/conv_[0-9a-f]{64}$/);
        assert.equal(await signInSafari(address), aliceUsername);
        assert.equal(await safariSequence(outgoing, true), sent);
        assert.equal(await safariSequence(response), String(BigInt(sent) + 1n));
        t.diagnostic(JSON.stringify({ engine: 'safari', version: safari.capabilities.browserVersion,
          bidirectionalChinese: true, readReceipts: true, fullWidthSequence: true, historyAfterSignIn: true }));
      } finally { await peerContext.close(); }
    }, { browserEngine: 'chromium', staticWebDirectory: fileURLToPath(new URL('../dist', import.meta.url)),
      setupRuntime: (options) => startFullWidthGateway(options, 9_007_199_254_741_001n) });
  });
});
