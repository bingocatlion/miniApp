import assert from 'node:assert/strict';
import { after, before, test } from 'node:test';
import { chromium, signIn, startConsole, submitCredentials } from '../console-app.mjs';
import { enroll } from '../console-authenticator.mjs';
import { startConsoleMock } from './index.mjs';

const fixtures = [
  { app: 'developer', surface: 'dev', username: 'dev@fixture.invalid' },
  { app: 'tenant', surface: 'tenant', username: 'tenant' },
  { app: 'operations', surface: 'admin', username: 'ops' }
];
let mock;
let browser;

before(async () => {
  mock = await startConsoleMock();
  browser = await chromium.launch({ channel: 'chrome', args: ['--no-proxy-server'] });
});

after(async () => {
  try { await browser?.close(); } finally { await mock?.close(); }
});

for (const fixture of fixtures) {
  test(`${fixture.app} enters its authorized home using the standalone mock`, { timeout: 90_000 }, async t => {
    const app = await startConsole({ ...fixture, gateway: mock.origin });
    t.after(app.close);
    const context = await browser.newContext({ locale: 'en-US' });
    t.after(() => context.close());
    await context.route('**/*', route => new URL(route.request().url()).origin === app.origin ? route.continue() : route.abort());
    const page = await context.newPage();
    await page.goto(app.origin + '/login');
    const menus = [];
    page.on('response', response => {
      if (new URL(response.url()).pathname.endsWith('/menu/user')) menus.push(response.status());
    });
    const password = 'console-mock-only';
    if (fixture.surface === 'admin') {
      const [reply] = await Promise.all([
        page.waitForResponse(response => new URL(response.url()).pathname.endsWith('/auth/mfa:enroll')),
        page.waitForURL(url => url.pathname === '/login/mfa-enroll'),
        submitCredentials(page, fixture.username, password)
      ]);
      await enroll(page, reply);
      await page.waitForURL(url => url.pathname === '/home');
    } else {
      await signIn(page, fixture.username, password);
    }
    await page.locator('.n-menu').first().waitFor();
    assert.deepEqual(menus, fixture.surface === 'admin' ? [403, 200] : [200]);
  });
}
