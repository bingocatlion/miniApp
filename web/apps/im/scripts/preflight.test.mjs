import assert from 'node:assert/strict';
import { test } from 'node:test';
import { execFile } from 'node:child_process';
import { once } from 'node:events';
import { mkdtemp, readFile, rm, stat, writeFile } from 'node:fs/promises';
import { createServer } from 'node:net';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { promisify } from 'node:util';
import { fileURLToPath } from 'node:url';
import { runLocalCommand } from './local-command.mjs';
import { checkLocalEnvironment, watchLocalStorage } from './preflight.mjs';

const GiB = 1024n ** 3n;

test('should preserve the abort reason when probing a terminating owned process group returns EPERM', {
  skip: process.platform === 'win32', timeout: 8000,
}, async (context) => {
  const ready = Promise.withResolvers();
  const server = createServer((socket) => {
    let data = '';
    socket.setEncoding('utf8');
    socket.on('data', (chunk) => { data += chunk; });
    socket.on('end', () => ready.resolve(JSON.parse(data)));
  });
  const controller = new AbortController();
  const reason = new DOMException('Test command exceeded its time limit', 'TimeoutError');
  const kill = process.kill.bind(process);
  const readProcessTable = async () => {
    const { stdout } = await promisify(execFile)('/bin/ps', ['-axo', 'pid=,pgid=,stat='], { timeout: 1000 });
    return stdout.trim().split('\n').map((line) => line.trim().split(/\s+/));
  };
  let commandPid;
  let completed = false;

  try {
    server.listen(0, '127.0.0.1');
    await once(server, 'listening');
    const command = runLocalCommand(process.execPath, ['-e', `
      const { spawn } = require('node:child_process');
      const { connect } = require('node:net');
      const child = spawn(process.execPath, ['-e', 'setInterval(() => {}, 1000)'], { stdio: 'ignore' });
      process.once('SIGTERM', () => {
        if (child.exitCode === null && child.signalCode === null) child.once('exit', () => process.exit(0));
        else process.exit(0);
      });
      const socket = connect(Number(process.argv[1]), '127.0.0.1', () => socket.end(JSON.stringify([process.pid, child.pid])));
    `, String(server.address().port)], { signal: controller.signal });
    const outcome = command.catch((error) => error);
    const [pid, childPid] = await Promise.race([ready.promise, outcome.then((error) => { throw error; })]);
    commandPid = pid;

    let terminated = false;
    let interrupted = false;
    context.mock.method(process, 'kill', (target, signal) => {
      if (target === -pid && signal === 0 && terminated && !interrupted) {
        interrupted = true;
        throw Object.assign(new Error('Temporary process-group probe denial'), { code: 'EPERM' });
      }
      const sent = kill(target, signal);
      if (target === -pid && signal === 'SIGTERM') terminated = sent;
      return sent;
    });
    controller.abort(reason);

    assert.equal(await outcome, reason, 'cancellation must report its original reason after the owned group exits');
    assert.equal(interrupted, true);
    const remaining = (await readProcessTable()).filter(([member, group, state]) => !state.startsWith('Z')
      && (Number(member) === pid || Number(member) === childPid || Number(group) === pid));
    assert.deepEqual(remaining, [], 'the command, its descendant and their owned group must have exited');
    completed = true;
  } finally {
    try {
      const hasGroup = async () => (await readProcessTable()).some(([, group, state]) => Number(group) === commandPid
        && !state.startsWith('Z'));
      if (!completed && commandPid && await hasGroup()) {
        try { kill(-commandPid, 'SIGKILL'); }
        catch (error) { if (error.code !== 'ESRCH' && (error.code !== 'EPERM' || await hasGroup())) throw error; }
      }
    } finally {
      await new Promise((resolve) => server.close(resolve));
    }
  }
});

test('should reject low storage before MinIO and native PostgreSQL fixture provisioning touches Docker', async () => {
  const directory = await mkdtemp(path.join(tmpdir(), 'mp-web-im-preflight-storage-fixtures-'));
  const preload = path.join(directory, 'volumes.cjs');
  const dockerProbe = path.join(directory, 'docker-probed');
  const minio = new URL('./local-minio-fixture.mjs', import.meta.url).href;
  const contract = fileURLToPath(new URL('./group-storage.integration.test.mjs', import.meta.url));
  try {
    await Promise.all([
      writeFile(preload, `
        require('node:fs/promises').statfs = async () => ({ bsize: ${GiB}n, bavail: 19n });
        require('node:module').syncBuiltinESMExports();
      `),
      writeFile(path.join(directory, 'docker'),
        '#!/bin/sh\ntouch "$IM_PREFLIGHT_TEST_DOCKER_PROBE"\nexit 91\n', { mode: 0o700 }),
    ]);
    const env = { ...process.env, PATH: directory + path.delimiter + process.env.PATH,
      IM_PREFLIGHT_WORKSPACE: directory, IM_DOCKER_DATA_PATH: directory,
      IM_PREFLIGHT_TEST_DOCKER_PROBE: dockerProbe, IM_ATTACHMENT_S3_CONTRACT: '0' };
    delete env.NODE_TEST_CONTEXT;
    const entries = [
      ['--input-type=module', '-e', `import { withLocalMinioBucket } from ${JSON.stringify(minio)};
        await withLocalMinioBucket(() => { throw Error('fixture callback must not run'); });`],
      ['--test', contract],
    ];
    for (const args of entries) {
      await assert.rejects(promisify(execFile)(process.execPath, ['--require', preload, ...args],
        { env, timeout: 6000 }), (error) => {
        assert.equal(error.code, 1);
        assert.match(error.stdout + error.stderr, /LocalStorageError\]?: .*insufficient_disk_space/);
        return true;
      });
      await assert.rejects(stat(dockerProbe), { code: 'ENOENT' });
    }
  } finally { await rm(directory, { recursive: true, force: true }); }
});

test('should stop the native storage contract on low space and drop its own database', async () => {
  const directory = await mkdtemp(path.join(tmpdir(), 'mp-web-im-preflight-native-stop-'));
  const started = path.join(directory, 'contract-started');
  const databaseEvents = path.join(directory, 'databases');
  const contract = fileURLToPath(new URL('./group-storage.integration.test.mjs', import.meta.url));
  try {
    await Promise.all([
      writeFile(path.join(directory, 'volumes.cjs'), `
        const { existsSync } = require('node:fs');
        require('node:fs/promises').statfs = async () => ({
          bsize: ${GiB}n, bavail: existsSync(process.env.IM_PREFLIGHT_TEST_STARTED) ? 19n : 30n,
        });
        require('node:module').syncBuiltinESMExports();
      `),
      writeFile(path.join(directory, 'docker'), `#!/usr/bin/env node
        const { appendFileSync, readFileSync } = require('node:fs');
        const [method, ...args] = process.argv.slice(2);
        if (method === 'context') console.log('unix:///tmp/test-docker.sock');
        else if (method === 'info') console.log('test-daemon');
        else if (method === 'inspect') {
          const redis = args.at(-1) === 'standalone-web-im-redis';
          const binding = redis ? ['6379/tcp', '65407'] : ['5432/tcp', '65406'];
          console.log(JSON.stringify({
            Config: { Labels: { 'mp.test-env': '1' } },
            NetworkSettings: { Ports: { [binding[0]]: [{ HostIp: '127.0.0.1', HostPort: binding[1] }] } },
          }));
        } else if (method === 'exec') {
          const sql = readFileSync(0, 'utf8');
          const change = /^(CREATE DATABASE|DROP DATABASE IF EXISTS) (web_im_group_[0-9a-f]{32})/.exec(sql);
          if (change) appendFileSync(process.env.IM_PREFLIGHT_TEST_DATABASES, change[0] + '\\n');
        } else process.exitCode = 91;
      `, { mode: 0o700 }),
      writeFile(path.join(directory, 'contract'), `#!/usr/bin/env node
        require('node:fs').writeFileSync(process.env.IM_PREFLIGHT_TEST_STARTED, '');
        setTimeout(() => { process.exitCode = 99; }, 9000);
      `, { mode: 0o700 }),
    ]);
    const env = { ...process.env, PATH: directory + path.delimiter + process.env.PATH,
      IM_PREFLIGHT_WORKSPACE: directory, IM_DOCKER_DATA_PATH: directory,
      IM_PREFLIGHT_TEST_STARTED: started, IM_PREFLIGHT_TEST_DATABASES: databaseEvents,
      IM_ATTACHMENT_S3_CONTRACT: '0', IM_GROUP_CONTRACT_BIN: path.join(directory, 'contract'),
      IM_LOCAL_MIGRATE_BIN: '/usr/bin/true', TEST_DATABASE_URL: 'postgres://127.0.0.1:65406/postgres',
      MP_TEST_ENV_PG_CONTAINER: 'standalone-web-im-pg', MP_TEST_ENV_REDIS_CONTAINER: 'standalone-web-im-redis',
      MP_TEST_REDIS_URL: 'redis://127.0.0.1:65407/' };
    delete env.NODE_TEST_CONTEXT;
    delete env.DOCKER_HOST;
    await assert.rejects(promisify(execFile)(process.execPath, ['--require', path.join(directory, 'volumes.cjs'),
      '--test', contract], { env, timeout: 8000 }), (error) => {
      assert.equal(error.code, 1);
      assert.match(error.stdout + error.stderr, /LocalStorageError\]?: .*insufficient_disk_space/);
      return true;
    });
    const operations = (await readFile(databaseEvents, 'utf8')).trim().split('\n');
    const creation = /^CREATE DATABASE (web_im_group_[0-9a-f]{32})$/.exec(operations[0]);
    assert.ok(creation);
    assert.deepEqual(operations, [creation[0], `DROP DATABASE IF EXISTS ${creation[1]}`]);
  } finally { await rm(directory, { recursive: true, force: true }); }
});

test('should refuse Docker when its browser and receipt temporary directory is on a low-storage volume', async () => {
  const directory = await mkdtemp(path.join(tmpdir(), 'mp-web-im-preflight-scratch-'));
  const preload = path.join(directory, 'volumes.cjs');
  const workspace = path.join(directory, 'workspace');
  const dockerData = path.join(directory, 'docker-data');
  const dockerProbe = path.join(directory, 'docker-probed');
  try {
    await Promise.all([
      writeFile(preload, `
        const { tmpdir } = require('node:os');
        require('node:fs/promises').statfs = async (location) => ({
          bsize: ${GiB / 2n}n, bavail: location === tmpdir() ? 1n : 60n,
        });
        require('node:module').syncBuiltinESMExports();
      `),
      writeFile(path.join(directory, 'docker'), '#!/bin/sh\ntouch "$IM_PREFLIGHT_TEST_DOCKER_PROBE"\nprintf "test-daemon\\n"\n', { mode: 0o700 }),
    ]);
    const env = { ...process.env, PATH: directory + path.delimiter + process.env.PATH,
      IM_PREFLIGHT_WORKSPACE: workspace, IM_DOCKER_DATA_PATH: dockerData, IM_PREFLIGHT_TEST_DOCKER_PROBE: dockerProbe,
      TMPDIR: directory, TMP: directory, TEMP: directory };
    await assert.rejects(promisify(execFile)(process.execPath, ['--require', preload,
      fileURLToPath(new URL('./preflight.mjs', import.meta.url))], { env, timeout: 6000 }), (error) => {
      assert.equal(error.code, 1);
      const report = JSON.parse(error.stdout);
      assert.equal(report.reason, 'insufficient_disk_space');
      assert.deepEqual(report.volumes, [
        { path: workspace, availableBytes: String(30n * GiB), ok: true },
        { path: dockerData, availableBytes: String(30n * GiB), ok: true },
        { path: directory, minimumBytes: String(GiB), availableBytes: String(GiB / 2n), ok: false },
      ]);
      return true;
    });
    await assert.rejects(stat(dockerProbe), { code: 'ENOENT' });
  } finally { await rm(directory, { recursive: true, force: true }); }
});

test('should check the moved Docker Desktop image before probing the daemon', async () => {
  const directory = await mkdtemp(path.join(tmpdir(), 'mp-web-im-preflight-vm-'));
  const preload = path.join(directory, 'volumes.cjs');
  const dockerProbe = path.join(directory, 'docker-probed');
  const image = '/Volumes/External Dev/Docker VM/Docker.raw';
  try {
    const createFixture = (name, script) => writeFile(path.join(directory, name), `#!/bin/sh\n${script}\n`, { mode: 0o700 });
    await Promise.all([
      writeFile(preload, `
        Object.defineProperty(process, 'platform', { value: 'darwin' });
        require('node:fs/promises').statfs = async (location) => ({ bsize: ${GiB}n,
          bavail: location === ${JSON.stringify(image)} ? 1n : 30n });
        require('node:module').syncBuiltinESMExports();
      `),
      createFixture('lsof', `printf '%s\\n' 'p12' 'n/unrelated.log' 'n${image}' 'p13' 'n${image}'\nexit 1`),
      createFixture('docker', 'touch "$IM_PREFLIGHT_TEST_DOCKER_PROBE"\nexit 91'),
    ]);
    const env = { ...process.env, PATH: `${directory}:${process.env.PATH}`, IM_PREFLIGHT_WORKSPACE: directory, TMPDIR: directory,
      IM_PREFLIGHT_TEST_DOCKER_PROBE: dockerProbe };
    delete env.IM_DOCKER_DATA_PATH;
    await assert.rejects(promisify(execFile)(process.execPath, ['--require', preload,
      fileURLToPath(new URL('./preflight.mjs', import.meta.url))], { env, timeout: 6000 }), (error) => {
      assert.equal(error.code, 1);
      const report = JSON.parse(error.stdout);
      assert.equal(report.reason, 'insufficient_disk_space');
      assert.deepEqual(report.volumes, [{ path: directory, availableBytes: String(30n * GiB), ok: true },
        { path: image, availableBytes: String(GiB), ok: false }]);
      return true;
    });
    await assert.rejects(stat(dockerProbe), { code: 'ENOENT' });
  } finally { await rm(directory, { recursive: true, force: true }); }
});

test('should refuse the daemon when the Docker Desktop image probe fails', async () => {
  const directory = await mkdtemp(path.join(tmpdir(), 'mp-web-im-preflight-vm-failed-'));
  const preload = path.join(directory, 'volumes.cjs');
  const dockerProbe = path.join(directory, 'docker-probed');
  try {
    await Promise.all([
      writeFile(preload, `
        Object.defineProperty(process, 'platform', { value: 'darwin' });
        require('node:fs/promises').statfs = async () => ({ bsize: ${GiB}n, bavail: 30n });
        require('node:module').syncBuiltinESMExports();
      `),
      writeFile(path.join(directory, 'lsof'), '#!/bin/sh\nexit 2\n', { mode: 0o700 }),
      writeFile(path.join(directory, 'docker'),
        '#!/bin/sh\ntouch "$IM_PREFLIGHT_TEST_DOCKER_PROBE"\nexit 91\n', { mode: 0o700 }),
    ]);
    const env = { ...process.env, PATH: directory + path.delimiter + process.env.PATH,
      IM_PREFLIGHT_WORKSPACE: directory, TMPDIR: directory, IM_PREFLIGHT_TEST_DOCKER_PROBE: dockerProbe };
    delete env.IM_DOCKER_DATA_PATH;
    await assert.rejects(promisify(execFile)(process.execPath, ['--require', preload,
      fileURLToPath(new URL('./preflight.mjs', import.meta.url))], { env, timeout: 6000 }), (error) => {
      assert.equal(error.code, 1);
      assert.deepEqual(JSON.parse(error.stdout), { ok: false, reason: 'storage_unavailable',
        probe: 'docker_desktop_image', volumes: [], minimumBytes: String(20n * GiB) });
      return true;
    });
    await assert.rejects(stat(dockerProbe), { code: 'ENOENT' });
  } finally { await rm(directory, { recursive: true, force: true }); }
});

test('should report the first low-storage sample during a run and stop measuring both volumes', { timeout: 1000 }, async () => {
  let workspaceSamples = 0;
  const reports = [];
  let received;
  const failure = new Promise((resolve) => { received = resolve; });
  const stop = watchLocalStorage({
    volumes: [{ path: '/workspace' }, { path: '/docker-data' }],
    minimumBytes: String(20n * GiB),
  }, (report) => {
    reports.push(report);
    received(report);
  }, {
    intervalMs: 1,
    statFilesystem: async (path) => ({
      bsize: GiB,
      bavail: path === '/workspace' && ++workspaceSamples >= 2 ? 19n : 21n,
    }),
  });
  try {
    const report = await failure;
    assert.deepEqual(report, { ok: false, reason: 'insufficient_disk_space', minimumBytes: String(20n * GiB), volumes: [
      { path: '/workspace', availableBytes: String(19n * GiB), ok: false },
      { path: '/docker-data', availableBytes: String(21n * GiB), ok: true },
    ] });
    await new Promise((resolve) => setTimeout(resolve, 15));
    assert.equal(workspaceSamples, 2);
    assert.equal(reports.length, 1);
  } finally { stop(); }
});

test('should_exit_nonzero_with_json_report_when_the_cli_workspace_is_unavailable', async () => {
  await assert.rejects(promisify(execFile)(process.execPath, [fileURLToPath(new URL('./preflight.mjs', import.meta.url))], {
    env: { ...process.env, IM_PREFLIGHT_WORKSPACE: '/missing-web-im-preflight-workspace' },
    timeout: 5000,
  }), (error) => {
    assert.equal(error.code, 1);
    const report = JSON.parse(error.stdout);
    assert.equal(report.reason, 'storage_unavailable');
    assert.equal(report.minimumBytes, String(20n * GiB));
    return true;
  });
});

test('should_fail_closed_when_storage_cannot_be_inspected', async () => {
  const result = await checkLocalEnvironment({
    paths: ['/missing-volume'], minimumBytes: 20n * GiB,
    statFilesystem: async () => { throw new Error('ENOENT'); },
    probeDocker: async () => { assert.fail('must not probe Docker'); },
  });
  assert.equal(result.ok, false);
  assert.equal(result.reason, 'storage_unavailable');
  assert.deepEqual(result.volumes, [{ path: '/missing-volume', ok: false, reason: 'storage_unavailable' }]);
});

test('should_report_an_unresponsive_daemon_as_a_failed_preflight', async () => {
  const result = await checkLocalEnvironment({
    paths: ['/workspace'], minimumBytes: 20n * GiB,
    statFilesystem: async () => ({ bavail: 30n, bsize: GiB }),
    probeDocker: async () => { throw new Error('daemon timed out'); },
  });
  assert.equal(result.ok, false);
  assert.equal(result.reason, 'docker_unavailable');
  assert.deepEqual(result.docker, { ok: false });
});

test('should_confirm_daemon_only_after_all_volumes_meet_the_space_threshold', async () => {
  const result = await checkLocalEnvironment({
    paths: ['/workspace'], minimumBytes: 20n * GiB,
    statFilesystem: async () => ({ bavail: 20n, bsize: GiB }),
    probeDocker: async () => '29.0.0',
  });
  assert.equal(result.ok, true);
  assert.deepEqual(result.docker, { ok: true, serverVersion: '29.0.0' });
});

test('should_refuse_local_acceptance_before_probing_docker_when_any_volume_is_low', async () => {
  // Given separate workspace and Docker data volumes, only the latter is full.
  let dockerProbed = false;
  const result = await checkLocalEnvironment({
    paths: ['/workspace', '/docker-data'],
    minimumBytes: 20n * GiB,
    statFilesystem: async (path) => ({ bavail: path === '/workspace' ? 30n : 1n, bsize: GiB }),
    probeDocker: async () => { dockerProbed = true; return '29.0.0'; },
  });
  // Then report the failing volume, preserve exact byte values, and avoid Docker work.
  assert.equal(result.ok, false);
  assert.equal(result.reason, 'insufficient_disk_space');
  assert.equal(result.volumes[1].availableBytes, String(GiB));
  assert.equal(result.volumes[1].ok, false);
  assert.equal(dockerProbed, false);
});
