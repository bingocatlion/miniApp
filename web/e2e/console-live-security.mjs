import assert from 'node:assert/strict';
import { execFile } from 'node:child_process';
import { mkdtemp, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { after, before, test } from 'node:test';
import { setTimeout as delay } from 'node:timers/promises';
import { fileURLToPath } from 'node:url';
import { promisify } from 'node:util';
import { preview } from 'vite';
import { PERM } from '../../sdk/console-sdk/dist/index.js';
import { chromium, signIn, submitCredentials } from './console-app.mjs';
import { startLiveStack, startTenantBrowserOrigin } from './console-live-stack.mjs';

const exec = promisify(execFile);
const tenantApp = fileURLToPath(new URL('../apps/tenant/', import.meta.url));
const config = fileURLToPath(new URL('../apps/tenant/tests/fixtures/security.vite.config.ts', import.meta.url));
const prefix = '/api/v1/tenant';
const profilePath = prefix + '/user/info';
const loginPath = prefix + '/auth/login';
const refreshPath = prefix + '/auth/refresh';
const logoutPath = prefix + '/auth/logout';
let stack;
let directory;
let server;
let edge;
let browser;

before(async () => {
  stack = await startLiveStack();
  directory = await mkdtemp(join(tmpdir(), 'mp-console-security-'));
  await exec('pnpm', ['exec', 'vp', 'build', '--config', config, '--mode', 'test', '--outDir', directory], {
    cwd: tenantApp, maxBuffer: 4 * 1024 * 1024,
    env: {
      ...process.env, npm_config_manage_package_manager_versions: 'false',
      VITE_MP_UI_GATES: 'N', VITE_MP_SDK_WASM: 'Y', VITE_AUTH_ROUTE_MODE: 'dynamic',
      VITE_SERVICE_BASE_URL: prefix, VITE_OTHER_SERVICE_BASE_URL: '{"public":"/api/v1/public"}'
    }
  });
  server = await preview({
    configFile: false, build: { outDir: directory }, logLevel: 'error',
    preview: {
      host: '127.0.0.1', port: 0, strictPort: true, allowedHosts: [stack.receipt.tenant_domain],
      proxy: { '/api/v1': { target: stack.tenantOrigin, changeOrigin: true } }
    }
  });
  edge = await startTenantBrowserOrigin('http://127.0.0.1:' + server.httpServer.address().port, stack.receipt.tenant_domain);
  browser = await chromium.launch({
    channel: 'chrome', headless: true,
    args: [
      '--no-proxy-server', `--host-resolver-rules=MAP ${stack.receipt.tenant_domain} 127.0.0.1`,
      `--ignore-certificate-errors-spki-list=${edge.certificatePin}`
    ]
  });
});

after(async () => {
  try {
    await browser?.close();
  } finally {
    edge?.close();
    await Promise.all([server?.close(), stack?.close()]);
    if (directory) await rm(directory, { recursive: true, force: true });
  }
});

/** Signs a fresh auditor into the built application and keeps its own test grant in process memory. */
async function withAuditor(t, check) {
  const context = await browser.newContext({ locale: 'en-US' });
  t.after(() => context.close());
  await context.route('**/*', route => new URL(route.request().url()).origin === edge.origin ? route.continue() : route.abort());
  const page = await context.newPage();
  await page.goto(edge.origin + '/login');
  const [login] = await Promise.all([
    page.waitForResponse(response => new URL(response.url()).pathname === prefix + '/auth/login'),
    signIn(page, stack.receipt.tenant_auditor_login, 'local_dev_only')
  ]);
  const { code, data } = await login.json();
  assert.equal(code, 0);
  await page.getByTestId('security-probe').waitFor();
  assert.equal((await sessionKeys(page)).length, 3);
  await check(page, data.access_token);
}

/** Reads the names of persisted credential fields without returning their contents. */
function sessionKeys(page) {
  return page.evaluate(() => Object.keys(localStorage).filter(key =>
    /^MP_TNT_(token|refreshToken|tokenExpiresAt)$/.test(key)));
}

/** Confirms the password screen and absence of persisted console credentials. */
async function assertSignedOut(page) {
  await page.locator('input[autocomplete=current-password]').waitFor();
  assert.deepEqual(await sessionKeys(page), []);
}

/** Waits for both SDK reads and verifies the modal before and after confirmation. */
async function checkModalSignOut(page, code, message) {
  const responses = ['0', '1'].map(probe => page.waitForResponse(reply => {
    const url = new URL(reply.url());
    return url.pathname === profilePath && url.searchParams.get('probe') === probe;
  }));
  const [first, second] = await Promise.all([...responses, page.getByRole('button', { name: 'Read profile pair' }).click()]);
  for (const denied of [first, second]) {
    assert.equal(denied.status(), 403);
    assert.equal((await denied.json()).code, code);
  }
  const dialog = page.locator('.n-dialog');
  await dialog.getByText(message).waitFor();
  assert.equal(await dialog.count(), 1);
  assert.equal(new URL(page.url()).pathname, '/home');
  assert.equal(await page.locator('input[autocomplete=current-password]').count(), 0);
  assert.equal((await sessionKeys(page)).length, 3);
  await dialog.getByRole('button', { name: /^(Confirm|确认|確定)$/ }).click();
  await Promise.all([assertSignedOut(page), dialog.waitFor({ state: 'detached' })]);
}

/** Waits for the real tenant directory to observe the fixture's persisted state. */
async function waitForProfileCode(token, expected) {
  let code;
  for (let attempt = 0; attempt < 36; attempt++) {
    const reply = await fetch(stack.tenantOrigin + profilePath, { headers: { Authorization: `Bearer ${token}` } });
    code = (await reply.json()).code;
    if (code === expected) return;
    await delay(1_000);
  }
  assert.equal(code, expected, 'The server tenant directory must observe the fixture state');
}

test('J09 leaves the revoke control enabled in the test build and displays the API denial', async t => {
  await withAuditor(t, async (page, token) => {
    const profile = await fetch(stack.tenantOrigin + profilePath, { headers: { Authorization: `Bearer ${token}` } });
    assert.equal(profile.status, 200);
    assert.ok(!(await profile.json()).data.buttons.includes(PERM.tenant.users.authorizations.revoke));
    const button = page.getByRole('button', { name: 'Revoke fixture authorization' });
    assert.equal(await button.isEnabled(), true);
    const [denied] = await Promise.all([
      page.waitForResponse(response => /^\/api\/v1\/tenant\/users\/[^/]+\/authorizations\/[^/]+$/.test(new URL(response.url()).pathname) &&
        response.request().method() === 'DELETE'),
      button.click()
    ]);
    assert.equal(denied.status(), 403);
    assert.equal((await denied.json()).code, 1103);
    await page.getByRole('alert').filter({ hasText: /没有执行此操作的权限|does not have permission for this action/ }).waitFor();
    assert.equal(new URL(page.url()).pathname, '/home');
  });
});

test('J10 refreshes once when 20 browser requests receive expiry and replays all through the real API', async t => {
  await withAuditor(t, async (page, token) => {
    const oldBearer = `Bearer ${token}`;
    const originals = new Map();
    const replays = new Map();
    const originalWave = Promise.withResolvers();
    const firstReplay = Promise.withResolvers();
    const refreshes = [];
    let expiredAttempts = 0;
    let replayAttempts = 0;
    const isProbe = url => url.pathname === profilePath && url.searchParams.has('probe');
    const traceId = headers => headers.traceparent?.split('-')[1];
    page.on('request', request => {
      if (new URL(request.url()).pathname === refreshPath) refreshes.push(request.method());
    });
    page.on('response', response => {
      if (isProbe(new URL(response.url())) && response.status() === 200) firstReplay.resolve();
    });
    await page.route(isProbe, async route => {
      const request = route.request();
      const headers = await request.allHeaders();
      const probe = Number(new URL(request.url()).searchParams.get('probe'));
      if (headers.authorization === oldBearer) {
        expiredAttempts++;
        originals.set(probe, traceId(headers));
        if (originals.size === 20) originalWave.resolve();
        await originalWave.promise;
        if (probe === 19) await firstReplay.promise;
        await route.fulfill({ status: 401, json: { code: 1101, message: 'Fixture access expiry' } });
        return;
      }
      replayAttempts++;
      replays.set(probe, { bearer: headers.authorization, trace: traceId(headers) });
      await route.continue();
    });
    try {
      await page.getByRole('button', { name: 'Read profile batch' }).click();
      await page.waitForFunction(() => document.querySelector('[data-testid="profile-results"]')?.textContent === 'wasm:20/20');
      assert.deepEqual(refreshes, ['POST']);
      assert.equal(expiredAttempts, 20);
      assert.equal(replayAttempts, 20);
      assert.equal(originals.size, 20);
      assert.equal(replays.size, 20);
      const bearer = replays.get(0)?.bearer;
      assert.ok(bearer?.startsWith('Bearer ') && bearer !== oldBearer, 'Real refresh must return a different access grant');
      for (let probe = 0; probe < 20; probe++) {
        assert.match(originals.get(probe), /^[0-9a-f]{32}$/);
        assert.ok(replays.get(probe)?.bearer === bearer, `Probe ${probe} did not use the rotated grant`);
        assert.equal(replays.get(probe)?.trace, originals.get(probe));
      }
      assert.equal(new URL(page.url()).pathname, '/home');
    } finally {
      originalWave.resolve();
      firstReplay.resolve();
      await page.unrouteAll({ behavior: 'wait' });
    }
  });
});

test('an actual revoked console session returns 1102 and signs out without a dialog or refresh', async t => {
  await withAuditor(t, async (page, token) => {
    const revocation = await fetch(stack.tenantOrigin + logoutPath, {
      method: 'POST', headers: { Authorization: `Bearer ${token}`, 'Content-Type': 'application/json' }, body: '{}'
    });
    assert.equal(revocation.status, 200);
    const followUps = [];
    page.on('request', request => {
      const path = new URL(request.url()).pathname;
      if (path === refreshPath || path === logoutPath) followUps.push(path);
    });
    const [denied] = await Promise.all([
      page.waitForResponse(response => new URL(response.url()).pathname === profilePath && response.status() === 401),
      page.getByRole('button', { name: 'Read profile pair' }).click()
    ]);
    assert.equal((await denied.json()).code, 1102);
    await assertSignedOut(page);
    assert.equal(await page.locator('.n-dialog').count(), 0);
    assert.deepEqual(followUps, []);
  });
});

test('real 1100 and 1203 credential failures show an error and preserve the authenticated session', async t => {
  await withAuditor(t, async page => {
    const checks = [
      { path: loginPath, code: 1100, button: 'Check rejected sign-in', message: /登录失败|sign-in failed/i },
      { path: prefix + '/auth/password:change', code: 1203, button: 'Check rejected password change', message: /密码不正确|password is incorrect/i }
    ];
    for (const { path, code, button, message } of checks) {
      const [response] = await Promise.all([
        page.waitForResponse(reply => new URL(reply.url()).pathname === path),
        page.getByRole('button', { name: button }).click()
      ]);
      assert.equal((await response.json()).code, code);
      await page.getByRole('alert').filter({ hasText: message }).waitFor();
      assert.equal(await page.locator('.n-dialog').count(), 0);
      assert.equal((await sessionKeys(page)).length, 3);
    }
    await page.getByRole('button', { name: 'Read profile pair' }).click();
    await page.waitForFunction(() => document.querySelector('[data-testid="profile-results"]')?.textContent === 'wasm:2/2');
    assert.equal(new URL(page.url()).pathname, '/home');
  });
});

test('the login UI renders a real 1200 after account disable atomically revokes the previous session', async t => {
  await withAuditor(t, async page => {
    await stack.setFixtureAuditorActive(false);
    try {
      const [revoked] = await Promise.all([
        page.waitForResponse(reply => new URL(reply.url()).pathname === profilePath),
        page.getByRole('button', { name: 'Read profile pair' }).click()
      ]);
      assert.equal(revoked.status(), 401);
      assert.equal((await revoked.json()).code, 1102);
      await assertSignedOut(page);
      const [denied] = await Promise.all([
        page.waitForResponse(reply => new URL(reply.url()).pathname === loginPath),
        submitCredentials(page, stack.receipt.tenant_auditor_login, 'local_dev_only')
      ]);
      assert.equal(denied.status(), 403);
      assert.equal((await denied.json()).code, 1200);
      await page.getByRole('alert').filter({ hasText: /当前账号已停用|account has been disabled/i }).waitFor();
      await assertSignedOut(page);
    } finally {
      await stack.setFixtureAuditorActive(true);
    }
  });
});

test('the console displays one 1200 dialog if an authenticated request reports a disabled account', async t => {
  await withAuditor(t, async page => {
    await page.route(url => url.pathname === profilePath && url.searchParams.has('probe'), route =>
      route.fulfill({ status: 403, json: { code: 1200, message: 'Fixture account disabled' } }));
    await checkModalSignOut(page, 1200, /当前账号已停用|account has been disabled/i);
  });
});

for (const { state, code, message } of [
  { state: 'pending', code: 1303, message: /当前租户尚未启用|tenant is inactive/i },
  { state: 'suspended', code: 1301, message: /租户已暂停服务|tenant has been suspended/i }
]) {
  test(`a ${state} fixture tenant returns ${code}, shows one dialog, then signs out on confirmation`, { timeout: 90_000 }, async t => {
    await withAuditor(t, async (page, token) => {
      await stack.setFixtureTenantState(state);
      try {
        await waitForProfileCode(token, code);
        await checkModalSignOut(page, code, message);
      } finally {
        await stack.setFixtureTenantState('active');
        await waitForProfileCode(token, 0);
      }
    });
  });
}
