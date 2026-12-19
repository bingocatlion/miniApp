import assert from 'node:assert/strict';
import { test } from 'node:test';
import { chromium, signIn, startConsole, submitCredentials } from '../console-app.mjs';
import { startConsoleMock } from './index.mjs';

test('a developer can register, verify the email link and then sign in', { timeout: 90_000 }, async t => {
  const gateway = await startConsoleMock();
  t.after(gateway.close);
  const app = await startConsole({ app: 'developer', surface: 'dev', gateway: gateway.origin });
  t.after(app.close);
  const browser = await chromium.launch({ channel: 'chrome', args: ['--no-proxy-server'] });
  t.after(() => browser.close());
  const page = await browser.newPage({ locale: 'en-US' });
  await page.route('**/*', route => new URL(route.request().url()).origin === app.origin ? route.continue() : route.abort());
  await page.goto(app.origin + '/login/register');
  const email = 'new-developer@fixture.invalid';
  const password = 'fixture-registration-password';
  await page.getByRole('textbox', { name: 'Email address' }).fill(email, { timeout: 5000 });
  await page.getByRole('textbox', { name: 'Display name' }).fill('New Developer');
  await page.locator('input[autocomplete=new-password]').fill(password);
  const [registered] = await Promise.all([
    page.waitForResponse(response => new URL(response.url()).pathname.endsWith('/auth/register')),
    page.getByRole('button', { name: 'Register', exact: true }).click()
  ]);
  assert.equal((await registered.json()).code, 0);
  await page.waitForURL('**/login/verify-email');
  await page.getByText('Check your email for a verification link.').waitFor();
  assert.equal(await page.evaluate(() => Object.keys(localStorage).some(key => /(^|[-_])token$/i.test(key))), false);

  await page.goto(app.origin + '/login/register');
  await page.getByRole('textbox', { name: 'Email address' }).fill(email);
  await page.getByRole('textbox', { name: 'Display name' }).fill('Keep this name');
  await page.locator('input[autocomplete=new-password]').fill(password);

  await page.route('**/auth/register', route => route.fulfill({ status: 400, json: {
    code: 1001, message: 'InvalidParams', error_key: 'error.params.invalid',
    details: { fields: [{ field: 'display_name', reason: 'too_long' }] }
  } }), { times: 1 });
  await page.getByRole('button', { name: 'Register', exact: true }).click();
  await page.locator('.n-form-item').filter({ has: page.getByRole('textbox', { name: 'Display name' }) })
    .locator('.n-form-item-feedback').waitFor();
  assert.equal(await page.getByRole('textbox', { name: 'Email address' }).inputValue(), email);

  const [duplicate] = await Promise.all([
    page.waitForResponse(response => new URL(response.url()).pathname.endsWith('/auth/register')),
    page.getByRole('button', { name: 'Register', exact: true }).click()
  ]);
  assert.equal((await duplicate.json()).code, 1201);
  await page.locator('.n-form-item').filter({ has: page.getByRole('textbox', { name: 'Email address' }) })
    .getByText('This account already exists.').waitFor();
  assert.equal(await page.getByRole('textbox', { name: 'Display name' }).inputValue(), 'Keep this name');

  await page.goto(app.origin + '/login');
  const [unverified] = await Promise.all([
    page.waitForResponse(response => new URL(response.url()).pathname.endsWith('/auth/login')),
    submitCredentials(page, email, password)
  ]);
  assert.equal((await unverified.json()).code, 1100);
  assert.match(new URL(page.url()).pathname, /^\/login(?:\/pwd-login)?$/);

  const token = encodeURIComponent(`mock-email:${email}`);
  const [verified] = await Promise.all([
    page.waitForResponse(response => new URL(response.url()).pathname.endsWith('/auth/verify-email')),
    page.goto(app.origin + `/verify-email?token=${token}`)
  ]);
  assert.equal((await verified.json()).code, 0);
  await page.waitForURL('**/login/verify-email');
  assert.equal(new URL(page.url()).searchParams.has('token'), false);
  await page.getByText('Your email address is verified.').waitFor();
  await page.getByRole('link', { name: 'Sign in' }).click();
  await signIn(page, email, password);
});
