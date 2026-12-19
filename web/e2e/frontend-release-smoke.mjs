import assert from 'node:assert/strict';
import { execFile } from 'node:child_process';
import { mkdir, writeFile } from 'node:fs/promises';
import { join, resolve } from 'node:path';
import { after, before, test } from 'node:test';
import { fileURLToPath } from 'node:url';
import { promisify, stripVTControlCharacters } from 'node:util';
import { preview } from 'vite';
import { chromium } from './console-app.mjs';
import { startLiveStack, startTenantBrowserOrigin } from './console-live-stack.mjs';

const exec = promisify(execFile);
const workspace = fileURLToPath(new URL('../', import.meta.url));
const reportDir = resolve(process.env.MP_TEST_G1_REPORT_DIR ?? 'output/F8-G1');
const viewport = { width: 1280, height: 900 };
const consoles = {
  developer: 'MP Developer',
  tenant: null,
  operations: 'MP Ops'
};
let stack;
let releaseId;

before(async () => {
  await mkdir(reportDir, { recursive: true });
  stack = await startLiveStack();
  const version = await fetch(stack.apiOrigin + '/api/v1/version');
  assert.equal(version.status, 200);
  releaseId = (await version.json()).contract_release_id;
  assert.match(releaseId, /-[0-9a-f]{8}$/);

  try {
    const { stdout, stderr } = await exec('pnpm', ['-r', '--filter', './apps/*', 'build'], {
      cwd: workspace,
      env: { ...process.env, MP_CONTRACT_RELEASE_ID: releaseId, npm_config_manage_package_manager_versions: 'false' },
      maxBuffer: 8 * 1024 * 1024
    });
    await writeFile(join(reportDir, 'build.log'), stripVTControlCharacters(stdout + stderr));
  } catch (error) {
    await writeFile(join(reportDir, 'build.log'), stripVTControlCharacters((error.stdout ?? '') + (error.stderr ?? '')));
    throw error;
  }
});

after(async () => stack?.close());

/** Serves an unchanged release directory and routes its public API calls to the disposable local server. */
async function openApp(t, app) {
  const tenant = app === 'tenant';
  const domain = stack.receipt.tenant_domain;
  const appServer = await preview({
    configFile: false,
    root: join(workspace, 'apps', app),
    logLevel: 'error',
    preview: {
      host: '127.0.0.1', port: 0, strictPort: true,
      allowedHosts: tenant ? [domain] : [],
      proxy: { '/api/v1': { target: tenant ? stack.tenantOrigin : stack.apiOrigin, changeOrigin: true } }
    }
  });
  t.after(() => appServer.close());
  const loopback = 'http://127.0.0.1:' + appServer.httpServer.address().port;
  const edge = tenant ? await startTenantBrowserOrigin(loopback, domain) : undefined;
  if (edge) t.after(edge.close);
  const args = ['--no-proxy-server'];
  if (edge) args.push(`--host-resolver-rules=MAP ${domain} 127.0.0.1`, `--ignore-certificate-errors-spki-list=${edge.certificatePin}`);
  const browser = await chromium.launch({ channel: 'chrome', args });
  t.after(() => browser.close());
  const origin = edge?.origin ?? loopback;
  const context = await browser.newContext({ locale: 'en-US', viewport, reducedMotion: 'reduce', serviceWorkers: 'block' });
  await context.route('**/*', async route => {
    const url = new URL(route.request().url());
    if (url.origin === origin) return route.continue();
    if (tenant && url.origin === 'https://api.example.com' && url.pathname === '/api/v1/public/tenant-branding') {
      assert.equal(url.searchParams.get('domain'), domain);
      const response = await fetch(stack.tenantOrigin + url.pathname + url.search);
      return route.fulfill({ status: response.status, json: await response.json(), headers: { 'Access-Control-Allow-Origin': origin } });
    }
    return route.abort();
  });
  const page = await context.newPage();
  const pageErrors = [];
  page.on('pageerror', error => pageErrors.push(error.message));
  return { page, origin, pageErrors };
}

/** Captures an actual application page once the asserted UI is visible. */
async function capture(page, app) {
  await page.evaluate(() => document.fonts.ready);
  await page.locator('#nprogress').waitFor({ state: 'detached', timeout: 5000 });
  await page.screenshot({ path: join(reportDir, `${app}.png`), animations: 'disabled' });
}

for (const [app, title] of Object.entries(consoles)) {
  test(`${app} serves a working login page from its release build`, { timeout: 30_000 }, async t => {
    const { page, origin, pageErrors } = await openApp(t, app);
    const branding = app === 'tenant'
      ? page.waitForResponse(reply => new URL(reply.url()).pathname === '/api/v1/public/tenant-branding')
      : undefined;
    const login = await page.goto(origin + '/login');
    assert.equal(login.status(), 200);
    const response = await branding;
    let expected = title;
    if (response) {
      assert.equal(response.status(), 200);
      const { code, data } = await response.json();
      assert.equal(code, 0);
      assert.ok(data.name);
      expected = data.name;
    }
    await page.getByRole('heading', { name: expected, exact: true }).waitFor();
    const password = page.locator('input[autocomplete=current-password]');
    await password.waitFor();
    assert.ok(await password.isEditable());
    assert.equal(await page.locator('meta[name=contract_release_id]').getAttribute('content'), releaseId);
    await capture(page, app);
    assert.deepEqual(pageErrors, []);
  });
}

test('website serves the public home and VitePress documentation from its release build', { timeout: 30_000 }, async t => {
  const { page, origin, pageErrors } = await openApp(t, 'website');
  const home = await page.goto(origin + '/?lang=en-US');
  assert.equal(home.status(), 200);
  await page.getByRole('heading', { level: 1 }).waitFor();
  const docs = page.getByRole('link', { name: 'Documentation', exact: true });
  await docs.waitFor();
  await capture(page, 'website');
  const [script] = await Promise.all([
    page.waitForResponse(reply => /^\/docs\/assets\/.*\.js$/.test(new URL(reply.url()).pathname), { timeout: 8000 }),
    docs.click()
  ]);
  assert.equal(script.status(), 200);
  await page.waitForURL(origin + '/docs/', { timeout: 8000 });
  await page.getByRole('heading', { name: 'MP Documentation', level: 1 }).waitFor({ timeout: 8000 });
  assert.deepEqual(pageErrors, []);
});
