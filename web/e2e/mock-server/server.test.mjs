import assert from 'node:assert/strict';
import { test } from 'node:test';
import { authenticatorCodeAtStep } from '../console-authenticator.mjs';
import { startConsoleMock } from './index.mjs';

/** Builds the selected console API client for a disposable mock instance. */
function client(origin, surface = 'dev') {
  return async function request(path, { body, token, method = body === undefined ? 'GET' : 'POST' } = {}) {
    const headers = {};
    if (body !== undefined) headers['Content-Type'] = 'application/json';
    if (token) headers.Authorization = `Bearer ${token}`;
    const response = await fetch(`${origin}/api/v1/${surface}${path}`, { method, headers, body: JSON.stringify(body) });
    return { status: response.status, headers: response.headers, ...(await response.json()) };
  };
}

test('an oversized request receives a validation envelope', async t => {
  const server = await startConsoleMock();
  t.after(server.close);
  const response = await client(server.origin)('/auth/login', { body: { username: 'x'.repeat(8192) } });
  assert.deepEqual([response.status, response.code], [400, 1001]);
});

test('login returns the catalog grant, rejects an incorrect password and confines the grant to its surface', async t => {
  const server = await startConsoleMock();
  t.after(server.close);
  const dev = client(server.origin);
  const login = { username: 'dev@fixture.invalid', password: 'console-mock-only' };
  const denied = await dev('/auth/login', { body: { ...login, password: 'wrong' } });
  assert.deepEqual([denied.status, denied.code], [401, 1100]);
  const grant = await dev('/auth/login', { body: login });
  assert.deepEqual([grant.status, grant.code, grant.data.expires_in], [200, 0, 3600]);
  assert.ok(grant.data.access_token && grant.data.refresh_token);
  const profile = await dev('/user/info', { token: grant.data.access_token });
  assert.equal(profile.code, 0);
  assert.ok(profile.data.buttons.includes('dev.orgs.list'));
  const wrongSurface = await client(server.origin, 'tenant')('/user/info', { token: grant.data.access_token });
  assert.deepEqual([wrongSurface.status, wrongSurface.code], [401, 1102]);
  assert.equal((await dev('/menu/user', { token: grant.data.access_token })).code, 0);
});

test('expiration, refresh rotation and refresh reuse return the catalog codes', async t => {
  let now = Date.UTC(2026, 11, 4);
  const server = await startConsoleMock({ now: () => now });
  t.after(server.close);
  const tenant = client(server.origin, 'tenant');
  const signedIn = await tenant('/auth/login', { body: { username: 'tenant', password: 'console-mock-only' } });
  assert.equal(signedIn.code, 0);
  const first = signedIn.data;
  now += 3_600_000;
  const expired = await tenant('/user/info', { token: first.access_token });
  assert.deepEqual([expired.status, expired.code], [401, 1101]);
  const rotated = await tenant('/auth/refresh', { body: { refresh_token: first.refresh_token } });
  assert.equal(rotated.code, 0);
  assert.notEqual(rotated.data.refresh_token, first.refresh_token);
  assert.notEqual(rotated.data.access_token, first.access_token);
  const reused = await tenant('/auth/refresh', { body: { refresh_token: first.refresh_token } });
  assert.deepEqual([reused.status, reused.code], [401, 1102]);
  assert.equal((await tenant('/user/info', { token: rotated.data.access_token })).code, 1102);
  assert.equal((await tenant('/auth/refresh', { body: { refresh_token: rotated.data.refresh_token } })).code, 1102);
});

test('an enrollment challenge still requires an unexpired access grant', async t => {
  let now = Date.UTC(2026, 11, 4);
  const server = await startConsoleMock({ now: () => now });
  t.after(server.close);
  const ops = client(server.origin, 'admin');
  const login = await ops('/auth/login', { body: { username: 'ops', password: 'console-mock-only' } });
  const token = login.data.access_token;
  now += 29 * 60_000;
  const { data } = await ops('/auth/mfa:enroll', { token, body: {} });
  now += 60_000;
  const expired = await ops('/auth/mfa:verify', {
    token,
    body: { challenge_id: data.challenge_id, totp: authenticatorCodeAtStep(data.otpauth_uri, Math.floor(now / 30_000)) }
  });
  assert.deepEqual([expired.status, expired.code], [401, 1101]);
});

test('mandatory MFA covers the limited grant, enrollment and one-use recovery challenge', async t => {
  const now = Date.UTC(2026, 11, 4);
  const server = await startConsoleMock({ now: () => now });
  t.after(server.close);
  const ops = client(server.origin, 'admin');
  const body = { username: 'ops', password: 'console-mock-only' };
  const login = await ops('/auth/login', { body });
  const limited = login.data.access_token;
  assert.equal(login.data.expires_in, 1800);
  assert.equal((await ops('/user/info', { token: limited })).code, 0);
  const blocked = await ops('/menu/user', { token: limited });
  assert.deepEqual([blocked.status, blocked.code], [403, 1103]);

  const enrollment = await ops('/auth/mfa:enroll', { token: limited, body: {} });
  assert.equal(enrollment.code, 0);
  assert.equal(enrollment.headers.get('cache-control'), 'no-store');
  const { challenge_id, otpauth_uri, recovery_codes } = enrollment.data;
  assert.equal(recovery_codes.length, 10);
  const totp = authenticatorCodeAtStep(otpauth_uri, Math.floor(now / 30_000));
  const verified = await ops('/auth/mfa:verify', { token: limited, body: { challenge_id, totp } });
  assert.equal(verified.code, 0);
  assert.equal((await ops('/menu/user', { token: verified.data.access_token })).code, 0);
  assert.equal((await ops('/menu/user', { token: limited })).code, 1102);
  assert.equal((await ops('/auth/mfa:disable', { token: verified.data.access_token, body: { password: body.password, totp } })).code, 1103);
  assert.equal((await ops('/auth/logout', { token: verified.data.access_token, body: {} })).code, 0);
  assert.equal((await ops('/user/info', { token: verified.data.access_token })).code, 1102);

  const next = await ops('/auth/login', { body });
  assert.deepEqual([next.status, next.code], [401, 1104]);
  assert.equal((await ops('/auth/mfa:verify', { body: { challenge_id: next.details.challenge_id, recovery_code: recovery_codes[0] } })).code, 0);
  const third = await ops('/auth/login', { body });
  assert.equal((await ops('/auth/mfa:verify', { body: { challenge_id: third.details.challenge_id, recovery_code: recovery_codes[0] } })).code, 1104);
});

test('the fixture supports developer email verification and changing the current session password', async t => {
  const server = await startConsoleMock();
  t.after(server.close);
  const dev = client(server.origin);
  const email = 'new@fixture.invalid';
  const password = 'fixture-old-password';
  const body = { username: email, password };
  assert.equal((await dev('/auth/register', { body: { email, password, display_name: 'New fixture', locale: 'zh-CN' } })).code, 0);
  assert.equal((await dev('/auth/login', { body })).code, 1100);
  const token = `mock-email:${email}`;
  assert.equal((await dev('/auth/verify-email', { body: { token } })).code, 0);
  assert.equal((await dev('/auth/verify-email', { body: { token } })).code, 1102);
  const current = (await dev('/auth/login', { body })).data;
  const other = (await dev('/auth/login', { body })).data;
  assert.equal((await dev('/auth/password:change', { token: current.access_token, body: { old: 'wrong', new: 'fixture-new-password' } })).code, 1203);
  assert.equal((await dev('/auth/password:change', { token: current.access_token, body: { old: password, new: '测'.repeat(5) } })).code, 1001);
  assert.equal((await dev('/auth/password:change', { token: current.access_token, body: { old: password, new: '测'.repeat(6) } })).code, 0);
  assert.equal((await dev('/user/info', { token: current.access_token })).code, 0);
  assert.equal((await dev('/auth/refresh', { body: { refresh_token: other.refresh_token } })).code, 1102);
  assert.equal((await dev('/auth/password:reset', { body: {} })).code, 0);
});

test('the anonymous branding and version responses have their respective wire shapes', async t => {
  const server = await startConsoleMock();
  t.after(server.close);
  const brand = await fetch(server.origin + '/api/v1/public/tenant-branding?domain=fixture.invalid');
  assert.equal(brand.status, 200);
  const branding = await brand.json();
  assert.equal(branding.code, 0);
  assert.equal(branding.data.name, 'Mock Tenant');
  const result = await fetch(server.origin + '/api/v1/version');
  assert.equal(result.status, 200);
  const version = await result.json();
  assert.match(version.contract_release_id, /^dev-[0-9a-f]{8}$/);
  assert.equal(version.code, undefined);
});
