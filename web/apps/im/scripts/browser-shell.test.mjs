import assert from 'node:assert/strict';
import { once } from 'node:events';
import { readFile } from 'node:fs/promises';
import { createServer } from 'node:http';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';
import { preview } from 'vite';
import { launchTestBrowser } from './browser-test-engine.mjs';
import { createDockerAcceptanceWeb } from './docker-acceptance-web.mjs';

test('should_support_keyboard_navigation_and_narrow_mobile_layout', { timeout: 30000 }, async () => {
  // given
  const server = await createDockerAcceptanceWeb(fileURLToPath(new URL('../dist', import.meta.url)), createServer());
  server.listen(0, '127.0.0.1');
  await once(server, 'listening');
  const origin = `http://127.0.0.1:${server.address().port}`;
  let browser;
  try {
    browser = await launchTestBrowser();
    const page = await browser.newPage({ viewport: { width: 1280, height: 900 } });
    const externalRequests = [];
    page.on('request', (request) => {
      if (new URL(request.url()).origin !== origin) {
        externalRequests.push(request.url());
      }
    });

    // when
    const address = `${origin}/im/c/conv_${'a'.repeat(64)}#message=9007199254741107`;
    await page.goto(address, { waitUntil: 'networkidle' });
    const historyLength = await page.evaluate(() => history.length);
    await page.keyboard.press('Tab');

    // then
    assert.equal(await page.evaluate(() => document.activeElement?.textContent?.trim()), '跳转到会话列表');
    await page.keyboard.press('Enter');
    await page.waitForFunction(() => document.activeElement?.id === 'conversation-list');
    assert.equal(page.url(), address, 'The login screen must preserve the notification destination');
    assert.equal(await page.evaluate(() => history.length), historyLength);
    assert.equal(await page.getByRole('navigation', { name: '会话列表' }).count(), 1);
    assert.equal(await page.getByRole('button', { name: '新建会话' }).isDisabled(), true);
    assert.equal(await page.getByRole('heading', { name: '登录消息' }).count(), 1);
    assert.equal(await page.getByLabel('账号').getAttribute('autocomplete'), 'username');
    assert.equal(await page.getByLabel('密码').getAttribute('type'), 'password');

    // when
    await page.setViewportSize({ width: 390, height: 844 });

    // then
    const layout = await page.evaluate(() => ({
      viewportWidth: window.innerWidth,
      documentWidth: document.documentElement.scrollWidth,
      sidebar: document.querySelector('.im-sidebar').getBoundingClientRect().toJSON(),
      content: document.querySelector('.im-content').getBoundingClientRect().toJSON(),
    }));
    assert.equal(layout.documentWidth, layout.viewportWidth);
    assert.ok(layout.sidebar.width > 0 && layout.content.width > 0);
    assert.ok(layout.content.y >= layout.sidebar.y + layout.sidebar.height);

    const scopeHome = `${origin}/im/`;
    const home = await page.goto(scopeHome);
    assert.equal(home.status(), 200);
    assert.equal(page.url(), scopeHome);
    await page.getByRole('heading', { name: '登录消息' }).waitFor();
    const scope = await page.evaluate(async () => {
      const worker = await navigator.serviceWorker.register('/im-push-worker.js', { scope: '/im/' });
      return worker.scope;
    });
    assert.equal(scope, scopeHome);
    await page.waitForFunction(() => navigator.serviceWorker.controller?.scriptURL.endsWith('/im-push-worker.js'));
    assert.deepEqual(externalRequests, []);
  } finally {
    await browser?.close();
    await new Promise((resolve) => server.close(resolve));
  }
});

test('should acknowledge a valid notification address from its Worker and preserve the current document', { timeout: 30000 }, async () => {
  const workerSource = await readFile(new URL('../public/im-push-worker.js', import.meta.url), 'utf8');
  const server = await preview({
    configFile: new URL('../vite.config.ts', import.meta.url).pathname,
    preview: { host: '127.0.0.1', port: 0, strictPort: false },
    plugins: [{
      name: 'notification-click-delivery-fixture',
      configurePreviewServer(server) {
        server.middlewares.use('/im-push-worker.js', (_request, response) => {
          response.setHeader('Content-Type', 'text/javascript; charset=utf-8');
          response.end(workerSource + `
            self.addEventListener('message', (event) => {
              const address = new URL(event.data.path, self.location.origin);
              event.waitUntil(deliverAddress(event.source, address, event.data.version).then((delivery) => {
                event.ports[0].postMessage(delivery === 'received');
                event.ports[0].close();
              }));
            });
          `);
        });
      },
    }],
  });
  let browser;
  try {
    browser = await launchTestBrowser();
    const page = await browser.newPage();
    const origin = `http://127.0.0.1:${server.httpServer.address().port}`;
    const target = `/im/c/conv_${'a'.repeat(64)}#message=9007199254740993`;
    const staleTarget = `/im/c/conv_${'b'.repeat(64)}#message=9007199254740994`;
    const version = 'd9ffd145-7ce9-4aa5-97f5-2b077c4f4b31';
    const replacement = '15c691dd-4796-4ee0-bf9d-9c7f35561e7d';
    await page.goto(`${origin}/im/`);
    await page.getByRole('heading', { name: '登录消息' }).waitFor();
    const originalHistoryLength = await page.evaluate(async () => {
      const registration = await navigator.serviceWorker.register('/im-push-worker.js', { scope: '/im/' });
      await navigator.serviceWorker.ready;
      window.workerClickDocument = true;
      if (!registration.active) throw new Error('The fixture Worker must be active');
      return history.length;
    });
    const bind = (bindingVersion) => page.evaluate(async (value) => {
      const cache = await caches.open('mp-im-push-v1');
      await cache.put('/im/push-binding', Response.json({ version: value, expiresAt: Date.now() + 60_000 }));
    }, bindingVersion);
    /** Sends a synthetic address through the registered worker and waits for its delivery verdict. */
    const deliver = (address, bindingVersion = version) => page.evaluate(async ({ path, version }) => {
      const worker = (await navigator.serviceWorker.ready).active;
      return new Promise((resolve) => {
        const channel = new MessageChannel();
        channel.port1.onmessage = (event) => {
          channel.port1.close();
          resolve(event.data);
        };
        worker.postMessage({ path, version }, [channel.port2]);
      });
    }, { path: address, version: bindingVersion });
    await bind(version);
    assert.equal(await deliver(target), true);
    assert.equal(page.url(), origin + target);
    assert.equal(await page.evaluate(() => window.workerClickDocument), true);
    assert.equal(await deliver(target), true);
    assert.equal(await deliver('/im/c/invalid#message=1'), false);
    await bind(replacement);
    assert.equal(await deliver(staleTarget), false);
    assert.equal(page.url(), origin + target);
    assert.equal(await page.evaluate(() => history.length), originalHistoryLength + 1);
  } finally {
    await browser?.close();
    await server.close();
  }
});
