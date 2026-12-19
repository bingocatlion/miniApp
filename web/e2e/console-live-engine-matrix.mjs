import assert from 'node:assert/strict';
import { createServer } from 'node:http';
import { readFile } from 'node:fs/promises';
import { after, before, test } from 'node:test';
import { setTimeout as delay } from 'node:timers/promises';
import { fileURLToPath } from 'node:url';
import { build } from 'vite';
import { chromium, listen } from './console-app.mjs';
import { authenticatorCode } from './console-authenticator.mjs';
import { startLiveStack } from './console-live-stack.mjs';

const entry = fileURLToPath(new URL('./console-live-engine-scenario.mjs', import.meta.url));
const wasm = new URL('../../sdk/console-sdk/wasm/', import.meta.url);
const surfaces = { dev: 'dev', tenant: 'tenant', ops: 'admin' };
const accounts = { dev: 'developer_viewer_login', tenant: 'tenant_auditor_login', ops: 'operations_login' };
let bundle;
let browser;

before(async () => {
  const compiled = await build({ configFile: false, logLevel: 'error', build: { write: false, lib: { entry, formats: ['es'] } } });
  const [output] = Array.isArray(compiled) ? compiled : [compiled];
  assert.equal(output.output.length, 1);
  bundle = output.output[0].code;
  browser = await chromium.launch({ channel: 'chrome', headless: true, args: ['--no-proxy-server'] });
});

after(async () => browser?.close());

/** Uses the seeded account against the real surface and completes enrollment where required. */
async function signIn(stack, surface, username = stack.receipt[accounts[surface]], requireMfa = surface === 'ops') {
  const root = (surface === 'tenant' ? stack.tenantOrigin : stack.apiOrigin) + '/api/v1/' + surfaces[surface];
  async function post(path, body, token) {
    const headers = { 'Content-Type': 'application/json' };
    if (token) headers.Authorization = 'Bearer ' + token;
    const response = await fetch(root + path, { method: 'POST', headers, body: JSON.stringify(body) });
    const result = await response.json();
    assert.equal(result.code, 0, `${surface} ${path} failed`);
    return result.data;
  }
  const grant = await post('/auth/login', { username, password: 'local_dev_only' });
  if (requireMfa) {
    const setup = await post('/auth/mfa:enroll', {}, grant.access_token);
    const { code } = await authenticatorCode(setup.otpauth_uri);
    const verified = await post('/auth/mfa:verify', { challenge_id: setup.challenge_id, totp: code }, grant.access_token);
    grant.access_token = verified.access_token;
  }
  assert.ok(grant.access_token && grant.refresh_token);
  return grant;
}

/** Forwards real HTTP exchanges and controls only the first wave of access expiry responses. */
async function startGateway(surface, primary, secondary, grants) {
  const original = 'Bearer ' + grants.primary.access_token;
  const independent = 'Bearer ' + grants.secondary.access_token;
  const stats = { expired: 0, replayed: 0, refreshes: 0, isolated: 0, unknownWrites: 0, assets: [], errors: [] };
  const logoutIds = [];
  const originals = new Set();
  const replays = new Set();
  const originalWave = Promise.withResolvers();
  const independentRead = Promise.withResolvers();
  const refreshStarted = Promise.withResolvers();
  const firstReplay = Promise.withResolvers();
  const unknownCommitted = Promise.withResolvers();
  const allowed = new RegExp(`^/(primary|secondary|wrong)(/api/v1/${surfaces[surface]}/(?:user/info|auth/refresh|auth/logout))$`);
  const mutations = {
    dev: /^\/(writer)(\/api\/v1\/dev\/apps\/mp_app_[A-Z0-9]{26})$/,
    tenant: /^\/(writer)(\/api\/v1\/tenant\/reviews\/[0-9a-f-]{36}:decide)$/,
    ops: /^\/(primary|approver)(\/api\/v1\/admin\/(?:approvals(?:\/[0-9a-f-]{36}:approve)?|tenants\/mp_tnt_[A-Z0-9]{26}:suspend))$/
  }[surface];
  const writes = [];
  const server = createServer((req, res) => {
    void handle(req, res).catch(error => {
      stats.errors.push(error.message);
      if (!res.headersSent) res.writeHead(502);
      res.end();
    });
  });

  /** Serves the browser harness or dispatches one catalog request to its matching fixture API. */
  async function handle(req, res) {
    const url = new URL(req.url, 'http://127.0.0.1');
    if (url.pathname === '/') return res.writeHead(200, { 'Content-Type': 'text/html' }).end('<!doctype html>');
    if (url.pathname === '/scenario.mjs') return res.writeHead(200, { 'Content-Type': 'text/javascript' }).end(bundle);
    const stem = 'mp_console_' + surface;
    if ([`/wasm/${stem}.js`, `/wasm/${stem}_bg.wasm`].includes(url.pathname)) {
      const asset = url.pathname.slice(6);
      const binary = asset.endsWith('.wasm');
      if (binary) stats.assets.push(asset);
      return res.writeHead(200, { 'Content-Type': binary ? 'application/wasm' : 'text/javascript' }).end(await readFile(new URL(asset, wasm)));
    }
    const business = url.pathname.match(mutations);
    const [, mount, path] = url.pathname.match(allowed) ?? business ?? [];
    assert.ok(path, 'Unexpected console route ' + url.pathname);
    const step = url.searchParams.get('step');
    const bearer = req.headers.authorization;
    const probe = Number(url.searchParams.get('probe'));
    if (step === 'concurrent' && bearer === original) {
      stats.expired++;
      originals.add(probe);
      if (originals.size === 20) originalWave.resolve();
      if (probe === 19) await firstReplay.promise;
      res.writeHead(401, { 'Content-Type': 'application/json' }).end('{"code":1101,"message":"Fixture access expiry"}');
      return;
    }
    if (path.endsWith('/auth/refresh')) {
      assert.equal(mount, 'primary');
      assert.equal(++stats.refreshes, 1);
      refreshStarted.resolve();
      await Promise.all([originalWave.promise, independentRead.promise]);
    }
    if (step === 'isolated') {
      await refreshStarted.promise;
      assert.equal(mount, 'secondary');
      assert.ok(bearer === independent, 'Independent environment used the wrong credential');
      stats.isolated++;
    }
    const stack = mount === 'secondary' ? secondary : primary;
    const upstream = surface === 'tenant' ? stack.tenantOrigin : stack.apiOrigin;
    const headers = {};
    for (const name of ['authorization', 'content-type', 'x-request-id', 'traceparent', 'x-sdk-version', 'accept-language']) {
      if (req.headers[name]) headers[name] = req.headers[name];
    }
    const chunks = [];
    for await (const chunk of req) chunks.push(chunk);
    const body = chunks.length ? Buffer.concat(chunks) : undefined;
    const logout = path.endsWith('/auth/logout');
    if (logout && mount === 'primary') {
      const id = headers['x-request-id'];
      assert.match(id, /^[0-9a-f]{8}-[0-9a-f]{4}-7[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/i);
      assert.equal(JSON.parse(body).request_id, id);
      logoutIds.push(id);
      if (logoutIds.length === 1) {
        res.writeHead(503, { 'Content-Type': 'application/json' }).end('{"code":1003,"message":"Fixture transient response"}');
        return;
      }
    }
    if (logout && mount === 'secondary') stats.unknownWrites++;
    const response = await fetch(upstream + path + url.search, { method: req.method, headers, body });
    const data = await response.text();
    if (business) {
      const envelope = JSON.parse(data);
      writes.push({ status: response.status, code: envelope.code, replay: response.headers.get('x-idempotent-replay') === 'true' });
    }
    if (logout && mount === 'secondary') {
      assert.equal(response.status, 200);
      assert.equal(JSON.parse(data).code, 0);
      unknownCommitted.resolve();
      await delay(1_000);
    }
    if (step === 'isolated') independentRead.resolve();
    if (step === 'concurrent') {
      assert.ok(bearer && bearer !== original && bearer !== independent, 'Replay did not use a new primary access grant');
      assert.equal(response.status, 200);
      stats.replayed++;
      replays.add(probe);
      firstReplay.resolve();
    }
    res.writeHead(response.status, { 'Content-Type': response.headers.get('content-type') ?? 'application/json' }).end(data);
  }

  return {
    origin: await listen(server), stats, originals, replays, logoutIds, writes, unknownCommitted: unknownCommitted.promise,
    close() {
      originalWave.resolve();
      independentRead.resolve();
      refreshStarted.resolve();
      firstReplay.resolve();
      server.close();
      server.closeAllConnections();
    }
  };
}

/** Asserts the application's normalized results and the upstream's actual HTTP receipts. */
function verifyWrites(surface, result, receipts) {
  if (surface === 'ops') {
    const approval = result.submitted.pendingApproval?.approval_id;
    assert.match(approval, /^[0-9a-f-]{36}$/i, JSON.stringify(result.submitted));
    assert.deepEqual(result.replay, result.submitted);
    assert.deepEqual(result.pending.approval, { approvalId: approval, state: 'pending' });
    assert.equal(result.sameOperator.error?.code, 1103);
    assert.deepEqual(result.executed.data, { approval_id: approval, state: 'executed' });
    assert.deepEqual(result.executionReplay, result.executed);
    assert.deepEqual(result.observed.approval, { approvalId: approval, state: 'executed' });
    assert.deepEqual(receipts.map(({ status, code, replay }) => [status, code, replay]), [
      [202, 3902, false], [202, 3902, true], [200, 0, false], [403, 1103, false],
      [200, 0, false], [200, 0, true], [200, 0, false]
    ]);
    return approval;
  }
  assert.equal(result.conflict.error?.code, 3901, JSON.stringify(result.conflict));
  assert.equal(result.conflict.error?.details?.current_revision, 4);
  assert.equal(result.response.data?.revision, 5, JSON.stringify(result.response));
  assert.deepEqual(result.replay, result.response);
  assert.deepEqual(receipts.map(({ status, code, replay }) => [status, code, replay]), [
    [409, 3901, false], [200, 0, false], [200, 0, true]
  ]);
}

/** Compares only stable application fields from real responses across fresh database instances. */
function profile(result) {
  assert.equal(result.error, null);
  const profile = result.data;
  assert.ok(profile?.user_ref && profile.roles.length && profile.buttons.length);
  return { user: profile.user_ref, roles: [...profile.roles].sort(), buttons: [...profile.buttons].sort() };
}

for (const surface of Object.keys(surfaces)) {
  test(`${surface} uses real F3 sessions in both HTTP-only browser engines`, { timeout: 180_000 }, async t => {
    async function run(engine) {
      const primary = await startLiveStack({ writes: true });
      try {
        const secondary = await startLiveStack();
        try {
          const [grantA, grantB, wrong] = await Promise.all([
            signIn(primary, surface), signIn(secondary, surface), signIn(primary, surface === 'tenant' ? 'dev' : 'tenant')
          ]);
          assert.ok(grantA.access_token !== grantB.access_token, 'Environment grants must be independent');
          const { writeFixture } = primary;
          const writeGrant = surface === 'dev' ? await signIn(primary, surface, primary.receipt.developer_login, true)
            : surface === 'tenant' ? await signIn(primary, surface, primary.receipt.tenant_login) : undefined;
          const approverGrant = surface === 'ops' ? await signIn(primary, surface, writeFixture.approver) : undefined;
          const grants = { primary: grantA, secondary: grantB, otherAudience: wrong, writeGrant, approverGrant };
          const gateway = await startGateway(surface, primary, secondary, grants);
          let context;
          try {
            context = await browser.newContext();
            await context.route('**/*', route => new URL(route.request().url()).origin === gateway.origin ? route.continue() : route.abort());
            const page = await context.newPage();
            const sockets = [];
            page.on('websocket', socket => sockets.push(socket.url()));
            await page.goto(gateway.origin);
            // The deadline also bounds a failure of the gateway barriers for an incomplete request wave.
            const result = await page.evaluate(async options => {
              const { runMatrixCell } = await import('/scenario.mjs');
              let timeout;
              try {
                return await Promise.race([runMatrixCell(options), new Promise((_, reject) => {
                  timeout = setTimeout(() => reject(new Error('Live matrix did not finish its HTTP checks')), 30_000);
                })]);
              } finally {
                clearTimeout(timeout);
              }
            }, { ...grants, surface, engine, writeFixture });
            assert.deepEqual(result.engines, Array(3).fill(engine));
            assert.equal(result.realtime, false);
            assert.deepEqual(result.databases, []);
            assert.deepEqual(sockets, []);
            assert.equal(result.timeoutCode, 9002);
            let timer;
            try {
              await Promise.race([gateway.unknownCommitted, new Promise((_, reject) => {
                timer = setTimeout(() => reject(new Error('The timed-out logout did not complete at the API')), 5_000);
              })]);
            } finally {
              clearTimeout(timer);
            }
            assert.deepEqual(gateway.stats, {
              expired: 20, replayed: 20, refreshes: 1, isolated: 1, unknownWrites: 1, errors: [],
              assets: engine === 'wasm' ? [`mp_console_${surface}_bg.wasm`] : []
            });
            assert.equal(gateway.originals.size, 20);
            assert.equal(gateway.replays.size, 20);
            assert.equal(gateway.logoutIds.length, 2);
            assert.equal(gateway.logoutIds[0], gateway.logoutIds[1]);
            assert.deepEqual([result.audienceCode, result.revokedCode, result.audienceLogouts, result.revokedLogouts], [1102, 1102, 1, 1]);
            const expected = result.warm.map(profile);
            assert.deepEqual(profile(result.isolated), expected[1]);
            assert.deepEqual(result.replays.map(profile), Array(20).fill(expected[0]));
            const approval = verifyWrites(surface, result.write, gateway.writes);
            await primary.verifyWriteFixture(surface, approval);
            t.diagnostic(`${surface}/${engine}: one refresh, 20 replays, two real 1102 responses and exact database write counts`);
            return expected[0];
          } finally {
            gateway.close();
            await context?.close();
          }
        } finally {
          await secondary.close();
        }
      } finally {
        await primary.close();
      }
    }

    const ts = await run('ts');
    const wasmProfile = await run('wasm');
    assert.deepEqual(wasmProfile, ts);
  });
}
