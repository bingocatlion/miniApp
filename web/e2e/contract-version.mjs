import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { createServer } from 'node:http';
import { readFile } from 'node:fs/promises';
import { createRequire } from 'node:module';
import { fileURLToPath } from 'node:url';

// Use the browser runtime already declared by the web SDK.
const { chromium } = createRequire(new URL('../../sdk/platforms/web/package.json', import.meta.url))('playwright-core');
const workspace = fileURLToPath(new URL('..', import.meta.url));
const { contract_hash: hash } = JSON.parse(await readFile(new URL('../../docs/contracts/catalog.json', import.meta.url), 'utf8'));
const localRelease = `dev-${hash}`;
const expectedNotice = 'The console version is out of date';
const versionPath = '/api/v1/version';
const fixtures = {
  '/auth/login': { access_token: 'fixture-access', refresh_token: 'fixture-refresh', expires_in: 900, user: 'fixture-user' },
  '/user/info': { user_ref: 'fixture-user', username: 'Fixture', roles: [], buttons: [], home_path: '/home', locale: 'en-US', orgs: [] },
  '/menu/user': [{ id: 1, name: 'home', path: '/home', component: 'view.home', meta: { title: 'Home' } }]
};

let scenario = 'mismatch';
let probeHeaders;
let releaseVersionResponse;
const upstream = createServer((request, response) => {
  const path = new URL(request.url, 'http://127.0.0.1').pathname;
  response.setHeader('Content-Type', 'application/json');
  if (path === versionPath) {
    probeHeaders = request.headers;
    const body = { build: 'fixture', contract_release_id: 'ffffff00ffff-abcdef01', min_sdk_version: '0.1.0' };
    if (scenario === 'unavailable') {
      response.writeHead(503).end(JSON.stringify(body));
    } else if (scenario === 'slow') {
      releaseVersionResponse.resolve(() => response.end(JSON.stringify(body)));
    } else {
      if (scenario === 'equal') body.contract_release_id = localRelease;
      if (scenario === 'malformed') body.contract_release_id = 'invalid';
      response.end(JSON.stringify(body));
    }
    return;
  }
  const operation = path.replace(/^\/api\/v1\/(dev|tenant|admin)/, '');
  if (path === '/api/v1/public/tenant-branding') {
    return response.end(JSON.stringify({ code: 0, data: {
      tenant_ref: 'mp_tnt_0000000000000000000000000A', name: 'Fixture Tenant', primary_color: '#0a7cff', locales: ['en-US']
    } }));
  }
  if (Object.hasOwn(fixtures, operation)) {
    return response.end(JSON.stringify({ code: 0, data: fixtures[operation] }));
  }
  return response.writeHead(404).end(JSON.stringify({ code: 1002 }));
});

/** Listens on a random loopback port. */
async function listen(server) {
  await new Promise(resolve => server.listen(0, '127.0.0.1', resolve));
  return server.address().port;
}

/** Waits for the real dev server to serve its HTML entry. */
async function awaitApp(origin, server) {
  for (let attempt = 0; attempt < 80; attempt++) {
    try {
      if ((await fetch(origin)).ok) return;
    } catch (error) {
      if (!(error instanceof TypeError)) throw error;
    }
    assert.equal(server.exitCode, null, 'Console dev server exited');
    await new Promise(resolve => setTimeout(resolve, 250));
  }
  assert.fail('The console did not start on loopback');
}

/** Signs in through the regular UI and waits for the authenticated route. */
async function signIn(page) {
  await page.locator('input[autocomplete=username]').fill('fixture-user');
  await page.locator('input[autocomplete=current-password]').fill('fixture-password');
  await page.locator('form button[type=submit]').click();
  await page.waitForURL(url => url.pathname === '/home');
}

/** Checks a version scenario against the real console and Vite proxy. */
async function checkScenario(browser, origin, selected) {
  scenario = selected;
  probeHeaders = undefined;
  releaseVersionResponse = Promise.withResolvers();
  const context = await browser.newContext({ locale: 'en-US' });
  try {
    await context.route('**/*', route => new URL(route.request().url()).origin === origin ? route.continue() : route.abort());
    await context.addCookies([{ name: 'fixture_cookie', value: 'should-not-reach-health', url: origin }]);
    const page = await context.newPage();
    const versionResponse = page.waitForResponse(response => new URL(response.url()).pathname === versionPath);
    const notice = page.getByRole('status').filter({ hasText: expectedNotice });
    await page.goto(origin + '/login');
    assert.equal(await page.locator('meta[name="contract_release_id"]').getAttribute('content'), localRelease);
    if (selected === 'slow') {
      const release = await releaseVersionResponse.promise;
      await signIn(page);
      assert.equal(await notice.count(), 0);
      release();
    }
    const response = await versionResponse;
    assert.equal(response.status(), selected === 'unavailable' ? 503 : 200);
    assert.equal(probeHeaders.authorization, undefined);
    assert.equal(probeHeaders.cookie, undefined);
    assert.equal(probeHeaders['x-sdk-version'], undefined);
    if (selected === 'mismatch' || selected === 'slow') {
      await notice.waitFor({ timeout: 5000 });
    }
    if (selected !== 'slow') await signIn(page);
    assert.equal(await notice.count(), selected === 'mismatch' || selected === 'slow' ? 1 : 0);
  } finally {
    await context.close();
  }
}

/** Boots a console wired to the fixture and runs each applicable scenario. */
async function checkConsole(browser, app, surface, apiOrigin) {
  const socket = createServer();
  const port = await listen(socket);
  await new Promise(resolve => socket.close(resolve));
  const origin = 'http://127.0.0.1:' + port;
  const server = spawn('pnpm', ['-F', '@mp/' + app, 'dev', '--host', '127.0.0.1', '--port', String(port), '--strictPort'], {
    cwd: workspace,
    detached: true,
    stdio: 'inherit',
    env: {
      ...process.env,
      MP_CONTRACT_RELEASE_ID: localRelease,
      VITE_SERVICE_BASE_URL: `${apiOrigin}/api/v1/${surface}`,
      VITE_OTHER_SERVICE_BASE_URL: JSON.stringify({ public: apiOrigin + '/api/v1/public' })
    }
  });
  try {
    await awaitApp(origin, server);
    const scenarios = app === 'developer'
      ? ['mismatch', 'equal', 'unavailable', 'malformed', 'slow']
      : ['mismatch', 'equal'];
    for (const selected of scenarios) {
      await checkScenario(browser, origin, selected);
      console.log(`${app}: ${selected} version and non-blocking sign-in passed`);
    }
  } finally {
    if (server.exitCode === null) process.kill(-server.pid, 'SIGTERM');
  }
}

let browser;
try {
  const apiOrigin = 'http://127.0.0.1:' + await listen(upstream);
  browser = await chromium.launch({ channel: 'chrome', headless: true });
  for (const [app, surface] of [['developer', 'dev'], ['tenant', 'tenant'], ['operations', 'admin']]) {
    await checkConsole(browser, app, surface, apiOrigin);
  }
} finally {
  await browser?.close();
  upstream.close();
}
