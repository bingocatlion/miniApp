import { execFile } from 'node:child_process';
import { createHash, randomBytes, randomUUID, X509Certificate } from 'node:crypto';
import { mkdtemp, readFile, realpath, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { promisify } from 'node:util';
import { setTimeout as delay } from 'node:timers/promises';
import { inspectLocalEnvironment, recheckLocalStorage, watchLocalStorage } from './preflight.mjs';
import { freeLoopbackPort } from './local-auth-runtime.mjs';
import { runLocalCommand } from './local-command.mjs';
import { parseDockerAcceptanceTurn } from './docker-acceptance-turn.mjs';

const run = promisify(execFile);
const composeFile = fileURLToPath(new URL('../../../../deploy/local/web-im/compose.yml', import.meta.url));
const image = process.env.IM_DOCKER_RUNTIME_IMAGE || 'standalone-web-im:local';

/** Returns loopback ports used consistently by both the host and container. */
async function choosePorts() {
  const ports = new Set();
  while (ports.size < 3) ports.add(await freeLoopbackPort());
  return [...ports];
}

/** Waits for the atomic runtime receipt or an authoritative early exit. */
async function waitForReadiness(compose, directory, signal) {
  const deadline = Date.now() + 90_000;
  while (Date.now() < deadline) {
    signal.throwIfAborted();
    try {
      return JSON.parse(await readFile(path.join(directory, 'ready.json'), 'utf8'));
    } catch (error) {
      if (error.code !== 'ENOENT') throw error;
    }
    const { stdout } = await compose(['ps', '-a', '--format', '{{.Service}}:{{.State}}'], signal);
    if (stdout.split('\n').some((line) => /:(?:exited|dead)$/.test(line))) {
      throw new Error('a Compose service exited before readiness');
    }
    await delay(500, undefined, { signal });
  }
  throw new Error('Docker acceptance did not become ready');
}

/** Brings up one owned Compose project and releases its containers, volumes and temporary account files. */
async function withDockerAcceptance(runReady, signal) {
  const preflight = await inspectLocalEnvironment({ requireLocalSocket: true });
  if (!preflight.ok) return preflight;
  const { IM_DOCKER_TURN_JSON: turnConfig, ...environment } = process.env;
  const turn = turnConfig ? parseDockerAcceptanceTurn(turnConfig) : undefined;
  const dist = await realpath(process.env.IM_DOCKER_WEB_DIST ?? fileURLToPath(new URL('../dist', import.meta.url)));
  await readFile(path.join(dist, 'index.html'));
  try {
    await run('docker', ['image', 'inspect', image], { timeout: 5000, maxBuffer: 512 * 1024, signal });
  } catch {
    signal.throwIfAborted();
    return { ok: false, reason: 'runtime_image_unavailable', image };
  }
  signal.throwIfAborted();
  const project = `standalone-web-im-${randomUUID().replaceAll('-', '').slice(0, 16)}`;
  const [webPort, gatewayPort, s3Port] = await choosePorts();
  const reserve = await recheckLocalStorage(preflight);
  if (!reserve.ok) return reserve;
  signal.throwIfAborted();
  const directory = await mkdtemp(path.join(tmpdir(), 'web-im-docker-'));
  const env = {
    ...environment, IM_DOCKER_RUNTIME_IMAGE: image,
    IM_DOCKER_WEB_PORT: String(webPort), IM_DOCKER_GATEWAY_PORT: String(gatewayPort),
    IM_DOCKER_S3_PORT: String(s3Port), IM_DOCKER_RECEIPT_DIR: directory, IM_DOCKER_WEB_DIST: dist,
    IM_DOCKER_POSTGRES_PASSWORD: randomBytes(24).toString('hex'), IM_DOCKER_S3_SECRET: randomBytes(24).toString('hex'),
    IM_DOCKER_UID: String(process.getuid()), IM_DOCKER_GID: String(process.getgid()),
  };
  const composeArgs = ['compose', '-f', composeFile, '-p', project];
  const compose = (args, commandSignal) => run('docker', [...composeArgs, ...args], {
    env, signal: commandSignal, timeout: 30_000, maxBuffer: 1024 * 1024,
  });
  const storageController = new AbortController();
  const runtimeSignal = AbortSignal.any([signal, storageController.signal]);
  let storageFailure;
  const stopMonitoring = watchLocalStorage(preflight, (report) => {
    storageFailure = report;
    storageController.abort();
  });
  try {
    if (turn) await writeFile(path.join(directory, 'turn.json'), JSON.stringify(turn), { mode: 0o600, flag: 'wx' });
    await runLocalCommand('docker', [...composeArgs, 'up', '-d', '--no-build', '--pull', 'never'],
      { env, signal: runtimeSignal, timeout: 30_000 });
    const ready = await waitForReadiness(compose, directory, runtimeSignal);
    runtimeSignal.throwIfAborted();
    if (!ready.ok || ready.webOrigin !== `http://127.0.0.1:${webPort}` || ready.gatewayPort !== gatewayPort
      || (ready.turnConfigured === true) !== (turn !== undefined)) {
      throw new Error('invalid Docker runtime receipt');
    }
    await runReady({ ...ready, project, accountsFile: path.join(directory, 'accounts.json'),
      certificateFile: path.join(directory, 'gateway-cert.pem') }, runtimeSignal);
    return storageFailure ?? { ok: true };
  } catch (error) {
    if (storageFailure && !signal.aborted && error?.name === 'AbortError') return storageFailure;
    throw error;
  } finally {
    stopMonitoring();
    try {
      try { await compose(['stop', '-t', '6', 'runtime']); }
      finally { await compose(['down', '--volumes', '--remove-orphans']); }
    } finally {
      await rm(directory, { recursive: true, force: true });
    }
  }
}

/** Pins the local gateway certificate in two disposable browser contexts. */
async function openBrowser(receipt, signal) {
  const { chromium } = await import('playwright-core');
  const certificate = new X509Certificate(await readFile(receipt.certificateFile));
  const spki = createHash('sha256').update(certificate.publicKey.export({ type: 'spki', format: 'der' })).digest('base64');
  const executablePath = process.env.MP_CHROMIUM_PATH ??
    (process.platform === 'darwin' ? '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome' : undefined);
  const accounts = JSON.parse(await readFile(receipt.accountsFile, 'utf8'));
  const browser = await chromium.launch({ executablePath, headless: false,
    args: [`--ignore-certificate-errors-spki-list=${spki}`], handleSIGINT: false, handleSIGTERM: false });
  const stop = () => { void browser.close().catch(() => {}); };
  signal.addEventListener('abort', stop, { once: true });
  try {
    signal.throwIfAborted();
    for (const account of accounts.slice(0, 2)) {
      const context = await browser.newContext({ viewport: { width: 1440, height: 900 } });
      const page = await context.newPage();
      await page.goto(receipt.webOrigin);
      await page.getByLabel('账号', { exact: true }).fill(account.loginId);
      await page.getByLabel('密码', { exact: true }).fill(account.password);
    }
    return browser;
  } catch (error) {
    await browser.close();
    signal.throwIfAborted();
    throw error;
  } finally {
    signal.removeEventListener('abort', stop);
  }
}

/** Holds the Docker resources until the user stops the command or closes its browser. */
async function main() {
  const controller = new AbortController();
  const signal = controller.signal;
  const stop = () => controller.abort();
  process.on('SIGINT', stop);
  process.on('SIGTERM', stop);
  try {
    const report = await withDockerAcceptance(async (receipt, runtimeSignal) => {
      const browser = process.argv.includes('--headless') ? undefined : await openBrowser(receipt, runtimeSignal);
      // Signal listeners alone do not keep Node alive while a headless reviewer uses the stack.
      const keepAlive = browser ? undefined : setInterval(() => {}, 60_000);
      try {
        process.stdout.write(`${JSON.stringify(receipt, null, 2)}\n`);
        await new Promise((resolve) => {
          runtimeSignal.addEventListener('abort', resolve, { once: true });
          browser?.once('disconnected', resolve);
          if (runtimeSignal.aborted || browser?.isConnected() === false) resolve();
        });
      } finally {
        clearInterval(keepAlive);
        await browser?.close();
      }
    }, signal);
    if (!report.ok) {
      process.stdout.write(`${JSON.stringify(report, null, 2)}\n`);
      process.exitCode = 1;
    }
  } catch (error) {
    if (!signal.aborted || error?.name !== 'AbortError') {
      process.stderr.write(`Standalone Docker acceptance failed (${error.name}).\n`);
      process.exitCode = 1;
    }
  } finally {
    process.off('SIGINT', stop);
    process.off('SIGTERM', stop);
  }
}

await main();
