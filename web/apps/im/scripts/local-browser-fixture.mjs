import assert from 'node:assert/strict';
import { execFile, spawn } from 'node:child_process';
import { mkdtemp, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { promisify } from 'node:util';
import { fileURLToPath } from 'node:url';
import { randomUUID } from 'node:crypto';
import { once } from 'node:events';
import { createServer } from 'vite';
import { createImAuthHostServer } from '../host/server.mjs';
import { launchTestBrowser } from './browser-test-engine.mjs';
import { createDockerAcceptanceWeb } from './docker-acceptance-web.mjs';
import { freeLoopbackPort, startLocalAuthRuntime } from './local-auth-runtime.mjs';
import { localRedisCommand, validateLocalPostgres } from './local-dependencies.mjs';
import { inspectLocalEnvironment, LocalStorageError, watchLocalStorage } from './preflight.mjs';

const root = fileURLToPath(new URL('../../../..', import.meta.url));
const run = promisify(execFile);

/** Executes only against the explicitly selected disposable PostgreSQL container. */
async function sql(container, database, statement) {
  const child = spawn('docker', ['exec', '-i', container, 'psql', '-U', 'postgres', '-d', database, '-At', '-v', 'ON_ERROR_STOP=1'], { stdio: ['pipe', 'pipe', 'pipe'] });
  let error = '';
  let output = '';
  child.stdout.on('data', (chunk) => { output += chunk; });
  child.stderr.on('data', (chunk) => { error += chunk; });
  child.stdin.end(statement);
  const [code] = await once(child, 'exit');
  assert.equal(code, 0, error);
  return output.trim();
}

/** Exercises real processes against a fresh migrated database, then removes owned resources. */
export async function withLocalBrowserRuntime(action, {
  setupRuntime, browserEngine = 'chromium', headless = true, handleBrowserSignals = true, attachmentUploadOrigin, staticWebDirectory,
} = {}) {
  const preflight = await inspectLocalEnvironment({ requireLocalSocket: true });
  if (!preflight.ok) throw new LocalStorageError(preflight);
  const container = process.env.MP_TEST_ENV_PG_CONTAINER ?? 'standalone-web-im-pg';
  const { stdout: inspection } = await run('docker', ['inspect', '--format', '{{json .}}', container], { timeout: 5000 });
  const admin = validateLocalPostgres(process.env.TEST_DATABASE_URL, JSON.parse(inspection));
  const redisUrl = process.env.MP_TEST_REDIS_URL;
  const redis = await localRedisCommand(process.env.MP_TEST_ENV_REDIS_CONTAINER ?? 'standalone-web-im-redis', redisUrl);
  const database = `web_im_browser_${randomUUID().replaceAll('-', '')}`;
  const directory = await mkdtemp(path.join(tmpdir(), 'mp-web-im-auth-'));
  let runtime;
  let vite;
  let staticWeb;
  let host;
  let browser;
  let browserClosing;
  let additional;
  const storage = new AbortController();
  const { signal } = storage;
  /** Closes the active browser once when either the run or its storage guard finishes. */
  const closeBrowser = () => browser && (browserClosing ??= browser.close());
  const stopMonitoring = watchLocalStorage(preflight, (report) => {
    storage.abort(new LocalStorageError(report));
    closeBrowser()?.catch(() => {}); // The cleanup path still awaits the original close promise.
  });
  try {
    await sql(container, 'postgres', `CREATE DATABASE ${database} OWNER mp_migrator;`);
    signal.throwIfAborted();
    admin.pathname = `/${database}`;
    await run(process.env.IM_LOCAL_MIGRATE_BIN ?? path.join(root, 'target/debug/mp-migrate'), ['up', '--set', 'core,im'], {
      cwd: root, env: { MP_MIGRATE_URL: admin.href }, timeout: 30_000, maxBuffer: 2 * 1024 * 1024, signal,
    });
    const gatewayPort = await freeLoopbackPort();
    const gatewayOrigin = `wss://127.0.0.1:${gatewayPort}`;
    signal.throwIfAborted();
    runtime = await startLocalAuthRuntime({ databaseUrl: admin.href, directory, sql: (statement) => sql(container, database, statement), redisUrl, redisCommand: redis, wireEndpoint: `${gatewayOrigin}/ws/integrated`, signal });
    signal.throwIfAborted();
    if (setupRuntime) additional = await setupRuntime({ runtime, gatewayPort, databaseUrl: admin.href, redisUrl, sql: (statement) => sql(container, database, statement), signal });
    signal.throwIfAborted();
    const webPort = await freeLoopbackPort();
    const webOrigin = `http://127.0.0.1:${webPort}`;
    const hostConfig = { webOrigin, authOrigin: additional?.authOrigin ?? runtime.origin, distOrigin: runtime.origin,
      authIssuer: runtime.receipt.auth_issuer, hostKeyId: runtime.receipt.host_key, hostSigningKey: runtime.receipt.host_signing_key_hex,
      wireAppRef: additional ? runtime.receipt.host_ref : undefined, attachmentUploadOrigin,
      webPushGatewayOrigin: additional?.webPushGatewayOrigin, webPushGatewayCa: additional?.webPushGatewayCa,
      requestLimits: { connection: 120 } };
    host = createImAuthHostServer({ config: hostConfig });
    if (staticWebDirectory) {
      staticWeb = await createDockerAcceptanceWeb(staticWebDirectory, host, { gatewayOrigin, attachmentUploadOrigin });
      staticWeb.listen(webPort, '127.0.0.1');
      await once(staticWeb, 'listening');
    } else {
      host.listen(0, '127.0.0.1');
      await once(host, 'listening');
      const hostOrigin = `http://127.0.0.1:${host.address().port}`;
      vite = await createServer({ root: path.join(root, 'web/apps/im'), configFile: path.join(root, 'web/apps/im/vite.config.ts'), server: {
        host: '127.0.0.1', port: webPort, strictPort: true, proxy: { '/api/im-auth': hostOrigin, '/oauth2/im:credentials': hostOrigin },
      } });
      await vite.listen();
    }
    signal.throwIfAborted();
    browser = await launchTestBrowser({ engine: browserEngine, headless, chromiumArgs: additional?.browserArgs, handleBrowserSignals });
    signal.throwIfAborted();
    const result = await action({ browser, webOrigin, runtime, additional, signal,
      /** Clears the fixture's public direct upload origin as the operator would on the Auth host. */
      disableBrowserDirectUpload() { delete hostConfig.attachmentUploadOrigin; },
    });
    signal.throwIfAborted();
    return result;
  } catch (error) {
    signal.throwIfAborted();
    throw error;
  } finally {
    stopMonitoring();
    // Stop the gateway before Auth cleans their shared Redis namespace. Attempt each cleanup even if an earlier step fails.
    const failures = [];
    for (const clean of [
      closeBrowser, () => vite?.close(),
      () => staticWeb?.listening && new Promise((resolve) => staticWeb.close(resolve)),
      () => host?.listening && new Promise((resolve) => host.close(resolve)),
      () => additional?.stop(), () => runtime?.stop(),
      () => sql(container, 'postgres', `DROP DATABASE IF EXISTS ${database} WITH (FORCE);`),
      () => rm(directory, { recursive: true, force: true }),
    ]) {
      try { await clean(); } catch (error) { failures.push(error); }
    }
    if (failures.length) throw new AggregateError(failures, 'Local acceptance cleanup failed');
  }
}
