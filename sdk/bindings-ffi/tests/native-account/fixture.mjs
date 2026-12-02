// Exercises a generated host binding against a signed loopback Auth fixture.
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { createHash, createHmac, createPublicKey, hkdfSync, randomBytes, verify } from 'node:crypto';
import { mkdtemp, rm } from 'node:fs/promises';
import { createServer } from 'node:http';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

const [executable, ...args] = process.argv.slice(2);
assert.ok(executable, 'pass a compiled Swift or Kotlin probe');
const app = 'mp_app_01K99YKXYVF3ER0CQ2VP4SH0ZZ';
const user = 'mp_usr_01K99YKXYVF3ER0CQ2VP4SH0ZZ';
const device = 'mp_dk_0000000000000000000000000V';
const login = 'fixture@example.org';
const password = 'fixture-password';
const host = 'hk_' + 'A'.repeat(24);
const secret = 'A'.repeat(43);
const signKey = Buffer.from(hkdfSync('sha256', secret, host, 'mp-host-sign-v1', 32));
const expiresAfter = seconds => new Date(Date.now() + seconds * 1_000).toISOString();
const token = prefix => `${prefix}_${randomBytes(32).toString('base64url')}`;
const routes = [
  '/v1/dist/device:register', '/oauth2/device:challenge', '/oauth2/device:session',
  '/oauth2/native:otp', '/oauth2/native:otp', '/oauth2/native:register',
  '/v1/dist/launch:check', '/oauth2/session:logout',
  '/oauth2/device:challenge', '/oauth2/device:session', '/oauth2/native:login',
  '/oauth2/native:otp', '/oauth2/native:login', '/oauth2/session:logout',
];
let index = 0;
let publicKey, challenge, session, fixtureError;

const server = createServer(async (request, response) => {
  const send = (status, body) => response.writeHead(status, { 'content-type': 'application/json' }).end(JSON.stringify(body));
  const ok = data => send(200, { code: 0, data });
  const issue = bound => {
    session = token('mpdv');
    return ok({ device_session: session, expires_in: 86400, ...(bound ? { user_ref: user } : {}) });
  };
  try {
    const step = index++;
    assert.equal(request.method, 'POST');
    assert.equal(request.url, routes[step]);
    const chunks = [];
    for await (const chunk of request) chunks.push(chunk);
    const raw = Buffer.concat(chunks);
    const body = JSON.parse(raw);
    if (request.url.startsWith('/oauth2/native:') || request.url === '/oauth2/session:logout') {
      assert.equal(request.headers.authorization, `Device ${session}`);
      assert.equal(request.headers['x-host-sign'], undefined);
    } else {
      const bodyHash = createHash('sha256').update(raw).digest('hex');
      const signatureInput = ['POST', request.url, '', request.headers['x-host-ts'], bodyHash].join('\n');
      assert.equal(request.headers['x-host-key'], host);
      assert.equal(request.headers['x-host-sign'], createHmac('sha256', signKey).update(signatureInput).digest('hex'));
      assert.equal(request.headers['x-request-id'], body.request_id);
    }
    switch (request.url) {
      case '/v1/dist/device:register':
        publicKey = createPublicKey({ format: 'jwk', key: { kty: 'OKP', crv: 'Ed25519', x: body.public_key } });
        return ok({ device_key_ref: device, manifest_token: token('mpmt'), manifest_token_expires_at: expiresAfter(30 * 86400) });
      case '/oauth2/device:challenge':
        assert.equal(body.device_key_ref, device);
        challenge = randomBytes(32);
        return ok({ challenge: challenge.toString('base64url'), expires_in: 60 });
      case '/oauth2/device:session':
        assert.equal(body.device_key_ref, device);
        assert.equal(body.challenge, challenge.toString('base64url'));
        assert.equal(body.host_user_token, undefined);
        assert.ok(verify(null, Buffer.concat([challenge, Buffer.from('https://127.0.0.1')]), publicKey,
          Buffer.from(body.signature, 'base64url')));
        return issue(false);
      case '/oauth2/native:otp':
        assert.deepEqual(body, { login_id: login, purpose: step === 11 ? 'login' : 'register' });
        if (step === 3) return send(429, { code: 1005 });
        return ok({ expires_in: 600 });
      case '/oauth2/native:register':
        assert.deepEqual(body, { login_id: login, login_id_kind: 'email', password, otp: '012345' });
        return issue(true);
      case '/oauth2/native:login':
        if (step === 10) {
          assert.deepEqual(body, { login_id: login, password });
          return send(401, { code: 1104 });
        }
        assert.deepEqual(body, { login_id: login, otp: '032145' });
        return issue(true);
      case '/v1/dist/launch:check':
        return ok({ allowed: true, app_id: app, path: 'pages/index', launch_ticket: token('mplt'),
          ticket_expires_at: expiresAfter(86400), scopes: [], capabilities: [],
          allowed_domains: { request: [], upload: [], download: [], socket: [] } });
      case '/oauth2/session:logout':
        assert.deepEqual(body, {});
        session = undefined;
        return ok({});
      default:
        assert.fail('unrecognized fixture route');
    }
  } catch (error) {
    fixtureError ??= error;
    response.writeHead(500).end();
  }
});

const storage = await mkdtemp(join(tmpdir(), 'mp-native-account-probe-'));
try {
  await new Promise((resolve, reject) => {
    server.once('error', reject);
    server.listen(0, '127.0.0.1', resolve);
  });
  const child = spawn(executable, [...args, `http://127.0.0.1:${server.address().port}`, storage],
    { stdio: 'inherit', timeout: 30_000 });
  const result = await new Promise((resolve, reject) => {
    child.once('error', reject);
    child.once('exit', (code, signal) => resolve({ code, signal }));
  });
  if (fixtureError) throw fixtureError;
  assert.deepEqual(result, { code: 0, signal: null });
  assert.equal(index, routes.length);
  console.log(`Verified ${index} native account requests, including rate limit, OTP login and session rotation`);
} finally {
  server.close();
  await rm(storage, { recursive: true, force: true });
}
