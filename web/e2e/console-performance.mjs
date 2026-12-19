import assert from 'node:assert/strict';
import { mkdir, readFile, readdir, writeFile } from 'node:fs/promises';
import { arch, cpus, platform, release } from 'node:os';
import { dirname, extname, join, resolve } from 'node:path';
import { after, before, test } from 'node:test';
import { gzipSync } from 'node:zlib';
import { liveConsoleSurfaces, signInBuiltConsole, startBuiltConsole } from './console-built-app.mjs';
import { startLiveStack } from './console-live-stack.mjs';

const sampleCount = 3;
const viewport = { width: 1280, height: 900 };
const reportPath = resolve(process.env.MP_TEST_CONSOLE_PERF_REPORT ?? 'output/console-performance.json');
const reports = [];
let stack;
let contractReleaseId;

before(async () => {
  stack = await startLiveStack();
  const reply = await fetch(stack.apiOrigin + '/api/v1/version');
  assert.equal(reply.status, 200);
  const version = await reply.json();
  contractReleaseId = version.contract_release_id;
  assert.match(contractReleaseId, /-[0-9a-f]{8}$/);
});

after(async () => {
  try {
    await stack?.close();
  } finally {
    await mkdir(dirname(reportPath), { recursive: true });
    const host = { platform: platform(), release: release(), arch: arch(), cpu: cpus()[0].model, node: process.versions.node };
    await writeFile(reportPath, JSON.stringify({ host, viewport, contractReleaseId, sampleCount, reports }, null, 2) + '\n');
  }
});

/** Measures every release file and groups its raw and gzip sizes by extension. */
async function bundleSizes(outDir) {
  const files = await readdir(outDir, { withFileTypes: true, recursive: true });
  const sizes = {};
  for (const file of files.filter(entry => entry.isFile())) {
    const data = await readFile(join(file.parentPath, file.name));
    const extension = extname(file.name) || 'other';
    const group = sizes[extension] ??= { files: 0, raw: 0, gzip: 0 };
    group.files++;
    group.raw += data.length;
    group.gzip += gzipSync(data, { level: 9 }).length;
  }
  assert.equal(sizes['.wasm']?.files, 1);
  return Object.fromEntries(Object.entries(sizes).sort(([a], [b]) => a.localeCompare(b)));
}

/** Marks the management module's real instance, created by the SDK's synchronous glue initialization. */
async function measureWasmInstance(context) {
  await context.addInitScript(() => {
    WebAssembly.Instance = new Proxy(WebAssembly.Instance, {
      construct(target, args, newTarget) {
        const instance = Reflect.construct(target, args, newTarget);
        if (typeof instance.exports.managementclient_exchangeBrowser === 'function') {
          performance.mark('console-wasm-instantiated');
        }
        return instance;
      }
    });
  });
}

/** Signs out through the menu to dispatch a real authenticated request on every surface. */
async function signOut(page, fixture) {
  const username = stack.receipt[fixture.account].split('@')[0];
  await page.getByRole('button', { name: username, exact: true }).click();
  await page.locator('.n-dropdown-menu').getByText(/^(Logout|退出登录|ログアウト)$/).click();
  const [response] = await Promise.all([
    page.waitForResponse(reply => new URL(reply.url()).pathname === `/api/v1/${fixture.surface}/auth/logout`),
    page.waitForURL(url => ['/login', '/login/pwd-login'].includes(url.pathname)),
    page.locator('.n-dialog').getByRole('button', { name: /^(Confirm|确认|確定)$/ }).click()
  ]);
  assert.equal(response.status(), 200);
  assert.equal((await response.json()).code, 0);
}

/** Measures one cold navigation and the first authenticated WASM load in its own browser context. */
async function measureTrial(browser, origin, fixture, authenticator) {
  const wasmPath = `/console-wasm/mp_console_${fixture.wasm}_bg.wasm`;
  const gluePath = `/console-wasm/mp_console_${fixture.wasm}.js`;
  const context = await browser.newContext({ locale: 'en-US', viewport, serviceWorkers: 'block' });
  try {
    await context.route('**/*', route => new URL(route.request().url()).origin === origin ? route.continue() : route.abort());
    await measureWasmInstance(context);
    const page = await context.newPage();
    await page.goto(origin + '/login', { waitUntil: 'domcontentloaded' });
    await page.locator('input[autocomplete=current-password]').waitFor();
    const formVisibleMs = await page.evaluate(() => performance.now());
    await page.waitForFunction(() => performance.getEntriesByName('first-contentful-paint', 'paint').length > 0);
    const login = await page.evaluate(path => ({
      firstContentfulPaintMs: performance.getEntriesByName('first-contentful-paint', 'paint')[0].startTime,
      wasmRequests: performance.getEntriesByName(location.origin + path, 'resource').length
    }), wasmPath);
    assert.equal(login.wasmRequests, 0, 'Anonymous login must leave WASM unloaded');

    const nextAuthenticator = await signInBuiltConsole(page, stack, fixture, authenticator);
    await signOut(page, fixture);
    const wasm = await page.evaluate(({ wasmPath: binary, gluePath: glue }) => {
      const download = performance.getEntriesByName(location.origin + binary, 'resource')[0];
      const loader = performance.getEntriesByName(location.origin + glue, 'resource')[0];
      const initialized = performance.getEntriesByName('console-wasm-instantiated', 'mark')[0];
      if (!download || !loader || !initialized) return null;
      return {
        transferMs: download.responseEnd - download.startTime,
        loadAndInstantiateMs: initialized.startTime - download.startTime,
        glueTransferMs: loader.responseEnd - loader.startTime,
        bytes: download.decodedBodySize
      };
    }, { wasmPath, gluePath });
    assert.ok(wasm && wasm.bytes > 0 && wasm.loadAndInstantiateMs > 0, `Missing ${fixture.wasm} WASM timings`);
    return { timings: { firstContentfulPaintMs: login.firstContentfulPaintMs, formVisibleMs, wasm }, nextAuthenticator };
  } finally {
    await context.close();
  }
}

for (const fixture of liveConsoleSurfaces) {
  test(`${fixture.app} release produces first-screen, WASM and build-size measurements`, { timeout: 180_000 }, async t => {
    const { outDir, origin, browser } = await startBuiltConsole(t, stack, fixture, {
      mode: 'prod', env: { MP_CONTRACT_RELEASE_ID: contractReleaseId }
    });
    const assets = await bundleSizes(outDir);
    const samples = [];
    let authenticator;
    for (let index = 0; index < sampleCount; index++) {
      const { timings, nextAuthenticator } = await measureTrial(browser, origin, fixture, authenticator);
      assert.equal(timings.wasm.bytes, assets['.wasm'].raw);
      samples.push(timings);
      authenticator = nextAuthenticator;
    }
    reports.push({ app: fixture.app, chrome: browser.version(), assets, samples });
  });
}
