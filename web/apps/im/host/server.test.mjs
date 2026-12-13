import assert from 'node:assert/strict';
import { createHash, createHmac } from 'node:crypto';
import { createServer as createMockServer, request as httpRequest } from 'node:http';
import { after, before, test } from 'node:test';
import { createImAuthHostServer, signHostRequest } from './server.mjs';

const config = {
  webOrigin: 'http://127.0.0.1:4173',
  authOrigin: 'http://127.0.0.1:4181',
  distOrigin: 'http://127.0.0.1:4181',
  authIssuer: 'http://127.0.0.1:4181',
  wireAppRef: 'mp_h_web_fixture',
  hostKeyId: 'host-key-test',
  hostSigningKey: Buffer.from('0123456789abcdef'.repeat(2)).toString('hex'),
};

let hostServer;
let mockServer;
let hostOrigin;
let upstreamOrigin;
let calls;

before(async () => {
  calls = [];
  mockServer = createMockServer(async (request, response) => {
    const body = await readBody(request);
    const url = new URL(request.url, config.authOrigin);
    calls.push({ url: url.pathname, query: url.search.slice(1), method: request.method, headers: request.headers,
      body: body ? JSON.parse(body) : undefined });
    const data = url.pathname === '/v1/dist/device:register'
      ? { device_key_ref: 'device-ref' }
      : url.pathname === '/oauth2/device:challenge'
        ? { challenge: 'AQID', expires_in: 60 }
        : url.pathname === '/oauth2/device:session'
          ? { device_session: 'mpdv_example', expires_in: 86_400 }
          : url.pathname === '/oauth2/session'
            ? { device_key_ref: 'device-ref', expires_at: '2099-01-01T00:00:00Z' }
            : url.pathname === '/oauth2/native:login'
              ? { user_ref: 'mp_usr_example' }
              : {};
    response.writeHead(200, { 'content-type': 'application/json' });
    response.end(JSON.stringify({ code: 0, data }));
  });
  const mockAddress = await listen(mockServer);
  const origin = `http://127.0.0.1:${mockAddress.port}`;
  upstreamOrigin = origin;
  hostServer = createImAuthHostServer({
    config: { ...config, authOrigin: origin, distOrigin: origin, authIssuer: origin },
    fetchImpl: fetch,
  });
  const address = await listen(hostServer);
  hostOrigin = `http://127.0.0.1:${address.port}`;
});

after(async () => {
  await close(hostServer);
  await close(mockServer);
});

test('should_match_the_shared_host_signature_vector', () => {
  const signature = signHostRequest({
    method: 'POST',
    pathname: '/v1/dist/test%2Fpath',
    timestamp: '1795587200',
    body: Buffer.from(''),
    hostKeyId: 'hk_fixture',
    hostSigningKey: config.hostSigningKey,
  });
  assert.equal(signature['x-host-sign'], '425495f102d55b10826b34cd0a356f7900c57b748a34d469f78eb9e987f6a2f7');
});

test('should forward browser push to the configured gateway with only its device authority and subscription', async () => {
  const received = [];
  const publicKey = 'BA' + 'A'.repeat(85);
  const gateway = 'https://im-gateway.example.test';
  const server = createImAuthHostServer({
    config: { ...config, webPushGatewayOrigin: gateway },
    fetchImpl: async (url, request) => {
      received.push({ url, request, body: JSON.parse(request.body) });
      return Response.json({ publicKey, enabled: false, version: null, privateKey: 'private' });
    },
  });
  const address = await listen(server);
  try {
    const response = await fetch(`http://127.0.0.1:${address.port}/api/im-auth/web-push/subscription`, {
      method: 'POST', headers: { origin: config.webOrigin, 'content-type': 'application/json' },
      body: JSON.stringify({ action: 'status', deviceSession: 'mpdv_example', appRef: 'foreign-app', userId: 'other-account' }),
    });
    assert.equal(response.status, 200);
    assert.match(response.headers.get('cache-control'), /no-store/);
    assert.deepEqual(await response.json(), { publicKey, enabled: false, version: null });
    assert.equal(received.length, 1);
    assert.equal(received[0].url, `${gateway}/api/v1/web-push/subscription`);
    assert.equal(received[0].request.headers.authorization, 'Device mpdv_example');
    assert.equal(received[0].request.redirect, 'error');
    assert.deepEqual(received[0].body, { appRef: config.wireAppRef, action: 'status' });
  } finally {
    await close(server);
  }
});

test('should_proxy_own_device_management_without_host_authority_or_disclosing_device_secrets', async () => {
  const device = 'mp_dk_00000000000000000000000001';
  const revision = '2026-12-04T08:00:00.123456Z';
  const calls = [];
  const server = createImAuthHostServer({ config, fetchImpl: async (url, request) => {
    calls.push({ url, method: request.method, authorization: request.headers.authorization,
      hostSignature: request.headers['x-host-sign'], body: request.body && JSON.parse(request.body) });
    return Response.json({ code: 0, data: request.method === 'GET' ? { devices: [{ device_key_ref: device,
      is_current: false, platform: 'web', revision, last_registered_at: '2026-12-04T08:00:00Z', token_hash: 'private' }] } : {} });
  } });
  const address = await listen(server);
  const send = (name, body) => fetch(`http://127.0.0.1:${address.port}/api/im-auth/sessions/${name}`, {
    method: 'POST', headers: { origin: config.webOrigin, 'content-type': 'application/json' },
    body: JSON.stringify({ deviceSession: 'mpdv_example', ...body }),
  });
  try {
    const list = await send('devices', { userRef: 'must-not-be-forwarded' });
    assert.equal(list.status, 200);
    assert.deepEqual(await list.json(), { devices: [{ deviceKeyRef: device, isCurrent: false,
      platform: 'web', revision, lastRegisteredAt: '2026-12-04T08:00:00Z' }] });
    const revoke = await send('remove-device', { deviceKeyRef: device, revision, userRef: 'must-not-be-forwarded' });
    assert.equal(revoke.status, 200);
    assert.equal(calls.length, 2);
    assert.deepEqual(calls, [
      { url: `${config.authOrigin}/oauth2/session/devices`, method: 'GET', authorization: 'Device mpdv_example', hostSignature: undefined, body: undefined },
      { url: `${config.authOrigin}/oauth2/session/devices:logout`, method: 'POST', authorization: 'Device mpdv_example', hostSignature: undefined, body: { device_key_ref: device, revision } },
    ]);
  } finally {
    await close(server);
  }
});

test('should_preserve_the_public_otp_requirement_and_forward_login_codes_on_the_device_credential', async () => {
  const seen = [];
  const server = createImAuthHostServer({ config, fetchImpl: async (url, request) => {
    const body = request.body && JSON.parse(request.body);
    seen.push({ url, body, authorization: request.headers.authorization });
    if (request.method === 'GET') return Response.json({ data: { device_key_ref: 'device-ref' } });
    if (body.password) {
      return Response.json({ code: 1104, message: 'OTP is required', details: { hidden: 'drop this' } }, { status: 401 });
    }
    return url.endsWith('/oauth2/native:otp')
      ? Response.json({ data: { queued: true, expires_in: 600 } })
      : Response.json({ data: { user_ref: 'mp_usr_recovered' } });
  } });
  try {
    const address = await listen(server);
    const root = `http://127.0.0.1:${address.port}/api/im-auth/sessions`;
    const headers = { origin: config.webOrigin, 'content-type': 'application/json' };
    const input = { deviceSession: 'mpdv_fixture', loginId: 'alice@example.test' };
    const post = (path, details) => fetch(`${root}/${path}`, { method: 'POST', headers,
      body: JSON.stringify({ ...input, ...details }) });
    const password = await post('native-login', { password: 'local_only' });
    assert.equal(password.status, 401);
    assert.deepEqual(await password.json(), { error: 'OTP is required', code: 1104 });
    const delivery = await post('native-otp', { purpose: 'login' });
    assert.deepEqual(await delivery.json(), { queued: true, expiresIn: 600 });
    const restored = await post('native-login', { otp: '012345' });
    assert.deepEqual(await restored.json(), { userRef: 'mp_usr_recovered' });
    assert.deepEqual(seen.map(({ body }) => body), [
      undefined,
      { login_id: input.loginId, password: 'local_only' },
      { login_id: input.loginId, purpose: 'login' },
      { login_id: input.loginId, otp: '012345' },
    ]);
    assert.ok(seen.every(({ authorization }) => authorization === 'Device mpdv_fixture'));
  } finally {
    await close(server);
  }
});

test('should_use_the_native_auth_contract_for_registration_and_return_only_public_results', async () => {
  const seen = [];
  const server = createImAuthHostServer({ config, fetchImpl: async (url, options) => {
    seen.push({ url, headers: options.headers, body: JSON.parse(options.body) });
    if (url.endsWith('/oauth2/native:otp')) {
      return Response.json({ data: { queued: true, expires_in: 600, internal_field: 'discard' } });
    }
    return Response.json({ data: { user_ref: 'mp_usr_new', username: 'r51ea720246d1e44' } });
  } });
  try {
    const address = await listen(server);
    const root = `http://127.0.0.1:${address.port}/api/im-auth/sessions`;
    const headers = { origin: config.webOrigin, 'content-type': 'application/json' };
    const input = { deviceSession: 'mpdv_new', loginId: 'new@example.test' };
    const issued = await fetch(`${root}/native-otp`, { method: 'POST', headers,
      body: JSON.stringify({ ...input, purpose: 'register' }) });
    assert.equal(issued.status, 200);
    assert.equal(issued.headers.get('cache-control'), 'no-store');
    assert.deepEqual(await issued.json(), { queued: true, expiresIn: 600 });
    const registration = await fetch(`${root}/native-register`, { method: 'POST', headers,
      body: JSON.stringify({ ...input, loginIdKind: 'email', password: 'test_password', otp: '012345' }) });
    assert.equal(registration.status, 200);
    assert.equal(registration.headers.get('cache-control'), 'no-store');
    assert.deepEqual(await registration.json(), { userRef: 'mp_usr_new', username: 'r51ea720246d1e44' });
    assert.deepEqual(seen.map(({ url, body }) => ({ url, body })), [
      { url: `${config.authOrigin}/oauth2/native:otp`, body: { login_id: input.loginId, purpose: 'register' } },
      { url: `${config.authOrigin}/oauth2/native:register`, body: {
        login_id: input.loginId, login_id_kind: 'email', password: 'test_password', otp: '012345',
      } },
    ]);
    for (const call of seen) {
      assert.equal(call.headers.authorization, 'Device mpdv_new');
      assert.equal(call.headers['x-host-key'], undefined);
    }
  } finally {
    await close(server);
  }
});

test('should_inspect_the_native_device_session_using_the_existing_auth_contract_without_host_secrets_in_the_response', async () => {
  const seen = [];
  const server = createImAuthHostServer({ config, fetchImpl: async (url, options) => {
    seen.push({ url, headers: options.headers, method: options.method, body: options.body });
    return Response.json({ data: { device_key_ref:'device-ref',user_ref:'mp_usr_example',expires_at:'2026-12-03T00:00:00.000Z' } });
  } });
  try {
    const address = await listen(server);
    const response = await fetch(`http://127.0.0.1:${address.port}/api/im-auth/sessions/inspect`, {
      method:'POST',headers:{origin:config.webOrigin,'content-type':'application/json'},body:JSON.stringify({deviceSession:'mpdv_inspection'}),
    });
    assert.equal(response.status,200);
    assert.deepEqual(await response.json(),{deviceKeyRef:'device-ref',userRef:'mp_usr_example',expiresAt:'2026-12-03T00:00:00.000Z'});
    assert.equal(seen[0].url,`${config.authOrigin}/oauth2/session`);
    assert.equal(seen[0].method,'GET');
    assert.equal(seen[0].body,undefined);
    assert.equal(seen[0].headers.authorization,'Device mpdv_inspection');
    assert.equal(response.headers.get('cache-control'),'no-store');
  } finally { await close(server); }
});

test('should keep sign-in available while limiting routine session checks independently', async () => {
  const seen = { inspect: 0, signIn: 0 };
  const server = createImAuthHostServer({ config, fetchImpl: async (url) => {
    if (new URL(url).pathname === '/oauth2/session') {
      seen.inspect += 1;
      return Response.json({ data: { device_key_ref: 'device-ref', user_ref: 'mp_usr_example', expires_at: '2099-01-01T00:00:00Z' } });
    }
    assert.equal(new URL(url).pathname, '/oauth2/native:login');
    seen.signIn += 1;
    return Response.json({ data: { user_ref: 'mp_usr_example' } });
  } });
  try {
    const address = await listen(server);
    const root = `http://127.0.0.1:${address.port}/api/im-auth/sessions`;
    /** Sends one ordinary browser operation and drains its small response before the next. */
    const post = async (path, body) => {
      const response = await fetch(`${root}/${path}`, {
        method: 'POST', headers: { origin: config.webOrigin, 'content-type': 'application/json' }, body: JSON.stringify(body),
      });
      await response.arrayBuffer();
      return response.status;
    };
    const inspection = { deviceSession: 'mpdv_fixture' };
    const admission = { ...inspection, loginId: 'fixture@example.test', password: 'local_only' };
    for (let index = 0; index < 30; index += 1) assert.equal(await post('inspect', inspection), 200);
    assert.equal(await post('native-login', admission), 200, 'Periodic checks must leave room for a normal sign-in');

    for (let index = 1; index < 30; index += 1) assert.equal(await post('native-login', admission), 200);
    assert.equal(await post('native-login', admission), 429);
    assert.equal(await post('inspect', inspection), 200, 'A login burst must not interrupt already admitted sessions');
    for (let index = 31; index < 120; index += 1) assert.equal(await post('inspect', inspection), 200);
    assert.equal(await post('inspect', inspection), 429);
    assert.deepEqual(seen, { inspect: 150, signIn: 30 });
  } finally { await close(server); }
});

test('should_map_browser_device_auth_to_signed_auth_calls_and_device_scoped_account_calls', async () => {
  const register = await call('/api/im-auth/devices', { publicKey: 'AQ', device: { id: 'browser-1', sdkVersion: '0.1.0' } });
  assert.deepEqual(register, { deviceKeyRef: 'device-ref' });
  const challenge = await call('/api/im-auth/devices/device-ref/challenge', {});
  assert.equal(challenge.issuer, upstreamOrigin);
  const session = await call('/api/im-auth/sessions', {
    deviceKeyRef: 'device-ref', challenge: 'AQID', signature: 'AgME',
  });
  assert.deepEqual(session, { deviceSession: 'mpdv_example', expiresIn: 86_400, boundToUser: false });
  const login = await call('/api/im-auth/sessions/native-login', {
    deviceSession: session.deviceSession, loginId: 'alice', password: 'secret',
  });
  assert.deepEqual(login, { userRef: 'mp_usr_example' });
  await call('/api/im-auth/sessions/logout', { deviceSession: session.deviceSession });

  assert.deepEqual(calls.map(({ url }) => url), [
    '/v1/dist/device:register',
    '/oauth2/device:challenge',
    '/oauth2/device:session',
    '/oauth2/session',
    '/oauth2/native:login',
    '/oauth2/session:logout',
  ]);
  assert.equal(calls[0].body.platform, 'web');
  assert.equal(calls[0].body.device, 'browser-1');
  assert.equal(calls[0].headers['x-host-key'], config.hostKeyId);
  assert.match(calls[0].headers['x-host-sign'], /^[0-9a-f]{64}$/);
  assert.equal(calls[3].method, 'GET');
  assert.equal(calls[3].headers.authorization, 'Device mpdv_example');
  assert.equal(calls[4].headers.authorization, 'Device mpdv_example');
  assert.equal(calls[5].headers.authorization, 'Device mpdv_example');
  assert.equal(calls[4].body.password, 'secret');
});

test('should return only the binding status of an already bound device session', async () => {
  const server = createImAuthHostServer({ config, fetchImpl: async () => Response.json({
    data: { device_session: 'mpdv_existing', expires_in: 60, user_ref: 'mp_usr_existing' },
  }) });
  try {
    const address = await listen(server);
    const result = await fetch(`http://127.0.0.1:${address.port}/api/im-auth/sessions`, {
      method: 'POST',
      headers: { origin: config.webOrigin, 'content-type': 'application/json' },
      body: JSON.stringify({ deviceKeyRef: 'device-ref', challenge: 'AQID', signature: 'AgME' }),
    });
    assert.equal(result.status, 200);
    assert.deepEqual(await result.json(), { deviceSession: 'mpdv_existing', expiresIn: 60, boundToUser: true });
  } finally {
    await close(server);
  }
});

test('should retire a committed password login after its caller disconnects before allowing new device issuance', { timeout: 10_000 }, async () => {
  const deviceKeyRef = 'mp_dk_00000000000000000000000001';
  const deviceSession = 'mpdv_interrupted_fixture';
  const loginStarted = Promise.withResolvers();
  const finishLogin = Promise.withResolvers();
  const logoutStarted = Promise.withResolvers();
  const finishLogout = Promise.withResolvers();
  const logoutCommitted = Promise.withResolvers();
  const disconnected = Promise.withResolvers();
  const operations = [];
  let userRef;
  let sessionsIssued = 0;
  const auth = createMockServer(async (request, response) => {
    const body = await readBody(request);
    const path = new URL(request.url, config.authOrigin).pathname;
    operations.push({ path, authorization: request.headers.authorization, body });
    const send = (data) => {
      response.writeHead(200, { 'content-type': 'application/json' });
      response.end(JSON.stringify({ data }));
    };
    if (path === '/oauth2/session') {
      return send({ device_key_ref: deviceKeyRef, user_ref: userRef, expires_at: '2099-01-01T00:00:00Z' });
    }
    if (path === '/oauth2/native:login') {
      loginStarted.resolve();
      await finishLogin.promise;
      userRef = 'mp_usr_initial';
      return send({ user_ref: userRef });
    }
    if (path === '/oauth2/session:logout') {
      logoutStarted.resolve();
      await finishLogout.promise;
      userRef = undefined;
      logoutCommitted.resolve();
      return send({});
    }
    if (path === '/oauth2/device:session') {
      sessionsIssued += 1;
      return send({ device_session: sessionsIssued === 1 ? deviceSession : 'mpdv_fresh_fixture', expires_in: 60, user_ref: userRef });
    }
    response.writeHead(404).end();
  });
  const authAddress = await listen(auth);
  const authOrigin = `http://127.0.0.1:${authAddress.port}`;
  const server = createImAuthHostServer({ config: { ...config, authOrigin, authIssuer: authOrigin } });
  server.on('request', (request, response) => {
    if (request.url.endsWith('/native-login')) response.once('close', () => disconnected.resolve(response.writableFinished));
  });
  let caller;
  try {
    const address = await listen(server);
    const endpoint = `http://127.0.0.1:${address.port}/api/im-auth/sessions`;
    const headers = { origin: config.webOrigin, 'content-type': 'application/json' };
    const issueSession = () => fetch(endpoint, { method: 'POST', headers,
      body: JSON.stringify({ deviceKeyRef, challenge: 'AQID', signature: 'AgME' }) });
    const initial = await issueSession();
    assert.equal(initial.status, 200);
    assert.deepEqual(await initial.json(), { deviceSession, expiresIn: 60, boundToUser: false });
    caller = httpRequest(`${endpoint}/native-login`, { method: 'POST', headers });
    caller.on('error', () => {});
    caller.end(JSON.stringify({ deviceSession, loginId: 'fixture@example.test', password: 'fixture-password', boundToUser: true }));
    await loginStarted.promise;

    caller.destroy();
    assert.equal(await disconnected.promise, false, 'caller closed before the host sent a login response');
    const pendingLogin = await issueSession();
    await pendingLogin.arrayBuffer();
    assert.equal(pendingLogin.status, 409, 'device issuance must wait for the original login outcome');
    assert.equal(sessionsIssued, 1);

    finishLogin.resolve();
    await logoutStarted.promise;
    assert.equal(userRef, 'mp_usr_initial');
    const pendingLogout = await issueSession();
    await pendingLogout.arrayBuffer();
    assert.equal(pendingLogout.status, 409, 'device issuance must wait for confirmed Auth retirement');
    assert.equal(sessionsIssued, 1);

    finishLogout.resolve();
    await logoutCommitted.promise;
    const renewed = await issueAfterDeviceSettles(issueSession);
    assert.equal(renewed.status, 200);
    assert.deepEqual(await renewed.json(), { deviceSession: 'mpdv_fresh_fixture', expiresIn: 60, boundToUser: false });
    assert.deepEqual(operations.map(({ path }) => path), [
      '/oauth2/device:session', '/oauth2/session', '/oauth2/native:login', '/oauth2/session:logout', '/oauth2/device:session',
    ]);
    assert.equal(operations[1].authorization, `Device ${deviceSession}`);
    assert.equal(operations[3].authorization, `Device ${deviceSession}`);
    assert.equal(operations[3].body, '{}');
  } finally {
    caller?.destroy();
    finishLogin.resolve();
    finishLogout.resolve();
    await Promise.all([close(server), close(auth)]);
  }
});

test('should preserve an active binding when login with an older unbound bearer disconnects', { timeout: 10_000 }, async () => {
  const deviceKeyRef = 'mp_dk_00000000000000000000000001';
  const activeUser = 'mp_usr_active_fixture';
  const olderSession = 'mpdv_issued_1';
  const bindings = new Map();
  const oldLoginStarted = Promise.withResolvers();
  const finishOldLogin = Promise.withResolvers();
  const oldLoginResponded = Promise.withResolvers();
  const disconnected = Promise.withResolvers();
  let userRef;
  let retirements = 0;
  const server = createImAuthHostServer({ config, fetchImpl: async (url, request) => {
    const path = new URL(url).pathname;
    const token = request.headers.authorization?.slice('Device '.length);
    const success = (data) => Response.json({ data });
    if (path === '/oauth2/device:session') {
      const issued = `mpdv_issued_${bindings.size + 1}`;
      bindings.set(issued, userRef);
      return success({ device_session: issued, expires_in: 60, user_ref: userRef });
    }
    if (path === '/oauth2/session') {
      return success({ device_key_ref: deviceKeyRef, user_ref: bindings.get(token), expires_at: '2099-01-01T00:00:00Z' });
    }
    if (path === '/oauth2/native:login') {
      if (token === olderSession) {
        oldLoginStarted.resolve();
        await finishOldLogin.promise;
        oldLoginResponded.resolve();
      }
      userRef = activeUser;
      bindings.set(token, userRef);
      return success({ user_ref: userRef });
    }
    if (path === '/oauth2/session:logout') {
      retirements += 1;
      userRef = undefined;
      bindings.clear();
      return success({});
    }
    return new Response(null, { status: 404 });
  } });
  server.on('request', (request, response) => {
    if (request.url.endsWith('interrupted=1')) response.once('close', () => disconnected.resolve(response.writableFinished));
  });
  let caller;
  try {
    const address = await listen(server);
    const endpoint = `http://127.0.0.1:${address.port}/api/im-auth/sessions`;
    const headers = { origin: config.webOrigin, 'content-type': 'application/json' };
    const post = (suffix, body) => fetch(`${endpoint}${suffix}`, { method: 'POST', headers, body: JSON.stringify(body) });
    const issueSession = () => post('', { deviceKeyRef, challenge: 'AQID', signature: 'AgME' });
    const older = await (await issueSession()).json();
    const current = await (await issueSession()).json();
    assert.equal(older.deviceSession, olderSession);
    assert.equal(older.boundToUser, false);
    assert.equal(current.boundToUser, false);
    const credentials = { loginId: 'fixture@example.test', password: 'fixture-password' };
    const firstLogin = await post('/native-login', { ...credentials, deviceSession: current.deviceSession });
    assert.equal(firstLogin.status, 200);
    assert.deepEqual(await firstLogin.json(), { userRef: activeUser });

    caller = httpRequest(`${endpoint}/native-login?interrupted=1`, { method: 'POST', headers });
    caller.on('error', () => {});
    caller.end(JSON.stringify({ ...credentials, deviceSession: olderSession, boundToUser: false }));
    await oldLoginStarted.promise;
    caller.destroy();
    assert.equal(await disconnected.promise, false);
    finishOldLogin.resolve();
    await oldLoginResponded.promise;

    const renewed = await issueAfterDeviceSettles(issueSession);
    assert.equal(renewed.status, 200);
    assert.equal((await renewed.json()).boundToUser, true, 'the existing account binding must remain active');
    assert.equal(retirements, 0, 'older unbound bearers cannot authorize automatic retirement');
  } finally {
    caller?.destroy();
    finishOldLogin.resolve();
    await close(server);
  }
});

test('should_reject_foreign_origins_before_contacting_auth', async () => {
  const beforeCount = calls.length;
  const response = await fetch(`${hostOrigin}/api/im-auth/devices`, {
    method: 'POST',
    headers: { origin: 'https://attacker.example', 'content-type': 'application/json' },
    body: JSON.stringify({}),
  });
  assert.equal(response.status, 403);
  assert.equal(calls.length, beforeCount);
  assert.equal(response.headers.get('cache-control'), 'no-store');
});

test('should sign distinct device requests made with the same body and timestamp', async (context) => {
  const epochSeconds = 1795587200;
  context.mock.method(Date, 'now', () => epochSeconds * 1000);
  const seen = [];
  const server = createImAuthHostServer({ config, fetchImpl: async (url, request) => {
    seen.push({ url: new URL(url), ...request });
    return Response.json({ data: { device_key_ref: 'device-ref', challenge: 'AQID' } });
  } });
  try {
    const address = await listen(server);
    const send = (path, body) => fetch(`http://127.0.0.1:${address.port}${path}`, {
      method: 'POST', headers: { origin: config.webOrigin, 'content-type': 'application/json' }, body: JSON.stringify(body),
    });
    const input = { publicKey: 'AQ', device: { id: 'browser-1', sdkVersion: '0.1.0' } };
    const replies = await Promise.all([
      send('/api/im-auth/devices', input), send('/api/im-auth/devices', input),
      send('/api/im-auth/devices/device-ref/challenge', {}), send('/api/im-auth/devices/device-ref/challenge', {}),
    ]);
    assert.deepEqual(replies.map((reply) => reply.status), [200, 200, 200, 200]);
    assert.equal(new Set(seen.map((entry) => entry.headers['x-host-sign'])).size, 4);
    for (const { url, headers, body } of seen) {
      assert.match(url.search, /^\?request_id=[0-9a-f-]{36}$/);
      assert.equal(headers['x-host-ts'], String(epochSeconds));
      const digest = createHash('sha256').update(body).digest('hex');
      const canonical = `POST\n${url.pathname}\n${url.search.slice(1)}\n${epochSeconds}\n${digest}`;
      const expected = createHmac('sha256', Buffer.from(config.hostSigningKey, 'hex')).update(canonical).digest('hex');
      assert.equal(headers['x-host-sign'], expected);
    }
  } finally {
    await close(server);
  }
});

test('should_address_the_configured_issuer_when_auth_uses_a_loopback_transport', async () => {
  const server = createImAuthHostServer({ config: {
    ...config, authOrigin: upstreamOrigin, distOrigin: upstreamOrigin,
    authIssuer: 'https://auth.web-im.example.test',
  } });
  try {
    const address = await listen(server);
    const response = await fetch(`http://127.0.0.1:${address.port}/api/im-auth/devices/device-ref/challenge`, {
      method: 'POST', headers: { origin: config.webOrigin, 'content-type': 'application/json' }, body: '{}',
    });
    assert.equal(response.status, 200);
    assert.equal(calls.at(-1).headers.host, 'auth.web-im.example.test');
    assert.equal((await response.json()).issuer, 'https://auth.web-im.example.test');
  } finally {
    await close(server);
  }
});

test('should_preserve_the_sdk_credential_envelope_and_device_proof_headers', async () => {
  const response = await fetch(`${hostOrigin}/oauth2/im:credentials`, {
    method: 'POST', headers: {
      origin: config.webOrigin, 'content-type': 'application/json',
      authorization: 'Device mpdv_example', 'x-sdk-version': '0.1.0',
      'x-wire2-device-key': 'ab'.repeat(32), 'x-wire2-device-proof': 'cd'.repeat(64),
    }, body: '{}',
  });
  assert.equal(response.status, 200);
  assert.deepEqual(await response.json(), { code: 0, data: {} });
  assert.equal(calls.at(-1).url, '/oauth2/im:credentials');
  assert.equal(calls.at(-1).headers.authorization, 'Device mpdv_example');
  assert.equal(calls.at(-1).headers['x-wire2-device-key'], 'ab'.repeat(32));
  assert.equal(calls.at(-1).headers['x-wire2-device-proof'], 'cd'.repeat(64));
  assert.equal(calls.at(-1).headers['x-host-sign'], undefined);
});

test('should_return_only_public_wire_configuration_to_the_browser', async () => {
  assert.deepEqual(await call('/api/im-auth/config', {}), { wireAppRef: 'mp_h_web_fixture' });
});

test('should_expose_the_configured_attachment_origin_without_accepting_a_path_or_non_loopback_http', async () => {
  for (const bad of ['https://uploads.example.test/bucket', 'http://uploads.example.test', 'ftp://localhost']) {
    assert.throws(() => createImAuthHostServer({ config: { ...config, attachmentUploadOrigin: bad } }), /attachmentUploadOrigin/);
  }
  const attachmentUploadOrigin = 'https://uploads.example.test';
  const server = createImAuthHostServer({ config: { ...config, attachmentUploadOrigin } });
  try {
    const address = await listen(server);
    const response = await fetch(`http://127.0.0.1:${address.port}/api/im-auth/config`, {
      method: 'POST', headers: { origin: config.webOrigin, 'content-type': 'application/json' }, body: '{}',
    });
    assert.equal(response.status, 200);
    assert.deepEqual(await response.json(), { wireAppRef: config.wireAppRef, attachmentUploadOrigin });
  } finally {
    await new Promise((resolve) => server.close(resolve));
  }
});

async function call(path, body) {
  const response = await fetch(`${hostOrigin}${path}`, {
    method: 'POST',
    headers: { origin: config.webOrigin, 'content-type': 'application/json' },
    body: JSON.stringify(body),
  });
  const raw = await response.text();
  assert.equal(response.status, 200, raw);
  assert.equal(response.headers.get('cache-control'), 'no-store');
  return JSON.parse(raw);
}

async function readBody(request) {
  const chunks = [];
  for await (const chunk of request) chunks.push(chunk);
  return Buffer.concat(chunks).toString();
}

/** Waits for the host to observe a settled Auth operation before checking the new credential. */
async function issueAfterDeviceSettles(issue) {
  for (let attempt = 0; attempt < 5; attempt += 1) {
    const response = await issue();
    if (response.status !== 409) return response;
    await response.arrayBuffer();
  }
  assert.fail('device issuance remained fenced after Auth completed');
}

function listen(server) {
  return new Promise((resolve, reject) => {
    server.once('error', reject);
    server.listen(0, '127.0.0.1', () => resolve(server.address()));
  });
}

function close(server) {
  return new Promise((resolve, reject) => {
    server.close((error) => error ? reject(error) : resolve());
  });
}
