import assert from 'node:assert/strict';
import { execFile, spawn } from 'node:child_process';
import { createHash, X509Certificate } from 'node:crypto';
import { addAbortListener } from 'node:events';
import { readFile, stat } from 'node:fs/promises';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { promisify } from 'node:util';
import { setTimeout as delay } from 'node:timers/promises';
import { launchTestBrowser } from './browser-test-engine.mjs';
import { LocalStorageError } from './preflight.mjs';

const run = promisify(execFile);
const cwd = fileURLToPath(new URL('../../../..', import.meta.url));
const projectName = /^standalone-web-im-[a-f0-9]{16}$/;

/** Starts the public runtime owner so exit follows the same Compose cleanup path. */
export async function launchDockerAcceptance({ firstPrivateSequence, turn } = {}) {
  assert.ok(firstPrivateSequence === undefined || ['bigint', 'string'].includes(typeof firstPrivateSequence),
    'Private sequence must use lossless decimal storage');
  const seed = firstPrivateSequence?.toString();
  const child = spawn(process.execPath, ['web/apps/im/scripts/docker-acceptance.mjs', '--headless'],
    { cwd, stdio: ['ignore', 'pipe', 'pipe'],
      env: { ...process.env, IM_DOCKER_PRIVATE_FIRST_SEQUENCE: seed ?? '',
        IM_DOCKER_TURN_JSON: turn ? JSON.stringify(turn) : '' } });
  const exited = new Promise((resolve, reject) => {
    child.once('error', reject);
    child.once('close', (code, signal) => resolve({ code, signal }));
  });
  let output = '';
  let runtimeStorageFailure;
  const owner = new AbortController();
  // Close follows the final stdout report and the owner's Compose cleanup.
  exited.then(({ code, signal }) => {
    owner.abort(runtimeStorageFailure ? new LocalStorageError(runtimeStorageFailure)
      : new Error(`Standalone Docker entry exited (${signal ?? code})`));
  }, (error) => owner.abort(error));
  child.stderr.resume();
  const ready = new Promise((resolve, reject) => {
    child.stdout.setEncoding('utf8').on('data', (chunk) => {
      output += chunk;
      // The child emits a readiness record and can emit a second report after cleanup.
      let end;
      while ((end = output.indexOf('\n}\n')) !== -1) {
        const record = output.slice(0, end + 2);
        output = output.slice(end + 3);
        try {
          const report = JSON.parse(record);
          if (report.ok === false && (report.reason === 'insufficient_disk_space' || report.reason === 'storage_unavailable')) {
            runtimeStorageFailure = report;
          }
          resolve(report);
        } catch {
          reject(new Error('Invalid standalone Docker readiness output'));
        }
      }
    });
  });
  /** Waits for owner cleanup and reports an observed disk failure before interpreting its exit code. */
  const stop = async () => {
    if (child.exitCode === null && child.signalCode === null) child.kill('SIGTERM');
    const status = await exited;
    if (runtimeStorageFailure) throw new LocalStorageError(runtimeStorageFailure);
    assert.deepEqual(status, { code: 0, signal: null });
  };
  try {
    const receipt = await Promise.race([
      ready,
      exited.then(() => { throw new Error('Standalone Docker entry exited before readiness'); }),
      delay(110_000, undefined, { ref: false }).then(() => { throw new Error('Standalone Docker entry timed out'); }),
    ]);
    if (runtimeStorageFailure) throw new LocalStorageError(runtimeStorageFailure);
    if (receipt.ok !== true) {
      const image = receipt.reason === 'runtime_image_unavailable' ? ` (${receipt.image})` : '';
      throw Object.assign(new Error(`Docker acceptance preflight failed: ${receipt.reason ?? 'unknown'}${image}`),
        { report: receipt });
    }
    assert.match(receipt.project, projectName);
    assert.equal(receipt.firstPrivateSequence, seed);
    assert.equal(receipt.turnConfigured === true, turn !== undefined);
    return { receipt, stop, signal: owner.signal };
  } catch (error) {
    if (child.exitCode === null && child.signalCode === null) child.kill('SIGTERM');
    await exited;
    throw error;
  }
}

/** Reads only resources owned by the test's Compose project. */
export async function projectResources(project) {
  assert.match(project, projectName);
  const filter = `label=com.docker.compose.project=${project}`;
  const commands = [['ps', '-aq'], ['network', 'ls', '-q'], ['volume', 'ls', '-q']];
  const lists = await Promise.all(commands.map((args) => run('docker', [...args, '--filter', filter], { timeout: 5000 })));
  return lists.flatMap(({ stdout }) => stdout.trim().split('\n').filter(Boolean));
}

/** Uses the project-owned PostgreSQL socket rather than publishing an admin port. */
async function acceptanceSql(project, statement) {
  const command = run('docker', ['exec', '-i', `${project}-postgres-1`, 'psql', '-U', 'postgres',
    '-d', 'mp_platform', '-XAtq', '-v', 'ON_ERROR_STOP=1', '-f', '-'], { timeout: 10_000, maxBuffer: 128 * 1024 });
  command.child.stdin.end(statement);
  return (await command).stdout.trim();
}

/** Counts final objects with SigV4 credentials held inside the local runtime container. */
async function countCommittedObjects(project) {
  const list = await run('docker', ['exec', `${project}-runtime-1`, 'sh', '-ec', [
    'printf \'user = "local-web-im:%s"\\naws-sigv4 = "aws:amz:us-east-1:s3"\\n\' "$IM_DOCKER_S3_SECRET" |',
    'curl --noproxy "*" --silent --show-error --fail --max-time 8 --config -',
    '  "http://127.0.0.1:${IM_DOCKER_S3_PORT}/web-im-acceptance?list-type=2&prefix=im-attachments%2F"',
  ].join(' ')], { timeout: 10_000, maxBuffer: 128 * 1024 });
  assert.match(list.stdout, /<IsTruncated>false<\/IsTruncated>/);
  return [...list.stdout.matchAll(/<Key>im-attachments\/[^<]+<\/Key>/g)].length;
}

/** Verifies the loaded static artifact and the exact Linux runtime image. */
async function fixtureBuild(project, webOrigin) {
  const image = await run('docker', ['inspect', '--format', '{{.Image}}', `${project}-runtime-1`], { timeout: 5000 });
  const imageId = image.stdout.trim();
  assert.match(imageId, /^sha256:[a-f0-9]{64}$/);
  const manifestResponse = await fetch(`${webOrigin}/SHA256SUMS`, { signal: AbortSignal.timeout(5000) });
  assert.equal(manifestResponse.status, 200);
  const manifest = Buffer.from(await manifestResponse.arrayBuffer());
  const match = /^([a-f0-9]{64})  (assets\/[\w.-]+\.wasm)$/m.exec(manifest.toString());
  assert.ok(match, 'the served static package must list its WASM');
  const wasmResponse = await fetch(`${webOrigin}/${match[2]}`, { signal: AbortSignal.timeout(5000) });
  assert.equal(wasmResponse.status, 200);
  const wasmSha256 = createHash('sha256').update(Buffer.from(await wasmResponse.arrayBuffer())).digest('hex');
  assert.equal(wasmSha256, match[1]);
  return { imageId, wasmSha256, staticManifestSha256: createHash('sha256').update(manifest).digest('hex') };
}

/** Runs a content acceptance against isolated accounts, private SQL and one fresh Compose stack. */
export async function withDockerBrowserRuntime(browserEngine, action, options) {
  const { receipt, stop, signal } = await launchDockerAcceptance(options);
  const { project, accountsFile, certificateFile, webOrigin, storageOrigin, gatewayPort } = receipt;
  let browser;
  let ownerListener;
  try {
    signal.throwIfAborted();
    assert.equal(new URL(webOrigin).hostname, '127.0.0.1');
    assert.equal(new URL(storageOrigin).hostname, '127.0.0.1');
    assert.equal((await stat(accountsFile)).mode & 0o777, 0o600);
    const accounts = JSON.parse(await readFile(accountsFile, 'utf8'));
    assert.equal(accounts.length, 3);
    const users = accounts.map(({ loginId, password }) => ({ login_id: loginId, password }));
    const build = await fixtureBuild(project, webOrigin);
    const certificate = new X509Certificate(await readFile(certificateFile));
    const spki = createHash('sha256').update(certificate.publicKey.export({ type: 'spki', format: 'der' })).digest('base64');
    const browserArgs = [`--ignore-certificate-errors-spki-list=${spki}`];
    signal.throwIfAborted();
    browser = await launchTestBrowser({ engine: browserEngine, chromiumArgs: browserArgs });
    signal.throwIfAborted();
    const ownerExited = new Promise((_, reject) => {
      ownerListener = addAbortListener(signal, () => reject(signal.reason));
    });
    const acceptance = Promise.resolve().then(() => action({
      browser, webOrigin, users, storageOrigin, gatewayOrigin: `https://127.0.0.1:${gatewayPort}`,
      browserArgs, pushOrigin: receipt.pushOrigin, receiptDirectory: path.dirname(accountsFile),
      sql: (statement) => acceptanceSql(project, statement),
      countCommittedObjects: () => countCommittedObjects(project),
      build: { ...build, project, browserVersion: browser.version() },
    }));
    return await Promise.race([ownerExited, acceptance]);
  } finally {
    ownerListener?.[Symbol.dispose]();
    try { await browser?.close(); }
    finally {
      try { await stop(); }
      finally {
        assert.deepEqual(await projectResources(project), []);
        await assert.rejects(stat(path.dirname(accountsFile)), { code: 'ENOENT' });
      }
    }
  }
}
