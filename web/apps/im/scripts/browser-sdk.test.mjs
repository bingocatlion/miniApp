import assert from 'node:assert/strict';
import { execFile } from 'node:child_process';
import { createHash } from 'node:crypto';
import { copyFile, mkdir, mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import { createServer as createHttpServer } from 'node:http';
import { createServer as createHttpsServer } from 'node:https';
import { once } from 'node:events';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';
import { promisify } from 'node:util';
import { createServer } from 'vite';
import { launchTestBrowser } from './browser-test-engine.mjs';
import { createDockerAcceptanceWeb } from './docker-acceptance-web.mjs';

test('should follow same-origin Auth redirects without forwarding login data to another origin', { timeout: 30000 }, async () => {
  let direct = 0;
  let unintended = 0;
  const outside = createHttpServer((request, response) => {
    unintended++;
    request.resume();
    response.writeHead(200, { 'access-control-allow-origin': '*', 'access-control-allow-methods': 'POST',
      'access-control-allow-headers': 'content-type', 'content-type': 'application/json' }).end('{"userRef":"outside"}');
  });
  const auth = createHttpServer((request, response) => {
    request.resume();
    if (request.url === '/api/im-auth/kept') {
      if (request.method === 'POST') direct++;
      response.writeHead(200, { 'content-type': 'application/json' }).end('{"userRef":"same-origin"}');
      return;
    }
    const target = request.url.startsWith('/api/im-auth/local/') ? '/api/im-auth/kept' : `http://127.0.0.1:${outside.address().port}/`;
    response.writeHead(307, { location: target }).end();
  });
  let vite;
  let browser;
  try {
    outside.listen(0, '127.0.0.1');
    auth.listen(0, '127.0.0.1');
    await Promise.all([once(outside, 'listening'), once(auth, 'listening')]);
    vite = await createServer({ configFile: new URL('../vite.config.ts', import.meta.url).pathname, server: {
      host: '127.0.0.1', port: 0, proxy: { '/api/im-auth': `http://127.0.0.1:${auth.address().port}` },
    } });
    await vite.listen();
    browser = await launchTestBrowser();
    const page = await browser.newPage();
    await page.goto(`http://127.0.0.1:${vite.httpServer.address().port}/`);
    const observed = await page.evaluate(async () => {
      const { HttpAuthDeviceSessionHost } = await import('/src/auth/httpAuthDeviceSessionHost.ts');
      const input = { deviceSession: 'fixture-device', loginId: 'fixture-account', password: 'fixture-password' };
      const local = await new HttpAuthDeviceSessionHost('/api/im-auth/local').loginNative(input);
      const rejected = await new HttpAuthDeviceSessionHost('/api/im-auth/outside').loginNative(input)
        .then(() => false, (error) => error instanceof TypeError);
      return { local: local.userRef, rejected };
    });
    assert.deepEqual({ ...observed, direct, unintended }, { local: 'same-origin', rejected: true, direct: 1, unintended: 0 });
  } finally {
    await browser?.close();
    await vite?.close();
    await Promise.all([auth, outside].filter(({ listening }) => listening).map((server) => new Promise((resolve) => server.close(resolve))));
  }
});

test('should load the actual SDK on a static conversation route and reach only configured endpoints', { timeout: 30000 }, async () => {
  const directory = await mkdtemp(path.join(tmpdir(), 'web-im-policy-'));
  const dist = path.join(directory, 'dist');
  let disallowedRequests = 0;
  const storage = createHttpServer((_request, response) => response.writeHead(200, { 'access-control-allow-origin': '*' }).end('storage ok'));
  const unrelated = createHttpServer((_request, response) => {
    disallowedRequests++;
    response.writeHead(200, { 'access-control-allow-origin': '*' }).end('unexpected');
  });
  let web;
  let browser;
  let gateway;
  const gatewaySockets = new Set();
  try {
    const keyFile = path.join(directory, 'gateway.key');
    const certificateFile = path.join(directory, 'gateway.pem');
    await promisify(execFile)('openssl', ['req', '-new', '-x509', '-newkey', 'rsa:2048', '-nodes', '-days', '1',
      '-subj', '/CN=127.0.0.1', '-addext', 'subjectAltName=IP:127.0.0.1', '-out', certificateFile, '-keyout', keyFile], { timeout: 5000 });
    gateway = createHttpsServer({ key: await readFile(keyFile), cert: await readFile(certificateFile) });
    gateway.on('upgrade', (request, socket) => {
      gatewaySockets.add(socket);
      socket.on('close', () => gatewaySockets.delete(socket));
      socket.on('error', () => socket.destroy());
      const accept = createHash('sha1').update(`${request.headers['sec-websocket-key']}258EAFA5-E914-47DA-95CA-C5AB0DC85B11`).digest('base64');
      socket.write(`HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: ${accept}\r\n\r\n`);
    });
    gateway.listen(0, '127.0.0.1');
    storage.listen(0, '127.0.0.1');
    unrelated.listen(0, '127.0.0.1');
    await Promise.all([gateway, storage, unrelated].map((server) => once(server, 'listening')));
    const gatewayOrigin = `wss://127.0.0.1:${gateway.address().port}`;
    const storageOrigin = `http://127.0.0.1:${storage.address().port}`;
    const unrelatedOrigin = `http://127.0.0.1:${unrelated.address().port}`;
    const assets = path.join(dist, 'assets');
    await mkdir(assets, { recursive: true });
    await Promise.all(['mp_sdk_wasm.js', 'mp_sdk_wasm_bg.wasm'].map((file) => copyFile(
      new URL(`../../../../sdk/bindings-wasm/pkg-web/${file}`, import.meta.url), path.join(assets, file),
    )));
    await writeFile(path.join(dist, 'index.html'), '<!doctype html><title>IM</title><script>window.inlineRan = true;</script>'
      + '<script type="module" src="/assets/policy-probe.js"></script>');
    await writeFile(path.join(assets, 'policy-probe.js'), `
      import init, { AuthManager, MessagingClient } from './mp_sdk_wasm.js';
      await init();
      const auth = new AuthManager(location.origin);
      const client = new MessagingClient(location.origin, auth);
      try {
        const scope = await client.getConfirmedImScope();
        const gateway = await new Promise((resolve) => {
          const socket = new WebSocket(${JSON.stringify(`${gatewayOrigin}/ws/integrated`)});
          socket.addEventListener('open', () => { socket.close(); resolve('opened'); }, { once: true });
          socket.addEventListener('error', () => resolve('failed'), { once: true });
        });
        const storage = await (await fetch(${JSON.stringify(storageOrigin)})).text();
        const unrelated = await fetch(${JSON.stringify(unrelatedOrigin)}).then(() => 'allowed', () => 'blocked');
        window.policyProbe = { scope, gateway, storage, unrelated, inlineRan: window.inlineRan === true };
      } finally { client.free(); auth.free(); }
    `);
    web = await createDockerAcceptanceWeb(dist, createHttpServer(), { gatewayOrigin, attachmentUploadOrigin: storageOrigin });
    web.listen(0, '127.0.0.1');
    await once(web, 'listening');
    browser = await launchTestBrowser();
    const page = await browser.newPage({ ignoreHTTPSErrors: true });
    const reply = await page.goto(`http://127.0.0.1:${web.address().port}/im/c/conv_${'a'.repeat(64)}`);
    assert.equal(reply.status(), 200);
    const result = await (await page.waitForFunction(() => window.policyProbe)).jsonValue();
    assert.deepEqual(result, { scope: null, gateway: 'opened', storage: 'storage ok', unrelated: 'blocked', inlineRan: false });
    assert.equal(disallowedRequests, 0);
  } finally {
    await browser?.close();
    for (const socket of gatewaySockets) socket.destroy();
    await Promise.all([web, gateway, storage, unrelated].filter((server) => server?.listening).map(
      (server) => new Promise((resolve) => server.close(resolve)),
    ));
    await rm(directory, { recursive: true, force: true });
  }
});

test('should_load_generated_wasm_and_reject_reserved_encryption_before_device_signing', { timeout: 60000 }, async () => {
  const server = await createServer({
    configFile: new URL('../vite.config.ts', import.meta.url).pathname,
    server: { host: '127.0.0.1', port: 0 },
  });
  await server.listen();
  let browser;
  try {
    browser = await launchTestBrowser();
    const page = await browser.newPage();
    await page.goto(`http://127.0.0.1:${server.httpServer.address().port}`);
    const modulePath = fileURLToPath(new URL('../../../../sdk/bindings-wasm/pkg-web/mp_sdk_wasm.js', import.meta.url));
    const result = await page.evaluate(async (moduleUrl) => {
      const wasm = await import(moduleUrl);
      await wasm.default();
      const auth = new wasm.AuthManager(location.origin);
      const client = new wasm.MessagingClient(location.origin, auth);
      let signatures = 0;
      let errorCode;
      try {
        await client.configureProtocolRuntimeFromPlatform(
          location.origin, '', '', undefined, new Uint8Array(32),
          () => { signatures++; return new Uint8Array(64); }, wasm.ImEncryption.E2ee,
        );
      } catch (error) { errorCode = error.code; }
      await client.disconnect();
      client.free();
      auth.free();
      return { errorCode, signatures, plainMode: wasm.ImEncryption.Plain };
    }, `/@fs${modulePath}`);
    assert.deepEqual(result, { errorCode: 9012, signatures: 0, plainMode: 0 });
  } finally {
    await browser?.close();
    await server.close();
  }
});

test('should_return_no_confirmed_scope_for_a_new_client_instance', { timeout: 60000 }, async () => {
  const server = await createServer({ configFile: new URL('../vite.config.ts', import.meta.url).pathname,
    server: { host: '127.0.0.1', port: 0 } });
  await server.listen();
  let browser;
  try {
    browser = await launchTestBrowser();
    const page = await browser.newPage();
    await page.goto(`http://127.0.0.1:${server.httpServer.address().port}`);
    const modulePath = fileURLToPath(new URL('../../../../sdk/bindings-wasm/pkg-web/mp_sdk_wasm.js', import.meta.url));
    const result = await page.evaluate(async (moduleUrl) => {
      const wasm = await import(moduleUrl);
      await wasm.default();
      const auth = new wasm.AuthManager(location.origin);
      const client = new wasm.MessagingClient(location.origin, auth);
      try { return await client.getConfirmedImScope(); }
      finally { client.free(); auth.free(); }
    }, `/@fs${modulePath}`);
    assert.equal(result, null);
  } finally { await browser?.close(); await server.close(); }
});

test('should_reject_scoped_user_discovery_on_an_unconfigured_client_without_sending_a_request', { timeout: 60000 }, async () => {
  const server = await createServer({ configFile: new URL('../vite.config.ts', import.meta.url).pathname, server: { host: '127.0.0.1', port: 0 } });
  await server.listen();
  let browser;
  try {
    browser = await launchTestBrowser();
    const page = await browser.newPage();
    const requests = [];
    page.on('request', (request) => { if (new URL(request.url()).pathname.startsWith('/oauth2/')) requests.push(request.url()); });
    await page.goto(`http://127.0.0.1:${server.httpServer.address().port}`);
    const modulePath = fileURLToPath(new URL('../../../../sdk/bindings-wasm/pkg-web/mp_sdk_wasm.js', import.meta.url));
    const kinds = await page.evaluate(async (url) => {
      const wasm = await import(url); await wasm.default();
      const auth = new wasm.AuthManager(location.origin), client = new wasm.MessagingClient(location.origin,auth);
      try {
        const results = await Promise.allSettled([client.searchImUsers('Bob',20),client.getImUserProfile('9007199254740993')]);
        return results.map((result) => result.status === 'rejected' ? result.reason.kind : 'unexpected success');
      } finally { client.free(); auth.free(); }
    }, `/@fs${modulePath}`);
    assert.deepEqual(kinds,['NotReady','NotReady']);
    assert.deepEqual(requests,[]);
  } finally { await browser?.close(); await server.close(); }
});
