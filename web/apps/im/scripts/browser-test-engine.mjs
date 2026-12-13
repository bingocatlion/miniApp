import assert from 'node:assert/strict';
import { chromium, webkit } from 'playwright-core';

/** Runs the same local contracts on Chromium by default or a selected WebKit executable. */
export function launchTestBrowser({ engine = process.env.MP_BROWSER_ENGINE ?? 'chromium', headless = true,
  chromiumArgs = [], handleBrowserSignals = true } = {}) {
  const signalOptions = { handleSIGINT: handleBrowserSignals, handleSIGTERM: handleBrowserSignals };
  if (engine === 'webkit') {
    return webkit.launch({ executablePath: process.env.MP_WEBKIT_PATH, headless, ...signalOptions });
  }
  if (engine !== 'chromium') throw new Error(`Unsupported browser test engine: ${engine}`);
  const executablePath = process.env.MP_CHROMIUM_PATH ??
    (process.platform === 'darwin' ? '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome' : undefined);
  return chromium.launch({ executablePath, headless, args: chromiumArgs, ...signalOptions });
}

/** Creates a disposable browser context for the app and its self-signed loopback test gateway. */
export async function newLoopbackGatewayContext(browser, webOrigin, gatewayOrigin, storageOrigin) {
  const web = new URL(webOrigin);
  const gateway = new URL(gatewayOrigin);
  assert.equal(web.protocol, 'http:');
  assert.equal(web.hostname, '127.0.0.1');
  assert.equal(gateway.protocol, 'https:');
  assert.equal(gateway.hostname, '127.0.0.1');
  if (storageOrigin) {
    const storage = new URL(storageOrigin);
    assert.equal(storage.origin, storageOrigin);
    assert.equal(storage.protocol, 'http:');
    assert.equal(storage.hostname, '127.0.0.1');
  }
  if (browser.browserType().name() !== 'webkit') return browser.newContext();

  const context = await browser.newContext({ ignoreHTTPSErrors: true });
  // The exception stays in this context. Only the known origins serve the app and signed uploads.
  await context.route('**/*', (route) => {
    const request = route.request();
    const origin = new URL(request.url()).origin;
    const signedUpload = origin === storageOrigin && ['OPTIONS', 'PUT'].includes(request.method());
    return origin === web.origin || signedUpload ? route.continue() : route.abort();
  });
  return context;
}
