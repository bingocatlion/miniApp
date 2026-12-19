import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { createServer } from 'node:net';
import { createRequire } from 'node:module';
import { fileURLToPath } from 'node:url';

// Use the Playwright version already installed for the web SDK.
const { chromium } = createRequire(new URL('../../sdk/platforms/web/package.json', import.meta.url))('playwright-core');
const workspace = fileURLToPath(new URL('..', import.meta.url));
const socket = createServer();
await new Promise(resolve => socket.listen(0, '127.0.0.1', resolve));
const port = socket.address().port;
await new Promise(resolve => socket.close(resolve));
const origin = 'http://127.0.0.1:' + port;
const server = spawn('pnpm', ['-F', '@mp/operations', 'dev', '--host', '127.0.0.1', '--port', String(port), '--strictPort'], {
  cwd: workspace, detached: true, stdio: 'inherit'
});
const tenantA = 'mp_tnt_0000000000000000000000000A';
const tenantB = 'mp_tnt_0000000000000000000000000B';
let browser;
try {
  browser = await chromium.launch({ channel: 'chrome', headless: true });
  let ready = false;
  for (let i = 0; i < 50; i++) {
    try {
      ready = (await fetch(origin)).ok;
    } catch (error) {
      if (!(error instanceof TypeError)) throw error;
    }
    if (ready) break;
    if (server.exitCode !== null) throw new Error('Operations dev server exited');
    await new Promise(resolve => setTimeout(resolve, 250));
  }
  assert.ok(ready, 'The Operations app did not start on loopback');
  const context = await browser.newContext({ locale: 'en-US' });
  const page = await context.newPage();
  const calls = [];
  let permitTenantSelection = true;
  await page.route('**/*', async route => {
    const url = new URL(route.request().url());
    if (url.origin !== origin) return route.abort();
    const marker = '/api/v1/admin';
    if (!url.pathname.includes(marker)) return route.continue();
    const operation = url.pathname.slice(url.pathname.indexOf(marker) + marker.length);
    const tenant = route.request().headers()['x-tenant-id'];
    calls.push({ operation, tenant });
    const payloads = {
      '/auth/login': { access_token: 'fixture-access', refresh_token: 'fixture-refresh', expires_in: 900, user: 'ops-fixture' },
      '/user/info': { user_ref: 'ops-fixture', username: 'Operator', roles: ['PlatformAdmin'], buttons: permitTenantSelection ? ['admin.tenants.list'] : [], home_path: '/home', locale: 'en-US', orgs: [] },
      '/menu/user': [{ id: 1, name: 'home', path: '/home', component: 'view.home', meta: { title: 'Home' } }],
      '/auth/logout': {}
    };
    if (operation === '/tenants') {
      return route.fulfill({ json: { code: 0, data: [
        { tenant_ref: tenantA, name: 'Acme', state: 'active' },
        { tenant_ref: tenantB, name: 'Bravo', state: 'active' }
      ], pagination: { page: 1, page_size: 100, total: 2 } } });
    }
    if (Object.hasOwn(payloads, operation)) return route.fulfill({ json: { code: 0, data: payloads[operation] } });
    return route.fulfill({ status: 404, json: { code: 1002 } });
  });
  await page.goto(origin + '/login');
  await page.locator('input[autocomplete=username]').fill('fixture-ops');
  await page.locator('input[autocomplete=current-password]').fill('fixture-password');
  await page.locator('form button[type=submit]').click();
  await page.waitForURL(url => url.pathname === '/home');
  const switcher = page.getByTestId('ops-tenant-switcher');
  await switcher.waitFor({ timeout: 6000 });
  const home = page.getByRole('heading', { name: 'Home', exact: true });
  await home.evaluate(node => node.setAttribute('data-previous-tenant', 'true'));
  await switcher.getByLabel('Switch tenant').click();
  await page.getByText('Acme', { exact: true }).click();
  await home.waitFor();
  await page.locator('[data-previous-tenant]').waitFor({ state: 'detached' });
  const probe = async () => page.evaluate(async () => {
    const { getConsoleApi } = await import('/src/service/request/index.ts');
    return (await getConsoleApi()).api.tenants.list();
  });
  await probe();
  assert.equal(calls.at(-1).tenant, tenantA);
  const beforeReload = calls.length;
  await page.reload();
  await switcher.getByText('Acme', { exact: true }).waitFor();
  assert.deepEqual(calls.slice(beforeReload).filter(call => call.operation === '/menu/user').map(call => call.tenant), [tenantA]);
  await probe();
  assert.equal(calls.at(-1).tenant, tenantA);
  await switcher.click();
  await page.getByText('Bravo', { exact: true }).click();
  await probe();
  assert.equal(calls.at(-1).tenant, tenantB);
  await switcher.click();
  await page.getByText('All tenants', { exact: true }).click();
  await probe();
  assert.equal(calls.at(-1).tenant, undefined);
  await page.reload();
  await switcher.getByText('All tenants', { exact: true }).waitFor();
  await probe();
  assert.equal(calls.at(-1).tenant, undefined);

  await switcher.click();
  await page.getByText('Acme', { exact: true }).click();
  await switcher.getByText('Acme', { exact: true }).waitFor();
  permitTenantSelection = false;
  const requestCount = calls.length;
  await page.reload();
  await page.getByText('Operator', { exact: true }).waitFor();
  assert.equal(await switcher.count(), 0);
  assert.equal(calls.slice(requestCount).filter(call => call.operation === '/tenants').length, 0);
  assert.deepEqual(calls.slice(requestCount).filter(call => call.operation === '/menu/user').map(call => call.tenant), [undefined]);

  console.log('Operations browser: selected A/B, reset the mounted route, restored the tenant before loading the menu, cleared the header, and hid the picker without the directory grant');
} finally {
  await browser?.close();
  if (server.exitCode === null) process.kill(-server.pid, 'SIGTERM');
}
