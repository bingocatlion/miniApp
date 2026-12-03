import assert from 'node:assert/strict';
import { execFile } from 'node:child_process';
import { mkdir, mkdtemp, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { after, before, test } from 'node:test';
import { fileURLToPath } from 'node:url';
import { promisify } from 'node:util';
import { AxeBuilder } from '@axe-core/playwright';
import { preview } from 'vite';
import { chromium, submitCredentials } from './console-app.mjs';
import { enroll } from './console-authenticator.mjs';
import { startLiveStack, startTenantBrowserOrigin } from './console-live-stack.mjs';

const surfaces = [
  { app: 'developer', surface: 'dev', account: 'developer_viewer_login' },
  { app: 'tenant', surface: 'tenant', account: 'tenant_auditor_login' },
  { app: 'operations', surface: 'admin', account: 'operations_login' }
];
const widths = [1280, 768];
const reportPath = resolve(process.env.MP_TEST_CONSOLE_A11Y_REPORT ?? 'output/console-accessibility.json');
const reports = [];
const exec = promisify(execFile);
let stack;

before(async () => { stack = await startLiveStack(); });

after(async () => {
  try {
    await stack?.close();
  } finally {
    await mkdir(dirname(reportPath), { recursive: true });
    await writeFile(reportPath, JSON.stringify({ expectedScans: surfaces.length * widths.length * 2, scans: reports }, null, 2) + '\n');
  }
});

/** Builds the deployed console UI and mounts its API on the same loopback origin. */
async function startBuiltConsole(t, fixture, tenant) {
  const outDir = await mkdtemp(join(tmpdir(), 'mp-console-accessibility-'));
  const cwd = fileURLToPath(new URL('../apps/' + fixture.app + '/', import.meta.url));
  const prefix = '/api/v1/' + fixture.surface;
  t.after(() => rm(outDir, { recursive: true, force: true }));
  await exec('pnpm', ['exec', 'vp', 'build', '--mode', 'test', '--outDir', outDir], {
    cwd, maxBuffer: 4 * 1024 * 1024,
    env: {
      ...process.env, npm_config_manage_package_manager_versions: 'false',
      VITE_MP_UI_GATES: 'Y', VITE_MP_SDK_WASM: 'Y', VITE_AUTH_ROUTE_MODE: 'dynamic',
      VITE_SERVICE_BASE_URL: prefix, VITE_OTHER_SERVICE_BASE_URL: '{"public":"/api/v1/public"}'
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
  return 'http://127.0.0.1:' + server.httpServer.address().port;
}

/** Audits the rendered document, recording target selectors without markup or input values. */
async function scan(page, app, screen) {
  for (const width of widths) {
    await page.setViewportSize({ width, height: 900 });
    await page.evaluate(async () => {
      await document.fonts.ready;
      await new Promise(requestAnimationFrame);
    });
    if (screen === 'home' && width === widths[0]) {
      // Audit the visible sign-in notice at its final contrast, before its dismissal timer.
      await page.waitForFunction(() => {
        const notice = document.querySelector('.n-notification-wrapper');
        return notice && getComputedStyle(notice).opacity === '1';
      }, undefined, { timeout: 3000 });
    }
    const result = await new AxeBuilder({ page }).analyze();
    reports.push({
      app, screen, width, language: await page.locator('html').getAttribute('lang'),
      version: result.testEngine.version, passedRules: result.passes.length,
      violations: result.violations.map(({ id, impact, nodes }) => ({
        id, impact, targets: nodes.map(node => node.target),
        details: id === 'color-contrast' ? nodes.map(node => node.failureSummary) : undefined
      }))
    });
  }
}

/** Completes the real password form and the operator's mandatory enrollment. */
async function signIn(page, fixture) {
  const username = stack.receipt[fixture.account];
  if (fixture.surface === 'admin') {
    const [reply] = await Promise.all([
      page.waitForResponse(response => new URL(response.url()).pathname.endsWith('/admin/auth/mfa:enroll'), { timeout: 45_000 }),
      page.waitForURL(url => url.pathname === '/login/mfa-enroll', { timeout: 30_000 }),
      submitCredentials(page, username, 'local_dev_only')
    ]);
    await enroll(page, reply);
  } else {
    await submitCredentials(page, username, 'local_dev_only');
  }
  await page.waitForURL(url => url.pathname === '/home', { timeout: 30_000 });
  await page.locator('.n-menu').first().waitFor();
}

for (const fixture of surfaces) {
  test(`${fixture.app} login and authenticated home have no serious or critical accessibility violations`, { timeout: 150_000 }, async t => {
    const tenant = fixture.surface === 'tenant';
    const host = stack.receipt.tenant_domain;
    const appOrigin = await startBuiltConsole(t, fixture, tenant);
    const edge = tenant ? await startTenantBrowserOrigin(appOrigin, host) : undefined;
    if (edge) t.after(edge.close);
    const args = ['--no-proxy-server'];
    if (edge) args.push(`--host-resolver-rules=MAP ${host} 127.0.0.1`, `--ignore-certificate-errors-spki-list=${edge.certificatePin}`);
    const browser = await chromium.launch({ channel: 'chrome', args });
    t.after(() => browser.close());
    const context = await browser.newContext({ locale: 'en-US', reducedMotion: 'reduce', viewport: { width: 1280, height: 900 } });
    const origin = edge?.origin ?? appOrigin;
    await context.route('**/*', route => new URL(route.request().url()).origin === origin ? route.continue() : route.abort());
    const page = await context.newPage();
    await page.goto(origin + '/login');
    await page.locator('input[autocomplete=current-password]').waitFor();
    await scan(page, fixture.app, 'login');
    await page.setViewportSize({ width: 1280, height: 900 });
    await signIn(page, fixture);
    await scan(page, fixture.app, 'home');
    const appScans = reports.filter(report => report.app === fixture.app);
    assert.equal(appScans.length, 4);
    const violations = appScans.flatMap(({ screen, width, violations }) => violations
      .filter(({ impact }) => impact === 'serious' || impact === 'critical')
      .map(({ id, impact, targets }) => ({ screen, width, id, impact, targets })));
    assert.deepEqual(violations, []);
  });
}
