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
    await client.configureProtocolRuntimeWithEncryption(
      account.userId, account.auth, serverUrl, wasm.ImEncryption.Plain, BigInt(appId),
    );
    let encryptionError;
    try {
      await client.configureProtocolRuntimeWithEncryption(
        'invalid-user', 'invalid-token', serverUrl, wasm.ImEncryption.E2ee, BigInt(appId),
      );
    } catch (error) {
      encryptionError = error;
    }
    if (encryptionError?.code !== 9012) throw new Error('browser E2EE must reject with code 9012');
    clients.push(client);
  }
  await report({ step: 'ready' });
  let reloading = false;
  for (;;) {
    const command = await (await fetch('/next')).json();
    if (command === null) break;
    const client = clients[command.account];
    if (command.action === 'queue-offline') {
      const peer = clients[1 - command.account];
      await client.disconnect();
      for (const [id, text] of command.messages) {
        await client.queueWire2Text(command.conversation, id, text);
        if ((await client.getWire2OutboxStatus(id))?.state !== 'queued') {
          throw new Error('offline message must be queued');
        }
        if (await peer.getWire2OutboxStatus(id) !== null) {
          throw new Error('another account can read this outbox entry');
        }
      }
      await report({ step: 'queued' });
      reloading = true;
      location.reload();
      break;
    } else if (command.action === 'verify-outbox') {
      let lastSequence = 0n;
      for (const [id, text] of command.messages) {
        let sent;
        const deadline = Date.now() + 10000;
        while (Date.now() < deadline) {
          sent = await client.getWire2OutboxStatus(id);
          if (sent?.state === 'sent' || sent?.state === 'rejected') break;
          await new Promise(resolve => setTimeout(resolve, 20));
        }
        if (sent?.state !== 'sent' || !/^[1-9][0-9]*$/.test(sent.convSeq)) {
          throw new Error('reloaded browser did not commit a Wire2 receipt: ' + JSON.stringify(sent));
        }
        if (BigInt(sent.convSeq) <= lastSequence) throw new Error('outbox did not preserve insertion order');
        lastSequence = BigInt(sent.convSeq);
        await client.queueWire2Text(command.conversation, id, text);
        if ((await client.getWire2OutboxStatus(id))?.convSeq !== sent.convSeq) {
          throw new Error('idempotent submission changed the server receipt');
        }
        let conflict;
        try {
          await client.queueWire2Text(command.conversation, id, text + '-conflict');
        } catch (error) {
          conflict = error;
        }
        if (conflict?.kind !== 'Conflict') throw new Error('outbox must reject changed content for the same UUID');
      }
      const history = await client.getHistory(command.conversation, { limit: 20 });
      for (const [, text] of command.messages) {
        if (history.messages.filter(message => message.content?.text?.text === text).length !== 1) {
          throw new Error('each queued message must appear once in canonical history');
        }
      }
      await report({ step: 'outbox-sent' });
    } else if (command.action === 'register') {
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
      let outboxError;
      try {
        await client.getWire2OutboxStatus('019a0000-0000-7000-8000-000000000001');
      } catch (error) {
        outboxError = error;
      }
      if (outboxError?.kind !== 'NotReady') throw new Error('logout must close offline outbox access');
      await report({ step: 'logged-out' });
    } else {
      throw new Error('unknown fixture action');
    }
  }
  if (!reloading) await report({ step: 'finished' });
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
