import assert from 'node:assert/strict';
import { execFile, spawn } from 'node:child_process';
import { randomBytes, randomUUID } from 'node:crypto';
import { mkdtemp, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { test } from 'node:test';
import { setTimeout as delay } from 'node:timers/promises';
import { fileURLToPath } from 'node:url';
import { promisify } from 'node:util';
import { freeLoopbackPort, startLocalAuthRuntime, stopProcess } from './local-auth-runtime.mjs';
import { installLocalDeviceCertificateIssuer, startLocalGatewayRuntime } from './local-gateway-runtime.mjs';
import { credentialProxy, enroll, runProbe } from './native-group-fixture.mjs';

const run = promisify(execFile);
const root = fileURLToPath(new URL('../../../..', import.meta.url));

/** Starts only disposable host PostgreSQL and Redis processes on fresh loopback ports. */
async function withNativeDatabases(action) {
  const directory = await mkdtemp(path.join(tmpdir(), 'web-im-native-call-'));
  const pg = (name) => process.env.IM_NATIVE_PG_BIN ? path.join(process.env.IM_NATIVE_PG_BIN, name) : name;
  const data = path.join(directory, 'postgres');
  let postgres;
  let redis;
  let redisSpawnError;
  try {
    const [pgPort, redisPort] = await Promise.all([freeLoopbackPort(), freeLoopbackPort()]);
    const pgPassword = randomBytes(24).toString('hex');
    const redisPassword = randomBytes(24).toString('hex');
    const migrationPassword = randomBytes(24).toString('hex');
    const pwfile = path.join(directory, 'postgres-password');
    const redisConfig = path.join(directory, 'redis.conf');
    await Promise.all([
      writeFile(pwfile, `${pgPassword}\n`, { mode: 0o600 }),
      writeFile(redisConfig, `bind 127.0.0.1\nport ${redisPort}\nsave ""\nappendonly no\nrequirepass ${redisPassword}\n`, { mode: 0o600 }),
    ]);
    await run(pg('initdb'), ['-D', data, '--no-locale', '--encoding=UTF8', '--username=fixture_owner',
      '--auth=scram-sha-256', '--pwfile', pwfile], { timeout: 15_000 });
    await rm(pwfile);
    postgres = true;
    await run(pg('pg_ctl'), ['-D', data, '-w', 'start', '-l', path.join(directory, 'postgres.log'),
      '-o', `-h 127.0.0.1 -p ${pgPort} -c unix_socket_directories=''`], { timeout: 20_000 });
    const pgSql = (...args) => run(pg('psql'), ['-X', '-qAt', '-v', 'ON_ERROR_STOP=1', '-w', '-h', '127.0.0.1',
      '-p', String(pgPort), '-U', 'fixture_owner', '-d', 'mp_platform', ...args],
    { env: { ...process.env, PGPASSWORD: pgPassword }, timeout: 25_000, maxBuffer: 2 * 1024 * 1024 });
    /** Passes service role statements through a private file instead of the command line. */
    async function sql(command) {
      const statement = path.join(directory, `statement-${randomUUID()}.sql`);
      await writeFile(statement, command, { mode: 0o600, flag: 'wx' });
      try { return (await pgSql('-f', statement)).stdout.trim(); }
      catch { throw new Error('Disposable PostgreSQL fixture statement failed'); }
      finally { await rm(statement, { force: true }); }
    }
    redis = spawn('redis-server', [redisConfig], { stdio: 'ignore', cwd: directory });
    redis.on('error', (error) => { redisSpawnError = error; });
    async function redisCommand(...args) {
      const { stdout } = await run('redis-cli', ['--raw', '-h', '127.0.0.1', '-p', String(redisPort), ...args],
        { env: { ...process.env, REDISCLI_AUTH: redisPassword }, timeout: 3000 });
      return stdout;
    }
    for (let attempt = 0;; attempt++) {
      if (redisSpawnError) throw redisSpawnError;
      if (redis.exitCode !== null || attempt === 25) throw new Error('disposable Redis did not start');
      if (await redisCommand('PING').then((value) => value.trim() === 'PONG', () => false)) break;
      await delay(50);
    }
    const migrationBinary = process.env.IM_LOCAL_MIGRATE_BIN ?? path.join(root, 'target/debug/mp-migrate');
    const migration = { MP_MIGRATE_ADMIN_URL: `postgresql://fixture_owner:${pgPassword}@127.0.0.1:${pgPort}/postgres`,
      MP_MIGRATE_URL: `postgresql://mp_migrate_local:${migrationPassword}@127.0.0.1:${pgPort}/mp_platform`,
      MP_MIGRATE_PASSWORD: migrationPassword };
    await run(migrationBinary, ['bootstrap-local'], { env: migration, timeout: 15_000 });
    await run(migrationBinary, ['up', '--set', 'core,im'], { env: migration, timeout: 35_000 });
    const migrations = Number(await sql('SELECT count(*) FROM public.__diesel_schema_migrations;'));
    assert.match(await sql("SELECT to_regprocedure('mp_im.read_own_call_key_revision(uuid,bigint,bigint,bigint)');"),
      /read_own_call_key_revision/, 'fixture requires a migration tool that includes the call key directory');
    await action({ directory, sql, migrations, redisCommand,
      databaseUrl: `postgresql://fixture_owner:${pgPassword}@127.0.0.1:${pgPort}/mp_platform`,
      redisUrl: `redis://:${redisPassword}@127.0.0.1:${redisPort}/0` });
  } finally {
    const failures = [];
    for (const clean of [() => redis?.pid && stopProcess(redis), async () => {
      if (!postgres) return;
      const running = await run(pg('pg_ctl'), ['-D', data, 'status'], { timeout: 5000 }).then(() => true, (error) => {
        if (error.code === 3) return false;
        throw error;
      });
      if (running) await run(pg('pg_ctl'), ['-D', data, '-w', 'stop', '-m', 'fast'], { timeout: 15_000 });
    }]) {
      try { await clean(); } catch (error) { failures.push(error); }
    }
    if (failures.length) throw new AggregateError(failures, 'native call fixture cleanup failed');
    await rm(directory, { recursive: true, force: true });
  }
}

test('should publish and rotate real Wire2 call keys and recover the original offer on its device', { timeout: 90_000 }, async (t) => {
  const probe = process.env.IM_NATIVE_TURN_PROBE_BIN;
  assert.ok(probe && path.isAbsolute(probe), 'IM_NATIVE_TURN_PROBE_BIN must point to the native wire2_turn_grant_native example');
  await withNativeDatabases(async (options) => {
    const gatewayPort = await freeLoopbackPort();
    const gateway = `wss://127.0.0.1:${gatewayPort}/ws/integrated`;
    const runtime = await startLocalAuthRuntime({ ...options, wireEndpoint: gateway });
    try {
      await installLocalDeviceCertificateIssuer(runtime, options.sql);
      const server = await startLocalGatewayRuntime({ ...options, runtime, gatewayPort });
      try {
        const proxy = await credentialProxy(runtime, undefined, { allowDeviceLogout: true });
        try {
          const [sender, recipient] = runtime.receipt.users;
          const sending = await enroll(runtime, sender);
          const receiving = await enroll(runtime, recipient);
          const other = await enroll(runtime, recipient);
          const receipt = await runProbe(probe, { ...sending, auth_proxy: proxy.origin, app_ref: runtime.receipt.host_ref,
            gateway, mailbox_receiver: receiving, mailbox_other_device: other, verify_call_keys: true },
          path.join(runtime.directory, 'gateway-cert.pem'), 'wire2-p2p-call-keys');
          assert.deepEqual(receipt, { probe: 'wire2-p2p-call-keys', firstRevision: 1, rotatedRevision: 2,
            idempotentPublication: true, bothSignalKeysVerified: true, ownerSequenceIsolated: true, otherApplicationDenied: true, wrongDeviceProofDenied: true,
            historicalKeyRead: true, offlineSignalPreservedAndAcknowledged: true, siblingMailboxIsolated: true,
            onlineSignalPreserved: true, expiryRetainsSequence: true, retiredDirectoryDenied: true,
            realAuthLogoutDeniedKeyAndSequence: true, otherEnrollmentUnaffected: true });
          t.diagnostic(JSON.stringify({ ...receipt, migrations: options.migrations, transport: 'native Wire2 WSS' }));
        } finally { await proxy.stop(); }
      } finally { await server.stop(); }
    } finally { await runtime.stop(); }
  });
});
