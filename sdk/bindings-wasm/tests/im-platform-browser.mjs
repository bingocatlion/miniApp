// Opens the generated Web SDK against the real local Auth and WSS services.
import { createHash, X509Certificate } from 'node:crypto';
import { readFile } from 'node:fs/promises';
import http from 'node:http';
import path from 'node:path';
import { createInterface } from 'node:readline';
import { launchChrome, closeBrowser } from '../examples/real-backend-web-harness.mjs';

const page = String.raw`<!doctype html><meta charset="utf-8"><script type="module">
const sleep = milliseconds => new Promise(resolve => setTimeout(resolve, milliseconds));
try {
  const wasm = await import('/mp_sdk_wasm.js');
  await wasm.default();
  const { wireAppRef, deviceSession, appAccessToken, noisePrivateKey, signingPrivateKey } =
    await (await fetch('/fixture')).json();
  const decodeHex = hex => Uint8Array.from(hex.match(/../g), value => parseInt(value, 16));
  const signingKey = await crypto.subtle.importKey(
    'pkcs8', decodeHex('302e020100300506032b657004220420' + signingPrivateKey),
    'Ed25519', false, ['sign'],
  );
  const auth = new wasm.AuthManager(location.origin);
  const client = new wasm.MessagingClient(location.origin, auth);
  let signatures = 0;
  const sign = async input => {
    signatures++;
    return new Uint8Array(await crypto.subtle.sign('Ed25519', signingKey, input));
  };
  let reservedError;
  try {
    await client.configureProtocolRuntimeFromPlatform(
      'invalid', '', '', undefined, new Uint8Array(), sign, wasm.ImEncryption.E2ee,
    );
  } catch (error) {
    reservedError = error;
  }
  if (reservedError?.code !== 9012 || signatures !== 0) throw new Error('reserved mode must reject before signing');

  await client.configureProtocolRuntimeFromPlatform(
    location.origin, wireAppRef, deviceSession, appAccessToken,
    decodeHex(noisePrivateKey), sign, wasm.ImEncryption.Plain,
  );
  if (signatures === 0) throw new Error('first connection must use a device proof');
  const until = Date.now() + 5000;
  let expiries;
  do {
    expiries = await (await fetch('/expiries')).json();
    // A further exchange gives the previous credential time to reach the gateway.
    if (expiries.length >= 3) break;
    await sleep(25);
  } while (Date.now() < until);
  if (expiries.length < 3 || expiries[1] <= expiries[0]) throw new Error('credential was not renewed');
  await client.registerPushToken(wasm.ImPushTokenProvider.Fcm, 'browser-platform-device-test');
  await client.disconnect();
  const afterDisconnect = signatures;
  await sleep(1200);
  if (signatures !== afterDisconnect) throw new Error('device signer called after disconnect');
  await fetch('/result', {
    method: 'POST',
    body: JSON.stringify({ initialExpiry: expiries[0], renewedExpiry: expiries[1], signatures }),
  });
} catch (error) {
  await fetch('/result', { method: 'POST', body: JSON.stringify({ error: String(error?.message ?? error) }) });
}
</script>`;

const hostPage = String.raw`<!doctype html><meta charset="utf-8"><script type="module">
const sleep = milliseconds => new Promise(resolve => setTimeout(resolve, milliseconds));
const check = (condition, message) => { if (!condition) throw new Error(message); };
let stage = 'load';
try {
  const wasm = await import('/mp_sdk_wasm.js');
  await wasm.default();
  const fixture = await (await fetch('/fixture')).json();
  const fromHex = hex => Uint8Array.from(hex.match(/../g), byte => parseInt(byte, 16));
  const signingKey = await crypto.subtle.importKey(
    'pkcs8', fromHex('302e020100300506032b657004220420' + fixture.signingPrivateKey),
    'Ed25519', false, ['sign'],
  );
  let signatures = 0;
  stage = 'create';
  const sdk = await wasm.MpSdk.create({
    baseUrl: location.origin, hostKey: fixture.hostKey, hostSecret: fixture.hostSecret,
    storageRoot: 'mp-sdk-host-fixture', deviceId: 'browser-host-device',
    im: { wireAppRef: fixture.wireAppRef, noisePrivateKey: fromHex(fixture.noisePrivateKey) },
  }, {
    devicePublicKey: fromHex(fixture.signingPublicKey),
    async signDevice(input) {
      signatures++;
      return new Uint8Array(await crypto.subtle.sign('Ed25519', signingKey, input));
    },
  });
  check(sdk.readiness().foundation === 'ready', 'host foundation is not ready');
  const { appId } = fixture;
  stage = 'prepare';
  const plan = await sdk.prepareLaunch(appId);
  check(plan.allowed && plan.app_id === appId && plan.ticket, 'launch plan is incomplete');
  sdk.verifyLaunchTicket(plan.ticket, appId);
  stage = 'bind';
  const bound = await sdk.bindApp(appId, plan.ticket, fixture.hostUserToken);
  check(bound.readiness().account === 'authenticated', 'device account is not bound');
  stage = 'refresh';
  const rotationBytes = crypto.getRandomValues(new Uint8Array(32));
  // This fixture Auth route accepts the signed challenge and reuses its seeded device receipt.
  const refreshed = 'mphu_' + btoa(String.fromCharCode(...rotationBytes))
    .replaceAll('+', '-').replaceAll('/', '_').replaceAll('=', '');
  const beforeRefresh = signatures;
  await Promise.all([sdk.updateHostUserToken(refreshed), sdk.updateHostUserToken(refreshed)]);
  const hostRefreshProofs = signatures - beforeRefresh;
  check(hostRefreshProofs === 1, 'concurrent host refresh must use one signed challenge');
  check(bound.readiness().account === 'authenticated', 'host refresh invalidated the bound app');
  stage = 'request';
  const envelope = { v: 1, appId, ticket: plan.ticket, rid: fixture.requestId };
  const expectRequestFailure = async (url, code) => {
    try {
      await sdk.bridgeInvoke('MPRequest', 'MPRequest.request', JSON.stringify({
        __mp: envelope, url, method: 'POST', data: { attempt: 1 }, timeout_ms: 5000,
      }), appId);
      throw new Error('developer request unexpectedly succeeded');
    } catch (error) {
      check(error.code === code && error.request_id === fixture.requestId,
        'unexpected request failure ' + JSON.stringify(error));
      check(error.retryable === (code === 9001), 'unexpected request retryability');
      return error.code;
    }
  };
  const wrongPort = new URL(fixture.requestUrl);
  wrongPort.port = wrongPort.port === '443' ? '444' : '443';
  await expectRequestFailure(wrongPort.href, 3416);
  const offlineRequestCode = await expectRequestFailure(fixture.requestUrl, 9001);
  stage = 'watch';
  const data = JSON.stringify({ __mp: envelope });
  try {
    await sdk.bridgeInvoke('MPUpdate', 'MPUpdate.watch', data, 'other-app');
    throw new Error('bridge accepted a different container app ID');
  } catch (error) {
    check(error.code === 1302 && error.request_id === fixture.requestId,
      'bridge must identify the mismatched app ID request');
  }
  const { sub } = JSON.parse(await sdk.bridgeInvoke('MPUpdate', 'MPUpdate.watch', data, appId));
  const packets = [];
  const subscription = sdk.bridgeSubscribe('MPUpdate', plan.ticket, event => packets.push(JSON.parse(event)), appId);
  const waitFor = async predicate => {
    const until = Date.now() + 6000;
    do {
      if (packets.some(predicate)) return;
      await sleep(10);
    } while (Date.now() < until);
    throw new Error('missing bridge callback');
  };
  await waitFor(packet => packet.payload?.vector?.connection === 'offline');
  stage = 'connect';
  await bound.connectIm();
  await waitFor(packet => packet.payload?.vector?.connection === 'online' && packet.payload?.vector?.im === 'caught_up');
  check(bound.readiness().connection === 'online', 'bound IM is not online');
  check(packets.every((packet, index) => packet.sub === sub && packet.seq === index + 1),
    'watch ID and sequence must stay scoped to this subscription');
  stage = 'push';
  await bound.registerPushToken(wasm.ImPushTokenProvider.Fcm, 'browser-bound-host-notification');
  const pushOwners = async () => {
    const response = await fetch('/fixture/push-owners', { cache: 'no-store' });
    check(response.ok, 'could not read the active push owner count');
    return await response.json();
  };
  const registeredPushOwners = await pushOwners();
  check(registeredPushOwners === 1, 'registration must create a device push owner');
  stage = 'close';
  sdk.closeLaunchTicket(plan.ticket, appId);
  await waitFor(packet => packet.type === 'end' && packet.sub === sub);
  subscription.cancel();
  subscription.free();
  stage = 'logout';
  await sdk.onHostLogout();
  const accountAfterLogout = sdk.readiness().account;
  check(accountAfterLogout === 'unbound', 'logout did not clear the host account');
  const loggedOutPushOwners = await pushOwners();
  check(loggedOutPushOwners === 0, 'logout must remove the device push owner');
  try {
    await bound.registerPushToken(wasm.ImPushTokenProvider.Fcm, 'browser-bound-host-notification');
    throw new Error('logged out app accepted a push token');
  } catch (error) {
    check(error.code === 9010, 'logged out app must reject push registration with 9010');
  }
  try {
    await sdk.updateHostUserToken(refreshed);
    throw new Error('logged out host accepted a credential refresh');
  } catch (error) {
    check(error.code === 9011, 'logged out host must reject refresh with 9011');
  }
  await sdk.shutdown();
  try {
    bound.readiness();
    throw new Error('app session outlived the host');
  } catch (error) {
    check(error.code === 9010, 'closed host must reject with 9010');
  }
  check(signatures >= 2, 'device challenge and Wire2 proof must both be signed');
  await fetch('/result', { method: 'POST', body: JSON.stringify({
    signatures, packets: packets.length, offlineRequestCode, hostRefreshProofs,
    accountAfterLogout, registeredPushOwners, loggedOutPushOwners,
  }) });
} catch (error) {
  await fetch('/result', { method: 'POST', body: JSON.stringify({ stage, code: error?.code, error: error?.message }) });
}
</script>`;

const lines = createInterface({ input: process.stdin, crlfDelay: Infinity });
const first = await lines[Symbol.asyncIterator]().next();
lines.close();
process.stdin.pause();
if (first.done) throw new Error('missing platform IM fixture');
const { authOrigin, certificate, ...fixture } = JSON.parse(first.value);
const packageDir = process.env.MP_TEST_WASM_IM_PLATFORM_PKG;
const [javascript, wasm, certificateBytes] = await Promise.all([
  readFile(path.join(packageDir, 'mp_sdk_wasm.js')),
  readFile(path.join(packageDir, 'mp_sdk_wasm_bg.wasm')),
  readFile(certificate),
]);
const spki = new X509Certificate(certificateBytes).publicKey.export({ type: 'spki', format: 'der' });
const certificatePin = createHash('sha256').update(spki).digest('base64');
const expiries = [];
const hostBridge = fixture.scenario === 'hostBridge';
const authPaths = new Set(['/oauth2/im:credentials']);
if (hostBridge) {
  for (const path of ['/v1/dist/device:register', '/v1/dist/launch:check',
    '/oauth2/device:challenge', '/oauth2/device:session', '/oauth2/authorize', '/oauth2/token']) authPaths.add(path);
}
const authHeaders = ['authorization', 'content-type', 'x-device-session',
  'x-sdk-version', 'x-wire2-device-key', 'x-wire2-device-proof', 'x-host-key',
  'x-host-ts', 'x-host-sign', 'x-device-sign', 'x-device-ts', 'x-request-id'];
let finish;
const finished = new Promise(resolve => { finish = resolve; });
const responses = new Map([
  ['/', ['text/html; charset=utf-8', hostBridge ? hostPage : page]],
  ['/mp_sdk_wasm.js', ['text/javascript', javascript]],
  ['/mp_sdk_wasm_bg.wasm', ['application/wasm', wasm]],
]);

// Only the selected scenario's auth routes share the page's origin.
const server = http.createServer(async (request, response) => {
  try {
    if (authPaths.has(request.url) && request.method === 'POST') {
      const chunks = [];
      for await (const chunk of request) chunks.push(chunk);
      const headers = {};
      for (const name of authHeaders) {
        if (request.headers[name]) headers[name] = request.headers[name];
      }
      const upstream = await fetch(new URL(request.url, authOrigin), {
        method: 'POST', headers, body: Buffer.concat(chunks), redirect: 'error',
      });
      const body = await upstream.text();
      if (!hostBridge && upstream.ok) {
        const token = JSON.parse(body).data.protocol_token;
        const expiry = JSON.parse(Buffer.from(token.split('.')[1], 'base64url')).exp;
        expiries.push(expiry);
      }
      response.writeHead(upstream.status, { 'content-type': 'application/json' }).end(body);
    } else if (hostBridge && request.method === 'GET' && request.url === '/fixture/push-owners') {
      const upstream = await fetch(new URL(request.url, authOrigin), { redirect: 'error' });
      response.writeHead(upstream.status, { 'content-type': 'application/json', 'cache-control': 'no-store' })
        .end(await upstream.text());
    } else if (request.url === '/fixture') {
      response.writeHead(200, { 'content-type': 'application/json', 'cache-control': 'no-store' })
        .end(JSON.stringify(fixture));
    } else if (request.url === '/expiries') {
      response.writeHead(200, { 'content-type': 'application/json' }).end(JSON.stringify(expiries));
    } else if (request.url === '/result' && request.method === 'POST') {
      const chunks = [];
      for await (const chunk of request) chunks.push(chunk);
      const result = JSON.parse(Buffer.concat(chunks));
      response.writeHead(200).end();
      finish(result);
    } else if (responses.has(request.url)) {
      const [type, body] = responses.get(request.url);
      response.writeHead(200, { 'content-type': type }).end(body);
    } else {
      response.writeHead(404).end();
    }
  } catch {
    response.writeHead(502).end();
    finish({ error: 'platform browser fixture route failed' });
  }
});

let browser;
let result;
const deadline = setTimeout(() => finish({ error: 'platform browser fixture timed out' }), 15000);
try {
  await new Promise(resolve => server.listen(0, '127.0.0.1', resolve));
  browser = await launchChrome(`http://127.0.0.1:${server.address().port}/`, [
    `--ignore-certificate-errors-spki-list=${certificatePin}`,
  ]);
  result = await finished;
} finally {
  clearTimeout(deadline);
  await closeBrowser(browser);
  server.closeAllConnections();
  await new Promise(resolve => server.close(resolve));
}
process.stdout.write(`WASM_PLATFORM_RESULT ${JSON.stringify(result)}\n`);
