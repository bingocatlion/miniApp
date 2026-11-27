// Drives the generated browser exports over a standalone headless Chrome profile.
// The PostgreSQL fixture supplies credentials and verifies state after each step.
import http from 'node:http';
import { readFile } from 'node:fs/promises';
import { createInterface } from 'node:readline';
import path from 'node:path';
import { launchChrome, closeBrowser } from '../examples/real-backend-web-harness.mjs';

const page = `<!doctype html><html><head><meta charset="utf-8"></head><body>
<script type="module">
async function report(payload) {
  const response = await fetch('/result', { method: 'POST', body: JSON.stringify(payload) });
  if (!response.ok) throw new Error('fixture rejected the browser result');
}
try {
  const wasm = await import('/mp_sdk_wasm.js');
  await wasm.default();
  const { serverUrl, appId, accounts } = await (await fetch('/fixture')).json();
  const auth = new wasm.AuthManager(serverUrl);
  const fcm = wasm.ImPushTokenProvider?.Fcm ?? 2;
  const clients = [];
  for (const account of accounts) {
    const client = new wasm.MessagingClient(serverUrl, auth);
    await client.configure_protocol_runtime_with_app_id(account.userId, account.auth, serverUrl, BigInt(appId));
    clients.push(client);
  }
  await report({ step: 'ready' });
  for (;;) {
    const command = await (await fetch('/next')).json();
    if (command === null) break;
    const client = clients[command.account];
    if (command.action === 'register') {
      await client.registerPushToken(fcm, command.token);
      if (!wasm.ImPushTokenProvider) throw new Error('missing exported push provider enum');
      await report({ step: 'registered' });
    } else if (command.action === 'logout') {
      await client.onHostLogout();
      await client.onHostLogout();
      let registrationError;
      try {
        await client.registerPushToken(fcm, 'unexpected-after-browser-logout');
      } catch (error) {
        registrationError = error;
      }
      if (registrationError?.kind !== 'NotReady') {
        throw new Error('registration should require a new browser login after logout');
      }
      await report({ step: 'logged-out' });
    } else {
      throw new Error('unknown fixture action');
    }
  }
  await report({ step: 'finished' });
} catch (error) {
  await report({ step: 'error', message: String(error?.message ?? error) });
}
</script></body></html>`;

const lines = createInterface({ input: process.stdin, crlfDelay: Infinity });
const input = lines[Symbol.asyncIterator]();
const first = await input.next();
if (first.done) throw new Error('missing browser fixture configuration');
const config = JSON.parse(first.value);
const packageRoot = path.resolve(process.env.MP_TEST_WASM_IM_WEB_PKG);
let finish;
const finished = new Promise((resolve) => { finish = resolve; });

function send(res, payload, type = 'application/json') {
  res.writeHead(200, { 'content-type': type, 'cache-control': 'no-store' });
  res.end(payload);
}

async function handle(req, res) {
  switch (`${req.method} ${req.url}`) {
    case 'GET /':
      return send(res, page, 'text/html; charset=utf-8');
    case 'GET /fixture':
      return send(res, JSON.stringify(config));
    case 'GET /next': {
      const next = await input.next();
      return send(res, next.done ? 'null' : next.value);
    }
    case 'GET /mp_sdk_wasm.js':
      return send(res, await readFile(path.join(packageRoot, 'mp_sdk_wasm.js')), 'text/javascript');
    case 'GET /mp_sdk_wasm_bg.wasm':
      return send(res, await readFile(path.join(packageRoot, 'mp_sdk_wasm_bg.wasm')), 'application/wasm');
    case 'POST /result': {
      const chunks = [];
      for await (const chunk of req) chunks.push(chunk);
      const result = JSON.parse(Buffer.concat(chunks));
      send(res, '{}');
      if (result.step === 'finished' || result.step === 'error') {
        finish(result);
      } else {
        process.stdout.write(`WASM_PUSH_RESULT ${JSON.stringify(result)}\n`);
      }
      return;
    }
    default:
      res.writeHead(404);
      res.end();
  }
}

const server = http.createServer((req, res) => {
  handle(req, res).catch((error) => {
    console.error(error.message);
    res.writeHead(500);
    res.end();
  });
});
let browser;
const deadline = setTimeout(() => {
  console.error('WASM push-token browser fixture timed out');
  process.exitCode = 1;
  finish();
}, 60000);

let result;
try {
  await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
  browser = await launchChrome(`http://127.0.0.1:${server.address().port}/`);
  result = await finished;
} finally {
  clearTimeout(deadline);
  lines.close();
  process.stdin.pause();
  await closeBrowser(browser);
  server.closeAllConnections();
  await new Promise((resolve) => server.close(resolve));
}
if (result) process.stdout.write(`WASM_PUSH_RESULT ${JSON.stringify(result)}\n`);
