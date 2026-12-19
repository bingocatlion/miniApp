import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { once } from 'node:events';
import { createServer } from 'node:net';
import { createRequire } from 'node:module';
import { fileURLToPath } from 'node:url';

export const { chromium } = createRequire(new URL('../../sdk/platforms/web/package.json', import.meta.url))('playwright-core');
const workspace = fileURLToPath(new URL('..', import.meta.url));

/** Starts a loopback listener and returns its origin. */
export async function listen(server) {
  server.listen(0, '127.0.0.1');
  await once(server, 'listening');
  return 'http://127.0.0.1:' + server.address().port;
}

/** Starts the real app in test mode with an isolated Vite proxy and an explicit gateway. */
export async function startConsole({ app, surface, gateway, env = {} }) {
  const socket = createServer();
  const origin = await listen(socket);
  await new Promise(resolve => socket.close(resolve));
  const child = spawn('pnpm', [
    '-F', '@mp/' + app, 'dev', '--host', '127.0.0.1', '--port', new URL(origin).port, '--strictPort'
  ], {
    cwd: workspace,
    detached: true,
    stdio: ['ignore', 'pipe', 'pipe'],
    env: {
      ...process.env,
      VITE_HTTP_PROXY: 'Y',
      VITE_AUTH_ROUTE_MODE: 'dynamic',
      VITE_MP_SDK_WASM: 'Y',
      VITE_MP_UI_GATES: 'Y',
      VITE_SERVICE_BASE_URL: gateway + '/api/v1/' + surface,
      VITE_OTHER_SERVICE_BASE_URL: JSON.stringify({ public: gateway + '/api/v1/public' }),
      ...env
    }
  });
  let log = '';
  let spawnError;
  child.on('error', error => { spawnError = error; });
  for (const stream of [child.stdout, child.stderr]) {
    stream.on('data', data => { log = (log + data.toString()).slice(-16_000); });
  }

  /** Stops the Vite process and its package-manager wrapper. */
  async function close() {
    if (child.exitCode !== null || child.signalCode !== null || !child.pid) return;
    const stopped = once(child, 'exit');
    process.kill(-child.pid, 'SIGTERM');
    await stopped;
  }

  try {
    for (let attempt = 0; attempt < 100; attempt++) {
      if (spawnError) throw spawnError;
      assert.equal(child.exitCode, null, app + ' console exited\n' + log);
      try {
        if ((await fetch(origin)).ok) return { origin, close };
      } catch (error) {
        if (!(error instanceof TypeError)) throw error;
      }
      await new Promise(resolve => setTimeout(resolve, 200));
    }
    assert.fail(app + ' console did not start on loopback\n' + log);
  } catch (error) {
    await close();
    throw error;
  }
}

/** Submits the visible password form for either direct login or MFA enrollment. */
export async function submitCredentials(page, username, password) {
  await page.locator('input[autocomplete=username]').fill(username);
  await page.locator('input[autocomplete=current-password]').fill(password);
  await page.locator('form button[type=submit]').click();
}

/** Signs in and waits for the authorized home route. */
export async function signIn(page, username, password) {
  await submitCredentials(page, username, password);
  await page.waitForURL(url => url.pathname === '/home', { timeout: 10_000 });
}
