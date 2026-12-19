import assert from 'node:assert/strict';
import { once } from 'node:events';
import { createServer } from 'node:http';
import { readFile } from 'node:fs/promises';
import { createRequire } from 'node:module';
import { fileURLToPath } from 'node:url';
import { after, before, test } from 'node:test';
import { build } from 'vite';

const { chromium } = createRequire(new URL('../../sdk/platforms/web/package.json', import.meta.url))('playwright-core');
const entry = fileURLToPath(new URL('./console-engine-scenario.mjs', import.meta.url));
const sdkDir = new URL('../../sdk/console-sdk/wasm/', import.meta.url);
const casesDir = new URL('../../sdk/console-sdk/tests/fixtures/cases/', import.meta.url);
const apiSurface = { dev: 'dev', tenant: 'tenant', ops: 'admin' };
const routes = { dev: '/apps/ref%2Fa%20b', tenant: '/reviews/ref%2Fa%20b:decide', ops: '/tenants/ref%2Fa%20b:suspend' };
const contractHeaders = [
  'accept', 'accept-language', 'authorization', 'content-type', 'cookie', 'traceparent', 'x-request-id', 'x-sdk-version', 'x-tenant-id'
];

let bundle;
let nodeFixture;
let browser;
let baseline;

before(async () => {
  const files = {
    concurrent: 'r1-single-flight-20',
    refreshFailure: 'r1-refresh-failure',
    retry: 'r2-mutation-same-request-id',
    timeout: 'timeout-mutation-no-resend',
    conflict: 'r3-revision-conflict',
    approval: 'r4-pending-approval-ops'
  };
  baseline = Object.fromEntries(await Promise.all(Object.entries(files).map(async ([key, file]) =>
    [key, JSON.parse(await readFile(new URL(file + '.json', casesDir), 'utf8'))]
  )));
  const compiled = await build({
    configFile: false,
    logLevel: 'error',
    define: { 'process.env.NODE_ENV': JSON.stringify('production') },
    build: { write: false, target: 'esnext', lib: { entry, formats: ['es'] } }
  });
  const [output] = Array.isArray(compiled) ? compiled : [compiled];
  const chunks = output.output.filter(file => file.type === 'chunk');
  assert.equal(chunks.length, 1, 'Both runtimes must use the same self-contained fixture module');
  bundle = chunks[0].code;
  nodeFixture = await import('data:text/javascript;base64,' + Buffer.from(bundle).toString('base64'));
  browser = await chromium.launch({ channel: 'chrome', headless: true });
});

after(async () => { await browser?.close(); });

/** A fixture barrier fails loudly when one side stops issuing the expected HTTP requests. */
async function waitFor(promise, label) {
  let timer;
  try {
    return await Promise.race([promise, new Promise((_, reject) => {
      timer = setTimeout(() => reject(new Error('Fixture did not reach ' + label)), 7_000);
    })]);
  } finally {
    clearTimeout(timer);
  }
}

/** Replies to both engines from the same script and deliberately delays one of the original expiries. */
function createFixture(surface) {
  const receipts = [];
  const errors = [];
  const binaries = [];
  const originalWave = Promise.withResolvers();
  const refreshStarted = Promise.withResolvers();
  const independent = Promise.withResolvers();
  const firstReplay = Promise.withResolvers();
  let expired = 0;
  let refreshes = 0;
  let timedOut = false;
  let retried = false;
  let mutations = 0;
  let audienceEffects = 0;

  /** Resolves the gateway fixture response from the captured route and headers. */
  async function reply(request, response) {
    const { mount, route, query, headers } = request;
    const replyJson = (body, status = 200, extra = {}) => response
      .writeHead(status, { 'Content-Type': 'application/json', ...extra }).end(JSON.stringify(body));
    const ok = data => replyJson({ code: 0, data });
    const fail = (code, status, details, extra) => replyJson({ code, message: 'fixture ' + code, details }, status, extra);
    const sample = (name, index = 0, extra) => {
      const { status, body } = baseline[name].server[index].respond;
      return replyJson(body, status, extra);
    };

    if (mount.startsWith('status-')) {
      const code = Number(mount.slice(7));
      if (route === '/auth/refresh') assert.equal(code, 1101);
      else assert.equal(route, '/user/info');
      if (code === 1101) return sample('refreshFailure', route === '/auth/refresh' ? 0 : 1);
      return fail(code, code === 1200 || code === 1301 || code === 1303 ? 403 : 401);
    }
    if (mount === 'audience') {
      assert.equal(route, routes[surface]);
      if (headers.authorization === 'Bearer ' + surface + '-audience') {
        audienceEffects += 1;
        return ok({ changed: true });
      }
      return fail(1102, 401);
    }
    if (route === '/auth/refresh') {
      assert.equal(mount, 'primary');
      assert.equal(request.method, 'POST');
      assert.equal(request.body.refresh_token, surface + '-refresh');
      assert.equal(++refreshes, 1, 'Only the rejected bearer may refresh');
      refreshStarted.resolve();
      await waitFor(originalWave.promise, '20 expired requests');
      await waitFor(independent.promise, 'secondary environment during primary refresh');
      return ok({ access_token: surface + '-rotated', refresh_token: surface + '-refresh-next', expires_in: 900 });
    }
    if (route === '/user/info') {
      if (query.step === 'isolated') {
        assert.equal(request.environment, 'secondary');
        assert.equal(headers.authorization, 'Bearer ' + surface + '-independent');
        await waitFor(refreshStarted.promise, 'primary refresh to reach the gateway');
        independent.resolve();
        return ok({ gateway: 'secondary', account: surface + '-independent' });
      }
      if (query.step === 'warm') return ok({ gateway: request.environment });
      assert.equal(query.step, 'concurrent');
      if (headers.authorization === 'Bearer ' + surface + '-expired') {
        if (++expired === 20) originalWave.resolve();
        if (query.probe === '19') await waitFor(firstReplay.promise, 'a successful replay before the late expiry');
        return sample('concurrent', 1);
      }
      assert.equal(headers.authorization, 'Bearer ' + surface + '-rotated');
      firstReplay.resolve();
      return ok({ ...baseline.concurrent.calls[0].expect.ok, probe: Number(query.probe) });
    }
    if (route === '/approvals') {
      assert.equal(surface, 'ops');
      assert.equal(query.page_size, '200');
      const page = Number(query.page);
      replyJson({
        code: 0,
        data: [{ approval_id: page === 1 ? 'apr_unrelated' : baseline.approval.calls[0].expect.ok.approval_id, state: 'executed' }],
        pagination: { page, page_size: 200, total_pages: 2 }
      });
      return;
    }
    assert.equal(route, routes[surface]);
    assert.equal(request.method, surface === 'dev' ? 'PATCH' : 'POST');
    assert.equal(headers.authorization, 'Bearer ' + surface + '-rotated');
    if (query.step === 'retry') {
      if (!retried) {
        retried = true;
        return sample('retry', 0, { 'Retry-After': '0' });
      }
      return ok({ changed: ++mutations });
    }
    if (query.step === 'timeout') {
      if (!timedOut) {
        timedOut = true;
        return; // Client's own timeout must abort this original attempt.
      }
      return ok({ changed: ++mutations });
    }
    if (query.step === 'conflict') return sample('conflict');
    assert.equal(query.step, 'approval');
    return sample('approval');
  }

  /** Hosts the fixture, real SDK assets and catalog API responses on loopback only. */
  async function handle(environment, req, res) {
    const url = new URL(req.url, 'http://127.0.0.1');
    if (url.pathname === '/') return res.writeHead(200, { 'Content-Type': 'text/html' }).end('<meta charset=utf-8>');
    if (url.pathname === '/favicon.ico') return res.writeHead(204).end();
    if (url.pathname === '/scenario.mjs') return res.writeHead(200, { 'Content-Type': 'text/javascript' }).end(bundle);
    if (url.pathname.startsWith('/wasm/')) {
      const stem = 'mp_console_' + surface;
      const asset = url.pathname.slice(6);
      assert.ok(asset === stem + '.js' || asset === stem + '_bg.wasm', 'Only the selected surface may load');
      if (asset.endsWith('.wasm')) binaries.push(asset);
      return res.writeHead(200, { 'Content-Type': asset.endsWith('.wasm') ? 'application/wasm' : 'text/javascript' })
        .end(await readFile(new URL(asset, sdkDir)));
    }
    if (req.headers.origin) {
      res.setHeader('Access-Control-Allow-Origin', req.headers.origin);
      res.setHeader('Access-Control-Allow-Methods', 'GET, POST, PATCH, OPTIONS');
      res.setHeader('Access-Control-Allow-Headers', req.headers['access-control-request-headers'] ?? '*');
    }
    if (req.method === 'OPTIONS') return res.writeHead(204).end();
    const [, mount, route] = url.pathname.match(new RegExp('^/([^/]+)/api/v1/' + apiSurface[surface] + '(/.*)$')) ?? [];
    assert.ok(route, 'Unexpected request ' + url.pathname);
    const chunks = [];
    for await (const chunk of req) chunks.push(chunk);
    const body = chunks.length ? JSON.parse(Buffer.concat(chunks)) : null;
    const headers = Object.fromEntries(contractHeaders.map(name => [name, req.headers[name] ?? null]));
    const received = { environment, mount, route, query: Object.fromEntries(url.searchParams), method: req.method, headers, body };
    receipts.push(received);
    await reply(received, res);
  }

  return { receipts, errors, binaries, handle, audienceEffects: () => audienceEffects };
}

/** Runs a single engine on fresh loopback gateways and collects wire observations. */
async function execute(surface, engine) {
  const fixture = createFixture(surface);
  const servers = ['primary', 'secondary'].map(environment => createServer((req, res) => {
    void fixture.handle(environment, req, res).catch(error => {
      fixture.errors.push(error.message);
      if (!res.headersSent) res.writeHead(500, { 'Content-Type': 'application/json' });
      res.end(JSON.stringify({ code: 1000, message: 'fixture rejected request' }));
    });
  }).listen(0, '127.0.0.1'));
  await Promise.all(servers.map(server => once(server, 'listening')));
  const [primary, secondary] = servers.map(server => 'http://127.0.0.1:' + server.address().port);
  const config = { surface, engine, primary, secondary };
  let context;
  try {
    let result;
    if (engine === 'ts') {
      result = await nodeFixture.runScenario(config);
      assert.deepEqual(fixture.binaries, []);
    } else {
      context = await browser.newContext();
      await context.route('**/*', route => [primary, secondary].includes(new URL(route.request().url()).origin) ? route.continue() : route.abort());
      await context.addCookies([{ name: 'unrelated_session', value: 'fixture', url: primary }]);
      const page = await context.newPage();
      const sockets = [];
      page.on('websocket', socket => sockets.push(socket.url()));
      await page.addInitScript(() => {
        const exchange = window.fetch.bind(window);
        window.nativeDispatches = 0;
        window.fetch = (input, init) => {
          if (input instanceof Request && new URL(input.url).pathname.includes('/api/v1/')) window.nativeDispatches += 1;
          return exchange(input, init);
        };
      });
      await page.goto(primary);
      result = await page.evaluate(async config => {
        const { runScenario } = await import('/scenario.mjs');
        return runScenario(config);
      }, config);
      assert.equal(await page.evaluate(() => window.nativeDispatches), fixture.receipts.length, 'Every management exchange traversed WASM');
      assert.deepEqual(fixture.binaries, ['mp_console_' + surface + '_bg.wasm']);
      assert.deepEqual(sockets, []);
    }
    assert.deepEqual(fixture.errors, []);
    assert.equal(fixture.audienceEffects(), 0);
    assert.deepEqual(result.engines, Array(9).fill(engine));
    assert.equal(result.realtime, false);
    assert.deepEqual(result.databases, []);
    delete result.engines;
    return { result, receipts: fixture.receipts };
  } finally {
    await context?.close();
    for (const server of servers) {
      server.close();
      server.closeAllConnections();
    }
  }
}

/** Checks required outcomes and compares random IDs by their shape and equality relationships. */
function normalize(run, surface) {
  const { result, receipts } = run;
  assert.equal(receipts.length, surface === 'ops' ? 60 : 57);
  const pick = (predicate) => receipts.filter(predicate);
  const select = step => pick(r => r.query.step === step);
  const refresh = pick(r => r.mount === 'primary' && r.route === '/auth/refresh');
  assert.equal(refresh.length, 1);
  assert.deepEqual(result.reads, {
    state: 'authenticated',
    replies: Array.from({ length: 20 }, (_, probe) => ({ ...baseline.concurrent.calls[0].expect.ok, probe })),
    independent: { gateway: 'secondary', account: surface + '-independent' }
  });
  const wave = select('concurrent');
  assert.equal(wave.length, 40);
  for (let probe = 0; probe < 20; probe++) {
    const attempts = wave.filter(r => r.query.probe === String(probe));
    assert.deepEqual(attempts.map(r => r.headers.authorization), ['Bearer ' + surface + '-expired', 'Bearer ' + surface + '-rotated']);
    assert.equal(attempts[0].headers.traceparent.split('-')[1], attempts[1].headers.traceparent.split('-')[1]);
  }
  assert.equal(select('isolated').length, 1);
  assert.deepEqual(result.retry, { changed: 1 });
  assert.deepEqual(result.explicit, { changed: 2 });
  for (const phase of ['retry', 'timeout']) {
    const attempts = select(phase);
    const ids = attempts.map(r => r.headers['x-request-id']);
    assert.equal(attempts.length, 2);
    assert.equal(ids[0], ids[1]);
    const [firstTrace, secondTrace] = attempts.map(r => r.headers.traceparent.split('-')[1]);
    if (phase === 'retry') assert.equal(firstTrace, secondTrace);
    else assert.notEqual(firstTrace, secondTrace);
    if (phase === 'timeout') assert.equal(result.timedOut.error.requestId, ids[0]);
  }
  assert.equal(result.timedOut.error.code, baseline.timeout.calls[0].expect.error.code);
  assert.equal(result.timedOut.error.retryClass, baseline.timeout.calls[0].expect.error.retryClass);
  assert.equal(result.audience.error.code, 1102);
  assert.equal(result.audience.error.httpStatus, 401);
  assert.equal(select('audience').length, 1);
  assert.equal(select('audience')[0].headers.authorization, surface === 'tenant' ? 'Bearer dev-audience' : 'Bearer tenant-audience');
  assert.equal(select('conflict').length, 1);
  assert.equal(result.controls.conflict.state, 'conflict');
  assert.deepEqual(result.controls.conflict.result.error.details, baseline.conflict.calls[0].expect.error.details);
  assert.equal(result.controls.conflict.contract.error.retryClass, baseline.conflict.calls[0].expect.error.retryClass);
  if (surface === 'ops') {
    assert.equal(select('approval').length, 1);
    const approvalId = baseline.approval.calls[0].expect.ok.approval_id;
    assert.deepEqual(result.controls.approval, {
      result: { data: null, error: null, pendingApproval: { approval_id: approvalId } },
      contract: { data: baseline.approval.calls[0].expect.ok },
      state: 'awaiting_approval',
      final: { state: 'executed', approval: { approvalId, state: 'executed' } }
    });
    assert.deepEqual(pick(r => r.route === '/approvals').map(r => r.query.page), ['1', '2']);
  }
  for (const code of [1102, 1200, 1301, 1303, 1100, 1101]) {
    const entry = result.logout[code];
    assert.equal(entry.result.error.code, code === 1101 ? 1102 : code);
    assert.equal(entry.contract.code, code);
    const modal = [1200, 1301, 1303].includes(code);
    const before = modal ? ['dialog:' + code] : code === 1100 ? [] : ['logout'];
    assert.deepEqual(entry.beforeDismiss, before);
    assert.deepEqual(entry.after, modal ? [...before, 'logout'] : before);
    assert.deepEqual(entry.events, code === 1101 ? ['console.sdk.reauth_required'] : []);
    assert.equal(entry.state, code === 1101 ? 'reauth_required' : code === 1100 ? 'authenticated' : 'anonymous');
    const statuses = pick(r => r.mount === 'status-' + code);
    assert.equal(statuses.length, code === 1101 ? 2 : 1);
  }

  const ids = new Map();
  const traces = new Map();
  const spans = new Set();
  const group = (map, value) => {
    if (!map.has(value)) map.set(value, map.size + 1);
    return map.get(value);
  };
  // Concurrent probes may reach the server in a different order. The order of retries per probe is preserved.
  const byCall = r => JSON.stringify([r.environment, r.mount, r.route, r.query, r.method]);
  const requests = receipts.toSorted((a, b) => byCall(a).localeCompare(byCall(b))).map(receipt => {
    const { headers, body } = receipt;
    assert.equal(headers['accept-language'], 'en-US');
    assert.equal(headers.cookie, null);
    assert.equal(headers['x-tenant-id'], surface === 'ops' ? 'fixture-tenant' : null);
    assert.ok(headers['x-sdk-version']);
    const trace = headers.traceparent?.match(/^00-([0-9a-f]{32})-([0-9a-f]{16})-01$/);
    assert.ok(trace, 'Expected a sampled W3C trace');
    assert.ok(!spans.has(trace[2]), 'Each exchange needs its own span');
    spans.add(trace[2]);
    const stable = { ...headers, traceparent: group(traces, trace[1]) };
    const requestId = headers['x-request-id'];
    if (receipt.method === 'GET') {
      assert.equal(requestId, null);
      assert.equal(body, null);
      return { ...receipt, headers: stable };
    }
    assert.match(requestId, /^[0-9a-f]{8}-[0-9a-f]{4}-7[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/);
    assert.equal(body.request_id, requestId);
    const id = group(ids, requestId);
    return { ...receipt, headers: { ...stable, 'x-request-id': id }, body: { ...body, request_id: id } };
  });
  result.timedOut.error.requestId = ids.get(result.timedOut.error.requestId);
  return { result, requests };
}

for (const surface of Object.keys(apiSurface)) {
  test(surface + ' CS-01, CS-04–CS-09 and CS-13 match in Node TS and Chrome WASM', { timeout: 85_000 }, async () => {
    const ts = normalize(await execute(surface, 'ts'), surface);
    const wasm = normalize(await execute(surface, 'wasm'), surface);
    assert.deepEqual(wasm, ts);
  });
}
