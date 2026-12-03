import assert from 'node:assert/strict';
import { createServer } from 'node:http';
import { readFileSync } from 'node:fs';
import { after, before, test } from 'node:test';
import { fileURLToPath } from 'node:url';
import { PERM } from '../../sdk/console-sdk/dist/index.js';
import { chromium, listen, signIn, startConsole } from './console-app.mjs';

const { contract_hash: hash } = JSON.parse(readFileSync(new URL('../../docs/contracts/catalog.json', import.meta.url), 'utf8'));
const fixtures = [
  {
    app: 'developer', surface: 'dev', menu: 'apps', menuTitle: 'Mini apps', denied: 'orgs', deniedTitle: 'Developer organizations',
    view: '/src/views/apps/overview.vue',
    roles: ['DeveloperOwner', 'DeveloperViewer'],
    read: PERM.dev.apps.list, extra: PERM.dev.apps.hostBindings.list,
    ordinary: PERM.dev.apps.update, dangerous: PERM.dev.apps.secret.rotate, required: 'DeveloperAdmin'
  },
  {
    app: 'tenant', surface: 'tenant', menu: 'host-apps', menuTitle: 'Host apps', denied: 'settings', deniedTitle: 'Tenant settings',
    view: '/src/views/host-apps/overview.vue',
    roles: ['TenantOwner', 'TenantHostAdmin'],
    read: PERM.tenant.hostApps.list, extra: PERM.tenant.settings.get,
    ordinary: PERM.tenant.hostApps.update, dangerous: PERM.tenant.hostApps.suspend, required: 'TenantAdmin'
  },
  {
    app: 'operations', surface: 'admin', menu: 'apps', menuTitle: 'Mini apps', denied: 'tenants', deniedTitle: 'Tenants',
    view: '/src/views/apps/index.vue',
    roles: ['PlatformAdmin', 'PlatformReviewer'],
    read: PERM.admin.apps.list, extra: PERM.admin.tenants.get,
    ordinary: PERM.admin.apps.restore, dangerous: PERM.admin.apps.forceOffline, required: 'PlatformAdmin / PlatformSecurity'
  }
];
const password = 'Console-fixture+only!';
const item = 'fixture-item';
const fixtureView = '/@fs' + fileURLToPath(new URL('../packages/console-sdk-adapter/tests/permission-journey.mjs', import.meta.url));
const catalog = JSON.parse(readFileSync(new URL('../../docs/contracts/catalog.json', import.meta.url), 'utf8'));
let browser;

before(async () => { browser = await chromium.launch({ channel: 'chrome', headless: true }); });
after(async () => { await browser?.close(); });

/** Resolves the real generated route for a catalog permission. */
function endpoint(id, surface) {
  const api = catalog.methods.find(operation => operation.id === id)?.routes.find(route => route.surface === surface);
  assert.ok(api, 'No catalog route for ' + id);
  return { path: api.path.replace(/\{[^}]+\}/g, item), method: api.method, id };
}

/** Returns local accounts whose menus and grants differ at the API boundary. */
function mockGateway(fixture) {
  const prefix = '/api/v1/' + fixture.surface;
  const token = role => 'fixture-' + fixture.surface + '-' + role;
  const loginName = role => fixture.app === 'developer' ? role + '@fixture.invalid' : role;
  const paths = Object.fromEntries(['read', 'extra', 'ordinary', 'dangerous'].map(key => [key, endpoint(fixture[key], fixture.surface)]));
  const calls = [];
  const errors = [];
  const gateway = createServer((req, res) => {
    void handle(req, res).catch(error => {
      errors.push(error.message);
      res.writeHead(500, { 'Content-Type': 'application/json' }).end(JSON.stringify({ code: 1000 }));
    });
  });

  /** Handles HTTP fixtures and keeps portal sign-in and browser requests on loopback. */
  async function handle(req, res) {
    const url = new URL(req.url, 'http://127.0.0.1');
    const send = (data, code = 0, status = 200, details) => {
      res.writeHead(status, { 'Content-Type': 'application/json' }).end(JSON.stringify({ code, data, details }));
    };
    if (url.pathname === '/api/v1/version') {
      res.writeHead(200, { 'Content-Type': 'application/json' }).end(JSON.stringify({
        build: 'fixture', contract_release_id: 'dev-' + hash, min_sdk_version: '0.1.0'
      }));
      return;
    }
    if (url.pathname === '/api/v1/public/tenant-branding') return send({
      tenant_ref: 'mp_tnt_0000000000000000000000000A', name: 'Fixture Tenant', primary_color: '#0a7cff', locales: ['en-US']
    });
    if (!url.pathname.startsWith(prefix + '/')) return send(null, 1002, 404);
    const parts = [];
    for await (const part of req) parts.push(part);
    const body = parts.length ? JSON.parse(Buffer.concat(parts)) : null;
    const authorization = req.headers.authorization;
    const role = fixture.roles.find(value => authorization === 'Bearer ' + token(value));
    calls.push({ path: url.pathname, method: req.method, authorization, body, requestId: req.headers['x-request-id'] });
    if (url.pathname === prefix + '/auth/login') {
      const account = fixture.roles.find(value => body.username === loginName(value));
      assert.ok(account && body.password === password);
      return send({ access_token: token(account), refresh_token: 'fixture-refresh', expires_in: 900, user: loginName(account) });
    }
    if (!role) return send(null, 1102, 401);
    const privileged = role === fixture.roles[0];
    if (url.pathname === prefix + '/user/info') return send({
      user_ref: loginName(role), username: role, roles: [role], home_path: '/home', locale: 'en-US', orgs: [],
      buttons: [fixture.read, ...(privileged ? [fixture.extra, fixture.ordinary, fixture.dangerous] : [])]
    });
    if (url.pathname === prefix + '/menu/user') return send([
      { id: 1, name: 'home', path: '/home', component: 'view.home', meta: { title: 'Home' } },
      { id: 2, name: fixture.menu, path: '/' + fixture.menu, component: 'view.' + fixture.menu, meta: { title: 'Granted area' } },
      ...(privileged ? [
        { id: 3, name: fixture.denied, path: '/' + fixture.denied, component: 'view.' + fixture.denied, meta: { title: 'Privileged area' } }
      ] : [])
    ]);
    if (url.pathname === prefix + '/auth/logout') return send({});
    const operation = Object.keys(paths).find(key => paths[key].path === url.pathname && paths[key].method === req.method);
    if (!operation) return send(null, 1002, 404);
    if (operation !== 'read' && !privileged) return send(null, 1103, 403);
    if (operation === 'dangerous' && fixture.surface === 'admin') return send(null, 3902, 202, { approval_id: 'apr_fixture' });
    return send({ operation, item });
  }

  return { gateway, calls, errors, paths, token, loginName };
}

/** Exercises the actual portal shell and the permission controls mounted in an authorized route. */
async function journey(console, mock, fixture, role) {
  const context = await browser.newContext({ locale: 'en-US' });
  const privileged = role === fixture.roles[0];
  const requestStart = mock.calls.length;
  const sdkSurface = fixture.surface === 'admin' ? 'ops' : fixture.surface;
  try {
    const assets = [];
    await context.addInitScript(() => {
      const dispatch = window.fetch.bind(window);
      window.consoleNativeExchanges = [];
      window.fetch = (request, init) => {
        if (request instanceof Request) {
          const url = new URL(request.url);
          if (url.pathname.startsWith('/proxy-default/api/v1/')) {
            window.consoleNativeExchanges.push({
              path: url.pathname.slice('/proxy-default'.length),
              method: request.method,
              authorization: request.headers.get('Authorization'),
              credentials: request.credentials
            });
          }
        }
        return dispatch(request, init);
      };
    });
    const page = await context.newPage();
    const errors = [];
    page.on('pageerror', error => errors.push(error.message));
    await context.route('**/*', route => {
      const url = new URL(route.request().url());
      if (url.origin !== console.origin) return route.abort();
      if (url.pathname.endsWith('.wasm')) assets.push(url.pathname);
      if (url.pathname !== fixture.view) return route.continue();
      return route.fulfill({
        contentType: 'text/javascript',
        body: 'export { default } from ' + JSON.stringify(fixtureView + '?surface=' + sdkSurface)
      });
    });
    await page.goto(console.origin + '/login');
    await page.locator('input[autocomplete=username]').waitFor();
    assert.deepEqual(assets, [], 'The sign-in page must not request WASM');
    await signIn(page, mock.loginName(role), password);
    assert.deepEqual(assets, [], 'The portal must finish profile and menu bootstrap before requesting WASM');
    const prefix = '/api/v1/' + fixture.surface;
    const expectedBearer = 'Bearer ' + mock.token(role);
    assert.deepEqual(mock.calls.slice(requestStart).map(call => [call.path, call.authorization]), [
      [prefix + '/auth/login', undefined],
      [prefix + '/user/info', expectedBearer],
      [prefix + '/menu/user', expectedBearer]
    ]);
    const menu = page.locator('.n-menu').first();
    await menu.getByText(fixture.deniedTitle, { exact: true }).waitFor({
      state: privileged ? 'visible' : 'hidden', timeout: 6000
    });
    const routes = await page.evaluate(async ({ allowed, denied }) => {
      const { router } = await import('/src/router/index.ts');
      return { allowed: router.hasRoute(allowed), denied: router.hasRoute(denied) };
    }, { allowed: fixture.menu, denied: fixture.denied });
    assert.deepEqual(routes, { allowed: true, denied: privileged });
    await menu.getByText(fixture.menuTitle, { exact: true }).click({ timeout: 8000 });
    await page.waitForURL(url => url.pathname === '/' + fixture.menu, { timeout: 10_000 });
    try {
      await page.getByTestId('console-permission-journey').waitFor({ timeout: 5000 });
      await page.getByTestId('console-engine').getByText('wasm', { exact: true }).waitFor({ timeout: 8000 });
    } catch (error) {
      assert.deepEqual(errors, [], 'Console browser errors');
      throw error;
    }
    assert.equal(await page.getByTestId('console-list').textContent(), 'read');
    assert.deepEqual(assets, ['/console-wasm/mp_console_' + sdkSurface + '_bg.wasm']);
    const ordinary = page.getByRole('button', { name: 'Ordinary action', includeHidden: true });
    const dangerous = page.getByRole('button', { name: 'Dangerous action' });
    const extra = page.getByTestId('privileged-read');
    assert.equal(await extra.count(), privileged ? 1 : 0);
    assert.equal(await ordinary.isVisible(), privileged);
    assert.equal(await dangerous.isVisible(), true);
    assert.equal(await dangerous.isEnabled(), privileged);
    if (privileged) {
      assert.equal(await extra.textContent(), 'extra');
      assert.equal(await dangerous.getAttribute('title'), null);
      await ordinary.click();
      await page.getByTestId('ordinary-state').getByText('success', { exact: true }).waitFor();
      await dangerous.click();
      const state = fixture.surface === 'admin' ? 'awaiting_approval' : 'success';
      await page.getByTestId('dangerous-state').getByText(state, { exact: true }).waitFor();
    } else {
      assert.equal(await ordinary.count(), 1, 'The real auth directive must hide the ordinary control');
      assert.equal(await dangerous.getAttribute('title'), 'Requires ' + fixture.required + ' (current: ' + role + ')');
      await ordinary.dispatchEvent('click');
      await page.getByTestId('ordinary-state').getByText('forbidden', { exact: true }).waitFor();
      await dangerous.dispatchEvent('click');
      assert.equal(await page.getByTestId('dangerous-state').textContent(), 'idle');
    }

    const expected = privileged ? ['read', 'extra', 'ordinary', 'dangerous'] : ['read'];
    const requests = mock.calls.slice(requestStart + 3);
    const witness = expected.map(key => {
      const { path, method } = mock.paths[key];
      return { path, method, authorization: expectedBearer };
    });
    const ordered = records => records.toSorted((a, b) => a.path.localeCompare(b.path) || a.method.localeCompare(b.method));
    assert.deepEqual(ordered(requests.map(({ path, method, authorization }) => ({ path, method, authorization }))), ordered(witness));
    assert.deepEqual(ordered(await page.evaluate(() => window.consoleNativeExchanges)), ordered(witness.map(record => ({ ...record, credentials: 'omit' }))));
    for (const request of requests.filter(call => call.method !== 'GET')) {
      assert.match(request.requestId, /^[0-9a-f]{8}-[0-9a-f]{4}-7[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/);
      assert.equal(request.body.request_id, request.requestId);
    }
    assert.deepEqual(errors, []);
  } finally {
    await context.close();
  }
}

for (const fixture of fixtures) {
  test(fixture.app + ' WASM login, dynamic menu and permission journey', { timeout: 65_000 }, async t => {
    const mock = mockGateway(fixture);
    const apiOrigin = await listen(mock.gateway);
    t.after(() => { mock.gateway.close(); mock.gateway.closeAllConnections(); });
    const console = await startConsole({ ...fixture, gateway: apiOrigin });
    t.after(() => console.close());
    for (const role of fixture.roles) await journey(console, mock, fixture, role);
    assert.deepEqual(mock.errors, []);
  });
}
