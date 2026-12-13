import { fileURLToPath } from 'node:url';
import { inspectLocalEnvironment, LocalStorageError, recheckLocalStorage, watchLocalStorage } from './preflight.mjs';
import { runLocalCommand } from './local-command.mjs';

const root = fileURLToPath(new URL('../../../..', import.meta.url));

/** Stops the owned build if either measured volume falls below the normal preflight reserve. */
async function buildStep(command, args, ready, signal) {
  signal.throwIfAborted();
  const reserve = await recheckLocalStorage(ready);
  if (!reserve.ok) throw new LocalStorageError(reserve);
  const storage = new AbortController();
  const stopMonitoring = watchLocalStorage(ready, (report) => {
    storage.abort(new LocalStorageError(report));
  });
  try {
    await runLocalCommand(command, args, { cwd: root, stdio: 'inherit', signal: AbortSignal.any([signal, storage.signal]) });
  } finally {
    stopMonitoring();
  }
}

const controller = new AbortController();
const abort = () => controller.abort();
process.on('SIGINT', abort);
process.on('SIGTERM', abort);
try {
  const ready = await inspectLocalEnvironment({ requireLocalSocket: true });
  if (!ready.ok) {
    process.stdout.write(`${JSON.stringify(ready, null, 2)}\n`);
    process.exitCode = 1;
  } else {
    await buildStep('pnpm', ['--filter', '@mp/im-web', 'build'], ready, controller.signal);
    const runtimeBase = process.env.IM_DOCKER_RUNTIME_BASE;
    const cargoRegistry = process.env.IM_DOCKER_CARGO_REGISTRY;
    await buildStep('docker', ['build', '--progress=plain', '-f', 'deploy/local/web-im/Dockerfile', '-t',
      process.env.IM_DOCKER_RUNTIME_IMAGE || 'standalone-web-im:local',
      ...(runtimeBase ? ['--build-arg', `IM_DOCKER_RUNTIME_BASE=${runtimeBase}`] : []),
      ...(cargoRegistry ? ['--build-context', `im-cargo-registry=${cargoRegistry}`] : []), '.'], ready, controller.signal);
  }
} catch (error) {
  if (error instanceof LocalStorageError) process.stdout.write(`${JSON.stringify(error.report, null, 2)}\n`);
  else process.stderr.write(`Standalone Docker build stopped (${error.message}).\n`);
  process.exitCode = 1;
} finally {
  process.off('SIGINT', abort);
  process.off('SIGTERM', abort);
}
