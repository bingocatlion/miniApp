import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { createPrivateKey, createPublicKey, randomBytes, randomUUID, sign } from 'node:crypto';
import { once } from 'node:events';
import { createServer, request as httpRequest } from 'node:http';
import { signHostRequest } from '../host/server.mjs';

/** Sends fixture-only requests to the actual Auth process under its configured issuer. */
function authRequest(runtime, pathname, body, headers = {}) {
  return new Promise((resolve, reject) => {
    const request = httpRequest(`${runtime.origin}${pathname}`, {
      method: 'POST', headers: { ...headers, host: new URL(runtime.receipt.auth_issuer).host,
        'content-type': 'application/json', 'content-length': body.length },
    }, (response) => {
      const chunks = []; let length = 0;
      response.on('data', (chunk) => {
        length += chunk.length;
        if (length > 1024 * 1024) response.destroy(new Error('fixture Auth response exceeded limit'));
        else chunks.push(chunk);
      });
      response.on('error', reject);
      response.on('end', () => {
        try { resolve({ status: response.statusCode, envelope: JSON.parse(Buffer.concat(chunks).toString()) }); }
        catch { reject(new Error('fixture Auth returned invalid JSON')); }
      });
    });
    request.setTimeout(5000, () => request.destroy(new Error('fixture Auth timed out')));
    request.on('error', reject); request.end(body);
  });
}

/** Enrolls three synthetic devices with real HostSignature, Ed25519 and native login contracts. */
export async function enroll(runtime, user) {
  const seed = randomBytes(32);
  const privateKey = createPrivateKey({ key: Buffer.concat([Buffer.from('302e020100300506032b657004220420', 'hex'), seed]), format: 'der', type: 'pkcs8' });
  const publicKey = Buffer.from(createPublicKey(privateKey).export({ format: 'jwk' }).x, 'base64url');
  const signed = async (pathname, value) => {
    const body = Buffer.from(JSON.stringify(value));
    const headers = signHostRequest({ method: 'POST', pathname, timestamp: String(Math.floor(Date.now() / 1000)), body,
      hostKeyId: runtime.receipt.host_key, hostSigningKey: runtime.receipt.host_signing_key_hex });
    const response = await authRequest(runtime, pathname, body, headers);
    assert.equal(response.status, 200, `signed fixture ${pathname} HTTP status`);
    assert.equal(response.envelope.code, 0, `signed fixture ${pathname} result`);
    return response.envelope.data;
  };
  const registered = await signed('/v1/dist/device:register', { device: `group-probe-${randomUUID()}`,
    public_key: publicKey.toString('base64url'), platform: 'web', sdk: 'native-group-acceptance' });
  const challenge = await signed('/oauth2/device:challenge', { device_key_ref: registered.device_key_ref });
  const signature = sign(null, Buffer.concat([Buffer.from(challenge.challenge, 'base64url'), Buffer.from(runtime.receipt.auth_issuer)]), privateKey);
  const session = await signed('/oauth2/device:session', { device_key_ref: registered.device_key_ref,
    challenge: challenge.challenge, signature: signature.toString('base64url') });
  const login = await authRequest(runtime, '/oauth2/native:login', Buffer.from(JSON.stringify({ login_id: user.login_id, password: user.password })),
    { authorization: `Device ${session.device_session}` });
  assert.equal(login.status, 200, 'native fixture login HTTP status');
  assert.equal(login.envelope.code, 0, 'native fixture login result');
  assert.equal(login.envelope.data.user_ref, user.user_ref);
  return { device_session: session.device_session, signing_seed: seed.toString('hex'), noise_key: randomBytes(32).toString('hex') };
}

/** Preserves the virtual Auth issuer for the SDK's fixed credential endpoint on loopback HTTP. */
export async function credentialProxy(runtime, wireEndpoint, { allowDeviceLogout = false } = {}) {
  if (wireEndpoint !== undefined) {
    const gateway = new URL(wireEndpoint);
    if (gateway.protocol !== 'wss:' || gateway.hostname !== '127.0.0.1' || gateway.pathname !== '/ws/integrated') {
      throw new Error('fixture gateway must be a loopback Wire2 endpoint');
    }
  }
  const server = createServer(async (request, response) => {
    const credentials = request.url === '/oauth2/im:credentials';
    const logout = allowDeviceLogout && request.url === '/oauth2/session:logout';
    if (request.method !== 'POST' || (!credentials && !logout)) {
      response.writeHead(404); response.end(); return;
    }
    try {
      const chunks = []; let size = 0;
      for await (const chunk of request) {
        size += chunk.length;
        if (size > 4096) throw new Error('fixture credential request exceeded limit');
        chunks.push(chunk);
      }
      const headers = {};
      for (const name of ['authorization', 'x-device-session', 'x-sdk-version', 'x-wire2-device-key', 'x-wire2-device-proof']) {
        if (typeof request.headers[name] === 'string') headers[name] = request.headers[name];
      }
      const pathname = credentials ? '/oauth2/im:credentials' : '/oauth2/session:logout';
      const result = await authRequest(runtime, pathname, Buffer.concat(chunks), headers);
      // The same Auth token and certificate are accepted by both fixture nodes.
      if (credentials && wireEndpoint && result.envelope.code === 0) result.envelope.data.endpoint = wireEndpoint;
      response.writeHead(result.status, { 'content-type': 'application/json', 'cache-control': 'no-store' });
      response.end(JSON.stringify(result.envelope));
    } catch {
      response.writeHead(502, { 'content-type': 'application/json' }); response.end('{"code":502}');
    }
  });
  server.listen(0, '127.0.0.1'); await once(server, 'listening');
  return { origin: `http://127.0.0.1:${server.address().port}`,
    async stop() { await new Promise((resolve) => server.close(resolve)); } };
}

/** Runs the already built probe without command-line secrets or any implicit Cargo/WASM build. */
export async function runProbe(binary, input, certificate, probe = 'native-group-operations') {
  const child = spawn(binary, [], { stdio: ['pipe', 'pipe', 'pipe'], env: { ...process.env, SSL_CERT_FILE: certificate } });
  let output = '', error = '';
  child.stdout.on('data', (chunk) => { output += chunk; });
  child.stderr.on('data', (chunk) => { error += chunk; });
  child.stdin.end(JSON.stringify(input));
  const [code] = await once(child, 'exit');
  assert.equal(code, 0, error.slice(-2000));
  const receipt = JSON.parse(output.trim());
  assert.equal(receipt.probe, probe);
  return receipt;
}
