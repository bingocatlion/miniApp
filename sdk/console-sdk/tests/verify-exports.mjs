import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { test } from 'node:test';
import { build } from 'esbuild';
import { initConsoleSdk as initAnySurface } from '@mp/console-sdk';

const manifest = JSON.parse(readFileSync(new URL('../package.json', import.meta.url), 'utf8'));

test('all declared SDK entries load through the installed package name', async () => {
  assert.deepEqual(Object.keys(manifest.exports).sort(), ['.', './dev', './fallback', './ops', './tenant', './vue']);
  await Promise.all(Object.keys(manifest.exports).map(entry => import('@mp/console-sdk' + entry.slice(1))));
});

test('each surface bundle only contains its own generated namespace', async () => {
  for (const surface of ['dev', 'tenant', 'ops']) {
    const target = manifest.exports[`./${surface}`].import;
    const { metafile } = await build({
      entryPoints: [fileURLToPath(new URL(target, new URL('../', import.meta.url)))],
      platform: 'browser', format: 'esm', bundle: true, write: false, metafile: true
    });
    const factories = Object.keys(metafile.inputs).filter(path => /[/\\]generated[/\\](?:dev|tenant|ops)\.js$/.test(path));
    assert.deepEqual(factories.map(path => path.split(/[/\\]/).at(-1)), [`${surface}.js`]);
    assert.ok(Object.keys(metafile.inputs).every(path => !/[/\\]vue[/\\]/.test(path)));
  }
});

test('the tenant package calls its generated method and shares the root registry', async t => {
  const { initConsoleSdk } = await import('@mp/console-sdk/tenant');
  const requests = [];
  const options = {
    baseUrl: 'http://127.0.0.1:9712',
    engine: 'ts',
    credential: { getAccessToken: () => 'test-token', refresh: async () => null, clear() {} },
    fetch: async (url, init) => {
      requests.push({ path: new URL(url).pathname, method: init.method, body: JSON.parse(init.body) });
      return Response.json({ code: 0, data: { accepted: true } });
    }
  };
  const tenant = await initConsoleSdk(options);
  t.after(() => tenant.dispose());
  const root = await initAnySurface({ ...options, surface: 'tenant' });
  assert.equal(tenant, root);
  assert.equal(tenant.management.tenant.reviews.decide, tenant.management.reviews.decide);
  assert.equal(tenant.management.ops, undefined);
  const requestId = '01a23f2d-e36d-72d8-b6f4-2738b75d59f0';
  assert.deepEqual(await tenant.management.tenant.reviews.decide('test-review', {
    decision: 'approve', expected_revision: 3
  }, { requestId }), { accepted: true });
  assert.deepEqual(requests, [{
    path: '/api/v1/tenant/reviews/test-review:decide', method: 'POST',
    body: { decision: 'approve', expected_revision: 3, request_id: requestId }
  }]);
});

test('the Vue package loads menus from the provided transport without a console application', async t => {
  const { createSSRApp, effectScope } = await import('vue');
  const { initConsoleSdk } = await import('@mp/console-sdk/dev');
  const { provideConsoleSdk, useSdk, useMenus } = await import('@mp/console-sdk/vue');
  const menu = [{ id: 1, name: 'home', path: '/home' }];
  const sdk = await initConsoleSdk({
    baseUrl: 'http://127.0.0.1:9713', engine: 'ts',
    credential: { getAccessToken: () => 'test-token', refresh: async () => null, clear() {} },
    fetch: async url => {
      assert.equal(new URL(url).pathname, '/api/v1/dev/menu/user');
      return Response.json({ code: 0, data: menu });
    }
  });
  t.after(() => sdk.dispose());
  const app = createSSRApp({});
  provideConsoleSdk(app, async () => sdk);
  const scope = effectScope();
  t.after(() => scope.stop());
  const { menus, load } = scope.run(() => app.runWithContext(() => useMenus(useSdk('dev'))));
  await load();
  assert.deepEqual(menus.value, menu);
});
