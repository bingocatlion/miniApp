import { execFile } from 'node:child_process';
import { mkdtemp, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { promisify } from 'node:util';
import { preview } from 'vite';
import { chromium, submitCredentials } from './console-app.mjs';
import { authenticatorCode, enroll } from './console-authenticator.mjs';
import { startTenantBrowserOrigin } from './console-live-stack.mjs';

const exec = promisify(execFile);

export const liveConsoleSurfaces = [
  { app: 'developer', surface: 'dev', account: 'developer_viewer_login', wasm: 'dev' },
  { app: 'tenant', surface: 'tenant', account: 'tenant_auditor_login', wasm: 'tenant' },
  { app: 'operations', surface: 'admin', account: 'operations_login', wasm: 'ops' }
];

/** Builds the deployed console UI and mounts its API on the same loopback origin. */
export async function startBuiltConsole(t, stack, fixture, { mode = 'test', env = {} } = {}) {
  const tenant = fixture.surface === 'tenant';
  const outDir = await mkdtemp(join(tmpdir(), 'mp-console-build-'));
  const cwd = fileURLToPath(new URL('../apps/' + fixture.app + '/', import.meta.url));
  const prefix = '/api/v1/' + fixture.surface;
  t.after(() => rm(outDir, { recursive: true, force: true }));
  await exec('pnpm', ['exec', 'vp', 'build', '--mode', mode, '--outDir', outDir], {
    cwd, maxBuffer: 4 * 1024 * 1024,
    env: {
      ...process.env, npm_config_manage_package_manager_versions: 'false',
      VITE_MP_UI_GATES: 'Y', VITE_MP_SDK_WASM: 'Y', VITE_AUTH_ROUTE_MODE: 'dynamic',
      VITE_SERVICE_BASE_URL: prefix, VITE_OTHER_SERVICE_BASE_URL: '{"public":"/api/v1/public"}',
      ...env
    }
  });
  const server = await preview({
    configFile: false, logLevel: 'error', build: { outDir },
    preview: {
      host: '127.0.0.1', port: 0, strictPort: true,
      allowedHosts: tenant ? [stack.receipt.tenant_domain] : [],
      proxy: { '/api/v1': { target: tenant ? stack.tenantOrigin : stack.apiOrigin, changeOrigin: true } }
    }
  });
  t.after(() => server.close());
  const appOrigin = 'http://127.0.0.1:' + server.httpServer.address().port;
  const host = stack.receipt.tenant_domain;
  const edge = tenant ? await startTenantBrowserOrigin(appOrigin, host) : undefined;
  if (edge) t.after(edge.close);
  const args = ['--no-proxy-server'];
  if (edge) args.push(`--host-resolver-rules=MAP ${host} 127.0.0.1`, `--ignore-certificate-errors-spki-list=${edge.certificatePin}`);
  const browser = await chromium.launch({ channel: 'chrome', args });
  t.after(() => browser.close());
  return { outDir, origin: edge?.origin ?? appOrigin, browser };
}

/** Completes the real password form and, for operators, the MFA form. */
export async function signInBuiltConsole(page, stack, fixture, authenticator) {
  const username = stack.receipt[fixture.account];
  if (authenticator) {
    await Promise.all([
      page.waitForURL(url => url.pathname === '/login/totp', { timeout: 30_000 }),
      submitCredentials(page, username, 'local_dev_only')
    ]);
    const otp = await authenticatorCode(authenticator.uri, authenticator.step);
    await page.locator('input[autocomplete=one-time-code]').fill(otp.code);
    await page.locator('form button[type=submit]').click();
    authenticator = { ...authenticator, step: otp.step };
  } else if (fixture.surface === 'admin') {
    const [reply] = await Promise.all([
      page.waitForResponse(response => new URL(response.url()).pathname.endsWith('/admin/auth/mfa:enroll'), { timeout: 45_000 }),
      page.waitForURL(url => url.pathname === '/login/mfa-enroll', { timeout: 30_000 }),
      submitCredentials(page, username, 'local_dev_only')
    ]);
    authenticator = await enroll(page, reply);
  } else {
    await submitCredentials(page, username, 'local_dev_only');
  }
  await page.waitForURL(url => url.pathname === '/home', { timeout: 30_000 });
  await page.locator('.n-menu').first().waitFor();
  return authenticator;
}
