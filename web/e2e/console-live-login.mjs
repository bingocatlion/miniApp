import assert from 'node:assert/strict';
import { createHmac } from 'node:crypto';
import { after, before, test } from 'node:test';
import { fileURLToPath } from 'node:url';
import { PERM } from '../../sdk/console-sdk/dist/index.js';
import { chromium, startConsole, submitCredentials } from './console-app.mjs';
import { startLiveStack, startTenantBrowserOrigin } from './console-live-stack.mjs';

const cases = [
  {
    app: 'developer', surface: 'dev', restricted: PERM.dev.apps.secret.rotate,
    accounts: [
      { key: 'developer_login', role: 'developer_account', orgRole: 'owner', enroll: true, menu: 'apps', read: PERM.dev.apps.list },
      { key: 'developer_viewer_login', role: 'developer_account', orgRole: 'viewer', enroll: false, menu: 'apps', read: PERM.dev.apps.list }
    ]
  },
  {
    app: 'tenant', surface: 'tenant', restricted: PERM.tenant.hostApps.create,
    accounts: [
      { key: 'tenant_owner_login', role: 'tenant_owner', enroll: true, menu: 'host-apps', read: PERM.tenant.hostApps.list },
      { key: 'tenant_auditor_login', role: 'tenant_auditor', enroll: false, menu: 'audit', read: PERM.tenant.audit.list },
      { key: 'tenant_login', role: 'tenant_reviewer', enroll: false, menu: 'reviews', read: PERM.tenant.reviews.list }
    ]
  },
  {
    app: 'operations', surface: 'admin', restricted: PERM.admin.tenants.list,
    accounts: [
      { key: 'operations_login', role: 'platform_admin', enroll: true, menu: 'tenants', read: PERM.admin.tenants.list },
      { key: 'operations_auditor_login', role: 'platform_auditor', enroll: true, menu: 'audit', read: PERM.admin.audit.list }
    ]
  }
];
const password = 'local_dev_only';
const controlsView = '/@fs' + fileURLToPath(new URL('../packages/console-sdk-adapter/tests/live-permission-controls.mjs', import.meta.url));
let stack;

before(async () => {
  stack = await startLiveStack();
});

after(async () => stack?.close());

/** Calculates the factor from the disposable account's real enrollment URI. */
async function authenticatorCode(enrollmentUri, afterStep = -1) {
  const params = new URL(enrollmentUri).searchParams;
  const secret = params.get('secret')?.replace(/=+$/, '').toUpperCase();
  assert.ok(secret && /^[A-Z2-7]+$/.test(secret), 'Expected a base32 enrollment key');
  assert.equal(params.get('algorithm') ?? 'SHA1', 'SHA1');
  const period = Number(params.get('period') ?? 30);
  const digits = Number(params.get('digits') ?? 6);
  const alphabet = 'ABCDEFGHIJKLMNOPQRSTUVWXYZ234567';
  const key = [];
  let word = 0;
  let bits = 0;
  for (const character of secret) {
    word = (word << 5) | alphabet.indexOf(character);
    bits += 5;
    if (bits >= 8) {
      bits -= 8;
      key.push((word >> bits) & 255);
    }
  }
  const stepMillis = period * 1000;
  const now = Date.now();
  const nextStep = (Math.floor(now / stepMillis) + 1) * stepMillis;
  const usableTime = Math.max(now, (afterStep + 1) * stepMillis, nextStep - now < 4500 ? nextStep : now);
  if (usableTime > now) await new Promise(resolve => setTimeout(resolve, usableTime - now + 150));
  const step = Math.floor(Date.now() / stepMillis);
  const counter = Buffer.alloc(8);
  counter.writeBigUInt64BE(BigInt(step));
  const digest = createHmac('sha1', Buffer.from(key)).update(counter).digest();
  const offset = digest.at(-1) & 15;
  const code = String((digest.readUInt32BE(offset) & 0x7fffffff) % (10 ** digits)).padStart(digits, '0');
  return { code, step };
}

/** Completes the actual restricted-session enrollment form without intercepting its responses. */
async function enroll(page, reply) {
  assert.equal(reply.status(), 200);
  const { code, data } = await reply.json();
  assert.equal(code, 0);
  const otp = await authenticatorCode(data.otpauth_uri);
  await page.locator('input[autocomplete=one-time-code]').fill(otp.code);
  await page.locator('form button[type=submit]').click();
  return { uri: data.otpauth_uri, step: otp.step };
}

/** Uses the account menu to sign out and checks local state and revocation at the real API. */
async function checkLogout(page, authPath, userName) {
  const previousToken = await page.evaluate(async () => {
    const { localStg } = await import('/src/utils/storage.ts');
    return localStg.get('token');
  });
  assert.ok(previousToken, 'Logout requires an active test session');
  const requests = [];
  const trackLogout = request => {
    if (new URL(request.url()).pathname.endsWith(authPath + '/auth/logout')) requests.push(request.method());
  };
  page.on('request', trackLogout);
  try {
    await page.getByRole('button', { name: userName, exact: true }).click();
    await page.locator('.n-dropdown-menu').getByText(/^(Logout|退出登录|ログアウト)$/).click();
    const [reply] = await Promise.all([
      page.waitForResponse(response => new URL(response.url()).pathname.endsWith(authPath + '/auth/logout')),
      page.waitForURL(url => ['/login', '/login/pwd-login'].includes(url.pathname)),
      page.locator('.n-dialog').getByRole('button', { name: /^(Confirm|确认|確定)$/ }).click()
    ]);
    assert.equal(reply.status(), 200);
    assert.equal((await reply.json()).code, 0);
    assert.deepEqual(requests, ['POST']);
    await page.locator('input[autocomplete=current-password]').waitFor();
    await page.locator('.n-menu').first().waitFor({ state: 'hidden' });
    const revoked = await page.evaluate(async ({ authPath, previousToken }) => {
      const { localStg } = await import('/src/utils/storage.ts');
      const response = await fetch('/proxy-default' + authPath + '/user/info', {
        headers: { Authorization: 'Bearer ' + previousToken }
      });
      return {
        cleared: ['token', 'refreshToken', 'tokenExpiresAt'].every(name => !localStg.get(name)),
        status: response.status, code: (await response.json()).code
      };
    }, { authPath, previousToken });
    assert.deepEqual(revoked, { cleared: true, status: 401, code: 1102 });
  } finally {
    page.off('request', trackLogout);
  }
}

/** Signs in again through the TOTP challenge using a fresh code from the same authenticator. */
async function checkTotp(page, authPath, username, authenticator) {
  const [login] = await Promise.all([
    page.waitForResponse(response => new URL(response.url()).pathname.endsWith(authPath + '/auth/login')),
    page.waitForURL(url => url.pathname === '/login/totp'),
    submitCredentials(page, username, password)
  ]);
  const pending = await login.json();
  assert.equal(pending.code, 1104);
  assert.ok(pending.details?.challenge_id);
  assert.equal(pending.data?.access_token, undefined);
  const otp = await authenticatorCode(authenticator.uri, authenticator.step);
  await page.locator('input[autocomplete=one-time-code]').fill(otp.code);
  const [verified, menu] = await Promise.all([
    page.waitForResponse(response => new URL(response.url()).pathname.endsWith(authPath + '/auth/mfa:verify')),
    page.waitForResponse(response => new URL(response.url()).pathname.endsWith(authPath + '/menu/user')),
    page.waitForURL(url => url.pathname === '/home'),
    page.locator('form button[type=submit]').click()
  ]);
  assert.equal((await verified.json()).code, 0);
  assert.equal(menu.status(), 200);
  assert.ok((await menu.json()).data.length > 0, 'TOTP sign-in needs a fresh authorized menu');
}

/** Logs into one app, observes real auth traffic, and verifies authorized navigation and profile grants. */
async function checkSignIn(browser, origin, fixture, account) {
  const username = stack.receipt[account.key];
  assert.ok(username, 'Seed receipt missing ' + account.key);
  const context = await browser.newContext({ locale: 'en-US' });
  try {
    await context.route('**/*', route => {
      const url = new URL(route.request().url());
      if (url.origin !== origin) return route.abort();
      if (url.pathname !== '/src/views/home/index.vue') return route.continue();
      const params = new URLSearchParams({ surface: fixture.surface, menu: account.menu });
      return route.fulfill({
        contentType: 'text/javascript',
        body: 'export { default } from ' + JSON.stringify(controlsView + '?' + params)
      });
    });
    const page = await context.newPage();
    const statuses = [];
    const traffic = [];
    let loginResponse;
    let authenticator;
    const authPath = '/api/v1/' + fixture.surface;
    page.on('response', response => {
      const path = new URL(response.url()).pathname;
      if (path.endsWith(authPath + '/auth/login')) loginResponse = response;
      if (path.endsWith(authPath + '/menu/user')) statuses.push(response.status());
      if (path.includes('/api/v1/')) traffic.push(`${response.status()} ${path}`);
    });
    if (fixture.surface === 'tenant') {
      const [branding] = await Promise.all([
        page.waitForResponse(response => new URL(response.url()).pathname.endsWith('/tenant-branding')),
        page.goto(origin + '/login')
      ]);
      assert.equal(branding.status(), 200, 'The fixture tenant domain must resolve to its persisted brand');
      assert.equal((await branding.json()).code, 0);
    } else {
      await page.goto(origin + '/login');
    }
    try {
      if (account.enroll) {
        const [reply] = await Promise.all([
          page.waitForResponse(
            response => new URL(response.url()).pathname.endsWith(authPath + '/auth/mfa:enroll'), { timeout: 45_000 }
          ),
          page.waitForURL(url => url.pathname === '/login/mfa-enroll', { timeout: 30_000 }),
          submitCredentials(page, username, password)
        ]);
        authenticator = await enroll(page, reply);
      } else {
        await submitCredentials(page, username, password);
      }
      await page.waitForURL(url => url.pathname === '/home', { timeout: 25_000 });
    } catch (error) {
      const httpStatus = loginResponse?.status();
      const body = await loginResponse?.json().catch(() => undefined);
      const stage = error.message.split('\n', 1)[0];
      throw new Error(`${account.role} sign-in failed (HTTP ${httpStatus}, API ${body?.code}): ${stage}\n${traffic.join('\n')}`, { cause: error });
    }
    await page.locator('.n-menu').first().waitFor();
    assert.deepEqual(statuses, account.enroll ? [403, 200] : [200]);

    const actual = await page.evaluate(async () => {
      const { getConsoleApi } = await import('/src/service/request/index.ts');
      const { sdk, api, flat } = await getConsoleApi();
      const { data, error } = await flat(() => api.auth.userInfo());
      return {
        userName: data?.username, roles: data?.roles, buttons: data?.buttons, orgs: data?.orgs, error: error?.code,
        engine: sdk.readiness().engine, management: sdk.readiness().management
      };
    });
    assert.equal(actual.error, undefined);
    assert.ok(actual.roles?.includes(account.role), 'Wrong profile role for ' + account.role);
    assert.ok(actual.buttons?.includes(account.read), 'Missing authorized read for ' + account.role);
    if (account.orgRole) {
      // Developer grants are evaluated in the organization from orgs[].my_role.
      assert.deepEqual(actual.orgs.map(org => org.my_role), [account.orgRole]);
      assert.ok(actual.buttons.includes(fixture.restricted));
    } else {
      assert.equal(actual.buttons.includes(fixture.restricted), account === fixture.accounts[0]);
    }
    assert.equal(actual.engine, 'wasm', `${account.role} must use the authenticated WASM transport`);
    assert.equal(actual.management, 'authenticated');
    const controls = page.getByTestId('live-permission-controls');
    await controls.waitFor();
    assert.equal(await controls.getAttribute('data-menu-installed'), 'true', `Missing ${account.menu} route for ${account.key}`);
    const privileged = account === fixture.accounts[0];
    assert.equal(await controls.getByTestId('ordinary').isVisible(), privileged, `${account.key} ordinary action visibility`);
    const dangerous = controls.getByTestId('dangerous');
    assert.equal(await dangerous.isVisible(), true);
    assert.equal(await dangerous.isEnabled(), privileged, `${account.key} dangerous action state`);
    if (!privileged) assert.ok(await dangerous.getAttribute('title'), `${account.key} needs a permission hint`);
    await checkLogout(page, authPath, actual.userName);
    if (authenticator) {
      await checkTotp(page, authPath, username, authenticator);
      await checkLogout(page, authPath, actual.userName);
    }
  } finally {
    await context.close();
  }
}

for (const fixture of cases) {
  test(fixture.app + ' completes F3 sign-in, permissions and sign-out', { timeout: 210_000 }, async t => {
    const tenant = fixture.surface === 'tenant';
    const host = stack.receipt.tenant_domain;
    const console = await startConsole({
      ...fixture, gateway: tenant ? stack.tenantOrigin : stack.apiOrigin,
      env: tenant ? { __VITE_ADDITIONAL_SERVER_ALLOWED_HOSTS: host } : {}
    });
    t.after(() => console.close());
    const tenantEdge = tenant ? await startTenantBrowserOrigin(console.origin, host) : undefined;
    if (tenantEdge) t.after(tenantEdge.close);
    const browser = await chromium.launch({
      channel: 'chrome', headless: true,
      args: tenantEdge ? [
        '--no-proxy-server', `--host-resolver-rules=MAP ${host} 127.0.0.1`,
        `--ignore-certificate-errors-spki-list=${tenantEdge.certificatePin}`
      ] : ['--no-proxy-server']
    });
    try {
      for (const account of fixture.accounts) await checkSignIn(browser, tenantEdge?.origin ?? console.origin, fixture, account);
    } finally {
      await browser.close();
    }
  });
}
