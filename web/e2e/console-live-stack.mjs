import assert from 'node:assert/strict';
import { execFile, spawn } from 'node:child_process';
import { createHash, randomBytes, randomUUID, X509Certificate } from 'node:crypto';
import { once } from 'node:events';
import { mkdtemp, readFile, rm, symlink, writeFile } from 'node:fs/promises';
import { createServer, request } from 'node:http';
import { createServer as createTlsServer } from 'node:https';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { promisify } from 'node:util';
import { listen } from './console-app.mjs';
import { seedConsoleWriteFixture, verifyConsoleWriteFixture } from './console-live-write-fixture.mjs';

const exec = promisify(execFile);
const root = fileURLToPath(new URL('../..', import.meta.url));
const serverBin = resolve(process.env.MP_TEST_CONSOLE_SERVER_BIN ?? join(root, 'target/debug/mp-server'));
const migrateBin = resolve(process.env.MP_TEST_CONSOLE_MIGRATE_BIN ?? join(root, 'target/debug/mp-migrate'));

/** Runs an isolated command without inheriting unrelated backend configuration. */
function isolatedEnv(values) {
  const paths = ['PATH', 'DYLD_LIBRARY_PATH', 'DYLD_FALLBACK_LIBRARY_PATH', 'LD_LIBRARY_PATH'];
  const env = Object.fromEntries(paths.filter(key => process.env[key]).map(key => [key, process.env[key]]));
  return { ...env, RUN_MODE: 'development', ...values };
}

/** Waits for a local dependency to accept requests. */
async function ready(check, label) {
  let lastError;
  for (let attempt = 0; attempt < 100; attempt++) {
    try {
      if (await check()) return;
    } catch (error) {
      lastError = error;
    }
    await new Promise(resolve => setTimeout(resolve, 200));
  }
  throw new Error(label + ' did not become ready', { cause: lastError });
}

/** Streams one request to a fixed loopback upstream. */
function forward(req, res, target, headers) {
  const upstream = request({
    hostname: target.hostname, port: target.port, method: req.method, path: req.url, headers
  }, response => {
    res.writeHead(response.statusCode, response.headers);
    response.pipe(res);
  });
  upstream.on('error', () => {
    if (!res.headersSent) res.writeHead(502);
    res.end();
  });
  res.on('close', () => upstream.destroy());
  req.pipe(upstream);
}

/** Runs the real tenant endpoint under the demo Host header on a local reverse proxy. */
async function tenantGateway(api, host) {
  const target = new URL(api);
  const relay = createServer((req, res) => {
    if (!/^\/api\/v1\/(tenant\/|public\/|version$)/.test(req.url ?? '')) {
      res.writeHead(404).end();
      return;
    }
    const headers = { ...req.headers, host };
    delete headers['x-forwarded-host'];
    delete headers.forwarded;
    forward(req, res, target, headers);
  });
  return { relay, origin: await listen(relay) };
}

/** Serves the tenant app over HTTPS with a fresh certificate pinned by the test browser. */
export async function startTenantBrowserOrigin(viteOrigin, host) {
  const directory = await mkdtemp(join(tmpdir(), 'mp-console-tenant-tls-'));
  const target = new URL(viteOrigin);
  try {
    await exec('openssl', [
      'req', '-x509', '-newkey', 'rsa:2048', '-nodes', '-days', '1',
      '-subj', '/CN=' + host, '-addext', 'subjectAltName=DNS:' + host,
      '-keyout', 'key.pem', '-out', 'cert.pem'
    ], { cwd: directory });
    const [key, cert] = await Promise.all([readFile(join(directory, 'key.pem')), readFile(join(directory, 'cert.pem'))]);
    const publicKey = new X509Certificate(cert).publicKey.export({ type: 'spki', format: 'der' });
    const certificatePin = createHash('sha256').update(publicKey).digest('base64');
    const server = createTlsServer({ key, cert }, (req, res) => forward(req, res, target, req.headers));
    await listen(server);
    return {
      origin: `https://${host}:${server.address().port}`, certificatePin,
      close: () => { server.close(); server.closeAllConnections(); }
    };
  } finally {
    await rm(directory, { recursive: true, force: true });
  }
}

/** Boots the shipping API with fresh Docker dependencies and a restricted runtime user. */
export async function startLiveStack({ writes = false } = {}) {
  const directory = await mkdtemp(join(tmpdir(), 'mp-console-live-'));
  const suffix = randomUUID().slice(0, 12);
  const postgres = 'mp-console-live-pg-' + suffix;
  const redis = 'mp-console-live-redis-' + suffix;
  const containers = [];
  const listeners = [];
  let api;
  let logs = '';
  let apiError;

  /** Shuts down only processes and containers created by this invocation. */
  async function close() {
    for (const listener of listeners) {
      listener.close();
      listener.closeAllConnections();
    }
    if (api?.pid && api.exitCode === null && api.signalCode === null) {
      const finished = once(api, 'exit');
      api.kill('SIGTERM');
      await finished;
    }
    await Promise.all(containers.map(name => exec('docker', ['stop', '--time', '3', name])));
    await rm(directory, { recursive: true, force: true });
  }

  /** Sets up a local container and remembers its exact generated name for teardown. */
  async function dockerRun(name, args) {
    await exec('docker', ['run', '--pull', 'never', '--rm', '-d', '--name', name, ...args]);
    containers.push(name);
  }

  /** Sends privileged SQL only to this fixture database through the Docker CLI. */
  function sql(statement, database = 'postgres') {
    return exec('docker', ['exec', postgres, 'psql', '-U', 'postgres', '-d', database, '-v', 'ON_ERROR_STOP=1', '-c', statement]);
  }

  try {
    await dockerRun(postgres, ['-p', '127.0.0.1::5432', '-e', 'POSTGRES_HOST_AUTH_METHOD=trust', 'pgvector/pgvector:pg17']);
    await dockerRun(redis, ['-p', '127.0.0.1::6379', 'redis:7']);
    await Promise.all([
      ready(async () => (await exec('docker', ['exec', postgres, 'pg_isready', '-U', 'postgres', '-h', '127.0.0.1'])).stdout.includes('accepting connections'), 'PostgreSQL'),
      ready(async () => (await exec('docker', ['exec', redis, 'redis-cli', 'ping'])).stdout.trim() === 'PONG', 'Redis')
    ]);
    const [pg, cache] = await Promise.all([
      exec('docker', ['port', postgres, '5432/tcp']),
      exec('docker', ['port', redis, '6379/tcp'])
    ]);
    const dbHost = pg.stdout.trim();
    const cacheHost = cache.stdout.trim();
    assert.match(dbHost, /^127\.0\.0\.1:\d+$/);
    assert.match(cacheHost, /^127\.0\.0\.1:\d+$/);
    await sql('CREATE ROLE mp_migrator NOLOGIN CREATEROLE');
    await sql('CREATE DATABASE console_fixture OWNER mp_migrator');
    await sql('CREATE EXTENSION IF NOT EXISTS pg_trgm WITH SCHEMA public', 'console_fixture');
    const postgresUrl = 'postgres://postgres@' + dbHost + '/console_fixture';
    const seedEnv = isolatedEnv({ DATABASE_URL: postgresUrl });
    await exec(migrateBin, ['up', '--set', 'core', '--url', postgresUrl], { cwd: directory, env: seedEnv, maxBuffer: 4 * 1024 * 1024 });
    const { stdout: seed } = await exec(serverBin, ['--env', 'development', 'seed', 'console-demo'], { cwd: directory, env: seedEnv });
    const receipt = JSON.parse(seed.trim().split('\n').at(-1));
    assert.ok(receipt.tenant_domain);
    await sql('CREATE ROLE console_browser LOGIN NOSUPERUSER NOBYPASSRLS; GRANT mp_identity_app, mp_audit_readonly TO console_browser');
    const writeFixture = writes ? await seedConsoleWriteFixture(statement => sql(statement, 'console_fixture'), receipt) : undefined;
    if (writeFixture) {
      await sql('GRANT mp_miniapp_app, mp_review_app, mp_saas_app, mp_auth_app, mp_dist_app, mp_audit_app, mp_ops_readonly TO console_browser');
    }

    // Required by API startup. These fresh accounts complete sign-in below the CAPTCHA threshold.
    const captcha = createServer((req, res) => res.writeHead(200, { 'Content-Type': 'application/json' }).end('{"success":false}'));
    const captchaOrigin = await listen(captcha);
    listeners.push(captcha);
    const portProbe = createServer();
    const apiOrigin = await listen(portProbe);
    await new Promise(resolve => portProbe.close(resolve));
    const key = join(directory, 'kms.key');
    await writeFile(key, randomBytes(32), { mode: 0o600 });
    await symlink(join(root, 'crates/mp-server/locales'), join(directory, 'locales'));
    const apiEnv = isolatedEnv({
      DATABASE_URL: 'postgres://console_browser@' + dbHost + '/console_fixture',
      CASBIN_MODEL_PATH: join(root, 'crates/mp-server/casbin/model.conf'),
      MP_ROLE: 'api', AUDIT_BACKEND: 'db', STORAGE_BACKEND: 'local',
      JWT_SECRET_DEV: randomBytes(32).toString('hex'),
      JWT_SECRET_TENANT: randomBytes(32).toString('hex'),
      JWT_SECRET_OPS: randomBytes(32).toString('hex'),
      CONSOLE_THROTTLE_KEY: randomBytes(32).toString('hex'),
      CONSOLE_CAPTCHA_VERIFY_URL: captchaOrigin + '/verify',
      CONSOLE_CAPTCHA_VERIFY_BEARER: randomBytes(32).toString('hex'),
      KMS_BACKEND: 'local', KMS_LOCAL_KEY_FILE: key, KMS_CONSOLE_MFA_WRAP_REF: 'local-console-browser',
      CACHE_BACKEND: 'redis', REDIS_URL: 'redis://' + cacheHost, REDIS_KEY_PREFIX: 'console-browser'
    });
    api = spawn(serverBin, ['--log-level', 'warn', 'serve', '--host', '127.0.0.1', '--port', new URL(apiOrigin).port], {
      cwd: directory, env: apiEnv, stdio: ['ignore', 'pipe', 'pipe']
    });
    api.on('error', error => { apiError = error; });
    for (const stream of [api.stdout, api.stderr]) {
      stream.on('data', chunk => { logs = (logs + chunk.toString()).slice(-12_000); });
    }
    await ready(async () => {
      if (apiError || api.exitCode !== null) return false;
      return (await fetch(apiOrigin + '/api/v1/health/live')).ok;
    }, 'F3 API');
    const tenant = await tenantGateway(apiOrigin, receipt.tenant_domain);
    listeners.push(tenant.relay);
    /** Updates only the tenant seeded in this disposable database. */
    async function setFixtureTenantState(state) {
      assert.ok(['active', 'pending', 'suspended'].includes(state));
      assert.match(receipt.tenant_domain, /^[a-z0-9.-]+$/);
      const { stdout } = await sql(
        `UPDATE public.tenants SET state = '${state}' WHERE id IN (
           SELECT tenant_id FROM mp_saas.tenant_domain WHERE domain = '${receipt.tenant_domain}'
         )`, 'console_fixture'
      );
      assert.match(stdout, /^UPDATE 1\s*$/);
    }

    /** Changes the seeded auditor's status and lets the actual revocation trigger run. */
    async function setFixtureAuditorActive(active) {
      assert.equal(typeof active, 'boolean');
      assert.match(receipt.tenant_auditor_login, /^[a-z0-9-]+$/);
      assert.match(receipt.tenant_domain, /^[a-z0-9.-]+$/);
      const { stdout } = await sql(
        `UPDATE public.users SET is_active = ${active}
         WHERE username = '${receipt.tenant_auditor_login}' AND account_kind = 'tenant_staff' AND tenant_id IN (
           SELECT tenant_id FROM mp_saas.tenant_domain WHERE domain = '${receipt.tenant_domain}'
         )`, 'console_fixture'
      );
      assert.match(stdout, /^UPDATE 1\s*$/);
    }
    return {
      apiOrigin, tenantOrigin: tenant.origin, receipt, close, setFixtureTenantState, setFixtureAuditorActive, writeFixture,
      verifyWriteFixture: (surface, approval) => verifyConsoleWriteFixture(statement => sql(statement, 'console_fixture'), writeFixture, surface, approval)
    };
  } catch (error) {
    try {
      await close();
    } catch (cleanupError) {
      throw new AggregateError([error, cleanupError], 'F3 fixture setup and teardown failed');
    }
    if (logs) error.message += '\n' + logs;
    else if (apiError) error.message += '\n' + apiError.message;
    throw error;
  }
}
