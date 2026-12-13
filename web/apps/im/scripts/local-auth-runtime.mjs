import { execFile, spawn } from 'node:child_process';
import { closeSync, openSync } from 'node:fs';
import { chmod, readFile, writeFile } from 'node:fs/promises';
import { createServer } from 'node:net';
import { randomBytes, randomUUID } from 'node:crypto';
import { once } from 'node:events';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { promisify } from 'node:util';
import { setTimeout as delay } from 'node:timers/promises';
import { createLocalRuntimeKeys } from './local-runtime-keys.mjs';

const run = promisify(execFile);
const root = fileURLToPath(new URL('../../../..', import.meta.url));

/** Starts native Auth/Dist against existing disposable loopback dependencies, with restricted SQL login. */
export async function startLocalAuthRuntime({ databaseUrl, redisUrl, redisCommand, directory, sql, signal,
  wireEndpoint = 'wss://127.0.0.1:4182/ws/integrated', serverBinary = process.env.IM_LOCAL_SERVER_BIN ?? path.join(root, 'target/debug/mp-server') }) {
  signal?.throwIfAborted();
  for (const origin of [databaseUrl, redisUrl]) {
    if (new URL(origin).hostname !== '127.0.0.1') throw new Error('local runtime requires loopback dependencies');
  }
  await chmod(directory, 0o700);
  const keys = createLocalRuntimeKeys();
  for (const [name, value] of Object.entries({ wrapper: keys.wrapKey, 'device-cert': keys.deviceCertKey, 'im-jwt': keys.jwtKey, 'wire-keyset.json': JSON.stringify(keys.keyset) })) {
    await writeFile(path.join(directory, name), value, { mode: 0o600, flag: 'wx' });
  }
  const role = `web_im_auth_${randomUUID().replaceAll('-', '')}`;
  const redisKeyPrefix = `mp:web-im:${role}:`;
  const password = randomBytes(24).toString('hex');
  await sql(`CREATE ROLE ${role} LOGIN NOSUPERUSER NOBYPASSRLS PASSWORD '${password}';
    GRANT mp_auth_app,mp_auth_worker,mp_identity_app,mp_dist_app,mp_audit_app,mp_file_app,mp_ops_readonly,mp_platform_app TO ${role};`);
  let child;
  /** Removes this instance's Redis keys after the Auth and gateway writers have stopped. */
  const stop = async () => {
    await stopProcess(child);
    try {
      await sql(`DROP ROLE ${role};`);
    } finally {
      const keys = (await redisCommand('--scan', '--pattern', `${redisKeyPrefix}*`)).split('\n').filter(Boolean);
      if (keys.some((key) => !key.startsWith(redisKeyPrefix))) throw new Error('Unexpected Redis cleanup key');
      for (let index = 0; index < keys.length; index += 64) {
        const removed = (await redisCommand('UNLINK', ...keys.slice(index, index + 64))).trim();
        if (!/^\d+$/.test(removed)) throw new Error('Redis namespace cleanup failed');
      }
    }
  };
  try {
    signal?.throwIfAborted();
    const shared = {
      RUN_MODE: 'development', RUST_LOG: 'warn', LOG_FILE_ENABLED: 'false',
      KMS_BACKEND: 'local', KMS_LOCAL_KEY_FILE: path.join(directory, 'wrapper'),
      KMS_TENANT_KEY_WRAP_REF: 'web-im-tenant', KMS_HOST_KEY_WRAP_REF: 'web-im-host',
    };
    const seeded = await run(serverBinary, ['seed', 'standalone-web-im'], { cwd: directory,
      env: { ...shared, DATABASE_URL: databaseUrl }, timeout: 30_000, maxBuffer: 1024 * 1024, signal });
    const receipt = JSON.parse(seeded.stdout);
    if (!receipt.host_signing_key_hex || receipt.users.some((user) => !user.password)) {
      throw new Error('fresh local runtime requires first-creation credentials');
    }
    await writeFile(path.join(directory, 'accounts.json'), JSON.stringify(receipt, null, 2), { mode: 0o600, flag: 'wx' });
    const port = await freeLoopbackPort();
    const origin = `http://127.0.0.1:${port}`;
    const restricted = new URL(databaseUrl);
    restricted.username = role;
    restricted.password = password;
    const logPath = path.join(directory, 'auth.log');
    signal?.throwIfAborted();
    const output = openSync(logPath, 'wx', 0o600);
    try {
      child = spawn(serverBinary, ['serve', '--host', '127.0.0.1', '--port', String(port), '--workers', '2'], {
        cwd: path.join(root, 'crates/mp-server'), stdio: ['ignore', output, output],
        env: { ...shared, MP_ROLE: 'api,auth', DATABASE_URL: restricted.href,
          CACHE_BACKEND: 'redis', REDIS_URL: redisUrl, REDIS_KEY_PREFIX: redisKeyPrefix,
          CASBIN_MODEL_PATH: path.join(root, 'crates/mp-server/casbin/model.conf'),
          IM_JWT_WRAP_KEY_REF: 'web-im-jwt', JWT_SECRET_IM: keys.wrappedJwt,
          IM_WIRE2_ENDPOINT: wireEndpoint, IM_WIRE2_SERVER_PUBLIC_KEY: keys.noisePublicKey.toString('hex'),
          DEVICE_CERT_SIGNING_KEY_REF: `local:${path.join(directory, 'device-cert')}`,
          STORAGE_BACKEND: 'local', APP__FILESYSTEM__LOCAL__BASE_PATH: path.join(directory, 'files'),
        },
      });
    } finally { closeSync(output); }
    await waitForReady(child, `${origin}/api/v1/health/live`, logPath, undefined, signal);
    return { origin, receipt, keys, directory, redisKeyPrefix, stop };
  } catch (error) {
    await stop();
    throw error;
  }
}

/** Allocates a local listener port without exposing an external network interface. */
export async function freeLoopbackPort() {
  const listener = createServer();
  listener.listen(0, '127.0.0.1');
  await once(listener, 'listening');
  const port = listener.address().port;
  await new Promise((resolve, reject) => listener.close((error) => error ? reject(error) : resolve()));
  return port;
}

/** Waits for an actual successful health response and observes early child exits. */
export async function waitForReady(child, url, logPath, fetchImpl = fetch, signal) {
  let spawnError;
  child.once('error', (error) => { spawnError = error; });
  const deadline = Date.now() + 20_000;
  while (Date.now() < deadline) {
    signal?.throwIfAborted();
    if (spawnError) throw spawnError;
    if (child.exitCode !== null || child.signalCode !== null) {
      throw new Error(`Local service exited before ready: ${(await readFile(logPath, 'utf8')).slice(-2400)}`);
    }
    try {
      const timeout = AbortSignal.timeout(1000);
      if ((await fetchImpl(url, { signal: signal ? AbortSignal.any([signal, timeout]) : timeout })).ok) return;
    } catch (error) {
      signal?.throwIfAborted();
      if (!(error instanceof TypeError) && error.name !== 'TimeoutError') throw error;
    }
    await delay(50, undefined, { signal });
  }
  throw new Error('Local service health check timed out');
}

/** Stops only the child owned by this runtime and waits for its database connections to close. */
export async function stopProcess(child) {
  if (!child || child.exitCode !== null || child.signalCode !== null) return;
  const exited = once(child, 'exit');
  child.kill('SIGTERM');
  const timeout = setTimeout(() => child.kill('SIGKILL'), 5000);
  try { await exited; } finally { clearTimeout(timeout); }
}
