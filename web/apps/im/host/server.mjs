import { createHash, createHmac, randomUUID } from 'node:crypto';
import { createServer, request as httpRequest } from 'node:http';
import { request as httpsRequest } from 'node:https';

const BODY_LIMIT = 1024 * 1024;
const WINDOW_MS = 60_000;
const UNBOUND_SESSION_MAX_AGE_MS = 60_000;
const UNBOUND_SESSION_LIMIT = 4096;
const requestLimits = { admission: 30, connection: 30, inspection: 120, push: 30 };
const WEB_PUSH_PATH = '/api/im-auth/web-push/subscription';

/** Creates the same-origin Auth adapter and keeps Host Key credentials in the server process. */
export function createImAuthHostServer({ config, fetchImpl = fetchFromUpstream }) {
  validateConfig(config);
  const limits = { ...requestLimits, ...config.requestLimits };
  const requests = new Map();
  const devices = { operations: new Map(), issuedUnboundSessions: new Map() };
  return createServer(async (request, response) => {
    setResponseHeaders(response);
    if (request.method !== 'POST') return sendError(response, 405, 'method not allowed');
    if (request.headers.origin !== config.webOrigin) return sendError(response, 403, 'origin is not allowed');
    if (!String(request.headers['content-type'] ?? '').startsWith('application/json')) {
      return sendError(response, 415, 'application/json is required');
    }
    let pathname;
    try { pathname = new URL(request.url, config.webOrigin).pathname; }
    catch { return sendError(response, 400, 'invalid identity host route'); }
    if (!allowRequest(request, requests, requestGroup(pathname), limits)) return sendError(response, 429, 'too many requests');

    let body;
    try {
      body = await readJson(request);
    } catch (error) {
      return sendError(response, error.statusCode ?? 400, error.message);
    }

    try {
      if (request.url === '/oauth2/im:credentials') {
        const upstream = await proxyImCredentials(request.headers, body, config, fetchImpl);
        return sendJson(response, upstream.status, await upstream.json());
      }
      const operation = routeOperation(pathname, body, config, fetchImpl, devices, response);
      if (!operation) return sendError(response, 404, 'identity host route not found');
      const result = await operation;
      return sendJson(response, 200, result);
    } catch (error) {
      return sendError(response, error.statusCode ?? 502, error.message ?? 'identity host request failed', error.authCode);
    }
  });
}

/** Forwards the SDK's fixed credential endpoint while preserving its standard error envelope. */
function proxyImCredentials(incoming, body, config, fetchImpl) {
  const headers = { host: new URL(config.authIssuer).host, 'content-type': 'application/json' };
  for (const name of ['authorization', 'x-device-session', 'x-sdk-version', 'x-wire2-device-key', 'x-wire2-device-proof']) {
    if (typeof incoming[name] === 'string') headers[name] = incoming[name];
  }
  return fetchImpl(`${config.authOrigin}/oauth2/im:credentials`, {
    method: 'POST', headers, body: Buffer.from(JSON.stringify(body)), redirect: 'error', cache: 'no-store',
  });
}

/** Uses Node's bounded HTTP transport so Auth's issuer Host is preserved on loopback. */
function fetchFromUpstream(url, options) {
  return new Promise((resolve, reject) => {
    const transport = new URL(url).protocol === 'https:' ? httpsRequest : httpRequest;
    const request = transport(url, { method: options.method, headers: options.headers, ca: options.ca }, (response) => {
      const chunks = [];
      let size = 0;
      response.on('data', (chunk) => {
        size += chunk.length;
        if (size > BODY_LIMIT) response.destroy(new Error('Auth response is too large'));
        else chunks.push(chunk);
      });
      response.on('error', reject);
      response.on('end', () => resolve(new Response(Buffer.concat(chunks), {
        status: response.statusCode, headers: response.headers,
      })));
    });
    request.setTimeout(5_000, () => request.destroy(new Error('Auth request timed out')));
    request.on('error', reject);
    request.end(options.body);
  });
}

/** Loads server-only Auth host settings from environment variables. */
export function configFromEnvironment(environment = process.env) {
  return {
    webOrigin: environment.IM_WEB_ORIGIN,
    authOrigin: environment.IM_AUTH_ORIGIN,
    distOrigin: environment.IM_DIST_ORIGIN,
    hostKeyId: environment.IM_HOST_KEY_ID,
    hostSigningKey: environment.IM_HOST_SIGNING_KEY_HEX,
    authIssuer: environment.IM_AUTH_ISSUER ?? environment.IM_AUTH_ORIGIN,
    wireAppRef: environment.IM_WIRE_APP_REF,
    attachmentUploadOrigin: environment.IM_ATTACHMENT_UPLOAD_ORIGIN || undefined,
    webPushGatewayOrigin: environment.IM_WEB_PUSH_GATEWAY_ORIGIN || undefined,
  };
}

/** Signs an Auth or Dist request using the repository HostSignature canonical form. */
export function signHostRequest({ method, pathname, canonicalQuery = '', timestamp, body, hostKeyId, hostSigningKey }) {
  const bodyHash = createHash('sha256').update(body).digest('hex');
  const canonical = `${method}\n${pathname}\n${canonicalQuery}\n${timestamp}\n${bodyHash}`;
  const signature = createHmac('sha256', Buffer.from(hostSigningKey, 'hex'))
    .update(canonical)
    .digest('hex');
  return {
    'x-host-key': hostKeyId,
    'x-host-ts': timestamp,
    'x-host-sign': signature,
  };
}

/** Dispatches only the Auth device lifecycle routes exposed by the Web adapter. */
function routeOperation(pathname, body, config, fetchImpl, devices, response) {
  if (pathname === '/api/im-auth/config') {
    if (!config.wireAppRef) throw Object.assign(new Error('IM host is not configured'), { statusCode: 503 });
    return Promise.resolve({
      wireAppRef: config.wireAppRef,
      ...(config.attachmentUploadOrigin && { attachmentUploadOrigin: config.attachmentUploadOrigin }),
      ...(config.webPushGatewayOrigin && { browserPush: true }),
    });
  }
  if (pathname === WEB_PUSH_PATH) return proxyWebPush(fetchImpl, config, body);
  if (pathname === '/api/im-auth/devices') {
    return signedJson(fetchImpl, config, 'dist', '/v1/dist/device:register', {
      device: body.device?.id,
      public_key: body.publicKey,
      platform: 'web',
      sdk: body.device?.sdkVersion,
    }).then((data) => ({ deviceKeyRef: data.device_key_ref }));
  }

  const challengeMatch = pathname.match(/^\/api\/im-auth\/devices\/([^/]+)\/challenge$/);
  if (challengeMatch) {
    return signedJson(fetchImpl, config, 'auth', '/oauth2/device:challenge', {
      device_key_ref: decodeURIComponent(challengeMatch[1]),
    }).then((data) => ({ challenge: data.challenge, issuer: config.authIssuer }));
  }

  if (pathname === '/api/im-auth/sessions') {
    const issue = async () => {
      const data = await signedJson(fetchImpl, config, 'auth', '/oauth2/device:session', {
        device_key_ref: body.deviceKeyRef,
        challenge: body.challenge,
        signature: body.signature,
      });
      const receipt = { deviceSession: data.device_session, expiresIn: data.expires_in, boundToUser: data.user_ref != null };
      if (typeof body.deviceKeyRef === 'string') rememberUnboundSession(devices.issuedUnboundSessions, body.deviceKeyRef, receipt);
      return receipt;
    };
    return typeof body.deviceKeyRef === 'string'
      ? withDeviceOperation(devices.operations, body.deviceKeyRef, issue, { retryRetirement: true }) : issue();
  }

  if (pathname === '/api/im-auth/sessions/native-login') {
    const login = () => deviceJson(fetchImpl, config, body.deviceSession, '/oauth2/native:login', {
      login_id: body.loginId,
      password: body.password,
      otp: body.otp,
    }).then((data) => ({ userRef: data.user_ref }));
    return typeof body.password === 'string' && body.password.length > 0 && body.otp == null
      ? loginWithDisconnectRecovery(fetchImpl, config, body.deviceSession, devices, response, login) : login();
  }

  if (pathname === '/api/im-auth/sessions/native-otp') {
    return deviceJson(fetchImpl, config, body.deviceSession, '/oauth2/native:otp', {
      login_id: body.loginId,
      purpose: body.purpose,
    }).then((data) => ({ queued: data.queued, expiresIn: data.expires_in }));
  }

  if (pathname === '/api/im-auth/sessions/native-register') {
    return deviceJson(fetchImpl, config, body.deviceSession, '/oauth2/native:register', {
      login_id: body.loginId,
      login_id_kind: body.loginIdKind,
      password: body.password,
      otp: body.otp,
    }).then((data) => ({ userRef: data.user_ref, username: data.username }));
  }

  if (pathname === '/api/im-auth/sessions/logout') {
    return deviceJson(fetchImpl, config, body.deviceSession, '/oauth2/session:logout', {}).then(() => ({}));
  }
  if (pathname === '/api/im-auth/sessions/inspect') {
    return deviceJson(fetchImpl, config, body.deviceSession, '/oauth2/session', {}, 'GET')
      .then((data) => ({ deviceKeyRef: data.device_key_ref, userRef: data.user_ref, expiresAt: data.expires_at }));
  }
  if (pathname === '/api/im-auth/sessions/devices') {
    return deviceJson(fetchImpl, config, body.deviceSession, '/oauth2/session/devices', {}, 'GET')
      .then((data) => ({ devices: data.devices.map((device) => ({ deviceKeyRef: device.device_key_ref,
        isCurrent: device.is_current, platform: device.platform, lastRegisteredAt: device.last_registered_at,
        revision: device.revision })) }));
  }
  if (pathname === '/api/im-auth/sessions/remove-device') {
    return deviceJson(fetchImpl, config, body.deviceSession, '/oauth2/session/devices:logout', {
      device_key_ref: body.deviceKeyRef, revision: body.revision,
    }).then(() => ({}));
  }
  return null;
}

/** Retains only the digest of the most recently issued unbound session for a short period. */
function rememberUnboundSession(sessions, deviceKeyRef, receipt) {
  sessions.delete(deviceKeyRef);
  if (receipt.boundToUser || typeof receipt.deviceSession !== 'string' || !(receipt.expiresIn > 0)) return;
  if (sessions.size >= UNBOUND_SESSION_LIMIT) sessions.delete(sessions.keys().next().value);
  sessions.set(deviceKeyRef, {
    digest: createHash('sha256').update(receipt.deviceSession).digest('hex'),
    expiresAt: Date.now() + Math.min(UNBOUND_SESSION_MAX_AGE_MS, receipt.expiresIn * 1000),
  });
}

/** Keeps issuance and password mutations for an inspected device from overlapping in this host. */
async function withDeviceOperation(operations, deviceKeyRef, perform, { retryRetirement = false } = {}) {
  const pending = operations.get(deviceKeyRef);
  const busy = () => Object.assign(new Error('设备登录正在结束，请重试。'), { statusCode: 409 });
  if (pending && (!pending.retire || !retryRetirement)) throw busy();

  const operation = {};
  operations.set(deviceKeyRef, operation);
  try {
    if (pending && !await pending.retire()) {
      operation.retire = pending.retire;
      throw busy();
    }
    return await perform(operation);
  } finally {
    if (!operation.retire) operations.delete(deviceKeyRef);
  }
}

/** Resolves abandoned, newly bound password logins using the bearer Auth originally accepted. */
async function loginWithDisconnectRecovery(fetchImpl, config, deviceSession, devices, response, login) {
  const session = await deviceJson(fetchImpl, config, deviceSession, '/oauth2/session', {}, 'GET');
  const deviceKeyRef = session?.device_key_ref;
  if (typeof deviceKeyRef !== 'string' || !deviceKeyRef) {
    throw Object.assign(new Error('无法确认当前设备，请重试。'), { statusCode: 502 });
  }

  return withDeviceOperation(devices.operations, deviceKeyRef, async (operation) => {
    if (response.destroyed) return;
    const recent = devices.issuedUnboundSessions.get(deviceKeyRef);
    devices.issuedUnboundSessions.delete(deviceKeyRef);
    const canRetire = recent && recent.expiresAt > Date.now() && !Object.hasOwn(session, 'user_ref')
      && recent.digest === createHash('sha256').update(deviceSession).digest('hex');
    const result = await login();
    if (canRetire && response.destroyed && !response.writableFinished
      && typeof result.userRef === 'string' && result.userRef.trim()) {
      const retire = () => retireAbandonedPasswordLogin(fetchImpl, config, deviceSession);
      if (!await retire()) operation.retire = retire;
    }
    return result;
  });
}

/** Confirms the exact device credential's logout after an uncertain upstream reply. */
async function retireAbandonedPasswordLogin(fetchImpl, config, deviceSession) {
  try {
    await deviceJson(fetchImpl, config, deviceSession, '/oauth2/session:logout', {});
    return true;
  } catch {
    try { await deviceJson(fetchImpl, config, deviceSession, '/oauth2/session', {}, 'GET'); }
    catch (error) { return error.statusCode === 401; }
    return false;
  }
}

/** Forwards only browser subscription fields to the configured gateway using the existing Device credential. */
async function proxyWebPush(fetchImpl, config, body) {
  const reject = (statusCode, message) => Object.assign(new Error(message), { statusCode });
  if (!config.webPushGatewayOrigin || !config.wireAppRef) throw reject(404, 'browser push is unavailable');
  const { action, deviceSession } = body;
  if (!['status', 'enable', 'disable'].includes(action)
    || typeof deviceSession !== 'string' || !/^mpdv_[\w-]{1,43}$/.test(deviceSession)) {
    throw reject(400, 'invalid browser push request');
  }
  const data = { appRef: config.wireAppRef, action };
  if (action === 'enable') {
    data.endpoint = body.endpoint;
    data.p256dh = body.p256dh;
    data.auth = body.auth;
    data.previous = body.previous;
  }
  if (action !== 'status') data.version = body.version;
  const upstream = await fetchImpl(`${config.webPushGatewayOrigin}/api/v1/web-push/subscription`, {
    method: 'POST', redirect: 'error', cache: 'no-store', ca: config.webPushGatewayCa,
    headers: { authorization: `Device ${deviceSession}`, 'content-type': 'application/json', 'cache-control': 'no-store' },
    body: Buffer.from(JSON.stringify(data)),
  }).catch(() => { throw reject(502, 'browser push gateway is unavailable'); });
  if (!upstream.ok) {
    const status = [400, 401, 404, 409, 429, 503].includes(upstream.status) ? upstream.status : 502;
    throw reject(status, 'browser push request was rejected');
  }
  const state = await upstream.json().catch(() => null);
  if (!state || typeof state.publicKey !== 'string' || !/^B[\w-]{86}$/.test(state.publicKey) || typeof state.enabled !== 'boolean'
    || (state.version !== null && (typeof state.version !== 'string' || !/^[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}$/.test(state.version)))
    || (state.enabled && state.version === null)) throw reject(502, 'invalid browser push response');
  return { publicKey: state.publicKey, enabled: state.enabled, version: state.version };
}

/** Sends a Host Key signed JSON request to a fixed configured Auth or Dist origin. */
async function signedJson(fetchImpl, config, service, pathname, payload) {
  const body = Buffer.from(JSON.stringify(payload));
  const timestamp = String(Math.floor(Date.now() / 1000));
  // A signed request identifier distinguishes independent requests with the same timestamp and body.
  const canonicalQuery = `request_id=${randomUUID()}`;
  const headers = signHostRequest({ ...config, method: 'POST', pathname, canonicalQuery, timestamp, body });
  headers['content-type'] = 'application/json';
  if (service === 'auth') headers.host = new URL(config.authIssuer).host;
  const origin = service === 'dist' ? config.distOrigin : config.authOrigin;
  return upstreamJson(fetchImpl, `${origin}${pathname}?${canonicalQuery}`, { method: 'POST', headers, body });
}

/** Sends a device-authorized JSON request without exposing the token to server logs. */
async function deviceJson(fetchImpl, config, deviceSession, pathname, payload, method = 'POST') {
  if (typeof deviceSession !== 'string' || !deviceSession.startsWith('mpdv_')) {
    throw Object.assign(new Error('valid device session is required'), { statusCode: 400 });
  }
  const body = method === 'GET' ? undefined : Buffer.from(JSON.stringify(payload));
  return upstreamJson(fetchImpl, `${config.authOrigin}${pathname}`, {
    method,
    headers: {
      host: new URL(config.authIssuer).host,
      authorization: `Device ${deviceSession}`,
      'cache-control': 'no-store',
      'content-type': 'application/json',
    },
    body,
  });
}

/** Unwraps the standard Auth success envelope and discards upstream error detail fields. */
async function upstreamJson(fetchImpl, url, request) {
  const upstream = await fetchImpl(url, { ...request, redirect: 'error', cache: 'no-store' });
  const envelope = await upstream.json().catch(() => ({}));
  if (!upstream.ok) {
    const reason = envelope.error_description ?? envelope.message ?? envelope.error ?? 'Auth request rejected';
    throw Object.assign(new Error(String(reason).slice(0, 240)), {
      statusCode: upstream.status >= 400 && upstream.status < 500 ? upstream.status : 502,
      authCode: upstream.status === 401 && envelope.code === 1104 ? envelope.code : undefined,
    });
  }
  return envelope.data ?? envelope;
}

/** Reads a bounded JSON request body without retaining it after the handler returns. */
async function readJson(request) {
  const chunks = [];
  let size = 0;
  for await (const chunk of request) {
    size += chunk.length;
    if (size > BODY_LIMIT) throw Object.assign(new Error('request body is too large'), { statusCode: 413 });
    chunks.push(chunk);
  }
  try {
    const parsed = JSON.parse(Buffer.concat(chunks).toString('utf8'));
    if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) throw new Error('JSON object required');
    return parsed;
  } catch {
    throw Object.assign(new Error('valid JSON object is required'), { statusCode: 400 });
  }
}

/** Reserves capacity for sign-in when connected browsers check or refresh their sessions. */
function requestGroup(pathname) {
  if (pathname === WEB_PUSH_PATH) return 'push';
  if (pathname === '/api/im-auth/sessions/inspect' || pathname === '/api/im-auth/sessions/devices') return 'inspection';
  if (pathname === '/api/im-auth/config' || pathname === '/oauth2/im:credentials'
    || pathname === '/api/im-auth/sessions/logout' || pathname === '/api/im-auth/sessions/remove-device') return 'connection';
  return 'admission';
}

/** Limits each request group for a remote address using one bounded entry per address. */
function allowRequest(request, requests, group, limits = requestLimits) {
  const now = Date.now();
  const key = request.socket.remoteAddress ?? 'unknown';
  let current = requests.get(key);
  if (!current || current.expiresAt <= now) {
    if (requests.size >= 4096) {
      for (const [address, entry] of requests) {
        if (entry.expiresAt <= now) requests.delete(address);
      }
      if (requests.size >= 4096) return false;
    }
    current = { counts: { admission: 0, connection: 0, inspection: 0, push: 0 }, expiresAt: now + WINDOW_MS };
    requests.set(key, current);
  }
  current.counts[group] += 1;
  return current.counts[group] <= limits[group];
}

/** Validates fixed origins and the server-only host signing secret before listening. */
function validateConfig(config) {
  for (const key of ['webOrigin', 'authOrigin', 'distOrigin', 'authIssuer', 'hostKeyId']) {
    if (typeof config[key] !== 'string' || !config[key]) throw new Error(`missing IM host setting: ${key}`);
  }
  const origins = ['webOrigin', 'authOrigin', 'distOrigin', 'authIssuer'];
  if (config.webPushGatewayOrigin !== undefined) origins.push('webPushGatewayOrigin');
  for (const key of origins) {
    const parsed = new URL(config[key]);
    if (parsed.origin !== config[key]) throw new Error(`${key} must be an origin without a path`);
    if (parsed.protocol !== 'https:' && parsed.hostname !== '127.0.0.1' && parsed.hostname !== 'localhost') {
      throw new Error(`${key} must use HTTPS outside loopback development`);
    }
  }
  if (config.attachmentUploadOrigin !== undefined) {
    const invalid = () => new Error('attachmentUploadOrigin must be an HTTPS origin or a loopback HTTP origin');
    let destination;
    try { destination = new URL(config.attachmentUploadOrigin); }
    catch { throw invalid(); }
    const loopback = ['127.0.0.1', 'localhost', '[::1]'].includes(destination.hostname);
    if (destination.origin !== config.attachmentUploadOrigin
      || (destination.protocol !== 'https:' && !(destination.protocol === 'http:' && loopback))) {
      throw invalid();
    }
  }
  if (typeof config.hostSigningKey !== 'string' || !/^[0-9a-fA-F]{64}$/.test(config.hostSigningKey)) {
    throw new Error('IM_HOST_SIGNING_KEY_HEX must be a 32-byte hex key');
  }
  if (config.requestLimits !== undefined) {
    for (const group of Object.keys(requestLimits)) {
      const value = config.requestLimits[group];
      if (value !== undefined && (!Number.isInteger(value) || value <= 0)) {
        throw new Error(`requestLimits.${group} must be a positive integer`);
      }
    }
  }
}

/** Sets conservative headers for the credential-bearing identity host. */
function setResponseHeaders(response) {
  response.setHeader('cache-control', 'no-store');
  response.setHeader('content-type', 'application/json; charset=utf-8');
  response.setHeader('x-content-type-options', 'nosniff');
  response.setHeader('referrer-policy', 'no-referrer');
}

/** Writes a JSON response without reflecting request bodies or credentials. */
function sendJson(response, status, payload) {
  if (response.destroyed) return;
  response.writeHead(status);
  response.end(JSON.stringify(payload));
}

/** Writes an intentionally small error envelope safe for the browser login form. */
function sendError(response, status, error, code) {
  sendJson(response, status, { error: String(error).slice(0, 240), code });
}
