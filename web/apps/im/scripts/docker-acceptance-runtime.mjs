import { execFile } from 'node:child_process';
import { appendFile, copyFile, mkdtemp, rename, rm, writeFile } from 'node:fs/promises';
import { once } from 'node:events';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { setTimeout as delay } from 'node:timers/promises';
import { promisify } from 'node:util';
import { createImAuthHostServer } from '../host/server.mjs';
import { acceptanceAccounts } from './local-acceptance.mjs';
import { startLocalAuthRuntime } from './local-auth-runtime.mjs';
import { installLocalDeviceCertificateIssuer, startLocalGatewayRuntime } from './local-gateway-runtime.mjs';
import { createDockerAcceptanceWeb } from './docker-acceptance-web.mjs';
import { chromiumVendorOrigin, createLocalPushSettings, startPushProvider } from './local-web-push-fixture.mjs';
import { seedFullWidthHistory } from './browser-dm-fixture.mjs';
import { readDockerAcceptanceTurn } from './docker-acceptance-turn.mjs';

const run = promisify(execFile);
const receiptDirectory = '/acceptance';
const database = 'mp_platform';
const s3User = 'local-web-im';

/** Runs an owned command with bounded output and keeps SQL and credentials out of its arguments. */
async function command(executable, args, { env, input } = {}) {
  const pending = run(executable, args, { env, timeout: 30_000, maxBuffer: 1024 * 1024 });
  pending.child.stdin?.end(input);
  return (await pending).stdout.trim();
}

/** Waits for dependencies to become reachable inside the shared Docker namespace. */
async function waitForDependencies(storageOrigin, signal) {
  const deadline = Date.now() + 45_000;
  while (Date.now() < deadline) {
    signal.throwIfAborted();
    const services = await Promise.allSettled([
      run('pg_isready', ['-h', '127.0.0.1', '-U', 'postgres'], { timeout: 1000 }),
      run('redis-cli', ['-h', '127.0.0.1', 'PING'], { timeout: 1000 }),
      fetch(`${storageOrigin}/minio/health/live`, { signal: AbortSignal.timeout(1000) })
        .then((response) => { if (!response.ok) throw new Error('storage unavailable'); }),
    ]);
    if (services.every(({ status }) => status === 'fulfilled')) return;
    await delay(300, undefined, { signal });
  }
  throw new Error('container dependencies did not become ready');
}

/** Generates fixture storage and exposes only the account receipt and public certificate. */
async function main(signal) {
  const webPort = Number(process.env.IM_DOCKER_WEB_PORT);
  const gatewayPort = Number(process.env.IM_DOCKER_GATEWAY_PORT);
  const storagePort = Number(process.env.IM_DOCKER_S3_PORT);
  const postgresPassword = process.env.IM_DOCKER_POSTGRES_PASSWORD;
  const s3Secret = process.env.IM_DOCKER_S3_SECRET;
  const firstPrivateSequence = process.env.IM_DOCKER_PRIVATE_FIRST_SEQUENCE || undefined;
  if (![webPort, gatewayPort, storagePort].every((port) => Number.isInteger(port) && port > 1023 && port <= 65535)
    || new Set([webPort, gatewayPort, storagePort, 5432, 6379]).size !== 5
    || !/^[a-zA-Z0-9_-]+$/.test(postgresPassword ?? '') || !/^[a-zA-Z0-9_-]+$/.test(s3Secret ?? '')) {
    throw new Error('invalid acceptance fixture configuration');
  }
  const storageOrigin = `http://127.0.0.1:${storagePort}`;
  const webOrigin = `http://127.0.0.1:${webPort}`;
  const gatewayOrigin = `wss://127.0.0.1:${gatewayPort}`;
  const redisUrl = 'redis://127.0.0.1:6379/0';
  const bucket = 'web-im-acceptance';
  const storage = {
    MP_TEST_ATTACHMENT_S3_ENDPOINT: storageOrigin, MP_TEST_ATTACHMENT_S3_BUCKET: bucket,
    MP_TEST_ATTACHMENT_S3_ACCESS_KEY: s3User, MP_TEST_ATTACHMENT_S3_SECRET_KEY: s3Secret,
  };
  const adminUrl = `postgres://postgres:${postgresPassword}@127.0.0.1:5432/postgres`;
  const databaseUrl = `postgres://postgres:${postgresPassword}@127.0.0.1:5432/${database}`;
  const directory = await mkdtemp(path.join(tmpdir(), 'mp-web-im-container-'));
  let auth;
  let gateway;
  let provider;
  let web;
  let phase = 'dependencies';
  try {
    const turn = await readDockerAcceptanceTurn(receiptDirectory);
    await waitForDependencies(storageOrigin, signal);
    phase = 'migration';
    const migration = { ...process.env, MP_MIGRATE_ADMIN_URL: adminUrl, MP_MIGRATE_PASSWORD: postgresPassword,
      MP_MIGRATE_URL: `postgres://mp_migrate_local:${postgresPassword}@127.0.0.1:5432/${database}` };
    await command('mp-migrate', ['bootstrap-local'], { env: migration });
    await command('mp-migrate', ['up', '--set', 'core,im'], { env: migration });

    phase = 'storage';
    await command('curl', ['--noproxy', '*', '--silent', '--show-error', '--fail', '--max-time', '8',
      '--config', '-', '--request', 'PUT', '--url', `${storageOrigin}/${bucket}`], {
      input: `user = "${s3User}:${s3Secret}"\naws-sigv4 = "aws:amz:us-east-1:s3"\n`,
    });
    const sql = (statement) => command('psql', ['-h', '127.0.0.1', '-U', 'postgres', '-d', database,
      '-XAtq', '-v', 'ON_ERROR_STOP=1', '-f', '-'], { env: { ...process.env, PGPASSWORD: postgresPassword }, input: statement });
    const redisCommand = (...args) => command('redis-cli', ['--raw', '-h', '127.0.0.1', ...args]);

    phase = 'auth';
    auth = await startLocalAuthRuntime({ databaseUrl, redisUrl, redisCommand, directory, sql,
      serverBinary: '/usr/local/bin/mp-server', wireEndpoint: `${gatewayOrigin}/ws/integrated` });
    if (firstPrivateSequence) {
      phase = 'private history seed';
      await seedFullWidthHistory({ receipt: auth.receipt, sql }, firstPrivateSequence);
    }
    let webPush;
    let pushOrigin;
    if (process.env.IM_DOCKER_WEB_PUSH === '1') {
      phase = 'push fixture';
      const transcript = path.join(receiptDirectory, 'push-requests.jsonl');
      await writeFile(transcript, '', { mode: 0o600, flag: 'wx' });
      provider = await startPushProvider(directory, undefined, ({ method, url, headers, body }, status) => appendFile(transcript,
        `${JSON.stringify({ method, url, status, headers: { 'content-encoding': headers['content-encoding'],
          authorization: headers.authorization, ttl: headers.ttl }, body: body.toString('base64') })}\n`));
      pushOrigin = provider.origin;
    } else if (process.env.IM_DOCKER_WEB_PUSH === 'fcm') {
      pushOrigin = chromiumVendorOrigin;
    }
    if (pushOrigin) {
      phase = 'push settings';
      ({ webPush } = await createLocalPushSettings(directory, pushOrigin, provider?.caFile));
    }
    if (turn) {
      phase = 'call certificate issuer';
      await installLocalDeviceCertificateIssuer(auth, sql);
    }
    phase = 'gateway';
    gateway = await startLocalGatewayRuntime({ runtime: auth, gatewayPort, databaseUrl, redisUrl, sql,
      gatewayBinary: '/usr/local/bin/mp-im-gateway', listenHost: '0.0.0.0',
      attachmentStorage: storage, attachmentDirectUpload: true, webPush, turn });
    phase = 'web';
    const authHost = createImAuthHostServer({ config: {
      webOrigin, authOrigin: auth.origin, distOrigin: auth.origin,
      authIssuer: auth.receipt.auth_issuer, hostKeyId: auth.receipt.host_key,
      hostSigningKey: auth.receipt.host_signing_key_hex,
      wireAppRef: auth.receipt.host_ref, attachmentUploadOrigin: storageOrigin,
      webPushGatewayOrigin: gateway.webPushGatewayOrigin, webPushGatewayCa: gateway.webPushGatewayCa,
      requestLimits: { connection: 120 },
    } });
    web = await createDockerAcceptanceWeb(path.resolve('dist'), authHost, { gatewayOrigin, attachmentUploadOrigin: storageOrigin });
    web.listen(webPort, '0.0.0.0');
    await once(web, 'listening');
    const accounts = acceptanceAccounts(auth.receipt);
    await writeFile(path.join(receiptDirectory, 'accounts.json'), JSON.stringify(accounts), { mode: 0o600, flag: 'wx' });
    await copyFile(path.join(directory, 'gateway-cert.pem'), path.join(receiptDirectory, 'gateway-cert.pem'));
    await writeFile(path.join(receiptDirectory, 'ready.tmp'), JSON.stringify({
      ok: true, webOrigin, storageOrigin, gatewayPort, accountCount: accounts.length,
      ...(firstPrivateSequence && { firstPrivateSequence }),
      ...(pushOrigin && { pushOrigin }),
      ...(turn && { turnConfigured: true }),
    }), { mode: 0o600, flag: 'wx' });
    await rename(path.join(receiptDirectory, 'ready.tmp'), path.join(receiptDirectory, 'ready.json'));
    if (!signal.aborted) await once(signal, 'abort');
  } catch (error) {
    if (!signal.aborted) {
      process.stderr.write(`Standalone Docker runtime failed during ${phase} (${error.name}).\n`);
      process.exitCode = 1;
    }
  } finally {
    for (const cleanup of [
      () => web && new Promise((resolve) => web.close(resolve)),
      () => gateway?.stop(), () => provider?.stop(), () => auth?.stop(), () => rm(directory, { recursive: true, force: true }),
    ]) {
      try { await cleanup(); } catch { process.stderr.write('A Docker runtime cleanup step failed.\n'); }
    }
  }
}

const controller = new AbortController();
process.once('SIGTERM', () => controller.abort());
process.once('SIGINT', () => controller.abort());
await main(controller.signal);
