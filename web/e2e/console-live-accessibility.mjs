import assert from 'node:assert/strict';
import { mkdir, writeFile } from 'node:fs/promises';
import { dirname, resolve } from 'node:path';
import { after, before, test } from 'node:test';
import { AxeBuilder } from '@axe-core/playwright';
import { liveConsoleSurfaces, signInBuiltConsole, startBuiltConsole } from './console-built-app.mjs';
import { startLiveStack } from './console-live-stack.mjs';

const widths = [1280, 768];
const reportPath = resolve(process.env.MP_TEST_CONSOLE_A11Y_REPORT ?? 'output/console-accessibility.json');
const reports = [];
let stack;

before(async () => { stack = await startLiveStack(); });

after(async () => {
  try {
    await stack?.close();
  } finally {
    await mkdir(dirname(reportPath), { recursive: true });
    await writeFile(reportPath, JSON.stringify({ expectedScans: liveConsoleSurfaces.length * widths.length * 2, scans: reports }, null, 2) + '\n');
  }
});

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

for (const fixture of liveConsoleSurfaces) {
  test(`${fixture.app} login and authenticated home have no serious or critical accessibility violations`, { timeout: 150_000 }, async t => {
    const { browser, origin } = await startBuiltConsole(t, stack, fixture);
    const context = await browser.newContext({ locale: 'en-US', reducedMotion: 'reduce', viewport: { width: 1280, height: 900 } });
    await context.route('**/*', route => new URL(route.request().url()).origin === origin ? route.continue() : route.abort());
    const page = await context.newPage();
    await page.goto(origin + '/login');
    await page.locator('input[autocomplete=current-password]').waitFor();
    await scan(page, fixture.app, 'login');
    await page.setViewportSize({ width: 1280, height: 900 });
    await signInBuiltConsole(page, stack, fixture);
    await scan(page, fixture.app, 'home');
    const appScans = reports.filter(report => report.app === fixture.app);
    assert.equal(appScans.length, 4);
    const violations = appScans.flatMap(({ screen, width, violations }) => violations
      .filter(({ impact }) => impact === 'serious' || impact === 'critical')
      .map(({ id, impact, targets }) => ({ screen, width, id, impact, targets })));
    assert.deepEqual(violations, []);
  });
}
