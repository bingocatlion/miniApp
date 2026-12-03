import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { createServer } from 'node:net';
import { createRequire } from 'node:module';
import { fileURLToPath } from 'node:url';

const { chromium } = createRequire(new URL('../../sdk/platforms/web/package.json', import.meta.url))('playwright-core');
const workspace = fileURLToPath(new URL('..', import.meta.url));
const development = process.argv.includes('--dev');
const socket = createServer();
await new Promise(resolve => socket.listen(0, '127.0.0.1', resolve));
const port = socket.address().port;
await new Promise(resolve => socket.close(resolve));
const origin = 'http://127.0.0.1:' + port;
const server = spawn('pnpm', ['-F', '@mp/website', development ? 'dev' : 'preview', '--host', '127.0.0.1', '--port', String(port), '--strictPort'], {
  cwd: workspace, detached: true, stdio: 'inherit'
});
let browser;
try {
  browser = await chromium.launch({ channel: 'chrome', headless: true });
  let ready = false;
  for (let attempt = 0; attempt < 60; attempt++) {
    try { ready = (await fetch(origin)).ok; } catch (error) { if (!(error instanceof TypeError)) throw error; }
    if (ready) break;
    assert.equal(server.exitCode, null);
    await new Promise(resolve => setTimeout(resolve, 250));
  }
  assert.ok(ready, 'The website did not start on loopback');
  const context = await browser.newContext({ locale: 'en-US' });
  const page = await context.newPage();
  const wasm = [];
  const docsAssets = [];
  let available = true;
  page.on('request', request => {
    if (/\.wasm$/i.test(new URL(request.url()).pathname)) wasm.push(request.url());
  });
  page.on('response', response => {
    const url = new URL(response.url());
    if (url.pathname.startsWith('/docs/assets/')) docsAssets.push({ url: url.pathname, status: response.status() });
  });
  await page.route('**/*', async route => {
    const url = new URL(route.request().url());
    if (url.origin !== origin) return route.abort();
    if (url.pathname === '/api/v1/public/locales') {
      assert.equal(route.request().headers().authorization, undefined);
      if (!available) return route.fulfill({ status: 503, json: { code: 1003 } });
      return route.fulfill({ json: { code: 0, data: { supported: ['zh-CN', 'ja-JP'], default: 'zh-CN' } } });
    }
    if (url.pathname === '/api/v1/public/announcements') {
      assert.equal(route.request().headers().authorization, undefined);
      if (!available) return route.fulfill({ status: 503, json: { code: 1003 } });
      assert.equal(url.searchParams.get('page_size'), '10');
      const index = Number(url.searchParams.get('page'));
      assert.ok(index === 1 || index === 2);
      return route.fulfill({ json: { code: 0, data: [{
        id: `fixture-${index}`,
        title_i18n: index === 1 ? { 'ja-JP': '公開のお知らせ', 'zh-CN': '上线公告' } : { 'zh-CN': '上期公告' },
        body_i18n: { 'ja-JP': '<script>fixture</script>' },
        published_at: '2026-12-01T09:00:00Z',
        expires_at: null
      }], pagination: { page: index, page_size: 10, total: 11, total_pages: 2 } } });
    }
    return route.continue();
  });
  await page.goto(origin + '/?lang=ja-JP');
  await page.waitForFunction(() => document.querySelectorAll('select option').length === 2, undefined, { timeout: 5000 });
  assert.deepEqual(await page.locator('select option').evaluateAll(items => items.map(item => item.value)), ['zh-CN', 'ja-JP']);
  assert.deepEqual(wasm, []);
  await page.getByRole('link', { name: 'お知らせ' }).click();
  await page.getByText('公開のお知らせ', { exact: true }).click();
  await page.getByText('<script>fixture</script>', { exact: true }).waitFor();
  await page.getByRole('button', { name: '次へ' }).click();
  await page.getByText('上期公告', { exact: true }).waitFor();
  await page.getByRole('button', { name: '前へ' }).click();
  await page.getByText('公開のお知らせ', { exact: true }).waitFor();
  available = false;
  await page.reload();
  await page.getByText('お知らせを読み込めません', { exact: true }).waitFor();
  assert.equal(await page.locator('select option').count(), 3);
  await page.getByRole('link', { name: 'ホームに戻る' }).click();
  if (!development) {
    await page.getByRole('link', { name: 'ドキュメント' }).click();
    await page.waitForURL(origin + '/docs/');
    await page.getByRole('heading', { name: 'MP Documentation' }).waitFor();
    assert.ok(docsAssets.some(asset => asset.status === 200 && asset.url.endsWith('.js')));
    assert.ok(docsAssets.every(asset => asset.status < 400));
  }
  assert.deepEqual(wasm, []);
  console.log('The public site rendered configured locales, paginated plain-text announcements, kept navigation available during API errors, and loaded without WASM');
  if (!development) console.log('The production website served the VitePress page and assets under /docs/');
} finally {
  await browser?.close();
  if (server.exitCode === null) process.kill(-server.pid, 'SIGTERM');
}
